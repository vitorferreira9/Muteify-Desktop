//! The player bar, the side panel (what plays now and the queue), lyrics, outputs and sleep
//! timer.

use dioxus::prelude::*;

use super::icons::*;
use super::kit::*;
use super::state::*;
use crate::app::app;
use crate::core::strings::{plural, t, tf};
use crate::core::text::duration;
use crate::core::{now_ms, rt, user_message};
use crate::data::lyrics::{line_at, Lyrics};
use crate::player::outputs::{AudioOutput, OutputKind};
use crate::player::queue::{OriginKind, QueueItem, Repeat, Shuffle, Status};

/// Duration and share already played of the current song.
fn played() -> (i64, f64) {
    let progress = PROGRESS();
    let total = if progress.duration_ms > 0 { progress.duration_ms } else { PLAYBACK.read().current().and_then(|c| c.duration_ms).unwrap_or(0) };
    (total, if total > 0 { (progress.position_ms as f64 / total as f64).clamp(0.0, 1.0) } else { 0.0 })
}

fn loading(status: Status) -> bool {
    matches!(status, Status::Resolving | Status::Buffering)
}

/// The heart of the song playing now, saving it in the library first when needed.
#[component]
pub fn PlayingFavorite(size: u32) -> Element {
    let liked = use_playing_liked();
    rsx! { Favorite { on: liked(), size, onclick: move |()| like_playing(!liked()) } }
}

/// Whether the song playing now is a favorite.
pub fn use_playing_liked() -> Memo<bool> {
    use_db(|| match PLAYBACK.read().current() {
        Some(item) if item.is_saved() => app().library.is_favorite(item.track_id),
        _ => Ok(false),
    })
}

pub fn like_playing(like: bool) {
    let Some(item) = PLAYBACK.peek().current().cloned() else { return };
    let saved = if item.is_saved() { Ok(item.track_id) } else { app().radio.track_id_for(&item) };
    match saved {
        Ok(id) => change(app().library.set_favorite(id, like)),
        Err(e) => toast(user_message(&e, &t("error_search"))),
    }
}

/// Likes the song playing now, or stops liking it; podcast episodes cannot be liked.
pub fn toggle_like() {
    let Some(item) = PLAYBACK.peek().current().cloned().filter(|i| !i.episode) else { return };
    let liked = item.is_saved() && app().library.is_favorite(item.track_id).unwrap_or(false);
    like_playing(!liked);
}

/// What the mute button brings back.
static BEFORE_MUTE: std::sync::Mutex<f64> = std::sync::Mutex::new(0.4);

/// Call before a change that may leave no sound, so the mute button does not bring back a
/// volume from long ago.
fn remember_volume() {
    let volume = app().prefs.get().volume_level;
    if volume > 0.0 {
        *BEFORE_MUTE.lock().unwrap_or_else(|e| e.into_inner()) = volume;
    }
}

pub fn toggle_mute() {
    if app().prefs.get().volume_level == 0.0 {
        let before = *BEFORE_MUTE.lock().unwrap_or_else(|e| e.into_inner());
        app().player.set_volume(before);
    } else {
        remember_volume();
        app().player.set_volume(0.0);
    }
}

/// Raises the volume by `points` percent, or lowers it.
pub fn change_volume(points: f64) {
    remember_volume();
    let percent = app().prefs.get().volume_level * 100.0;
    app().player.set_volume((percent + points) / 100.0);
}

/// Opens the menu of a song of the queue; podcast episodes have none.
fn show_song_menu(item: &QueueItem) {
    if item.episode {
        return;
    }
    let source = PLAYBACK.peek().source.clone();
    // A song that came from a playlist can leave it.
    let remove = source.and_then(|s| s.strip_prefix("playlist:")?.parse::<i64>().ok()).filter(|_| item.is_saved()).and_then(|id| {
        let entries = app().library.playlist_entries(id).unwrap_or_default();
        Some((id, entries.iter().position(|e| e.track.id == item.track_id)?))
    });
    show(Overlay::Track(Song { credits: Credits::from(item), item: item.clone(), playable: true, versions: true, remove }));
}

fn show_playing_menu() {
    let current = PLAYBACK.peek().current().cloned();
    if let Some(item) = current {
        show_song_menu(&item);
    }
}

// The bar under everything

#[component]
pub fn PlayerBar() -> Element {
    let current = PLAYBACK.read().current().cloned();
    let message = PLAYBACK.read().message.clone();
    let idle = current.is_none();
    let has_lyrics = current.as_ref().is_some_and(|i| !i.episode);
    let on_lyrics = *NAV.read().current() == Route::Lyrics;
    let panel = PANEL().filter(|_| !idle && ADDING.read().is_none());
    let mark = |on: bool| if on { "icon-btn small on" } else { "icon-btn small" };
    rsx! {
        footer { class: "player",
            div { class: "now-bar", oncontextmenu: move |_| show_playing_menu(),
                if let Some(item) = current {
                    button { class: "now-art", "aria-label": t("panel_playing"), title: t("panel_playing"), onclick: move |_| toggle_panel(Panel::Playing),
                        Art { seed: item.artist.clone(), label: item.title.clone(), url: item.artwork.clone(), size: 56, radius: 6 }
                    }
                    div { class: "now-text",
                        div { class: "title-s line1", if item.episode { "{item.title}" } else { AlbumLink { credits: Credits::from(&item) } } }
                        if let Some(text) = message {
                            div { class: "body-s err line1", title: "{text}", role: "alert", "{text}" }
                        } else {
                            div { class: "body-s c2 line1", if item.episode { "{item.artist}" } else { ArtistLinks { credits: Credits::from(&item) } } }
                        }
                    }
                    if !item.episode { PlayingFavorite { size: 20 } }
                }
            }
            div { class: "center-bar",
                Controls { idle }
                SeekBar {}
            }
            div { class: "extras",
                SleepButton { idle }
                IconBtn { shape: O_LYRICS, label: t("lyrics_title"), size: 20, class: mark(on_lyrics), disabled: !has_lyrics && !on_lyrics,
                    onclick: move |_| if on_lyrics { go_back() } else { open(Route::Lyrics) },
                }
                IconBtn { shape: F_QUEUE_MUSIC, label: t("queue"), size: 20, class: mark(panel == Some(Panel::Queue)), disabled: idle, onclick: move |_| toggle_panel(Panel::Queue) }
                super::jam::JamButton {}
                DevicesButton {}
                Volume {}
                IconBtn { shape: SIDE_PANEL, label: t("panel_playing"), size: 20, class: mark(panel == Some(Panel::Playing)), disabled: idle, onclick: move |_| toggle_panel(Panel::Playing) }
            }
        }
    }
}

/// Percent of volume for one notch of the mouse wheel.
const WHEEL_STEP: f64 = 2.0;

#[component]
pub fn Volume() -> Element {
    let volume = PREFS.read().volume_level;
    let muted = volume == 0.0;
    let percent = (volume * 100.0).round();
    rsx! {
        div { class: "volume",
            // A notch of a mouse wheel is about 100 pixels; touchpads send many small steps.
            onwheel: move |e| change_volume(-e.delta().strip_units().y.clamp(-100.0, 100.0) / 100.0 * WHEEL_STEP),
            IconBtn { shape: if muted { F_VOLUME_OFF } else { F_VOLUME_UP }, label: t(if muted { "volume_unmute" } else { "volume_mute" }), size: 20, class: "icon-btn small",
                onclick: move |_| toggle_mute(),
            }
            div { class: "seek", style: "--f:{volume}",
                input {
                    r#type: "range",
                    min: "0",
                    max: "100",
                    value: "{percent}",
                    "aria-label": t("volume"),
                    onpointerdown: move |_| remember_volume(),
                    oninput: move |e| {
                        if let Ok(value) = e.value().parse::<f64>() {
                            app().player.set_volume(value / 100.0);
                        }
                    },
                }
                span { class: "volume-now", "aria-hidden": "true", "{percent}%" }
            }
        }
    }
}

/// The cover behind what plays, blurred until only its colors are left, and darkened as much as
/// the text over it needs. One per cover: give it the `url` as its key.
#[component]
fn Glow(url: String) -> Element {
    let tint = use_tint(Some(url.clone()));
    let src = cover_url(&url);
    let glow = use_resource(move || {
        let url = url.clone();
        async move { rt::run(async move { app().covers.glow(&url).await }).await }
    });
    let glow = glow().flatten().unwrap_or(0.5);
    rsx! {
        div { class: "side-glow", style: "--tint:{tint};--glow:{glow}", "aria-hidden": "true", img { src, alt: "" } }
    }
}

// The panel on the right

#[component]
pub fn SidePanel(panel: Panel) -> Element {
    let state = PLAYBACK.read();
    let Some(item) = state.current().cloned() else { return rsx! {} };
    let title = match (panel, &state.origin) {
        (Panel::Queue, _) => t("queue"),
        (_, Some(origin)) => origin.name.clone(),
        _ => t("now_playing"),
    };
    let from = state.origin.as_ref().filter(|_| panel == Panel::Playing).map(|o| {
        t(match o.kind {
            OriginKind::Album => "playing_from_album",
            OriginKind::Playlist => "playing_from_playlist",
            OriginKind::Artist => "playing_from_artist",
            OriginKind::Podcast => "playing_from_podcast",
        })
    });
    rsx! {
        aside { class: "side", "aria-label": "{title}",
            if let Some(url) = item.artwork.clone().filter(|_| panel == Panel::Playing) {
                Glow { key: "{url}", url }
            }
            div { class: "side-head",
                div { class: "grow",
                    if let Some(from) = from { div { class: "label-s c2 line1", "{from}" } }
                    h2 { class: "title-m bold line1", "{title}" }
                }
                IconBtn { shape: F_CLOSE, label: t("action_close"), size: 20, class: "icon-btn small", onclick: move |_| toggle_panel(panel) }
            }
            div { class: "side-body",
                if panel == Panel::Playing { NowPlaying { item } } else { Queue {} }
            }
        }
    }
}

#[component]
fn NowPlaying(item: QueueItem) -> Element {
    let tint = use_tint(item.artwork.clone());
    let next = {
        let state = PLAYBACK.read();
        state.queue.get(state.index + 1).cloned().map(|n| (n, state.index + 1))
    };
    rsx! {
        div { class: "col g16", style: "--tint:{tint};padding:0 16px 16px",
            div { class: "side-cover", oncontextmenu: move |_| show_playing_menu(), Art { seed: item.artist.clone(), label: item.title.clone(), url: item.artwork.clone(), size: 0, radius: 10 } }
            div { class: "row g8", oncontextmenu: move |_| show_playing_menu(),
                div { class: "grow",
                    div { class: "headline-s bold line2", if item.episode { "{item.title}" } else { AlbumLink { credits: Credits::from(&item) } } }
                    div { class: "body-l c2 line2", if item.episode { "{item.artist}" } else { ArtistLinks { credits: Credits::from(&item) } } }
                }
                if !item.episode { PlayingFavorite { size: 24 } }
            }
            if !item.episode { LyricsCard {} }
            if let Some((next, index)) = next {
                div { class: "side-card",
                    div { class: "row between", style: "padding:0 8px 4px 16px",
                        span { class: "title-s bold", {t("queue_up_next")} }
                        TextBtn { label: t("queue"), class: "c2", onclick: move |_| toggle_panel(Panel::Queue) }
                    }
                    QueueRow { item: next, index: Some(index), fixed: true }
                }
            }
        }
    }
}

#[component]
pub fn SeekBar() -> Element {
    let mut dragging = use_signal(|| None::<f64>);
    let (total, share) = played();
    let share = dragging().unwrap_or(share);
    let at = (share * total as f64) as i64;
    rsx! {
        div { class: "seek-row",
            span { class: "time", {duration(at)} }
            div { class: "seek", style: "--f:{share}",
                input {
                    r#type: "range",
                    min: "0",
                    max: "1000",
                    value: "{(share * 1000.0).round()}",
                    disabled: total == 0,
                    "aria-label": t("seek_action"),
                    "aria-valuetext": duration(at),
                    oninput: move |e| dragging.set(e.value().parse::<f64>().ok().map(|v| v / 1000.0)),
                    onchange: move |e| {
                        if let Ok(value) = e.value().parse::<f64>() {
                            app().player.seek((value / 1000.0 * total as f64) as i64);
                        }
                        dragging.set(None);
                    },
                }
            }
            span { class: "time", {duration(total)} }
        }
    }
}

#[component]
pub fn Controls(idle: bool) -> Element {
    let state = PLAYBACK.read();
    let playing = state.is_playing();
    let label = t(if playing { "action_pause" } else { "action_play" });
    rsx! {
        div { class: "controls",
            ModeBtn { shape: shuffle_icon(state.shuffle), label: shuffle_label(state.shuffle), on: state.shuffle != Shuffle::Off, size: 20, disabled: idle, onclick: move |_| app().player.cycle_shuffle() }
            IconBtn { shape: F_SKIP_PREVIOUS, label: t("action_previous"), size: 26, class: "icon-btn small", disabled: idle, onclick: move |_| app().player.previous(true) }
            button { class: "big-play", disabled: idle, "aria-label": "{label}", title: "{label}", onclick: move |_| app().player.toggle(),
                if loading(state.status) { {spinner(20)} } else { {icon(if playing { F_PAUSE } else { F_PLAY_ARROW }, 24)} }
            }
            IconBtn { shape: F_SKIP_NEXT, label: t("action_next"), size: 26, class: "icon-btn small", disabled: !state.has_next(), onclick: move |_| app().player.next() }
            ModeBtn {
                shape: if state.repeat == Repeat::One { F_REPEAT_ONE } else { F_REPEAT },
                label: t(match state.repeat {
                    Repeat::Off => "repeat_off",
                    Repeat::All => "repeat_all",
                    Repeat::One => "repeat_one",
                }),
                on: state.repeat != Repeat::Off,
                size: 20,
                disabled: idle,
                onclick: move |_| app().player.cycle_repeat(),
            }
        }
    }
}

// Lyrics

/// Looks for the lyrics of each song as it starts, for the panel and the lyrics page.
pub fn use_lyrics() {
    let wanted = use_memo(|| PLAYBACK.read().current().map(|i| (i.track_id, i.title.clone(), i.artist.clone(), i.duration_ms, i.episode)));
    use_resource(move || {
        let song = wanted();
        async move {
            *LYRICS.write() = Load::Loading;
            let found = match song {
                Some((id, title, artist, length, false)) => rt::run(async move { app().lyrics.for_track(id, &title, &artist, length).await }).await,
                _ => None,
            };
            *LYRICS.write() = Load::Ready(found);
        }
    });
}

#[component]
fn LyricsCard() -> Element {
    let found = LYRICS.read();
    let expandable = matches!(*found, Load::Ready(Some(Lyrics::Synced(_) | Lyrics::Plain(_))));
    rsx! {
        div { class: "lyrics",
            div { class: "head",
                span { class: "title-m bold m grow", {t("lyrics_title")} }
                if expandable {
                    IconBtn { shape: F_OPEN_IN_FULL, label: t("lyrics_expand"), size: 18, class: "icon-btn small", onclick: move |_| open(Route::Lyrics) }
                }
            }
            match &*found {
                Load::Ready(Some(Lyrics::Synced(lines))) => rsx! { Lines { id: "lyrics-card", class: "lines card-h", lines: lines.clone() } },
                Load::Ready(Some(Lyrics::Plain(text))) => rsx! { div { class: "plain title-m m card-h", "{text}" } },
                Load::Ready(Some(Lyrics::Instrumental)) => note("lyrics_instrumental"),
                Load::Ready(None) | Load::Failed(_) => note("lyrics_missing"),
                Load::Loading => note("lyrics_loading"),
            }
            div { class: "label-s m-muted", style: "padding:0 16px", {t("lyrics_credit")} }
        }
    }
}

/// The lyrics over the whole page, on the blurred cover.
#[component]
pub fn LyricsPage() -> Element {
    let item = PLAYBACK.read().current().cloned();
    let artwork = item.as_ref().and_then(|i| i.artwork.clone());
    rsx! {
        div { class: "lyrics-page",
            if let Some(url) = artwork {
                Glow { key: "{url}", url }
            }
            match (&item, &*LYRICS.read()) {
                (None, _) => note("queue_nothing_next"),
                (_, Load::Ready(Some(Lyrics::Synced(lines)))) => rsx! { Lines { id: "lyrics-full", class: "lines", lines: lines.clone() } },
                (_, Load::Ready(Some(Lyrics::Plain(text)))) => rsx! { div { class: "plain headline-s bold m", "{text}" } },
                (_, Load::Ready(Some(Lyrics::Instrumental))) => note("lyrics_instrumental"),
                (_, Load::Loading) => note("lyrics_loading"),
                _ => note("lyrics_missing"),
            }
        }
    }
}

fn note(key: &str) -> Element {
    rsx! { div { class: "note body-m", {t(key)} } }
}

/// Synced lyrics: the line sung now is lit, with the one before it on top; a click on a line
/// plays from there.
#[component]
fn Lines(id: &'static str, class: &'static str, lines: Vec<(i64, String)>) -> Element {
    let timed = lines.clone();
    let now = use_memo(use_reactive!(|(timed,)| line_at(&timed, PROGRESS().position_ms)));
    use_effect(move || {
        let top = now().map_or(0, |i| i.saturating_sub(1));
        document::eval(&format!("const box = document.getElementById('{id}'); if (box?.children[{top}]) box.scrollTop = box.children[{top}].offsetTop;"));
    });
    let now = now();
    rsx! {
        div { id, class,
            for (i, (at, text)) in lines.into_iter().enumerate() {
                button {
                    key: "{i}",
                    class: if Some(i) == now { "now" } else if now.is_some_and(|n| i < n) { "past" },
                    onclick: move |_| app().player.seek(at),
                    if text.trim().is_empty() { "♪" } else { "{text}" }
                }
            }
        }
    }
}

// Queue

#[component]
fn Queue() -> Element {
    let state = PLAYBACK.read();
    let Some(current) = state.current().cloned() else { return rsx! {} };
    let first = state.index + 1;
    let upcoming = state.queue.get(first..).unwrap_or_default();
    let title = if !upcoming.is_empty() && upcoming.iter().all(|i| i.suggested) {
        "queue_up_next_autoplay"
    } else if !upcoming.is_empty() {
        "queue_up_next"
    } else if state.repeat == Repeat::All {
        "queue_up_next_restart"
    } else if PREFS.read().autoplay {
        "queue_up_next_similar"
    } else {
        "queue_nothing_next"
    };
    rsx! {
        h3 { class: "side-title", {t("now_playing")} }
        QueueRow { item: current, index: None }
        h3 { class: "side-title", {t(title)} }
        div { "data-reorder": "queue",
            for (i, item) in upcoming.iter().enumerate() {
                QueueRow { key: "{item.uid}", item: item.clone(), index: Some(first + i) }
            }
        }
    }
}

/// A queue entry; `index` is None for the song playing now. A `fixed` one can only be played.
#[component]
pub fn QueueRow(item: QueueItem, index: Option<usize>, #[props(default)] fixed: bool) -> Element {
    let playing = index.is_none();
    let for_menu = item.clone();
    rsx! {
        div {
            oncontextmenu: move |_| show_song_menu(&for_menu),
            class: if playing { "queue-row" } else { "queue-row tap item" },
            role: if !playing { "button" },
            tabindex: if !playing { "0" },
            "data-drag": if !playing && !fixed { "1" },
            onclick: move |_| {
                if let Some(i) = index {
                    app().player.skip_to(i);
                }
            },
            Art { seed: item.artist.clone(), label: item.title.clone(), url: item.artwork.clone(), size: 48, radius: 6 }
            div { class: "grow",
                div { class: if playing { "title-s line1 lime" } else { "title-s line1" }, "{item.title}" }
                div { class: "row g4 body-s c2",
                    if item.suggested {
                        span { class: "lime", title: t(if item.smart { "shuffle_smart" } else { "queue_suggested" }), {icon(F_AUTO_AWESOME, 14)} }
                    }
                    span { class: "line1", "{item.artist}" }
                }
            }
            if let Some(i) = index.filter(|_| !fixed) {
                IconBtn { shape: F_CLOSE, label: t("queue_remove"), size: 18, class: "icon-btn small on-hover", onclick: move |_| app().player.remove_from_queue(i) }
                span { class: "c3 on-hover", style: "cursor:grab", title: t("queue_drag"), {icon(F_DRAG_HANDLE, 20)} }
            }
        }
    }
}

// Outputs

fn output_icon(kind: OutputKind) -> &'static str {
    match kind {
        OutputKind::Computer => F_COMPUTER,
        OutputKind::Headphones => F_HEADPHONES,
        OutputKind::Speaker => F_SPEAKER,
        OutputKind::Tv => F_TV,
    }
}

#[component]
fn DevicesButton() -> Element {
    let outputs = OUTPUTS.read();
    let active = outputs.iter().find(|o| o.active);
    let external = active.filter(|o| o.kind != OutputKind::Computer);
    let name = active.map_or_else(|| t("output_this_phone"), |o| o.name.clone());
    rsx! {
        IconBtn { shape: external.map_or(F_DEVICES_OTHER, |o| output_icon(o.kind)), label: tf("devices_description", &[&name]), size: 20,
            class: if external.is_some() { "icon-btn small lime" } else { "icon-btn small" },
            onclick: move |_| show(Overlay::Devices),
        }
    }
}

const SOUND_SETTINGS: &str = "ms-settings:sound";

#[component]
pub fn DevicesMenu() -> Element {
    let outputs = OUTPUTS.read();
    let here = AudioOutput { name: t("output_this_phone"), kind: OutputKind::Computer, active: true };
    let active = outputs.iter().find(|o| o.active).cloned().unwrap_or(here);
    let others: Vec<_> = outputs.iter().filter(|o| !o.active).cloned().collect();
    // Windows itself moves the sound: its settings are where an output is chosen.
    let choose = move || {
        close();
        open_outside(SOUND_SETTINGS);
    };
    rsx! {
        Menu { wide: true,
            {menu_title(t("devices_playing_on"))}
            div { class: "row g12", style: "padding:6px 12px 10px",
                span { class: "out-disc on", {icon(output_icon(active.kind), 20)} }
                div { class: "title-s lime line1 grow", "{active.name}" }
            }
            if !others.is_empty() {
                {menu_title(t("devices_connected"))}
                for output in others {
                    button { key: "{output.name}", class: "opt", role: "menuitem", onclick: move |_| choose(),
                        span { class: "out-disc", {icon(output_icon(output.kind), 20)} }
                        span { class: "grow",
                            div { class: "title-s line1", "{output.name}" }
                            div { class: "body-s c2", {t("devices_tap_to_play")} }
                        }
                    }
                }
            }
            div { class: "menu-divider" }
            MenuOption { label: t("devices_bluetooth_settings"), shape: O_OPEN_IN_NEW, onclick: move |_| choose() }
        }
    }
}

// Sleep timer

const SLEEP_MINUTES: [i64; 6] = [5, 15, 30, 45, 60, 90];

#[component]
fn SleepButton(idle: bool) -> Element {
    let mut now = use_signal(now_ms);
    let timer = use_memo(|| PLAYBACK.read().sleep_at);
    use_resource(move || async move {
        while timer().is_some() {
            now.set(now_ms());
            wait(1_000).await;
        }
    });
    let at_end = PLAYBACK.read().sleep_at_end;
    let label = if at_end { Some(t("sleep_end_short")) } else { timer().map(|at| tf("sleep_minutes_short", &[&(((at - now()).max(0) + 59_999) / 60_000)])) };
    let on = label.is_some();
    let about = t(if on { "sleep_timer_on" } else { "sleep_timer" });
    rsx! {
        button { class: if on { "ghost on" } else { "ghost" }, disabled: idle, "aria-label": "{about}", title: "{about}", onclick: move |_| show(Overlay::Sleep),
            {icon(O_BEDTIME, 20)}
            if let Some(label) = label { span { "{label}" } }
        }
    }
}

/// "5 minutes", "1 hour", "1 hour and 30 minutes".
fn sleep_label(minutes: i64) -> String {
    let (hours, rest) = (minutes / 60, minutes % 60);
    match (hours, rest) {
        (0, _) => plural("minutes", minutes),
        (_, 0) => plural("hours", hours),
        _ => tf("sleep_hours_minutes", &[&plural("hours", hours), &plural("minutes", rest)]),
    }
}

#[component]
pub fn SleepMenu() -> Element {
    rsx! {
        Menu {
            {menu_title(t("sleep_timer"))}
            {sleep_options()}
        }
    }
}

/// The times to choose from, for the timer's own menu and the one of the song playing.
pub fn sleep_options() -> Element {
    let (at, at_end) = {
        let state = PLAYBACK.read();
        (state.sleep_at, state.sleep_at_end)
    };
    rsx! {
        for minutes in SLEEP_MINUTES {
            MenuOption { key: "{minutes}", label: sleep_label(minutes),
                onclick: move |_| {
                    close();
                    app().player.sleep_in(minutes as u64);
                },
            }
        }
        MenuOption { label: t("sleep_end_of_track"), selected: at_end,
            onclick: move |_| {
                close();
                app().player.sleep_at_end(true);
            },
        }
        if at.is_some() || at_end {
            MenuOption { label: t("sleep_off"), danger: true,
                onclick: move |_| {
                    close();
                    app().player.sleep_at_end(false);
                },
            }
        }
    }
}
