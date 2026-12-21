//! What the computers of a jam say to each other, one JSON message per line, and the code that
//! invites to it. Whatever comes from another computer is checked here before it is used.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64, Engine};
use iroh::EndpointId;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::Instant;

use crate::player::controller::OnAir;
use crate::player::queue::{QueueItem, Status};

/// Changes when an older app would misread the messages.
pub const PROTOCOL: &[u8] = b"muteify/jam/1";
/// Longest message taken.
pub const MAX_LINE: usize = 128 * 1024;
/// Songs sent: the current one and those that come next.
const MAX_SONGS: usize = 50;
const MAX_TEXT: usize = 200;
const MAX_NAME: usize = 40;
/// Marks the entries that came from a host, so they never meet one of this app's own.
const FOREIGN: u64 = 1 << 63;

/// Milliseconds since the app opened: unlike the time of day, it never jumps.
pub fn clock() -> i64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as i64
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Song {
    id: u64,
    title: String,
    artist: String,
    artwork: Option<String>,
    duration_ms: Option<i64>,
    video: Option<String>,
    episode: bool,
}

impl From<&QueueItem> for Song {
    fn from(item: &QueueItem) -> Self {
        Self {
            id: item.uid,
            title: item.title.clone(),
            artist: item.artist.clone(),
            artwork: item.artwork.clone(),
            duration_ms: item.duration_ms,
            video: item.video_id.clone(),
            episode: item.episode,
        }
    }
}

impl Song {
    /// The song as this app queues it.
    pub fn item(self) -> QueueItem {
        let mut item = QueueItem::new(0, &cut(&self.title, MAX_TEXT), &cut(&self.artist, MAX_TEXT), None, None);
        item.uid = self.id | FOREIGN;
        item.artwork = self.artwork.filter(|a| is_public(a));
        item.duration_ms = self.duration_ms.filter(|d| (1..=86_400_000).contains(d));
        item.video_id = self.video.filter(|v| is_video(v));
        item.episode = self.episode;
        item
    }
    /// A song someone added to the queue; None when it says no video to play.
    pub fn wish(self) -> Option<QueueItem> {
        let item = self.item();
        item.video_id.is_some().then(|| QueueItem { uid: QueueItem::new(0, "", "", None, None).uid, ..item })
    }
}

fn cut(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

fn is_video(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A cover on the internet, never on this computer or its network.
fn is_public(url: &str) -> bool {
    url.len() < 2_000
        && url::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.port().is_none() && u.domain().is_some_and(|d| d.contains('.') && !d.ends_with(".local")))
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Phase {
    /// The song is being looked up or loaded: load it too.
    Loading,
    Playing,
    Paused,
}

/// What the host plays.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Now {
    pub phase: Phase,
    /// Where the song was at `at`, on the host's [`clock`].
    pub position_ms: i64,
    pub at: i64,
    pub songs: Vec<Song>,
}

impl Now {
    pub fn new(on_air: &OnAir, position_ms: i64, at: i64) -> Self {
        let state = &on_air.state;
        let mut songs: Vec<Song> = state.queue.iter().skip(state.index).take(MAX_SONGS).map(Song::from).collect();
        if let Some(current) = songs.first_mut() {
            current.video = on_air.video.clone();
            current.duration_ms = Some(on_air.progress.duration_ms).filter(|d| *d > 0).or(current.duration_ms);
        }
        let phase = match state.status {
            Status::Playing => Phase::Playing,
            Status::Resolving | Status::Buffering => Phase::Loading,
            Status::Paused | Status::Idle => Phase::Paused,
        };
        Self { phase, position_ms, at, songs }
    }
    /// Where the song is when the host's clock says `time`.
    pub fn position_at(&self, time: i64) -> i64 {
        self.position_ms + if self.phase == Phase::Playing { time - self.at } else { 0 }
    }
    pub fn items(&self) -> Vec<QueueItem> {
        self.songs.iter().take(MAX_SONGS).cloned().map(Song::item).collect()
    }
}

/// From who joined to the host.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Ask {
    Hello { name: String },
    /// `sent` on the asker's clock.
    Ping { sent: i64 },
    Add(Song),
}

/// From the host to who joined.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Tell {
    /// Who is in the jam, the host first.
    People(Vec<String>),
    Pong { sent: i64, host: i64 },
    Now(Now),
}

pub fn name(text: &str) -> String {
    let name = cut(text, MAX_NAME);
    if name.is_empty() { crate::core::strings::t("jam_someone") } else { name }
}

// The invite: the host's key for this jam alone, which nobody can guess.

pub fn invite(host: EndpointId) -> String {
    format!("MTFJ{}", BASE64.encode(host.as_bytes()))
}

/// The invite inside `text`, or None: alone, inside a message or in a `muteify://` link.
pub fn find_invite(text: &str) -> Option<&str> {
    static INVITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^A-Za-z0-9_-])(MTFJ[A-Za-z0-9_-]{43})(?:$|[^A-Za-z0-9_-])").unwrap());
    let code = INVITE.captures(text)?.get(1)?.as_str();
    host_of(code).map(|_| code)
}

pub fn host_of(code: &str) -> Option<EndpointId> {
    let bytes: [u8; 32] = BASE64.decode(code.strip_prefix("MTFJ")?).ok()?.try_into().ok()?;
    EndpointId::from_bytes(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_survives_a_message() {
        let host = iroh::SecretKey::generate().public();
        let code = invite(host);
        assert_eq!(find_invite(&format!("Vem: {code}, no Muteify")), Some(code.as_str()));
        assert_eq!(find_invite(&format!("muteify://jam/{code}")), Some(code.as_str()));
        assert_eq!(host_of(&code), Some(host));
        assert_eq!(find_invite("MTFJabc"), None);
        assert_eq!(crate::data::share::find_code(&code), None);
    }

    #[test]
    fn songs_from_outside_are_checked() {
        let song = |video: &str, artwork: &str| Song {
            id: 3,
            title: "a\n".repeat(500),
            artist: "x".into(),
            artwork: Some(artwork.into()),
            duration_ms: Some(-1),
            video: Some(video.into()),
            episode: false,
        };
        let bad = song("../../../etc", "http://127.0.0.1/x").item();
        assert_eq!((bad.video_id, bad.artwork, bad.duration_ms, bad.title.len()), (None, None, None, MAX_TEXT));
        for local in ["https://localhost/x", "https://192.168.0.1/x", "https://nas.local/x", "https://a.com:8443/x"] {
            assert!(!is_public(local), "{local}");
        }
        let good = song("dQw4w9WgXcQ", "https://i.ytimg.com/x.jpg").item();
        assert!(good.video_id.is_some() && good.artwork.is_some());
        assert_eq!(good.uid, 3 | FOREIGN);
    }
}
