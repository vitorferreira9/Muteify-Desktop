//! Home: filters, most played, recent, mixes, charts and the latest of the library.

use dioxus::prelude::*;

use super::icons::*;
use super::kit::*;
use super::state::*;
use super::{library, playlist};
use crate::app::app;
use crate::core::strings::{t, tf};
use crate::core::text::song_count;
use crate::core::{rt, user_message};
use crate::data::explore::{Chart, CHARTS};
use crate::model::{MixSeed, PlaylistSummary, Track};
use crate::player::queue::QueueItem;

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Playlists,
    Albums,
    Songs,
}

const FILTERS: [(Filter, &str); 4] =
    [(Filter::All, "filter_all"), (Filter::Playlists, "label_playlists"), (Filter::Albums, "label_albums"), (Filter::Songs, "label_songs")];

/// What a carousel opens one at a time: the item opening now, and why the last one failed.
type Opening<T> = (Signal<Option<T>>, Signal<Option<String>>);

#[component]
pub fn Home() -> Element {
    let mut filter = use_signal(|| Filter::All);
    let playlists = use_db(|| app().library.playlists());
    let albums = use_db(|| app().library.albums());
    let added = use_db(|| app().library.recent_tracks(8));
    let played = use_db(|| app().library.recently_played(12));
    let top = use_db(|| app().library.most_played_playlists(8));
    let mixes = use_db(|| app().library.mix_seeds(6));
    let covers = use_resource(|| rt::run(async { app().explore.chart_covers().await }));
    let opening_mix: Opening<i64> = (use_signal(|| None), use_signal(|| None));
    let opening_chart: Opening<&'static str> = (use_signal(|| None), use_signal(|| None));

    let shows = |section: Filter| filter() == Filter::All || filter() == section;
    let empty = playlists.read().is_empty() && added.read().is_empty();
    let recent: Vec<PlaylistSummary> = playlists.read().iter().take(12).cloned().collect();
    rsx! {
        div { class: "col g24 home",
            div { class: "chips stuck",
                for (id, label) in FILTERS {
                    Chip { key: "{label}", label: t(label), on: filter() == id, onclick: move |_| filter.set(id) }
                }
            }
            if top.read().len() >= 2 && shows(Filter::Playlists) {
                Tiles { playlists: top() }
            }
            if !played.read().is_empty() && shows(Filter::Songs) {
                Carousel { title: t("home_recently_played"),
                    for track in played() {
                        CoverCard {
                            key: "{track.id}",
                            seed: track.album.clone().unwrap_or_else(|| track.artist.clone()),
                            title: track.title.clone(),
                            subtitle: track.artist.clone(),
                            image: track.artwork.clone(),
                            size: SMALL_COVER,
                            playing: is_playing(track.id),
                            onclick: play_one(track.clone()),
                            onplay: play_one(track),
                        }
                    }
                }
            }
            if !mixes.read().is_empty() && shows(Filter::Playlists) {
                Carousel { title: t("home_your_mixes"), error: opening_mix.1(),
                    for mix in mixes() {
                        CoverCard {
                            key: "{mix.artist_id}",
                            seed: mix.artist.clone(),
                            title: tf("mix_named", &[&mix.artist]),
                            subtitle: tf("home_mix_subtitle", &[&mix.artist]),
                            image: mix.artwork.clone(),
                            badge: t("home_mix_badge"),
                            loading: opening_mix.0() == Some(mix.artist_id),
                            playing: PLAYBACK.read().is_playing() && PLAYBACK.read().is_from(&format!("mix:{}", mix.artist_id)),
                            onclick: mix_player(mix.clone(), opening_mix),
                            onplay: mix_player(mix, opening_mix),
                        }
                    }
                }
            }
            if shows(Filter::Playlists) {
                Carousel { title: t("home_trending_spotify"), error: opening_chart.1(),
                    for (i, chart) in CHARTS.iter().enumerate() {
                        CoverCard {
                            key: "{chart.id}",
                            seed: chart.title,
                            title: chart.title,
                            subtitle: t(chart.subtitle),
                            image: covers.read().as_ref().and_then(|c| c.get(i).cloned().flatten()),
                            loading: opening_chart.0() == Some(chart.id),
                            onclick: move |_| open_chart(chart, opening_chart),
                        }
                    }
                }
            }
            if empty {
                Empty {
                    shape: O_LIBRARY_ADD,
                    title: t("home_empty_title"),
                    message: t("home_empty_message"),
                    action: (t("home_import_songs"), EventHandler::new(|()| open(Route::Root(Tab::Import)))),
                }
            } else {
                if !recent.is_empty() && shows(Filter::Playlists) {
                    Carousel { title: t("home_recent_playlists"),
                        for p in recent {
                            CoverCard {
                                key: "{p.id}",
                                seed: playlist_seed(p.id),
                                title: p.name.clone(),
                                subtitle: song_count(p.track_count),
                                image: p.artwork.clone(),
                                playing: PLAYBACK.read().is_playing() && PLAYBACK.read().is_from(&playlist::source(p.id)),
                                onclick: move |_| open(Route::Playlist(p.id)),
                                onplay: move |_| playlist::start(p.id),
                            }
                        }
                    }
                }
                if !albums.read().is_empty() && shows(Filter::Albums) {
                    Carousel { title: t("label_albums"),
                        for album in albums().into_iter().take(12) {
                            CoverCard {
                                key: "{album.id}",
                                seed: album.title.clone(),
                                title: album.title.clone(),
                                subtitle: album.artist.clone().unwrap_or_else(|| t("various_artists")),
                                image: album.artwork.clone(),
                                playing: PLAYBACK.read().is_playing() && PLAYBACK.read().is_from(&format!("album:{}", album.id)),
                                onplay: {
                                    let album = album.clone();
                                    move |_| library::play_album(&album)
                                },
                                onclick: move |_| open(library::album_route(&album)),
                            }
                        }
                    }
                }
                if !added.read().is_empty() && shows(Filter::Songs) {
                    Carousel { title: t("home_recently_added"),
                        for track in added() {
                            CoverCard {
                                key: "{track.id}",
                                seed: track.album.clone().unwrap_or_else(|| track.artist.clone()),
                                title: track.title.clone(),
                                subtitle: track.artist.clone(),
                                image: track.artwork.clone(),
                                size: SMALL_COVER,
                                playing: is_playing(track.id),
                                onclick: play_one(track.clone()),
                                onplay: play_one(track),
                            }
                        }
                    }
                }
            }
        }
    }
}

fn is_playing(track: i64) -> bool {
    let state = PLAYBACK.read();
    state.is_playing() && state.is_current("recent", track)
}

/// Plays a song by itself, or pauses it.
fn play_one(track: Track) -> impl FnMut(()) + 'static {
    move |()| {
        if PLAYBACK.peek().is_current("recent", track.id) {
            app().player.toggle();
        } else {
            app().player.play(vec![QueueItem::from(&track)], 0, Some("recent".into()), None);
        }
    }
}

fn mix_player(mix: MixSeed, opening: Opening<i64>) -> impl FnMut(()) + 'static {
    move |()| {
        if PLAYBACK.peek().is_from(&format!("mix:{}", mix.artist_id)) {
            app().player.toggle();
        } else {
            play_mix(mix.clone(), opening);
        }
    }
}

fn play_mix(mix: MixSeed, (mut opening, mut error): Opening<i64>) {
    if opening.peek().is_some() {
        return;
    }
    opening.set(Some(mix.artist_id));
    error.set(None);
    spawn(async move {
        let seed = mix.seed_track_id;
        let found = rt::run(async move {
            match app().library.track(seed)? {
                Some(track) => app().radio.mix(QueueItem::from(&track)).await,
                None => Ok(Vec::new()),
            }
        })
        .await;
        let failed = tf("error_mix", &[&mix.artist]);
        match found {
            Ok(queue) if queue.is_empty() => error.set(Some(failed)),
            Ok(queue) => app().player.play(queue, 0, Some(format!("mix:{}", mix.artist_id)), None),
            Err(e) => error.set(Some(user_message(&e, &failed))),
        }
        opening.set(None);
    });
}

fn open_chart(chart: &'static Chart, (mut opening, mut error): Opening<&'static str>) {
    if opening.peek().is_some() {
        return;
    }
    opening.set(Some(chart.id));
    error.set(None);
    spawn(async move {
        match rt::run(app().explore.open_spotify(chart)).await {
            Ok(id) => open(Route::Playlist(id)),
            Err(e) => error.set(Some(user_message(&e, &tf("error_chart", &[&chart.title])))),
        }
        opening.set(None);
    });
}

/// The most played playlists, a click away.
#[component]
fn Tiles(playlists: Vec<PlaylistSummary>) -> Element {
    rsx! {
        div { class: "tiles",
            for p in playlists {
                div { key: "{p.id}", class: "tile", role: "button", tabindex: "0", title: "{p.name}", onclick: move |_| open(Route::Playlist(p.id)),
                    Art { seed: playlist_seed(p.id), label: p.name.clone(), url: p.artwork.clone(), size: 56, radius: 0 }
                    span { class: "label-l bold line2 grow", "{p.name}" }
                    {
                        let playing = PLAYBACK.read().is_playing() && PLAYBACK.read().is_from(&playlist::source(p.id));
                        rsx! {
                            IconBtn { shape: if playing { F_PAUSE } else { F_PLAY_ARROW }, label: if playing { t("action_pause") } else { tf("play_named", &[&p.name]) }, size: 20,
                                class: if playing { "tile-play on" } else { "tile-play" },
                                onclick: move |_| playlist::start(p.id),
                            }
                        }
                    }
                }
            }
        }
    }
}
