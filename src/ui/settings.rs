//! Settings.

use dioxus::desktop::window;
use dioxus::prelude::*;
use std::path::PathBuf;

use super::game::{key_caps, RECORDING, TAKEN};
use super::icons::*;
use super::kit::*;
use super::state::*;
use crate::app::app;
use crate::core::info::{REPOSITORY, REPOSITORY_URL, VERSION};
use crate::core::rt;
use crate::core::strings::{plural, t, tf, Language};
use crate::core::text::{file_size, song_count};
use crate::data::updater::{UpdateState, Updater};
use crate::overlay::{self, Held};
use crate::startup;

#[component]
pub fn Settings() -> Element {
    let counts = use_db(|| Ok((app().library.playlists()?.len() as i64, app().library.favorites()?.len() as i64)));
    let prefs = PREFS.read();
    let (playlists, favorites) = counts();
    rsx! {
        div { class: "px col g8 narrow",
            {screen_title(t("nav_settings"))}
            button { class: "card", "aria-label": t("settings_edit_name"), onclick: move |_| show(Overlay::YourName),
                Avatar { name: prefs.display_name.clone(), size: 64 }
                span { class: "grow", style: "padding-left:4px",
                    div { class: "title-l bold line1",
                        if prefs.display_name.trim().is_empty() { {t("settings_set_name")} } else { "{prefs.display_name}" }
                    }
                    div { class: "c2", {meta(&[Some(plural("playlist_count", playlists)), Some(plural("favorite_count", favorites))])} }
                }
                span { class: "c2", style: "padding:12px", {icon(O_EDIT, 24)} }
            }
            {group_label(t("settings_general"))}
            div { class: "group",
                GroupRow { shape: O_LANGUAGE, title: t("settings_language"), onclick: move |_| show(Overlay::Language), {value_text(Language::from_tag(&prefs.language).label())} }
            }
            Startup { minimized: prefs.start_minimized }
            {group_label(t("settings_playback"))}
            div { class: "group",
                GroupRow { shape: O_MUSIC_NOTE, title: t("settings_audio_source"), subtitle: t("provider_youtube_description"), {value_text("YouTube".into())} }
                {group_divider()}
                GroupRow {
                    shape: O_RADIO,
                    title: t("settings_autoplay"),
                    subtitle: t("settings_autoplay_subtitle"),
                    checked: prefs.autoplay,
                    onclick: move |_| app().prefs.edit(|p| p.autoplay = !p.autoplay),
                }
            }
            Games { on: prefs.game_overlay, shortcut: prefs.game_shortcut.clone() }
            Downloads { unmetered: prefs.download_wifi_only }
            if Updater::automatic() { Updates { auto: prefs.auto_update } }
            {group_label(t("settings_privacy"))}
            div { class: "group",
                GroupRow { shape: O_LOCK, title: t("settings_local_title"), subtitle: t("settings_local_subtitle") }
            }
            {group_label(t("settings_about"))}
            div { class: "group",
                GroupRow { shape: O_INFO, title: t("settings_version"), {value_text(VERSION.into())} }
                {group_divider()}
                GroupRow { shape: O_CODE, title: t("settings_source_code"), subtitle: "github.com/{REPOSITORY}", onclick: move |_| open_outside(REPOSITORY_URL),
                    span { class: "c3", {icon(O_OPEN_IN_NEW, 18)} }
                }
                {group_divider()}
                GroupRow { shape: O_TEXT_FIELDS, title: t("settings_typography"), subtitle: "Plus Jakarta Sans · SIL OFL 1.1" }
            }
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
        {group_label(t("settings_startup"))}
        div { class: "group",
            GroupRow { shape: O_POWER, title: t("settings_start_with_windows"), subtitle: t("settings_start_with_windows_subtitle"), checked: on(), onclick: toggle }
            if on() {
                {group_divider()}
                GroupRow {
                    shape: O_MINIMIZE,
                    title: t("settings_start_minimized"),
                    subtitle: t("settings_start_minimized_subtitle"),
                    checked: minimized,
                    onclick: move |_| app().prefs.edit(|p| p.start_minimized = !p.start_minimized),
                }
            }
        }
    }
}

/// The overlay for games and its shortcut, which a click records again.
#[component]
fn Games(on: bool, shortcut: String) -> Element {
    let recording = RECORDING();
    let taken = on && !recording && TAKEN();
    // Leaving the page stops the recording, which would keep the shortcut asleep.
    use_drop(|| *RECORDING.write() = false);
    let record = move |e: KeyboardEvent| {
        if !*RECORDING.peek() {
            return;
        }
        e.prevent_default();
        let held = e.modifiers();
        let held = Held { ctrl: held.ctrl(), alt: held.alt(), shift: held.shift(), win: held.meta() };
        let key = e.key();
        if key != Key::Escape {
            let Some(made) = overlay::shortcut(&key.to_string(), &e.code().to_string(), held) else { return };
            app().prefs.edit(|p| p.game_shortcut = made);
        }
        *RECORDING.write() = false;
    };
    let hint = match (recording, taken) {
        (true, _) => "game_shortcut_recording",
        (_, true) => "game_shortcut_taken",
        _ => "game_shortcut_subtitle",
    };
    rsx! {
        {group_label(t("settings_games"))}
        div { class: "group",
            GroupRow {
                shape: O_GAMEPAD,
                title: t("game_overlay"),
                subtitle: t("game_overlay_subtitle"),
                checked: on,
                onclick: move |_| app().prefs.edit(|p| p.game_overlay = !p.game_overlay),
            }
            {group_divider()}
            button { class: "group-row", "data-recording": recording.then_some("1"),
                onclick: move |_| *RECORDING.write() = true,
                onkeydown: record,
                onblur: move |_| *RECORDING.write() = false,
                span { class: "disc", {icon(O_KEYBOARD, 20)} }
                span { class: "grow",
                    div { class: "title-s", {t("game_shortcut")} }
                    div { class: if taken { "body-s err" } else { "body-s c2" }, {t(hint)} }
                }
                if recording {
                    span { class: "lime", {t("game_shortcut_press")} }
                } else {
                    {key_caps(&shortcut)}
                }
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
        {group_label(t("settings_downloads"))}
        div { class: "group",
            div { class: "col g8", style: "padding:16px",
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
                    GroupRow { shape: O_QUEUE_MUSIC, title: name, subtitle: song_count(songs), {value_text(file_size(bytes))} }
                }
            }
            {group_divider()}
            GroupRow { shape: O_FOLDER, title: t("settings_download_folder"), subtitle: folder, onclick: (!moving()).then_some(EventHandler::new(choose)),
                if moving() { {spinner(20)} }
            }
            if custom && !moving() {
                {group_divider()}
                GroupRow { shape: O_REFRESH, title: t("settings_download_folder_reset"), onclick: move |_| place(None) }
            }
            {group_divider()}
            GroupRow {
                shape: O_WIFI,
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
                GroupRow { shape: O_DELETE_OUTLINE, title: t("settings_download_clear"), onclick: move |_| show(Overlay::ClearDownloads) }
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
        {group_label(t("settings_updates"))}
        div { class: "group",
            GroupRow {
                shape: O_AUTORENEW,
                title: t("settings_auto_update"),
                subtitle: t("settings_auto_update_subtitle"),
                checked: auto,
                onclick: move |_| app().prefs.edit(|p| p.auto_update = !p.auto_update),
            }
            {group_divider()}
            GroupRow { shape: O_SYSTEM_UPDATE, title, subtitle: status, highlight: install, onclick: (!busy).then_some(act),
                if busy { {spinner(20)} }
            }
        }
    }
}
