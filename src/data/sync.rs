//! Reads a saved playlist from its source again. Opening a playlist checks it at most once
//! every 15 minutes and, when the source changed, only reports it until the user asks to
//! update; the refresh button checks and applies at once. Applying keeps the songs the user
//! added where they are. Nothing is stored about the sync itself.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

use super::library::{Library, SyncChange};
use super::links;
use super::matching::Matching;
use crate::core::{rt, strings::t, user_message};
use crate::model::{ImportedPlaylist, Provider};

const AUTO_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// Longest a resync may run before it is given up and reported as failed.
const TIMEOUT: Duration = Duration::from_secs(90);

/// What the last resync of a playlist did.
#[derive(Clone, PartialEq, Debug)]
pub enum SyncStatus {
    Running,
    UpToDate,
    Updated(SyncChange),
    /// The source changed; nothing is applied until the user asks.
    Pending(SyncChange),
    Failed(String),
}

#[derive(Default)]
struct Checks {
    last: HashMap<i64, Instant>,
    /// What the source listed at the last check that found changes.
    fetched: HashMap<i64, ImportedPlaylist>,
}

pub struct Sync {
    library: Library,
    matching: Arc<Matching>,
    statuses: watch::Sender<HashMap<i64, SyncStatus>>,
    checks: Mutex<Checks>,
}

impl Sync {
    pub fn new(matching: Arc<Matching>) -> Arc<Self> {
        Arc::new(Self {
            library: matching.library().clone(),
            matching,
            statuses: watch::Sender::default(),
            checks: Mutex::default(),
        })
    }
    pub fn watch(&self) -> watch::Receiver<HashMap<i64, SyncStatus>> {
        self.statuses.subscribe()
    }

    /// Checks the source when opening the playlist, unless it was checked a moment ago.
    pub fn check_if_stale(self: &Arc<Self>, playlist: i64) {
        let last = self.checks.lock().unwrap().last.get(&playlist).copied();
        if last.is_none_or(|at| at.elapsed() >= AUTO_INTERVAL) {
            let this = self.clone();
            self.launch(playlist, async move { this.read(playlist, false).await });
        }
    }

    /// Reads the source now and applies what changed.
    pub fn sync(self: &Arc<Self>, playlist: i64) {
        let this = self.clone();
        self.launch(playlist, async move { this.read(playlist, true).await });
    }

    /// Applies the changes a check found, without reading the source again.
    pub fn apply(self: &Arc<Self>, playlist: i64) {
        let fetched = self.checks.lock().unwrap().fetched.get(&playlist).cloned();
        let Some(remote) = fetched else { return self.sync(playlist) };
        let this = self.clone();
        self.launch(playlist, async move { this.apply_remote(playlist, &remote) });
    }

    fn launch(self: &Arc<Self>, playlist: i64, work: impl Future<Output = anyhow::Result<SyncStatus>> + Send + 'static) {
        let started = self.statuses.send_if_modified(|s| s.insert(playlist, SyncStatus::Running) != Some(SyncStatus::Running));
        if !started {
            return;
        }
        self.checks.lock().unwrap().last.insert(playlist, Instant::now());
        let this = self.clone();
        rt::spawn(async move {
            let result = match tokio::time::timeout(TIMEOUT, work).await {
                Err(_) => SyncStatus::Failed(t("sync_error_timeout")),
                Ok(Err(e)) => {
                    log::warn!("sync of playlist {playlist} failed: {e}");
                    SyncStatus::Failed(user_message(&e, "sync_error_generic"))
                }
                Ok(Ok(status)) => status,
            };
            this.statuses.send_modify(|s| {
                s.insert(playlist, result);
            });
        });
    }

    async fn read(self: &Arc<Self>, playlist: i64, apply: bool) -> anyhow::Result<SyncStatus> {
        // Playlists made in Muteify have no source to read.
        let Some(url) = self.library.playlist_source_url(playlist)?.filter(|u| !u.trim().is_empty()) else {
            return Ok(SyncStatus::UpToDate);
        };
        let known = self.library.source_ids_with_artwork(Provider::Spotify)?;
        let remote = links::import(&links::parse(&url)?, &known).await?;
        // An empty answer is more likely a provider hiccup than a playlist emptied on purpose.
        if remote.tracks.is_empty() {
            return Ok(SyncStatus::Failed(t("sync_error_empty")));
        }
        if apply {
            return self.apply_remote(playlist, &remote);
        }
        let change = self.library.preview_resync(playlist, &remote.tracks)?;
        let mut checks = self.checks.lock().unwrap();
        Ok(match change {
            Some(change) => {
                checks.fetched.insert(playlist, remote);
                SyncStatus::Pending(change)
            }
            None => {
                checks.fetched.remove(&playlist);
                SyncStatus::UpToDate
            }
        })
    }

    fn apply_remote(self: &Arc<Self>, playlist: i64, remote: &ImportedPlaylist) -> anyhow::Result<SyncStatus> {
        self.checks.lock().unwrap().fetched.remove(&playlist);
        let Some(change) = self.library.resync(playlist, &remote.tracks, remote.artwork.as_deref())? else {
            return Ok(SyncStatus::UpToDate);
        };
        // A matching run already going would not see the new tracks; start another after it.
        let matching = self.matching.clone();
        rt::spawn(async move {
            let _ = matching.active().wait_for(|active| !active.contains(&playlist)).await;
            matching.match_playlist(playlist, false);
        });
        Ok(SyncStatus::Updated(change))
    }
}
