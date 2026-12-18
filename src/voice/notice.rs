//! The notice over every program while a request is heard and done. A plain Windows window: it
//! shows at once, weighs nothing while there is none, and never takes the focus or the mouse.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

// In logical pixels.
const WIDTH: i32 = 400;
const HEIGHT: i32 = 60;
const TOP: i32 = 40;
const FRAME: Duration = Duration::from_millis(33);
const BARS: usize = 5;

const BACKGROUND: COLORREF = rgb(0x1e, 0x22, 0x1a);
const TEXT: COLORREF = rgb(0xff, 0xff, 0xff);
const LIME: COLORREF = rgb(0xc6, 0xf4, 0x4d);
const RED: COLORREF = rgb(0xff, 0x6b, 0x6b);

const fn rgb(r: u32, g: u32, b: u32) -> COLORREF {
    COLORREF(r | g << 8 | b << 16)
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    /// Bars that follow the voice.
    Voice,
    /// Bars that move by themselves.
    Working,
    /// The same, over a line filled up to this percent.
    Progress(u8),
    Done,
    Failed,
}

struct Face {
    text: String,
    mark: Mark,
    levels: [f32; BARS],
    until: Option<Instant>,
}

/// A notice on the screen. It leaves some time after [`Notice::end`], or at once when dropped
/// without it.
pub struct Notice(Arc<Mutex<Face>>);

/// The last one shown, which a new one replaces.
static LAST: Mutex<Option<Arc<Mutex<Face>>>> = Mutex::new(None);

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Notice {
    pub fn listening(text: String) -> Self {
        let face = Arc::new(Mutex::new(Face { text, mark: Mark::Voice, levels: [0.0; BARS], until: None }));
        if let Some(old) = lock(&LAST).replace(face.clone()) {
            lock(&old).until = Some(Instant::now());
        }
        let shown = face.clone();
        std::thread::spawn(move || {
            if let Err(e) = unsafe { show(&shown) } {
                log::warn!("could not show the voice notice: {e}");
            }
        });
        Self(face)
    }
    pub fn level(&self, level: f32) {
        let mut face = lock(&self.0);
        face.levels.rotate_left(1);
        face.levels[BARS - 1] = level;
    }
    /// Shows how much of a download came.
    pub fn progress(&self, text: String, percent: u8) {
        let mut face = lock(&self.0);
        face.text = text;
        face.mark = Mark::Progress(percent);
    }
    /// Listens, after something had to be downloaded.
    pub fn listen(&self, text: String) {
        let mut face = lock(&self.0);
        face.text = text;
        face.mark = Mark::Voice;
    }
    pub fn working(&self, text: String) {
        let mut face = lock(&self.0);
        face.text = text;
        face.mark = Mark::Working;
    }
    /// Says how it went, long enough to be read.
    pub fn end(&self, text: String, done: bool) {
        let mut face = lock(&self.0);
        face.text = text;
        face.mark = if done { Mark::Done } else { Mark::Failed };
        face.until = Some(Instant::now() + Duration::from_millis(if done { 2_500 } else { 4_000 }));
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        lock(&self.0).until.get_or_insert_with(Instant::now);
    }
}

/// Keeps the window while the notice lasts.
unsafe fn show(face: &Mutex<Face>) -> windows::core::Result<()> {
    unsafe {
        let module = GetModuleHandleW(None)?.into();
        let name = w!("MuteifyVoice");
        // Fails from the second notice on, as it is there already.
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module, lpszClassName: name, ..Default::default() });
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut monitor);
        let area = monitor.rcWork;
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        // Made on its monitor, so that Windows gives it that monitor's scale.
        let window = CreateWindowExW(style, name, PCWSTR::null(), WS_POPUP, area.left, area.top, 1, 1, None, None, Some(module), None)?;
        let scale = GetDpiForWindow(window).max(96) as f32 / 96.0;
        let px = |logical: i32| (logical as f32 * scale).round() as i32;
        let (width, height) = (px(WIDTH), px(HEIGHT));
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 245, LWA_ALPHA);
        // Windows 10 keeps square corners.
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const round).cast::<c_void>(), size_of_val(&round) as u32);
        let left = area.left + (area.right - area.left - width) / 2;
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), left, area.top + px(TOP), width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);

        let screen = GetDC(Some(window));
        let canvas = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let font = CreateFontW(-px(16), 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let [background, lime, red] = [BACKGROUND, LIME, RED].map(|c| CreateSolidBrush(c));
        let old = [SelectObject(canvas, bitmap.into()), SelectObject(canvas, font.into())];
        SetBkMode(canvas, TRANSPARENT);
        SetTextColor(canvas, TEXT);
        let born = Instant::now();
        loop {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            let (text, mark, levels) = {
                let face = lock(face);
                if face.until.is_some_and(|until| until <= Instant::now()) {
                    break;
                }
                (face.text.clone(), face.mark, face.levels)
            };
            FillRect(canvas, &RECT { left: 0, top: 0, right: width, bottom: height }, background);
            for (bar, level) in levels.into_iter().enumerate() {
                let fill = match mark {
                    Mark::Voice => level,
                    Mark::Working | Mark::Progress(_) => ((born.elapsed().as_secs_f32() * 7.0 - bar as f32 * 0.9).sin() + 1.0) / 2.0,
                    Mark::Done | Mark::Failed => 0.0,
                };
                let (tall, left) = (px(4 + (fill * 24.0) as i32), px(22 + bar as i32 * 8));
                let top = (height - tall) / 2;
                let brush = if mark == Mark::Failed { red } else { lime };
                FillRect(canvas, &RECT { left, top, right: left + px(4), bottom: top + tall }, brush);
            }
            if let Mark::Progress(percent) = mark {
                FillRect(canvas, &RECT { left: 0, top: height - px(4), right: width * i32::from(percent) / 100, bottom: height }, lime);
            }
            let mut place = RECT { left: px(76), top: 0, right: width - px(20), bottom: height };
            let mut letters: Vec<u16> = text.encode_utf16().collect();
            // Up to two lines; DrawText by itself only centers one.
            let wrap = DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS | DT_EDITCONTROL;
            let mut size = RECT { right: place.right - place.left, ..Default::default() };
            let tall = DrawTextW(canvas, &mut letters, &mut size, wrap | DT_CALCRECT).min(height - px(8));
            place.top = (height - tall) / 2;
            place.bottom = place.top + tall;
            DrawTextW(canvas, &mut letters, &mut place, wrap);
            let _ = BitBlt(screen, 0, 0, width, height, Some(canvas), 0, 0, SRCCOPY);
            std::thread::sleep(FRAME);
        }
        for object in old {
            SelectObject(canvas, object);
        }
        for object in [bitmap.into(), font.into(), background.into(), lime.into(), red.into()] {
            let _ = DeleteObject(object);
        }
        let _ = DeleteDC(canvas);
        ReleaseDC(Some(window), screen);
        DestroyWindow(window)
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, w, l) }
}
