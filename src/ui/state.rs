//! What every screen shares: the app's live values as signals, navigation, menus and toasts.

use dioxus::prelude::*;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::watch;

use crate::ai::chat::Chat;
use crate::app::app;
use crate::core::prefs::Preferences;
use crate::core::{rt, user_message};
use crate::data::library::Deleted;
use crate::data::lyrics::Lyrics;
use crate::data::sync::SyncStatus;
use crate::data::updater::UpdateState;
use crate::jam;
use crate::model::{Folder, PlaylistSummary, RemoteSong, Track};
use crate::player::controller::Progress;
use crate::player::outputs::AudioOutput;
use crate::player::queue::{PlaybackState, QueueItem, Shuffle};

pub static PLAYBACK: GlobalSignal<PlaybackState> = Signal::global(|| app().player.state());
/// Where the song is; changes several times a second, so only what shows it reads it.
pub static PROGRESS: GlobalSignal<Progress> = Signal::global(|| *app().player.progress().borrow());
pub static MODES: GlobalSignal<HashMap<String, Shuffle>> = Signal::global(|| app().player.modes().borrow().clone());
pub static PREFS: GlobalSignal<Preferences> = Signal::global(|| app().prefs.get());
pub static UPDATE: GlobalSignal<UpdateState> = Signal::global(|| app().updater.watch().borrow().clone());
pub static SYNC: GlobalSignal<HashMap<i64, SyncStatus>> = Signal::global(|| app().sync.watch().borrow().clone());
/// Playlists whose songs are being looked up now.
pub static MATCHING: GlobalSignal<HashSet<i64>> = Signal::global(|| app().matching.active().borrow().clone());
pub static OUTPUTS: GlobalSignal<Vec<AudioOutput>> = Signal::global(Vec::new);
/// The conversation with the assistant.
pub static CHAT: GlobalSignal<Chat> = Signal::global(|| app().assistant.watch().borrow().clone());
/// The jam this app is in, if any.
pub static JAM: GlobalSignal<jam::State> = Signal::global(|| app().jam.watch().borrow().clone());
/// Grows with every change to the library.
pub static REVISION: GlobalSignal<u64> = Signal::global(|| *app().db.watch().borrow());
/// Grows while songs download.
pub static DOWNLOADING: GlobalSignal<u64> = Signal::global(|| 0);
pub static NAV: GlobalSignal<Nav> = Signal::global(Nav::default);
/// What the side panel shows; None while it is closed.
pub static PANEL: GlobalSignal<Option<Panel>> = Signal::global(|| app().prefs.get().panel.then_some(Panel::Playing));
/// The playlist whose "add songs" panel is open, in place of the side panel.
pub static ADDING: GlobalSignal<Option<i64>> = Signal::global(|| None);
/// What is typed in the search field of the top bar.
pub static QUERY: GlobalSignal<String> = Signal::global(String::new);
/// The lyrics of the song playing now; `None` when none were found.
pub static LYRICS: GlobalSignal<Load<Option<Lyrics>>> = Signal::global(|| Load::Loading);
pub static OVERLAY: GlobalSignal<Option<Overlay>> = Signal::global(|| None);
pub static TOAST: GlobalSignal<Option<(u64, String)>> = Signal::global(|| None);
/// The last removal, while it can still be taken back.
pub static UNDO: GlobalSignal<Option<(u64, String, Deleted)>> = Signal::global(|| None);
/// A link that came from outside, waiting for Import to read it.
pub static PENDING_LINK: GlobalSignal<Option<String>> = Signal::global(|| None);
/// Country names in the app's language, sorted by name.
pub static COUNTRIES: GlobalSignal<Vec<(String, String)>> = Signal::global(Vec::new);
pub static LIBRARY: GlobalSignal<LibraryPage> = Signal::global(|| LibraryPage::Playlists);

#[derive(Clone, Copy, PartialEq)]
pub enum Panel {
    Playing,
    Queue,
    Assistant,
}

/// Opens the side panel on `panel`, or closes it when that is what it shows.
pub fn toggle_panel(panel: Panel) {
    let covered = ADDING.write().take().is_some();
    let next = if *PANEL.peek() == Some(panel) && !covered { None } else { Some(panel) };
    *PANEL.write() = next;
    app().prefs.edit(|p| p.panel = next.is_some());
}

/// The list open in the library on the left.
#[derive(Clone, Copy, PartialEq)]
pub enum LibraryPage {
    Playlists,
    Folder(i64),
    Albums,
}

/// Copies what `source` publishes into `target`, as long as the component lives.
pub fn use_publish<T: Clone + PartialEq + Send + Sync + 'static>(source: impl FnOnce() -> watch::Receiver<T> + 'static, target: &'static GlobalSignal<T>) {
    let mut source = Some(source);
    use_hook(move || {
        let mut rx = source.take().expect("runs once")();
        spawn(async move {
            loop {
                let value = rx.borrow_and_update().clone();
                if *target.peek() != value {
                    *target.write() = value;
                }
                if rx.changed().await.is_err() {
                    return;
                }
            }
        });
    });
}

/// A library query, run again when the library or a signal it reads changes.
pub fn use_db<T: Default + PartialEq + 'static>(query: impl Fn() -> rusqlite::Result<T> + 'static) -> Memo<T> {
    use_memo(move || {
        REVISION();
        query().unwrap_or_else(|e| {
            log::error!("query failed: {e}");
            T::default()
        })
    })
}

/// Runs a library change, saying in the log when it fails.
pub fn change(result: rusqlite::Result<()>) {
    if let Err(e) = result {
        log::error!("could not save: {e}");
    }
}

/// Something fetched for a page.
#[derive(Clone, PartialEq)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// Loads a page at once, and again when the returned callback runs.
pub fn use_load<T, F>(fallback: &'static str, load: impl Fn() -> F + 'static) -> (Signal<Load<T>>, Callback<()>)
where
    T: Clone + PartialEq + Send + 'static,
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
{
    let mut state = use_signal(|| Load::Loading);
    let mut again = use_signal(|| 0);
    use_resource(move || {
        again();
        let work = load();
        async move {
            state.set(Load::Loading);
            state.set(match rt::run(work).await {
                Ok(page) => Load::Ready(page),
                Err(e) => Load::Failed(user_message(&e, &crate::core::strings::t(fallback))),
            });
        }
    });
    (state, use_callback(move |()| again += 1))
}

pub async fn wait(millis: u64) {
    rt::run(tokio::time::sleep(Duration::from_millis(millis))).await
}

/// `text`, trimmed, once typing pauses for `millis`.
pub fn use_debounced(text: Signal<String>, millis: u64) -> Signal<String> {
    let mut settled = use_signal(String::new);
    use_resource(move || {
        let now = text.read().trim().to_string();
        async move {
            wait(millis).await;
            if *settled.peek() != now {
                settled.set(now);
            }
        }
    });
    settled
}

pub fn toast(text: String) {
    let id = TOAST.peek().as_ref().map_or(0, |(id, _)| id + 1);
    *TOAST.write() = Some((id, text));
    dioxus::core::spawn_forever(async move {
        wait(2200).await;
        if TOAST.peek().as_ref().is_some_and(|(shown, _)| *shown == id) {
            *TOAST.write() = None;
        }
    });
}

/// Says what was removed, with a while to take it back.
pub fn offer_undo(text: String, deleted: Deleted) {
    // Counted apart: an undone notice leaves none to count from, and its timer is still running.
    static SHOWN: AtomicU64 = AtomicU64::new(0);
    let id = SHOWN.fetch_add(1, Ordering::Relaxed);
    *UNDO.write() = Some((id, text, deleted));
    dioxus::core::spawn_forever(async move {
        wait(8000).await;
        if UNDO.peek().as_ref().is_some_and(|(shown, ..)| *shown == id) {
            *UNDO.write() = None;
        }
    });
}

pub fn undo() {
    let Some((_, _, deleted)) = UNDO.write().take() else { return };
    change(app().library.restore(&deleted));
}

// Navigation

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Home,
    Search,
    Import,
    Settings,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Route {
    Root(Tab),
    Liked,
    Lyrics,
    Playlist(i64),
    Album { id: i64, title: String },
    RemoteArtist { id: String, name: String },
    RemoteAlbum { id: String, title: String },
    /// The album of a song and the page of an artist, while their place in the catalog is
    /// looked up; the page found takes their place in the history.
    FindAlbum { title: String, artist: String, album: Option<String> },
    FindArtist { name: String, title: String },
    Podcast { id: String, title: String },
}

/// How many pages back the history goes.
const MAX_HISTORY: usize = 20;

/// The pages visited, as in a browser: back and forward, and a new page forgets what was ahead.
#[derive(Clone, PartialEq)]
pub struct Nav {
    /// A page visited twice keeps its id, so it is drawn once and found as it was left.
    history: Vec<(u64, Route)>,
    at: usize,
    next: u64,
}

impl Default for Nav {
    fn default() -> Self {
        Self { history: vec![(0, Route::Root(Tab::Home))], at: 0, next: 1 }
    }
}

impl Nav {
    pub fn current(&self) -> &Route {
        &self.history[self.at].1
    }
    pub fn top(&self) -> u64 {
        self.history[self.at].0
    }
    pub fn can_back(&self) -> bool {
        self.at > 0
    }
    pub fn can_forward(&self) -> bool {
        self.at + 1 < self.history.len()
    }
    /// Every page to keep drawn, once each.
    pub fn pages(&self) -> Vec<(u64, Route)> {
        let mut seen = HashSet::new();
        self.history.iter().filter(|(id, _)| seen.insert(*id)).cloned().collect()
    }
    pub fn push(&mut self, route: Route) {
        if *self.current() == route {
            return;
        }
        self.history.truncate(self.at + 1);
        let id = match self.history.iter().find(|(_, r)| *r == route) {
            Some((id, _)) => *id,
            None => {
                self.next += 1;
                self.next - 1
            }
        };
        self.history.push((id, route));
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
        self.at = self.history.len() - 1;
    }
    pub fn back(&mut self) {
        self.at = self.at.saturating_sub(1);
    }
    pub fn forward(&mut self) {
        self.at = (self.at + 1).min(self.history.len() - 1);
    }
    /// Takes every visit to `route`, which is gone, out of the history.
    pub fn forget(&mut self, route: &Route) {
        let before = self.history[..=self.at].iter().filter(|(_, r)| r != route).count();
        self.history.retain(|(_, r)| r != route);
        self.history.dedup_by(|a, b| a.0 == b.0);
        if self.history.is_empty() {
            *self = Self { next: self.next + 1, history: vec![(self.next, Route::Root(Tab::Home))], at: 0 };
        }
        self.at = before.saturating_sub(1).min(self.history.len() - 1);
    }
    /// Puts the page `route` was looking for in its place.
    pub fn found(&mut self, route: &Route, page: Route) {
        self.history.iter_mut().filter(|(_, r)| r == route).for_each(|(_, r)| *r = page.clone());
    }
    /// A saved import opens its playlist in Import's place.
    pub fn imported(&mut self, playlist: i64) {
        self.forget(&Route::Root(Tab::Import));
        self.push(Route::Playlist(playlist));
    }
}

pub fn open(route: Route) {
    NAV.write().push(route);
}

/// Back, or only out of the menu or dialog that is open.
pub fn go_back() {
    if OVERLAY.peek().is_some() {
        close();
    } else if super::selection::clear() {
    } else if NAV.peek().can_back() {
        NAV.write().back();
    }
}

pub fn go_forward() {
    if OVERLAY.peek().is_none() && NAV.peek().can_forward() {
        NAV.write().forward();
    }
}

// Menus and dialogs

/// Who a song is by and where it came out, to open the pages of both.
#[derive(Clone, PartialEq, Default)]
pub struct Credits {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    /// Pages known already; the others are looked up when opened.
    pub album_id: Option<String>,
    pub artist_ids: Vec<(String, String)>,
    /// 0 when the song is not in the library.
    pub track_id: i64,
}

impl From<&Track> for Credits {
    fn from(t: &Track) -> Self {
        Self { title: t.title.clone(), artist: t.artist.clone(), album: t.album.clone(), track_id: t.id, ..Default::default() }
    }
}

impl From<&QueueItem> for Credits {
    fn from(i: &QueueItem) -> Self {
        Self { title: i.title.clone(), artist: i.artist.clone(), track_id: i.track_id, ..Default::default() }
    }
}

impl From<&RemoteSong> for Credits {
    fn from(s: &RemoteSong) -> Self {
        Self {
            title: s.title.clone(),
            artist: s.artist_line(),
            album: s.album.clone(),
            album_id: s.album_id.clone(),
            artist_ids: s.artist_ids.clone(),
            track_id: 0,
        }
    }
}

impl Credits {
    pub fn open_album(&self) {
        close();
        let saved = || app().library.track(self.track_id).ok().flatten().and_then(|t| t.album);
        let album = self.album.clone().or_else(saved);
        open(match (self.album_id.clone(), album) {
            (Some(id), Some(title)) => Route::RemoteAlbum { id, title },
            (_, album) => Route::FindAlbum { title: self.title.clone(), artist: self.artist.clone(), album },
        });
    }
    pub fn open_artist(&self, name: &str) {
        close();
        open(match self.artist_ids.iter().find(|(n, _)| n == name) {
            Some((name, id)) => Route::RemoteArtist { id: id.clone(), name: name.clone() },
            None => Route::FindArtist { name: name.to_string(), title: self.title.clone() },
        });
    }
}

/// A song as its options menu needs it.
#[derive(Clone, PartialEq)]
pub struct Song {
    pub credits: Credits,
    pub item: QueueItem,
    /// False when no video was found for it.
    pub playable: bool,
    pub versions: bool,
    /// The playlist and position it can be removed from.
    pub remove: Option<(i64, usize)>,
}

/// The one menu or dialog open over the app.
#[derive(Clone, PartialEq)]
pub enum Overlay {
    Track(Song),
    NewPlaylistFor(Song),
    NewPlaylistForMany(Vec<i64>),
    /// What can be done with all the picked songs.
    Selection,
    Versions { title: String, artist: String },
    Playlist { playlist: PlaylistSummary, folders: bool },
    /// What can be made in the library: a playlist or a folder.
    Create,
    Folder(Folder),
    Share { id: i64, name: String },
    /// Name and description.
    EditPlaylist(PlaylistSummary),
    /// How the songs of a playlist are sorted and drawn.
    Sort(i64),
    DeletePlaylist(PlaylistSummary),
    MoveToFolder(PlaylistSummary),
    /// With a playlist, which moves into the new folder.
    NewFolder(Option<i64>),
    RenameFolder { id: i64, name: String },
    DeleteFolder { id: i64, name: String },
    NewPlaylist,
    Quality(PlaylistSummary),
    RemoveDownload(PlaylistSummary),
    ClearDownloads,
    Country,
    Language,
    YourName,
    Sleep,
    Devices,
    /// The jam: starting one, joining one, or who is in it.
    Jam,
    /// Which playlist a new jam plays.
    StartJam,
    /// What each version of the app brought.
    News,
    /// The Whisper models, which write down what was said.
    Whisper,
}

pub fn show(overlay: Overlay) {
    *OVERLAY.write() = Some(overlay);
}

pub fn close() {
    *OVERLAY.write() = None;
}

/// Opens a page or a program outside the app.
pub fn open_outside(target: &str) {
    if let Err(e) = open::that_detached(target) {
        log::warn!("could not open {target}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(routes: &[Route]) -> Nav {
        let mut nav = Nav::default();
        routes.iter().for_each(|r| nav.push(r.clone()));
        nav
    }

    #[test]
    fn goes_back_and_forward() {
        let mut nav = visit(&[Route::Playlist(1), Route::Liked]);
        nav.back();
        assert_eq!(*nav.current(), Route::Playlist(1));
        nav.forward();
        assert_eq!(*nav.current(), Route::Liked);
        assert!(!nav.can_forward());
        nav.back();
        nav.push(Route::Root(Tab::Search));
        assert!(!nav.can_forward());
    }

    #[test]
    fn a_page_seen_twice_is_drawn_once() {
        let nav = visit(&[Route::Playlist(1), Route::Root(Tab::Home)]);
        assert_eq!(nav.top(), 0);
        assert_eq!(nav.pages().len(), 2);
    }

    #[test]
    fn a_deleted_playlist_leaves_the_history() {
        let mut nav = visit(&[Route::Liked, Route::Playlist(1)]);
        nav.forget(&Route::Playlist(1));
        assert_eq!(*nav.current(), Route::Liked);
        assert!(!nav.can_forward());
    }

    #[test]
    fn a_page_found_takes_the_place_of_the_search() {
        let find = Route::FindArtist { name: "BK".into(), title: "Real".into() };
        let page = Route::RemoteArtist { id: "x".into(), name: "BK".into() };
        let mut nav = visit(&[Route::Liked, find.clone()]);
        nav.found(&find, page.clone());
        assert_eq!(*nav.current(), page);
        nav.back();
        assert_eq!(*nav.current(), Route::Liked);
    }

    #[test]
    fn an_import_leaves_no_import_page_behind() {
        let mut nav = visit(&[Route::Root(Tab::Import)]);
        nav.imported(7);
        assert_eq!(*nav.current(), Route::Playlist(7));
        nav.back();
        assert_eq!(*nav.current(), Route::Root(Tab::Home));
    }
}
