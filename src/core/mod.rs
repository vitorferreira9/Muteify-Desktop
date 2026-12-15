//! Pieces with no knowledge of any screen or service: strings, text keys, database, HTTP.

pub mod db;
pub mod http;
pub mod prefs;
pub mod rt;
pub mod strings;
pub mod text;

use std::path::PathBuf;

/// The app's name and where it lives, in one place.
pub mod info {
    pub const NAME: &str = "Muteify";
    /// How the app tells YouTube's embedded player who it is; the Android app's id.
    pub const APP_ID_URL: &str = "https://com.muteify.app";
    pub const VERSION: &str = env!("CARGO_PKG_VERSION");
    pub const REPOSITORY: &str = "vitorferreira9/Muteify-Desktop";
    pub const REPOSITORY_URL: &str = "https://github.com/vitorferreira9/Muteify-Desktop";
    /// How Muteify introduces itself to services that ask clients to (LRCLIB, GitHub).
    pub const USER_AGENT: &str = "Muteify-Desktop (https://github.com/vitorferreira9/Muteify-Desktop)";
    /// For pages that only answer a phone browser (Spotify's embed).
    pub const MOBILE_BROWSER_USER_AGENT: &str =
        "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36";
    /// For YouTube Music's web client, which expects a desktop browser.
    pub const DESKTOP_BROWSER_USER_AGENT: &str =
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Where the library, settings and downloads live: beside the app, which is installed in
/// `%LOCALAPPDATA%\Muteify`, so uninstalling it leaves them alone. `MUTEIFY_HOME` points tests and
/// development runs somewhere else.
pub fn data_dir() -> PathBuf {
    std::env::var_os("MUTEIFY_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_local_dir().unwrap_or_default().join(info::NAME).join("Data"))
}

/// A failure the user can understand and act on (offline, link not found, a service limiting
/// requests), with the words to show for it.
#[derive(Debug, Clone)]
pub struct UserError(pub String);

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UserError {}

/// An [`anyhow::Error`] carrying the words of string resource `key`.
pub fn user_error(key: &str) -> anyhow::Error {
    UserError(strings::t(key)).into()
}

/// The message to show for this failure: its own when it has one, else the string `fallback`.
pub fn user_message(error: &anyhow::Error, fallback: &str) -> String {
    error.downcast_ref::<UserError>().map(|e| e.0.clone()).unwrap_or_else(|| strings::t(fallback))
}
