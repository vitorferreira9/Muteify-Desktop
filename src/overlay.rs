//! The overlay for games, as far as Windows is concerned: a window over the whole monitor, hidden
//! until its shortcut is pressed. It never touches the game's process, so anti-cheat programs
//! have nothing to object to. What it shows is in `ui/game.rs`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::LazyLock;
use tokio::sync::watch;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SHQueryUserNotificationState, SetWindowSubclass, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::core::strings::t;
use crate::player::taskbar::opens_menu;

/// Easy to reach from a game, and not a default of Discord, Steam, NVIDIA or Xbox.
pub const DEFAULT_SHORTCUT: &str = "Alt+KeyM";
const SUBCLASS: usize = 2;

/// The overlay's window; 0 while there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
/// The window in use when the overlay opened: the game.
static GAME: AtomicIsize = AtomicIsize::new(0);
static SHOWN: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));

fn handle(value: &AtomicIsize) -> Option<HWND> {
    Some(value.load(Relaxed)).filter(|w| *w != 0).map(|w| HWND(w as *mut c_void))
}

pub fn watch() -> watch::Receiver<bool> {
    SHOWN.subscribe()
}

/// Takes over a window just created, on its thread.
pub fn attach(window: *mut c_void) {
    SHOWN.send_replace(false);
    let attached = unsafe { SetWindowSubclass(HWND(window), Some(on_message), SUBCLASS, 0) };
    if attached.as_bool() {
        WINDOW.store(window as isize, Relaxed);
    } else {
        log::warn!("the game overlay has no window");
    }
}

/// Gives the focus back to `main` when the overlay took it as its page was created.
pub fn release_focus(main: *mut c_void) {
    unsafe {
        if handle(&WINDOW).is_some_and(|w| GetForegroundWindow() == w) {
            let _ = SetForegroundWindow(HWND(main));
        }
    }
}

pub fn toggle() {
    let shown = *SHOWN.borrow();
    if shown {
        hide();
    } else {
        show();
    }
}

/// Covers the monitor of the window in use.
fn show() {
    let Some(window) = handle(&WINDOW) else { return };
    unsafe {
        let game = GetForegroundWindow();
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(game, MONITOR_DEFAULTTOPRIMARY), &mut monitor).as_bool() {
            return;
        }
        GAME.store(game.0 as isize, Relaxed);
        // Asking for the focus would minimize a game in exclusive full screen; some minimize anyway.
        let exclusive = SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN);
        let mut style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        style = (style & !(WS_EX_APPWINDOW.0 | WS_EX_NOACTIVATE.0)) | WS_EX_TOOLWINDOW.0;
        if exclusive {
            style |= WS_EX_NOACTIVATE.0;
        }
        SetWindowLongPtrW(window, GWL_EXSTYLE, style as isize);
        SHOWN.send_replace(true);
        let RECT { left, top, right, bottom } = monitor.rcMonitor;
        // Moving to a monitor of another scale resizes the window; the second call undoes that.
        for flags in [SWP_NOACTIVATE, SWP_NOACTIVATE | SWP_SHOWWINDOW] {
            if let Err(e) = SetWindowPos(window, Some(HWND_TOPMOST), left, top, right - left, bottom - top, flags) {
                log::warn!("could not show the game overlay: {e}");
            }
        }
        if !exclusive {
            // The game lets go of the mouse.
            let _ = SetForegroundWindow(window);
        }
    }
}

/// Hides the overlay and gives the focus back to the game.
pub fn hide() {
    if !SHOWN.send_replace(false) {
        return;
    }
    let Some(window) = handle(&WINDOW) else { return };
    unsafe {
        if GetForegroundWindow() == window {
            if let Some(game) = handle(&GAME) {
                let _ = SetForegroundWindow(game);
            }
        }
        let _ = ShowWindow(window, SW_HIDE);
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    match message {
        _ if opens_menu(message, w) => return LRESULT(0),
        // Another window came to the front.
        WM_ACTIVATE if w.0 as u32 & 0xFFFF == WA_INACTIVE => hide(),
        // Alt+F4 closes the overlay, not the app.
        WM_CLOSE => {
            hide();
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            WINDOW.store(0, Relaxed);
            SHOWN.send_replace(false);
            let _ = unsafe { RemoveWindowSubclass(window, Some(on_message), SUBCLASS) };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

// The shortcut, kept as "Ctrl+Alt+KeyM"

#[derive(Clone, Copy, Default)]
pub struct Held {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// The shortcut made by a key, or None when it cannot be one. `key` is what it types and `code`
/// its place on the keyboard, as the web view names them.
pub fn shortcut(key: &str, code: &str, held: Held) -> Option<String> {
    let mut letters = key.chars();
    let name = match (letters.next(), letters.next()) {
        // By what it types, so that it is the same key in every keyboard layout.
        (Some(c), None) if c.is_ascii_alphabetic() => format!("Key{}", c.to_ascii_uppercase()),
        // Keys sent by macros and remote keyboards may come without a place.
        _ if matches!(code, "" | "Unidentified") => key.to_string(),
        _ => code.to_string(),
    };
    let numbered = |prefix: &str| name.strip_prefix(prefix).and_then(|n| n.parse::<u8>().ok());
    let function = numbered("F").is_some_and(|n| (1..=24).contains(&n));
    let known = function
        || name.strip_prefix("Key").is_some_and(|k| k.len() == 1)
        || numbered("Digit").is_some()
        || numbered("Numpad").is_some()
        || matches!(name.as_str(), "Space" | "Insert" | "Delete" | "Home" | "End" | "PageUp" | "PageDown" | "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight");
    // Anything else would take a key away from typing, or from Windows.
    let allowed = function || held.ctrl || held.alt || held.win;
    let reserved = held.alt && matches!(name.as_str(), "F4" | "Space");
    if !known || !allowed || reserved {
        return None;
    }
    let modifiers = [("Ctrl", held.ctrl), ("Alt", held.alt), ("Shift", held.shift), ("Super", held.win)];
    let mut parts: Vec<&str> = modifiers.iter().filter(|(_, on)| *on).map(|(name, _)| *name).collect();
    parts.push(&name);
    Some(parts.join("+"))
}

/// The keys of a shortcut, as they are written on a keyboard.
pub fn keys(shortcut: &str) -> Vec<String> {
    let label = |key: &str| match key {
        "Super" => "Win".into(),
        "Space" => t("key_space"),
        "PageUp" => "Page Up".into(),
        "PageDown" => "Page Down".into(),
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        key => match key.strip_prefix("Numpad") {
            Some(number) => format!("Num {number}"),
            None => key.strip_prefix("Key").or(key.strip_prefix("Digit")).unwrap_or(key).to_string(),
        },
    };
    shortcut.split('+').map(label).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::hotkey::HotKey;
    use std::str::FromStr;

    const NONE: Held = Held { ctrl: false, alt: false, shift: false, win: false };
    const ALT: Held = Held { alt: true, ..NONE };

    #[test]
    fn shortcuts_are_ones_windows_takes() {
        assert_eq!(shortcut("m", "KeyM", ALT).as_deref(), Some(DEFAULT_SHORTCUT));
        assert!(HotKey::from_str(DEFAULT_SHORTCUT).is_ok());
        let held = Held { ctrl: true, alt: false, shift: true, win: true };
        for (key, code) in [("M", "KeyM"), ("!", "Digit1"), ("1", "Numpad1"), ("F8", "F8"), ("PageUp", "PageUp"), ("ArrowLeft", "ArrowLeft"), (" ", "Space")] {
            let made = shortcut(key, code, held).unwrap();
            assert!(HotKey::from_str(&made).is_ok(), "{made}");
        }
    }

    #[test]
    fn keys_needed_elsewhere_are_refused() {
        assert_eq!(shortcut("m", "KeyM", NONE), None);
        assert_eq!(shortcut("M", "KeyM", Held { shift: true, ..NONE }), None);
        assert_eq!(shortcut("Alt", "AltLeft", ALT), None);
        assert_eq!(shortcut("F4", "F4", ALT), None);
        assert_eq!(shortcut("F7", "F7", NONE).as_deref(), Some("F7"));
        assert_eq!(shortcut("F7", "Unidentified", NONE).as_deref(), Some("F7"));
    }

    #[test]
    fn letters_follow_the_keyboard_layout() {
        // The key typing "a" on a French keyboard is where others have Q.
        assert_eq!(shortcut("a", "KeyQ", ALT).as_deref(), Some("Alt+KeyA"));
    }

    #[test]
    fn keys_read_as_on_the_keyboard() {
        assert_eq!(keys("Ctrl+Shift+Digit1"), ["Ctrl", "Shift", "1"]);
        assert_eq!(keys("Super+Numpad3"), ["Win", "Num 3"]);
    }
}
