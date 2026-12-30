//! The design system's pieces, as in the Android app's `core/design`. Styles are in
//! `assets/style.css`.

use dioxus::prelude::*;

use super::icons::*;
use super::selection::{self, Pick};
use super::state::{show, Credits, Overlay, Song, PLAYBACK};
use crate::app::app;
use crate::core::rt;
use crate::core::strings::{t, tf};
use crate::core::text::{self, duration, initials, java_hash, meta_line, mosaic_urls};
use crate::data::covers::OWN_PREFIX;
use crate::model::{Provider, RemoteSong, ShelfId, Track};
use crate::player::queue::{QueueItem, Shuffle};

pub fn icon(shape: &'static str, size: u32) -> Element {
    rsx! { svg { view_box: "0 0 24 24", width: "{size}", height: "{size}", "aria-hidden": "true", dangerous_inner_html: shape } }
}

/// `parts` joined as "a · b", leaving out the empty ones.
pub fn meta(parts: &[Option<String>]) -> String {
    let parts: Vec<&str> = parts.iter().flatten().map(String::as_str).filter(|p| !p.is_empty()).collect();
    meta_line(&parts)
}

// Covers

const GRADIENTS: [(u32, u32); 6] =
    [(0x6E9418, 0xC6F24E), (0x1F3A12, 0xDDF59B), (0x0F3B2E, 0x4FD6A0), (0x2A3A0C, 0xE8D64A), (0x143326, 0xC6F24E), (0x3A3A10, 0xF2B84A)];

pub fn gradient(index: usize) -> String {
    let (a, b) = GRADIENTS[index % GRADIENTS.len()];
    format!("linear-gradient(135deg, #{a:06X}, color-mix(in srgb, #{a:06X} 45%, #{b:06X}), #{b:06X})")
}

/// The gradient drawn for `seed` when there is no cover: always the same one.
pub fn gradient_for(seed: &str) -> String {
    gradient(java_hash(seed).unsigned_abs() as usize)
}

/// A cover as the web view loads it: through the local server, which keeps it on disk.
pub fn cover_url(url: &str) -> String {
    if url.starts_with("http") || url.starts_with(OWN_PREFIX) { format!("{}/cover?u={}", app().server, urlencoding::encode(url)) } else { url.to_string() }
}

pub fn playlist_seed(id: i64) -> String {
    format!("playlist-{id}")
}

/// A square cover over the gradient of its `seed`. `size` 0 leaves the size to the stylesheet.
#[component]
pub fn Art(seed: String, label: String, url: Option<String>, size: u32, radius: u32, #[props(default)] initials_on: bool) -> Element {
    let side = if size > 0 { format!("width:{size}px;height:{size}px;") } else { String::new() };
    let mosaic = url.as_deref().and_then(mosaic_urls);
    rsx! {
        div { class: "art", style: "{side}border-radius:{radius}px;background:{gradient_for(&seed)}",
            if initials_on && url.is_none() {
                span { {initials(&label)} }
            }
            if let Some(covers) = mosaic {
                div { class: "mosaic",
                    for (i, cover) in covers.iter().enumerate() {
                        img { key: "{i}", src: cover_url(cover), alt: "", loading: "lazy" }
                    }
                }
            } else if let Some(url) = &url {
                img { src: cover_url(url), alt: "", loading: "lazy" }
            }
        }
    }
}

/// A playlist's cover that can be changed: pointing at it says so.
#[component]
pub fn CoverButton(seed: String, label: String, url: Option<String>, size: u32, onclick: EventHandler<()>) -> Element {
    let choose = t("cover_choose");
    rsx! {
        button { class: "cover-btn", "aria-label": "{choose}", onclick: move |_| onclick.call(()),
            Art { seed, label, url, size, radius: 8, initials_on: true }
            span { class: "veil", {icon(O_EDIT, size / 5)} "{choose}" }
        }
    }
}

const COVER_FALLBACK: &str = "#1B2410";

/// The cover's own color, deepened so white text reads on it.
pub fn use_tint(url: Option<String>) -> String {
    let mut color = use_signal(|| COVER_FALLBACK.to_string());
    let _ = use_resource(use_reactive!(|(url,)| async move {
        let first = url.map(|u| mosaic_urls(&u).and_then(|m| m.first().cloned()).unwrap_or(u));
        let found = match first {
            Some(url) => rt::run(async move { app().covers.tint(&url).await }).await,
            None => None,
        };
        color.set(found.map_or(COVER_FALLBACK.to_string(), |(r, g, b)| format!("rgb({r},{g},{b})")));
    }));
    color()
}

#[component]
pub fn Avatar(name: String, size: u32) -> Element {
    rsx! {
        span { class: "avatar", style: "width:{size}px;height:{size}px;font-size:{size as f32 * 0.38}px",
            if name.trim().is_empty() { {icon(F_PERSON, size * 55 / 100)} } else { {initials(&name)} }
        }
    }
}

/// A service's own mark, in its own colors; None is Muteify itself.
pub fn logo(provider: Option<Provider>, size: u32) -> Element {
    match provider {
        Some(Provider::Spotify) => icon(BRAND_SPOTIFY, size),
        Some(Provider::YouTube) => icon(BRAND_YOUTUBE, size),
        Some(Provider::YouTubeMusic) => icon(BRAND_YOUTUBE_MUSIC, size),
        None => rsx! { img { src: "{app().server}/logo.png", width: "{size}", height: "{size}", alt: "", style: "border-radius:50%;flex:none" } },
    }
}

// Buttons

#[component]
pub fn IconBtn(
    shape: &'static str,
    label: String,
    onclick: EventHandler<()>,
    #[props(default = 24)] size: u32,
    #[props(default = "icon-btn".to_string(), into)] class: String,
    #[props(default)] style: &'static str,
    #[props(default)] disabled: bool,
) -> Element {
    rsx! {
        button { class, style, disabled, "aria-label": "{label}", title: "{label}",
            onclick: move |e| {
                e.stop_propagation();
                onclick.call(());
            },
            // In a row, a fast second click on the button is not a double click on the song.
            ondoubleclick: move |e| e.stop_propagation(),
            {icon(shape, size)}
        }
    }
}

#[component]
pub fn Pill(label: String, onclick: EventHandler<()>, #[props(default)] secondary: bool, #[props(default)] disabled: bool, #[props(default)] class: &'static str) -> Element {
    rsx! {
        button { class: if secondary { "pill secondary {class}" } else { "pill primary {class}" }, disabled, onclick: move |_| onclick.call(()), "{label}" }
    }
}

#[component]
pub fn Chip(label: String, on: bool, onclick: EventHandler<()>, #[props(default)] arrow: bool) -> Element {
    rsx! {
        button { class: if on { "chip on" } else { "chip" }, "aria-pressed": "{on}", onclick: move |_| onclick.call(()),
            "{label}"
            if arrow { {icon(O_EXPAND_MORE, 18)} }
        }
    }
}

#[component]
pub fn Favorite(on: bool, onclick: EventHandler<()>, #[props(default = 24)] size: u32, #[props(default = "icon-btn small".to_string(), into)] class: String) -> Element {
    // A style left out stays on the element, so it is undone instead.
    let style: &'static str = if on { "color:var(--lime)" } else { "color:revert-layer" };
    rsx! {
        IconBtn {
            shape: if on { F_FAVORITE } else { O_FAVORITE_BORDER },
            label: t(if on { "favorite_remove" } else { "favorite_add" }),
            style,
            size,
            class,
            onclick,
        }
    }
}

pub fn shuffle_icon(mode: Shuffle) -> &'static str {
    if mode == Shuffle::Smart { SHUFFLE_SMART } else { F_SHUFFLE }
}

pub fn shuffle_label(mode: Shuffle) -> String {
    t(match mode {
        Shuffle::Off => "shuffle_on",
        Shuffle::On => "shuffle_smart_on",
        Shuffle::Smart => "shuffle_off",
    })
}

/// Shuffle and repeat: lime with a dot underneath when on.
#[component]
pub fn ModeBtn(shape: &'static str, label: String, on: bool, onclick: EventHandler<()>, size: u32, #[props(default)] disabled: bool) -> Element {
    rsx! {
        button { class: if on { "icon-btn small mode on" } else { "icon-btn small mode" }, disabled, "aria-label": "{label}", title: "{label}", onclick: move |_| onclick.call(()),
            {icon(shape, size)}
            i {}
        }
    }
}

// Feedback

pub fn spinner(size: u32) -> Element {
    let stroke = if size <= 24 { 2 } else { 3 };
    rsx! { span { class: "spinner", role: "progressbar", style: "width:{size}px;height:{size}px;border-width:{stroke}px" } }
}

pub fn loading_row() -> Element {
    rsx! { div { class: "loading-row", {spinner(40)} } }
}

pub fn message(text: String) -> Element {
    rsx! { div { class: "message", "{text}" } }
}

#[component]
pub fn Empty(shape: &'static str, title: String, message: String, #[props(default)] action: Option<(String, EventHandler<()>)>) -> Element {
    rsx! {
        div { class: "empty",
            span { class: "disc", {icon(shape, 28)} }
            div { class: "title-m", "{title}" }
            div { class: "c2", "{message}" }
            if let Some((label, run)) = action {
                div { style: "padding-top:8px", Pill { label, onclick: run } }
            }
        }
    }
}

pub fn playing_mark() -> Element {
    rsx! { span { class: "eq", role: "img", "aria-label": t("now_playing"), title: t("now_playing"), {icon(F_GRAPHIC_EQ, 20)} } }
}

// Text

pub fn screen_title(title: String) -> Element {
    rsx! { h1 { class: "screen-title headline-l", "{title}" } }
}

#[component]
pub fn Section(title: String, #[props(default)] action: Option<(String, EventHandler<()>)>, #[props(default)] list: bool, children: Element) -> Element {
    rsx! {
        div { class: if list { "section list-section" } else { "section" },
            h2 { class: "title-l", "{title}" }
            if let Some((label, run)) = action {
                button { class: "label-l", onclick: move |_| run.call(()), "{label}" }
            }
            {children}
        }
    }
}

pub fn list_header(title: String) -> Element {
    rsx! { Section { title, list: true } }
}

#[component]
pub fn TextField(
    value: Signal<String>,
    placeholder: String,
    #[props(default)] shape: Option<&'static str>,
    #[props(default = 500)] max: u32,
    #[props(default)] focus: bool,
    #[props(default)] id: &'static str,
    #[props(default)] onenter: Option<EventHandler<()>>,
    children: Element,
) -> Element {
    rsx! {
        label { class: "field",
            if let Some(shape) = shape { {icon(shape, 20)} }
            input {
                id,
                value: "{value}",
                placeholder: "{placeholder}",
                "aria-label": "{placeholder}",
                maxlength: "{max}",
                spellcheck: "false",
                autocomplete: "off",
                oninput: move |e| value.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        if let Some(run) = onenter {
                            run.call(());
                        }
                    }
                },
                onmounted: move |e| async move {
                    if focus {
                        let _ = e.set_focus(true).await;
                    }
                },
            }
            {children}
        }
    }
}

/// A small field that narrows the list under it.
#[component]
pub fn FilterField(value: Signal<String>, placeholder: String) -> Element {
    rsx! {
        label { class: "filter",
            {icon(O_SEARCH, 18)}
            input { value: "{value}", placeholder: "{placeholder}", "aria-label": "{placeholder}", spellcheck: "false", oninput: move |e| value.set(e.value()) }
            ClearBtn { value }
        }
    }
}

/// The cross that empties a field.
#[component]
pub fn ClearBtn(value: Signal<String>) -> Element {
    rsx! {
        if !value.read().is_empty() {
            IconBtn { shape: O_CLOSE, label: t("search_clear"), size: 20, class: "mini-btn", onclick: move |_| value.set(String::new()) }
        }
    }
}

// Groups

pub fn group_label(text: String) -> Element {
    rsx! { h2 { class: "group-label", "{text}" } }
}

pub fn group_divider() -> Element {
    rsx! { div { class: "group-divider" } }
}

#[component]
pub fn GroupRow(
    #[props(default)] shape: Option<&'static str>,
    #[props(default)] brand: Option<Provider>,
    title: String,
    #[props(default)] subtitle: Option<String>,
    #[props(default)] onclick: Option<EventHandler<()>>,
    #[props(default)] checked: Option<bool>,
    #[props(default)] highlight: bool,
    children: Element,
) -> Element {
    let class = if highlight { "group-row hl" } else { "group-row" };
    let content = rsx! {
        if let Some(provider) = brand { {logo(Some(provider), 36)} }
        if let Some(shape) = shape {
            span { class: "disc", {icon(shape, 20)} }
        }
        span { class: "grow",
            div { class: "title-s", "{title}" }
            if let Some(text) = subtitle {
                div { class: "body-s c2", "{text}" }
            }
        }
        if let Some(on) = checked {
            span { class: if on { "switch on" } else { "switch" } }
        }
        {children}
    };
    match (onclick, checked) {
        (Some(run), Some(on)) => rsx! { button { class, role: "switch", "aria-checked": "{on}", onclick: move |_| run.call(()), {content} } },
        (Some(run), None) => rsx! { button { class, onclick: move |_| run.call(()), {content} } },
        (None, _) => rsx! { div { class, {content} } },
    }
}

pub fn value_text(text: String) -> Element {
    rsx! { span { class: "c2", "{text}" } }
}

// Carousels

#[component]
pub fn Carousel(title: String, #[props(default)] action: Option<(String, EventHandler<()>)>, #[props(default)] error: Option<String>, children: Element) -> Element {
    let mut strip = use_signal(|| None::<std::rc::Rc<MountedData>>);
    // Whether there is something before and after what shows; the arrows follow it.
    let mut room = use_signal(|| (false, false));
    let mut look = move |at: f64, width: f64, all: f64| {
        let now = (at > 1.0, at + width < all - 1.0);
        if *room.peek() != now {
            room.set(now);
        }
    };
    let measure = move || {
        spawn(async move {
            let Some(strip) = strip.peek().clone() else { return };
            let (Ok(at), Ok(area), Ok(all)) = (strip.get_scroll_offset().await, strip.get_client_rect().await, strip.get_scroll_size().await) else { return };
            look(at.x, area.width(), all.width);
        });
    };
    let turn = move |forward: f64| {
        spawn(async move {
            let Some(strip) = strip.peek().clone() else { return };
            let (Ok(at), Ok(area)) = (strip.get_scroll_offset().await, strip.get_client_rect().await) else { return };
            let to = (at.x + forward * area.width() * 0.8).max(0.0);
            let _ = strip.scroll(dioxus::html::geometry::PixelsVector2D::new(to, at.y), ScrollBehavior::Smooth).await;
        });
    };
    rsx! {
        // Measured again when pointed at: its covers may have changed since.
        section { class: "col g12", onmouseenter: move |_| measure(),
            Section { title, action,
                if room() != (false, false) {
                    div { class: "turns",
                        button { class: "arrow prev", disabled: !room().0, "aria-label": t("carousel_previous"), title: t("carousel_previous"), onclick: move |_| turn(-1.0), {icon(F_KEYBOARD_ARROW_RIGHT, 20)} }
                        button { class: "arrow", disabled: !room().1, "aria-label": t("carousel_next"), title: t("carousel_next"), onclick: move |_| turn(1.0), {icon(F_KEYBOARD_ARROW_RIGHT, 20)} }
                    }
                }
            }
            if let Some(error) = error {
                div { class: "px body-s err", "{error}" }
            }
            div { class: "carousel",
                onmounted: move |e| strip.set(Some(e.data())),
                onresize: move |_| measure(),
                onscroll: move |e| look(e.scroll_left(), e.client_width() as f64, e.scroll_width() as f64),
                {children}
            }
        }
    }
}

pub const LARGE_COVER: u32 = 172;
pub const SMALL_COVER: u32 = 148;

/// A cover that opens something. With `onplay`, pointing at it shows a button that plays.
#[component]
pub fn CoverCard(
    seed: String,
    title: String,
    subtitle: String,
    image: Option<String>,
    onclick: EventHandler<()>,
    #[props(default)] onplay: Option<EventHandler<()>>,
    /// What it holds plays now: the button pauses.
    #[props(default)] playing: bool,
    #[props(default = LARGE_COVER)] size: u32,
    #[props(default)] badge: Option<String>,
    #[props(default)] loading: bool,
    #[props(default)] round: bool,
) -> Element {
    let label = if playing { t("action_pause") } else { tf("play_named", &[&title]) };
    rsx! {
        div { class: "cover-card", role: "button", tabindex: "0", "aria-label": "{title}, {subtitle}", style: "width:{size + 24}px", onclick: move |_| onclick.call(()),
            div { class: "cover-box",
                Art { seed, label: title.clone(), url: image, size, radius: if round { size / 2 } else { 8 }, initials_on: !round }
                if let Some(badge) = badge { span { class: "badge", "{badge}" } }
                if loading {
                    span { class: "cover-scrim", {spinner(32)} }
                } else if let Some(play) = onplay {
                    IconBtn { shape: if playing { F_PAUSE } else { F_PLAY_ARROW }, label, size: 26, class: if playing { "card-play on" } else { "card-play" }, onclick: move |_| play.call(()) }
                }
            }
            span { class: if playing { "title-s line1 lime" } else { "title-s line1" }, style: "margin-top:8px", "{title}" }
            span { class: "body-s c2 line2", "{subtitle}" }
        }
    }
}

// Links to albums and artists

/// The name of a song, which opens its album. In a row, dragging and double clicks elsewhere
/// keep working, so it is not a button.
#[component]
pub fn AlbumLink(credits: Credits) -> Element {
    let title = credits.title.clone();
    rsx! {
        span { class: "link", role: "link", title: t("go_to_album"),
            onclick: move |e| {
                e.stop_propagation();
                credits.open_album();
            },
            ondoubleclick: move |e| e.stop_propagation(),
            "{title}"
        }
    }
}

/// The artists of a song, each opening their page.
#[component]
pub fn ArtistLinks(credits: Credits) -> Element {
    rsx! {
        for (i, name) in text::artists(&credits.artist).into_iter().enumerate() {
            if i > 0 { ", " }
            span { class: "link", role: "link", title: tf("go_to_artist", &[&name]),
                onclick: {
                    let (credits, name) = (credits.clone(), name.clone());
                    move |e: MouseEvent| {
                        e.stop_propagation();
                        credits.open_artist(&name);
                    }
                },
                ondoubleclick: move |e| e.stop_propagation(),
                "{name}"
            }
        }
    }
}

// Rows

/// What the columns of a playlist say about a song.
#[derive(Clone, PartialEq, Default)]
pub struct Columns {
    pub added_at: i64,
    pub released: Option<String>,
}

/// A line of any list: position or playing mark, cover, title and subtitle, and what follows.
#[component]
pub fn Row(
    title: String,
    subtitle: String,
    seed: String,
    #[props(default)] artwork: Option<String>,
    #[props(default)] index: Option<usize>,
    #[props(default)] playing: bool,
    #[props(default)] pinned: bool,
    /// Drawn in the cover's place.
    #[props(default)] art: Option<Element>,
    #[props(default)] onclick: Option<EventHandler<()>>,
    /// Plays what a click would open, with a button on its cover.
    #[props(default)] onplay: Option<EventHandler<()>>,
    #[props(default)] onmenu: Option<EventHandler<()>>,
    #[props(default)] drag: bool,
    /// What the user can move up and down in the library.
    #[props(default)] shelf: Option<ShelfId>,
    /// A playlist that can be dragged to a folder, and a folder that takes it.
    #[props(default)] playlist: Option<i64>,
    #[props(default)] folder: Option<i64>,
    #[props(default)] faded: bool,
    /// A song: plays with a double click, or with the button that shows when pointed at.
    /// Anything else opens with one click.
    #[props(default)] song: bool,
    /// What it opens is the page on screen.
    #[props(default)] open: bool,
    /// Makes links of the song's name and artists, drawn in place of the title and subtitle.
    #[props(default)] credits: Option<Credits>,
    /// False where the name would open the page it is on.
    #[props(default = true)] title_link: bool,
    #[props(default)] selected: bool,
    /// A click that picks the line, with the keys held.
    #[props(default)] onselect: Option<EventHandler<Modifiers>>,
    /// What follows the artists.
    #[props(default)] note: Option<String>,
    /// Album and dates in columns of their own, in lists that have them.
    #[props(default)] columns: Option<Columns>,
    /// One line, without a cover.
    #[props(default)] compact: bool,
    children: Element,
) -> Element {
    let run = move || {
        if let Some(run) = onclick {
            run.call(());
        }
    };
    // `playing` also marks what is paused, which the button resumes.
    let pause = playing && (onplay.is_none() || PLAYBACK.read().is_playing());
    let play = rsx! {
        if let Some(play) = onplay {
            IconBtn { shape: if pause { F_PAUSE } else { F_PLAY_ARROW }, label: if pause { t("action_pause") } else { tf("play_named", &[&title]) }, class: "row-play",
                onclick: move |_| play.call(()),
            }
        } else if song {
            IconBtn { shape: if playing { F_PAUSE } else { F_PLAY_ARROW }, label: if playing { t("action_pause") } else { tf("play_named", &[&title]) }, class: "row-play",
                onclick: move |_| if playing { app().player.toggle() } else { run() },
            }
        }
    };
    let album = credits.clone().filter(|c| c.album.is_some());
    rsx! {
        div {
            class: match (onclick.is_some(), song) {
                (true, true) if compact => "track item song compact",
                (true, true) => "track item song",
                (true, false) if open => "track item tap open",
                (true, false) => "track item tap",
                _ => "track item",
            },
            "data-selected": if selected { "1" },
            role: if onclick.is_some() { "button" },
            tabindex: if onclick.is_some() { "0" },
            "aria-label": if onclick.is_some() { "{title}, {subtitle}" },
            title: if !song { "{title}" },
            "data-drag": if drag { "1" },
            "data-shelf": shelf.map(|id| id.to_string()),
            "data-group": if shelf.is_some() { if pinned { "pinned" } else { "loose" } },
            "data-playlist": playlist,
            "data-folder": folder,
            style: if faded { "opacity:.55" } else { "opacity:1" },
            onclick: move |e| {
                if let Some(select) = onselect {
                    select.call(e.modifiers());
                } else if !song {
                    run();
                }
            },
            // With Ctrl or Shift the clicks are picking songs, not playing them.
            ondoubleclick: move |e| if song && !e.modifiers().intersects(Modifiers::CONTROL | Modifiers::SHIFT) { run() },
            oncontextmenu: move |_| {
                if let Some(run) = onmenu {
                    run.call(());
                }
            },
            if let Some(index) = index {
                span { class: "lead idx", span { class: "body-m", if playing { {playing_mark()} } else { "{index}" } } {play.clone()} }
            }
            if let Some(art) = art { span { class: "lead", {art} {play} } } else if !compact {
                span { class: if index.is_none() { "lead" },
                    Art { seed, label: title.clone(), url: artwork, size: 44, radius: 6 }
                    if index.is_none() { {play} }
                }
            }
            div { class: "grow",
                div { class: if playing { "title-s line1 lime" } else { "title-s line1" },
                    if let Some(credits) = credits.clone().filter(|_| title_link) { AlbumLink { credits } } else { "{title}" }
                }
                div { class: "row body-s c2 by",
                    if pinned { span { class: "pin", title: t("pinned"), {icon(F_PUSH_PIN, 14)} } }
                    span { class: "line1",
                        if let Some(credits) = credits {
                            ArtistLinks { credits }
                            if let Some(note) = note.filter(|n| !n.is_empty()) { " · {note}" }
                        } else { "{subtitle}" }
                    }
                }
            }
            if let Some(columns) = columns {
                div { class: "album body-m c2 line1",
                    if let Some(credits) = album {
                        span { class: "link", role: "link", title: credits.album.clone(),
                            onclick: {
                                let credits = credits.clone();
                                move |e: MouseEvent| {
                                    e.stop_propagation();
                                    credits.open_album();
                                }
                            },
                            ondoubleclick: move |e| e.stop_propagation(),
                            {credits.album.clone()}
                        }
                    }
                }
                div { class: "added body-m c2 line1", {text::day(columns.added_at)} }
                div { class: "released body-m c2 line1", {columns.released.as_deref().map(text::released)} }
            }
            div { class: "tail",
                if index.is_none() && playing { {playing_mark()} }
                {children}
            }
        }
    }
}

fn more_button(song: impl Fn() -> Song + 'static) -> Element {
    rsx! { IconBtn { shape: F_MORE_VERT, label: t("track_options"), size: 20, class: "icon-btn small", onclick: move |_| show(Overlay::Track(song())) } }
}

/// A song of the library.
#[component]
pub fn SavedRow(
    track: Track,
    #[props(default)] index: Option<usize>,
    #[props(default)] playing: bool,
    #[props(default)] missing: bool,
    #[props(default)] downloaded: bool,
    #[props(default)] drag: bool,
    /// Shows album and dates in columns, not the album beside the artist.
    #[props(default)] columns: Option<Columns>,
    #[props(default)] compact: bool,
    /// The playlist and position the song can be removed from.
    #[props(default)] remove: Option<(i64, usize)>,
    #[props(default)] onclick: Option<EventHandler<()>>,
    /// The list and line it is, where songs can be picked.
    #[props(default)] pick: Option<(String, Pick)>,
    #[props(default)] onselect: Option<EventHandler<Modifiers>>,
) -> Element {
    let selected = pick.as_ref().is_some_and(|(source, pick)| selection::is_picked(source, *pick));
    let note = if missing { Some(t("track_not_playable")) } else { track.album.clone().filter(|_| columns.is_none()) };
    let credits = Credits::from(&track);
    let song = {
        let (track, credits) = (track.clone(), credits.clone());
        move || Song {
            credits: credits.clone(),
            item: QueueItem::from(&track),
            playable: !missing,
            versions: true,
            remove,
        }
    };
    let menu = song.clone();
    rsx! {
        Row {
            title: track.title.clone(),
            subtitle: meta(&[Some(track.artist.clone()), note.clone()]),
            credits,
            note,
            seed: track.album.clone().unwrap_or_else(|| track.artist.clone()),
            artwork: track.artwork.clone(),
            index,
            playing,
            onclick,
            selected,
            onselect,
            // On one of several picked songs the menu is for all of them.
            onmenu: move |_| {
                if selected && selection::SELECTION.peek().picked.len() > 1 {
                    show(Overlay::Selection)
                } else {
                    selection::clear();
                    show(Overlay::Track(menu()))
                }
            },
            drag,
            faded: missing,
            song: true,
            columns,
            compact,
            if downloaded {
                span { class: "lime", role: "img", "aria-label": t("download_downloaded"), title: t("download_downloaded"), {icon(F_ARROW_CIRCLE_DOWN, 16)} }
            }
            SavedHeart { id: track.id, on: track.favorite }
            span { class: "time", if let Some(ms) = track.duration_ms { {duration(ms)} } }
            {more_button(song)}
        }
    }
}

#[component]
fn SavedHeart(id: i64, on: bool) -> Element {
    rsx! { Favorite { on, size: 18, class: if on { "icon-btn small" } else { "icon-btn small on-hover" }, onclick: move |_| super::state::change(app().library.set_favorite(id, !on)) } }
}

pub fn remote_seed(song: &RemoteSong) -> String {
    song.artists.first().unwrap_or(&song.title).clone()
}

pub fn remote_song(song: &RemoteSong, exact: bool) -> Song {
    Song {
        credits: Credits::from(song),
        item: app().radio.queue_item(song, exact),
        playable: true,
        versions: !exact,
        remove: None,
    }
}

/// A song of the online catalog.
#[component]
pub fn RemoteRow(
    song: RemoteSong,
    playing: bool,
    onclick: EventHandler<()>,
    #[props(default)] index: Option<usize>,
    #[props(default)] subtitle: Option<String>,
    /// False on an album's page, where every cover would be the same.
    #[props(default = true)] cover: bool,
    /// A version the user is choosing among: kept apart from the library's own song.
    #[props(default)] exact: bool,
    children: Element,
) -> Element {
    let (a, b) = (song.clone(), song.clone());
    rsx! {
        Row {
            title: song.title.clone(),
            credits: subtitle.is_none().then(|| Credits::from(&song)),
            title_link: cover,
            subtitle: subtitle.unwrap_or_else(|| song.artist_line()),
            seed: remote_seed(&song),
            artwork: song.thumbnail.clone(),
            index,
            playing,
            art: (!cover).then(|| rsx! {}),
            onclick,
            song: true,
            onmenu: move |_| show(Overlay::Track(remote_song(&a, exact))),
            {children}
            if let Some(ms) = song.duration_ms { span { class: "time", {duration(ms)} } }
            {more_button(move || remote_song(&b, exact))}
        }
    }
}

// Menus and dialogs

/// Puts the menu where the pointer (or the focused control) was, inside the window.
const PLACE_MENU: &str = "
    const menu = document.getElementById('menu');
    if (menu) {
        const at = window.lastPoint ?? { x: innerWidth / 2, y: innerHeight / 2 };
        const { width, height } = menu.getBoundingClientRect();
        menu.style.left = `${Math.max(8, Math.min(at.x, innerWidth - width - 8))}px`;
        menu.style.top = `${at.y + height > innerHeight - 8 ? Math.max(8, at.y - height) : at.y}px`;
        menu.style.opacity = 1;
        menu.focus();
    }";

/// Puts the open submenu beside its option, on the side with room, and the keyboard in its
/// search field. The height is fixed so the list does not jump as a search narrows it.
const PLACE_SUBMENU: &str = "
    const sub = document.getElementById('submenu');
    if (sub) {
        const from = sub.parentElement.getBoundingClientRect();
        const { width, height } = sub.getBoundingClientRect();
        const right = from.right + width <= innerWidth - 8;
        sub.style.left = `${right ? from.right : Math.max(8, from.left - width)}px`;
        sub.style.top = `${Math.max(8, Math.min(from.top - 4, innerHeight - height - 8))}px`;
        sub.style.height = `${height}px`;
        sub.style.opacity = 1;
        sub.querySelector('input')?.focus();
    }";

/// How long the pointer rests on an option before submenus open or close, so that crossing
/// other options on the way to a submenu does not close it.
const SUBMENU_DELAY: u64 = 180;

/// The submenu open in a menu, by its label, and the one the pointer asks for.
#[derive(Clone, Copy)]
struct Submenus {
    open: Signal<Option<String>>,
    wanted: Signal<Option<String>>,
}

impl Submenus {
    fn new() -> Self {
        Self { open: Signal::new(None), wanted: Signal::new(None) }
    }
    fn point_at(mut self, label: Option<String>) {
        self.wanted.set(label.clone());
        if *self.open.peek() == label {
            return;
        }
        spawn(async move {
            super::state::wait(SUBMENU_DELAY).await;
            if *self.wanted.peek() == label && *self.open.peek() != label {
                self.open.set(label);
            }
        });
    }
    fn show(mut self, label: String) {
        self.wanted.set(Some(label.clone()));
        self.open.set(Some(label));
    }
}

/// A menu that opens at the pointer. Its options are `MenuOption`s and `SubMenu`s.
#[component]
pub fn Menu(#[props(default)] wide: bool, children: Element) -> Element {
    use_context_provider(Submenus::new);
    rsx! {
        div { class: "menu-back", onclick: move |_| super::state::close(), oncontextmenu: move |_| super::state::close(),
            div { id: "menu", class: if wide { "menu wide" } else { "menu" }, role: "menu", tabindex: "-1",
                onclick: move |e| e.stop_propagation(),
                onmounted: move |_| { document::eval(PLACE_MENU); },
                {children}
            }
        }
    }
}

/// An option that opens more options beside it, when pointed at or clicked.
#[component]
pub fn SubMenu(label: String, shape: &'static str, children: Element) -> Element {
    let menu = use_context::<Submenus>();
    let open = menu.open.read().as_ref() == Some(&label);
    let (pointed, clicked) = (label.clone(), label.clone());
    rsx! {
        div { class: "submenu", onmouseenter: move |_| menu.point_at(Some(pointed.clone())),
            button { class: if open { "opt open" } else { "opt" }, role: "menuitem", "aria-haspopup": "menu", "aria-expanded": "{open}",
                onclick: move |_| menu.show(clicked.clone()),
                span { class: "c2", {icon(shape, 18)} }
                span { class: "grow", "{label}" }
                span { class: "c2", {icon(F_KEYBOARD_ARROW_RIGHT, 18)} }
            }
            if open { Flyout { label, {children} } }
        }
    }
}

#[component]
fn Flyout(label: String, children: Element) -> Element {
    // Its own options must not close it.
    use_context_provider(Submenus::new);
    rsx! {
        div { id: "submenu", class: "menu sub", role: "menu", "aria-label": "{label}", onmounted: move |_| { document::eval(PLACE_SUBMENU); }, {children} }
    }
}

pub fn menu_title(text: String) -> Element {
    rsx! { h2 { class: "menu-title", "{text}" } }
}

#[component]
pub fn MenuOption(
    label: String,
    onclick: EventHandler<()>,
    #[props(default)] shape: Option<&'static str>,
    #[props(default)] selected: bool,
    #[props(default)] danger: bool,
    #[props(default)] lime: bool,
) -> Element {
    let menu = use_context::<Submenus>();
    let tint = if danger { "err" } else if lime { "lime" } else { "c2" };
    rsx! {
        button { class: if danger { "opt err" } else { "opt" }, role: "menuitem", onmouseenter: move |_| menu.point_at(None), onclick: move |_| onclick.call(()),
            if let Some(shape) = shape { span { class: "{tint}", {icon(shape, 18)} } }
            span { class: "grow", "{label}" }
            if selected { span { class: "lime", {icon(O_CHECK, 18)} } }
        }
    }
}

/// A window over the app, closed by its cross, Esc or a click outside.
#[component]
pub fn Modal(title: String, #[props(default)] subtitle: Option<String>, children: Element) -> Element {
    rsx! {
        div { class: "scrim", onclick: move |_| super::state::close(),
            div { class: "dialog modal", role: "dialog", "aria-modal": "true", "aria-label": "{title}", onclick: move |e| e.stop_propagation(),
                div { class: "row g8", style: "align-items:flex-start",
                    div { class: "grow",
                        h2 { class: "headline-s", "{title}" }
                        if let Some(text) = subtitle { div { class: "c2 line1", "{text}" } }
                    }
                    IconBtn { shape: F_CLOSE, label: t("action_close"), size: 20, class: "icon-btn small", onclick: move |_| super::state::close() }
                }
                {children}
            }
        }
    }
}

#[component]
pub fn Dialog(title: String, #[props(default)] subtitle: Option<String>, actions: Element, children: Element) -> Element {
    rsx! {
        div { class: "scrim", onclick: move |_| super::state::close(),
            div { class: "dialog", role: "dialog", "aria-modal": "true", "aria-label": "{title}", onclick: move |e| e.stop_propagation(),
                div {
                    h2 { class: "headline-s", style: "overflow-wrap:anywhere", "{title}" }
                    if let Some(text) = subtitle { div { class: "c2 line1", "{text}" } }
                }
                {children}
                div { class: "actions", {actions} }
            }
        }
    }
}

#[component]
pub fn TextBtn(label: String, onclick: EventHandler<()>, #[props(default)] class: &'static str, #[props(default)] disabled: bool) -> Element {
    rsx! { button { class: "text-btn {class}", disabled, onclick: move |_| onclick.call(()), "{label}" } }
}

pub fn cancel_button() -> Element {
    rsx! { TextBtn { label: t("action_cancel"), onclick: move |_| super::state::close() } }
}

/// Asks for a name; `confirm` gets it trimmed and never empty.
#[component]
pub fn NameDialog(title: String, placeholder: String, action: String, #[props(default)] initial: String, confirm: EventHandler<String>, #[props(default)] allow_empty: bool) -> Element {
    let name = use_signal(move || initial);
    let empty = name.read().trim().is_empty() && !allow_empty;
    let run = move |()| {
        let text = name.peek().trim().to_string();
        if allow_empty || !text.is_empty() {
            confirm.call(text);
        }
    };
    rsx! {
        Dialog {
            title,
            actions: rsx! {
                {cancel_button()}
                TextBtn { label: action, disabled: empty, onclick: run }
            },
            TextField { value: name, placeholder, max: 80, focus: true, onenter: run }
        }
    }
}

#[component]
pub fn ConfirmDialog(title: String, text: String, action: String, confirm: EventHandler<()>) -> Element {
    rsx! {
        Dialog {
            title,
            actions: rsx! {
                {cancel_button()}
                TextBtn {
                    label: action,
                    class: "err",
                    onclick: move |_| {
                        super::state::close();
                        confirm.call(());
                    },
                }
            },
            div { class: "c2", "{text}" }
        }
    }
}

#[component]
pub fn ChoiceDialog(title: String, options: Vec<(String, String)>, selected: String, choose: EventHandler<String>) -> Element {
    rsx! {
        Dialog { title, actions: cancel_button(),
            div { class: "scroll", role: "radiogroup",
                for (id, label) in options {
                    button {
                        key: "{id}",
                        class: "pick",
                        role: "radio",
                        "aria-checked": "{id == selected}",
                        onclick: {
                            let id = id.clone();
                            move |_| {
                                super::state::close();
                                choose.call(id.clone());
                            }
                        },
                        span { class: if id == selected { "radio on" } else { "radio" } }
                        span { class: "body-l", "{label}" }
                    }
                }
            }
        }
    }
}

// Page headers

/// Top of a playlist, album or podcast: a large cover beside a large title, over its color.
#[component]
pub fn Hero(seed: String, title: String, eyebrow: String, artwork: Option<String>, #[props(default)] art: Option<Element>, children: Element) -> Element {
    let tint = use_tint(artwork.clone());
    rsx! {
        div { class: "hero", style: "--tint:{tint}",
            if let Some(art) = art { {art} } else {
                Art { seed, label: title.clone(), url: artwork, size: 208, radius: 8, initials_on: true }
            }
            div { class: "hero-text",
                div { class: "label-l", "{eyebrow}" }
                h1 { class: if title.chars().count() > 26 { "hero-title long" } else { "hero-title" }, "{title}" }
                {children}
            }
        }
    }
}

/// The round button that plays or pauses what the page holds.
#[component]
pub fn PlayFab(playing: bool, onclick: EventHandler<()>, #[props(default)] disabled: bool) -> Element {
    let label = t(if playing { "action_pause" } else { "action_play" });
    rsx! {
        button { class: "play-fab", disabled, "aria-label": "{label}", title: "{label}", onclick: move |_| onclick.call(()),
            {icon(if playing { F_PAUSE } else { F_PLAY_ARROW }, 30)}
        }
    }
}

/// The names of the columns of a list of songs, which stay in sight as it scrolls.
pub fn columns() -> Element {
    rsx! {
        div { class: "columns", "aria-hidden": "true",
            span { class: "idx", "#" }
            span { class: "grow", {t("column_title")} }
            span { class: "clock", {icon(O_SCHEDULE, 16)} }
        }
    }
}

/// A page of the online catalog that did not load.
#[component]
pub fn FailedPage(title: String, text: String, retry: Callback<()>) -> Element {
    rsx! {
        Empty { shape: O_CLOUD_OFF, title, message: text, action: (t("action_retry"), EventHandler::new(move |()| retry.call(()))) }
    }
}

pub fn loading_page(title: &str) -> Element {
    rsx! {
        {message(tf("loading_named", &[&title]))}
    }
}
