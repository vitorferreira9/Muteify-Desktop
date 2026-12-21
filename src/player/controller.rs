//! Queue and state of what plays. The sound comes from the web view: the official YouTube
//! embedded player, or an audio element for songs kept offline. Both live in `player.js`,
//! which takes [`Command`]s and answers with [`Event`]s; events of a song no longer current
//! are ignored.

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

use super::queue::{self, Origin, PlaybackState, QueueItem, Repeat, Shuffle, Status};
use crate::core::prefs::{loudness, PrefsStore};
use crate::core::rt::{self, Job};
use crate::core::{now_ms, strings::tf};
use crate::data::downloads::Downloads;
use crate::data::library::Library;
use crate::data::matching::Matching;
use crate::data::radio::Radio;

const RESTART_THRESHOLD_MS: i64 = 3_000;
const MAX_ALTERNATIVES: usize = 3;
const PREFETCH_AHEAD: usize = 2;
/// Time a loaded video has to start before the player is nudged.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// A stall shorter than this, once a song plays, is not shown as loading.
const STALL_SHOWN_AFTER: Duration = Duration::from_millis(1_200);
/// Songs left after the current one when autoplay adds more.
const AUTOPLAY_REMAINING: usize = 1;
const AUTOPLAY_BATCH: usize = 25;
/// List songs whose radio Smart Shuffle draws from.
const SMART_SEEDS: usize = 3;
/// Smart Shuffle adds one song after every this many of the list's.
const SMART_EVERY: usize = 3;
const SMART_MAX: usize = 40;
/// Longest wait for a song's video, both tries included.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(45);
const RESOLVE_RETRY_DELAY: Duration = Duration::from_millis(1_500);
/// Listening this long counts as a play, as on Spotify.
const PLAYED_AFTER_MS: i64 = 30_000;

/// What `player.js` is told to do. `token` names the load, and comes back in its events.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Command {
    Video { token: u64, id: String, start: f64, play: bool },
    File { token: u64, track: i64, start: f64, play: bool },
    Play,
    Pause,
    Seek { to: f64 },
    Stop,
    /// Throw the YouTube player away and build a new one.
    Rebuild,
    /// The gain of the sound, from 0 to 1.
    Volume { value: f64 },
    /// How fast the song plays; 1 is as it was recorded.
    Rate { value: f64 },
}

/// What `player.js` reports about the song named by `token`.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Event {
    pub token: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum EventKind {
    Playing,
    Paused,
    Buffering,
    Ended,
    /// Seconds.
    Time { at: f64, duration: f64 },
    /// YouTube's error code, or 0 for a broken file.
    Error { code: i64 },
}

/// Where the current song is.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Progress {
    pub position_ms: i64,
    pub duration_ms: i64,
}

/// The last session, kept on disk: opening the app picks up where the listener stopped.
#[derive(Serialize, Deserialize)]
struct Saved {
    queue: Vec<QueueItem>,
    index: usize,
    position_ms: i64,
    source: Option<String>,
    origin: Option<Origin>,
    shuffle: Shuffle,
    repeat: Repeat,
}

/// While the player follows the host of a jam.
struct Guest {
    /// The listener's own session, to give back when the jam is over.
    own: Option<Saved>,
    /// Paused here, though the jam goes on.
    away: bool,
    /// Where the songs this listener adds to the queue go.
    wishes: mpsc::UnboundedSender<QueueItem>,
}

/// What plays at one moment, for the jam.
pub struct OnAir {
    pub state: PlaybackState,
    pub progress: Progress,
    /// The video of the current song, once known.
    pub video: Option<String>,
    /// As a guest: paused here by the listener.
    pub away: bool,
}

#[derive(Default)]
struct Inner {
    guest: Option<Guest>,
    state: PlaybackState,
    progress: Progress,
    /// Queue order before shuffling, so turning shuffle off restores it.
    original: Vec<QueueItem>,
    /// The shuffle mode last chosen for each list, kept like Spotify does.
    modes: HashMap<String, Shuffle>,
    /// Names the song loaded in the web view; events with another token are old.
    token: u64,
    video: Option<String>,
    /// The current song plays from its downloaded file.
    local: bool,
    /// The loaded song reported it is playing at least once.
    started: bool,
    /// Queue entry for which the stuck player was already rebuilt once.
    rebuilt_for: Option<u64>,
    /// Queue entry already counted as a play.
    counted: Option<u64>,
    /// Videos that refused to play embedded, per track, so another match is tried.
    refused: HashMap<i64, Vec<String>>,
    /// Video the last suggestions came from, so the same radio is not asked for twice.
    extended_from: Option<String>,
    resolve: Job,
    start_watch: Job,
    stall: Job,
    extend: Job,
    smart: Job,
    prefetch: Job,
    sleep: Job,
}

pub struct Player {
    inner: Mutex<Inner>,
    state: watch::Sender<PlaybackState>,
    progress: watch::Sender<Progress>,
    modes: watch::Sender<HashMap<String, Shuffle>>,
    commands: mpsc::UnboundedSender<Command>,
    library: Library,
    matching: Arc<Matching>,
    radio: Arc<Radio>,
    downloads: Arc<Downloads>,
    prefs: Arc<PrefsStore>,
    dir: PathBuf,
}

impl Player {
    /// The player and the commands it gives, for the web view to follow.
    pub fn new(
        matching: Arc<Matching>,
        radio: Arc<Radio>,
        downloads: Arc<Downloads>,
        prefs: Arc<PrefsStore>,
        dir: PathBuf,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Command>) {
        let (commands, receiver) = mpsc::unbounded_channel();
        let player = Arc::new(Self {
            inner: Mutex::default(),
            state: watch::Sender::default(),
            progress: watch::Sender::default(),
            modes: watch::Sender::default(),
            commands,
            library: matching.library().clone(),
            matching,
            radio,
            downloads,
            prefs,
            dir,
        });
        player.restore();
        player.clone().save_changes();
        (player, receiver)
    }

    pub fn watch(&self) -> watch::Receiver<PlaybackState> {
        self.state.subscribe()
    }
    pub fn progress(&self) -> watch::Receiver<Progress> {
        self.progress.subscribe()
    }
    pub fn modes(&self) -> watch::Receiver<HashMap<String, Shuffle>> {
        self.modes.subscribe()
    }
    pub fn state(&self) -> PlaybackState {
        self.state.borrow().clone()
    }

    /// Runs `f` on the state and publishes what it changed.
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let result = f(&mut inner);
        self.state.send_if_modified(|s| replace(s, &inner.state));
        self.progress.send_if_modified(|p| replace(p, &inner.progress));
        self.modes.send_if_modified(|m| replace(m, &inner.modes));
        result
    }
    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    // ---- What the screens ask for ----

    /// Starts `queue` at `start`. Choosing the song that already plays from the same `source`
    /// does not restart it: it resumes if paused and opens Now Playing.
    pub fn play(self: &Arc<Self>, queue: Vec<QueueItem>, start: usize, source: Option<String>, origin: Option<Origin>) {
        if queue.is_empty() {
            return;
        }
        let start = start.min(queue.len() - 1);
        self.with(|i| {
            if refused(i) {
                return;
            }
            let same = source.is_some() && i.state.source == source && i.state.current().is_some_and(|c| c.same_song(&queue[start]));
            if same {
                self.resume_inner(i);
                i.state.expand_request += 1;
                return;
            }
            i.original = queue.clone();
            i.extend.cancel();
            i.smart.cancel();
            i.extended_from = None;
            // Each list comes back the way it was last played; a lone song keeps the mode in use.
            let mode = match &source {
                Some(source) => i.modes.get(source).copied().unwrap_or_default(),
                None => i.state.shuffle,
            };
            i.state = PlaybackState {
                queue: Arc::new(queue),
                index: start,
                repeat: i.state.repeat,
                source,
                origin,
                session: i.state.session + 1,
                expand_request: i.state.expand_request,
                sleep_at: i.state.sleep_at,
                sleep_at_end: i.state.sleep_at_end,
                refused: i.state.refused,
                ..Default::default()
            };
            self.apply_shuffle(i, mode);
            self.load(i, 0);
        });
    }
    /// Puts `item` right after the song playing now (`next`), or after what the user queued.
    /// With nothing playing, plays it.
    pub fn enqueue(self: &Arc<Self>, item: QueueItem, next: bool) {
        if let Some(wishes) = self.with(|i| i.guest.as_ref().map(|g| g.wishes.clone())) {
            let _ = wishes.send(item);
            return;
        }
        if self.state.borrow().current().is_none() {
            return self.play(vec![item], 0, None, None);
        }
        self.with(|i| {
            let uid = i.state.current().map(|c| c.uid);
            let mut queue = i.state.queue.to_vec();
            queue::insert(&mut queue, i.state.index + 1, item.clone(), next);
            i.state.queue = Arc::new(queue);
            let from = i.original.iter().position(|o| Some(o.uid) == uid).map_or(0, |p| p + 1);
            queue::insert(&mut i.original, from, item, next);
            self.prefetch(i);
        });
    }
    pub fn toggle(self: &Arc<Self>) {
        self.with(|i| match i.state.status {
            _ if i.guest.is_some() => self.step_away(i, None),
            Status::Playing | Status::Buffering => self.send(Command::Pause),
            Status::Paused | Status::Idle => self.resume_inner(i),
            Status::Resolving => {}
        });
    }
    pub fn resume(self: &Arc<Self>) {
        self.with(|i| if i.guest.is_some() { self.step_away(i, Some(false)) } else { self.resume_inner(i) });
    }
    fn resume_inner(self: &Arc<Self>, i: &mut Inner) {
        if i.state.is_playing() || i.state.status == Status::Resolving || i.state.current().is_none() {
            return;
        }
        if i.local || i.video.is_some() {
            self.send(Command::Play);
        } else {
            // Nothing loaded yet (a restored session): start where it was left.
            self.load(i, i.progress.position_ms);
        }
    }
    pub fn pause(&self) {
        self.with(|i| {
            if i.guest.is_some() {
                self.step_away(i, Some(true));
            } else if i.state.is_playing() {
                self.send(Command::Pause);
            }
        });
    }
    pub fn next(self: &Arc<Self>) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            self.next_inner(i);
        });
    }
    fn next_inner(self: &Arc<Self>, i: &mut Inner) {
        if i.state.has_next() {
            self.go_to(i, (i.state.index + 1) % i.state.queue.len());
        }
    }
    /// Previous song; past the first seconds it restarts the current one instead.
    /// `restart_first` false (the mini player's swipe) always goes back a song.
    pub fn previous(self: &Arc<Self>, restart_first: bool) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            if (restart_first && i.progress.position_ms > RESTART_THRESHOLD_MS) || i.state.index == 0 {
                self.seek_inner(i, 0);
            } else {
                self.go_to(i, i.state.index - 1);
            }
        });
    }
    pub fn skip_to(self: &Arc<Self>, index: usize) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            if index < i.state.queue.len() {
                self.go_to(i, index);
            }
        });
    }
    fn go_to(self: &Arc<Self>, i: &mut Inner, index: usize) {
        i.state.index = index;
        i.state.message = None;
        self.load(i, 0);
    }
    pub fn seek(&self, position_ms: i64) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            self.seek_inner(i, position_ms);
        });
    }
    fn seek_inner(&self, i: &mut Inner, position_ms: i64) {
        self.send(Command::Seek { to: position_ms as f64 / 1000.0 });
        i.progress.position_ms = position_ms;
    }
    pub fn stop(&self) {
        self.with(|i| {
            if i.guest.is_some() {
                return self.step_away(i, Some(true));
            }
            self.stop_inner(i);
        });
    }
    fn stop_inner(&self, i: &mut Inner) {
        self.send(Command::Stop);
        for job in [&mut i.resolve, &mut i.start_watch, &mut i.stall, &mut i.extend, &mut i.smart, &mut i.prefetch, &mut i.sleep] {
            job.cancel();
        }
        i.token += 1;
        i.video = None;
        i.local = false;
        i.extended_from = None;
        i.progress = Progress::default();
        i.state = PlaybackState { session: i.state.session, expand_request: i.state.expand_request, refused: i.state.refused, ..Default::default() };
    }
    pub fn set_volume(&self, level: f64) {
        let level = level.clamp(0.0, 1.0);
        self.prefs.edit(|p| p.volume_level = level);
        self.send(Command::Volume { value: loudness(level) });
    }

    /// The shuffle mode `source` starts with: what plays now if it is the queue, else its own.
    pub fn mode_for(state: &PlaybackState, modes: &HashMap<String, Shuffle>, source: &str) -> Shuffle {
        if state.is_from(source) { state.shuffle } else { modes.get(source).copied().unwrap_or_default() }
    }
    /// The next mode for the queue, remembered for its list.
    pub fn cycle_shuffle(self: &Arc<Self>) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            let mode = i.state.shuffle.next();
            if let Some(source) = i.state.source.clone() {
                remember(&mut i.modes, &source, mode);
            }
            self.apply_shuffle(i, mode);
        });
    }
    /// The shuffle button of a list's page: cycles the queue when the list is playing;
    /// otherwise only chooses how it plays next time.
    pub fn cycle_shuffle_for(self: &Arc<Self>, source: &str) {
        if self.state.borrow().is_from(source) {
            return self.cycle_shuffle();
        }
        self.with(|i| {
            let mode = i.modes.get(source).copied().unwrap_or_default().next();
            remember(&mut i.modes, source, mode);
        });
    }
    pub fn cycle_repeat(&self) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            i.state.repeat = match i.state.repeat {
                Repeat::Off => Repeat::All,
                Repeat::All => Repeat::One,
                Repeat::One => Repeat::Off,
            }
        });
    }
    pub fn move_in_queue(self: &Arc<Self>, from: usize, to: usize) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            if queue::move_entry(&mut i.state, from, to) {
                // Without shuffle the edited order is the order to come back to.
                if i.state.shuffle == Shuffle::Off {
                    i.original = i.state.queue.to_vec();
                }
                self.prefetch(i);
            }
        });
    }
    /// Removes a song to come or past; the current one cannot be removed while it plays.
    pub fn remove_from_queue(self: &Arc<Self>, index: usize) {
        self.with(|i| {
            if refused(i) {
                return;
            }
            if let Some(removed) = queue::remove(&mut i.state, index) {
                i.original.retain(|o| o.uid != removed.uid);
                self.prefetch(i);
            }
        });
    }

    /// Pauses after `minutes`; replaces any timer already set.
    pub fn sleep_in(self: &Arc<Self>, minutes: u64) {
        let this = self.clone();
        self.with(|i| {
            i.state.sleep_at = Some(now_ms() + minutes as i64 * 60_000);
            i.state.sleep_at_end = false;
            i.sleep.start(async move {
                tokio::time::sleep(Duration::from_secs(minutes * 60)).await;
                this.with(|i| i.state.sleep_at = None);
                this.pause();
            });
        });
    }
    /// Pauses when the song playing now ends (`true`), or turns the timer off.
    pub fn sleep_at_end(&self, on: bool) {
        self.with(|i| {
            i.sleep.cancel();
            i.state.sleep_at = None;
            i.state.sleep_at_end = on;
        });
    }

    // ---- Following the host of a jam (see `jam`) ----

    pub fn on_air(&self) -> OnAir {
        self.with(|i| OnAir {
            state: i.state.clone(),
            progress: i.progress,
            video: i.video.clone(),
            away: i.guest.as_ref().is_some_and(|g| g.away),
        })
    }

    /// Puts the listener's own session aside. Until [`Self::stop_following`], only the jam says
    /// what plays; the listener can pause here, and what they add to the queue goes to `wishes`.
    pub fn start_following(&self, wishes: mpsc::UnboundedSender<QueueItem>) {
        self.save();
        self.with(|i| {
            if i.guest.is_some() {
                return;
            }
            let own = saved(&i.state, i.progress);
            self.stop_inner(i);
            i.guest = Some(Guest { own, away: false, wishes });
        });
    }

    /// Gives the listener their own session back, paused.
    pub fn stop_following(&self) {
        self.with(|i| {
            let Some(guest) = i.guest.take() else { return };
            self.stop_inner(i);
            self.send(Command::Rate { value: 1.0 });
            if let Some(own) = guest.own {
                bring_back(i, own);
            }
        });
    }

    /// Shows the host's `songs`, the current one first, and loads it from `start_ms` when it is
    /// not the one here already. Without `start_ms` it stays quiet at `position_ms`.
    pub fn follow(self: &Arc<Self>, mut songs: Vec<QueueItem>, position_ms: i64, start_ms: Option<i64>) {
        self.with(|i| {
            if i.guest.is_none() {
                return;
            }
            // The ids these songs got in this library.
            for song in songs.iter_mut() {
                if let Some(known) = i.state.queue.iter().find(|q| q.uid == song.uid) {
                    song.track_id = known.track_id;
                }
            }
            let same = i.state.current().zip(songs.first()).is_some_and(|(a, b)| a.uid == b.uid && a.video_id == b.video_id);
            let duration = songs.first().and_then(|s| s.duration_ms).unwrap_or(0);
            i.state.queue = Arc::new(songs);
            i.state.index = 0;
            if same && (i.video.is_some() || i.local || i.state.status == Status::Resolving) {
                return;
            }
            i.state.message = None;
            if let (Some(start), Some(_)) = (start_ms, i.state.current()) {
                return self.load(i, start);
            }
            if i.local || i.video.is_some() {
                self.send(Command::Pause);
            }
            i.resolve.cancel();
            i.start_watch.cancel();
            i.token += 1;
            i.video = None;
            i.local = false;
            i.state.status = if i.state.current().is_some() { Status::Paused } else { Status::Idle };
            i.progress = Progress { position_ms, duration_ms: duration };
        });
    }
    /// Plays the current song from `position_ms`, or from where it is when None.
    pub fn follow_play(self: &Arc<Self>, position_ms: Option<i64>) {
        self.with(|i| {
            if i.guest.is_none() || i.state.current().is_none() {
                return;
            }
            if i.local || i.video.is_some() {
                if let Some(position) = position_ms {
                    self.seek_inner(i, position);
                }
                self.send(Command::Play);
            } else {
                self.load(i, position_ms.unwrap_or(i.progress.position_ms));
            }
        });
    }
    pub fn follow_pause(&self) {
        self.with(|i| {
            if i.guest.is_some() {
                self.send(Command::Pause);
            }
        });
    }
    pub fn follow_seek(&self, position_ms: i64) {
        self.with(|i| {
            if i.guest.is_some() {
                self.seek_inner(i, position_ms);
            }
        });
    }
    pub fn follow_rate(&self, rate: f64) {
        self.with(|i| {
            if i.guest.is_some() {
                self.send(Command::Rate { value: rate });
            }
        });
    }
    /// A guest pauses only here, and comes back to where the jam is; the jam itself does both.
    fn step_away(&self, i: &mut Inner, away: Option<bool>) {
        let playing = i.state.is_playing();
        let Some(guest) = i.guest.as_mut() else { return };
        let next = away.unwrap_or(!guest.away && playing);
        if guest.away == next && !next && !playing && i.state.message.is_none() {
            // The host paused: only the host can go on.
            i.state.refused += 1;
        }
        guest.away = next;
        if next {
            self.send(Command::Pause);
        } else {
            i.state.message = None;
        }
    }

    // ---- Loading a song ----

    /// Looks up the current song and plays it from `start_ms`.
    fn load(self: &Arc<Self>, i: &mut Inner, start_ms: i64) {
        let Some(item) = i.state.current().cloned() else { return };
        i.start_watch.cancel();
        i.stall.cancel();
        if i.local || i.video.is_some() {
            // The song before stops now, not when the next one is found.
            self.send(Command::Pause);
        }
        i.token += 1;
        i.video = None;
        i.local = false;
        i.started = false;
        i.counted = None;
        i.state.status = Status::Resolving;
        let duration_ms = if start_ms > 0 { i.progress.duration_ms } else { 0 };
        i.progress = Progress { position_ms: start_ms, duration_ms };
        let this = self.clone();
        let token = i.token;
        i.resolve.start(async move { this.resolve(item, token, start_ms).await });
    }

    async fn resolve(self: Arc<Self>, mut item: QueueItem, token: u64, start_ms: i64) {
        if !item.is_saved() && !item.episode {
            // A song of the catalog joins the library when its turn comes, so it can be
            // favorited and gets lyrics.
            match self.radio.track_id_for(&item) {
                Ok(id) => item.track_id = id,
                Err(e) => {
                    log::warn!("could not save {}: {e}", item.title);
                    return self.with(|i| self.skip(i, token, tf("player_error_cannot_play", &[&item.title])));
                }
            }
            self.with(|i| {
                let save = |q: &mut Vec<QueueItem>| q.iter_mut().filter(|o| o.uid == item.uid).for_each(|o| o.track_id = item.track_id);
                save(&mut i.original);
                save(Arc::make_mut(&mut i.state.queue));
            });
        }
        // In a jam everyone plays the same video: another one may start later or be longer.
        let shared = self.with(|i| {
            let video = item.video_id.clone().filter(|_| i.guest.is_some())?;
            let refused = i.refused.get(&item.track_id).is_some_and(|r| r.contains(&video));
            (!refused).then_some(video)
        });
        if item.is_saved() {
            if let Some((_, video)) = self.downloads.find(item.track_id).filter(|(_, v)| shared.is_none() || *v == shared) {
                return self.with(|i| {
                    if i.token != token {
                        return;
                    }
                    i.local = true;
                    i.video = video.clone();
                    i.state.status = Status::Buffering;
                    self.send(Command::File { token, track: item.track_id, start: start_ms as f64 / 1000.0, play: true });
                    self.prefetch(i);
                    if let Some(video) = video {
                        self.extend(i, &video);
                    }
                });
            }
        }
        let found = if item.episode || shared.is_some() { Ok(item.video_id.clone()) } else { self.video_for(item.track_id).await };
        self.with(|i| {
            if i.token != token {
                return;
            }
            match found {
                // The network or YouTube Music failed: not the song's fault, so stay on it
                // instead of skipping the whole queue one failure at a time.
                Err(e) => {
                    log::warn!("could not resolve {}: {e}", item.title);
                    i.state.status = Status::Paused;
                    i.state.message = Some(tf("player_error_load", &[&item.title]));
                }
                Ok(None) => self.skip(i, token, tf("player_error_not_found", &[&item.title])),
                Ok(Some(video)) => {
                    i.video = Some(video.clone());
                    i.state.status = Status::Buffering;
                    self.send(Command::Video { token, id: video.clone(), start: start_ms as f64 / 1000.0, play: true });
                    self.watch_start(i);
                    self.prefetch(i);
                    if !item.episode {
                        self.extend(i, &video);
                    }
                }
            }
        });
    }

    /// The video of a track, tried once more after a short pause, within a time limit.
    async fn video_for(&self, track_id: i64) -> anyhow::Result<Option<String>> {
        let refused = self.with(|i| i.refused.get(&track_id).cloned().unwrap_or_default());
        tokio::time::timeout(RESOLVE_TIMEOUT, async {
            match self.matching.video_for(track_id, &refused).await {
                Err(_) => {
                    tokio::time::sleep(RESOLVE_RETRY_DELAY).await;
                    self.matching.video_for(track_id, &refused).await
                }
                found => found,
            }
        })
        .await?
    }

    /// Watchdog for a video that was asked to play but never starts: it is loaded again, and
    /// if that does not help either, the YouTube player is rebuilt.
    fn watch_start(self: &Arc<Self>, i: &mut Inner) {
        let this = self.clone();
        let token = i.token;
        i.start_watch.start(async move {
            for attempt in 0..2 {
                tokio::time::sleep(START_TIMEOUT).await;
                let done = this.with(|i| {
                    if i.token != token || i.started || i.state.status != Status::Buffering {
                        return true;
                    }
                    let (Some(video), Some(uid)) = (i.video.clone(), i.state.current().map(|c| c.uid)) else { return true };
                    log::warn!("video {video} did not start, attempt {}", attempt + 1);
                    if attempt == 1 {
                        if i.rebuilt_for == Some(uid) {
                            // Already rebuilt for this song: wait for the user instead of
                            // looping. Without a video, play looks the song up again.
                            i.video = None;
                            i.state.status = Status::Paused;
                            i.state.message = Some(crate::core::strings::t("player_error_not_started"));
                            return true;
                        }
                        i.rebuilt_for = Some(uid);
                        this.send(Command::Rebuild);
                    }
                    let start = i.progress.position_ms as f64 / 1000.0;
                    this.send(Command::Video { token, id: video, start, play: true });
                    false
                });
                if done {
                    return;
                }
            }
            this.with(|i| {
                if i.token == token {
                    this.watch_start(i);
                }
            });
        });
    }

    /// Goes on to the next song, saying why; at the end of the queue, stops there.
    fn skip(self: &Arc<Self>, i: &mut Inner, token: u64, message: String) {
        if i.token != token {
            return;
        }
        // Not has_next: with repeat-all a queue of unplayable tracks would loop forever.
        if i.guest.is_none() && i.state.index + 1 < i.state.queue.len() {
            self.go_to(i, i.state.index + 1);
        } else {
            i.video = None;
            i.state.status = Status::Paused;
        }
        i.state.message = Some(message);
    }

    /// Looks up the next tracks' videos while this one plays, so the next song starts without
    /// waiting for a search.
    fn prefetch(self: &Arc<Self>, i: &mut Inner) {
        if i.guest.is_some() {
            return;
        }
        let mut ids: Vec<i64> = queue::upcoming(&i.state, PREFETCH_AHEAD).iter().filter(|q| q.is_saved()).map(|q| q.track_id).collect();
        ids.dedup();
        let this = self.clone();
        i.prefetch.start(async move {
            for id in ids {
                // Only a head start; the track is looked up again when its turn comes.
                if this.downloads.find(id).is_none() && this.video_for(id).await.is_err() {
                    return;
                }
            }
        });
    }

    /// Autoplay: when the current song is the last or next to last, adds songs like it, so the
    /// music does not stop. Not with repeat on, which already keeps it going.
    fn extend(self: &Arc<Self>, i: &mut Inner, seed: &str) {
        let left = i.state.queue.len().saturating_sub(i.state.index + 1);
        if i.guest.is_some() || i.state.repeat != Repeat::Off || left > AUTOPLAY_REMAINING || !self.prefs.get().autoplay {
            return;
        }
        if i.extend.is_active() || i.extended_from.as_deref() == Some(seed) {
            return;
        }
        let (this, seed, session) = (self.clone(), seed.to_string(), i.state.session);
        i.extend.start(async move {
            let related = match this.radio.related(&seed).await {
                Ok(related) => related,
                Err(e) => return log::warn!("autoplay failed: {e}"),
            };
            this.with(|i| {
                if i.state.session != session {
                    return;
                }
                let fresh = queue::autoplay_picks(related, &i.state.queue, &seed, AUTOPLAY_BATCH);
                i.extended_from = Some(seed);
                if !fresh.is_empty() {
                    i.original.extend(fresh.iter().cloned());
                    Arc::make_mut(&mut i.state.queue).extend(fresh);
                    this.prefetch(i);
                }
            });
        });
    }

    fn apply_shuffle(self: &Arc<Self>, i: &mut Inner, mode: Shuffle) {
        if mode != Shuffle::Smart {
            i.smart.cancel();
        }
        let original = std::mem::take(&mut i.original);
        queue::shuffle(&mut i.state, mode, &original);
        i.original = original;
        if mode == Shuffle::Smart {
            self.fill_smart(i);
        }
        self.prefetch(i);
    }

    /// Smart Shuffle, as on Spotify: songs like the list's (the radio of a few of its songs)
    /// go in among the songs to come.
    fn fill_smart(self: &Arc<Self>, i: &mut Inner) {
        let (this, session) = (self.clone(), i.state.session);
        let mut seeds: Vec<QueueItem> =
            i.state.queue.iter().filter(|q| !q.smart && !q.suggested && !q.episode).cloned().collect();
        seeds.shuffle(&mut rand::rng());
        seeds.truncate(SMART_SEEDS);
        i.smart.start(async move {
            let mut batches = Vec::new();
            for seed in seeds {
                let video = match seed.video_id {
                    Some(video) => Some(video),
                    None => this.matching.video_for(seed.track_id, &[]).await.ok().flatten(),
                };
                let Some(video) = video else { continue };
                if let Ok(mut related) = this.radio.related(&video).await {
                    related.retain(|r| r.video_id.as_ref() != Some(&video));
                    related.shuffle(&mut rand::rng());
                    batches.push(related);
                }
            }
            this.with(|i| {
                if i.state.session == session && i.state.shuffle == Shuffle::Smart {
                    let picks = queue::smart_picks(&batches, &i.state.queue);
                    queue::mix_smart(&mut i.state, picks, SMART_EVERY, SMART_MAX);
                    this.prefetch(i);
                }
            });
        });
    }

    // ---- Events from the web view ----

    pub fn on_event(self: &Arc<Self>, event: Event) {
        self.with(|i| {
            if event.token != i.token || (i.video.is_none() && !i.local) {
                return;
            }
            match event.kind {
                EventKind::Playing => {
                    i.stall.cancel();
                    i.started = true;
                    i.state.status = Status::Playing;
                    i.state.message = None;
                }
                EventKind::Paused => {
                    i.stall.cancel();
                    i.state.status = Status::Paused;
                }
                EventKind::Buffering if i.started && i.state.status == Status::Playing => {
                    // The stream often stalls for a fraction of a second mid-song. Keep showing
                    // it as playing, so the UI does not flash a spinner each time.
                    let this = self.clone();
                    i.stall.start(async move {
                        tokio::time::sleep(STALL_SHOWN_AFTER).await;
                        this.with(|i| {
                            if i.state.status == Status::Playing {
                                i.state.status = Status::Buffering;
                            }
                        });
                    });
                }
                EventKind::Buffering => i.state.status = Status::Buffering,
                EventKind::Time { at, duration } if i.started => {
                    i.progress.position_ms = (at * 1000.0) as i64;
                    if duration > 0.0 {
                        i.progress.duration_ms = (duration * 1000.0) as i64;
                    }
                    if i.progress.position_ms >= PLAYED_AFTER_MS {
                        self.count(i, false);
                    }
                }
                EventKind::Time { .. } => {}
                EventKind::Ended => {
                    if i.started {
                        self.count(i, true);
                    }
                    self.ended(i);
                }
                EventKind::Error { code } => self.failed(i, code),
            }
        });
    }

    /// Records the current song in the play history, once per queue entry.
    fn count(&self, i: &mut Inner, completed: bool) {
        let Some(item) = i.state.current().filter(|c| c.is_saved() && i.counted != Some(c.uid)) else { return };
        // Songs autoplay added after the list are not plays of that list.
        let source = i.state.source.clone().filter(|_| !item.suggested);
        let position = if completed { i.progress.duration_ms } else { i.progress.position_ms };
        let (library, track_id) = (self.library.clone(), item.track_id);
        i.counted = Some(item.uid);
        rt::spawn(async move {
            if let Err(e) = library.record_play(track_id, position, completed, source.as_deref()) {
                log::warn!("could not record a play: {e}");
            }
        });
    }

    fn ended(self: &Arc<Self>, i: &mut Inner) {
        if i.state.sleep_at_end {
            i.state.sleep_at_end = false;
            i.state.status = Status::Paused;
            i.progress.position_ms = 0;
            if let Some(guest) = i.guest.as_mut() {
                guest.away = true;
            }
        } else if i.guest.is_some() {
            // The host says what comes next.
            i.state.status = Status::Paused;
            i.progress.position_ms = i.progress.duration_ms;
        } else if i.state.repeat == Repeat::One {
            i.counted = None; // each time round counts as a play
            self.seek_inner(i, 0);
            self.send(Command::Play);
        } else if i.state.has_next() {
            self.next_inner(i);
        } else {
            i.state.status = Status::Paused;
            i.progress.position_ms = 0;
            if i.extend.is_active() {
                // Autoplay is still fetching what comes next: continue once it has.
                let (this, token) = (self.clone(), i.token);
                rt::spawn(async move {
                    while this.with(|i| i.token == token && i.extend.is_active()) {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    this.with(|i| {
                        if i.token == token && i.state.status == Status::Paused {
                            this.next_inner(i);
                        }
                    });
                });
            }
        }
    }

    fn failed(self: &Arc<Self>, i: &mut Inner, code: i64) {
        let Some(item) = i.state.current().cloned() else { return };
        let token = i.token;
        if i.local {
            // A damaged or missing file: play the song online instead.
            log::warn!("offline file of {} failed, streaming instead", item.title);
            i.local = false;
            i.state.status = Status::Resolving;
            let (this, start) = (self.clone(), i.progress.position_ms as f64 / 1000.0);
            i.resolve.start(async move {
                let found = this.video_for(item.track_id).await.ok().flatten();
                this.with(|i| {
                    if i.token != token {
                        return;
                    }
                    let Some(video) = found else { return this.skip(i, token, tf("player_error_generic", &[&item.title])) };
                    i.video = Some(video.clone());
                    i.state.status = Status::Buffering;
                    this.send(Command::Video { token, id: video, start, play: true });
                    this.watch_start(i);
                });
            });
            return;
        }
        // 100: the video is gone; 101 and 150: its owner blocked embedding.
        if matches!(code, 100 | 101 | 150) {
            // An episode has no other match to try.
            if let (false, Some(video)) = (item.episode, i.video.clone()) {
                let refused = i.refused.entry(item.track_id).or_default();
                refused.push(video);
                if refused.len() <= MAX_ALTERNATIVES {
                    return self.load(i, 0);
                }
            }
            return self.skip(i, token, tf("player_error_embed", &[&item.title]));
        }
        self.skip(i, token, tf("player_error_generic", &[&item.title]));
    }

    // ---- The last session, on disk ----

    fn restore(&self) {
        let read = |name: &str| std::fs::read_to_string(self.dir.join(name)).ok();
        let modes = read("shuffle.json").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let saved = read("queue.json").and_then(|s| serde_json::from_str::<Saved>(&s).ok()).filter(|s| !s.queue.is_empty());
        self.with(|i| {
            i.modes = modes;
            if let Some(saved) = saved {
                bring_back(i, saved);
            }
        });
    }

    /// Writes the session every few seconds while it changes. An emptied queue is not written:
    /// like Spotify, the last song stays to pick up next time.
    fn save_changes(self: Arc<Self>) {
        rt::spawn(async move {
            let (mut state, mut progress, mut modes) = (self.watch(), self.progress(), self.modes());
            loop {
                tokio::select! {
                    r = state.changed() => if r.is_err() { return },
                    r = progress.changed() => if r.is_err() { return },
                    r = modes.changed() => if r.is_err() { return },
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                state.borrow_and_update();
                progress.borrow_and_update();
                modes.borrow_and_update();
                self.save();
            }
        });
    }

    pub fn save(&self) {
        let write = |name: &str, text: serde_json::Result<String>| {
            let file = self.dir.join(name);
            let temp = file.with_extension("tmp");
            if let Err(e) = text.map_err(Into::into).and_then(|t| std::fs::write(&temp, t)).and_then(|()| std::fs::rename(&temp, &file)) {
                log::warn!("could not save {name}: {e}");
            }
        };
        // The queue of a jam is not the listener's: theirs is on disk since it began.
        let own = self.with(|i| if i.guest.is_some() { None } else { saved(&i.state, i.progress) });
        if let Some(saved) = own {
            write("queue.json", serde_json::to_string(&saved));
        }
        write("shuffle.json", serde_json::to_string(&*self.modes.borrow()));
    }
}

/// Whether what was asked is only for the host of the jam; the screen then says so.
fn refused(i: &mut Inner) -> bool {
    let guest = i.guest.is_some();
    i.state.refused += guest as u64;
    guest
}

fn saved(state: &PlaybackState, progress: Progress) -> Option<Saved> {
    state.current()?;
    Some(Saved {
        queue: state.queue.to_vec(),
        index: state.index,
        position_ms: progress.position_ms,
        source: state.source.clone(),
        origin: state.origin.clone(),
        shuffle: state.shuffle,
        repeat: state.repeat,
    })
}

/// Puts a session back, paused where it was left.
fn bring_back(i: &mut Inner, saved: Saved) {
    i.original = saved.queue.iter().filter(|q| !q.smart).cloned().collect();
    let index = saved.index.min(saved.queue.len() - 1);
    let duration_ms = saved.queue[index].duration_ms.unwrap_or(0);
    i.progress = Progress { position_ms: saved.position_ms.max(0), duration_ms };
    i.state = PlaybackState {
        queue: Arc::new(saved.queue),
        index,
        status: Status::Paused,
        shuffle: saved.shuffle,
        repeat: saved.repeat,
        source: saved.source,
        origin: saved.origin,
        session: i.state.session,
        expand_request: i.state.expand_request,
        refused: i.state.refused,
        ..Default::default()
    };
}

fn replace<T: PartialEq + Clone>(old: &mut T, new: &T) -> bool {
    let changed = old != new;
    if changed {
        old.clone_from(new);
    }
    changed
}

fn remember(modes: &mut HashMap<String, Shuffle>, source: &str, mode: Shuffle) {
    if mode == Shuffle::Off {
        modes.remove(source);
    } else {
        modes.insert(source.to_string(), mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db::Db;

    struct Fixture {
        player: Arc<Player>,
        commands: mpsc::UnboundedReceiver<Command>,
        library: Library,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("muteify-player-{name}-{}", now_ms()));
            std::fs::create_dir_all(&dir).unwrap();
            let db = Arc::new(Db::in_memory());
            let library = Library::new(db.clone());
            let prefs = Arc::new(PrefsStore::open(dir.join("prefs.json")));
            prefs.edit(|p| p.autoplay = false);
            let matching = Matching::new(library.clone());
            let downloads = Downloads::new(db, prefs.clone(), matching.clone(), dir.join("files"));
            let (player, commands) = Player::new(matching.clone(), Radio::new(matching), downloads, prefs, dir.clone());
            Self { player, commands, library, dir }
        }
        /// Episodes carry their own video, so nothing here touches the network.
        fn queue(count: i64) -> Vec<QueueItem> {
            (1..=count)
                .map(|n| QueueItem { video_id: Some(format!("v{n}")), episode: true, ..QueueItem::new(0, &format!("t{n}"), "x", None, None) })
                .collect()
        }
        /// The next video the web view is told to play.
        async fn video(&mut self) -> (u64, String) {
            loop {
                let command = tokio::time::timeout(Duration::from_secs(5), self.commands.recv()).await.unwrap().unwrap();
                if let Command::Video { token, id, .. } = command {
                    return (token, id);
                }
            }
        }
        fn event(&self, token: u64, kind: EventKind) {
            self.player.on_event(Event { token, kind });
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[tokio::test]
    async fn plays_through_the_queue() {
        let mut f = Fixture::new("through");
        f.player.play(Fixture::queue(2), 0, Some("podcast:x".into()), None);
        let (token, video) = f.video().await;
        assert_eq!(video, "v1");
        f.event(token, EventKind::Playing);
        f.event(token, EventKind::Time { at: 12.0, duration: 60.0 });
        assert_eq!(*f.player.progress().borrow(), Progress { position_ms: 12_000, duration_ms: 60_000 });
        f.event(token, EventKind::Ended);
        let (next, video) = f.video().await;
        assert_eq!((video.as_str(), f.player.state().index), ("v2", 1));
        // A late event of the song before changes nothing.
        f.event(token, EventKind::Paused);
        assert!(f.player.state().status != Status::Paused);
        f.event(next, EventKind::Playing);
        f.event(next, EventKind::Ended);
        assert_eq!(f.player.state().status, Status::Paused);
    }

    #[tokio::test]
    async fn skips_a_refused_video_and_says_why() {
        let mut f = Fixture::new("refused");
        f.player.play(Fixture::queue(2), 0, None, None);
        let (token, _) = f.video().await;
        f.event(token, EventKind::Error { code: 150 });
        assert!(f.player.state().message.is_some());
        assert_eq!(f.video().await.1, "v2");
    }

    #[tokio::test]
    async fn a_guest_follows_and_gets_their_queue_back() {
        let mut f = Fixture::new("guest");
        f.player.play(Fixture::queue(3), 1, Some("podcast:x".into()), None);
        let (token, _) = f.video().await;
        f.event(token, EventKind::Playing);
        f.event(token, EventKind::Time { at: 20.0, duration: 60.0 });
        let (wishes, mut wished) = mpsc::unbounded_channel();
        f.player.start_following(wishes);
        let host = QueueItem { video_id: Some("h1".into()), episode: true, ..QueueItem::new(0, "h1", "x", None, None) };
        f.player.follow(vec![host.clone()], 0, Some(5_000));
        let (token, video) = f.video().await;
        assert_eq!(video, "h1");
        f.event(token, EventKind::Playing);
        // The same song again is not loaded again, and only the host chooses songs.
        f.player.follow(vec![host.clone()], 0, Some(9_000));
        f.player.next();
        f.player.play(Fixture::queue(1), 0, None, None);
        assert_eq!((f.player.state().refused, f.player.state().status), (2, Status::Playing));
        f.player.enqueue(host, false);
        assert_eq!(wished.try_recv().unwrap().title, "h1");
        f.player.toggle();
        assert!(f.player.on_air().away);
        f.event(token, EventKind::Paused);
        f.player.toggle();
        assert!(!f.player.on_air().away);
        f.player.stop_following();
        let state = f.player.state();
        assert_eq!((state.current().unwrap().title.as_str(), state.status), ("t2", Status::Paused));
        assert_eq!(f.player.progress().borrow().position_ms, 20_000);
    }

    #[tokio::test]
    async fn counts_a_play_once() {
        let mut f = Fixture::new("count");
        let item = crate::model::ImportedTrack {
            title: "A".into(),
            artist: "X".into(),
            provider: Some(crate::model::Provider::YouTube),
            external_id: Some("dQw4w9WgXcQ".into()),
            ..Default::default()
        };
        let id = f.library.track_id_for(&item, false).unwrap();
        let track = f.library.track(id).unwrap().unwrap();
        f.player.play(vec![(&track).into()], 0, Some("recent".into()), None);
        let (token, video) = f.video().await;
        assert_eq!(video, "dQw4w9WgXcQ");
        f.event(token, EventKind::Playing);
        f.event(token, EventKind::Time { at: 31.0, duration: 60.0 });
        f.event(token, EventKind::Time { at: 32.0, duration: 60.0 });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(f.library.recently_played(5).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn remembers_the_session_and_each_lists_shuffle() {
        let mut f = Fixture::new("saved");
        f.player.cycle_shuffle_for("podcast:x");
        f.player.play(Fixture::queue(3), 1, Some("podcast:x".into()), None);
        assert_eq!(f.player.state().shuffle, Shuffle::On);
        let (token, _) = f.video().await;
        f.event(token, EventKind::Playing);
        f.event(token, EventKind::Time { at: 20.0, duration: 60.0 });
        f.player.save();
        f.player.stop();
        f.player.restore();
        let state = f.player.state();
        assert_eq!((state.current().unwrap().title.as_str(), state.status), ("t2", Status::Paused));
        assert_eq!(f.player.progress().borrow().position_ms, 20_000);
        assert_eq!(f.player.modes().borrow().get("podcast:x"), Some(&Shuffle::On));
    }
}
