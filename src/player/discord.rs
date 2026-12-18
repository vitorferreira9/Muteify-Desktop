//! Discord's Rich Presence: "Listening to Muteify", with the song, its artist, its cover and
//! where it is, on the listener's profile. It talks to the Discord app on this computer through
//! its local pipe, so there is no sign-in and nothing leaves the computer from here; when
//! Discord is closed, nothing happens.

use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::controller::{Player, Progress};
use super::queue::{PlaybackState, Status};
use crate::core::info::REPOSITORY;
use crate::core::prefs::PrefsStore;
use crate::core::strings::t;

/// The application registered on Discord's developer portal: its name ("Muteify") is what the
/// profile says the listener listens to. Empty turns the presence off.
pub const CLIENT_ID: &str = "1583347716115927081";

/// How often what plays is compared with what Discord shows.
const TICK: Duration = Duration::from_secs(1);
/// How long to wait before looking for Discord again after it was not there.
const RETRY: Duration = Duration::from_secs(15);
/// A seek shorter than this does not move the profile's progress bar.
const DRIFT_S: i64 = 3;

pub fn available() -> bool {
    !CLIENT_ID.is_empty()
}

/// Follows the player from a thread of its own until the app closes.
pub fn start(player: Arc<Player>, prefs: Arc<PrefsStore>) {
    if !available() {
        return;
    }
    let spawned = std::thread::Builder::new().name("discord".into()).spawn(move || run(&player, &prefs));
    if let Err(e) = spawned {
        log::warn!("no Discord presence: {e}");
    }
}

/// What the profile shows; None shows nothing.
#[derive(Clone, PartialEq, Debug)]
struct Shown {
    uid: u64,
    title: String,
    artist: String,
    artwork: Option<String>,
    video_id: Option<String>,
    /// Unix seconds when the song started and will end, for the progress bar.
    start: i64,
    end: Option<i64>,
}

impl Shown {
    fn same(&self, other: &Shown) -> bool {
        let close = |a: i64, b: i64| (a - b).abs() < DRIFT_S;
        self.uid == other.uid && self.title == other.title && self.artwork == other.artwork && close(self.start, other.start)
            && match (self.end, other.end) {
                (Some(a), Some(b)) => close(a, b),
                (a, b) => a == b,
            }
    }

    fn activity(&self) -> Value {
        let mut activity = json!({
            "type": 2,
            "details": fit(&self.title),
            "state": fit(&self.artist),
            "timestamps": { "start": self.start },
            "assets": {
                "large_image": self.artwork.clone().unwrap_or_else(logo),
                "large_text": fit(&self.title),
                "small_image": logo(),
                "small_text": "Muteify",
            },
        });
        if let Some(end) = self.end {
            activity["timestamps"]["end"] = json!(end);
        }
        if let Some(id) = &self.video_id {
            activity["buttons"] = json!([{ "label": t("discord_listen"), "url": format!("https://music.youtube.com/watch?v={id}") }]);
        }
        activity
    }
}

/// The song while it plays; a paused or stopped player shows nothing, as Spotify does.
fn wanted(state: &PlaybackState, progress: Progress) -> Option<Shown> {
    if matches!(state.status, Status::Idle | Status::Paused) {
        return None;
    }
    let item = state.current()?;
    let now = chrono::Utc::now().timestamp();
    let start = now - progress.position_ms.max(0) / 1000;
    let duration = if progress.duration_ms > 0 { progress.duration_ms } else { item.duration_ms.unwrap_or(0) };
    // Discord fetches the cover itself: only an address on the internet will do.
    let artwork = item.artwork.clone().filter(|a| a.starts_with("https://"));
    Some(Shown {
        uid: item.uid,
        title: item.title.clone(),
        artist: item.artist.clone(),
        artwork,
        video_id: item.video_id.clone(),
        start,
        end: (duration > 0).then(|| start + duration / 1000),
    })
}

fn run(player: &Player, prefs: &PrefsStore) {
    let mut pipe: Option<Pipe> = None;
    // What Discord shows; the outer None is "not known", as after connecting.
    let mut shown: Option<Option<Shown>> = None;
    let mut retry = Instant::now();
    loop {
        std::thread::sleep(TICK);
        let want = if prefs.get().discord_presence { wanted(&player.state(), *player.progress().borrow()) } else { None };
        let unchanged = match (&shown, &want) {
            (Some(Some(a)), Some(b)) => a.same(b),
            (Some(None), None) => true,
            _ => false,
        };
        if unchanged {
            continue;
        }
        if pipe.is_none() {
            // Nothing to show and no Discord to clear: no need to look for it.
            if want.is_none() && shown.is_none() || Instant::now() < retry {
                continue;
            }
            match Pipe::connect() {
                Ok(p) => pipe = Some(p),
                Err(_) => {
                    retry = Instant::now() + RETRY;
                    continue;
                }
            }
        }
        let Some(p) = pipe.as_mut() else { continue };
        match p.set(want.as_ref().map(Shown::activity)) {
            Ok(()) => shown = Some(want),
            Err(e) => {
                log::info!("Discord went away: {e}");
                pipe = None;
                shown = None;
                retry = Instant::now() + RETRY;
            }
        }
    }
}

/// Discord's local pipe: frames of an opcode, a length and JSON.
struct Pipe {
    file: File,
    nonce: u64,
}

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;

impl Pipe {
    fn connect() -> io::Result<Self> {
        // Discord takes the first free of ten pipes; Canary and PTB the next ones.
        let mut last = io::Error::new(io::ErrorKind::NotFound, "Discord is not open");
        for n in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{n}");
            match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => {
                    let mut pipe = Self { file, nonce: 0 };
                    match pipe.handshake() {
                        Ok(()) => return Ok(pipe),
                        Err(e) => last = e,
                    }
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn handshake(&mut self) -> io::Result<()> {
        self.write(HANDSHAKE, &json!({ "v": 1, "client_id": CLIENT_ID }))?;
        let (op, answer) = self.read()?;
        if op == CLOSE || answer["evt"] != "READY" {
            return Err(io::Error::other(format!("Discord refused: {answer}")));
        }
        Ok(())
    }

    /// Shows `activity`, or clears the profile with None.
    fn set(&mut self, activity: Option<Value>) -> io::Result<()> {
        self.nonce += 1;
        let command = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": self.nonce.to_string(),
        });
        self.write(FRAME, &command)?;
        let (op, answer) = self.read()?;
        if op == CLOSE {
            return Err(io::Error::other(format!("Discord closed the pipe: {answer}")));
        }
        // A refused activity (a bad cover address, say) is not a broken pipe.
        if answer["evt"] == "ERROR" {
            log::warn!("Discord refused the presence: {}", answer["data"]);
        }
        Ok(())
    }

    fn write(&mut self, op: u32, body: &Value) -> io::Result<()> {
        let body = body.to_string();
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(body.as_bytes());
        self.file.write_all(&frame)?;
        self.file.flush()
    }

    fn read(&mut self) -> io::Result<(u32, Value)> {
        let mut head = [0u8; 8];
        self.file.read_exact(&mut head)?;
        let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if len > 1 << 20 {
            return Err(io::Error::other("Discord sent a frame too large"));
        }
        let mut body = vec![0u8; len];
        self.file.read_exact(&mut body)?;
        Ok((op, serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }
}

/// Discord takes 2 to 128 characters in each line.
fn fit(text: &str) -> String {
    let mut text: String = text.trim().chars().take(128).collect();
    while text.chars().count() < 2 {
        text.push(' ');
    }
    text
}

/// Muteify's mark, from the public repository, since Discord only shows images it can fetch.
fn logo() -> String {
    format!("https://raw.githubusercontent.com/{REPOSITORY}/main/assets/logo.png")
}
