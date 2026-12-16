//! The buttons under the window's thumbnail in the taskbar: save, previous, play or pause, next.

use std::ffi::c_void;
use std::sync::OnceLock;
use tokio::sync::mpsc;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateIcon, GetSystemMetrics, RegisterWindowMessageW, HICON, SC_KEYMENU, SM_CXSMICON, WM_COMMAND, WM_SYSCOMMAND};

use crate::core::strings::{self, t};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Press {
    Save,
    Previous,
    Toggle,
    Next,
    /// The taskbar made the window's button (again, when Explorer restarts): it has none of ours.
    Created,
}

const BUTTONS: [Press; 4] = [Press::Save, Press::Previous, Press::Toggle, Press::Next];
/// Number of the first button, in the messages the window gets.
const FIRST: u32 = 100;

/// What the buttons show.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Shown {
    pub song: bool,
    /// A podcast episode cannot be saved.
    pub can_save: bool,
    pub saved: bool,
    pub playing: bool,
    pub has_next: bool,
}

static PRESSES: OnceLock<mpsc::UnboundedSender<Press>> = OnceLock::new();
static CREATED: OnceLock<u32> = OnceLock::new();

pub struct Taskbar {
    list: ITaskbarList3,
    window: HWND,
    icons: Icons,
    shown: Option<(Shown, &'static str)>,
}

impl Taskbar {
    /// Attaches to the window, on its thread; None when Windows refuses. Presses arrive in the
    /// receiver.
    pub fn new(window: *mut c_void) -> Option<(Self, mpsc::UnboundedReceiver<Press>)> {
        let window = HWND(window);
        let (sender, presses) = mpsc::unbounded_channel();
        PRESSES.set(sender).ok()?;
        let attach = || -> windows::core::Result<Self> {
            // SAFETY: called on the window's thread, with COM started by the event loop.
            unsafe {
                let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
                list.HrInit()?;
                CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarButtonCreated")));
                SetWindowSubclass(window, Some(on_message), 1, 0).ok()?;
                Ok(Self { list, window, icons: Icons::draw()?, shown: None })
            }
        };
        let mut taskbar = attach().inspect_err(|e| log::warn!("no taskbar buttons: {e}")).ok()?;
        taskbar.add(Shown::default());
        Some((taskbar, presses))
    }

    /// Adds the buttons. Fails without harm before the taskbar has the window's button, which
    /// [`Press::Created`] then tells.
    pub fn add(&mut self, shown: Shown) {
        let buttons = self.buttons(shown);
        let added = unsafe { self.list.ThumbBarAddButtons(self.window, &buttons) };
        self.shown = added.is_ok().then(|| (shown, strings::code()));
    }

    pub fn show(&mut self, shown: Shown) {
        let now = (shown, strings::code());
        if self.shown.is_none() || self.shown == Some(now) {
            return;
        }
        let buttons = self.buttons(shown);
        match unsafe { self.list.ThumbBarUpdateButtons(self.window, &buttons) } {
            Ok(()) => self.shown = Some(now),
            Err(e) => log::warn!("could not update the taskbar buttons: {e}"),
        }
    }

    fn buttons(&self, shown: Shown) -> [THUMBBUTTON; 4] {
        let icons = &self.icons;
        let mut id = FIRST;
        BUTTONS.map(|press| {
            let (icon, tip, on) = match press {
                Press::Save if shown.saved => (icons.saved, "favorite_remove", shown.can_save),
                Press::Save => (icons.save, "favorite_add", shown.can_save),
                Press::Previous => (icons.previous, "action_previous", shown.song),
                Press::Next => (icons.next, "action_next", shown.has_next),
                _ if shown.playing => (icons.pause, "action_pause", shown.song),
                _ => (icons.play, "action_play", shown.song),
            };
            let mut button = THUMBBUTTON {
                dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
                iId: id,
                hIcon: icon,
                dwFlags: if on { THBF_ENABLED } else { THBF_DISABLED },
                ..Default::default()
            };
            id += 1;
            let tip: Vec<u16> = t(tip).encode_utf16().take(button.szTip.len() - 1).collect();
            button.szTip[..tip.len()].copy_from_slice(&tip);
            button
        })
    }
}

/// Whether a message would open the window's menu, as Alt on its own does. The windows have none,
/// and Windows would leave them frozen until another key.
pub fn opens_menu(message: u32, w: WPARAM) -> bool {
    message == WM_SYSCOMMAND && w.0 as u32 & 0xFFF0 == SC_KEYMENU
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    let send = |press| PRESSES.get().is_some_and(|p| p.send(press).is_ok());
    if opens_menu(message, w) {
        return LRESULT(0);
    }
    if message == WM_COMMAND && (w.0 >> 16) as u32 & 0xFFFF == THBN_CLICKED {
        let pressed = (w.0 as u32 & 0xFFFF).checked_sub(FIRST).and_then(|i| BUTTONS.get(i as usize));
        if let Some(press) = pressed {
            send(*press);
            return LRESULT(0);
        }
    } else if CREATED.get() == Some(&message) {
        send(Press::Created);
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}

/// Kept as long as the app runs.
struct Icons {
    save: HICON,
    saved: HICON,
    previous: HICON,
    play: HICON,
    pause: HICON,
    next: HICON,
}

impl Icons {
    fn draw() -> windows::core::Result<Self> {
        let play = |x: f32, y: f32| x >= 4.0 && (y - 8.0).abs() <= (13.5 - x) * 0.65;
        let next = |x: f32, y: f32| (x >= 2.5 && (y - 8.0).abs() <= (11.5 - x) * 0.65) || bar(x, y, 11.5, 2.2, 13.5, 13.8);
        let ring = |x: f32, y: f32| (5.9..=7.5).contains(&(x - 8.0).hypot(y - 8.0));
        let plus = |x: f32, y: f32| bar(x, y, 7.2, 4.6, 8.8, 11.4) || bar(x, y, 4.6, 7.2, 11.4, 8.8);
        let check = |x: f32, y: f32| near(x, y, (4.8, 8.2), (7.1, 10.5)) || near(x, y, (7.1, 10.5), (11.3, 5.9));
        Ok(Self {
            save: icon(|x, y| ring(x, y) || plus(x, y))?,
            saved: icon(|x, y| (x - 8.0).hypot(y - 8.0) <= 7.5 && !check(x, y))?,
            previous: icon(|x, y| next(16.0 - x, y))?,
            play: icon(play)?,
            pause: icon(|x, y| bar(x, y, 3.5, 2.2, 6.7, 13.8) || bar(x, y, 9.3, 2.2, 12.5, 13.8))?,
            next: icon(next)?,
        })
    }
}

fn bar(x: f32, y: f32, left: f32, top: f32, right: f32, bottom: f32) -> bool {
    (left..=right).contains(&x) && (top..=bottom).contains(&y)
}

/// Whether a point is on the line from `a` to `b`, 1.6 thick.
fn near(x: f32, y: f32, a: (f32, f32), b: (f32, f32)) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let along = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (x - a.0 - along * dx).hypot(y - a.1 - along * dy) <= 0.8
}

/// An icon of the points of a 16 by 16 square that `inside` takes, in the size Windows uses.
fn icon(inside: impl Fn(f32, f32) -> bool) -> windows::core::Result<HICON> {
    const FINE: i32 = 8;
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let shade = if light_taskbar() { 0x1A } else { 0xFF };
    let at = |pixel: i32, part: i32| (pixel as f32 + (part as f32 + 0.5) / FINE as f32) * 16.0 / size as f32;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let hits = (0..FINE * FINE).filter(|i| inside(at(x, i % FINE), at(y, i / FINE))).count() as i32;
            pixels.extend([shade, shade, shade, (hits * 255 / (FINE * FINE)) as u8]);
        }
    }
    // Rows of the mask, one bit a pixel, end at 16 bits. The alpha above is what counts.
    let mask = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
    unsafe { CreateIcon(None, size, size, 1, 32, mask.as_ptr(), pixels.as_ptr()) }
}

fn light_taskbar() -> bool {
    let (mut light, mut size) = (0u32, 4u32);
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key, w!("SystemUsesLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut light as *mut u32 as *mut c_void), Some(&mut size))
    };
    read.is_ok() && light == 1
}
