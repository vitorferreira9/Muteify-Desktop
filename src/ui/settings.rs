//! Settings.

use dioxus::desktop::window;
use dioxus::prelude::*;
use std::path::PathBuf;

use super::game::{key_caps, RECORDING, TAKEN};
use super::icons::*;
use super::kit::*;
use super::shortcuts::TAKEN_KEYS;
use super::state::*;
use super::voice;
use crate::app::app;
use crate::core::info::{REPOSITORY, REPOSITORY_URL, VERSION};
use crate::core::rt;
use crate::core::strings::{plural, t, tf, Language};
use crate::core::text::{file_size, song_count};
use crate::data::updater::{UpdateState, Updater};
use crate::overlay::{self, Held};
use crate::player::discord;
use crate::shortcuts::{self, Action};
use crate::startup;
use crate::voice::whisper;

/// The sections, in page order: the anchor each jumps to, its title and the mark beside it in the side list.
const SECTIONS: [(&str, &str, &str); 10] = [
    ("set-general", "settings_general", O_LANGUAGE),
    ("set-startup", "settings_startup", O_POWER),
    ("set-playback", "settings_playback", O_MUSIC_NOTE),
    ("set-shortcuts", "settings_shortcuts", O_KEYBOARD),
    ("set-voice", "settings_voice", O_MIC),
    ("set-games", "settings_games", O_GAMEPAD),
    ("set-downloads", "settings_downloads", O_FOLDER),
    ("set-updates", "settings_updates", O_SYSTEM_UPDATE),
    ("set-privacy", "settings_privacy", O_LOCK),
    ("set-about", "settings_about", O_INFO),
];

/// Marks in the side list the section the page is scrolled to, as the page scrolls.
const FOLLOW: &str = r#"
const nav = document.querySelector('.set-nav');
const screen = nav?.closest('.screen');
if (nav && screen && !nav.dataset.follows) {
    nav.dataset.follows = '1';
    const mark = () => {
        // A jump from the side list keeps its section marked while the page glides there.
        if (performance.now() < (window.__setJumpUntil || 0)) return;
        const sections = [...document.querySelectorAll('.set-sec')];
        if (!sections.length) return;
        const line = screen.getBoundingClientRect().top + 96;
        let current = sections[0].id;
        for (const s of sections) if (s.getBoundingClientRect().top <= line) current = s.id;
        if (screen.scrollTop + screen.clientHeight >= screen.scrollHeight - 4) current = sections[sections.length - 1].id;
        for (const b of nav.querySelectorAll('button')) b.toggleAttribute('data-on', b.dataset.for === current);
    };
    screen.addEventListener('scroll', mark, { passive: true });
    new ResizeObserver(mark).observe(screen);
    mark();
}
"#;

fn jump(id: &str) {
    document::eval(&format!(
        "window.__setJumpUntil = performance.now() + 900;\
         for (const b of document.querySelectorAll('.set-nav button')) b.toggleAttribute('data-on', b.dataset.for === '{id}');\
         document.getElementById('{id}')?.scrollIntoView({{behavior:'smooth',block:'start'}})"
    ));
}

#[component]
pub fn Settings() -> Element {
    let counts = use_db(|| Ok((app().library.playlists()?.len() as i64, app().library.favorites()?.len() as i64)));
    let prefs = PREFS.read();
    let (playlists, favorites) = counts();
    let updates = Updater::automatic();
    rsx! {
        div { class: "settings-wrap",
            div { class: "settings",
                nav { class: "set-nav", "aria-label": t("nav_settings"), onmounted: move |_| { document::eval(FOLLOW); },
                    div { class: "set-nav-title headline-s bold", {t("nav_settings")} }
                    for (id, key, shape) in SECTIONS.into_iter().filter(|(id, ..)| updates || *id != "set-updates") {
                        button { key: "{id}", "data-for": id, onclick: move |_| jump(id),
                            {icon(shape, 20)}
                            span { class: "line1", {t(key)} }
                        }
                    }
                }
                div { class: "set-body",
                    div { class: "set-profile",
                        Avatar { name: prefs.display_name.clone(), size: 72 }
                        span { class: "grow",
                            div { class: "headline-s xbold line1",
                                if prefs.display_name.trim().is_empty() { {t("settings_set_name")} } else { "{prefs.display_name}" }
                            }
                            div { class: "body-m c2", {meta(&[Some(plural("playlist_count", playlists)), Some(plural("favorite_count", favorites))])} }
                        }
                        button { class: "pill secondary row g8", "aria-label": t("settings_edit_name"), onclick: move |_| show(Overlay::YourName),
                            {icon(O_EDIT, 18)}
                            {t("settings_edit_name")}
                        }
                    }
                    Block { id: "set-general", title: t("settings_general"),
                        GroupRow { title: t("settings_language"), onclick: move |_| show(Overlay::Language),
                            span { class: "set-select", {Language::from_tag(&prefs.language).label()} {icon(O_EXPAND_MORE, 18)} }
                        }
                    }
                    Startup { minimized: prefs.start_minimized }
                    Block { id: "set-playback", title: t("settings_playback"),
                        GroupRow { title: t("settings_audio_source"), subtitle: t("provider_youtube_description"), {value_text("YouTube".into())} }
                        {group_divider()}
                        GroupRow {
                            title: t("settings_autoplay"),
                            subtitle: t("settings_autoplay_subtitle"),
                            checked: prefs.autoplay,
                            onclick: move |_| app().prefs.edit(|p| p.autoplay = !p.autoplay),
                        }
                        if discord::available() {
                            {group_divider()}
                            GroupRow {
                                title: t("settings_discord"),
                                subtitle: t("settings_discord_subtitle"),
                                checked: prefs.discord_presence,
                                onclick: move |_| app().prefs.edit(|p| p.discord_presence = !p.discord_presence),
                            }
                        }
                    }
                    Shortcuts { everywhere: prefs.shortcuts_everywhere }
                    Voice { keys: Action::Voice.keys(&prefs), hearer: whisper::model(&prefs.voice_whisper) }
                    Games { on: prefs.game_overlay, shortcut: prefs.game_shortcut.clone() }
                    Downloads { unmetered: prefs.download_wifi_only }
                    if updates { Updates { auto: prefs.auto_update } }
                    Block { id: "set-privacy", title: t("settings_privacy"),
                        GroupRow { title: t("settings_local_title"), subtitle: t("settings_local_subtitle") }
                    }
                    Block { id: "set-about", title: t("settings_about"),
                        GroupRow { title: t("settings_version"), {value_text(VERSION.into())} }
                        {group_divider()}
                        GroupRow { title: t("settings_source_code"), subtitle: "github.com/{REPOSITORY}", onclick: move |_| open_outside(REPOSITORY_URL),
                            span { class: "c3", {icon(O_OPEN_IN_NEW, 18)} }
                        }
                        {group_divider()}
                        GroupRow { title: t("settings_typography"), subtitle: "Plus Jakarta Sans · SIL OFL 1.1" }
                    }
                }
            }
        }
    }
}

/// One section of the page: a heading and its rows, which the side list jumps to.
#[component]
fn Block(id: &'static str, title: String, children: Element) -> Element {
    rsx! {
        section { id, class: "set-sec",
            h2 { class: "set-h", "{title}" }
            div { class: "set-list", {children} }
        }
    }
}

/// Starting with Windows, and whether the window then shows.
#[component]
fn Startup(minimized: bool) -> Element {
    let mut on = use_signal(startup::enabled);
    let toggle = move |_| {
        if let Err(e) = startup::set(!on()) {
            log::warn!("could not change what starts with Windows: {e}");
        }
        on.set(startup::enabled());
    };
    rsx! {
        Block { id: "set-startup", title: t("settings_startup"),
            GroupRow { title: t("settings_start_with_windows"), subtitle: t("settings_start_with_windows_subtitle"), checked: on(), onclick: toggle }
            if on() {
                {group_divider()}
                GroupRow {
                    title: t("settings_start_minimized"),
                    subtitle: t("settings_start_minimized_subtitle"),
                    checked: minimized,
                    onclick: move |_| app().prefs.edit(|p| p.start_minimized = !p.start_minimized),
                }
            }
        }
    }
}

/// A shortcut, which a click records again.
#[component]
fn ShortcutRow(
    /// Tells it apart from the others while it is recorded.
    id: &'static str,
    title: String,
    #[props(default)] subtitle: Option<String>,
    keys: Option<String>,
    /// Another program has it.
    taken: bool,
    /// What it does; None is the games' overlay, which cannot go without a shortcut.
    action: Option<Action>,
    onrecord: EventHandler<Option<String>>,
) -> Element {
    let recording = RECORDING() == Some(id);
    let mut refused = use_signal(|| None::<String>);
    let stop = move || {
        if *RECORDING.peek() == Some(id) {
            *RECORDING.write() = None;
        }
    };
    // Leaving the page stops the recording, which would keep the shortcuts asleep.
    use_drop(stop);
    let record = move |e: KeyboardEvent| {
        if *RECORDING.peek() != Some(id) {
            return;
        }
        e.prevent_default();
        let held = e.modifiers();
        let held = Held { ctrl: held.ctrl(), alt: held.alt(), shift: held.shift(), win: held.meta() };
        match e.key() {
            Key::Escape => {}
            Key::Backspace if action.is_some() => onrecord.call(None),
            key => {
                let Some(made) = overlay::shortcut(&key.to_string(), &e.code().to_string(), held) else { return };
                if let Some(owner) = shortcuts::owner(&PREFS.peek(), &made, action) {
                    refused.set(Some(tf("shortcut_in_use", &[&overlay::keys(&made).join(" + "), &t(owner)])));
                    return;
                }
                onrecord.call(Some(made));
            }
        }
        stop();
    };
    let (hint, wrong) = match refused() {
        Some(text) if recording => (Some(text), true),
        _ if recording => (Some(t(if action.is_some() { "shortcut_recording" } else { "game_shortcut_recording" })), false),
        _ if taken => (Some(t("game_shortcut_taken")), true),
        _ => (subtitle, false),
    };
    rsx! {
        button { class: "group-row", "data-recording": recording.then_some("1"),
            onclick: move |_| {
                refused.set(None);
                *RECORDING.write() = Some(id);
            },
            onkeydown: record,
            onblur: move |_| stop(),
            span { class: "grow",
                div { class: "title-s", "{title}" }
                if let Some(hint) = hint {
                    div { class: if wrong { "body-s err" } else { "body-s c2" }, "{hint}" }
                }
            }
            if recording {
                span { class: "lime", {t("game_shortcut_press")} }
            } else if let Some(keys) = keys {
                {key_caps(&keys)}
            } else {
                span { class: "c3", {t("shortcut_none")} }
            }
        }
    }
}

/// The player's shortcuts and where they work.
#[component]
fn Shortcuts(everywhere: bool) -> Element {
    let prefs = PREFS.read();
    let taken = TAKEN_KEYS();
    rsx! {
        Block { id: "set-shortcuts", title: t("settings_shortcuts"),
            GroupRow {
                title: t("shortcuts_everywhere"),
                subtitle: t("shortcuts_everywhere_subtitle"),
                checked: everywhere,
                onclick: move |_| app().prefs.edit(|p| p.shortcuts_everywhere = !p.shortcuts_everywhere),
            }
            for action in Action::ALL {
                Fragment { key: "{action.id()}",
                    {group_divider()}
                    ShortcutRow {
                        id: action.id(),
                        title: t(action.title()),
                        keys: action.keys(&prefs),
                        taken: taken.contains(&action),
                        action,
                        onrecord: move |keys| app().prefs.edit(|p| action.set(p, keys)),
                    }
                }
            }
            if !prefs.shortcuts.is_empty() {
                {group_divider()}
                GroupRow { title: t("shortcuts_reset"), onclick: move |_| app().prefs.edit(|p| p.shortcuts.clear()),
                    span { class: "set-btn", {t("settings_download_folder_reset_action")} }
                }
            }
        }
    }
}

/// Requests by voice: how they work, what hears them and what leaves the computer.
#[component]
fn Voice(keys: Option<String>, hearer: &'static whisper::Model) -> Element {
    let status = voice::use_whisper()();
    let hearer_state = match status.downloading {
        Some((id, percent)) if id == hearer.id => tf("whisper_downloading", &[&percent]),
        _ if status.installed.contains(&hearer.id) => tf("whisper_installed", &[&file_size(hearer.bytes)]),
        _ => tf("whisper_first_use", &[&file_size(hearer.bytes)]),
    };
    rsx! {
        Block { id: "set-voice", title: t("settings_voice"),
            GroupRow { title: t("voice_how"), subtitle: t("voice_how_subtitle"), onclick: move |_| voice::press(),
                if let Some(keys) = keys { {key_caps(&keys)} }
                span { class: "set-btn", {t("voice_try")} }
            }
            {group_divider()}
            GroupRow { title: t("voice_whisper"), subtitle: hearer_state, onclick: move |_| show(Overlay::Whisper),
                span { class: "set-select", "{hearer.name}" {icon(O_EXPAND_MORE, 18)} }
            }
            {group_divider()}
            GroupRow { title: t("voice_privacy"), subtitle: t("voice_privacy_subtitle") }
        }
    }
}

/// The overlay for games and its shortcut.
#[component]
fn Games(on: bool, shortcut: String) -> Element {
    rsx! {
        Block { id: "set-games", title: t("settings_games"),
            GroupRow {
                title: t("game_overlay"),
                subtitle: t("game_overlay_subtitle"),
                checked: on,
                onclick: move |_| app().prefs.edit(|p| p.game_overlay = !p.game_overlay),
            }
            {group_divider()}
            ShortcutRow {
                id: "game",
                title: t("game_shortcut"),
                subtitle: t("game_shortcut_subtitle"),
                keys: shortcut,
                taken: on && TAKEN(),
                action: None,
                onrecord: move |keys: Option<String>| {
                    if let Some(keys) = keys {
                        app().prefs.edit(|p| p.game_shortcut = keys);
                    }
                },
            }
        }
    }
}

/// Offline playlists: what they weigh, where they are, the network rule, and removing everything.
#[component]
fn Downloads(unmetered: bool) -> Element {
    let mut moving = use_signal(|| false);
    let mut failed = use_signal(|| false);
    let mut place = move |parent: Option<PathBuf>| {
        moving.set(true);
        failed.set(false);
        spawn(async move {
            let moved = rt::run(async move { tokio::task::spawn_blocking(move || app().downloads.move_to(parent.as_deref())).await }).await;
            if let Err(e) = moved.map_err(std::io::Error::other).and_then(|r| r) {
                log::warn!("could not change the downloads folder: {e}");
                failed.set(true);
            }
            moving.set(false);
        });
    };
    let choose = move |()| {
        spawn(async move {
            let dialog = rfd::AsyncFileDialog::new().set_title(t("settings_download_folder")).set_parent(&window().window);
            if let Some(folder) = dialog.pick_folder().await {
                place(Some(folder.path().to_path_buf()));
            }
        });
    };
    let custom = PREFS.read().download_dir.is_some();
    let folder = if moving() {
        t("settings_download_folder_moving")
    } else if failed() {
        t("settings_download_folder_error")
    } else {
        app().downloads.directory().display().to_string()
    };
    let storage = use_db(|| {
        DOWNLOADING();
        // Another folder may be on another disk, with other free space.
        let _ = PREFS.read();
        app().downloads.storage()
    })();
    let room = storage.bytes + storage.free;
    let share = if room > 0 { storage.bytes as f64 / room as f64 * 100.0 } else { 0.0 };
    // At least a sliver, so a few MB still show as something.
    let share = if storage.bytes > 0 { share.max(1.5) } else { 0.0 };
    rsx! {
        Block { id: "set-downloads", title: t("settings_downloads"),
            div { class: "col g8 set-storage",
                div { class: "row g8", style: "align-items:baseline",
                    span { class: "headline-s xbold lime", {file_size(storage.bytes)} }
                    span { class: "body-s c2", {t("settings_download_used")} }
                }
                div { class: "progress", style: "height:6px;border-radius:3px", i { style: "width:{share}%" } }
                div { class: "body-s c2", {meta(&[Some(song_count(storage.songs)), Some(tf("settings_download_free", &[&file_size(storage.free)]))])} }
            }
            for (id, name, songs, bytes) in storage.playlists {
                Fragment { key: "{id}",
                    {group_divider()}
                    GroupRow { title: name, subtitle: song_count(songs), {value_text(file_size(bytes))} }
                }
            }
            {group_divider()}
            GroupRow { title: t("settings_download_folder"), subtitle: folder, onclick: (!moving()).then_some(EventHandler::new(choose)),
                if moving() { {spinner(20)} } else { span { class: "set-btn", {t("settings_download_folder_change")} } }
            }
            if custom && !moving() {
                {group_divider()}
                GroupRow { title: t("settings_download_folder_reset"), onclick: move |_| place(None), span { class: "set-btn", {t("settings_download_folder_reset_action")} } }
            }
            {group_divider()}
            GroupRow {
                title: t("settings_download_wifi"),
                subtitle: t("settings_download_wifi_subtitle"),
                checked: unmetered,
                onclick: move |_| {
                    app().prefs.edit(|p| p.download_wifi_only = !p.download_wifi_only);
                    app().downloads.schedule();
                },
            }
            if storage.songs > 0 {
                {group_divider()}
                GroupRow { title: t("settings_download_clear"), onclick: move |_| show(Overlay::ClearDownloads), span { class: "set-btn danger", {t("settings_download_clear_action")} } }
            }
        }
    }
}

#[component]
fn Updates(auto: bool) -> Element {
    let state = UPDATE();
    let busy = matches!(state, UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Installing(_));
    let ready = match &state {
        UpdateState::Ready(release) => Some(release.version.clone()),
        _ => None,
    };
    let status = match &state {
        UpdateState::Idle => tf("update_status_idle", &[&VERSION]),
        UpdateState::Checking => t("update_status_checking"),
        UpdateState::UpToDate => tf("update_status_up_to_date", &[&VERSION]),
        UpdateState::Downloading(release, percent) => tf("update_status_downloading", &[&release.version, percent]),
        UpdateState::Ready(release) => tf("update_status_ready", &[&release.version]),
        UpdateState::Installing(release) => tf("update_status_installing", &[&release.version]),
        UpdateState::Failed(text) => text.clone(),
    };
    let title = match &ready {
        Some(version) => tf("update_install_version", &[version]),
        None => t(if busy { "update_updating" } else { "update_check" }),
    };
    let install = ready.is_some();
    let act = EventHandler::new(move |()| if install { super::install_update() } else { app().updater.check(true) });
    rsx! {
        Block { id: "set-updates", title: t("settings_updates"),
            GroupRow {
                title: t("settings_auto_update"),
                subtitle: t("settings_auto_update_subtitle"),
                checked: auto,
                onclick: move |_| app().prefs.edit(|p| p.auto_update = !p.auto_update),
            }
            {group_divider()}
            GroupRow { title: status, onclick: (!busy).then_some(act),
                if busy { {spinner(20)} } else { span { class: if install { "set-btn primary" } else { "set-btn" }, "{title}" } }
            }
        }
    }
}
