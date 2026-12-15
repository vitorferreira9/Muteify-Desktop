//! Windows' media controls: the media keys, the volume flyout and the lock screen show and
//! command what plays.

use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection};
use std::ffi::c_void;
use std::sync::Arc;
use std::time::Duration;

use super::controller::{Player, Progress};
use super::queue::{PlaybackState, Status};

pub struct Media {
    controls: MediaControls,
    shown: Option<(u64, i64)>,
    playback: Option<(Status, i64)>,
}

impl Media {
    /// Attaches to the window; None when Windows refuses.
    pub fn new(window: *mut c_void, player: Arc<Player>) -> Option<Self> {
        let config = PlatformConfig { dbus_name: "muteify", display_name: "Muteify", hwnd: Some(window) };
        let mut controls = MediaControls::new(config).map_err(|e| log::warn!("no media controls: {e:?}")).ok()?;
        let seek_by = |player: &Player, by: Duration, direction| {
            let sign = if matches!(direction, SeekDirection::Forward) { 1 } else { -1 };
            let position = player.progress().borrow().position_ms;
            player.seek((position + sign * by.as_millis() as i64).max(0));
        };
        let attached = controls.attach(move |event| match event {
            MediaControlEvent::Play => player.resume(),
            MediaControlEvent::Pause => player.pause(),
            MediaControlEvent::Toggle => player.toggle(),
            MediaControlEvent::Next => player.next(),
            MediaControlEvent::Previous => player.previous(true),
            MediaControlEvent::Stop => player.stop(),
            MediaControlEvent::SetPosition(MediaPosition(at)) => player.seek(at.as_millis() as i64),
            MediaControlEvent::Seek(direction) => seek_by(&player, Duration::from_secs(10), direction),
            MediaControlEvent::SeekBy(direction, by) => seek_by(&player, by, direction),
            _ => {}
        });
        attached.map_err(|e| log::warn!("no media controls: {e:?}")).ok()?;
        Some(Self { controls, shown: None, playback: None })
    }

    /// Shows `state`; only what changed is sent to Windows.
    pub fn show(&mut self, state: &PlaybackState, progress: Progress) {
        let Some(item) = state.current() else {
            if self.shown.take().is_some() {
                let _ = self.controls.set_playback(MediaPlayback::Stopped);
                self.playback = None;
            }
            return;
        };
        let duration = if progress.duration_ms > 0 { progress.duration_ms } else { item.duration_ms.unwrap_or(0) };
        let shown = (item.uid, duration / 1000);
        if self.shown != Some(shown) {
            self.shown = Some(shown);
            let _ = self.controls.set_metadata(MediaMetadata {
                title: Some(&item.title),
                artist: Some(&item.artist),
                album: None,
                cover_url: item.artwork.as_deref(),
                duration: (duration > 0).then(|| Duration::from_millis(duration as u64)),
            });
        }
        // Once a second is enough for the flyout's progress bar.
        let playback = (state.status, progress.position_ms / 1000);
        if self.playback != Some(playback) {
            self.playback = Some(playback);
            let progress = Some(MediaPosition(Duration::from_millis(progress.position_ms.max(0) as u64)));
            let playing = !matches!(state.status, Status::Paused | Status::Idle);
            let _ = self.controls.set_playback(if playing { MediaPlayback::Playing { progress } } else { MediaPlayback::Paused { progress } });
        }
    }
}
