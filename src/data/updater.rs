//! Keeps the app up to date from GitHub releases. When the window gets the focus (at most every
//! 30 minutes) it reads the latest release, downloads a newer installer and checks it against
//! the published SHA-256. Installing restarts the app, so it never happens in the middle of a
//! song: a dialog offers it, and it also runs by itself when the app is closed.

use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use crate::core::prefs::PrefsStore;
use crate::core::strings::{t, tf};
use crate::core::{http, info, now_ms, rt};

/// Well under GitHub's 60 unauthenticated requests an hour.
const CHECK_INTERVAL_MS: i64 = 30 * 60 * 1000;

/// Where the updater is; the UI shows it in Settings and as a dialog.
#[derive(Clone, PartialEq, Debug, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// Percent downloaded.
    Downloading(Release, i64),
    /// The installer is downloaded and verified.
    Ready(Release),
    Installing(Release),
    Failed(String),
}

/// A published version of Muteify with its Windows installer.
#[derive(Clone, PartialEq, Debug)]
pub struct Release {
    pub version: String,
    pub notes: Vec<String>,
    installer_url: String,
    size: u64,
    checksum_url: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub struct Updater {
    prefs: Arc<PrefsStore>,
    dir: PathBuf,
    state: watch::Sender<UpdateState>,
}

impl Updater {
    pub fn new(prefs: Arc<PrefsStore>, dir: PathBuf) -> Arc<Self> {
        Arc::new(Self { prefs, dir, state: watch::Sender::default() })
    }
    pub fn watch(&self) -> watch::Receiver<UpdateState> {
        self.state.subscribe()
    }
    /// Whether this build looks for updates by itself; development builds do not.
    pub const fn automatic() -> bool {
        !cfg!(debug_assertions)
    }

    /// Checks when automatic updates are on and the last check is old enough.
    pub fn check_if_due(self: &Arc<Self>) {
        let prefs = self.prefs.get();
        if Self::automatic() && prefs.auto_update && now_ms() - prefs.last_update_check >= CHECK_INTERVAL_MS {
            self.check(false);
        }
    }

    /// Checks now and downloads a newer version.
    pub fn check(self: &Arc<Self>, manual: bool) {
        let previous = self.state.borrow().clone();
        // Ready is checked again: a newer release may have come out since that download.
        if matches!(previous, UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Installing(_)) {
            return;
        }
        self.state.send_replace(UpdateState::Checking);
        let this = self.clone();
        rt::spawn(async move {
            let next = match this.latest().await {
                Err(e) => {
                    log::warn!("update check failed: {e}");
                    // A failed background check changes nothing, so a downloaded update stays offered.
                    if manual { UpdateState::Failed(t("update_error_check")) } else { previous }
                }
                Ok(found) => {
                    this.prefs.edit(|p| p.last_update_check = now_ms());
                    match found.filter(|r| version_code(&r.version) > version_code(info::VERSION)) {
                        Some(release) => this.download(release).await,
                        None => {
                            this.clear(None);
                            if manual { UpdateState::UpToDate } else { UpdateState::Idle }
                        }
                    }
                }
            };
            this.state.send_replace(next);
        });
    }

    async fn latest(&self) -> anyhow::Result<Option<Release>> {
        let url = format!("https://api.github.com/repos/{}/releases/latest", info::REPOSITORY);
        let response = http::get(&url, &[("Accept", "application/vnd.github+json"), ("User-Agent", info::USER_AGENT)]).await?;
        match response.code {
            404 => Ok(None), // no release yet
            200 => Ok(to_release(serde_json::from_str(&response.body)?)),
            code => anyhow::bail!("GitHub answered {code}"),
        }
    }

    fn installer(&self, release: &Release) -> PathBuf {
        self.dir.join(format!("Muteify-{}.msi", release.version))
    }

    async fn download(&self, release: Release) -> UpdateState {
        let file = self.installer(&release);
        self.clear(Some(&file));
        match self.fetch(&release, &file).await {
            Ok(()) => UpdateState::Ready(release),
            Err(e) => {
                log::warn!("update download failed: {e}");
                let _ = std::fs::remove_file(&file);
                UpdateState::Failed(tf("update_error_download", &[&release.version]))
            }
        }
    }

    async fn fetch(&self, release: &Release, file: &Path) -> anyhow::Result<()> {
        let published = http::get(&release.checksum_url, &[("User-Agent", info::USER_AGENT)]).await?;
        let expected = parse_checksum(&published.body).ok_or_else(|| anyhow::anyhow!("unreadable checksum"))?;
        if file.is_file() && sha256(file)? == expected {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let partial = file.with_extension("part");
        let request = http::client().get(&release.installer_url).header("User-Agent", info::USER_AGENT);
        let mut response = request.send().await?.error_for_status()?;
        let total = response.content_length().unwrap_or(release.size).max(1);
        let mut out = tokio::fs::File::create(&partial).await?;
        let (mut read, mut shown) = (0, -1);
        while let Some(bytes) = response.chunk().await? {
            out.write_all(&bytes).await?;
            read += bytes.len() as u64;
            let percent = (read * 100 / total) as i64;
            if percent != shown {
                shown = percent;
                self.state.send_replace(UpdateState::Downloading(release.clone(), percent));
            }
        }
        out.flush().await?;
        drop(out);
        if sha256(&partial)? != expected {
            let _ = std::fs::remove_file(&partial);
            anyhow::bail!("checksum mismatch");
        }
        Ok(std::fs::rename(partial, file)?)
    }

    fn clear(&self, keep: Option<&Path>) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if Some(entry.path().as_path()) != keep {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Starts the downloaded installer, which closes the app, replaces it and, with `reopen`,
    /// opens it again. Returns whether it started; the caller then quits.
    pub fn install(&self, reopen: bool) -> bool {
        let UpdateState::Ready(release) = self.state.borrow().clone() else { return false };
        let mut installer = std::process::Command::new("msiexec");
        installer.arg("/i").arg(self.installer(&release)).args(["/qn", "/norestart"]);
        // Muteify's own property, read by `installer/main.wxs`.
        if reopen {
            installer.arg("REOPEN=1");
        }
        match installer.spawn() {
            Ok(_) => {
                self.state.send_replace(UpdateState::Installing(release));
                true
            }
            Err(e) => {
                log::warn!("install failed: {e}");
                false
            }
        }
    }

    /// Called when the app is closing: installs a downloaded update, if updates are automatic.
    pub fn install_on_exit(&self) {
        if Self::automatic() && self.prefs.get().auto_update {
            self.install(false);
        }
    }
}

/// The release as the app can use it, or None when it is a draft or pre-release, its tag is not
/// a version, or its installer and checksum are not attached yet.
fn to_release(release: GitHubRelease) -> Option<Release> {
    if release.draft || release.prerelease {
        return None;
    }
    version_code(&release.tag_name)?;
    // One per language, which only the installer's own pages show: any of them updates the app.
    let installer = release.assets.iter().find(|a| a.name.ends_with(".msi"))?;
    let checksum = release.assets.iter().find(|a| a.name == format!("{}.sha256", installer.name))?;
    Some(Release {
        version: release.tag_name.trim_start_matches('v').to_string(),
        notes: release_notes(release.body.as_deref().unwrap_or_default()),
        installer_url: installer.browser_download_url.clone(),
        size: installer.size,
        checksum_url: checksum.browser_download_url.clone(),
    })
}

/// "v1.2.3" becomes 10203.
fn version_code(tag: &str) -> Option<u32> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^v?(\d{1,2})\.(\d{1,2})\.(\d{1,2})$").unwrap());
    let parts = VERSION.captures(tag.trim())?;
    Some((1..=3).filter_map(|i| parts[i].parse::<u32>().ok()).fold(0, |code, part| code * 100 + part))
}

/// The bullet points of a changelog written by Release Please, as plain text: links keep their
/// label, commit hashes go away.
fn release_notes(markdown: &str) -> Vec<String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
    static COMMIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(\s*[0-9a-f]{7,40}\s*\)").unwrap());
    markdown
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("* ").or_else(|| l.strip_prefix("- ")))
        .map(|l| COMMIT.replace_all(&LINK.replace_all(l, "$1"), "").replace("**", "").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Hex SHA-256 from a `sha256sum` line such as "ab12…  Muteify-1.2.3.msi".
fn parse_checksum(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?.to_lowercase();
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

fn sha256(file: &Path) -> std::io::Result<String> {
    let mut digest = Sha256::new();
    std::io::copy(&mut std::fs::File::open(file)?, &mut digest)?;
    Ok(digest.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_versions() {
        assert_eq!(version_code("v1.2.3"), Some(10203));
        assert!(version_code("0.24.0") > version_code("0.23.1"));
        assert_eq!(version_code("nightly"), None);
    }

    #[test]
    fn reads_notes_and_checksums() {
        let notes = release_notes("### Features\n\n* **player:** share ([894c122](https://x/y))\n* fix [#3](https://z)\n");
        assert_eq!(notes, ["player: share", "fix #3"]);
        let hash = "AB".repeat(32);
        assert_eq!(parse_checksum(&format!("{hash}  f.exe")), Some(hash.to_lowercase()));
        assert_eq!(parse_checksum("not a hash"), None);
    }

    #[test]
    fn needs_installer_and_checksum() {
        let release = |names: &[&str]| GitHubRelease {
            tag_name: "v9.0.0".into(),
            body: None,
            draft: false,
            prerelease: false,
            assets: names.iter().map(|n| Asset { name: n.to_string(), browser_download_url: n.to_string(), size: 1 }).collect(),
        };
        assert!(to_release(release(&["Muteify-9.0.0.apk", "Muteify-9.0.0.apk.sha256"])).is_none());
        assert!(to_release(release(&["Muteify-9.0.0-en-US.msi"])).is_none());
        assert!(to_release(release(&["Muteify-9.0.0-en-US.msi", "Muteify-9.0.0-en-US.msi.sha256"])).is_some());
    }
}
