//! A playlist: header, status lines, its songs and similar ones to add.

use dioxus::prelude::*;
use rand::seq::IndexedRandom;
use std::collections::HashSet;
use std::rc::Rc;

use super::icons::*;
use super::kit::*;
use super::selection::{self, Pick};
use super::state::*;
use crate::app::app;
use crate::core::prefs::LIKED;
use crate::core::strings::{plural, t, tf};
use crate::core::text::{self, file_size, song_count, total_duration};
use crate::core::{rt, user_message};
use crate::data::downloads::PlaylistStatus;
use crate::data::library::SyncChange;
use crate::data::radio;
use crate::data::sync::SyncStatus;
use crate::model::{PlaylistEntry, PlaylistSummary, RemoteSong, Sort, SortBy, Track};
use crate::player::controller::Player;
use crate::player::queue::{Origin, OriginKind, Shuffle};
use crate::ui::overlays::queue_of;

pub fn source(id: i64) -> String {
    format!("playlist:{id}")
}

/// Accents and case ignored.
pub fn fold(text: &str) -> String {
    use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
    text.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase()
}

fn matches_query(track: &Track, folded: &str) -> bool {
    [Some(&track.title), Some(&track.artist), track.album.as_ref()].into_iter().flatten().any(|f| fold(f).contains(folded))
}

/// The entries with `query` in their title, artist or album; all of them when it is empty.
pub fn matching(entries: &[PlaylistEntry], query: &str) -> Vec<PlaylistEntry> {
    let folded = fold(query);
    entries.iter().filter(|e| folded.is_empty() || matches_query(&e.track, &folded)).cloned().collect()
}

/// Looks up the album and release date of the songs that lack them.
pub fn use_details(entries: Memo<Vec<PlaylistEntry>>) {
    use_effect(move || app().details.look_up(entries.read().iter().map(|e| e.track.id).collect()));
}

// Sorting

/// How the playlist is sorted. The liked songs have no order of their own but the dates.
pub fn sort_in(sorts: &std::collections::HashMap<i64, Sort>, id: i64) -> Sort {
    let sort = sorts.get(&id).copied().unwrap_or_default();
    if id == LIKED && sort.by == SortBy::Custom { Sort::new(SortBy::Added) } else { sort }
}

pub fn sort_of(id: i64) -> Sort {
    sort_in(&PREFS.read().sorts, id)
}

fn choose_sort(id: i64, by: SortBy) {
    app().prefs.edit(|p| {
        let next = sort_in(&p.sorts, id).choose(by);
        p.sorts.insert(id, next);
    });
}

/// `entries`, which come in the playlist's own order, sorted. Songs that lack what they are
/// sorted by go last in both directions, and equal ones keep their order.
pub fn arranged(entries: Vec<PlaylistEntry>, sort: Sort) -> Vec<PlaylistEntry> {
    if sort.by == SortBy::Custom {
        return entries;
    }
    let key = |e: &PlaylistEntry| match sort.by {
        SortBy::Title => Some((fold(&e.track.title), 0)),
        SortBy::Artist => Some((fold(&e.track.artist), 0)),
        SortBy::Album => e.track.album.as_deref().map(|a| (fold(a), 0)),
        SortBy::Released => e.released.clone().map(|r| (r, 0)),
        SortBy::Added => Some((String::new(), e.added_at)),
        SortBy::Duration => e.track.duration_ms.map(|d| (String::new(), d)),
        SortBy::Custom => None,
    };
    let (mut known, rest): (Vec<_>, Vec<_>) = entries.into_iter().map(|e| (key(&e), e)).partition(|(k, _)| k.is_some());
    known.sort_by(|(a, _), (b, _)| if sort.descending { b.cmp(a) } else { a.cmp(b) });
    known.into_iter().chain(rest).map(|(_, e)| e).collect()
}

fn sort_label(by: SortBy) -> String {
    t(match by {
        SortBy::Custom => "sort_custom",
        SortBy::Title => "column_title",
        SortBy::Artist => "label_artist",
        SortBy::Album => "label_album",
        SortBy::Added => "sort_recent",
        SortBy::Released => "column_released",
        SortBy::Duration => "sort_duration",
    })
}

/// Which way the list goes; nothing in the playlist's own order.
fn direction(sort: Sort) -> Element {
    rsx! {
        if sort.by != SortBy::Custom {
            span { class: "lime", {icon(if sort.descending { F_ARROW_DOWNWARD } else { ARROW_UPWARD }, 16)} }
        }
    }
}

#[component]
pub fn SortButton(id: i64) -> Element {
    let sort = sort_of(id);
    rsx! {
        button { class: "ghost sort", "aria-haspopup": "menu", title: t("sort_by"), onclick: move |_| show(Overlay::Sort(id)),
            span { {sort_label(sort.by)} }
            {direction(sort)}
            {icon(if PREFS.read().compact { LIST_COMPACT } else { LIST }, 18)}
        }
    }
}

#[component]
pub fn SortMenu(id: i64) -> Element {
    let sort = sort_of(id);
    let compact = PREFS.read().compact;
    let all = [SortBy::Custom, SortBy::Title, SortBy::Artist, SortBy::Album, SortBy::Added, SortBy::Released, SortBy::Duration];
    let view = move |compact: bool| {
        close();
        app().prefs.edit(|p| p.compact = compact);
    };
    rsx! {
        Menu {
            {menu_title(t("sort_by"))}
            for by in all.into_iter().filter(|by| id != LIKED || *by != SortBy::Custom) {
                MenuOption { key: "{by:?}", label: sort_label(by), selected: by == sort.by,
                    onclick: move |_| {
                        close();
                        choose_sort(id, by);
                    },
                }
            }
            {menu_title(t("view_as"))}
            MenuOption { label: t("view_compact"), shape: LIST_COMPACT, selected: compact, onclick: move |_| view(true) }
            MenuOption { label: t("view_list"), shape: LIST, selected: !compact, onclick: move |_| view(false) }
        }
    }
}

/// The columns of a playlist; each name sorts by it.
#[component]
pub fn SortColumns(id: i64, compact: bool) -> Element {
    let sort = sort_of(id);
    let name = |by: SortBy, class: &str, label: Element| rsx! {
        button { class: "{class}", title: tf("sort_by_named", &[&sort_label(by)]), onclick: move |_| choose_sort(id, by),
            {label}
            if by == sort.by { {direction(sort)} }
        }
    };
    let text = |key: &str| rsx! { span { class: "line1", {t(key)} } };
    rsx! {
        div { class: if compact { "columns sortable compact" } else { "columns sortable" },
            span { class: "idx", "#" }
            div { class: "grow",
                {name(SortBy::Title, "", text("column_title"))}
                if compact { {name(SortBy::Artist, "", text("label_artist"))} }
            }
            {name(SortBy::Album, "album", text("label_album"))}
            {name(SortBy::Added, "added", text("column_added"))}
            {name(SortBy::Released, "released", text("column_released"))}
            {name(SortBy::Duration, "clock", icon(O_SCHEDULE, 16))}
        }
    }
}

/// Whether the user can remove the entry: in an imported playlist, only their own songs.
fn editable(playlist: &PlaylistSummary, entry: &PlaylistEntry) -> bool {
    playlist.local || entry.user_added
}

/// Plays the playlist from `start`, leaving out songs known to be missing.
fn play(playlist: &PlaylistSummary, entries: &[PlaylistEntry], missing: &HashSet<i64>, start: usize) {
    let playable: Vec<(usize, &Track)> = entries.iter().map(|e| &e.track).enumerate().filter(|(i, t)| *i == start || !missing.contains(&t.id)).collect();
    let Some(at) = playable.iter().position(|(i, _)| *i == start) else { return };
    let origin = Origin { kind: OriginKind::Playlist, name: playlist.name.clone() };
    app().player.play(queue_of(playable.into_iter().map(|(_, t)| t)), at, Some(source(playlist.id)), Some(origin));
}

/// Plays or pauses a playlist from its own button, wherever that is.
pub fn start(id: i64) {
    let from = source(id);
    if PLAYBACK.peek().is_from(&from) {
        return app().player.toggle();
    }
    let library = &app().library;
    let (Ok(Some(playlist)), Ok(entries), Ok(missing)) = (library.playlist(id), library.playlist_entries(id), library.missing(id)) else { return };
    let entries = arranged(entries, sort_in(&PREFS.peek().sorts, id));
    let playable: Vec<usize> = (0..entries.len()).filter(|i| !missing.contains(&entries[*i].track.id)).collect();
    let first = match Player::mode_for(&PLAYBACK.peek(), &MODES.peek(), &from) {
        Shuffle::Off => playable.first(),
        _ => playable.choose(&mut rand::rng()),
    };
    if let Some(first) = first {
        play(&playlist, &entries, &missing, *first);
    }
}

#[component]
pub fn Playlist(id: i64) -> Element {
    let playlist = use_db(move || app().library.playlist(id));
    use_hook(|| {
        app().matching.match_playlist(id, false);
        app().sync.check_if_stale(id);
    });
    // Deleted, here or from the library: there is nothing left to show.
    use_effect(move || {
        if playlist.read().is_none() {
            NAV.write().forget(&Route::Playlist(id));
        }
    });
    rsx! {
        if let Some(playlist) = playlist() {
            Loaded { playlist }
        }
    }
}

#[component]
fn Loaded(playlist: PlaylistSummary) -> Element {
    let id = playlist.id;
    let entries = use_db(move || app().library.playlist_entries(id));
    let missing = use_db(move || app().library.missing(id));
    let matches = use_db(move || app().library.match_progress(id));
    let downloaded = use_db(|| app().downloads.downloaded());
    let search = use_signal(String::new);
    let query = search.read().trim().to_string();
    use_details(entries);
    let sort = sort_of(id);
    let compact = PREFS.read().compact;
    let shown = arranged(matching(&entries.read(), &query), sort);
    // Only the playlist's own order can be changed by hand, and only with all of it in sight.
    let movable = query.is_empty() && sort.by == SortBy::Custom;
    let state = PLAYBACK.read();
    let from = source(id);
    let cover = playlist.artwork.clone().or_else(|| entries.read().iter().find_map(|e| e.track.artwork.clone()));
    let searching = MATCHING.read().contains(&id);
    let (total, resolved, matched) = matches();
    let mode = Player::mode_for(&state, &MODES.read(), &from);
    let pause = state.is_from(&from) && state.is_playing();
    let (menu, details, of_cover, name) = (playlist.clone(), playlist.clone(), playlist.clone(), playlist.name.clone());
    let adding = ADDING() == Some(id);
    let picks: Rc<Vec<Pick>> = Rc::new(
        shown
            .iter()
            .map(|e| Pick { track: e.track.id, place: e.place, playable: !missing.read().contains(&e.track.id), removable: editable(&playlist, e) })
            .collect(),
    );
    rsx! {
        Hero { seed: playlist_seed(id), title: playlist.name.clone(), eyebrow: t("label_playlist"), artwork: cover.clone(),
            art: rsx! {
                CoverButton { seed: playlist_seed(id), label: playlist.name.clone(), url: cover, size: 208,
                    onclick: move |_| show(Overlay::EditPlaylist(of_cover.clone())),
                }
            },
            if let Some(text) = playlist.description.as_ref().filter(|d| !d.trim().is_empty()) { div { class: "c2 line2", "{text}" } }
            div { class: "row g6 body-m",
                if playlist.local { Owner {} } else { span { class: "bold", "{playlist.source_label}" } }
                span { class: "c2", {format!(" · {}", meta(&[Some(song_count(playlist.track_count)), (playlist.total_duration_ms > 0).then(|| total_duration(playlist.total_duration_ms))]))} }
            }
            DownloadLine { id }
            if !playlist.local { SyncLine { id, source: playlist.source_label.clone() } }
        }
        div { class: "actions-bar",
            PlayFab { playing: pause, disabled: matched == 0, onclick: move |_| start(id) }
            ModeBtn { shape: shuffle_icon(mode), label: shuffle_label(mode), on: mode != Shuffle::Off, size: 26, onclick: move |_| app().player.cycle_shuffle_for(&source(id)) }
            DownloadButton { playlist: playlist.clone() }
            if !playlist.local {
                IconBtn { shape: O_REFRESH, label: tf("playlist_resync", &[&playlist.source_label]), onclick: move |_| app().sync.sync(id) }
            }
            IconBtn { shape: O_SHARE, label: t("share_playlist"), size: 22, onclick: move |_| show(Overlay::Share { id, name: name.clone() }) }
            IconBtn { shape: F_MORE_VERT, label: t("more_options"), onclick: move |_| show(Overlay::Playlist { playlist: menu.clone(), folders: true }) }
            button { class: if adding { "tool on" } else { "tool" }, "aria-pressed": "{adding}", onclick: move |_| *ADDING.write() = (!adding).then_some(id),
                {icon(O_ADD, 18)}
                {t("action_add")}
            }
            button { class: "tool", onclick: move |_| show(Overlay::EditPlaylist(details.clone())),
                {icon(O_EDIT, 16)}
                {t("playlist_details")}
            }
            div { class: "row g8 tools",
                FilterField { value: search, placeholder: t("playlist_search") }
                SortButton { id }
            }
        }
        if total > 0 && (searching || resolved > matched) {
            div { class: "px", style: "padding-bottom:16px", MatchLine { id, total, resolved, matched, running: searching } }
        }
        if !shown.is_empty() { SortColumns { id, compact } }
        if !query.is_empty() && shown.is_empty() {
            div { class: "px c2", style: "padding-top:16px", {tf("playlist_search_empty", &[&query])} }
        }
        div { class: "list listed", "data-reorder": "playlist:{id}",
            for (i, entry) in shown.iter().enumerate() {
                SavedRow {
                    key: "{i}-{entry.track.id}",
                    track: entry.track.clone(),
                    index: i + 1,
                    columns: Columns { added_at: entry.added_at, released: entry.released.clone() },
                    compact,
                    playing: state.is_current(&from, entry.track.id),
                    missing: missing.read().contains(&entry.track.id),
                    downloaded: downloaded.read().contains(&entry.track.id),
                    drag: movable,
                    remove: editable(&playlist, entry).then_some((id, entry.place)),
                    pick: (from.clone(), picks[i]),
                    onselect: {
                        let (from, picks) = (from.clone(), picks.clone());
                        move |keys| selection::click(&from, &picks, i, keys)
                    },
                    onclick: {
                        let (playlist, shown) = (playlist.clone(), shown.clone());
                        move |_| play(&playlist, &shown, &missing.peek(), i)
                    },
                }
            }
        }
        if query.is_empty() { Similar { id } }
    }
}

#[component]
fn Owner() -> Element {
    let name = PREFS.read().display_name.clone();
    rsx! {
        div { class: "row g8",
            Avatar { name: name.clone(), size: 22 }
            span { class: "bold", if name.trim().is_empty() { {t("app_name")} } else { "{name}" } }
        }
    }
}

// Status lines

/// Whether the playlist is kept offline, following downloads as they go.
fn use_download(id: i64) -> Memo<PlaylistStatus> {
    use_memo(move || {
        REVISION();
        DOWNLOADING();
        app().downloads.status(id).unwrap_or_default()
    })
}

#[component]
fn DownloadButton(playlist: PlaylistSummary) -> Element {
    let status = use_download(playlist.id)();
    let percent = (status.progress * 100.0) as i64;
    let label = if status.downloading() {
        tf("download_downloading", &[&percent])
    } else {
        t(if status.complete() { "download_downloaded" } else { "download_action" })
    };
    rsx! {
        button { class: "icon-btn", "aria-label": "{label}", title: "{label}",
            onclick: move |_| show(if status.kept { Overlay::RemoveDownload(playlist.clone()) } else { Overlay::Quality(playlist.clone()) }),
            if status.downloading() {
                span { class: "ring", style: "--p:{status.progress * 100.0}", {icon(F_STOP, 14)} }
            } else if status.complete() {
                span { class: "dl-done", {icon(F_ARROW_DOWNWARD, 18)} }
            } else {
                {icon(O_ARROW_CIRCLE_DOWN, 26)}
            }
        }
    }
}

#[component]
fn DownloadLine(id: i64) -> Element {
    let status = use_download(id)();
    if !status.kept {
        return rsx! {};
    }
    let size = file_size(status.bytes);
    let busy = status.downloading();
    let text = if busy && status.done == 0 && status.progress == 0.0 {
        t("download_status_preparing")
    } else if busy {
        tf("download_status_progress", &[&status.done, &status.total, &size])
    } else {
        tf("download_status_done", &[&size])
    };
    rsx! {
        div { class: "col g6",
            div { class: "row g8 body-s",
                span { class: if status.complete() { "lime" } else { "c2" }, "{text}" }
                if status.failed > 0 && !busy {
                    span { class: "c3", "· {plural(\"download_failed_count\", status.failed)}" }
                    button { class: "lime bold",
                        onclick: move |_| {
                            if let Some(quality) = status.quality {
                                change(app().downloads.keep(id, quality));
                            }
                        },
                        {t("download_retry")}
                    }
                }
            }
            if busy {
                div { class: "progress", i { style: "width:{status.progress * 100.0}%" } }
            }
        }
    }
}

fn parts(change: &SyncChange) -> String {
    let mut parts = Vec::new();
    if change.added > 0 {
        parts.push(plural("sync_added", change.added as i64));
    }
    if change.removed > 0 {
        parts.push(plural("sync_removed", change.removed as i64));
    }
    parts.join(", ")
}

#[component]
fn SyncLine(id: i64, source: String) -> Element {
    let Some(status) = SYNC.read().get(&id).cloned() else { return rsx! {} };
    let (text, class) = match &status {
        SyncStatus::Running => (tf("sync_running", &[&source]), "c2"),
        SyncStatus::UpToDate => (tf("sync_up_to_date", &[&source]), "c2"),
        SyncStatus::Updated(change) => {
            let parts = parts(change);
            (if parts.is_empty() { t("sync_reordered") } else { tf("sync_updated", &[&parts]) }, "lime")
        }
        SyncStatus::Pending(change) => {
            let parts = parts(change);
            (if parts.is_empty() { tf("sync_pending_order", &[&source]) } else { tf("sync_pending", &[&source, &parts]) }, "")
        }
        SyncStatus::Failed(text) => (text.clone(), "err"),
    };
    rsx! {
        div { class: "row g8",
            if status == SyncStatus::Running { {spinner(14)} }
            span { class: "body-s {class}", "{text}" }
            if matches!(status, SyncStatus::Pending(_)) {
                button { class: "sync-btn", onclick: move |_| app().sync.apply(id), {t("sync_apply")} }
            }
        }
    }
}

#[component]
fn MatchLine(id: i64, total: i64, resolved: i64, matched: i64, running: bool) -> Element {
    let missing = resolved - matched;
    rsx! {
        div { class: "match",
            div { class: "row g12",
                if running { {spinner(16)} }
                div { class: "grow",
                    div { class: "title-s",
                        if running { {tf("match_searching", &[&resolved, &total])} } else { {tf("match_ready", &[&matched, &total])} }
                    }
                    if !running && missing > 0 { div { class: "body-s c2", {plural("match_missing", missing)} } }
                }
                if !running && missing > 0 {
                    Pill { label: t("action_retry"), secondary: true, onclick: move |_| app().matching.match_playlist(id, true) }
                }
            }
            if running {
                div { class: "progress", i { style: "width:{resolved as f64 / total as f64 * 100.0}%" } }
            }
        }
    }
}

// Similar songs

fn similar_source(id: i64) -> String {
    format!("similar:{id}")
}

/// The panel that adds songs to a playlist, in the side panel's place.
#[component]
pub fn AddPanel(id: i64) -> Element {
    let playlist = use_db(move || app().library.playlist(id));
    use_effect(move || {
        if playlist.read().is_none() {
            *ADDING.write() = None;
        }
    });
    let Some(playlist) = playlist() else { return rsx! {} };
    rsx! {
        aside { class: "side adder", "aria-label": t("add_to_playlist"),
            div { class: "side-head",
                h2 { class: "title-m bold line1 grow", {t("add_to_playlist")} }
                IconBtn { shape: F_CLOSE, label: t("action_close"), size: 20, class: "icon-btn small", onclick: move |_| *ADDING.write() = None }
            }
            div { class: "side-body", Similar { id, panel: playlist.name.clone() } }
        }
    }
}

/// Songs to add to a playlist: suggestions, or what a search finds. `panel` is the playlist's
/// name when they are in the side panel.
#[component]
fn Similar(id: i64, #[props(default)] panel: Option<String>) -> Element {
    let tracks = use_db(move || Ok(app().library.playlist_entries(id)?.into_iter().map(|e| e.track).collect::<Vec<_>>()));
    let mut mix = use_signal(|| Load::<Vec<RemoteSong>>::Loading);
    let mut busy = use_signal(|| false);
    // Songs the mix showed before: a refresh brings others while there are.
    let mut seen = use_signal(HashSet::<String>::new);
    let mut adding = use_signal(HashSet::<String>::new);
    let mut refresh = move || {
        if busy() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let (own, skip) = (tracks.peek().clone(), seen.peek().clone());
            let (songs, restarted) = rt::run(async move {
                let songs = app().radio.suggestions(&own, &skip).await;
                if songs.is_empty() && !skip.is_empty() { (app().radio.suggestions(&own, &HashSet::new()).await, true) } else { (songs, false) }
            })
            .await;
            if restarted {
                seen.write().clear();
            }
            seen.write().extend(songs.iter().map(radio::song_key));
            let failed = songs.is_empty() && !tracks.peek().is_empty();
            mix.set(if failed { Load::Failed(t("similar_songs_error")) } else { Load::Ready(songs) });
            busy.set(false);
        });
    };
    let query = use_signal(String::new);
    let settled = use_debounced(query, 400);
    let mut results = use_signal(|| None::<Load<Vec<RemoteSong>>>);
    use_resource(move || {
        let text = settled();
        async move {
            if text.chars().count() < 2 {
                return results.set(None);
            }
            results.set(Some(Load::Loading));
            let own = tracks.peek().clone();
            results.set(Some(match rt::run(async move { app().radio.search_to_add(&text, &own).await }).await {
                Ok(songs) => Load::Ready(songs),
                Err(e) => Load::Failed(user_message(&e, &t("error_search"))),
            }));
        }
    });
    let searching = !query.read().trim().is_empty();
    let listed = if searching { results() } else { Some(mix()) };
    let added: HashSet<String> = tracks.read().iter().map(|t| text::song_key(&t.title, &t.artist)).chain(adding()).collect();
    let state = PLAYBACK.read();
    let from = similar_source(id);
    let refresh_button = rsx! {
        if !searching {
            if busy() {
                span { class: "icon-btn", {spinner(20)} }
            } else {
                IconBtn { shape: O_REFRESH, label: t("similar_songs_refresh"), onclick: move |_| refresh() }
            }
        }
    };
    rsx! {
        div { class: "col g12 px", style: if panel.is_some() { "padding-top:4px;padding-bottom:8px" } else { "padding-top:24px;padding-bottom:8px" },
            // The mix is fetched when the section first comes into view.
            onvisible: move |e| {
                if e.data().is_intersecting().unwrap_or(false) && *mix.peek() == Load::Loading {
                    refresh();
                }
            },
            if panel.is_none() {
                div { class: "row",
                    div { class: "grow",
                        h2 { class: "title-l", {t("similar_songs_title")} }
                        div { class: "body-s c2", {t("similar_songs_subtitle")} }
                    }
                    {refresh_button.clone()}
                }
            }
            TextField { value: query, placeholder: t("similar_songs_search"), shape: O_SEARCH, ClearBtn { value: query } }
            if let Some(name) = panel.clone().filter(|_| !searching) {
                div { class: "row",
                    div { class: "grow body-s c2", {tf("add_panel_songs", &[&name])} }
                    {refresh_button}
                }
            }
        }
        match listed {
            None => rsx! {},
            Some(Load::Loading) => loading_row(),
            Some(Load::Failed(e)) => rsx! { div { class: "px body-s err", "{e}" } },
            Some(Load::Ready(songs)) if songs.is_empty() => rsx! {
                div { class: "px c2", {t(if searching { "similar_songs_no_results" } else { "similar_songs_empty" })} }
            },
            Some(Load::Ready(songs)) => rsx! {
                div { class: "list",
                    for (i, song) in songs.iter().enumerate() {
                        RemoteRow {
                            key: "{song.video_id}",
                            playing: state.is_from(&from) && state.current().is_some_and(|c| c.title == song.title && c.artwork == song.thumbnail),
                            song: song.clone(),
                            onclick: {
                                let songs = songs.clone();
                                move |_| app().player.play(app().radio.queue_items(&songs), i, Some(similar_source(id)), None)
                            },
                            if added.contains(&radio::song_key(song)) {
                                span { class: "icon-btn lime", title: t("similar_songs_added"), {icon(O_CHECK_CIRCLE, 24)} }
                            } else {
                                IconBtn { shape: O_ADD_CIRCLE_OUTLINE, label: t("similar_songs_add"),
                                    onclick: {
                                        let song = song.clone();
                                        move |_| {
                                            let key = radio::song_key(&song);
                                            adding.write().insert(key.clone());
                                            if let Err(e) = app().library.add_imported_to_playlist(id, &radio::to_imported(&song)) {
                                                log::error!("could not add a song: {e}");
                                            }
                                            adding.write().remove(&key);
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_songs() {
        let entry = |id: i64, title: &str, released: Option<&str>| PlaylistEntry {
            track: Track { id, title: title.into(), artist: "X".into(), album: None, duration_ms: None, artwork: None, favorite: false },
            user_added: false,
            place: id as usize,
            added_at: 10,
            released: released.map(str::to_string),
        };
        let entries = vec![entry(0, "Órfão", Some("2001")), entry(1, "azul", None), entry(2, "Zelo", Some("2000-05-01"))];
        let ids = |sort| arranged(entries.clone(), sort).iter().map(|e| e.track.id).collect::<Vec<_>>();
        assert_eq!(ids(Sort::default()), [0, 1, 2]);
        assert_eq!(ids(Sort::new(SortBy::Title)), [1, 0, 2]);
        assert_eq!(ids(Sort::new(SortBy::Released)), [0, 2, 1]);
        assert_eq!(ids(Sort::new(SortBy::Released).choose(SortBy::Released)), [2, 0, 1]);
        assert_eq!(ids(Sort::new(SortBy::Added)), [0, 1, 2]);
    }

    #[test]
    fn finds_without_accents() {
        let track = Track { id: 1, title: "Evidências".into(), artist: "Chitãozinho".into(), album: None, duration_ms: None, artwork: None, favorite: false };
        assert!(matches_query(&track, &fold("evidencias")));
        assert!(matches_query(&track, &fold("CHITÃO")));
        assert!(!matches_query(&track, &fold("outra")));
    }
}
