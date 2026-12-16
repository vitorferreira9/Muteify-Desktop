//! Search: the library, YouTube Music and lyrics at once; Explore while the field is empty.

use dioxus::prelude::*;
use futures_util::future::join_all;
use std::collections::HashSet;
use std::time::Duration;

use super::icons::*;
use super::kit::*;
use super::state::*;
use super::{overlays::queue_of, playlist};
use crate::app::app;
use crate::core::strings::{self, t, tf};
use crate::core::text::{clean_title, song_count, text_key, title_key};
use crate::core::{rt, user_message};
use crate::data::explore::{chosen_country, device_country};
use crate::data::{lyrics, radio, youtube};
use crate::model::*;

const MAX_REMOTE: usize = 20;
const MAX_PODCASTS: usize = 10;
/// Artists checked against the query: a misspelled name can put the right one second.
const ARTIST_CANDIDATES: usize = 3;
/// How many results have their lyrics checked: the right song is nearly always in the top few.
const LYRIC_CANDIDATES: usize = 6;
const LYRIC_TIMEOUT: Duration = Duration::from_secs(4);
/// Songs shown per local section; the rest are a search away.
const MAX_LOCAL: usize = 5;
const FIELD: &str = "search-field";

/// YouTube Music's answer to a query.
#[derive(Clone, PartialEq, Default)]
struct Results {
    songs: Vec<RemoteSong>,
    /// Songs whose lyrics hold what was typed, with the line that does.
    lyric_matches: Vec<(RemoteSong, String)>,
    checking_lyrics: bool,
    /// The artist the query names.
    artist: Option<RemoteArtist>,
    podcasts: Vec<RemotePodcast>,
    /// The query names the first show ("flow podcast"): its row leads, before any song.
    podcast_first: bool,
}

/// Opens Search with the cursor in its field, which is in the top bar.
pub fn focus() {
    open(Route::Root(Tab::Search));
    document::eval(&format!("setTimeout(() => document.getElementById('{FIELD}')?.select(), 50)"));
}

/// The field in the top bar: typing opens the Search page, from any other.
#[component]
pub fn SearchField() -> Element {
    let query = QUERY.signal();
    let explore = *NAV.read().current() == Route::Root(Tab::Search) && query.read().trim().is_empty();
    rsx! {
        label { class: "search",
            {icon(O_SEARCH, 22)}
            input {
                id: FIELD,
                value: "{query}",
                placeholder: t("search_hint"),
                "aria-label": t("search_hint"),
                maxlength: "200",
                spellcheck: "false",
                autocomplete: "off",
                onclick: move |_| open(Route::Root(Tab::Search)),
                oninput: move |e| {
                    *QUERY.write() = e.value();
                    open(Route::Root(Tab::Search));
                },
            }
            ClearBtn { value: query }
            span { class: "bar-line" }
            IconBtn { shape: O_EXPLORE, label: t("search_explore"), size: 22, class: if explore { "icon-btn small on" } else { "icon-btn small" },
                onclick: move |_| {
                    *QUERY.write() = String::new();
                    open(Route::Root(Tab::Search));
                },
            }
        }
    }
}

fn names_artist(key: &str, name: &str) -> bool {
    let name = text_key(name);
    !name.is_empty() && ((key.chars().count() >= 3 && name.starts_with(key)) || key.starts_with(&name))
}

async fn search(query: String, lyric: bool) -> anyhow::Result<Results> {
    let typed = if lyric { lyrics::snippet(&query) } else { query.clone() };
    // A line of a song never names an artist or a show; those searches are skipped for one.
    let artist = async {
        if lyric {
            return None;
        }
        let key = text_key(&query);
        youtube::search_artists(&query).await.ok()?.into_iter().take(ARTIST_CANDIDATES).find(|a| names_artist(&key, &a.name))
    };
    let podcasts = async {
        if lyric {
            return Vec::new();
        }
        let mut found = youtube::search_podcasts(&query).await.unwrap_or_default();
        found.truncate(MAX_PODCASTS);
        found
    };
    let (songs, artist, podcasts) = tokio::join!(youtube::search(&typed, SearchKind::Songs), artist, podcasts);
    let mut songs = songs?;
    songs.truncate(MAX_REMOTE);
    let key = text_key(&query);
    let podcast_first = podcasts.first().is_some_and(|p| {
        let title = text_key(&p.title);
        key.chars().count() >= 3 && !title.is_empty() && (title.starts_with(&key) || key.starts_with(&title))
    });
    Ok(Results { checking_lyrics: lyric && !songs.is_empty(), songs, artist, podcasts, podcast_first, ..Default::default() })
}

/// Songs only, by name, artist or a line of the lyrics.
pub async fn songs(query: String) -> anyhow::Result<Vec<RemoteSong>> {
    let typed = if lyrics::looks_like_lyrics(&query) { lyrics::snippet(&query) } else { query };
    let mut songs = youtube::search(&typed, SearchKind::Songs).await?;
    songs.truncate(MAX_REMOTE);
    Ok(songs)
}

/// Moves up the songs whose lyrics hold the query; other versions of them stay below.
async fn confirm(query: String, results: Results) -> Results {
    let hits = join_all(results.songs.iter().take(LYRIC_CANDIDATES).map(|song| {
        let query = &query;
        async move {
            let lines = tokio::time::timeout(LYRIC_TIMEOUT, app().lyrics.lines_for(&song.title, &song.artist_line(), song.duration_ms)).await.ok()?;
            Some((title_key(&song.title), lyrics::find_line(&lines, query)?))
        }
    }))
    .await;
    let mut seen = HashSet::new();
    let lyric_matches: Vec<(RemoteSong, String)> = hits
        .into_iter()
        .flatten()
        .filter(|(key, _)| seen.insert(key.clone()))
        .filter_map(|(key, line)| {
            let versions: Vec<&RemoteSong> = results.songs.iter().filter(|s| title_key(&s.title) == key).collect();
            let plain = versions.iter().find(|s| clean_title(&s.title) == s.title).or(versions.first())?;
            Some(((*plain).clone(), line))
        })
        .collect();
    let songs = results.songs.iter().filter(|s| !lyric_matches.iter().any(|(m, _)| m.video_id == s.video_id)).cloned().collect();
    Results { songs, lyric_matches, checking_lyrics: false, ..results }
}

/// Remembers the query once it led somewhere: a song played or a page opened.
fn remember(query: Signal<String>) {
    app().prefs.add_recent_search(&query.peek());
}

fn play_remote(song: &RemoteSong) {
    app().player.play(vec![app().radio.queue_item(song, false)], 0, Some("search".into()), None);
}

/// A result is the song playing when it was started from search with the same title and cover.
fn is_playing(song: &RemoteSong) -> bool {
    let state = PLAYBACK.read();
    state.is_from("search") && state.current().is_some_and(|c| c.title == song.title && c.artwork == song.thumbnail)
}

#[component]
pub fn Search() -> Element {
    let query = QUERY.signal();
    let local = use_debounced(query, 150);
    let settled = use_debounced(query, 400);
    let saved = use_db(move || if local.read().is_empty() { Ok(Vec::new()) } else { app().library.search_saved(&local.read()) });
    let played = use_db(move || if local.read().is_empty() { Ok(Vec::new()) } else { app().library.search_played(&local.read()) });
    let playlists = use_db(move || if local.read().is_empty() { Ok(Vec::new()) } else { app().library.search_playlists(&local.read()) });
    let mut remote = use_signal(|| None::<Load<Results>>);
    // Keys, so "Djavan" and "djavan " do not search twice.
    let mut last = use_signal(String::new);
    use_resource(move || {
        let text = settled();
        async move {
            let key = text_key(&text);
            if text.chars().count() < 2 {
                last.set(String::new());
                return remote.set(None);
            }
            if *last.peek() == key && !matches!(*remote.peek(), Some(Load::Loading) | None) {
                return;
            }
            last.set(key);
            remote.set(Some(Load::Loading));
            let lyric = lyrics::looks_like_lyrics(&text);
            match rt::run(search(text.clone(), lyric)).await {
                Err(e) => remote.set(Some(Load::Failed(user_message(&e, &t("error_search"))))),
                Ok(found) => {
                    let checking = found.checking_lyrics;
                    // The plain results show right away; the confirmed ones then move up.
                    remote.set(Some(Load::Ready(found.clone())));
                    if checking {
                        remote.set(Some(Load::Ready(rt::run(confirm(text, found)).await)));
                    }
                }
            }
        }
    });
    let blank = query.read().trim().is_empty();
    // The search whose alternative versions are open; typing another one goes back to its results.
    let mut alternative = use_signal(String::new);
    let text = local();
    let exploring = !text.is_empty() && alternative() == text;
    rsx! {
        div { class: "col g4", style: "padding-top:16px",
            // Explore stays loaded while a search covers it.
            div { hidden: !blank, Blank { query } }
            if !blank {
                if text.chars().count() >= 2 {
                    div { class: "chips",
                        Chip { label: t("search_alternative"), on: exploring,
                            onclick: {
                                let text = text.clone();
                                move |_| alternative.set(if exploring { String::new() } else { text.clone() })
                            },
                        }
                    }
                }
                if exploring { Alternatives { query, text } } else { Answers { query, text, saved: saved(), played: played(), playlists: playlists(), remote: remote() } }
            }
        }
    }
}

#[component]
fn Answers(query: Signal<String>, text: String, saved: Vec<Track>, played: Vec<Track>, playlists: Vec<PlaylistSummary>, remote: Option<Load<Results>>) -> Element {
    let loaded = match &remote {
        Some(Load::Ready(results)) => Some(results.clone()),
        _ => None,
    };
    let failed = match &remote {
        Some(Load::Failed(text)) => Some(text.clone()),
        _ => None,
    };
    let local = !saved.is_empty() || !played.is_empty() || !playlists.is_empty();
    let found = loaded.clone().unwrap_or_default();
    let answered = !found.lyric_matches.is_empty() || !found.songs.is_empty() || !found.podcasts.is_empty() || found.artist.is_some();
    if !local && !answered && (loaded.is_some() || failed.is_some()) {
        return rsx! {
            Empty { shape: O_SEARCH_OFF, title: t("search_nothing_found"), message: failed.unwrap_or_else(|| tf("search_no_match", &[&text])) }
        };
    }
    let by_lyrics = !found.lyric_matches.is_empty();
    let top = if found.artist.is_none() && !by_lyrics && !found.podcast_first && !found.checking_lyrics { found.songs.first().cloned() } else { None };
    let rest: Vec<RemoteSong> = found.songs.iter().skip(top.is_some() as usize).cloned().collect();
    let rest_title = if top.is_some() {
        "search_more_songs"
    } else if found.artist.is_some() {
        "label_songs"
    } else if by_lyrics {
        "search_other_versions"
    } else {
        "search_on_ytm"
    };
    rsx! {
        if by_lyrics {
            {list_header(t("search_by_lyrics"))}
            for (song, line) in found.lyric_matches.clone() {
                div { key: "{song.video_id}",
                    RemoteRow { song: song.clone(), playing: is_playing(&song),
                        onclick: move |_| {
                            remember(query);
                            play_remote(&song);
                        },
                    }
                    div { class: "quote c2",
                        span { class: "lime", {icon(O_FORMAT_QUOTE, 18)} }
                        span { class: "line2", "{line}" }
                    }
                }
            }
        }
        if found.checking_lyrics {
            div { class: "row g12 px c2", style: "padding-top:12px;padding-bottom:12px", {spinner(18)} {t("search_checking_lyrics")} }
        }
        if found.podcast_first { Podcasts { title: t("label_podcasts"), podcasts: found.podcasts.clone(), query } }
        if let Some(artist) = found.artist.clone() {
            {list_header(t("search_top_result"))}
            div { class: "px",
                button { class: "card top-result", "aria-label": tf("open_named", &[&artist.name]),
                    onclick: {
                        let artist = artist.clone();
                        move |_| {
                            remember(query);
                            open(Route::RemoteArtist { id: artist.browse_id.clone(), name: artist.name.clone() });
                        }
                    },
                    Art { seed: artist.name.clone(), label: artist.name.clone(), url: artist.thumbnail.clone(), size: 88, radius: 44 }
                    span { class: "grow", style: "padding-left:4px",
                        div { class: "title-l bold line2", "{artist.name}" }
                        div { class: "c2 line1", {meta(&[Some(t("label_artist")), artist.subtitle.clone()])} }
                    }
                    span { class: "c2", {icon(O_KEYBOARD_ARROW_RIGHT, 24)} }
                }
            }
        }
        if let Some(song) = top {
            {list_header(t("search_top_result"))}
            TopSong { song, query }
        }
        Local { title: t("in_your_library"), tracks: saved, query }
        Local { title: t("search_played_before"), tracks: played, query }
        if !playlists.is_empty() {
            {list_header(t("search_your_playlists"))}
            for p in playlists {
                Row {
                    key: "{p.id}",
                    title: p.name.clone(),
                    subtitle: meta(&[Some(t("label_playlist")), Some(song_count(p.track_count))]),
                    seed: playlist_seed(p.id),
                    artwork: p.artwork.clone(),
                    playing: PLAYBACK.read().is_from(&playlist::source(p.id)),
                    onclick: move |_| {
                        remember(query);
                        open(Route::Playlist(p.id));
                    },
                }
            }
        }
        if remote == Some(Load::Loading) {
            {list_header(t("search_on_ytm"))}
            {loading_row()}
        }
        if !rest.is_empty() {
            {list_header(t(rest_title))}
            for song in rest {
                RemoteRow { key: "{song.video_id}", song: song.clone(), playing: is_playing(&song),
                    onclick: move |_| {
                        remember(query);
                        play_remote(&song);
                    },
                }
            }
        }
        if !found.podcast_first && !found.podcasts.is_empty() { Podcasts { title: t("label_podcasts"), podcasts: found.podcasts.clone(), query } }
    }
}

/// What users uploaded for the search, each played as the version it is.
#[component]
fn Alternatives(query: Signal<String>, text: String) -> Element {
    let (state, retry) = use_load("error_search", move || {
        let text = text.clone();
        async move { radio::uploads(&text).await }
    });
    let playing = PLAYBACK.read().current().and_then(|c| c.video_id.clone());
    rsx! {
        match state() {
            Load::Loading => loading_row(),
            Load::Failed(e) => rsx! { FailedPage { title: t("search_alternative_title"), text: e, retry } },
            Load::Ready(found) if found.is_empty() => rsx! {
                Empty { shape: O_SEARCH_OFF, title: t("search_nothing_found"), message: t("search_alternative_empty") }
            },
            Load::Ready(found) => rsx! {
                {list_header(t("search_alternative_title"))}
                for song in found {
                    RemoteRow {
                        key: "{song.video_id}",
                        playing: Some(&song.video_id) == playing.as_ref(),
                        subtitle: song.artist_line(),
                        exact: true,
                        song: song.clone(),
                        onclick: move |_| {
                            remember(query);
                            app().player.play(vec![app().radio.queue_item(&song, true)], 0, Some("search".into()), None);
                        },
                    }
                }
            },
        }
    }
}

/// Big card for the first result: cover, title, artist and a round play button.
#[component]
fn TopSong(song: RemoteSong, query: Signal<String>) -> Element {
    let playing = is_playing(&song);
    rsx! {
        div { class: "px",
            button { class: "card top-result", "aria-label": tf("play_named", &[&song.title]),
                oncontextmenu: {
                    let song = song.clone();
                    move |_| show(Overlay::Track(remote_song(&song, false)))
                },
                onclick: {
                    let song = song.clone();
                    move |_| {
                        remember(query);
                        play_remote(&song);
                    }
                },
                Art { seed: remote_seed(&song), label: song.title.clone(), url: song.thumbnail.clone(), size: 88, radius: 12 }
                span { class: "grow", style: "padding-left:4px",
                    div { class: if playing { "title-l bold line2 lime" } else { "title-l bold line2" }, "{song.title}" }
                    div { class: "c2 line1", {meta(&[Some(t("label_song")), Some(song.artist_line())])} }
                }
                if playing { {playing_mark()} } else {
                    span { class: "lime-disc", style: "width:48px;height:48px", {icon(F_PLAY_ARROW, 28)} }
                }
            }
        }
    }
}

#[component]
fn Local(title: String, tracks: Vec<Track>, query: Signal<String>) -> Element {
    rsx! {
        if !tracks.is_empty() {
            {list_header(title)}
            for track in tracks.into_iter().take(MAX_LOCAL) {
                SavedRow { key: "{track.id}", playing: PLAYBACK.read().is_current("search", track.id), track: track.clone(),
                    onclick: move |_| {
                        remember(query);
                        app().player.play(queue_of([&track]), 0, Some("search".into()), None);
                    },
                }
            }
        }
    }
}

#[component]
fn Podcasts(title: String, podcasts: Vec<RemotePodcast>, query: Signal<String>) -> Element {
    rsx! {
        div { style: "padding:12px 0",
            Carousel { title,
                for p in podcasts {
                    CoverCard {
                        key: "{p.browse_id}",
                        seed: p.title.clone(),
                        title: p.title.clone(),
                        subtitle: p.author.clone().unwrap_or_else(|| t("label_podcast")),
                        image: p.thumbnail.clone(),
                        onclick: move |_| {
                            remember(query);
                            open(Route::Podcast { id: p.browse_id.clone(), title: p.title.clone() });
                        },
                    }
                }
            }
        }
    }
}

/// The page of an empty field: recent searches, a hint and Explore.
#[component]
fn Blank(query: Signal<String>) -> Element {
    let recent = PREFS.read().recent_searches.clone();
    rsx! {
        if !recent.is_empty() {
            div { class: "row", style: "padding:0 8px 0 20px",
                h2 { class: "title-l grow", {t("search_recent")} }
                TextBtn { label: t("action_clear"), class: "c2", onclick: move |_| app().prefs.edit(|p| p.recent_searches.clear()) }
            }
            for text in recent {
                RecentRow { key: "{text}", text, query }
            }
        }
        div { class: "px", style: "padding-top:12px;padding-bottom:12px",
            div { class: "card", style: "max-width:560px",
                span { class: "lime-disc", {icon(O_LYRICS, 22)} }
                div { class: "grow",
                    div { class: "title-s", {t("search_lyrics_tip_title")} }
                    div { class: "body-s c2", {t("search_lyrics_tip")} }
                }
            }
        }
        ExploreSection { query }
    }
}

#[component]
fn RecentRow(text: String, query: Signal<String>) -> Element {
    let (pick, remove) = (text.clone(), text.clone());
    rsx! {
        div { class: "track tap", style: "min-height:48px;padding:0 0 0 8px", role: "button", tabindex: "0", onclick: move |_| query.set(pick.clone()),
            span { class: "c3", {icon(O_HISTORY, 20)} }
            span { class: "body-l line1 grow", "{text}" }
            IconBtn { shape: O_CLOSE, label: tf("search_remove_recent", &[&text]), size: 18,
                onclick: move |_| app().prefs.edit(|p| p.recent_searches.retain(|s| *s != remove)),
            }
        }
    }
}

// Explore

fn country_name(code: &str) -> String {
    if code == youtube::GLOBAL_CHARTS {
        return t("region_global");
    }
    COUNTRIES.read().iter().find(|(c, _)| c == code).map_or_else(|| code.to_string(), |(_, name)| name.clone())
}

#[component]
fn ExploreSection(query: Signal<String>) -> Element {
    let language = use_memo(|| {
        // Read to load the pages again in another language.
        let _ = PREFS.read().language.len();
        strings::code()
    });
    let country = use_memo(|| chosen_country(PREFS.read().explore_country.clone()));
    let mut again = use_signal(|| 0);
    let mut charts = use_signal(|| Load::<RemoteCharts>::Loading);
    use_resource(move || {
        again();
        let (country, language) = (country(), language());
        async move {
            charts.set(Load::Loading);
            charts.set(match rt::run(async move { app().explore.charts(&country, language).await }).await {
                Ok(found) => Load::Ready(found),
                Err(e) => Load::Failed(e.to_string()),
            });
        }
    });
    let genres = use_resource(move || {
        let language = language();
        rt::run(async move { app().explore.genres(language).await })
    });
    let podcasts = use_resource(|| rt::run(async { youtube::popular_podcasts().await.unwrap_or_default() }));
    let mut opening = use_signal(|| None::<String>);
    let mut error = use_signal(|| None::<String>);
    let mut open_chart = move |chart: RemoteChart| {
        if opening.peek().is_some() {
            return;
        }
        opening.set(Some(chart.browse_id.clone()));
        error.set(None);
        spawn(async move {
            let failed = tf("error_chart", &[&chart.title]);
            match rt::run(async move { app().explore.open(&chart).await }).await {
                Ok(id) => open(Route::Playlist(id)),
                Err(e) => error.set(Some(user_message(&e, &failed))),
            }
            opening.set(None);
        });
    };
    let here = device_country();
    let fixed: Vec<String> = here.into_iter().chain([youtube::GLOBAL_CHARTS.to_string()]).collect();
    let current = country();
    let other = (!fixed.contains(&current)).then(|| current.clone());
    let choose = |code: String| app().prefs.edit(|p| p.explore_country = Some(code));
    rsx! {
        div { class: "px", {screen_title(t("search_explore"))} }
        div { class: "chips", style: "padding-bottom:12px",
            for code in fixed {
                Chip { key: "{code}", label: country_name(&code), on: code == current, onclick: move |_| choose(code.clone()) }
            }
            Chip { label: other.as_deref().map_or_else(|| t("explore_other_country"), country_name), on: other.is_some(), arrow: true, onclick: move |_| show(Overlay::Country) }
        }
        match charts() {
            Load::Loading => rsx! { div { class: "row middle", style: "height:200px", {spinner(28)} } },
            Load::Failed(_) => rsx! {
                div { class: "col g4 px", style: "align-items:flex-start",
                    div { class: "body-s err", {t("explore_charts_failed")} }
                    TextBtn { label: t("action_retry"), onclick: move |_| again += 1 }
                }
            },
            Load::Ready(found) => rsx! {
                div { class: "col g16", style: "padding-bottom:12px",
                    if !found.playlists.is_empty() {
                        Carousel { title: tf("explore_trending_in", &[&country_name(&current)]), error: error(),
                            for chart in found.playlists {
                                CoverCard {
                                    key: "{chart.browse_id}",
                                    seed: chart.title.clone(),
                                    title: chart.title.clone(),
                                    subtitle: t("explore_chart_description"),
                                    image: chart.thumbnail.clone(),
                                    loading: opening.read().as_ref() == Some(&chart.browse_id),
                                    onclick: move |_| open_chart(chart.clone()),
                                }
                            }
                        }
                    }
                    if !found.artists.is_empty() {
                        Carousel { title: t("explore_top_artists"),
                            for artist in found.artists {
                                ArtistCard { key: "{artist.browse_id}", artist, size: SMALL_COVER }
                            }
                        }
                    }
                }
            },
        }
        if let Some(found) = podcasts().filter(|p| !p.is_empty()) {
            PopularPodcasts { podcasts: found }
        }
        if let Some(found) = genres().filter(|g| !g.is_empty()) {
            {list_header(t("explore_genres"))}
            div { class: "genres",
                for (index, genre) in found.into_iter().enumerate() {
                    Genre { key: "{genre.title}", genre: genre.clone(), index, onclick: move |_| query.set(genre.title.clone()) }
                }
            }
        }
    }
}

#[component]
fn PopularPodcasts(podcasts: Vec<RemotePodcast>) -> Element {
    rsx! {
        div { style: "padding-bottom:12px",
            Carousel { title: t("explore_top_podcasts"),
                for p in podcasts.into_iter().take(20) {
                    CoverCard {
                        key: "{p.browse_id}",
                        seed: p.title.clone(),
                        title: p.title.clone(),
                        subtitle: p.author.clone().unwrap_or_else(|| t("label_podcast")),
                        image: p.thumbnail.clone(),
                        onclick: move |_| open(Route::Podcast { id: p.browse_id.clone(), title: p.title.clone() }),
                    }
                }
            }
        }
    }
}

#[component]
pub fn ArtistCard(artist: RemoteArtist, #[props(default = LARGE_COVER)] size: u32) -> Element {
    rsx! {
        CoverCard {
            seed: artist.name.clone(),
            title: artist.name.clone(),
            subtitle: artist.subtitle.clone().unwrap_or_else(|| t("label_artist")),
            image: artist.thumbnail.clone(),
            size,
            round: true,
            onclick: move |_| open(Route::RemoteArtist { id: artist.browse_id.clone(), name: artist.name.clone() }),
        }
    }
}

#[component]
fn Genre(genre: RemoteGenre, index: usize, onclick: EventHandler<()>) -> Element {
    let title = genre.title.clone();
    let mut cover = use_signal(|| app().explore.cached_cover(&genre.title));
    use_future(move || {
        let title = title.clone();
        async move {
            let found = rt::run(async move { app().explore.genre_cover(&title).await }).await;
            if found.is_some() {
                cover.set(found);
            }
        }
    });
    // YouTube Music's own color for the genre, deepened so white text reads on it; by position
    // when it has none, so neighbors never share a gradient.
    let background = match genre.color {
        Some(c) => format!("linear-gradient(135deg, color-mix(in srgb, #{c:06X}, #000 15%), color-mix(in srgb, #{c:06X}, #000 55%))"),
        None => gradient(index),
    };
    rsx! {
        button { class: "genre", style: "background:{background}", onclick: move |_| onclick.call(()),
            b { class: "line2", "{genre.title}" }
            if let Some(url) = cover() { img { src: cover_url(&url), alt: "", loading: "lazy" } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::names_artist;

    #[test]
    fn knows_when_a_query_names_an_artist() {
        assert!(names_artist("djavan", "Djavan"));
        assert!(names_artist("djavan ao vivo", "Djavan"));
        assert!(names_artist("marilia m", "Marília Mendonça"));
        assert!(!names_artist("ma", "Marília Mendonça"));
        assert!(!names_artist("oceano", "Djavan"));
    }
}
