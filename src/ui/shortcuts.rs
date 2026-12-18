//! Listens to the player's shortcuts: over every program, through Windows, or only in the app's
//! window, through `assets/app.js`. What they are is in `shortcuts.rs`.

use dioxus::desktop::{window, HotKeyState, ShortcutHandle};
use dioxus::prelude::*;
use global_hotkey::hotkey::HotKey;
use std::str::FromStr;
use tokio::sync::mpsc;

use super::game::RECORDING;
use super::state::*;
use super::{player, voice};
use crate::app::app;
use crate::shortcuts::Action;

/// The shortcuts another program already has; they still work in the app's window.
pub static TAKEN_KEYS: GlobalSignal<Vec<Action>> = Signal::global(Vec::new);

const VOLUME_STEP: f64 = 5.0;

/// Keeps the shortcuts as the settings say. Runs in the main window.
pub fn use_shortcuts() {
    let keys = use_memo(|| {
        let prefs = PREFS.read();
        Action::ALL.into_iter().filter_map(|a| Some((a, a.keys(&prefs)?))).collect::<Vec<_>>()
    });
    let everywhere = use_memo(|| PREFS.read().shortcuts_everywhere);

    use_effect(move || {
        let map: serde_json::Map<String, serde_json::Value> = keys().into_iter().map(|(a, keys)| (keys, a.id().into())).collect();
        document::eval(&format!("window.shortcuts = {};", serde_json::Value::Object(map)));
    });

    // Windows calls from outside the app's runtime: the action is done back in it.
    let sender = use_hook(|| {
        let (sender, mut pressed) = mpsc::unbounded_channel::<Action>();
        spawn(async move {
            while let Some(action) = pressed.recv().await {
                perform(action);
            }
        });
        sender
    });
    let mut registered = use_hook(|| CopyValue::new(Vec::<ShortcutHandle>::new()));
    use_effect(move || {
        let wanted = if everywhere() && RECORDING().is_none() { keys() } else { Vec::new() };
        for old in registered.write().drain(..) {
            old.remove();
        }
        let mut taken = Vec::new();
        for (action, keys) in wanted {
            let sender = sender.clone();
            let pressed = move |state| {
                if state == HotKeyState::Pressed {
                    let _ = sender.send(action);
                }
            };
            let made = HotKey::from_str(&keys)
                .map_err(|e| e.to_string())
                .and_then(|key| window().create_shortcut(key, pressed).map_err(|e| format!("{e:?}")));
            match made {
                Ok(handle) => registered.write().push(handle),
                Err(e) => {
                    log::warn!("the shortcut {keys} is not available: {e}");
                    taken.push(action);
                }
            }
        }
        if *TAKEN_KEYS.peek() != taken {
            *TAKEN_KEYS.write() = taken;
        }
    });
}

pub fn perform(action: Action) {
    let player = &app().player;
    let louder = |by: f64| {
        let percent = (app().prefs.get().volume * 100.0).round();
        player.set_volume((percent + by) / 100.0);
    };
    match action {
        Action::Play => player.toggle(),
        Action::Next => player.next(),
        Action::Previous => player.previous(true),
        Action::VolumeUp => louder(VOLUME_STEP),
        Action::VolumeDown => louder(-VOLUME_STEP),
        Action::Mute => player::toggle_mute(),
        Action::Like => player::toggle_like(),
        Action::Shuffle => player.cycle_shuffle(),
        Action::Repeat => player.cycle_repeat(),
        Action::Voice => voice::press(),
    }
}
