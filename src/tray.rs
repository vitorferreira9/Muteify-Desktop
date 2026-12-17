//! The icon next to the clock, which keeps the app within reach while its window is hidden.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::OnceLock;
use tokio::sync::mpsc;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::app;
use crate::core::info::NAME;
use crate::core::strings::t;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Open,
    Toggle,
    Next,
    /// The user closed the window, as with Alt+F4.
    Close,
    Quit,
}

const SUBCLASS: usize = 3;
const ICON: u32 = 1;
/// What the icon sends to the window.
const CALLBACK: u32 = WM_APP + 1;
/// Enter on the icon; the `windows` crate lacks it.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
/// The program's own icon, as `winresource` numbers it.
const PROGRAM_ICON: usize = 1;
const CHOICES: [Action; 4] = [Action::Open, Action::Toggle, Action::Next, Action::Quit];

static ACTIONS: OnceLock<mpsc::UnboundedSender<Action>> = OnceLock::new();
/// Sent to every window when Explorer starts again, without any icon.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
/// The window the icon belongs to; 0 while there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Puts the icon in the tray, for `window`, on its thread. What the user does arrives in the
/// receiver.
pub fn attach(window: *mut c_void) -> Option<mpsc::UnboundedReceiver<Action>> {
    let (sender, actions) = mpsc::unbounded_channel();
    ACTIONS.set(sender).ok()?;
    let window = HWND(window);
    unsafe {
        TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        if !SetWindowSubclass(window, Some(on_message), SUBCLASS, 0).as_bool() {
            log::warn!("no tray icon");
            return None;
        }
    }
    WINDOW.store(window.0 as isize, Relaxed);
    add(window);
    Some(actions)
}

/// Tells the user that the app stays open in the tray. False when it has no icon there, and a
/// hidden window could not be opened again.
pub fn announce() -> bool {
    let Some(window) = window() else { return false };
    let mut data = data(window);
    data.uFlags = NIF_INFO;
    // Silent: music may be playing.
    data.dwInfoFlags = NIIF_USER | NIIF_NOSOUND;
    copy(&t("tray_open_title"), &mut data.szInfoTitle);
    copy(&t("tray_open_message"), &mut data.szInfo);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool()
}

/// Takes the icon away; Windows would leave it there until the mouse passes over it.
pub fn remove() {
    if let Some(window) = window() {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(window)) };
    }
}

fn window() -> Option<HWND> {
    Some(WINDOW.load(Relaxed)).filter(|w| *w != 0).map(|w| HWND(w as *mut c_void))
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: ICON, ..Default::default() }
}

/// Fails without harm while Explorer is still starting, which [`TASKBAR_CREATED`] then tells.
fn add(window: HWND) {
    let mut data = data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    copy(NAME, &mut data.szTip);
    unsafe {
        let icon = GetModuleHandleW(None).and_then(|module| {
            let (width, height) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            LoadImageW(Some(module.into()), PCWSTR(PROGRAM_ICON as *const u16), IMAGE_ICON, width, height, LR_SHARED)
        });
        match icon {
            Ok(icon) => data.hIcon = HICON(icon.0),
            Err(e) => log::warn!("the tray icon has no image: {e}"),
        }
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            return log::warn!("the tray did not take the icon");
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
}

/// Copies `text` into a field of fixed size, which ends with a zero.
fn copy(text: &str, field: &mut [u16]) {
    let room = field.len() - 1;
    for (to, from) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

/// Opens the menu at a point of the screen and waits for a choice.
fn choose(window: HWND, x: i32, y: i32) -> Option<Action> {
    let playing = app().player.watch().borrow().is_playing();
    let label = |action| match action {
        Action::Open => "tray_open",
        Action::Toggle if playing => "action_pause",
        Action::Toggle => "action_play",
        Action::Next => "action_next",
        Action::Close | Action::Quit => "tray_quit",
    };
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, action) in CHOICES.into_iter().enumerate() {
            if matches!(action, Action::Toggle | Action::Quit) {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(menu, MF_STRING, i + 1, &HSTRING::from(t(label(action))));
        }
        let _ = SetMenuDefaultItem(menu, 1, 0);
        // Without the focus, a click elsewhere would not close the menu.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, None, window, None);
        let _ = DestroyMenu(menu);
        CHOICES.get((chosen.0 as usize).checked_sub(1)?).copied()
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    let send = |action| ACTIONS.get().is_some_and(|a| a.send(action).is_ok());
    match message {
        CALLBACK => {
            let action = match l.0 as u32 & 0xFFFF {
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => Some(Action::Open),
                // The point comes as two signed halves: monitors may be left of the main one.
                WM_CONTEXTMENU => choose(window, w.0 as i16 as i32, (w.0 >> 16) as i16 as i32),
                _ => None,
            };
            if let Some(action) = action {
                send(action);
            }
            return LRESULT(0);
        }
        // What the user closes goes to the tray. WM_CLOSE on its own, which installers and the
        // Task Manager send, still ends the app.
        WM_SYSCOMMAND if w.0 as u32 & 0xFFF0 == SC_CLOSE => {
            if send(Action::Close) {
                return LRESULT(0);
            }
        }
        _ if TASKBAR_CREATED.get() == Some(&message) => add(window),
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}
