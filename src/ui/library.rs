//! The library on the left (playlists in folders, liked songs, albums) and the pages of the
//! liked songs and of an album.

use dioxus::prelude::*;
use std::rc::Rc;

use super::icons::*;
use super::kit::*;
use super::selection::{self, Pick};
use super::overlays::queue_of;
use super::playlist;
use super::state::*;
use crate::app::app;
use crate::core::strings::{plural, t, tf};
use crate::core::text::song_count;
use crate::core::prefs::LIKED;
use crate::model::{shelf, AlbumSummary, Folder, PlaylistSummary, ShelfId, Shelved, Track};
use crate::player::queue::{Origin, OriginKind, QueueItem};

pub fn album_route(album: &AlbumSummary) -> Route {
    Route::Album { id: album.id, title: album.title.clone() }
}

/// The library, always in sight. `collapsed`, only its covers.
#[component]
pub fn Sidebar(collapsed: bool) -> Element {
    let playlists = use_db(|| app().library.playlists());
    let folders = use_db(|| app().library.folders());
    let albums = use_db(|| app().library.albums());
    let liked = use_db(|| Ok(app().library.favorites()?.len() as i64));
    let filter = use_signal(String::new);
    let wanted = playlist::fold(filter.read().trim());
    let named = |name: &str| playlist::fold(name).contains(&wanted);
    // A folder deleted while open closes itself.
    let page = match LIBRARY() {
        LibraryPage::Folder(id) if !folders.read().iter().any(|f| f.id == id) => LibraryPage::Playlists,
        page => page,
    };
    let on_albums = page == LibraryPage::Albums;
    let toggle = t(if collapsed { "library_expand" } else { "library_collapse" });
    let found = !wanted.is_empty();
    let content = match page {
        _ if found && !on_albums => {
            let found: Vec<PlaylistSummary> = playlists().into_iter().filter(|p| named(&p.name)).collect();
            rsx! {
                if found.is_empty() { div { class: "c2 body-s", style: "padding:12px 16px", {t("search_filter_empty")} } }
                for p in found { PlaylistRow { key: "{p.id}", playlist: p } }
            }
        }
        LibraryPage::Playlists => rsx! { TopLevel { playlists: playlists(), folders: folders(), liked: liked() } },
        LibraryPage::Folder(id) => {
            let folder = folders().into_iter().find(|f| f.id == id);
            rsx! {
                if let Some(folder) = folder { FolderPage { folder, playlists: playlists(), folders: folders() } }
            }
        }
        LibraryPage::Albums => rsx! { Albums { albums: albums().into_iter().filter(|a| named(&a.title) || a.artist.as_deref().is_some_and(named)).collect::<Vec<_>>() } },
    };
    rsx! {
        nav { class: "library", "aria-label": t("library_yours"),
            div { class: "lib-head",
                button { class: "lib-title", "aria-label": "{toggle}", title: "{toggle}", onclick: move |_| app().prefs.edit(|p| p.library_collapsed = !p.library_collapsed),
                    {icon(if collapsed { O_LIBRARY_MUSIC } else { F_LIBRARY_MUSIC }, 24)}
                    span { class: "wide-only", {t("library_yours")} }
                }
                button { class: "create", "aria-label": t("action_create"), title: t("action_create"), onclick: move |_| show(Overlay::Create),
                    {icon(O_ADD, 18)}
                    span { class: "wide-only", {t("action_create")} }
                }
            }
            div { class: "wide-only",
                div { class: "chips",
                    Chip { label: t("label_playlists"), on: !on_albums, onclick: move |_| *LIBRARY.write() = LibraryPage::Playlists }
                    Chip { label: t("label_albums"), on: on_albums, onclick: move |_| *LIBRARY.write() = LibraryPage::Albums }
                }
                FilterField { value: filter, placeholder: t("library_filter") }
            }
            div { class: "lib-list", {content} }
        }
    }
}

#[component]
fn TopLevel(playlists: Vec<PlaylistSummary>, folders: Vec<Folder>, liked: i64) -> Element {
    let empty = playlists.is_empty() && folders.is_empty();
    rsx! {
        Row {
            title: t("liked_songs"),
            subtitle: meta(&[Some(t("label_playlist")), Some(song_count(liked))]),
            seed: "",
            pinned: true,
            open: *NAV.read().current() == Route::Liked,
            playing: PLAYBACK.read().is_from("liked"),
            art: liked_art(44, 6),
            onclick: move |_| open(Route::Liked),
            onplay: move |_| play_liked(),
        }
        for item in shelf(&playlists, &folders, None) {
            match item {
                Shelved::Folder(folder) => rsx! { FolderRow { key: "folder-{folder.id}", folder } },
                Shelved::Playlist(p) => rsx! { PlaylistRow { key: "playlist-{p.id}", playlist: p, movable: true } },
            }
        }
        if empty {
            div { class: "wide-only lib-empty",
                div { class: "title-s", {t("library_empty_title")} }
                div { class: "body-s c2", {t("library_empty_message")} }
                Pill { label: t("action_import"), onclick: move |_| open(Route::Root(Tab::Import)) }
            }
        }
    }
}

fn liked_art(size: u32, radius: u32) -> Element {
    rsx! {
        div { class: "art", style: "width:{size}px;height:{size}px;border-radius:{radius}px;display:grid;place-items:center;color:var(--on-lime);background:linear-gradient(135deg,var(--lime-deep),var(--lime),var(--lime-soft))",
            {icon(F_FAVORITE, size * 45 / 100)}
        }
    }
}

/// `movable` in lists the user can arrange.
#[component]
fn PlaylistRow(playlist: PlaylistSummary, #[props(default)] movable: bool) -> Element {
    let id = playlist.id;
    let menu = playlist.clone();
    rsx! {
        Row {
            title: playlist.name.clone(),
            subtitle: meta(&[Some(playlist.source_label.clone()), Some(song_count(playlist.track_count))]),
            seed: playlist_seed(id),
            artwork: playlist.artwork.clone(),
            pinned: playlist.pinned,
            open: *NAV.read().current() == Route::Playlist(id),
            playing: PLAYBACK.read().is_from(&playlist::source(id)),
            playlist: Some(id),
            shelf: movable.then_some(ShelfId::Playlist(id)),
            onclick: move |_| open(Route::Playlist(id)),
            onplay: move |_| playlist::start(id),
            onmenu: move |_| show(Overlay::Playlist { playlist: menu.clone(), folders: true }),
        }
    }
}

#[component]
fn FolderRow(folder: Folder) -> Element {
    let id = folder.id;
    let menu = folder.clone();
    rsx! {
        Row {
            title: folder.name.clone(),
            subtitle: plural("playlist_count", folder.playlist_count),
            seed: folder.name.clone(),
            pinned: folder.pinned_at.is_some(),
            folder: Some(id),
            shelf: ShelfId::Folder(id),
            art: rsx! {
                div { class: "art c2", style: "width:44px;height:44px;border-radius:6px;display:grid;place-items:center;background:var(--surface-highest)", {icon(O_FOLDER, 22)} }
            },
            onclick: move |_| *LIBRARY.write() = LibraryPage::Folder(id),
            onmenu: move |_| show(Overlay::Folder(menu.clone())),
        }
    }
}

#[component]
fn FolderPage(folder: Folder, playlists: Vec<PlaylistSummary>, folders: Vec<Folder>) -> Element {
    let inside = shelf(&playlists, &folders, Some(folder.id));
    let menu = folder.clone();
    rsx! {
        // A playlist dropped here leaves the folder.
        div { class: "row lib-folder", "data-folder": "",
            IconBtn { shape: O_ARROW_BACK, label: t("action_back"), size: 20, class: "icon-btn small", onclick: move |_| *LIBRARY.write() = LibraryPage::Playlists }
            h2 { class: "title-s line1 grow wide-only", title: "{folder.name}", "{folder.name}" }
            span { class: "wide-only",
                IconBtn { shape: F_MORE_VERT, label: tf("folder_options", &[&folder.name]), size: 20, class: "icon-btn small", onclick: move |_| show(Overlay::Folder(menu.clone())) }
            }
        }
        if inside.is_empty() {
            div { class: "wide-only lib-empty",
                div { class: "title-s", {t("folder_empty_title")} }
                div { class: "body-s c2", {t("folder_empty_message")} }
            }
        }
        for item in inside {
            if let Shelved::Playlist(p) = item { PlaylistRow { key: "{p.id}", playlist: p, movable: true } }
        }
    }
}

#[component]
fn Albums(albums: Vec<AlbumSummary>) -> Element {
    rsx! {
        if albums.is_empty() {
            div { class: "wide-only lib-empty",
                div { class: "title-s", {t("albums_empty_title")} }
                div { class: "body-s c2", {t("albums_empty_message")} }
            }
        }
        for album in albums {
            Row {
                key: "{album.id}",
                title: album.title.clone(),
                subtitle: meta(&[Some(album.artist.clone().unwrap_or_else(|| t("various_artists"))), Some(song_count(album.track_count))]),
                seed: album.title.clone(),
                artwork: album.artwork.clone(),
                open: *NAV.read().current() == album_route(&album),
                playing: PLAYBACK.read().is_from(&format!("album:{}", album.id)),
                onplay: {
                    let album = album.clone();
                    move |_| play_album(&album)
                },
                onclick: move |_| open(album_route(&album)),
            }
        }
    }
}

// The liked songs, and an album of the library

/// Plays `tracks` from `start`, or pauses them when they are what plays.
fn play_songs(tracks: &[Track], start: Option<usize>, source: &str, origin: Origin) {
    if start.is_none() && PLAYBACK.peek().is_from(source) {
        return app().player.toggle();
    }
    if !tracks.is_empty() {
        app().player.play(queue_of(tracks), start.unwrap_or(0), Some(source.to_string()), Some(origin));
    }
}

/// Plays the liked songs from the library, in the order their page shows them.
pub fn play_liked() {
    let entries = playlist::arranged(app().library.favorites().unwrap_or_default(), playlist::sort_in(&PREFS.peek().sorts, LIKED));
    let tracks: Vec<Track> = entries.into_iter().map(|e| e.track).collect();
    play_songs(&tracks, None, "liked", Origin { kind: OriginKind::Playlist, name: t("liked_songs") });
}

/// Plays an album from its card, without opening it.
pub fn play_album(album: &AlbumSummary) {
    let tracks = app().library.album_tracks(album.id).unwrap_or_default();
    play_songs(&tracks, None, &format!("album:{}", album.id), Origin { kind: OriginKind::Album, name: album.title.clone() });
}

#[component]
fn Songs(tracks: Vec<Track>, source: String, origin: Origin) -> Element {
    let state = PLAYBACK.read();
    let playing = state.is_from(&source) && state.is_playing();
    let all = {
        let (tracks, source, origin) = (tracks.clone(), source.clone(), origin.clone());
        move |_| play_songs(&tracks, None, &source, origin.clone())
    };
    let picks: Rc<Vec<Pick>> =
        Rc::new(tracks.iter().enumerate().map(|(place, t)| Pick { track: t.id, place, playable: true, removable: false }).collect());
    rsx! {
        div { class: "actions-bar", PlayFab { playing, disabled: tracks.is_empty(), onclick: all } }
        if !tracks.is_empty() { {columns()} }
        div { class: "list",
            for (i, track) in tracks.iter().enumerate() {
                SavedRow {
                    key: "{track.id}",
                    track: track.clone(),
                    index: i + 1,
                    playing: state.is_current(&source, track.id),
                    pick: (source.clone(), picks[i]),
                    onselect: {
                        let (source, picks) = (source.clone(), picks.clone());
                        move |keys| selection::click(&source, &picks, i, keys)
                    },
                    onclick: {
                        let (tracks, source, origin) = (tracks.clone(), source.clone(), origin.clone());
                        move |_| play_songs(&tracks, Some(i), &source, origin.clone())
                    },
                }
            }
        }
    }
}

#[component]
pub fn Liked() -> Element {
    let entries = use_db(|| app().library.favorites());
    playlist::use_details(entries);
    let search = use_signal(String::new);
    let query = search.read().trim().to_string();
    let compact = PREFS.read().compact;
    let shown = playlist::arranged(playlist::matching(&entries.read(), &query), playlist::sort_of(LIKED));
    let tracks: Vec<Track> = shown.iter().map(|e| e.track.clone()).collect();
    let title = t("liked_songs");
    let play = {
        let (tracks, name) = (tracks.clone(), title.clone());
        use_callback(move |start| play_songs(&tracks, start, "liked", Origin { kind: OriginKind::Playlist, name: name.clone() }))
    };
    let state = PLAYBACK.read();
    let picks: Rc<Vec<Pick>> =
        Rc::new(shown.iter().map(|e| Pick { track: e.track.id, place: e.place, playable: true, removable: true }).collect());
    rsx! {
        Hero { seed: "", title: title.clone(), eyebrow: t("label_playlist"), art: liked_art(208, 8),
            div { class: "c2", {song_count(entries.read().len() as i64)} }
        }
        if entries.read().is_empty() {
            Empty { shape: O_FAVORITE_BORDER, title: t("favorites_empty_title"), message: t("favorites_empty_message") }
        } else {
            div { class: "actions-bar",
                PlayFab { playing: state.is_from("liked") && state.is_playing(), disabled: tracks.is_empty(), onclick: move |_| play.call(None) }
                div { class: "row g8 tools",
                    FilterField { value: search, placeholder: t("playlist_search") }
                    playlist::SortButton { id: LIKED }
                }
            }
            if tracks.is_empty() {
                div { class: "px c2", {tf("playlist_search_empty", &[&query])} }
            } else {
                playlist::SortColumns { id: LIKED, compact }
            }
            div { class: "list listed",
                for (i, entry) in shown.into_iter().enumerate() {
                    SavedRow {
                        key: "{entry.track.id}",
                        playing: state.is_current("liked", entry.track.id),
                        index: i + 1,
                        columns: Columns { added_at: entry.added_at, released: entry.released },
                        compact,
                        track: entry.track,
                        pick: ("liked".to_string(), picks[i]),
                        onselect: {
                            let picks = picks.clone();
                            move |keys| selection::click("liked", &picks, i, keys)
                        },
                        onclick: move |_| play.call(Some(i)),
                    }
                }
            }
        }
    }
}

#[component]
pub fn Album(id: i64, title: String) -> Element {
    let tracks = use_db(move || app().library.album_tracks(id));
    let list = tracks();
    let about = meta(&[list.first().map(|t| t.artist.clone()), Some(song_count(list.len() as i64))]);
    rsx! {
        Hero { seed: title.clone(), title: title.clone(), eyebrow: t("label_album"), artwork: list.iter().find_map(|t| t.artwork.clone()),
            div { class: "c2", "{about}" }
        }
        Songs { tracks: list, source: "album:{id}", origin: Origin { kind: OriginKind::Album, name: title } }
    }
}

/// `top` and the songs of its radio.
pub async fn radio_from(top: QueueItem) -> anyhow::Result<Vec<QueueItem>> {
    let Some(video) = top.video_id.clone() else { return Ok(vec![top]) };
    let related = app().radio.related(&video).await?;
    let rest = related.into_iter().filter(|i| i.video_id.as_ref() != Some(&video)).map(|i| QueueItem { suggested: false, ..i });
    Ok(std::iter::once(top).chain(rest).collect())
}
