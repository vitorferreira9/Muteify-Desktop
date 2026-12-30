// Muteify for Windows: the Android app's library, playlists and player, in a window of its own.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod app;
mod core;
mod data;
mod instance;
mod jam;
mod model;
mod overlay;
mod player;
mod server;
mod shortcuts;
mod startup;
mod tray;
mod ui;
mod voice;

use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::tao::platform::windows::WindowBuilderExtWindows;
use dioxus::desktop::tao::window::Theme;
use dioxus::desktop::{icon_from_memory, Config, LogicalSize, WindowBuilder};
use dioxus::prelude::*;

use crate::core::{data_dir, info::NAME};

/// The size the window opens with the first time.
const FIRST_SIZE: (f64, f64) = (1280.0, 800.0);
/// The smallest one in which library, page and player still fit.
const MIN_SIZE: (f64, f64) = (800.0, 600.0);

fn start_log() {
    use simplelog::{CombinedLogger, ConfigBuilder, LevelFilter, SharedLogger, SimpleLogger, WriteLogger};
    // Libraries only get to say what went wrong.
    let config = ConfigBuilder::new().build();
    let mut loggers: Vec<Box<dyn SharedLogger>> = Vec::new();
    let _ = std::fs::create_dir_all(data_dir());
    if let Ok(file) = std::fs::File::create(data_dir().join("muteify.log")) {
        loggers.push(WriteLogger::new(LevelFilter::Warn, config.clone(), file));
    }
    if cfg!(debug_assertions) {
        loggers.push(SimpleLogger::new(LevelFilter::Warn, config));
    }
    let _ = CombinedLogger::init(loggers);
    std::panic::set_hook(Box::new(|panic| log::error!("{panic}\n{}", std::backtrace::Backtrace::force_capture())));
}

const WEBVIEW2_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/consumer/";

/// Windows 11 always has WebView2, which draws the window; an old Windows 10 may not.
fn has_webview2() -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
    let mut version = windows::core::PWSTR::null();
    let found = unsafe { GetAvailableCoreWebView2BrowserVersionString(windows::core::PCWSTR::null(), &mut version) }.is_ok() && !version.is_null();
    if found {
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(version.0 as _)) };
    }
    found
}

/// What the app's windows have in common. They share one browser, which refuses a window whose
/// folder or arguments differ.
pub fn web_config() -> Config {
    Config::new()
        .with_menu(None)
        .with_data_directory(data_dir().join("webview"))
        .with_disable_drag_drop_handler(true)
        // Songs start by themselves, one after the other. `--process-per-site` lets the main window
        // and the game overlay share one renderer, as they show the same app: about 20 MB less.
        .with_windows_browser_args("--autoplay-policy=no-user-gesture-required --process-per-site --enable-features=msEdgeFluentOverlayScrollbar --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection")
}

fn main() {
    let link = std::env::args().nth(1).filter(|arg| !arg.starts_with('-'));
    let Some(links) = instance::claim(link.clone()) else { return };
    start_log();
    if let Err(e) = app::build(links, link) {
        log::error!("could not start: {e:#}");
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(NAME).set_description(format!("{e:#}")).show();
        return;
    }
    if !has_webview2() {
        let text = core::strings::t("webview2_missing");
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Warning).set_title(NAME).set_description(text).show();
        let _ = open::that(WEBVIEW2_PAGE);
        return;
    }
    let prefs = app::app().prefs.get();
    let (width, height) = prefs.window.unwrap_or(FIRST_SIZE);
    let window = WindowBuilder::new()
        .with_title(NAME)
        .with_theme(Some(Theme::Dark))
        // The app draws its own window buttons; Windows keeps the shadow and the resizing edges.
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_inner_size(LogicalSize::new(width.max(MIN_SIZE.0), height.max(MIN_SIZE.1)))
        .with_maximized(prefs.maximized)
        // Dioxus does with every window, once it loads, what this one says. The overlay for games
        // has to stay hidden, so this one shows itself, in `ui::Root`.
        .with_visible(false)
        .with_min_inner_size(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1));
    let mut config = web_config()
        .with_window(window)
        .with_background_color((0, 0, 0, 255))
        .with_custom_event_handler(|event, _| {
            if matches!(event, Event::WindowEvent { event: WindowEvent::CloseRequested, .. } | Event::LoopDestroyed) {
                ui::leave();
            }
        });
    if let Ok(icon) = icon_from_memory(include_bytes!("../assets/logo.png")) {
        config = config.with_icon(icon);
    }
    LaunchBuilder::new().with_cfg(config).launch(ui::Root);
}
