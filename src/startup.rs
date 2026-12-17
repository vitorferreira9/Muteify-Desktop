//! Starting with Windows: the app's entry in the user's `Run` key, which is the only place that
//! says whether it does.

use std::ffi::c_void;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::*;

/// How the app knows that Windows started it, not the user.
const ARGUMENT: &str = "--autostart";
const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where the Task Manager and Windows' Settings turn entries of [`RUN`] off.
const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
/// Also in `installer/main.wxs`, which removes the entry with the app.
const ENTRY: PCWSTR = w!("Muteify");

pub fn by_windows() -> bool {
    std::env::args().any(|arg| arg == ARGUMENT)
}

pub fn enabled() -> bool {
    let exists = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, ENTRY, RRF_RT_REG_SZ, None, None, None) }.is_ok();
    exists && !turned_off()
}

/// The first byte of the state is odd when the entry is off; there may be no state.
fn turned_off() -> bool {
    let (mut state, mut size) = ([0u8; 12], 12u32);
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, APPROVED, ENTRY, RRF_RT_REG_BINARY, None, Some(state.as_mut_ptr() as *mut c_void), Some(&mut size))
    };
    read.is_ok() && state[0] & 1 == 1
}

pub fn set(on: bool) -> anyhow::Result<()> {
    remove(APPROVED)?;
    if !on {
        return Ok(remove(RUN)?);
    }
    let command = HSTRING::from(format!("\"{}\" {ARGUMENT}", std::env::current_exe()?.display()));
    // The zero at the end counts.
    let size = (command.len() + 1) * size_of::<u16>();
    let written = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, ENTRY, REG_SZ.0, Some(command.as_ptr() as *const c_void), size as u32) };
    Ok(written.ok()?)
}

fn remove(key: PCWSTR) -> windows::core::Result<()> {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, ENTRY) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => result.ok(),
    }
}
