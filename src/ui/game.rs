//! The overlay shown over games: what plays, its controls, the queue and the playlists. It is a
//! window of its own, with its own copies of the live values; `overlay.rs` shows and hides it.

use dioxus::desktop::tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use dioxus::desktop::{window, Config, DesktopContext, HotKeyState, LogicalSize, ShortcutHandle, WindowBuilder};
use dioxus::prelude::*;
use global_hotkey::hotkey::HotKey;
use std::str::FromStr;

use super::icons::*;
use super::kit::*;
use super::library::play_liked;
use super::player::{Controls, PlayingFavorite, QueueRow, SeekBar, Volume};
use super::state::*;
use super::{overlays::queue_of, playlist, search, STYLE};
use crate::app::app;
use crate::core::info::NAME;
use crate::core::strings::t;
use crate::core::text::song_count;
use crate::core::{rt, user_message};
use crate::overlay;
use crate::player::queue::QueueItem;

const KEYS: &str = include_str!("../../assets/overlay.js");
/// Songs of the queue shown; a long queue would slow down opening.
const MAX_QUEUE: usize = 50;
/// Songs of the library shown above those of YouTube Music.
const MAX_SAVED: usize = 4;

/// The shortcut the settings are waiting for, if any: all of them sleep meanwhile.
pub static RECORDING: GlobalSignal<Option<&'static str>> = Signal::global(|| None);
/// Whether another program already has the shortcut.
pub static TAKEN: GlobalSignal<bool> = Signal::global(|| false);
static SHOWN: GlobalSignal<bool> = Signal::global(|| false);

/// Keeps the overlay's window and its shortcut as the settings say. Runs in the main window.
pub fn use_overlay() {
    let enabled = use_memo(|| PREFS.read().game_overlay);
    let keys = use_memo(|| PREFS.read().game_shortcut.clone());

    let mut open = use_hook(|| CopyValue::new(None::<DesktopContext>));
    let mut opening = use_hook(|| CopyValue::new(false));
    use_effect(move || {
        if !enabled() {
            if let Some(context) = open.write().take() {
                overlay::hide();
                context.close();
            }
        } else if open.read().is_none() && !opening() {
            opening.set(true);
            spawn(async move {
                let context = window().new_window(VirtualDom::new(Overlay), config()).await;
                opening.set(false);
                overlay::release_focus(window().window.hwnd() as _);
                if *enabled.peek() {
                    open.set(Some(context));
                } else {
                    context.close();
                }
            });
        }
    });

    let mut registered = use_hook(|| CopyValue::new(None::<ShortcutHandle>));
    use_effect(move || {
        let wanted = (enabled() && RECORDING().is_none()).then(|| keys());
        if let Some(old) = registered.write().take() {
            old.remove();
        }
        let Some(wanted) = wanted else { return };
        let pressed = |state| {
            if state == HotKeyState::Pressed {
                overlay::toggle();
            }
        };
        let made = HotKey::from_str(&wanted)
            .map_err(|e| e.to_string())
            .and_then(|key| window().create_shortcut(key, pressed).map_err(|e| format!("{e:?}")));
        let taken = made.is_err();
        match made {
            Ok(handle) => registered.set(Some(handle)),
            Err(e) => log::warn!("the shortcut {wanted} is not available: {e}"),
        }
        if *TAKEN.peek() != taken {
            *TAKEN.write() = taken;
        }
    });
}

fn config() -> Config {
    let window = WindowBuilder::new()
        .with_title(NAME)
        .with_visible(false)
        .with_focused(false)
        .with_decorations(false)
        .with_undecorated_shadow(false)
        .with_transparent(true)
        .with_resizable(false)
        .with_skip_taskbar(true)
        .with_always_on_top(true)
        .with_inner_size(LogicalSize::new(1280.0, 720.0));
    crate::web_config().with_window(window).with_on_window(|window, _| overlay::attach(window.hwnd() as _))
}

#[component]
fn Overlay() -> Element {
    use_publish(|| app().player.watch(), &PLAYBACK);
    use_publish(|| app().player.progress(), &PROGRESS);
    use_publish(|| app().prefs.watch(), &PREFS);
    use_publish(|| app().db.watch(), &REVISION);
    use_publish(overlay::watch, &SHOWN);
    // Hidden almost all the time: it keeps little in memory until its shortcut is pressed.
    use_effect(|| super::set_memory_low(!SHOWN()));
    use_future(|| async {
        let mut keys = document::eval(KEYS);
        while let Ok(key) = keys.recv::<String>().await {
            match key.as_str() {
                "toggle" => app().player.toggle(),
                "next" => app().player.next(),
                "previous" => app().player.previous(true),
                _ => overlay::hide(),
            }
        }
    });
    rsx! {
        style { {super::font_face()} }
        style { "{STYLE}" }
        style { "html, body, #main {{ background: transparent; }}" }
        // Nothing is drawn while the game has the screen.
        if SHOWN() { Panel {} }
        if let Some((id, text)) = TOAST() {
            div { key: "{id}", class: "toast", role: "status", "{text}" }
        }
    }
}

#[component]
fn Panel() -> Element {
    let current = PLAYBACK.read().current().cloned();
    let error = PLAYBACK.read().message.clone();
    let idle = current.is_none();
    let mut playlists = use_signal(move || idle);
    let query = use_signal(String::new);
    let searching = !query.read().trim().is_empty();
    let artwork = use_memo(|| PLAYBACK.read().current().and_then(|i| i.artwork.clone()));
    let tint = use_tint(artwork());
    rsx! {
        div { class: "game-scrim", onclick: move |_| overlay::hide(),
            section { class: "game", "aria-label": NAME, onclick: move |e| e.stop_propagation(),
                if let Some(url) = artwork() {
                    div { key: "{url}", class: "side-glow", style: "--tint:{tint};--glow:.4", "aria-hidden": "true", img { src: cover_url(&url), alt: "" } }
                }
                div { class: "game-now",
                    if let Some(item) = current {
                        div { class: "side-cover", Art { seed: item.artist.clone(), label: item.title.clone(), url: item.artwork.clone(), size: 0, radius: 10 } }
                        div { class: "row g8",
                            div { class: "grow",
                                div { class: "title-l bold line1", "{item.title}" }
                                if let Some(text) = error {
                                    div { class: "body-m err line1", title: "{text}", role: "alert", "{text}" }
                                } else {
                                    div { class: "body-m m2 line1", "{item.artist}" }
                                }
                            }
                            if !item.episode { PlayingFavorite { size: 22 } }
                        }
                    } else {
                        div { class: "game-idle", Empty { shape: O_MUSIC_NOTE, title: t("game_idle_title"), message: t("game_idle_message") } }
                    }
                    SeekBar {}
                    Controls { idle }
                    Volume {}
                }
                div { class: "game-lists",
                    div { class: "game-search", FilterField { value: query, placeholder: t("search_hint") } }
                    if searching {
                        div { class: "game-list", Found { query } }
                    } else {
                        div { class: "row g8 game-tabs",
                            Chip { label: t("queue"), on: !playlists(), onclick: move |_| playlists.set(false) }
                            Chip { label: t("game_playlists"), on: playlists(), onclick: move |_| playlists.set(true) }
                        }
                        div { class: "game-list", if playlists() { Playlists {} } else { Upcoming {} } }
                    }
                }
            }
            div { class: "row g8 game-hint",
                {key_caps(&PREFS.read().game_shortcut)}
                span { {t("game_close_hint")} }
            }
        }
    }
}

/// Songs of the library and of YouTube Music for what is typed.
#[component]
fn Found(query: Signal<String>) -> Element {
    let local = use_debounced(query, 150);
    let settled = use_debounced(query, 400);
    let saved = use_db(move || if local.read().is_empty() { Ok(Vec::new()) } else { app().library.search_saved(&local.read()) });
    let mut remote = use_signal(|| Load::Loading);
    use_resource(move || {
        let text = settled();
        async move {
            remote.set(Load::Loading);
            if text.chars().count() < 2 {
                return;
            }
            remote.set(match rt::run(search::songs(text)).await {
                Ok(songs) => Load::Ready(songs),
                Err(e) => Load::Failed(user_message(&e, &t("error_search"))),
            });
        }
    });
    let saved = queue_of(saved.read().iter().take(MAX_SAVED));
    rsx! {
        for item in saved.iter().cloned() {
            FoundRow { key: "{item.track_id}", item }
        }
        match remote() {
            // Nothing is being looked up for a single letter.
            Load::Loading if query.read().trim().chars().count() < 2 => rsx! {},
            Load::Loading => loading_row(),
            Load::Failed(text) => message(text),
            Load::Ready(songs) if songs.is_empty() && saved.is_empty() => message(t("search_nothing_found")),
            Load::Ready(songs) => rsx! {
                for song in songs {
                    FoundRow { key: "{song.video_id}", item: app().radio.queue_item(&song, false) }
                }
            },
        }
    }
}

/// A song found: a click plays it, and its button leaves it for after the current one.
#[component]
fn FoundRow(item: QueueItem) -> Element {
    let playing = PLAYBACK.read().current().is_some_and(|c| c.title == item.title && c.artist == item.artist);
    let (play, next) = (item.clone(), item.clone());
    rsx! {
        div { class: "queue-row tap", role: "button", tabindex: "0",
            onclick: move |_| app().player.play(vec![play.clone()], 0, Some("search".into()), None),
            Art { seed: item.artist.clone(), label: item.title.clone(), url: item.artwork.clone(), size: 48, radius: 6 }
            div { class: "grow",
                div { class: if playing { "title-s line1 lime" } else { "title-s line1" }, "{item.title}" }
                div { class: "body-s c2 line1", "{item.artist}" }
            }
            IconBtn { shape: O_PLAYLIST_PLAY, label: t("play_next"), size: 22, class: "icon-btn small",
                onclick: move |_| {
                    app().player.enqueue(next.clone(), true);
                    toast(t("toast_play_next"));
                },
            }
        }
    }
}

#[component]
fn Upcoming() -> Element {
    let state = PLAYBACK.read();
    let first = state.index + 1;
    let upcoming = state.queue.get(first..).unwrap_or_default();
    rsx! {
        if upcoming.is_empty() { {message(t("queue_nothing_next"))} }
        for (i, item) in upcoming.iter().take(MAX_QUEUE).enumerate() {
            QueueRow { key: "{item.uid}", item: item.clone(), index: Some(first + i), fixed: true }
        }
    }
}

#[component]
fn Playlists() -> Element {
    let playlists = use_db(|| app().library.playlists());
    let liked = use_db(|| Ok(app().library.favorites()?.len() as i64));
    let state = PLAYBACK.read();
    rsx! {
        if liked() > 0 {
            ListRow { name: t("liked_songs"), songs: liked(), playing: state.is_from("liked"), onclick: move |_| play_liked(),
                span { class: "game-liked", {icon(F_FAVORITE, 22)} }
            }
        }
        if liked() == 0 && playlists.read().is_empty() { {message(t("library_empty_title"))} }
        for list in playlists() {
            ListRow { key: "{list.id}", name: list.name.clone(), songs: list.track_count, playing: state.is_from(&playlist::source(list.id)), onclick: move |_| playlist::start(list.id),
                Art { seed: playlist_seed(list.id), label: list.name.clone(), url: list.artwork.clone(), size: 48, radius: 6 }
            }
        }
    }
}

/// A playlist: a click plays it, or pauses it when it is what plays.
#[component]
fn ListRow(name: String, songs: i64, playing: bool, onclick: EventHandler<()>, children: Element) -> Element {
    rsx! {
        button { class: "queue-row tap full", onclick: move |_| onclick.call(()),
            {children}
            span { class: "grow",
                div { class: if playing { "title-s line1 lime" } else { "title-s line1" }, "{name}" }
                div { class: "body-s c2", {song_count(songs)} }
            }
        }
    }
}

/// A shortcut drawn as keys.
pub fn key_caps(shortcut: &str) -> Element {
    rsx! {
        span { class: "keys",
            for key in overlay::keys(shortcut) { kbd { key: "{key}", "{key}" } }
        }
    }
}
