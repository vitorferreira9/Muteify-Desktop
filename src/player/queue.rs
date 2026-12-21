//! What plays and in which order, as plain values: no player and no tasks, so each rule is
//! tested on its own.

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::core::text::song_key;
use crate::model::Track;

fn next_uid() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A track waiting to play; its YouTube video is looked up only when its turn comes. `uid`
/// tells apart two entries of the same track, so the queue can be reordered and edited.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct QueueItem {
    #[serde(skip, default = "next_uid")]
    pub uid: u64,
    /// 0 until a song of the catalog joins the library, when its turn comes.
    pub track_id: i64,
    pub title: String,
    pub artist: String,
    pub artwork: Option<String>,
    pub duration_ms: Option<i64>,
    pub video_id: Option<String>,
    /// Added by autoplay.
    #[serde(default)]
    pub suggested: bool,
    /// A podcast episode: never joins the library, has no radio after it and no lyrics.
    #[serde(default)]
    pub episode: bool,
    /// Added by Smart Shuffle between the list's songs; leaves the queue when it is off.
    #[serde(default)]
    pub smart: bool,
    /// A version the user picked (a live take, a clip): saved as its own track, never merged
    /// into a library song with the same title and artist.
    #[serde(default)]
    pub exact_version: bool,
}

impl QueueItem {
    pub fn new(track_id: i64, title: &str, artist: &str, artwork: Option<String>, duration_ms: Option<i64>) -> Self {
        Self {
            uid: next_uid(),
            track_id,
            title: title.to_string(),
            artist: artist.to_string(),
            artwork,
            duration_ms,
            video_id: None,
            suggested: false,
            episode: false,
            smart: false,
            exact_version: false,
        }
    }
    pub fn is_saved(&self) -> bool {
        self.track_id > 0
    }
    fn key(&self) -> String {
        song_key(&self.title, &self.artist)
    }
    /// Same library track, or the same video for songs not saved yet.
    pub fn same_song(&self, other: &Self) -> bool {
        (self.is_saved() && self.track_id == other.track_id) || (self.video_id.is_some() && self.video_id == other.video_id)
    }
}

impl From<&Track> for QueueItem {
    fn from(t: &Track) -> Self {
        Self::new(t.id, &t.title, &t.artist, t.artwork.clone(), t.duration_ms)
    }
}

/// The album, playlist or artist a queue was started from, named at the top of Now Playing.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub kind: OriginKind,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum OriginKind {
    Album,
    Playlist,
    Artist,
    Podcast,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Status {
    #[default]
    Idle,
    Resolving,
    Buffering,
    Playing,
    Paused,
}

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// Shuffle, as Spotify cycles it: off, shuffled, then Smart Shuffle, which also mixes songs
/// like the list's into it.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Shuffle {
    #[default]
    Off,
    On,
    Smart,
}

impl Shuffle {
    pub fn next(self) -> Self {
        match self {
            Shuffle::Off => Shuffle::On,
            Shuffle::On => Shuffle::Smart,
            Shuffle::Smart => Shuffle::Off,
        }
    }
}

/// Everything the screens show about playback, except where the song is (see
/// [`super::controller::Progress`]), which changes several times a second.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PlaybackState {
    pub queue: Arc<Vec<QueueItem>>,
    pub index: usize,
    pub status: Status,
    pub message: Option<String>,
    pub shuffle: Shuffle,
    pub repeat: Repeat,
    /// Where the queue came from, such as `playlist:3`: a list shows the playing song only
    /// when the queue came from it.
    pub source: Option<String>,
    /// What to name as the queue's origin; None for a search, a mix or a single song.
    pub origin: Option<Origin>,
    /// Grows with every new queue; the UI opens Now Playing when it changes.
    pub session: u64,
    /// Grows when Now Playing should open without a new queue.
    pub expand_request: u64,
    /// Sleep timer: when to pause, in Unix milliseconds.
    pub sleep_at: Option<i64>,
    pub sleep_at_end: bool,
    /// Grows when something was asked that only the host of the jam can do.
    pub refused: u64,
}

impl PlaybackState {
    pub fn current(&self) -> Option<&QueueItem> {
        self.queue.get(self.index)
    }
    pub fn has_next(&self) -> bool {
        self.index + 1 < self.queue.len() || (self.repeat == Repeat::All && !self.queue.is_empty())
    }
    pub fn is_playing(&self) -> bool {
        matches!(self.status, Status::Playing | Status::Buffering)
    }
    /// Whether the queue came from `source` (paused counts too).
    pub fn is_from(&self, source: &str) -> bool {
        self.source.as_deref() == Some(source) && self.current().is_some()
    }
    /// Whether library track `id` is the current song of a queue from `source`.
    pub fn is_current(&self, source: &str, id: i64) -> bool {
        self.is_from(source) && self.current().is_some_and(|c| c.track_id == id)
    }
    /// Replaces the queue, still pointing at the track playing now.
    fn set_queue(&mut self, queue: Vec<QueueItem>) {
        let uid = self.current().map(|c| c.uid);
        self.index = queue.iter().position(|i| Some(i.uid) == uid).unwrap_or(0);
        self.queue = Arc::new(queue);
    }
}

/// Adds `item` at `from`: right there when `next` ("Play next"), else after what the user
/// queued and before autoplay's suggestions.
pub fn insert(list: &mut Vec<QueueItem>, from: usize, item: QueueItem, next: bool) {
    let from = from.min(list.len());
    let at = if next { from } else { list[from..].iter().position(|i| i.suggested).map_or(list.len(), |i| from + i) };
    list.insert(at, item);
}

/// Puts `state` in shuffle `mode`. Turning it on shuffles what comes after the current track;
/// off restores `original` (a Smart Shuffle song playing now stays, ahead of it); Smart to
/// plain shuffle takes the Smart Shuffle songs out.
pub fn shuffle(state: &mut PlaybackState, mode: Shuffle, original: &[QueueItem]) {
    let Some(current) = state.current().cloned() else {
        state.shuffle = mode;
        return;
    };
    if mode == Shuffle::Off {
        let mut queue = original.to_vec();
        if !queue.iter().any(|i| i.uid == current.uid) {
            queue.insert(0, current);
        }
        state.set_queue(queue);
    } else if state.shuffle == Shuffle::Off {
        let mut rest: Vec<QueueItem> = state.queue.iter().filter(|i| i.uid != current.uid).cloned().collect();
        rest.shuffle(&mut rand::rng());
        rest.insert(0, current);
        state.set_queue(rest);
    } else if mode == Shuffle::On {
        state.set_queue(state.queue.iter().filter(|i| i.uid == current.uid || !i.smart).cloned().collect());
    }
    state.shuffle = mode;
}

fn known(queue: &[QueueItem]) -> HashSet<String> {
    queue.iter().flat_map(|i| i.video_id.clone().into_iter().chain([i.key()])).collect()
}

/// Smart Shuffle candidates from the radios of a few songs: taken in turn, so no single song's
/// radio takes over, without songs already in `queue` or repeats.
pub fn smart_picks(batches: &[Vec<QueueItem>], queue: &[QueueItem]) -> Vec<QueueItem> {
    let mut seen = known(queue);
    let longest = batches.iter().map(Vec::len).max().unwrap_or(0);
    (0..longest)
        .flat_map(|i| batches.iter().filter_map(move |b| b.get(i)))
        .filter(|i| !i.video_id.as_ref().is_some_and(|v| seen.contains(v)) && seen.insert(i.key()))
        .map(|i| QueueItem { smart: true, suggested: true, ..i.clone() })
        .collect()
}

/// Mixes `picks` among the songs to come: one after every `every` songs, at most `max`, and at
/// least one. Smart Shuffle songs already there are replaced.
pub fn mix_smart(state: &mut PlaybackState, picks: Vec<QueueItem>, every: usize, max: usize) {
    if picks.is_empty() || state.queue.is_empty() {
        return;
    }
    let mut mixed = state.queue[..=state.index].to_vec();
    let upcoming: Vec<_> = state.queue[state.index + 1..].iter().filter(|i| !i.smart).cloned().collect();
    let wanted = (upcoming.len() / every).clamp(1, max);
    let mut picks = picks.into_iter().take(wanted).peekable();
    let short = upcoming.len() < every;
    for (i, item) in upcoming.into_iter().enumerate() {
        mixed.push(item);
        if (i + 1) % every == 0 {
            mixed.extend(picks.next());
        }
    }
    if short {
        mixed.extend(picks.next());
    }
    state.set_queue(mixed);
}

/// Autoplay's songs from the radio of `seed`: without the seed, songs already in `queue` or
/// repeats, at most `max`.
pub fn autoplay_picks(related: Vec<QueueItem>, queue: &[QueueItem], seed: &str, max: usize) -> Vec<QueueItem> {
    let mut seen = known(queue);
    seen.insert(seed.to_string());
    related
        .into_iter()
        .filter(|i| !i.video_id.as_ref().is_some_and(|v| seen.contains(v)) && seen.insert(i.key()))
        .take(max)
        .collect()
}

/// The `ahead` entries after the current one, going round to the start with repeat-all.
pub fn upcoming(state: &PlaybackState, ahead: usize) -> Vec<QueueItem> {
    let len = state.queue.len();
    (1..=ahead)
        .map(|offset| state.index + offset)
        .filter(|i| *i < len || (state.repeat == Repeat::All && len > 0))
        .map(|i| state.queue[i % len].clone())
        .collect()
}

/// Moves an entry; the current track keeps playing wherever it ends up.
pub fn move_entry(state: &mut PlaybackState, from: usize, to: usize) -> bool {
    if from >= state.queue.len() || to >= state.queue.len() || from == to {
        return false;
    }
    let mut queue = state.queue.to_vec();
    let item = queue.remove(from);
    queue.insert(to, item);
    state.set_queue(queue);
    true
}

/// Removes an entry other than the current one, and returns it.
pub fn remove(state: &mut PlaybackState, index: usize) -> Option<QueueItem> {
    if index >= state.queue.len() || index == state.index {
        return None;
    }
    let mut queue = state.queue.to_vec();
    let removed = queue.remove(index);
    state.set_queue(queue);
    Some(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64) -> QueueItem {
        QueueItem::new(id, &format!("song {id}"), "x", None, None)
    }
    fn state(count: i64, index: usize) -> PlaybackState {
        PlaybackState { queue: Arc::new((1..=count).map(item).collect()), index, ..Default::default() }
    }
    fn ids(queue: &[QueueItem]) -> Vec<i64> {
        queue.iter().map(|i| i.track_id).collect()
    }

    #[test]
    fn shuffling_keeps_the_current_song_and_comes_back() {
        let mut s = state(6, 2);
        let original = s.queue.to_vec();
        shuffle(&mut s, Shuffle::On, &original);
        assert_eq!((s.index, s.current().unwrap().track_id, s.queue.len()), (0, 3, 6));
        shuffle(&mut s, Shuffle::Off, &original);
        assert_eq!((s.index, ids(&s.queue)), (2, vec![1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn smart_songs_come_and_go() {
        let mut s = state(7, 0);
        let original = s.queue.to_vec();
        s.shuffle = Shuffle::Smart;
        let picks = smart_picks(&[vec![item(1), item(20), item(21)], vec![item(30)]], &s.queue);
        assert_eq!(ids(&picks), [30, 20, 21]);
        mix_smart(&mut s, picks, 3, 40);
        assert_eq!(ids(&s.queue), [1, 2, 3, 4, 30, 5, 6, 7, 20]);
        shuffle(&mut s, Shuffle::On, &original);
        assert_eq!(ids(&s.queue), [1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_short_list_still_gets_one_smart_song() {
        let mut s = state(2, 0);
        mix_smart(&mut s, vec![item(9), item(10)], 3, 40);
        assert_eq!(ids(&s.queue), [1, 2, 9]);
    }

    #[test]
    fn queued_songs_go_before_suggestions() {
        let mut list = vec![item(1), item(2), QueueItem { suggested: true, ..item(3) }];
        insert(&mut list, 1, item(8), false);
        insert(&mut list, 1, item(9), true);
        assert_eq!(ids(&list), [1, 9, 2, 8, 3]);
    }

    #[test]
    fn edits_keep_the_current_song() {
        let mut s = state(4, 1);
        assert!(move_entry(&mut s, 3, 0));
        assert_eq!((ids(&s.queue), s.index), (vec![4, 1, 2, 3], 2));
        assert!(remove(&mut s, 2).is_none());
        assert!(remove(&mut s, 0).is_some());
        assert_eq!(s.current().unwrap().track_id, 2);
    }

    #[test]
    fn looks_ahead() {
        let mut s = state(3, 2);
        assert!(upcoming(&s, 2).is_empty());
        s.repeat = Repeat::All;
        assert_eq!(ids(&upcoming(&s, 2)), [1, 2]);
    }

    #[test]
    fn autoplay_skips_what_is_queued() {
        let mut a = item(1);
        a.video_id = Some("seed".into());
        assert_eq!(ids(&autoplay_picks(vec![a, item(2), item(50), item(51)], &state(3, 2).queue, "seed", 1)), [50]);
    }
}
