//! Offline playlists. Marking a playlist ([`Downloads::keep`]) is all the UI does: every song
//! of every kept playlist gets a row in `downloads`, a background run fetches the queued ones,
//! and songs no kept playlist holds any more are deleted, files included. Songs added to a
//! kept playlist later download by themselves.

use futures_util::future::join_all;
use rusqlite::{params, Row};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::{watch, Notify};

use super::matching::Matching;
use crate::core::db::{first, rows, Db};
use crate::core::prefs::PrefsStore;
use crate::core::{http, now_ms, rt};

/// Download quality, as the Opus bitrate aimed at. YouTube offers about 50, 70 and 130-160
/// kbps. The position in [`Quality::ALL`] is stored, so entries are only added at the end.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Quality {
    Low,
    Normal,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Normal, Quality::High];
    fn kbps(self) -> i64 {
        match self {
            Quality::Low => 50,
            Quality::Normal => 70,
            Quality::High => 160,
        }
    }
    /// String resource with its name; `<key>_desc` describes it.
    pub fn key(self) -> &'static str {
        match self {
            Quality::Low => "download_quality_low",
            Quality::Normal => "download_quality_normal",
            Quality::High => "download_quality_high",
        }
    }
    /// Rough size of `duration_ms` of audio at this quality, for the choice dialog.
    pub fn estimate_bytes(self, duration_ms: i64) -> i64 {
        self.kbps() * 1000 / 8 * (duration_ms / 1000)
    }
    fn from_stored(index: i64) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or(Quality::Normal)
    }
}

/// How far a kept playlist is from being fully on this computer.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PlaylistStatus {
    /// The user asked to keep this playlist offline.
    pub kept: bool,
    pub quality: Option<Quality>,
    pub total: i64,
    pub done: i64,
    /// Songs with no match on YouTube Music, or that failed every try.
    pub failed: i64,
    pub bytes: i64,
    /// 0..1, counting the part already fetched of the songs downloading now.
    pub progress: f64,
}

impl PlaylistStatus {
    pub fn downloading(&self) -> bool {
        self.kept && self.done + self.failed < self.total
    }
    pub fn complete(&self) -> bool {
        self.kept && self.total > 0 && self.done + self.failed >= self.total
    }
}

/// What downloads take, and each kept playlist's share as (id, name, songs, bytes); a song in
/// two playlists counts in both.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Storage {
    pub songs: i64,
    pub bytes: i64,
    pub free: i64,
    pub playlists: Vec<(i64, String, i64, i64)>,
}

/// One song's row.
#[derive(Clone, Debug)]
struct Download {
    track_id: i64,
    state: String,
    quality: i64,
    video_id: Option<String>,
    file_name: Option<String>,
    attempts: i64,
}

const COLUMNS: &str = "track_id, state, quality, video_id, file_name, attempts";

fn download(r: &Row) -> rusqlite::Result<Download> {
    Ok(Download {
        track_id: r.get(0)?,
        state: r.get(1)?,
        quality: r.get(2)?,
        video_id: r.get(3)?,
        file_name: r.get(4)?,
        attempts: r.get(5)?,
    })
}

const PARALLEL: usize = 3;
const MAX_ATTEMPTS: i64 = 3;

pub struct Downloads {
    db: Arc<Db>,
    prefs: Arc<PrefsStore>,
    matching: Arc<Matching>,
    /// The app's own folder, used until the user picks another.
    default_directory: PathBuf,
    directory: RwLock<PathBuf>,
    running: AtomicBool,
    again: Notify,
    /// Bytes done and expected of the songs downloading now, by track. Kept out of the
    /// database, which would otherwise make every screen read its data again.
    progress: watch::Sender<HashMap<i64, (i64, i64)>>,
    files: Mutex<()>,
}

impl Downloads {
    pub fn new(db: Arc<Db>, prefs: Arc<PrefsStore>, matching: Arc<Matching>, default_directory: PathBuf) -> Arc<Self> {
        let directory = prefs.get().download_dir.unwrap_or_else(|| default_directory.clone());
        let _ = std::fs::create_dir_all(&directory);
        Arc::new(Self {
            db,
            prefs,
            matching,
            default_directory,
            directory: RwLock::new(directory),
            running: AtomicBool::new(false),
            again: Notify::new(),
            progress: watch::Sender::default(),
            files: Mutex::new(()),
        })
    }

    /// Where downloaded songs are.
    pub fn directory(&self) -> PathBuf {
        self.directory.read().unwrap().clone()
    }

    /// Keeps downloads in a `Muteify` folder inside `parent`, or in the app's own folder when
    /// None, and takes the songs already downloaded there. On failure nothing changes. Copying
    /// to another disk takes a while, so it must not run on the UI's thread.
    pub fn move_to(&self, parent: Option<&Path>) -> std::io::Result<()> {
        let target = match parent {
            None => self.default_directory.clone(),
            Some(p) if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(FOLDER)) => p.to_path_buf(),
            Some(p) => p.join(FOLDER),
        };
        // Held to the end: a song that finishes meanwhile waits, then goes to the new folder.
        let _lock = self.files.lock().unwrap();
        let old = self.directory();
        std::fs::create_dir_all(&target)?;
        if target.canonicalize()? != old.canonicalize().unwrap_or_default() {
            let probe = target.join(".muteify-test");
            std::fs::write(&probe, b"")?;
            std::fs::remove_file(probe)?;
            let copied = move_songs(&old, &target)?;
            *self.directory.write().unwrap() = target.clone();
            for file in copied {
                if let Err(e) = std::fs::remove_file(&file) {
                    log::warn!("could not delete {}: {e}", file.display());
                }
            }
            // Only goes when nothing else is in it.
            let _ = std::fs::remove_dir(&old);
        }
        self.prefs.edit(|p| p.download_dir = (target != self.default_directory).then_some(target));
        Ok(())
    }

    /// Starts following kept playlists; call once, at app start.
    pub fn start(self: &Arc<Self>) {
        // A run stopped mid-song (the app closed) left it marked as downloading.
        let _ = self.db.write(|c| c.execute("UPDATE downloads SET state = 'queued' WHERE state = 'downloading'", []));
        let this = self.clone();
        rt::spawn(async move {
            let mut revision = this.db.watch();
            let mut seen: Option<Vec<(i64, i64)>> = None;
            loop {
                revision.borrow_and_update();
                match this.wanted() {
                    Ok(wanted) if seen.as_ref() != Some(&wanted) => {
                        if let Err(e) = this.reconcile(&wanted) {
                            log::warn!("could not update downloads: {e}");
                        }
                        seen = Some(wanted);
                        this.schedule();
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("could not read kept playlists: {e}"),
                }
                if revision.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    pub fn progress(&self) -> watch::Receiver<HashMap<i64, (i64, i64)>> {
        self.progress.subscribe()
    }

    /// Keeps the playlist offline. Asking again is how failed songs get another chance.
    pub fn keep(self: &Arc<Self>, playlist: i64, quality: Quality) -> rusqlite::Result<()> {
        self.db.write(|c| {
            c.execute(
                "INSERT OR REPLACE INTO playlist_downloads (playlist_id, quality, created_at) VALUES (?, ?, ?)",
                params![playlist, Quality::ALL.iter().position(|q| *q == quality).unwrap_or(1) as i64, now_ms()],
            )?;
            c.execute(
                "UPDATE downloads SET state = 'queued', attempts = 0 WHERE state = 'failed' \
                 AND track_id IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = ?)",
                [playlist],
            )
        })?;
        self.schedule();
        Ok(())
    }
    /// Stops keeping the playlist; its songs' files go unless another kept playlist has them.
    pub fn forget(&self, playlist: i64) -> rusqlite::Result<()> {
        self.db.write(|c| c.execute("DELETE FROM playlist_downloads WHERE playlist_id = ?", [playlist]).map(|_| ()))
    }
    pub fn forget_all(&self) -> rusqlite::Result<()> {
        self.db.write(|c| c.execute("DELETE FROM playlist_downloads", []).map(|_| ()))
    }

    pub fn status(&self, playlist: i64) -> rusqlite::Result<PlaylistStatus> {
        let live = self.progress.borrow().clone();
        self.db.read(|c| {
            let kept = first(c, "SELECT quality FROM playlist_downloads WHERE playlist_id = ?", [playlist], |r| r.get::<_, i64>(0))?;
            let Some(quality) = kept else { return Ok(PlaylistStatus::default()) };
            let tracks: i64 = c.query_row(
                "SELECT COUNT(DISTINCT track_id) FROM playlist_tracks WHERE playlist_id = ?",
                [playlist],
                |r| r.get(0),
            )?;
            let found = rows(
                c,
                "SELECT track_id, state, bytes_done FROM downloads \
                 WHERE track_id IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = ?)",
                [playlist],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
            )?;
            let count = |state: &str| found.iter().filter(|(_, s, _)| s == state).count() as i64;
            let (total, done, failed) = (tracks.max(found.len() as i64), count("done"), count("failed"));
            let partial: f64 = found
                .iter()
                .filter(|(_, s, _)| s == "downloading")
                .filter_map(|(id, ..)| live.get(id))
                .filter(|(_, expected)| *expected > 0)
                .map(|(done, expected)| *done as f64 / *expected as f64)
                .sum();
            Ok(PlaylistStatus {
                kept: true,
                quality: Some(Quality::from_stored(quality)),
                total,
                done,
                failed,
                bytes: found.iter().filter(|(_, s, _)| s == "done").map(|(.., b)| b).sum(),
                progress: if total == 0 { 0.0 } else { (((done + failed) as f64 + partial) / total as f64).clamp(0.0, 1.0) },
            })
        })
    }
    /// Library tracks whose audio is on this computer.
    pub fn downloaded(&self) -> rusqlite::Result<HashSet<i64>> {
        self.db.read(|c| Ok(rows(c, "SELECT track_id FROM downloads WHERE state = 'done'", [], |r| r.get(0))?.into_iter().collect()))
    }
    pub fn storage(&self) -> rusqlite::Result<Storage> {
        let free = free_space(&self.directory());
        self.db.read(|c| {
            let (songs, bytes) = c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(bytes_done), 0) FROM downloads WHERE state = 'done'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let sql = "SELECT p.id, p.name, COUNT(d.track_id), COALESCE(SUM(d.bytes_done), 0) AS bytes \
                FROM playlist_downloads pd JOIN playlists p ON p.id = pd.playlist_id \
                LEFT JOIN (SELECT DISTINCT playlist_id, track_id FROM playlist_tracks) pt ON pt.playlist_id = p.id \
                LEFT JOIN downloads d ON d.track_id = pt.track_id AND d.state = 'done' GROUP BY p.id ORDER BY bytes DESC";
            let playlists = rows(c, sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(Storage { songs, bytes, free, playlists })
        })
    }
    /// The downloaded audio of a library track and the video it came from.
    pub fn find(&self, track_id: i64) -> Option<(PathBuf, Option<String>)> {
        let row = self.row(track_id).ok()??;
        let file = self.directory().join(row.file_name.filter(|_| row.state == "done")?);
        file.metadata().is_ok_and(|m| m.is_file() && m.len() > 0).then_some((file, row.video_id))
    }

    fn row(&self, track_id: i64) -> rusqlite::Result<Option<Download>> {
        self.db.read(|c| first(c, &format!("SELECT {COLUMNS} FROM downloads WHERE track_id = ?"), [track_id], download))
    }
    /// Songs of kept playlists, with the best quality asked for each.
    fn wanted(&self) -> rusqlite::Result<Vec<(i64, i64)>> {
        let sql = "SELECT pt.track_id, MAX(pd.quality) FROM playlist_tracks pt \
            JOIN playlist_downloads pd ON pd.playlist_id = pt.playlist_id GROUP BY pt.track_id ORDER BY pt.track_id";
        self.db.read(|c| rows(c, sql, [], |r| Ok((r.get(0)?, r.get(1)?))))
    }

    /// Brings the rows (and files) in line with what kept playlists hold.
    fn reconcile(&self, wanted: &[(i64, i64)]) -> rusqlite::Result<()> {
        let quality: HashMap<i64, i64> = wanted.iter().copied().collect();
        let existing = self.db.read(|c| rows(c, &format!("SELECT {COLUMNS} FROM downloads"), [], download))?;
        let known: HashSet<i64> = existing.iter().map(|d| d.track_id).collect();
        let added: Vec<&(i64, i64)> = wanted.iter().filter(|(id, _)| !known.contains(id)).collect();
        let unwanted: Vec<i64> = existing.iter().map(|d| d.track_id).filter(|id| !quality.contains_key(id)).collect();
        let changed: Vec<(i64, i64)> = existing
            .iter()
            .filter(|d| d.state != "done")
            .filter_map(|d| quality.get(&d.track_id).filter(|q| **q != d.quality).map(|q| (d.track_id, *q)))
            .collect();
        if !(added.is_empty() && unwanted.is_empty() && changed.is_empty()) {
            let now = now_ms();
            self.db.write(|c| {
                for (i, (id, quality)) in added.iter().enumerate() {
                    c.execute(
                        "INSERT OR IGNORE INTO downloads (track_id, state, quality, bytes_done, bytes_total, bitrate_kbps, attempts, created_at) \
                         VALUES (?, 'queued', ?, 0, 0, 0, 0, ?)",
                        params![id, quality, now + i as i64],
                    )?;
                }
                for (id, quality) in &changed {
                    c.execute("UPDATE downloads SET quality = ? WHERE track_id = ?", params![quality, id])?;
                }
                for id in &unwanted {
                    c.execute("DELETE FROM downloads WHERE track_id = ?", [id])?;
                }
                Ok(())
            })?;
        }
        self.delete_stray_files()
    }

    /// Files no row points at: removed songs, and partial files of songs no longer wanted. The
    /// folder may be the user's, so anything not named like a download stays.
    fn delete_stray_files(&self) -> rusqlite::Result<()> {
        let _lock = self.files.lock().unwrap();
        let all = self.db.read(|c| rows(c, &format!("SELECT {COLUMNS} FROM downloads"), [], download))?;
        let finished: HashSet<&str> = all.iter().filter_map(|d| d.file_name.as_deref()).collect();
        let pending: HashSet<String> = all.iter().filter(|d| d.state != "done").map(|d| d.track_id.to_string()).collect();
        for entry in std::fs::read_dir(self.directory()).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_download(&name) {
                continue;
            }
            let part = name.ends_with(".part") && name.split('.').next().is_some_and(|id| pending.contains(id));
            if !finished.contains(name.as_str()) && !part {
                if let Err(e) = std::fs::remove_file(entry.path()) {
                    log::warn!("could not delete {name}: {e}");
                }
            }
        }
        Ok(())
    }

    /// Runs the queue in the background, on unmetered networks only if the user asked so.
    pub fn schedule(self: &Arc<Self>) {
        self.again.notify_one();
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let this = self.clone();
        rt::spawn(async move {
            while this.pending() > 0 {
                if this.prefs.get().download_wifi_only && network_is_metered() {
                    // Looked at again in a minute, or as soon as the setting changes.
                    let _ = tokio::time::timeout(Duration::from_secs(60), this.again.notified()).await;
                    continue;
                }
                join_all((0..PARALLEL).map(|_| this.work())).await;
            }
            this.running.store(false, Ordering::Release);
            // A song queued between the last look and the line above.
            if this.pending() > 0 {
                this.schedule();
            }
        });
    }

    fn pending(&self) -> i64 {
        let sql = "SELECT COUNT(*) FROM downloads WHERE state IN ('queued', 'downloading')";
        self.db.read(|c| c.query_row(sql, [], |r| r.get(0))).unwrap_or(0)
    }

    /// Takes songs off the queue until none is left.
    async fn work(&self) {
        loop {
            if self.prefs.get().download_wifi_only && network_is_metered() {
                return;
            }
            let claimed = self.db.write(|c| {
                let sql = format!("SELECT {COLUMNS} FROM downloads WHERE state = 'queued' ORDER BY created_at, track_id LIMIT 1");
                let next = first(c, &sql, [], download)?;
                if let Some(d) = &next {
                    c.execute("UPDATE downloads SET state = 'downloading' WHERE track_id = ?", [d.track_id])?;
                }
                Ok(next)
            });
            let Ok(Some(row)) = claimed else { return };
            match self.download(&row).await {
                Ok(true) => {}
                Ok(false) => self.fail(row.track_id, true),
                Err(e) => {
                    log::warn!("download of track {} failed (try {}): {e}", row.track_id, row.attempts + 1);
                    self.fail(row.track_id, row.attempts + 1 >= MAX_ATTEMPTS);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
            self.progress.send_modify(|p| {
                p.remove(&row.track_id);
            });
        }
    }

    fn fail(&self, track_id: i64, for_good: bool) {
        let state = if for_good { "failed" } else { "queued" };
        let sql = "UPDATE downloads SET state = ?, attempts = attempts + 1 WHERE track_id = ?";
        let _ = self.db.write(|c| c.execute(sql, params![state, track_id]));
    }

    /// Fetches one song; false when no video of it can be downloaded.
    async fn download(&self, row: &Download) -> anyhow::Result<bool> {
        let id = row.track_id;
        let quality = Quality::from_stored(row.quality);
        let Some(mut video) = self.matching.video_for(id, &[]).await? else { return Ok(false) };
        let mut stream = find_stream(&video, quality).await?;
        if stream.is_none() {
            // Blocked or removed video: the next best match may play.
            let Some(other) = self.matching.video_for(id, &[video.clone()]).await? else { return Ok(false) };
            video = other;
            stream = find_stream(&video, quality).await?;
        }
        let Some(mut stream) = stream else { return Ok(false) };
        let part = self.directory().join(format!("{id}.{}.{}.part", stream.kbps, stream.extension));
        let mut size = self.fetch(id, &stream, &part).await?;
        if size.is_none() {
            // Stream URLs last some hours; a resumed download may hold an old one.
            stream = find_stream(&video, quality).await?.ok_or_else(|| anyhow::anyhow!("stream is gone"))?;
            size = self.fetch(id, &stream, &part).await?;
        }
        let size = size.ok_or_else(|| anyhow::anyhow!("stream refused"))?;
        let name = format!("{id}.{}", stream.extension);
        let _lock = self.files.lock().unwrap();
        // Read under the lock: the folder may have changed since the download began.
        let target = self.directory().join(&name);
        if std::fs::rename(&part, &target).is_err() {
            std::fs::copy(&part, &target)?;
            let _ = std::fs::remove_file(&part);
        }
        self.db.write(|c| {
            c.execute(
                "UPDATE downloads SET state = 'done', video_id = ?, file_name = ?, bytes_done = ?, bytes_total = ?, \
                 bitrate_kbps = ?, completed_at = ? WHERE track_id = ?",
                params![video, name, size, size, stream.kbps, now_ms(), id],
            )
        })?;
        // Removed from every kept playlist while it downloaded.
        if self.row(id)?.is_none() {
            let _ = std::fs::remove_file(target);
        }
        Ok(true)
    }

    /// Fetches the stream in 1 MiB requests, appending to `target`. YouTube serves its streams
    /// fast in pieces but slows down a single long request, and pieces let a stopped download
    /// resume where it was. None when the URL stopped working.
    async fn fetch(&self, track_id: i64, stream: &Stream, target: &Path) -> anyhow::Result<Option<i64>> {
        const CHUNK: i64 = 1 << 20;
        let mut file = tokio::fs::OpenOptions::new().create(true).append(true).open(target).await?;
        let mut done = file.metadata().await?.len() as i64;
        let mut total = stream.size;
        let mut reported = Instant::now();
        while done < total {
            let end = (done + CHUNK).min(total) - 1;
            let mut response = http::client().get(&stream.url).header("Range", format!("bytes={done}-{end}")).send().await?;
            match response.status().as_u16() {
                206 => {}
                // Whole file in one answer: start the file over.
                200 => {
                    file.set_len(0).await?;
                    done = 0;
                    total = response.content_length().map_or(total, |l| l as i64);
                }
                // Asked past the end: the file is already complete.
                416 if done > 0 => break,
                403 | 410 => return Ok(None),
                code => anyhow::bail!("stream answered HTTP {code}"),
            }
            while let Some(bytes) = response.chunk().await? {
                file.write_all(&bytes).await?;
                done += bytes.len() as i64;
                if reported.elapsed() > Duration::from_millis(400) {
                    reported = Instant::now();
                    self.progress.send_modify(|p| {
                        p.insert(track_id, (done, total.max(done)));
                    });
                }
            }
        }
        file.flush().await?;
        Ok(Some(done))
    }
}

/// The folder made inside the one the user picks.
const FOLDER: &str = "Muteify";

/// Whether a file name is one a download gets: "12.webm", "12.m4a" or "12.130.webm.part".
fn is_download(name: &str) -> bool {
    let finished = name.strip_suffix(".part").unwrap_or(name);
    let Some((id, _)) = name.split_once('.') else { return false };
    id.parse::<i64>().is_ok() && (finished.ends_with(".webm") || finished.ends_with(".m4a"))
}

/// Takes the finished songs of `from` to `to`. Returns the ones that had to be copied (another
/// disk), still in `from`. When one fails, the ones before it go back.
fn move_songs(from: &Path, to: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut copied: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let name = entry.file_name();
        // Partial files stay: one may be downloading now.
        if !name.to_str().is_some_and(|n| is_download(n) && !n.ends_with(".part")) {
            continue;
        }
        let (old, new) = (entry.path(), to.join(&name));
        if std::fs::rename(&old, &new).is_ok() {
            moved.push((old, new));
            continue;
        }
        if let Err(e) = std::fs::copy(&old, &new) {
            let _ = std::fs::remove_file(&new);
            for (old, new) in moved {
                let _ = std::fs::rename(new, old);
            }
            for (_, new) in copied {
                let _ = std::fs::remove_file(new);
            }
            return Err(e);
        }
        copied.push((old, new));
    }
    Ok(copied.into_iter().map(|(old, _)| old).collect())
}

/// A YouTube audio-only stream, ready to be fetched with range requests.
struct Stream {
    url: String,
    /// "webm" (Opus) or "m4a" (AAC).
    extension: &'static str,
    kbps: i64,
    size: i64,
}

/// The audio stream of a video, None when YouTube does not let it play. Asks the way the
/// Android app does, through NewPipeExtractor 0.27.1 (`YoutubeStreamHelper`): as YouTube's
/// visionOS app, whose answers carry plain URLs, with a visitor id got right before. When
/// YouTube changes, see what a newer NewPipeExtractor does and update this.
/// The URLs expire after some hours, so they are asked for right before a download starts.
async fn find_stream(video: &str, quality: Quality) -> anyhow::Result<Option<Stream>> {
    const AGENT: &str = "com.google.visionos.youtube/1.04(RealityDevice17,1; U; CPU visionOS 26_6_0 like Mac OS X; BR)";
    let headers = [("User-Agent", AGENT), ("X-Goog-Api-Format-Version", "2")];
    let mut body = json!({
        "context": {
            "client": {
                "clientName": "VISIONOS", "clientVersion": "1.04", "clientScreen": "WATCH", "platform": "MOBILE",
                "deviceMake": "Apple", "deviceModel": "RealityDevice17,1", "osName": "visionOS", "osVersion": "26.6.0.23O770",
                "hl": "pt-BR", "gl": "BR", "utcOffsetMinutes": 0,
            },
            "request": { "internalExperimentFlags": [], "useSsl": true },
            "user": { "lockedSafetyMode": false },
        },
    });
    let visitor = ask_youtube("https://www.youtube.com/youtubei/v1/visitor_id?prettyPrint=false", &body, &headers).await?;
    let visitor = visitor.pointer("/responseContext/visitorData").and_then(Value::as_str).filter(|v| !v.is_empty());
    body["context"]["client"]["visitorData"] = json!(visitor.ok_or_else(|| anyhow::anyhow!("YouTube gave no visitor id"))?);

    let playback = nonce(16);
    body["videoId"] = json!(video);
    body["cpn"] = json!(playback);
    body["contentCheckOk"] = json!(true);
    body["racyCheckOk"] = json!(true);
    let url = format!("https://youtubei.googleapis.com/youtubei/v1/player?prettyPrint=false&t={}&id={video}", nonce(12));
    let answer = ask_youtube(&url, &body, &headers).await?;
    let playability = &answer["playabilityStatus"];
    let reason = playability["reason"].as_str().unwrap_or_default();
    match playability["status"].as_str() {
        None | Some("OK") => {}
        // "Confirm you're not a bot" is YouTube refusing this moment, not a missing video.
        Some("LOGIN_REQUIRED") if reason.contains("a bot") || reason.contains("robô") => {
            anyhow::bail!("YouTube asks to sign in")
        }
        Some(status) => {
            log::warn!("video {video} unavailable: {status}: {reason}");
            return Ok(None);
        }
    }
    let answered = answer.pointer("/videoDetails/videoId").and_then(Value::as_str);
    anyhow::ensure!(answered == Some(video), "YouTube answered for another video");
    Ok(pick(&answer, quality).map(|s| Stream { url: format!("{}&cpn={playback}", s.url), ..s }))
}

async fn ask_youtube(url: &str, body: &Value, headers: &[(&str, &str)]) -> anyhow::Result<Value> {
    let response = http::post_json(url, body, headers).await?;
    anyhow::ensure!(response.code == 200, "YouTube answered {}", response.code);
    Ok(serde_json::from_str(&response.body)?)
}

/// Random characters, as YouTube's apps mark each playback with.
fn nonce(length: usize) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    (0..length).map(|_| ALPHABET[rand::random::<u8>() as usize % ALPHABET.len()] as char).collect()
}

/// The stream closest to the bitrate asked for, in the video's original language. Opus is
/// preferred: at the same size it sounds better than AAC.
fn pick(answer: &Value, quality: Quality) -> Option<Stream> {
    let usable: Vec<(bool, Stream)> = answer
        .pointer("/streamingData/adaptiveFormats")?
        .as_array()?
        .iter()
        .filter_map(|f| {
            let mime = f["mimeType"].as_str().filter(|m| m.starts_with("audio/"))?;
            let original = f.get("audioTrack").is_none_or(|t| t["id"].as_str().is_some_and(|id| id.ends_with(".4")));
            let opus = mime.contains("webm");
            (original && f["isDrc"].as_bool() != Some(true)).then_some(())?;
            Some((
                opus,
                Stream {
                    url: f["url"].as_str()?.to_string(),
                    extension: if opus { "webm" } else { "m4a" },
                    kbps: f["averageBitrate"].as_i64().or(f["bitrate"].as_i64()).map_or(128, |b| b / 1000),
                    size: f["contentLength"].as_str()?.parse().ok()?,
                },
            ))
        })
        .collect();
    let any_opus = usable.iter().any(|(opus, _)| *opus);
    usable.into_iter().filter(|(opus, _)| *opus == any_opus).map(|(_, s)| s).min_by_key(|s| (s.kbps - quality.kbps()).abs())
}

fn free_space(directory: &Path) -> i64 {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `path` is null-terminated and outlives the call; `free` is a valid out pointer.
    let result = unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(windows::core::PCWSTR(path.as_ptr()), Some(&mut free), None, None)
    };
    if result.is_ok() { free as i64 } else { 0 }
}

/// Whether Windows marks the current connection as metered (a phone's hotspot, a data plan).
fn network_is_metered() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    let cost = || -> windows::core::Result<NetworkCostType> {
        NetworkInformation::GetInternetConnectionProfile()?.GetConnectionCost()?.NetworkCostType()
    };
    cost().is_ok_and(|cost| cost != NetworkCostType::Unrestricted && cost != NetworkCostType::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::library::Library;
    use crate::model::{ImportedTrack, Provider};

    #[test]
    fn picks_the_closest_opus() {
        let format = |mime: &str, bitrate: i64| json!({ "mimeType": mime, "averageBitrate": bitrate, "url": "u", "contentLength": "10" });
        let answer = json!({ "streamingData": { "adaptiveFormats": [
            format("video/mp4", 1), format("audio/mp4; codecs", 70_000), format("audio/webm; codecs", 46_000), format("audio/webm; codecs", 129_000),
        ] } });
        let kbps = |q| pick(&answer, q).map(|s| (s.kbps, s.extension)).unwrap();
        assert_eq!(kbps(Quality::Low), (46, "webm"));
        assert_eq!(kbps(Quality::High), (129, "webm"));
    }

    #[test]
    fn moves_only_its_own_files() {
        let dir = std::env::temp_dir().join(format!("muteify-move-{}", now_ms()));
        let (own, picked) = (dir.join("own"), dir.join("Songs"));
        let inside = picked.join(FOLDER);
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let prefs = Arc::new(PrefsStore::open(dir.join("prefs.json")));
        let db = Arc::new(Db::in_memory());
        let downloads = Downloads::new(db.clone(), prefs.clone(), Matching::new(Library::new(db)), own.clone());
        std::fs::write(own.join("7.webm"), b"song").unwrap();
        std::fs::write(own.join("notes.txt"), b"mine").unwrap();
        std::fs::write(inside.join("My song.m4a"), b"mine").unwrap();

        downloads.move_to(Some(&picked)).unwrap();
        assert_eq!((downloads.directory(), prefs.get().download_dir), (inside.clone(), Some(inside.clone())));
        assert!(inside.join("7.webm").exists() && !own.join("7.webm").exists() && own.join("notes.txt").exists());
        // Picking the folder itself does not make another inside it.
        downloads.move_to(Some(&inside)).unwrap();
        assert_eq!(downloads.directory(), inside);
        // No row points at 7.webm: it goes; the user's own file stays.
        downloads.delete_stray_files().unwrap();
        assert!(!inside.join("7.webm").exists() && inside.join("My song.m4a").exists());

        downloads.move_to(None).unwrap();
        assert_eq!((downloads.directory(), prefs.get().download_dir), (own, None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Downloads a real song; run with `cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_download() {
        let _ = simplelog::SimpleLogger::init(log::LevelFilter::Warn, simplelog::Config::default());
        let dir = std::env::temp_dir().join(format!("muteify-test-{}", now_ms()));
        let db = Arc::new(Db::in_memory());
        let library = Library::new(db.clone());
        let playlist = library.create_playlist("P").unwrap();
        let track = ImportedTrack {
            title: "Never Gonna Give You Up".into(),
            artist: "Rick Astley".into(),
            provider: Some(Provider::YouTube),
            external_id: Some("dQw4w9WgXcQ".into()),
            ..Default::default()
        };
        library.add_imported_to_playlist(playlist, &track).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let prefs = Arc::new(PrefsStore::open(dir.join("prefs.json")));
        let downloads = Downloads::new(db, prefs, Matching::new(library.clone()), dir.join("files"));
        downloads.start();
        downloads.keep(playlist, Quality::Low).unwrap();
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if downloads.status(playlist).unwrap().complete() {
                break;
            }
        }
        let status = downloads.status(playlist).unwrap();
        assert_eq!((status.done, status.failed), (1, 0));
        let id = library.playlist_entries(playlist).unwrap()[0].track.id;
        let (file, _) = downloads.find(id).unwrap();
        assert!(file.metadata().unwrap().len() > 1_000_000);
        downloads.forget(playlist).unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!file.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
