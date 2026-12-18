//! The player's keyboard shortcuts: what each does, the keys it starts with and the ones the
//! user gave it. `ui/shortcuts.rs` listens to them, and the settings change them.

use crate::core::prefs::Preferences;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Play,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
    Mute,
    Like,
    Shuffle,
    Repeat,
    /// Asking for a song by voice.
    Voice,
}

impl Action {
    pub const ALL: [Action; 10] = [
        Action::Play, Action::Next, Action::Previous, Action::VolumeUp, Action::VolumeDown, Action::Mute, Action::Like, Action::Shuffle, Action::Repeat,
        Action::Voice,
    ];

    /// How the settings file names it.
    pub fn id(self) -> &'static str {
        match self {
            Action::Play => "play",
            Action::Next => "next",
            Action::Previous => "previous",
            Action::VolumeUp => "volume_up",
            Action::VolumeDown => "volume_down",
            Action::Mute => "mute",
            Action::Like => "like",
            Action::Shuffle => "shuffle",
            Action::Repeat => "repeat",
            Action::Voice => "voice",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// The name of its text.
    pub fn title(self) -> &'static str {
        match self {
            Action::Play => "shortcut_play",
            Action::Next => "shortcut_next",
            Action::Previous => "shortcut_previous",
            Action::VolumeUp => "shortcut_volume_up",
            Action::VolumeDown => "shortcut_volume_down",
            Action::Mute => "shortcut_mute",
            Action::Like => "shortcut_like",
            Action::Shuffle => "shortcut_shuffle",
            Action::Repeat => "shortcut_repeat",
            Action::Voice => "shortcut_voice",
        }
    }

    /// Empty for none. They work over every program, so Ctrl alone would take printing, saving
    /// and the like away from all of them.
    fn default(self) -> &'static str {
        match self {
            Action::Play => "Ctrl+Alt+KeyP",
            Action::Next => "Ctrl+Alt+ArrowRight",
            Action::Previous => "Ctrl+Alt+ArrowLeft",
            Action::VolumeUp => "Ctrl+Alt+ArrowUp",
            Action::VolumeDown => "Ctrl+Alt+ArrowDown",
            Action::Mute => "Ctrl+Alt+KeyM",
            Action::Voice => "Ctrl+Alt+KeyT",
            Action::Like | Action::Shuffle | Action::Repeat => "",
        }
    }

    /// Its keys, as [`crate::overlay::shortcut`] writes them.
    pub fn keys(self, prefs: &Preferences) -> Option<String> {
        let keys = prefs.shortcuts.get(self.id()).map_or(self.default(), String::as_str);
        (!keys.is_empty()).then(|| keys.to_string())
    }

    /// Gives it other keys, or none.
    pub fn set(self, prefs: &mut Preferences, keys: Option<String>) {
        let keys = keys.unwrap_or_default();
        if keys == self.default() {
            prefs.shortcuts.remove(self.id());
        } else {
            prefs.shortcuts.insert(self.id().into(), keys);
        }
    }
}

/// The name of what already has `keys`, apart from `except`; None there is the games' overlay.
pub fn owner(prefs: &Preferences, keys: &str, except: Option<Action>) -> Option<&'static str> {
    // Copying, pasting, searching and going back work everywhere in the app.
    const APP: [&str; 10] = [
        "Ctrl+KeyA", "Ctrl+KeyC", "Ctrl+KeyV", "Ctrl+KeyX", "Ctrl+KeyY", "Ctrl+KeyZ", "Ctrl+KeyF", "Ctrl+KeyK", "Alt+ArrowLeft", "Alt+ArrowRight",
    ];
    if APP.contains(&keys) {
        return Some("shortcut_reserved");
    }
    if except.is_some() && prefs.game_overlay && prefs.game_shortcut == keys {
        return Some("game_overlay");
    }
    Action::ALL.into_iter().find(|a| Some(*a) != except && a.keys(prefs).as_deref() == Some(keys)).map(Action::title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::hotkey::HotKey;
    use std::str::FromStr;

    #[test]
    fn first_shortcuts_are_valid_and_apart() {
        let prefs = Preferences::default();
        for action in Action::ALL {
            assert_eq!(Action::from_id(action.id()), Some(action));
            if let Some(keys) = action.keys(&prefs) {
                assert!(HotKey::from_str(&keys).is_ok(), "{keys}");
                assert_eq!(owner(&prefs, &keys, Some(action)), None);
            }
        }
    }

    #[test]
    fn shortcuts_change_clear_and_come_back() {
        let mut prefs = Preferences::default();
        Action::Play.set(&mut prefs, Some("Ctrl+KeyP".into()));
        assert_eq!(Action::Play.keys(&prefs).as_deref(), Some("Ctrl+KeyP"));
        assert_eq!(owner(&prefs, "Ctrl+KeyP", Some(Action::Next)), Some("shortcut_play"));
        Action::Play.set(&mut prefs, None);
        assert_eq!(Action::Play.keys(&prefs), None);
        Action::Play.set(&mut prefs, Some("Ctrl+Alt+KeyP".into()));
        assert!(prefs.shortcuts.is_empty());
    }

    #[test]
    fn keys_in_use_are_found() {
        let mut prefs = Preferences::default();
        assert_eq!(owner(&prefs, "Ctrl+KeyC", Some(Action::Play)), Some("shortcut_reserved"));
        assert_eq!(owner(&prefs, "Alt+KeyM", Some(Action::Play)), None);
        prefs.game_overlay = true;
        assert_eq!(owner(&prefs, "Alt+KeyM", Some(Action::Play)), Some("game_overlay"));
        assert_eq!(owner(&prefs, "Alt+KeyM", None), None);
        assert_eq!(owner(&prefs, "Ctrl+Alt+KeyM", None), Some("shortcut_mute"));
    }
}
