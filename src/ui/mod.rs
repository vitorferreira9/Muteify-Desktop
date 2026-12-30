//! The window: top bar, library, page, side panel and player bar, and the bridges
//! between the web view and the rest of the app.

mod assistant;
mod catalog;
mod game;
mod home;
mod icons;
mod importer;
mod jam;
mod kit;
mod library;
mod overlays;
mod player;
mod playlist;
mod search;
mod selection;
mod shortcuts;
mod settings;
mod state;
mod voice;

use dioxus::desktop::tao::event::{Event as TaoEvent, WindowEvent};
use dioxus::desktop::tao::platform::windows::WindowExtWindows;
use dioxus::desktop::tao::window::ResizeDirection;
use dioxus::desktop::{use_wry_event_handler, window, LogicalSize};
use dioxus::prelude::*;
use serde::Deserialize;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use icons::*;
use kit::*;
use state::*;

use crate::app::app;
use crate::core::strings::{self, t, tf};
use crate::core::info::{NAME, VERSION};
use crate::core::rt;
use crate::data::updater::UpdateState;
use crate::data::{explore, share, youtube};
use crate::jam::wire;
use crate::model::ShelfId;
use crate::player::controller::Event as PlayerEvent;
use crate::player::media::Media;
use crate::player::outputs;
use crate::player::queue::Status;
use crate::player::taskbar::{Press, Shown, Taskbar};
use crate::startup;
use crate::tray::{self, Action};

const STYLE: &str = include_str!("../../assets/style.css");
const GESTURES: &str = include_str!("../../assets/app.js");
const WINDOW: &str = include_str!("../../assets/window.js");
const PLAYER: &str = include_str!("../../assets/player.js");
const YOUTUBE: &str = include_str!("../../assets/youtube.js");

/// Window size in logical pixels, to open with the same one next time.
static SIZE: Mutex<Option<(f64, f64)>> = Mutex::new(None);
static MAXIMIZED: AtomicBool = AtomicBool::new(false);

/// Runs as the app closes: everything worth keeping is written, and a downloaded update installs.
///
/// Ends the process itself: the event loop only stops once it is idle, and when it misses a
/// repaint it never is, which left a dead window on the screen.
pub fn leave() -> ! {
    let size = *SIZE.lock().unwrap();
    app().prefs.edit(|p| {
        p.window = size.or(p.window);
        p.maximized = MAXIMIZED.load(Ordering::Relaxed);
    });
    app().player.save();
    app().jam.close();
    tray::remove();
    app().updater.install_on_exit();
    std::process::exit(0)
}

/// Closing the window leaves the app in the tray, with the music. Before the first start is
/// over, or without a tray icon, it ends the app.
fn close_window() {
    if app().prefs.get().onboarding_done && tray::announce() {
        window().window.set_visible(false);
    } else {
        leave();
    }
}

fn bring_to_front() {
    let window = window();
    window.window.set_visible(true);
    window.window.set_minimized(false);
    window.set_focus();
}

/// Installs the downloaded update; the installer opens the app again.
pub fn install_update() {
    if app().updater.install(true) {
        leave();
    }
}

fn font_face() -> String {
    format!(r#"@font-face {{ font-family: "Plus Jakarta Sans"; src: url("{}/font.ttf"); font-weight: 200 800; }}"#, app().server)
}

#[component]
pub fn Root() -> Element {
    use_publish(|| app().player.watch(), &PLAYBACK);
    use_publish(|| app().player.progress(), &PROGRESS);
    use_publish(|| app().player.modes(), &MODES);
    use_publish(|| app().prefs.watch(), &PREFS);
    use_publish(|| app().updater.watch(), &UPDATE);
    use_publish(|| app().sync.watch(), &SYNC);
    use_publish(|| app().jam.watch(), &JAM);
    use_publish(|| app().assistant.watch(), &CHAT);
    use_publish(|| app().matching.active(), &MATCHING);
    use_publish(|| app().db.watch(), &REVISION);
    use_future(|| async {
        let mut progress = app().downloads.progress();
        while progress.changed().await.is_ok() {
            *DOWNLOADING.write() += 1;
            // Bytes arrive far more often than the bars need to move.
            wait(250).await;
        }
    });
    use_future(|| async {
        loop {
            let found = rt::run(async { tokio::task::spawn_blocking(outputs::list).await.unwrap_or_default() }).await;
            if *OUTPUTS.peek() != found {
                *OUTPUTS.write() = found;
            }
            wait(3_000).await;
        }
    });
    use_hook(|| {
        if let Err(e) = identify_to_youtube() {
            log::warn!("YouTube may refuse songs: {e}");
        }
        if let Err(e) = refine_youtube_volume() {
            log::warn!("low volumes of YouTube songs are less fine: {e}");
        }
    });
    // Runs after the first drawing, so the window opens with something in it.
    use_effect(|| {
        if !(startup::by_windows() && app().prefs.get().start_minimized) {
            window().window.set_visible(true);
        }
    });
    use_memory_level();
    use_player();
    use_media_keys();
    use_taskbar();
    use_tray();
    game::use_overlay();
    shortcuts::use_shortcuts();
    let maximized = use_window_size();
    let ready = use_memo(|| PREFS.read().onboarding_done);
    let language = use_memo(|| PREFS.read().language.clone());
    use_effect(move || {
        language();
        name_countries();
    });
    rsx! {
        style { {font_face()} }
        style { "{STYLE}" }
        div { class: "player-host", "aria-hidden": "true" }
        WindowControls { maximized: maximized() }
        // Another language draws every screen again.
        for tag in [language()] {
            Fragment { key: "{tag}",
                if ready() { Shell {} } else { Onboarding {} }
            }
        }
    }
}

// Bridges

/// Sends the player's commands to the page that makes sound, and its events back.
fn use_player() {
    use_future(|| async {
        let Some(mut commands) = app().commands.lock().unwrap().take() else { return };
        let mut bridge = document::eval(PLAYER);
        let _ = bridge.send(&app().server);
        app().player.set_volume(app().prefs.get().volume_level);
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => { let _ = bridge.send(command); }
                    None => return,
                },
                event = bridge.recv::<PlayerEvent>() => match event {
                    Ok(event) => app().player.on_event(event),
                    Err(e) => log::warn!("unreadable player event: {e}"),
                },
            }
        }
    });
}

/// YouTube asks desktop apps that embed its player to say who they are in the `Referer` header
/// (Required Minimum Functionality, "API Client Identity"); without it most songs are refused.
fn identify_to_youtube() -> windows::core::Result<()> {
    use dioxus::desktop::wry::WebViewExtWindows;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::WebResourceRequestedEventHandler;
    use windows::core::{w, Interface, HSTRING};
    let filter = w!("https://www.youtube.com/embed/*");
    let referer = HSTRING::from(crate::core::info::APP_ID_URL);
    unsafe {
        let view = window().webview.controller().CoreWebView2()?;
        // The player is a frame inside a frame, which only the newer filter reaches.
        view.cast::<ICoreWebView2_22>()?.AddWebResourceRequestedFilterWithRequestSourceKinds(
            filter,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        )?;
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let request = args.Request()?;
            let mut uri = windows::core::PWSTR::null();
            request.Uri(&mut uri)?;
            let embed = uri.to_string().is_ok_and(|u| u.starts_with("https://www.youtube.com/embed/"));
            windows::Win32::System::Com::CoTaskMemFree(Some(uri.0 as *const c_void));
            if embed {
                request.Headers()?.SetHeader(w!("Referer"), &referer)?;
            }
            Ok(())
        }));
        let mut token = 0;
        view.add_WebResourceRequested(&handler, &mut token)
    }
}

/// Puts `youtube.js` in the frame of YouTube's player, for volumes lower than it has.
fn refine_youtube_volume() -> windows::core::Result<()> {
    use dioxus::desktop::wry::WebViewExtWindows;
    use webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler;
    let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|result, _| result));
    unsafe { window().webview.controller().CoreWebView2()?.AddScriptToExecuteOnDocumentCreated(&windows::core::HSTRING::from(YOUTUBE), &done) }
}

/// Asks WebView2 to use less memory while nobody sees the page; the music keeps playing.
pub fn set_memory_low(low: bool) {
    use dioxus::desktop::wry::WebViewExtWindows;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    let level = if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
    let set = unsafe { window().webview.controller().CoreWebView2().and_then(|v| v.cast::<ICoreWebView2_19>()).and_then(|v| v.SetMemoryUsageTargetLevel(level)) };
    if let Err(e) = set {
        log::warn!("could not change the memory level: {e}");
    }
}

/// Low memory while the window is hidden in the tray or minimized. Windows says neither with an
/// event the app always gets, so it looks every second.
fn use_memory_level() {
    use_future(|| async {
        let mut low = false;
        loop {
            wait(1_000).await;
            let window = window();
            let hidden = !window.window.is_visible() || window.window.is_minimized();
            if hidden != low {
                low = hidden;
                set_memory_low(low);
            }
        }
    });
}

fn use_media_keys() {
    let mut media = use_hook(|| CopyValue::new(Media::new(window().window.hwnd() as *mut c_void, app().player.clone())));
    use_effect(move || {
        if let Some(media) = media.write().as_mut() {
            media.show(&PLAYBACK.read(), PROGRESS());
        }
    });
}

/// Keeps the buttons of the window's thumbnail, in the taskbar, in line with the player.
fn use_taskbar() {
    let liked = player::use_playing_liked();
    let shown = use_memo(move || {
        let state = PLAYBACK.read();
        let song = state.current();
        Shown {
            song: song.is_some(),
            can_save: song.is_some_and(|s| !s.episode),
            saved: liked(),
            playing: !matches!(state.status, Status::Paused | Status::Idle),
            has_next: state.has_next(),
        }
    });
    let mut taskbar = use_hook(|| CopyValue::new(None::<Taskbar>));
    use_future(move || async move {
        let Some((attached, mut presses)) = Taskbar::new(window().window.hwnd() as *mut c_void) else { return };
        taskbar.set(Some(attached));
        if let Some(taskbar) = taskbar.write().as_mut() {
            taskbar.show(shown());
        }
        while let Some(press) = presses.recv().await {
            match press {
                Press::Save => player::like_playing(!liked()),
                Press::Previous => app().player.previous(true),
                Press::Toggle => app().player.toggle(),
                Press::Next => app().player.next(),
                Press::Created => {
                    if let Some(taskbar) = taskbar.write().as_mut() {
                        taskbar.add(shown());
                    }
                }
            }
        }
    });
    use_effect(move || {
        // The names of the buttons follow the language.
        let _ = PREFS.read();
        let shown = shown();
        if let Some(taskbar) = taskbar.write().as_mut() {
            taskbar.show(shown);
        }
    });
}

fn use_tray() {
    use_future(|| async {
        let Some(mut actions) = tray::attach(window().window.hwnd() as *mut c_void) else { return };
        while let Some(action) = actions.recv().await {
            match action {
                Action::Open => bring_to_front(),
                Action::Toggle => app().player.toggle(),
                Action::Next => app().player.next(),
                Action::Close => close_window(),
                Action::Quit => leave(),
            }
        }
    });
}

/// Follows the window's size; returns whether it is maximized.
fn use_window_size() -> Signal<bool> {
    let window = window();
    let mut maximized = use_signal(|| window.window.is_maximized());
    use_hook(|| MAXIMIZED.store(window.window.is_maximized(), Ordering::Relaxed));
    use_wry_event_handler(move |event, _| {
        if let TaoEvent::WindowEvent { event: WindowEvent::Resized(size), .. } = event {
            if size.width > 0 && !window.window.is_minimized() {
                let now = window.window.is_maximized();
                MAXIMIZED.store(now, Ordering::Relaxed);
                if *maximized.peek() != now {
                    maximized.set(now);
                }
            }
            if !window.window.is_maximized() && !window.window.is_minimized() && size.width > 0 {
                let size: LogicalSize<f64> = size.to_logical(window.window.scale_factor());
                *SIZE.lock().unwrap() = Some((size.width, size.height));
            }
        }
    });
    maximized
}

/// Close, minimize and maximize, on the left as on a Mac, and what moves the window. They stay
/// above dialogs, so the window can always be closed.
#[component]
fn WindowControls(maximized: bool) -> Element {
    use_future(|| async {
        let mut moves = document::eval(WINDOW);
        while let Ok(action) = moves.recv::<String>().await {
            match action.as_str() {
                "drag" => window().drag(),
                _ => window().toggle_maximized(),
            }
        }
    });
    let zoom = t(if maximized { "window_restore" } else { "window_maximize" });
    rsx! {
        // Windows resizes from the other edges by itself; the web view covers this one.
        if !maximized {
            div { class: "window-edge", onmousedown: move |_| { let _ = window().window.drag_resize_window(ResizeDirection::North); } }
        }
        div { class: "lights",
            button { class: "light red", "aria-label": t("action_close"), title: t("action_close"), onclick: move |_| close_window(),
                svg { view_box: "0 0 12 12", path { d: "m3.7 3.7 4.6 4.6m0-4.6-4.6 4.6" } }
            }
            button { class: "light yellow", "aria-label": t("window_minimize"), title: t("window_minimize"), onclick: move |_| window().window.set_minimized(true),
                svg { view_box: "0 0 12 12", path { d: "M2.8 6h6.4" } }
            }
            button { class: "light green", "aria-label": "{zoom}", title: "{zoom}", onclick: move |_| window().toggle_maximized(),
                svg { view_box: "0 0 12 12",
                    path { class: "solid", d: if maximized { "M5.6 2.4v3.2H2.4zM6.4 9.6V6.4h3.2z" } else { "M3.2 4.6v4.2h4.2zM4.6 3.2h4.2v4.2z" } }
                }
            }
        }
    }
}

/// Country names come from the web view, which knows them in every language.
fn name_countries() {
    spawn(async move {
        let codes = serde_json::to_string(&explore::COUNTRIES[..]).unwrap_or_default();
        let language = strings::code();
        let js = format!(
            "const names = new Intl.DisplayNames(['{language}'], {{ type: 'region' }});
             return {codes}.map((c) => [c, names.of(c)]).sort((a, b) => a[1].localeCompare(b[1], '{language}'));"
        );
        let mut names = document::eval(&js).join::<Vec<(String, String)>>().await;
        // An answer is lost when the window is busy as it comes, as while the overlay is made.
        for _ in 0..3 {
            if names.is_ok() {
                break;
            }
            names = document::eval(&js).join().await;
        }
        match names {
            Ok(names) => *COUNTRIES.write() = std::iter::once((youtube::GLOBAL_CHARTS.to_string(), t("region_global"))).chain(names).collect(),
            Err(e) => log::warn!("no country names: {e}"),
        }
    });
}

/// What `assets/app.js` reports.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Gesture {
    Back,
    Forward,
    Search,
    Toggle,
    /// The Delete key: takes the picked songs out of their list.
    Delete,
    Undo,
    Next,
    Previous,
    /// A shortcut of the player, by [`crate::shortcuts::Action::id`].
    Shortcut { id: String },
    Focus,
    Move { list: String, from: usize, to: usize },
    /// A playlist or folder dropped before or after another one of the library.
    Arrange { item: String, target: String, after: bool },
    /// A playlist dropped on a folder, or out of it.
    File { playlist: i64, folder: Option<i64> },
    /// The width given to the library or the side panel; None goes back to the default.
    Resize { side: String, width: Option<f64> },
    /// The library made so narrow that only its covers fit.
    Collapse,
}

fn on_gesture(gesture: Gesture, mut offer: Signal<Option<importer::Offer>>) {
    match gesture {
        Gesture::Back => go_back(),
        Gesture::Forward => go_forward(),
        Gesture::Search => {
            close();
            search::focus();
        }
        Gesture::Toggle => app().player.toggle(),
        Gesture::Delete => selection::remove(),
        Gesture::Undo => undo(),
        Gesture::Next => app().player.next(),
        Gesture::Previous => app().player.previous(true),
        Gesture::Shortcut { id } => {
            if let Some(action) = crate::shortcuts::Action::from_id(&id) {
                shortcuts::perform(action);
            }
        }
        Gesture::Focus => {
            app().updater.check_if_due();
            if let Some(found) = importer::offer() {
                offer.set(Some(found));
            }
        }
        Gesture::Arrange { item, target, after } => {
            if let (Some(item), Some(target)) = (ShelfId::parse(&item), ShelfId::parse(&target)) {
                change(app().library.arrange(item, target, after));
            }
        }
        Gesture::File { playlist, folder } => change(app().library.move_to_folder(playlist, folder)),
        Gesture::Resize { side, width } => app().prefs.edit(|p| {
            if side == "library" {
                p.library_width = width;
                p.library_collapsed = false;
            } else {
                p.panel_width = width;
            }
        }),
        Gesture::Collapse => app().prefs.edit(|p| p.library_collapsed = true),
        Gesture::Move { list, from, to } => {
            if list == "queue" {
                let first = PLAYBACK.peek().index + 1;
                app().player.move_in_queue(first + from, first + to);
            } else if let Some(id) = list.strip_prefix("playlist:").and_then(|id| id.parse().ok()) {
                change(app().library.move_in_playlist(id, from, to));
            }
        }
    }
}

/// Opens what a `muteify://` link names. An empty one only brings the app to the front.
fn follow(link: &str) {
    let link = link.trim();
    if share::find_code(link).is_some() || wire::find_invite(link).is_some() {
        return importer::receive(link.to_string());
    }
    let Some(target) = link.strip_prefix("muteify://open/") else {
        if let Some(found) = importer::link_in(link) {
            importer::receive(found);
        }
        return;
    };
    close();
    match target.trim_end_matches('/') {
        "search" => search::focus(),
        "import" => open(Route::Root(Tab::Import)),
        "liked" => open(Route::Liked),
        other => {
            if let Some(id) = other.strip_prefix("playlist/").and_then(|id| id.parse().ok()) {
                open(Route::Playlist(id));
            }
        }
    }
}

// The app past its first start

#[component]
fn Shell() -> Element {
    let offer = use_signal(|| None::<importer::Offer>);
    use_future(move || async move {
        app().updater.check_if_due();
        let mut gestures = document::eval(GESTURES);
        loop {
            match gestures.recv::<Gesture>().await {
                Ok(gesture) => on_gesture(gesture, offer),
                Err(e) => {
                    log::warn!("gestures stopped: {e}");
                    return;
                }
            }
        }
    });
    use_future(|| async {
        let Some(mut links) = app().links.lock().unwrap().take() else { return };
        while let Some(link) = links.recv().await {
            bring_to_front();
            follow(&link);
        }
    });
    // Picked songs are let go on leaving their page.
    use_effect(|| {
        NAV.read();
        selection::clear();
    });
    player::use_lyrics();
    jam::use_notices();
    let nav = NAV.read();
    let top = nav.top();
    let playing = PLAYBACK.read().current().is_some();
    // The assistant is there with nothing playing too.
    let panel = PANEL().filter(|p| playing || *p == Panel::Assistant);
    let prefs = PREFS.read();
    let collapsed = prefs.library_collapsed;
    // Written even when there is none: a style left out stays on the element.
    let width = |name: &str, width: Option<f64>| format!("--{name}-w:{};", width.map_or("initial".into(), |w| format!("{w}px")));
    let widths = width("library", prefs.library_width) + &width("panel", prefs.panel_width);
    rsx! {
        div { class: "app",
            TopBar {}
            div { class: if collapsed { "body mini-lib" } else { "body" }, style: "{widths}",
                library::Sidebar { collapsed }
                div { class: "grip", "data-grip": "library", title: t("resize_hint") }
                main { class: "main",
                    for (id, route) in nav.pages() {
                        div { key: "{id}", class: if id == top { "screen" } else { "screen hidden" },
                            div { class: "page", Page { route } }
                        }
                    }
                }
                if let Some(id) = ADDING() {
                    playlist::AddPanel { key: "{id}", id }
                    div { class: "grip", "data-grip": "panel", title: t("resize_hint") }
                } else if let Some(panel) = panel {
                    if panel == Panel::Assistant {
                        assistant::AssistantPanel {}
                    } else {
                        player::SidePanel { panel }
                    }
                    div { class: "grip", "data-grip": "panel", title: t("resize_hint") }
                }
            }
            player::PlayerBar {}
            importer::CopiedPrompt { offer }
            overlays::Overlays {}
            UpdateDialog {}
            if let Some((id, text, _)) = UNDO() {
                div { key: "undo{id}", class: "toast", role: "status",
                    "{text}"
                    button { class: "undo", onclick: move |_| undo(), {t("action_undo")} }
                }
            } else if let Some((id, text)) = TOAST() {
                div { key: "{id}", class: "toast", role: "status", "{text}" }
            }
        }
    }
}

#[component]
fn Page(route: Route) -> Element {
    match route {
        Route::Root(Tab::Home) => rsx! { home::Home {} },
        Route::Root(Tab::Search) => rsx! { search::Search {} },
        Route::Root(Tab::Import) => rsx! { importer::Import {} },
        Route::Root(Tab::Settings) => rsx! { settings::Settings {} },
        Route::Liked => rsx! { library::Liked {} },
        Route::Lyrics => rsx! { player::LyricsPage {} },
        Route::Playlist(id) => rsx! { playlist::Playlist { id } },
        Route::Album { id, title } => rsx! { library::Album { id, title } },
        Route::RemoteArtist { id, name } => rsx! { catalog::RemoteArtist { id, name } },
        Route::RemoteAlbum { id, title } => rsx! { catalog::RemoteAlbum { id, title } },
        Route::FindAlbum { title, artist, album } => rsx! { catalog::FindAlbum { title, artist, album } },
        Route::FindArtist { name, title } => rsx! { catalog::FindArtist { name, title } },
        Route::Podcast { id, title } => rsx! { catalog::Podcast { id, title } },
    }
}

#[component]
fn TopBar() -> Element {
    let nav = NAV.read();
    let on = |tab: Tab| *nav.current() == Route::Root(tab);
    let name = PREFS.read().display_name.clone();
    rsx! {
        header { class: "top", "data-window-bar": "",
            div { class: "row g4 side-l",
                IconBtn { shape: O_KEYBOARD_ARROW_LEFT, label: t("action_back"), class: "top-btn", disabled: !nav.can_back(), onclick: move |_| NAV.write().back() }
                IconBtn { shape: O_KEYBOARD_ARROW_RIGHT, label: t("action_forward"), class: "top-btn", disabled: !nav.can_forward(), onclick: move |_| NAV.write().forward() }
            }
            div { class: "row g8 mid",
                IconBtn { shape: if on(Tab::Home) { F_HOME } else { O_HOME }, label: t("nav_home"), class: "top-btn home", onclick: move |_| open(Route::Root(Tab::Home)) }
                search::SearchField {}
            }
            div { class: "row g8 side-r",
                button { class: if PANEL() == Some(Panel::Assistant) { "top-pill ai on" } else { "top-pill ai" }, title: t("ai_title"), "aria-label": t("ai_title"),
                    onclick: move |_| toggle_panel(Panel::Assistant),
                    {icon(F_AUTO_AWESOME, 18)}
                    span { {t("ai_title")} }
                }
                div { class: "top-news", "data-new": (PREFS.read().news_seen != VERSION).then_some("1"),
                    IconBtn { shape: O_ARTICLE, label: t("news_title"), size: 22, class: "top-btn", onclick: move |_| show(Overlay::News) }
                }
                button { class: if on(Tab::Import) { "top-pill on" } else { "top-pill" }, title: t("nav_import"), onclick: move |_| open(Route::Root(Tab::Import)),
                    {icon(O_LIBRARY_ADD, 18)}
                    span { {t("nav_import")} }
                }
                button { class: "top-me", "aria-label": t("nav_settings"), title: t("nav_settings"), onclick: move |_| open(Route::Root(Tab::Settings)),
                    Avatar { name, size: 32 }
                }
            }
        }
    }
}

const MAX_NOTES: usize = 8;

/// Offers a downloaded update; "later" keeps it away until the next start.
#[component]
fn UpdateDialog() -> Element {
    let mut later = use_signal(|| None::<String>);
    let UpdateState::Ready(release) = UPDATE() else { return rsx! {} };
    if later.read().as_ref() == Some(&release.version) {
        return rsx! {};
    }
    let version = release.version.clone();
    rsx! {
        div { class: "scrim mid",
            div { class: "dialog", role: "dialog", "aria-modal": "true",
                h2 { class: "headline-s", {tf("update_new_version", &[&release.version])} }
                div { class: "scroll", style: "max-height:280px",
                    div { class: "c2", {t("update_ready_message")} }
                    for note in release.notes.iter().take(MAX_NOTES) { div { key: "{note}", "• {note}" } }
                }
                div { class: "actions",
                    TextBtn { label: t("update_later"), class: "c2", onclick: move |_| later.set(Some(version.clone())) }
                    TextBtn { label: t("update_action"), onclick: move |_| install_update() }
                }
            }
        }
    }
}

// First start

#[component]
fn Onboarding() -> Element {
    let name = use_signal(String::new);
    let start = move |()| {
        let name = name.peek().trim().to_string();
        app().prefs.edit(|p| {
            p.display_name = name;
            p.onboarding_done = true;
        });
    };
    rsx! {
        div { class: "onboarding", "data-window-bar": "",
            div { class: "col g24", style: "width:100%;max-width:420px;margin:0 auto",
                div { class: "row g12",
                    {logo(None, 48)}
                    div {
                        div { class: "title-l bold lime", "{NAME}" }
                        div { class: "body-s c2", {t("onboarding_footer")} }
                    }
                }
                div { class: "col g16",
                    h1 { class: "display-s", style: "font-size:44px;line-height:50px;white-space:pre-line", {t("onboarding_headline_start")} em { {t("onboarding_headline_end")} } }
                    div { class: "body-l c2", {t("onboarding_tagline")} }
                    div { style: "width:32px;height:3px;border-radius:2px;background:var(--lime)" }
                }
                TextField { value: name, placeholder: t("onboarding_name_hint"), shape: F_PERSON, max: 40, focus: true, onenter: start }
                Pill { label: t("onboarding_start"), class: "full", onclick: start }
            }
        }
    }
}
