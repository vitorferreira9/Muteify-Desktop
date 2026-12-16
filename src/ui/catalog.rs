//! Pages of the online catalog: an artist, an album and a podcast.

use dioxus::prelude::*;
use std::collections::HashSet;

use super::kit::*;
use super::library::radio_from;
use super::search::ArtistCard;
use super::state::*;
use crate::app::app;
use crate::core::rt;
use crate::core::strings::{t, tf};
use crate::core::text::duration;
use crate::data::{details, youtube};
use crate::model::*;
use crate::player::queue::{Origin, OriginKind, QueueItem};

const TOP_SONGS: usize = 5;
/// As Spotify shows: the full list would bury the albums below.
const EXPANDED_SONGS: usize = 10;

#[component]
pub fn RemoteArtist(id: String, name: String) -> Element {
    let wanted = id.clone();
    let (page, retry) = use_load("error_ytm_open", move || {
        let id = wanted.clone();
        async move { youtube::artist(&id).await }
    });
    match page() {
        Load::Loading => loading_page(&name),
        Load::Failed(text) => rsx! { FailedPage { title: name, text, retry } },
        Load::Ready(page) => rsx! { ArtistPage { id, page } },
    }
}

#[component]
fn ArtistPage(id: String, page: RemoteArtistPage) -> Element {
    let mut more = use_signal(|| None::<Vec<RemoteSong>>);
    let mut loading_more = use_signal(|| false);
    let mut mixing = use_signal(|| false);
    let source = format!("yt:{id}");
    let songs = more().unwrap_or_else(|| page.top_songs.iter().take(TOP_SONGS).cloned().collect());
    let can_show_more = more.read().is_none() && (page.top_songs_browse_id.is_some() || page.top_songs.len() > TOP_SONGS);
    let top = page.top_songs.clone();
    let list = page.top_songs_browse_id.clone();
    let show_more = move |()| {
        let (top, list) = (top.clone(), list.clone());
        loading_more.set(true);
        spawn(async move {
            // The playlist repeats the top five first; the page's order stays and the next ones
            // are added. When it fails, "see more" stays and the songs shown keep working.
            let next = match list {
                Some(list) => rt::run(async move { youtube::playlist_songs(&list).await }).await,
                None => Ok(Vec::new()),
            };
            if let Ok(next) = next {
                let mut seen = HashSet::new();
                more.set(Some(top.into_iter().chain(next).filter(|s| seen.insert(s.video_id.clone())).take(EXPANDED_SONGS).collect()));
            }
            loading_more.set(false);
        });
    };
    let play = {
        // Every song known plays, not only the five on screen.
        let (all, source, name) = (more().unwrap_or_else(|| page.top_songs.clone()), source.clone(), page.name.clone());
        use_callback(move |index: usize| {
            let origin = Origin { kind: OriginKind::Artist, name: name.clone() };
            app().player.play(app().radio.queue_items(&all), index, Some(source.clone()), Some(origin));
        })
    };
    let mix = {
        let (first, source) = (songs.first().cloned(), source.clone());
        move |()| {
            let Some(song) = first.clone().filter(|_| !mixing()) else { return };
            let source = format!("{source}:mix");
            mixing.set(true);
            spawn(async move {
                match rt::run(radio_from(app().radio.queue_item(&song, false))).await {
                    Ok(queue) => app().player.play(queue, 0, Some(source), None),
                    Err(_) => play(0),
                }
                mixing.set(false);
            });
        }
    };
    let state = PLAYBACK.read();
    let playing_here = state.is_from(&source) && state.is_playing();
    rsx! {
        div { class: "banner",
            Art { seed: page.name.clone(), label: page.name.clone(), url: page.banner.clone(), size: 0, radius: 0 }
            div { class: "shade" }
            div { class: "px", style: "position:absolute;left:0;right:0;bottom:0",
                h1 { class: "hero-title line2", "{page.name}" }
                if let Some(text) = &page.listeners { div { class: "c2", "{text}" } }
            }
        }
        if !songs.is_empty() {
            div { class: "actions-bar",
                PlayFab { playing: playing_here,
                    onclick: {
                        let source = source.clone();
                        move |_| if PLAYBACK.peek().is_from(&source) { app().player.toggle() } else { play(0) }
                    },
                }
                if mixing() { {spinner(32)} } else {
                    Pill { label: tf("mix_named", &[&page.name]), secondary: true, onclick: mix }
                }
            }
            {list_header(t("label_popular"))}
            div { class: "list",
                for (i, song) in songs.into_iter().enumerate() {
                    RemoteRow {
                        key: "{song.video_id}",
                        index: i + 1,
                        playing: state.is_from(&source) && state.current().is_some_and(|c| c.video_id.as_ref() == Some(&song.video_id)),
                        song,
                        onclick: move |_| play(i),
                    }
                }
            }
            if can_show_more {
                if loading_more() { {loading_row()} } else {
                    div { class: "px", style: "padding-top:4px;padding-bottom:4px", Pill { label: t("action_see_more"), secondary: true, onclick: show_more } }
                }
            }
        }
        for (title, albums) in page.shelves {
            div { key: "{title}", style: "padding-top:16px",
                Carousel { title: title.clone(),
                    for album in albums {
                        CoverCard {
                            key: "{album.browse_id}",
                            seed: album.title.clone(),
                            title: album.title.clone(),
                            subtitle: album.subtitle.clone(),
                            image: album.thumbnail.clone(),
                            onclick: move |_| open(Route::RemoteAlbum { id: album.browse_id.clone(), title: album.title.clone() }),
                        }
                    }
                }
            }
        }
        if !page.related.is_empty() {
            div { style: "padding-top:16px",
                Carousel { title: t("artist_fans_also_like"),
                    for artist in page.related { ArtistCard { key: "{artist.browse_id}", artist } }
                }
            }
        }
    }
}

/// Looks up the album of a song and opens it in its own place. Without one, goes back.
#[component]
pub fn FindAlbum(title: String, artist: String, album: Option<String>) -> Element {
    let route = Route::FindAlbum { title: title.clone(), artist: artist.clone(), album: album.clone() };
    let shown = album.clone().unwrap_or_else(|| title.clone());
    let (found, retry) = use_load("error_ytm_open", move || {
        let (title, artist, album) = (title.clone(), artist.clone(), album.clone());
        async move { details::album_of(&title, &artist, album.as_deref()).await }
    });
    use_found(found, route, "album_missing", |(id, title)| Route::RemoteAlbum { id, title });
    finding(found(), shown, retry)
}

/// [`FindAlbum`], for an artist of the song `title`.
#[component]
pub fn FindArtist(name: String, title: String) -> Element {
    let route = Route::FindArtist { name: name.clone(), title: title.clone() };
    let shown = name.clone();
    let (found, retry) = use_load("error_ytm_open", move || {
        let (name, title) = (name.clone(), title.clone());
        async move { details::artist_of(&name, Some(&title)).await }
    });
    use_found(found, route, "artist_missing", |(id, name)| Route::RemoteArtist { id, name });
    finding(found(), shown, retry)
}

type Found = Load<Option<(String, String)>>;

fn use_found(found: Signal<Found>, route: Route, missing: &'static str, page: fn((String, String)) -> Route) {
    use_effect(move || match &*found.read() {
        Load::Ready(Some(it)) => NAV.write().found(&route, page(it.clone())),
        Load::Ready(None) => {
            NAV.write().forget(&route);
            toast(t(missing));
        }
        _ => {}
    });
}

fn finding(found: Found, title: String, retry: Callback<()>) -> Element {
    match found {
        Load::Failed(text) => rsx! { FailedPage { title, text, retry } },
        _ => loading_page(&title),
    }
}

#[component]
pub fn RemoteAlbum(id: String, title: String) -> Element {
    let wanted = id.clone();
    let (page, retry) = use_load("error_ytm_open", move || {
        let id = wanted.clone();
        async move { youtube::album(&id).await }
    });
    let page = match page() {
        Load::Loading => return loading_page(&title),
        Load::Failed(text) => return rsx! { FailedPage { title, text, retry } },
        Load::Ready(page) => page,
    };
    // "Álbum • 2025": the kind goes above the title, the year below.
    let (kind, year) = match page.kind.as_deref().map(|k| k.split_once('•').unwrap_or((k, ""))) {
        Some((kind, year)) => (kind.trim().to_string(), year.trim().to_string()),
        None => (t("label_album"), String::new()),
    };
    let source = format!("yt:{id}");
    let play = {
        let (tracks, source, name) = (page.tracks.clone(), source.clone(), page.title.clone());
        move |index: usize| {
            let origin = Origin { kind: OriginKind::Album, name: name.clone() };
            app().player.play(app().radio.queue_items(&tracks), index, Some(source.clone()), Some(origin));
        }
    };
    let play_all = play.clone();
    let state = PLAYBACK.read();
    rsx! {
        Hero { seed: page.title.clone(), title: page.title.clone(), eyebrow: kind, artwork: page.thumbnail.clone(),
            div { class: "row g6",
                if let Some(artist) = page.artist.clone() {
                    if let Some(browse) = page.artist_browse_id.clone() {
                        button { class: "link bold", onclick: move |_| open(Route::RemoteArtist { id: browse.clone(), name: artist.clone() }), "{artist}" }
                    } else {
                        span { class: "bold", "{artist}" }
                    }
                    span { class: "c2", "·" }
                }
                span { class: "c2", {meta(&[Some(year), page.meta.as_ref().map(|m| m.replace(" • ", " · "))])} }
            }
        }
        if !page.tracks.is_empty() {
            div { class: "actions-bar",
                PlayFab { playing: state.is_from(&source) && state.is_playing(),
                    onclick: {
                        let source = source.clone();
                        move |_| if PLAYBACK.peek().is_from(&source) { app().player.toggle() } else { play_all(0) }
                    },
                }
            }
            {columns()}
        }
        div { class: "list",
            for (i, track) in page.tracks.iter().enumerate() {
                RemoteRow {
                    key: "{i}-{track.video_id}",
                    song: track.clone(),
                    index: i + 1,
                    cover: false,
                    playing: state.is_from(&source) && state.current().is_some_and(|c| c.video_id.as_ref() == Some(&track.video_id)),
                    onclick: {
                        let play = play.clone();
                        move |_| play(i)
                    },
                }
            }
        }
    }
}

#[component]
pub fn Podcast(id: String, title: String) -> Element {
    let wanted = id.clone();
    let (page, retry) = use_load("error_ytm_open", move || {
        let id = wanted.clone();
        async move { youtube::podcast(&id).await }
    });
    match page() {
        Load::Loading => loading_page(&title),
        Load::Failed(text) => rsx! { FailedPage { title, text, retry } },
        Load::Ready(page) => rsx! { PodcastPage { id, page } },
    }
}

#[component]
fn PodcastPage(id: String, page: RemotePodcastPage) -> Element {
    let show = page.podcast.clone();
    let first = (page.episodes.clone(), page.more.clone());
    let mut episodes = use_signal(move || first.0);
    let mut token = use_signal(move || first.1);
    let mut loading = use_signal(|| false);
    let mut expanded = use_signal(|| false);
    // Older episodes load as the end of the list comes into view.
    let load_more = move || {
        let Some(next) = token.peek().clone().filter(|_| !loading()) else { return };
        loading.set(true);
        spawn(async move {
            match rt::run(async move { youtube::more_episodes(&next).await }).await {
                Ok((older, more)) => {
                    let known: HashSet<String> = episodes.peek().iter().map(|e| e.video_id.clone()).collect();
                    episodes.write().extend(older.into_iter().filter(|e| !known.contains(&e.video_id)));
                    token.set(more);
                }
                Err(e) => log::warn!("could not load more episodes: {e:#}"),
            }
            loading.set(false);
        });
    };
    let source = format!("podcast:{id}");
    let state = PLAYBACK.read();
    rsx! {
        Hero { seed: show.title.clone(), title: show.title.clone(), eyebrow: t("label_podcast"), artwork: show.thumbnail.clone(),
            div { class: "c2", {show.author.clone().unwrap_or_default()} }
        }
        if let Some(text) = page.description {
            button { class: "px c2 full", style: "display:block;padding-top:8px;padding-bottom:8px", onclick: move |_| expanded.toggle(),
                span { class: if !expanded() { "line3" }, style: if expanded() { "white-space:pre-line" } else { "white-space:normal" }, "{text}" }
            }
        }
        h2 { class: "title-l px", style: "padding-top:12px;padding-bottom:8px", {t("podcast_episodes")} }
        for episode in episodes() {
            EpisodeRow {
                key: "{episode.video_id}",
                playing: state.is_from(&source) && state.current().is_some_and(|c| c.video_id.as_ref() == Some(&episode.video_id)),
                episode: episode.clone(),
                onclick: {
                    let (show, source) = (show.clone(), source.clone());
                    move |_| {
                        let cover = show.thumbnail.clone().or_else(|| episode.thumbnail.clone());
                        let item = QueueItem {
                            video_id: Some(episode.video_id.clone()),
                            episode: true,
                            ..QueueItem::new(0, &episode.title, &show.title, cover, episode.duration_ms)
                        };
                        app().player.play(vec![item], 0, Some(source.clone()), Some(Origin { kind: OriginKind::Podcast, name: show.title.clone() }));
                    }
                },
            }
        }
        if token.read().is_some() {
            // A new marker after each page, so one still in view asks again.
            div { key: "more-{episodes.read().len()}", class: "loading-row",
                onvisible: move |e| {
                    let mut load_more = load_more;
                    if e.data().is_intersecting().unwrap_or(false) {
                        load_more();
                    }
                },
                {spinner(28)}
            }
        }
    }
}

#[component]
fn EpisodeRow(episode: RemoteEpisode, playing: bool, onclick: EventHandler<()>) -> Element {
    let when = episode.published.as_ref().map(|p| p.replace(" • ", " · "));
    rsx! {
        div { class: "episode", role: "button", tabindex: "0", "aria-label": "{episode.title}", onclick: move |_| onclick.call(()),
            Art { seed: episode.title.clone(), label: episode.title.clone(), url: episode.thumbnail.clone(), size: 64, radius: 12 }
            div { class: "col g2 grow",
                div { class: "row g4",
                    if playing { {playing_mark()} }
                    span { class: if playing { "title-s line2 lime" } else { "title-s line2" }, "{episode.title}" }
                }
                div { class: "label-m c3", {meta(&[when, episode.duration_ms.map(duration)])} }
                if let Some(text) = &episode.description { div { class: "body-s c2 line2", "{text}" } }
            }
        }
    }
}
