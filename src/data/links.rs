//! Links the app imports from, and reading what they point at.

use futures_util::{stream, StreamExt};
use regex::Regex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use url::Url;

use super::library::{Library, SongDetails};
use super::share::{self, Content};
use super::youtube;
use crate::core::{http, info, strings::tf, user_error, UserError};
use crate::model::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpotifyKind {
    Playlist,
    Album,
    Track,
}

impl SpotifyKind {
    fn path(self) -> &'static str {
        match self {
            SpotifyKind::Playlist => "playlist",
            SpotifyKind::Album => "album",
            SpotifyKind::Track => "track",
        }
    }
}

/// A link the importer understands, reduced to the provider and the ids it needs.
#[derive(Clone, PartialEq, Debug)]
pub enum ImportLink {
    Spotify { kind: SpotifyKind, id: String },
    YouTubePlaylist { id: String, music: bool },
    YouTubeVideo { id: String, music: bool },
    /// A playlist shared from another Muteify: its name and songs travel in its code.
    Shared { name: String, video_ids: Vec<String>, code: String },
}

fn is_id(text: &str, min: usize, max: usize, extra: bool) -> bool {
    (min..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || (extra && (b == b'_' || b == b'-')))
}

/// Parses pasted text (URL, spotify: URI or a Muteify code); errors say why it was refused.
pub fn parse(input: &str) -> anyhow::Result<ImportLink> {
    let text = input.trim();
    if text.starts_with("spotify:") {
        let parts: Vec<&str> = text.split(':').collect();
        return match parts[..] {
            [_, kind, id] => spotify(kind, id),
            _ => Err(user_error("error_spotify_uri_invalid")),
        };
    }
    if let Some(code) = share::find_code(text) {
        return match share::parse_code(code) {
            Some(Content::Songs { name, video_ids }) => Ok(ImportLink::Shared { name, video_ids, code: code.to_string() }),
            Some(Content::Imported(url)) => parse(&url),
            None => Err(user_error("error_share_link_invalid")),
        };
    }
    let full = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let url = Url::parse(&full).ok().filter(|_| !text.contains(char::is_whitespace)).ok_or_else(|| user_error("error_link_invalid"))?;
    let host = url.host_str().map(str::to_lowercase).ok_or_else(|| user_error("error_link_invalid"))?;
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let host = host.strip_prefix("m.").unwrap_or(host);
    match host {
        "open.spotify.com" | "play.spotify.com" => {
            // Paths look like /playlist/{id}, /intl-pt/album/{id} or /embed/track/{id}.
            let mut parts = url.path().split('/').filter(|s| !s.is_empty() && !s.starts_with("intl-") && *s != "embed");
            match (parts.next(), parts.next()) {
                (Some(kind), Some(id)) => spotify(kind, id),
                _ => Err(user_error("error_spotify_use_link")),
            }
        }
        "spotify.link" => Err(user_error("error_spotify_short_link")),
        "youtube.com" | "music.youtube.com" | "youtu.be" => parse_youtube(&url, host),
        _ => Err(user_error("error_link_unsupported")),
    }
}

fn spotify(kind: &str, id: &str) -> anyhow::Result<ImportLink> {
    let kind = [SpotifyKind::Playlist, SpotifyKind::Album, SpotifyKind::Track]
        .into_iter()
        .find(|k| k.path() == kind)
        .ok_or_else(|| user_error("error_spotify_kind"))?;
    if !is_id(id, 22, 22, false) {
        return Err(user_error("error_spotify_id_invalid"));
    }
    Ok(ImportLink::Spotify { kind, id: id.to_string() })
}

fn parse_youtube(url: &Url, host: &str) -> anyhow::Result<ImportLink> {
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    let music = host == "music.youtube.com";
    let mut list = query.get("list").cloned();
    let mut video = query.get("v").cloned();
    let second = segments.get(1).map(|s| s.to_string());
    match segments.first().copied() {
        first if host == "youtu.be" => video = first.map(str::to_string),
        Some("shorts" | "live" | "embed") => video = second,
        // YouTube Music playlists also appear as /browse/VL{playlistId}.
        Some("browse") => match second.as_deref().and_then(|s| s.strip_prefix("VL")) {
            Some(id) => list = Some(id.to_string()),
            None => return Err(user_error("error_ytm_copy_playlist_link")),
        },
        _ => {}
    }
    let list = list.filter(|id| is_id(id, 10, 64, true) || id == "LL" || id == "WL");
    let video = video.filter(|id| is_id(id, 11, 11, true));
    let personal = list.as_deref().is_some_and(|id| id.starts_with("RD") || id == "LL" || id == "WL");
    match (list, video) {
        (Some(id), _) if !personal => Ok(ImportLink::YouTubePlaylist { id, music }),
        (_, Some(id)) => Ok(ImportLink::YouTubeVideo { id, music }),
        _ if personal => Err(user_error("error_youtube_private_lists")),
        _ => Err(user_error("error_youtube_use_link")),
    }
}

/// Reads what a link points at. `known_covers` lists Spotify track ids that already have a
/// cover in the library, so a resync does not ask for a hundred covers it has.
pub async fn import(link: &ImportLink, known_covers: &HashSet<String>) -> anyhow::Result<ImportedPlaylist> {
    match link {
        ImportLink::Spotify { kind, id } => import_spotify(*kind, id, known_covers).await,
        ImportLink::YouTubePlaylist { id, music } => import_youtube_playlist(id, youtube_provider(*music)).await,
        ImportLink::YouTubeVideo { id, music } => import_youtube_video(id, youtube_provider(*music)).await,
        ImportLink::Shared { name, video_ids, code } => import_shared(name, video_ids, code).await,
    }
}

/// Opens a public playlist link (a chart, say) as a library playlist: the copy saved the first
/// time, or a new import, which then syncs like any other.
pub async fn open(library: &Library, url: &str, name: &str, description: &str, artwork: Option<String>) -> anyhow::Result<i64> {
    if let Some(id) = library.playlist_id_by_source(url)? {
        return Ok(id);
    }
    let mut playlist = import(&parse(url)?, &HashSet::new()).await?;
    playlist.artwork = artwork.or(playlist.artwork);
    Ok(library.save_imported(name, &playlist, Some(description))?)
}

// ---- YouTube ----

/// 10 pages of about 100 rows: up to ~1000 tracks.
const MAX_PAGES: usize = 10;

fn youtube_provider(music: bool) -> Provider {
    if music { Provider::YouTubeMusic } else { Provider::YouTube }
}

fn youtube_base(provider: Provider) -> &'static str {
    if provider == Provider::YouTubeMusic { "https://music.youtube.com" } else { "https://www.youtube.com" }
}

async fn import_youtube_playlist(id: &str, provider: Provider) -> anyhow::Result<ImportedPlaylist> {
    let playlist = youtube::playlist(id, MAX_PAGES).await?;
    if playlist.songs.is_empty() {
        return Err(user_error("error_youtube_no_public_tracks"));
    }
    let album = id.starts_with("OLAK5uy_").then(|| playlist.title.clone());
    Ok(ImportedPlaylist {
        title: playlist.title,
        owner: playlist.owner,
        artwork: playlist.thumbnail.or_else(|| playlist.songs[0].thumbnail.clone()),
        provider,
        source_url: format!("{}/playlist?list={id}", youtube_base(provider)),
        tracks: playlist.songs.iter().map(|s| youtube::to_track(s, provider, album.clone())).collect(),
        skipped: playlist.skipped,
        truncated: playlist.truncated,
        total_available: None,
        shared: false,
    })
}

async fn import_youtube_video(id: &str, provider: Provider) -> anyhow::Result<ImportedPlaylist> {
    let song = youtube::song(id).await?.ok_or_else(|| user_error("error_youtube_video_not_found"))?;
    let track = youtube::to_track(&song, provider, None);
    Ok(ImportedPlaylist {
        title: track.title.clone(),
        owner: Some(track.artist.clone()),
        artwork: track.artwork.clone(),
        provider,
        source_url: format!("{}/watch?v={id}", youtube_base(provider)),
        tracks: vec![track],
        skipped: 0,
        truncated: false,
        total_available: None,
        shared: false,
    })
}

/// The code holds only the name and each song's video id, so each song's title, artist and
/// cover are asked of the catalog, a few at a time.
async fn import_shared(name: &str, video_ids: &[String], code: &str) -> anyhow::Result<ImportedPlaylist> {
    let songs: Vec<Option<RemoteSong>> =
        stream::iter(video_ids.to_vec()).map(|id| async move { youtube::song(&id).await.ok().flatten() }).buffered(6).collect().await;
    let found: Vec<RemoteSong> = songs.into_iter().flatten().collect();
    if found.is_empty() {
        return Err(user_error("error_share_link_no_songs"));
    }
    Ok(ImportedPlaylist {
        title: name.to_string(),
        owner: None,
        artwork: found[0].thumbnail.clone(),
        provider: Provider::YouTubeMusic,
        source_url: code.to_string(),
        skipped: video_ids.len() - found.len(),
        tracks: found.iter().map(|s| youtube::to_track(s, Provider::YouTubeMusic, None)).collect(),
        truncated: false,
        total_available: None,
        shared: true,
    })
}

// ---- Spotify ----
// Public playlists, albums and tracks, without login, from the embed page. It lists at most
// 100 tracks; for bigger playlists the public page tells how many exist.

const EMBED_LIMIT: usize = 100;
const BROWSER: [(&str, &str); 2] =
    [("User-Agent", info::MOBILE_BROWSER_USER_AGENT), ("Accept-Language", "pt-BR,pt;q=0.9,en;q=0.8")];

struct SpotifyEntity {
    name: String,
    subtitle: Option<String>,
    image: Option<String>,
    tracks: Vec<ImportedTrack>,
    skipped: usize,
}

async fn import_spotify(kind: SpotifyKind, id: &str, known: &HashSet<String>) -> anyhow::Result<ImportedPlaylist> {
    let entity = spotify_entity(kind, id).await?;
    if entity.tracks.is_empty() {
        return Err(user_error("error_no_public_tracks_link"));
    }
    let at_cap = kind == SpotifyKind::Playlist && entity.tracks.len() >= EMBED_LIMIT;
    let total = if at_cap { public_song_count(id).await } else { None };
    Ok(ImportedPlaylist {
        title: entity.name,
        owner: entity.subtitle,
        artwork: entity.image,
        provider: Provider::Spotify,
        source_url: format!("https://open.spotify.com/{}/{id}", kind.path()),
        // At the cap with an unknown total the list may still be complete; say "possibly".
        truncated: at_cap && total.is_none_or(|t| t > entity.tracks.len()),
        skipped: entity.skipped,
        tracks: with_covers(entity.tracks, known).await,
        total_available: total,
        shared: false,
    })
}

/// Cover of a playlist, from one embed request.
pub async fn spotify_cover(playlist: &str) -> anyhow::Result<Option<String>> {
    Ok(spotify_entity(SpotifyKind::Playlist, playlist).await?.image)
}

async fn spotify_entity(kind: SpotifyKind, id: &str) -> anyhow::Result<SpotifyEntity> {
    let response = http::get(&format!("https://open.spotify.com/embed/{}/{id}", kind.path()), &BROWSER).await?;
    match response.code {
        200 => parse_embed(&response.body).ok_or_else(|| user_error("error_spotify_format")),
        404 => Err(user_error("error_spotify_not_found")),
        429 => Err(user_error("error_spotify_rate_limited")),
        code => Err(UserError(tf("error_spotify_http", &[&code])).into()),
    }
}

/// The JSON in the page. Spotify has changed the container three times, so all known ones are
/// tried: `__NEXT_DATA__` (current), `initial-state` and `resource` (base64).
fn parse_embed(html: &str) -> Option<SpotifyEntity> {
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<script[^>]*\bid="(__NEXT_DATA__|initial-state|resource)"[^>]*>(.*?)</script>"#).unwrap()
    });
    let scripts: HashMap<&str, &str> =
        SCRIPT.captures_iter(html).map(|c| (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str().trim())).collect();
    let decode = |raw: &str| {
        use base64::Engine;
        serde_json::from_slice::<Value>(&base64::engine::general_purpose::STANDARD.decode(raw).ok()?).ok()
    };
    let current = scripts.get("__NEXT_DATA__").and_then(|raw| {
        serde_json::from_str::<Value>(raw).ok()?.pointer("/props/pageProps/state/data/entity").cloned()
    });
    let e = current
        .or_else(|| scripts.get("initial-state").and_then(|raw| decode(raw)?.pointer("/data/entity").cloned()))
        .or_else(|| scripts.get("resource").and_then(|raw| decode(raw)))
        .filter(Value::is_object)?;

    let text = |v: &Value, key: &str| v[key].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string);
    let kind = text(&e, "type").unwrap_or_else(|| "playlist".into());
    let name = text(&e, "name").or_else(|| text(&e, "title")).unwrap_or_default();
    let images = [e.pointer("/coverArt/sources"), e.pointer("/visualIdentity/image"), e.get("images")];
    let image = images.into_iter().flatten().find_map(Value::as_array).and_then(|list| {
        let size = |i: &&Value| i["maxHeight"].as_i64().or(i["width"].as_i64()).unwrap_or(0);
        text(list.iter().max_by_key(size)?, "url")
    });
    let album = (kind == "album" && !name.is_empty()).then(|| name.clone());
    // Album and single-track embeds share one cover; playlist tracks carry none.
    let track_art = if kind == "playlist" { None } else { image.clone() };
    let raw = e["trackList"].as_array().cloned().unwrap_or_else(|| vec![e.clone()]);
    let tracks: Vec<ImportedTrack> = raw
        .iter()
        .filter_map(|t| {
            let artists: Vec<String> = t["artists"].as_array().into_iter().flatten().filter_map(|a| text(a, "name")).collect();
            Some(ImportedTrack {
                title: text(t, "title").or_else(|| text(t, "name"))?,
                artist: if artists.is_empty() { text(t, "subtitle")? } else { artists.join(", ") },
                album: album.clone(),
                duration_ms: t["duration"].as_i64().filter(|d| *d > 0),
                provider: Some(Provider::Spotify),
                external_id: text(t, "uri").and_then(|u| u.rsplit(':').next().map(str::to_string)),
                artwork: track_art.clone(),
            })
        })
        .collect();
    Some(SpotifyEntity { name, subtitle: text(&e, "subtitle"), image, skipped: raw.len() - tracks.len(), tracks })
}

/// Playlist embeds list tracks without covers. Spotify's public oEmbed endpoint returns each
/// track's album cover; failures leave the generated cover in place.
async fn with_covers(mut tracks: Vec<ImportedTrack>, known: &HashSet<String>) -> Vec<ImportedTrack> {
    let wanted: HashSet<String> =
        tracks.iter().filter(|t| t.artwork.is_none()).filter_map(|t| t.external_id.clone()).filter(|id| !known.contains(id)).collect();
    let covers: HashMap<String, String> = stream::iter(wanted)
        .map(|id| async move {
            let link = urlencoding::encode(&format!("https://open.spotify.com/track/{id}")).into_owned();
            let response = http::get(&format!("https://open.spotify.com/oembed?url={link}"), &BROWSER).await.ok()?;
            let body: Value = serde_json::from_str(&response.body).ok()?;
            Some((id, body["thumbnail_url"].as_str()?.to_string()))
        })
        .buffer_unordered(8)
        .filter_map(|found| async move { found })
        .collect()
        .await;
    for track in tracks.iter_mut().filter(|t| t.artwork.is_none()) {
        track.artwork = track.external_id.as_ref().and_then(|id| covers.get(id).cloned());
    }
    tracks
}

/// Reads `<meta name="music:song_count">` from the public page; None if unavailable.
async fn public_song_count(id: &str) -> Option<usize> {
    static COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<meta name="music:song_count" content="(\d+)""#).unwrap());
    let page = http::get(&format!("https://open.spotify.com/playlist/{id}"), &BROWSER).await.ok()?;
    COUNT.captures(&page.body)?[1].parse().ok()
}

/// Album and release date of a track, from what its public page says about itself; None when
/// the track is gone.
pub async fn spotify_details(id: &str) -> anyhow::Result<Option<SongDetails>> {
    let response = http::get(&format!("https://open.spotify.com/track/{id}"), &BROWSER).await?;
    match response.code {
        200 => Ok(parse_details(&response.body)),
        404 => Ok(None),
        code => Err(UserError(tf("error_spotify_http", &[&code])).into()),
    }
}

/// Reads "Djavan · Luz · Música · 1982" and the release date; None when the page has neither.
fn parse_details(html: &str) -> Option<SongDetails> {
    static ABOUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<meta property="og:description" content="([^"]*)""#).unwrap());
    static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<meta name="music:release_date" content="(\d{4}(?:-\d\d){0,2})"#).unwrap());
    let about = ABOUT.captures(html).map(|c| unescape(&c[1]));
    // The artists come first and may hold a dot of their own, so it is read from the end.
    let parts: Vec<&str> = about.iter().flat_map(|a| a.split(" · ")).collect();
    let album = parts.len().checked_sub(3).filter(|i| *i > 0).map(|i| parts[i].trim().to_string()).filter(|a| !a.is_empty());
    let released = DATE.captures(html).map(|c| c[1].to_string());
    (album.is_some() || released.is_some()).then_some(SongDetails { album, released })
}

/// The characters HTML escapes in an attribute.
fn unescape(text: &str) -> String {
    let pairs = [("&quot;", "\""), ("&#x27;", "'"), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")];
    pairs.iter().fold(text.to_string(), |text, (from, to)| text.replace(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "37i9dQZF1DXcBWIGoYBM5M";

    #[test]
    fn reads_links() {
        let playlist = ImportLink::Spotify { kind: SpotifyKind::Playlist, id: ID.into() };
        for link in [
            format!("https://open.spotify.com/playlist/{ID}?si=abc"),
            format!("open.spotify.com/intl-pt/playlist/{ID}"),
            format!("spotify:playlist:{ID}"),
            format!("muteify://p/MTFSP{ID}"),
        ] {
            assert_eq!(parse(&link).unwrap(), playlist, "{link}");
        }
        let list = "PLabcdefghijklmnop";
        assert_eq!(
            parse(&format!("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list={list}")).unwrap(),
            ImportLink::YouTubePlaylist { id: list.into(), music: false }
        );
        assert_eq!(
            parse("https://youtu.be/dQw4w9WgXcQ?list=RDdQw4w9WgXcQ").unwrap(),
            ImportLink::YouTubeVideo { id: "dQw4w9WgXcQ".into(), music: false }
        );
        assert_eq!(
            parse(&format!("https://music.youtube.com/browse/VL{list}")).unwrap(),
            ImportLink::YouTubePlaylist { id: list.into(), music: true }
        );
    }

    #[test]
    fn refuses_other_links() {
        for link in ["", "olá mundo", "https://example.com/a", "https://spotify.link/x", "https://open.spotify.com/show/abc",
            "https://music.youtube.com/playlist?list=LL", "https://music.youtube.com/browse/MPREb_x"] {
            assert!(parse(link).is_err(), "{link}");
        }
    }

    #[test]
    fn reads_an_embed() {
        let html = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{
            "type":"playlist","name":"Hits","subtitle":"Spotify","coverArt":{"sources":[{"url":"small","width":10},{"url":"big","width":300}]},
            "trackList":[{"title":"A","subtitle":"X","duration":1000,"uri":"spotify:track:1"},{"title":"B"}]}}}}}}</script>"#;
        let e = parse_embed(html).unwrap();
        assert_eq!((e.name.as_str(), e.image.as_deref(), e.skipped), ("Hits", Some("big"), 1));
        assert_eq!((e.tracks[0].artist.as_str(), e.tracks[0].external_id.as_deref()), ("X", Some("1")));
    }

    #[test]
    fn reads_the_details_of_a_track() {
        let html = r#"<meta property="og:description" content="Jorge Vercillo, Djavan · Leve &amp; Solto · Música · 2000"/>
            <meta name="music:release_date" content="2000-01-31"/>"#;
        let details = parse_details(html).unwrap();
        assert_eq!((details.album.as_deref(), details.released.as_deref()), (Some("Leve & Solto"), Some("2000-01-31")));
        assert_eq!(parse_details("<html></html>"), None);
    }

    #[tokio::test]
    #[ignore]
    async fn live_details() {
        let details = spotify_details("4uLU6hMCjMI75M1A2tKUQC").await.unwrap().unwrap();
        assert_eq!((details.album.as_deref(), details.released.as_deref()), (Some("Whenever You Need Somebody"), Some("1987-11-12")));
    }

    #[tokio::test]
    #[ignore]
    async fn live_import() {
        let link = parse(&format!("https://open.spotify.com/playlist/{ID}")).unwrap();
        let playlist = import(&link, &HashSet::new()).await.unwrap();
        assert!(playlist.tracks.len() > 20 && playlist.artwork.is_some() && playlist.tracks[0].artwork.is_some());
    }
}
