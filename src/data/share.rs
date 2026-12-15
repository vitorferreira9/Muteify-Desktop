//! A playlist written as a code another Muteify reads, with no server: everything it needs is
//! in the code. It is shown as a QR code (`muteify://p/<code>`, which opens the app) and as
//! text to copy and paste in Import.
//!
//! `MTF1` holds the name and, for each song, its YouTube video id packed in 8 bytes, in
//! base64url. `MTFS` holds the source of an imported playlist the user did not change; the
//! other device imports from it, so the playlist keeps syncing there too.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as BASE64, Engine};
use futures_util::{stream, StreamExt};
use regex::Regex;
use std::sync::LazyLock;

use super::links::{self, ImportLink, SpotifyKind};
use super::matching::Matching;
use crate::core::user_error;

/// Most songs a code carries; a longer playlist shares its first ones.
const MAX_SONGS: usize = 500;
/// Longest code a QR code holds and can still be read off a screen (~135 songs).
const MAX_QR_LENGTH: usize = 1_500;
const MAX_NAME_BYTES: usize = 120;

#[derive(Debug, PartialEq)]
pub enum Content {
    Songs { name: String, video_ids: Vec<String> },
    /// The link of the playlist it was imported from.
    Imported(String),
}

pub fn songs_code<'a>(name: &str, video_ids: impl Iterator<Item = &'a String>) -> String {
    let name = name.replace('\0', "");
    let mut name = name.trim();
    while name.len() > MAX_NAME_BYTES {
        name = &name[..name.char_indices().next_back().map_or(0, |(i, _)| i)];
    }
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    video_ids.filter_map(|id| pack(id)).take(MAX_SONGS).for_each(|id| bytes.extend(id));
    format!("MTF1{}", BASE64.encode(bytes))
}

/// A video id is 11 base64url characters: 64 bits and two spare ones, always zero. An id that
/// does not survive the trip is not YouTube's.
fn pack(id: &str) -> Option<Vec<u8>> {
    BASE64.decode(id).ok().filter(|b| b.len() == 8 && BASE64.encode(b) == id)
}

/// The code inside `text`, or None: pasted alone, inside a message, or as the QR code's link.
pub fn find_code(text: &str) -> Option<&str> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_-]+").unwrap());
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^MTF(1[A-Za-z0-9_-]{12,}|S[A-Z][A-Za-z0-9_-]{8,64})$").unwrap());
    WORD.find_iter(text).map(|m| m.as_str()).find(|w| CODE.is_match(w))
}

/// Reads the code inside `text`; None when there is none or it is damaged.
pub fn parse_code(text: &str) -> Option<Content> {
    let code = find_code(text)?;
    if let Some(songs) = code.strip_prefix("MTF1") {
        let bytes = BASE64.decode(songs).ok()?;
        let end = bytes.iter().position(|b| *b == 0)?;
        let ids = &bytes[end + 1..];
        if ids.is_empty() || ids.len() % 8 != 0 {
            return None;
        }
        return Some(Content::Songs {
            name: String::from_utf8_lossy(&bytes[..end]).into_owned(),
            video_ids: ids.chunks(8).map(|id| BASE64.encode(id)).collect(),
        });
    }
    let id = &code[5..];
    Some(Content::Imported(match &code[4..5] {
        "P" => format!("https://open.spotify.com/playlist/{id}"),
        "A" => format!("https://open.spotify.com/album/{id}"),
        "T" => format!("https://open.spotify.com/track/{id}"),
        "Y" => format!("https://www.youtube.com/playlist?list={id}"),
        "M" => format!("https://music.youtube.com/playlist?list={id}"),
        _ => return None,
    }))
}

/// The short code of a Spotify or YouTube playlist; None for anything else.
fn imported_code(source_url: &str) -> Option<String> {
    let (letter, id) = match links::parse(source_url).ok()? {
        ImportLink::Spotify { kind, id } => (
            match kind {
                SpotifyKind::Playlist => 'P',
                SpotifyKind::Album => 'A',
                SpotifyKind::Track => 'T',
            },
            id,
        ),
        ImportLink::YouTubePlaylist { id, music } => (if music { 'M' } else { 'Y' }, id),
        ImportLink::YouTubeVideo { .. } | ImportLink::Shared { .. } => return None,
    };
    Some(format!("MTFS{letter}{id}"))
}

/// A code ready to show and copy.
#[derive(Clone, PartialEq, Debug)]
pub struct Shared {
    pub name: String,
    pub code: String,
    /// Songs the code carries.
    pub songs: usize,
    /// Songs left out: no video found for them.
    pub left_out: usize,
    /// Songs past the limit, not in the code.
    pub cut: usize,
}

impl Shared {
    pub fn fits_qr(&self) -> bool {
        self.code.len() <= MAX_QR_LENGTH
    }
    /// The QR code as SVG, opening Muteify on the playlist.
    pub fn qr_svg(&self) -> Option<String> {
        let code = qrcode::QrCode::with_error_correction_level(format!("muteify://p/{}", self.code), qrcode::EcLevel::L).ok()?;
        Some(code.render::<qrcode::render::svg::Color>().quiet_zone(false).min_dimensions(216, 216).build())
    }
}

/// Turns a playlist of the library into a code.
pub async fn share(matching: &Matching, playlist_id: i64) -> anyhow::Result<Shared> {
    let playlist = matching.library().playlist_for_sharing(playlist_id)?.ok_or_else(|| user_error("share_error"))?;
    let total = playlist.track_ids.len();
    if let Some(code) = playlist.source_url.as_deref().and_then(imported_code) {
        return Ok(Shared { name: playlist.name, code, songs: total, left_out: 0, cut: 0 });
    }
    let wanted = &playlist.track_ids[..total.min(MAX_SONGS)];
    let ids: Vec<Option<String>> = stream::iter(wanted.to_vec())
        .map(|id| async move { matching.video_for(id, &[]).await.ok().flatten() })
        .buffered(4)
        .collect()
        .await;
    let found: Vec<String> = ids.into_iter().flatten().collect();
    if found.is_empty() {
        return Err(user_error("share_no_songs"));
    }
    Ok(Shared {
        code: songs_code(&playlist.name, found.iter()),
        name: playlist.name,
        songs: found.len(),
        left_out: wanted.len() - found.len(),
        cut: total - wanted.len(),
    })
}

/// The text of the first QR code in an image that holds a Muteify code.
pub fn read_qr(image: image::DynamicImage) -> Option<String> {
    let mut prepared = rqrr::PreparedImage::prepare(image.to_luma8());
    prepared.detect_grids().iter().filter_map(|g| g.decode().ok()).map(|(_, text)| text).find(|t| find_code(t).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_survive_the_trip() {
        let ids = vec!["dQw4w9WgXcQ".to_string(), "not-an-id".to_string(), "9bZkp7q19f0".to_string()];
        let code = songs_code("Minha lista 🇧🇷", ids.iter());
        let message = format!("Veja: {code}, no Muteify");
        assert_eq!(
            parse_code(&message),
            Some(Content::Songs { name: "Minha lista 🇧🇷".into(), video_ids: vec![ids[0].clone(), ids[2].clone()] })
        );
    }

    #[test]
    fn long_names_are_cut_at_whole_characters() {
        let code = songs_code(&"ã".repeat(100), ["dQw4w9WgXcQ".to_string()].iter());
        let Some(Content::Songs { name, .. }) = parse_code(&code) else { panic!() };
        assert_eq!(name, "ã".repeat(60));
    }

    #[test]
    fn imported_playlists_share_their_source() {
        let code = imported_code("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M").unwrap();
        assert_eq!(code, "MTFSP37i9dQZF1DXcBWIGoYBM5M");
        assert_eq!(
            parse_code(&format!("muteify://p/{code}")),
            Some(Content::Imported("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into()))
        );
        assert_eq!(parse_code("MTF1AAAAAAAAAAAAA"), None);
    }

    #[test]
    fn its_own_qr_code_is_readable() {
        let code = qrcode::QrCode::new("muteify://p/MTFSP37i9dQZF1DXcBWIGoYBM5M").unwrap();
        let (width, scale, border) = (code.width(), 6, 24);
        let colors = code.to_colors();
        let image = image::GrayImage::from_fn((width * scale + 2 * border) as u32, (width * scale + 2 * border) as u32, |x, y| {
            let cell = |v: u32| (v as usize).checked_sub(border).map(|v| v / scale).filter(|v| *v < width);
            let dark = matches!((cell(x), cell(y)), (Some(x), Some(y)) if colors[y * width + x] == qrcode::Color::Dark);
            image::Luma([if dark { 0 } else { 255 }])
        });
        assert!(read_qr(image.into()).unwrap().ends_with("MTFSP37i9dQZF1DXcBWIGoYBM5M"));
    }
}
