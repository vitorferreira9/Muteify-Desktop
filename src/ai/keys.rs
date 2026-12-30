//! API keys, kept in the Windows Credential Manager and never in the settings file.

use windows::core::{HSTRING, PWSTR};
use windows::Win32::Security::Credentials::{CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};

use super::Provider;

fn target(provider: Provider) -> HSTRING {
    HSTRING::from(format!("Muteify/ai/{}", provider.id()))
}

pub fn get(provider: Provider) -> Option<String> {
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: on success `found` points at one credential until `CredFree`.
    unsafe {
        CredReadW(&target(provider), CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let credential = &*found;
        let bytes = if credential.CredentialBlobSize == 0 {
            &[][..]
        } else {
            std::slice::from_raw_parts(credential.CredentialBlob, credential.CredentialBlobSize as usize)
        };
        let key = String::from_utf8(bytes.to_vec()).ok();
        CredFree(found as *const _);
        key.filter(|k| !k.is_empty())
    }
}

/// Saves the key; an empty one forgets it.
pub fn set(provider: Provider, key: &str) -> windows::core::Result<()> {
    let name = target(provider);
    let key = key.trim();
    if key.is_empty() {
        // There being none to delete is fine.
        let _ = unsafe { CredDeleteW(&name, CRED_TYPE_GENERIC, None) };
        return Ok(());
    }
    let mut bytes = key.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_ptr() as *mut _),
        CredentialBlobSize: bytes.len() as u32,
        CredentialBlob: bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: the name and the key outlive the call, which copies them.
    unsafe { CredWriteW(&credential, 0) }
}
