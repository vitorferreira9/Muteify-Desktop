//! Settings, kept as one JSON file. Every change is written at once and announced to the UI.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::watch;

use crate::model::Sort;

const MAX_RECENT_SEARCHES: usize = 8;

/// The liked songs among the playlists in [`Preferences::sorts`].
pub const LIKED: i64 = 0;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub onboarding_done: bool,
    pub display_name: String,
    /// Download new versions from GitHub and install them when the app is idle.
    pub auto_update: bool,
    /// When the queue ends, keep playing songs like the last one.
    pub autoplay: bool,
    /// Download offline playlists only on networks that are not metered.
    pub download_wifi_only: bool,
    /// Searches that led to a song, latest first.
    pub recent_searches: Vec<String>,
    /// The country whose charts Explore shows; None until the user picks one.
    pub explore_country: Option<String>,
    pub last_update_check: i64,
    /// The version whose news the user saw last; its button has a dot until then.
    pub news_seen: String,
    /// The copied link offered last, so that none is offered twice.
    pub last_link: Option<String>,
    /// Language tag, empty to follow the system.
    pub language: String,
    /// Where the volume control is, from 0 to 1; [`loudness`] is what it sounds like.
    pub volume_level: f64,
    /// Window size in logical pixels, as the user left it.
    pub window: Option<(f64, f64)>,
    pub maximized: bool,
    /// When Windows starts the app, leave the window hidden, with only the tray icon.
    pub start_minimized: bool,
    /// Whether the side panel (what plays now, the queue) is open.
    pub panel: bool,
    /// The library on the left shows only covers.
    pub library_collapsed: bool,
    /// Widths in logical pixels the user gave the library and the side panel; None follows the
    /// window.
    pub library_width: Option<f64>,
    pub panel_width: Option<f64>,
    /// How the songs of each playlist are sorted, by its id; [`LIKED`] is the liked songs.
    pub sorts: HashMap<i64, Sort>,
    /// Songs of playlists take one line each, without covers.
    pub compact: bool,
    /// Where downloaded songs are kept; None is the app's own folder.
    pub download_dir: Option<PathBuf>,
    /// Show the player over games when `game_shortcut` is pressed.
    pub game_overlay: bool,
    /// As [`crate::overlay::shortcut`] writes it.
    pub game_shortcut: String,
    /// Show on Discord, through the app open on this computer, what is playing.
    pub discord_presence: bool,
    /// The keys the user gave the player's shortcuts, by [`crate::shortcuts::Action::id`]; empty
    /// for none. Those left as they came are not here.
    pub shortcuts: HashMap<String, String>,
    /// The player's shortcuts work over every program, not only in the app's window.
    pub shortcuts_everywhere: bool,
    /// The Whisper model that writes down what was said; empty for the default one.
    pub voice_whisper: String,
    /// The assistant's provider, by [`crate::ai::Provider::id`]; empty until one is connected.
    /// Its keys are not here, but in the system's credential store.
    pub ai_provider: String,
    /// The model chosen of each provider.
    pub ai_models: HashMap<String, String>,
    /// The addresses the user gave the local ones.
    pub ai_urls: HashMap<String, String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            onboarding_done: false,
            display_name: String::new(),
            auto_update: true,
            autoplay: true,
            download_wifi_only: false,
            recent_searches: Vec::new(),
            explore_country: None,
            last_update_check: 0,
            news_seen: String::new(),
            last_link: None,
            language: String::new(),
            volume_level: 1.0,
            window: None,
            maximized: false,
            start_minimized: false,
            panel: true,
            library_collapsed: false,
            library_width: None,
            panel_width: None,
            sorts: HashMap::new(),
            compact: false,
            download_dir: None,
            game_overlay: false,
            game_shortcut: crate::overlay::DEFAULT_SHORTCUT.into(),
            discord_presence: true,
            shortcuts: HashMap::new(),
            shortcuts_everywhere: true,
            voice_whisper: String::new(),
            ai_provider: String::new(),
            ai_models: HashMap::new(),
            ai_urls: HashMap::new(),
        }
    }
}

/// The gain of the sound for a volume level. Ears hear ratios, not differences: with the level
/// itself as the gain, nearly all the change would be in the first tenth of the control.
pub fn loudness(level: f64) -> f64 {
    level.clamp(0.0, 1.0).powi(3)
}

/// Reads the saved settings. Up to 0.10 they had the gain itself, as `volume`: it becomes the level
/// that sounds the same.
fn read(text: &str) -> Option<Preferences> {
    let mut saved: serde_json::Value = serde_json::from_str(text).ok()?;
    let fields = saved.as_object_mut()?;
    if let (false, Some(gain)) = (fields.contains_key("volume_level"), fields.get("volume").and_then(|v| v.as_f64())) {
        let level = (gain.clamp(0.0, 1.0).cbrt() * 100.0).round() / 100.0;
        fields.insert("volume_level".into(), level.into());
    }
    serde_json::from_value(saved).ok()
}

pub struct PrefsStore {
    file: PathBuf,
    state: watch::Sender<Preferences>,
}

impl PrefsStore {
    pub fn open(file: PathBuf) -> Self {
        let saved = std::fs::read_to_string(&file).ok().and_then(|s| read(&s)).unwrap_or_default();
        Self { file, state: watch::Sender::new(saved) }
    }
    pub fn get(&self) -> Preferences {
        self.state.borrow().clone()
    }
    pub fn watch(&self) -> watch::Receiver<Preferences> {
        self.state.subscribe()
    }
    pub fn edit(&self, change: impl FnOnce(&mut Preferences)) {
        let changed = self.state.send_if_modified(|p| {
            let before = p.clone();
            change(p);
            *p != before
        });
        if !changed {
            return;
        }
        let text = serde_json::to_string_pretty(&*self.state.borrow()).expect("serializable");
        // Written aside and renamed, so a crash never leaves half a file.
        let temp = self.file.with_extension("tmp");
        if let Err(e) = std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, &self.file)) {
            log::error!("could not save preferences: {e}");
        }
    }
    /// Puts `query` first in the recent searches, once.
    pub fn add_recent_search(&self, query: &str) {
        let query = query.trim().to_string();
        if query.is_empty() {
            return;
        }
        self.edit(|p| {
            p.recent_searches.retain(|s| s.to_lowercase() != query.to_lowercase());
            p.recent_searches.insert(0, query);
            p.recent_searches.truncate(MAX_RECENT_SEARCHES);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_volume_sounds_the_same() {
        let level = |text: &str| read(text).unwrap().volume_level;
        assert_eq!(level(r#"{"volume": 1.0}"#), 1.0);
        assert_eq!(level(r#"{"volume": 0.0}"#), 0.0);
        assert!((loudness(level(r#"{"volume": 0.06}"#)) - 0.06).abs() < 0.002);
        assert_eq!(level(r#"{"volume": 0.06, "volume_level": 0.2}"#), 0.2);
        assert_eq!(level("{}"), 1.0);
    }
}
