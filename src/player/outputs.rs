//! The audio outputs Windows has now. Windows routes the sound: the app only shows where it
//! goes and opens the system's settings to change it.

use windows::core::Result;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_DeviceDesc;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OutputKind {
    Computer,
    Headphones,
    Speaker,
    Tv,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AudioOutput {
    pub name: String,
    pub kind: OutputKind,
    pub active: bool,
}

/// The outputs connected now, the one in use first. Call from a worker thread.
pub fn list() -> Vec<AudioOutput> {
    let mut found = read().unwrap_or_else(|e| {
        log::warn!("could not list audio outputs: {e}");
        Vec::new()
    });
    found.sort_by_key(|o| !o.active);
    found
}

fn read() -> Result<Vec<AudioOutput>> {
    // SAFETY: COM is initialized on this thread before use and every interface is owned by a
    // smart pointer that releases it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let active = devices.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| id(&d)).unwrap_or_default();
        let all = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        (0..all.GetCount()?)
            .map(|i| {
                let device = all.Item(i)?;
                let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_DeviceDesc)?.to_string();
                Ok(AudioOutput { kind: kind_of(&name), active: id(&device)? == active, name })
            })
            .collect()
    }
}

unsafe fn id(device: &IMMDevice) -> Result<String> {
    let id = device.GetId()?;
    let text = id.to_string().unwrap_or_default();
    windows::Win32::System::Com::CoTaskMemFree(Some(id.as_ptr() as *const _));
    Ok(text)
}

fn kind_of(name: &str) -> OutputKind {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["buds", "pods", "fone", "head", "ear", "wh-", "wf-"]) {
        OutputKind::Headphones
    } else if has(&["hdmi", "tv", "display", "monitor"]) {
        OutputKind::Tv
    } else if has(&["jbl", "flip", "charge", "boom", "soundlink", "echo", "caixa"]) {
        OutputKind::Speaker
    } else {
        OutputKind::Computer
    }
}
