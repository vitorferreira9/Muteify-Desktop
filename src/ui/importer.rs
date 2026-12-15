//! Import: a link or QR code becomes a playlist. Also the prompt that offers a link just copied.

use dioxus::prelude::*;
use std::sync::Mutex;

use super::icons::*;
use super::kit::*;
use super::state::*;
use crate::app::app;
use crate::core::strings::{plural, t, tf};
use crate::core::text::{duration, song_count, total_duration};
use crate::core::{info::NAME, rt, user_message};
use crate::data::links::{self, ImportLink, SpotifyKind};
use crate::data::share;
use crate::model::{ImportedPlaylist, Provider};

const NAME_MAX: usize = 80;

// Clipboard

fn copied_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

/// Text Muteify copied itself (a shared code): never offered back.
static IGNORED: Mutex<String> = Mutex::new(String::new());

pub fn ignore_copied(text: &str) {
    *IGNORED.lock().unwrap() = share::find_code(text).unwrap_or(text).to_string();
}

/// Puts `text` in the clipboard and returns whether it worked.
pub fn copy_text(text: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).inspect_err(|e| log::warn!("could not copy: {e}")).is_ok()
}

/// The first link or code in a text that may hold more than it.
pub fn link_in(text: &str) -> Option<String> {
    if let Some(code) = share::find_code(text) {
        return Some(code.to_string());
    }
    text.split_whitespace().find(|w| w.starts_with("http://") || w.starts_with("https://") || w.starts_with("spotify:")).map(str::to_string)
}

/// Opens Import on a link that came from outside.
pub fn receive(link: String) {
    *PENDING_LINK.write() = Some(link);
    close();
    open(Route::Root(Tab::Import));
}

fn provider_of(link: &ImportLink) -> Option<Provider> {
    match link {
        ImportLink::Spotify { .. } => Some(Provider::Spotify),
        ImportLink::YouTubePlaylist { music, .. } | ImportLink::YouTubeVideo { music, .. } => Some(if *music { Provider::YouTubeMusic } else { Provider::YouTube }),
        ImportLink::Shared { .. } => None,
    }
}

// The prompt for a copied link

#[derive(Clone, PartialEq)]
pub struct Offer {
    link: String,
    title: &'static str,
    provider: Option<Provider>,
}

/// The offer for what is in the clipboard; None when it is nothing to import or was offered
/// already.
pub fn offer() -> Option<Offer> {
    let link = link_in(&copied_text()?)?;
    if link == *IGNORED.lock().unwrap() {
        return None;
    }
    let parsed = links::parse(&link).ok()?;
    if app().prefs.get().last_link.as_ref() == Some(&link) {
        return None;
    }
    app().prefs.edit(|p| p.last_link = Some(link.clone()));
    let title = match &parsed {
        ImportLink::Spotify { kind: SpotifyKind::Album, .. } => "copied_album",
        ImportLink::Spotify { kind: SpotifyKind::Track, .. } | ImportLink::YouTubeVideo { .. } => "copied_song",
        _ => "copied_playlist",
    };
    Some(Offer { link, title, provider: provider_of(&parsed) })
}

#[component]
pub fn CopiedPrompt(offer: Signal<Option<Offer>>) -> Element {
    // Long enough to read; then it goes away by itself.
    use_resource(move || async move {
        if offer.read().is_some() {
            wait(15_000).await;
            offer.set(None);
        }
    });
    let hidden = *NAV.read().current() == Route::Root(Tab::Import);
    let Some(current) = offer().filter(|_| !hidden) else { return rsx! {} };
    rsx! {
        div { class: "prompt", role: "status",
            {logo(current.provider, 32)}
            div { class: "grow",
                div { class: "title-s bold", {t(current.title)} }
                div { class: "body-s c2", {t("copied_question")} }
            }
            TextBtn { label: t("action_import"),
                onclick: move |_| {
                    offer.set(None);
                    receive(current.link.clone());
                },
            }
            IconBtn { shape: F_CLOSE, label: t("action_close"), onclick: move |_| offer.set(None) }
        }
    }
}

// The screen

/// The text of a QR code in the clipboard's image, if there is one.
fn copied_qr() -> Option<String> {
    let image = arboard::Clipboard::new().ok()?.get_image().ok()?;
    let pixels = image::RgbaImage::from_raw(image.width as u32, image.height as u32, image.bytes.into_owned())?;
    share::read_qr(pixels.into())
}

#[component]
pub fn Import() -> Element {
    let mut link = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut loading = use_signal(|| false);
    let mut saving = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut preview = use_signal(|| None::<ImportedPlaylist>);
    let mut job = use_signal(|| None::<dioxus::core::Task>);
    let load = use_callback(move |()| {
        let parsed = match links::parse(&link.peek()) {
            Ok(parsed) => parsed,
            Err(e) => return error.set(Some(user_message(&e, &t("error_link_invalid")))),
        };
        if let Some(task) = job.write().take() {
            task.cancel();
        }
        loading.set(true);
        error.set(None);
        preview.set(None);
        job.set(Some(spawn(async move {
            let found = rt::run(async move {
                let known = app().library.source_ids_with_artwork(Provider::Spotify).unwrap_or_default();
                links::import(&parsed, &known).await
            })
            .await;
            match found {
                Ok(playlist) => {
                    let title = if playlist.title.trim().is_empty() { t("untitled") } else { playlist.title.clone() };
                    name.set(title.chars().take(NAME_MAX).collect());
                    preview.set(Some(playlist));
                }
                Err(e) => error.set(Some(user_message(&e, &t("import_error_read")))),
            }
            loading.set(false);
        })));
    });
    let mut reset = move || {
        if let Some(task) = job.write().take() {
            task.cancel();
        }
        link.set(String::new());
        name.set(String::new());
        loading.set(false);
        saving.set(false);
        error.set(None);
        preview.set(None);
    };
    let mut read = move |text: String| {
        link.set(text.trim().to_string());
        load(());
    };
    use_effect(move || {
        if let Some(text) = PENDING_LINK() {
            *PENDING_LINK.write() = None;
            read(text);
        }
    });
    let save = move |()| {
        let Some(playlist) = preview.peek().clone().filter(|_| !saving()) else { return };
        saving.set(true);
        error.set(None);
        let typed = name.peek().trim().to_string();
        let title = [typed, playlist.title.trim().to_string(), t("untitled")].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
        let about = playlist.owner.as_ref().map(|owner| tf("import_description", &[&playlist.provider.label(), owner]));
        match app().library.save_imported(&title, &playlist, about.as_deref()) {
            Ok(id) => {
                reset();
                NAV.write().imported(id);
            }
            Err(e) => {
                log::error!("could not save an import: {e}");
                saving.set(false);
                error.set(Some(t("import_error_save")));
            }
        }
    };
    if let Some(playlist) = preview() {
        return rsx! {
            Preview { playlist: playlist.clone(), name, error: error(), saving: saving(), onsave: save, onreset: move |_| reset() }
            {columns(false)}
            div { class: "list",
                for (i, track) in playlist.tracks.into_iter().enumerate() {
                    Row {
                        key: "{i}",
                        title: track.title,
                        subtitle: meta(&[Some(track.artist.clone()), track.album.clone()]),
                        seed: track.album.unwrap_or(track.artist),
                        artwork: track.artwork,
                        index: i + 1,
                        if let Some(ms) = track.duration_ms { span { class: "label-m c3", style: "padding-right:8px", {duration(ms)} } }
                    }
                }
            }
        };
    }
    let paste = move |_| match copied_text().filter(|text| !text.trim().is_empty()) {
        Some(text) => read(link_in(&text).unwrap_or(text)),
        None => error.set(Some(t("import_clipboard_empty"))),
    };
    let scan = move |_| {
        if let Some(text) = copied_qr() {
            return read(text);
        }
        spawn(async move {
            let Some(file) = rfd::AsyncFileDialog::new().add_filter("", &["png", "jpg", "jpeg", "webp", "gif"]).pick_file().await else { return };
            let found = rt::run(async move { image::open(file.path()).ok().and_then(share::read_qr) }).await;
            match found {
                Some(text) => read(text),
                None => error.set(Some(t("import_scan_none"))),
            }
        });
    };
    let detected = links::parse(&link.read()).ok();
    let typed = !link.read().trim().is_empty();
    let ready = detected.is_some() && !loading();
    rsx! {
        div { class: "px col g12 narrow",
            div { {screen_title(t("nav_import"))}
                TextField { value: link, placeholder: t("import_link_hint"), shape: O_LINK, max: 20_000, onenter: move |_| load(()),
                    if typed {
                        button { class: if ready { "mini-btn go on" } else { "mini-btn go" }, disabled: !ready, "aria-label": t("import_fetch"), title: t("import_fetch"), onclick: move |_| load(()),
                            {icon(O_ARROW_FORWARD, 18)}
                        }
                    }
                }
            }
            if loading() {
                div { class: "row g8 body-s c2", style: "padding:0 4px", {spinner(16)} {t("import_reading")} }
            } else if let Some(text) = error() {
                div { class: "body-s err", style: "padding:0 4px", role: "alert", "{text}" }
            } else if let Some(found) = detected {
                Detected { link: found }
            }
            div { class: "pair",
                ActionCard { shape: O_CONTENT_PASTE, title: t("import_paste_title"), hint: t("import_paste_hint"), disabled: loading(), onclick: paste }
                ActionCard { shape: O_QR_CODE_SCANNER, title: t("import_scan_title"), hint: t("import_scan_detail"), disabled: loading(), onclick: scan }
            }
            {group_label(t("import_how_title"))}
            div { class: "group",
                GroupRow { shape: O_LIBRARY_MUSIC, title: t("import_how_step1") }
                {group_divider()}
                GroupRow { shape: O_SHARE, title: t("import_how_step2") }
                {group_divider()}
                GroupRow { shape: O_CONTENT_COPY, title: t("import_how_step3_desktop") }
            }
            {group_label(t("import_sources_title"))}
            div { class: "group",
                for (i, provider) in Provider::ALL.into_iter().enumerate() {
                    if i > 0 { {group_divider()} }
                    GroupRow { brand: provider, title: provider.label(), subtitle: t(if provider == Provider::YouTube { "import_source_youtube_kinds" } else { "import_source_music_kinds" }) }
                }
            }
            {group_label(t("settings_privacy"))}
            div { class: "group",
                GroupRow { shape: O_LOCK, title: t("import_privacy_title"), subtitle: tf("import_privacy_subtitle", &[&NAME]) }
            }
        }
    }
}

#[component]
fn ActionCard(shape: &'static str, title: String, hint: String, disabled: bool, onclick: EventHandler<()>) -> Element {
    rsx! {
        button { class: "card", disabled, onclick: move |_| onclick.call(()),
            span { class: "lime-disc", {icon(shape, 22)} }
            span { class: "grow",
                div { class: "title-s", "{title}" }
                div { class: "body-s c2", "{hint}" }
            }
        }
    }
}

#[component]
fn Detected(link: ImportLink) -> Element {
    let kind = match &link {
        ImportLink::Spotify { kind: SpotifyKind::Album, .. } => "import_kind_album",
        ImportLink::Spotify { kind: SpotifyKind::Track, .. } => "import_kind_song",
        ImportLink::YouTubeVideo { .. } => "import_kind_video",
        _ => "import_kind_playlist",
    };
    let provider = provider_of(&link);
    rsx! {
        div { class: "row g8 body-s c2", style: "padding:0 4px",
            {logo(provider, 16)}
            {meta(&[Some(provider.map_or(NAME, Provider::label).to_string()), Some(t(kind))])}
        }
    }
}

fn notices(p: &ImportedPlaylist) -> Vec<String> {
    let mut notices = Vec::new();
    if p.truncated {
        notices.push(match (p.provider, p.total_available) {
            (Provider::Spotify, Some(total)) => tf("import_spotify_truncated_total", &[&p.tracks.len(), &total]),
            (Provider::Spotify, None) => tf("import_spotify_truncated", &[&p.tracks.len()]),
            _ => tf("import_truncated", &[&(p.tracks.len() + p.skipped)]),
        });
    }
    if p.skipped > 0 {
        notices.push(plural("import_skipped", p.skipped as i64));
    }
    notices
}

#[component]
fn Preview(playlist: ImportedPlaylist, name: Signal<String>, error: Option<String>, saving: bool, onsave: EventHandler<()>, onreset: EventHandler<()>) -> Element {
    let total: i64 = playlist.tracks.iter().filter_map(|t| t.duration_ms).sum();
    let provider = (!playlist.shared).then_some(playlist.provider);
    let notices = notices(&playlist);
    rsx! {
        Hero { seed: playlist.source_url.clone(), title: playlist.title.clone(), eyebrow: provider.map_or(NAME, Provider::label), artwork: playlist.artwork.clone(),
            div { class: "row g8 c2",
                // A playlist shared from another Muteify shows as Muteify's, not YouTube Music's.
                {logo(provider, 16)}
                {meta(&[playlist.owner.clone(), Some(song_count(playlist.tracks.len() as i64)), (total > 0).then(|| total_duration(total))])}
            }
        }
        div { class: "px col g16", style: "max-width:640px;padding-top:16px;padding-bottom:16px",
            if !notices.is_empty() {
                div { class: "notice",
                    {icon(O_INFO, 18)}
                    div { class: "col g4 body-s",
                        for text in notices { div { key: "{text}", "{text}" } }
                    }
                }
            }
            div { class: "col g4",
                div { class: "label-m c2", style: "padding-left:4px", {t("playlist_name")} }
                TextField { value: name, placeholder: t("playlist_name"), max: NAME_MAX as u32, onenter: move |_| onsave.call(()) }
            }
            if let Some(text) = error { div { class: "body-s err", role: "alert", "{text}" } }
            div { class: "row g8",
                Pill { label: t(if saving { "import_saving" } else { "import_save" }), disabled: saving, onclick: move |_| onsave.call(()) }
                Pill { label: t("import_other_link"), secondary: true, disabled: saving, onclick: move |_| onreset.call(()) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::link_in;

    #[test]
    fn finds_the_link_in_a_shared_text() {
        assert_eq!(link_in("Ouça isto: https://open.spotify.com/playlist/x?si=1 !").as_deref(), Some("https://open.spotify.com/playlist/x?si=1"));
        assert_eq!(link_in("spotify:album:abc").as_deref(), Some("spotify:album:abc"));
        assert_eq!(link_in("just words"), None);
    }
}
