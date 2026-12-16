//! The online catalog behind the app: reads public YouTube Music data the way
//! music.youtube.com does in a browser, without an API key. This is not a documented API: it
//! can change without notice. Everything that knows its requests and responses lives here, so
//! a change is fixed here. Only the fields shown are read; anything unexpected is skipped.

use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::LazyLock;

use crate::core::{http, info, strings::tf, user_error, UserError};
use crate::model::*;

const BASE: &str = "https://music.youtube.com/youtubei/v1";
const CLIENT_VERSION: &str = "1.20251201.01.00";
/// Country code for the worldwide charts.
pub const GLOBAL_CHARTS: &str = "ZZ";

const ARTIST: &str = "MUSIC_PAGE_TYPE_ARTIST";
const CHANNEL: &str = "MUSIC_PAGE_TYPE_USER_CHANNEL";
const ALBUM: &str = "MUSIC_PAGE_TYPE_ALBUM";
const PLAYLIST: &str = "MUSIC_PAGE_TYPE_PLAYLIST";
const SHOW: &str = "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE";

async fn post(endpoint: &str, language: &str, mut body: Value) -> anyhow::Result<Value> {
    body["context"] =
        json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": CLIENT_VERSION, "hl": language, "gl": "BR" } });
    let headers = [
        ("Origin", "https://music.youtube.com"),
        ("Referer", "https://music.youtube.com/"),
        ("X-YouTube-Client-Name", "67"),
        ("X-YouTube-Client-Version", CLIENT_VERSION),
        ("User-Agent", info::DESKTOP_BROWSER_USER_AGENT),
    ];
    let response = http::post_json(&format!("{BASE}/{endpoint}?prettyPrint=false"), &body, &headers).await?;
    match response.code {
        200 => {}
        400 | 404 => return Err(user_error("error_ytm_not_found")),
        429 => return Err(user_error("error_ytm_rate_limited")),
        code => return Err(UserError(tf("error_ytm_http", &[&code])).into()),
    }
    serde_json::from_str(&response.body).map_err(|_| user_error("error_ytm_unexpected"))
}

async fn browse(id: &str) -> anyhow::Result<Value> {
    post("browse", "pt", json!({ "browseId": id })).await
}

/// `params` of music.youtube.com's search chips ("Músicas", "Vídeos"…).
async fn search_page(query: &str, kind: SearchKind) -> anyhow::Result<Value> {
    let params = match kind {
        SearchKind::Songs => "EgWKAQIIAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
        SearchKind::Videos => "EgWKAQIQAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
        SearchKind::Artists => "EgWKAQIgAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D",
        SearchKind::Podcasts => "EgWKAQJQAWoQEBEQEBAEEAMQBRAJEAoQFQ%3D%3D",
    };
    post("search", "pt", json!({ "query": query, "params": params })).await
}

/// Songs like `video`'s, as the catalog's radio plays after it; the first is the song itself.
pub async fn radio(video: &str) -> anyhow::Result<Vec<RemoteSong>> {
    let body = json!({ "videoId": video, "playlistId": format!("RDAMVM{video}"), "isAudioOnly": true });
    Ok(panel_items(&post("next", "pt", body).await?))
}

/// Search limited to songs (official audio) or to videos.
pub async fn search(query: &str, kind: SearchKind) -> anyhow::Result<Vec<RemoteSong>> {
    Ok(items(&search_page(query, kind).await?))
}

pub async fn search_artists(query: &str) -> anyhow::Result<Vec<RemoteArtist>> {
    Ok(artist_rows(&search_page(query, SearchKind::Artists).await?))
}

/// Albums, and singles and EPs, named in `query`; the subtitle says the kind, artist and year.
pub async fn search_albums(query: &str) -> anyhow::Result<Vec<RemoteAlbum>> {
    let body = json!({ "query": query, "params": "EgWKAQIYAWoQEAMQBBAJEAoQBRAREBAQFQ%3D%3D" });
    Ok(album_rows(&post("search", "pt", body).await?))
}

pub async fn artist(id: &str) -> anyhow::Result<RemoteArtistPage> {
    artist_page(&browse(id).await?).ok_or_else(|| user_error("error_ytm_unexpected"))
}

pub async fn album(id: &str) -> anyhow::Result<RemoteAlbumPage> {
    let mut page = album_page(&browse(id).await?).ok_or_else(|| user_error("error_ytm_unexpected"))?;
    page.tracks.iter_mut().for_each(|t| t.album_id = Some(id.to_string()));
    Ok(page)
}

/// First page of songs of a playlist page, such as an artist's full top songs.
pub async fn playlist_songs(id: &str) -> anyhow::Result<Vec<RemoteSong>> {
    Ok(items(&browse(id).await?))
}

/// A public playlist by its id (as in share links), up to `max_pages` pages.
pub async fn playlist(id: &str, max_pages: usize) -> anyhow::Result<RemotePlaylist> {
    let mut page = browse(&format!("VL{id}")).await?;
    let (title, owner, thumbnail) = header(&page).ok_or_else(|| user_error("error_youtube_playlist_not_found"))?;
    let (mut songs, mut rows, mut pages) = (Vec::new(), 0, 1);
    loop {
        let found = find_all(&page, "musicResponsiveListItemRenderer");
        rows += found.len();
        songs.extend(found.into_iter().filter_map(item));
        let token = continuation(&page);
        if token.is_none() || pages >= max_pages {
            return Ok(RemotePlaylist { title, owner, thumbnail, skipped: rows - songs.len(), songs, truncated: token.is_some() });
        }
        page = post("browse", "pt", json!({ "continuation": token })).await?;
        pages += 1;
    }
}

/// The song or video, or None when it does not exist.
pub async fn song(video: &str) -> anyhow::Result<Option<RemoteSong>> {
    Ok(panel_items(&post("next", "pt", json!({ "videoId": video })).await?).into_iter().find(|s| s.video_id == video))
}

pub async fn genres(language: &str) -> anyhow::Result<Vec<RemoteGenre>> {
    Ok(genre_tiles(&post("browse", language, json!({ "browseId": "FEmusic_moods_and_genres" })).await?))
}

pub async fn charts(country: &str, language: &str) -> anyhow::Result<RemoteCharts> {
    let body = json!({ "browseId": "FEmusic_charts", "formData": { "selectedValues": [country] } });
    Ok(chart_shelves(&post("browse", language, body).await?))
}

pub async fn search_podcasts(query: &str) -> anyhow::Result<Vec<RemotePodcast>> {
    Ok(show_rows(&search_page(query, SearchKind::Podcasts).await?))
}

/// YouTube Music's "Programas famosos" (top shows) page.
pub async fn popular_podcasts() -> anyhow::Result<Vec<RemotePodcast>> {
    Ok(show_cards(&browse("FEmusic_top_non_music_audio_shows").await?))
}

pub async fn podcast(id: &str) -> anyhow::Result<RemotePodcastPage> {
    show_page(id, &browse(id).await?).ok_or_else(|| user_error("error_ytm_unexpected"))
}

/// Older episodes, and the token of the next batch.
pub async fn more_episodes(token: &str) -> anyhow::Result<(Vec<RemoteEpisode>, Option<String>)> {
    let page = post("browse", "pt", json!({ "continuation": token })).await?;
    Ok((episodes(&page), continuation(&page)))
}

// ---- Reading the responses ----

fn text_of(v: &Value, pointer: &str) -> Option<String> {
    v.pointer(pointer).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string)
}

fn list<'a>(v: &'a Value, pointer: &str) -> &'a [Value] {
    v.pointer(pointer).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// Every value stored under `key` below `v`, in document order, without going into matches.
fn find_all<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    fn walk<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| if k == key { out.push(v) } else { walk(v, key, out) }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, key, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, key, &mut out);
    out
}

/// First text stored under `key` anywhere below `v`.
fn deep_text(v: &Value, key: &str) -> Option<String> {
    find_all(v, key).into_iter().find_map(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string)
}

fn runs_text(runs: &[Value]) -> String {
    let text: String = runs.iter().filter_map(|r| r["text"].as_str()).collect();
    text.replace('\u{a0}', " ").trim().to_string()
}

/// [`runs_text`] of the runs at `pointer`, None when empty.
fn line(v: &Value, pointer: &str) -> Option<String> {
    Some(runs_text(list(v, pointer))).filter(|t| !t.is_empty())
}

fn page_type(endpoint: &Value) -> Option<&str> {
    endpoint.pointer("/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")?.as_str()
}

fn run_page_type(run: &Value) -> Option<&str> {
    page_type(run.pointer("/navigationEndpoint/browseEndpoint")?)
}

/// The id a card or row opens, when it opens a page of `kind`.
fn opens(v: &Value, kind: &str) -> Option<String> {
    let endpoint = v.pointer("/navigationEndpoint/browseEndpoint")?;
    (page_type(endpoint) == Some(kind)).then(|| text_of(endpoint, "/browseId"))?
}

fn columns(row: &Value) -> Vec<&[Value]> {
    list(row, "/flexColumns").iter().map(|c| list(c, "/musicResponsiveListItemFlexColumnRenderer/text/runs")).collect()
}

fn is_duration(text: &str) -> bool {
    let parts: Vec<&str> = text.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts.iter().enumerate().all(|(i, p)| p.bytes().all(|b| b.is_ascii_digit()) && if i == 0 { (1..=2).contains(&p.len()) } else { p.len() == 2 })
}

fn parse_clock(text: &str) -> i64 {
    text.split(':').fold(0, |acc, part| acc * 60 + part.parse::<i64>().unwrap_or(0)) * 1000
}

/// Largest thumbnail, asking Google's image server for a 544 px square when it can resize.
fn thumbnail(v: Option<&Value>) -> Option<String> {
    static SIZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=w\d+-h\d+").unwrap());
    static SQUARE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=s\d+$").unwrap());
    let url = largest(v)?;
    Some(SQUARE.replace(&SIZE.replace(&url, "=w544-h544"), "=s544").into_owned())
}

fn largest(v: Option<&Value>) -> Option<String> {
    text_of(find_all(v?, "thumbnails").last()?.as_array()?.last()?, "/url")
}

/// Artist text without links, e.g. "Vários artistas • 2024": the part before the first bullet.
fn unlinked_artists(runs: &[Value]) -> Vec<String> {
    runs.iter()
        .filter_map(|r| r["text"].as_str().map(str::trim))
        .take_while(|t| *t != "•")
        .filter(|t| !t.is_empty() && !["&", ",", "e", "and", "y", "x"].contains(&t.to_lowercase().as_str()) && !is_duration(t))
        .map(str::to_string)
        .collect()
}

/// What a byline such as "Artist • Album • Year" says, with the pages it links.
#[derive(Default)]
struct Credits {
    artists: Vec<String>,
    artist_ids: Vec<(String, String)>,
    album: Option<String>,
    album_id: Option<String>,
}

fn credits<'a>(runs: impl Iterator<Item = &'a Value> + Clone, fallback: &[Value]) -> Credits {
    let text = |r: &Value| r["text"].as_str().map(str::to_string);
    let artists: Vec<String> = runs.clone().filter(|r| matches!(run_page_type(r), Some(ARTIST | CHANNEL))).filter_map(text).collect();
    let album = runs.clone().find(|r| run_page_type(r) == Some(ALBUM));
    Credits {
        artists: if artists.is_empty() { unlinked_artists(fallback) } else { artists },
        artist_ids: runs.filter_map(|r| Some((text(r)?, opens(r, ARTIST)?))).collect(),
        album: album.and_then(text),
        album_id: album.and_then(|r| opens(r, ALBUM)),
    }
}

const OFFICIAL_AUDIO: &str = "MUSIC_VIDEO_TYPE_ATV";
const USER_UPLOAD: &str = "MUSIC_VIDEO_TYPE_UGC";

fn items(response: &Value) -> Vec<RemoteSong> {
    find_all(response, "musicResponsiveListItemRenderer").into_iter().filter_map(item).collect()
}

fn item(row: &Value) -> Option<RemoteSong> {
    let columns = columns(row);
    let title = Some(runs_text(columns.first()?)).filter(|t| !t.is_empty())?;
    let video_id = text_of(row, "/playlistItemData/videoId")
        .or_else(|| columns[0].iter().find_map(|r| text_of(r, "/navigationEndpoint/watchEndpoint/videoId")))
        .or_else(|| deep_text(row.get("overlay")?, "videoId"))?;
    let runs = columns[1..].iter().flat_map(|c| c.iter());
    let credits = credits(runs.clone(), columns.get(1).copied().unwrap_or_default());
    let fixed = list(row, "/fixedColumns").iter().flat_map(|c| list(c, "/musicResponsiveListItemFixedColumnRenderer/text/runs"));
    let duration = fixed.chain(runs).filter_map(|r| r["text"].as_str().map(str::trim)).find(|t| is_duration(t));
    let kind = deep_text(row, "musicVideoType");
    Some(RemoteSong {
        video_id,
        title,
        artists: credits.artists,
        artist_ids: credits.artist_ids,
        album: credits.album,
        album_id: credits.album_id,
        duration_ms: duration.map(parse_clock),
        thumbnail: thumbnail(row.get("thumbnail")),
        is_song: kind.as_deref() == Some(OFFICIAL_AUDIO),
        is_upload: kind.as_deref() == Some(USER_UPLOAD),
    })
}

/// Songs of a watch queue (`next`): the radio after a song, or the one song of a video link.
fn panel_items(response: &Value) -> Vec<RemoteSong> {
    let mut seen = HashSet::new();
    find_all(response, "playlistPanelVideoRenderer")
        .into_iter()
        .filter_map(|node| {
            let byline = list(node, "/longBylineText/runs");
            let credits = credits(byline.iter(), byline);
            let kind = node.get("navigationEndpoint").and_then(|n| deep_text(n, "musicVideoType"));
            Some(RemoteSong {
                video_id: text_of(node, "/videoId")?,
                title: line(node, "/title/runs")?,
                artists: credits.artists,
                artist_ids: credits.artist_ids,
                album: credits.album,
                album_id: credits.album_id,
                duration_ms: text_of(node, "/lengthText/runs/0/text").filter(|t| is_duration(t.trim())).map(|t| parse_clock(t.trim())),
                thumbnail: thumbnail(node.get("thumbnail")),
                is_song: kind.as_deref() == Some(OFFICIAL_AUDIO),
                is_upload: kind.as_deref() == Some(USER_UPLOAD),
            })
        })
        .filter(|s| seen.insert(s.video_id.clone()))
        .collect()
}

fn header(response: &Value) -> Option<(String, Option<String>, Option<String>)> {
    let h = *find_all(response, "musicResponsiveHeaderRenderer")
        .first()
        .or(find_all(response, "musicDetailHeaderRenderer").first())?;
    Some((line(h, "/title/runs")?, line(h, "/straplineTextOne/runs"), thumbnail(h.get("thumbnail"))))
}

/// Token for the next page, if there is one.
fn continuation(response: &Value) -> Option<String> {
    find_all(response, "continuationCommand")
        .into_iter()
        .find_map(|v| text_of(v, "/token"))
        .or_else(|| find_all(response, "nextContinuationData").into_iter().find_map(|v| text_of(v, "/continuation")))
}

fn artist_rows(response: &Value) -> Vec<RemoteArtist> {
    find_all(response, "musicResponsiveListItemRenderer")
        .into_iter()
        .filter_map(|row| {
            let columns = columns(row);
            // "Artista • 3,88 mi ouvintes mensais": keep what follows the kind.
            let detail: Vec<&str> = columns
                .get(1)
                .copied()
                .unwrap_or_default()
                .iter()
                .filter_map(|r| r["text"].as_str().map(str::trim))
                .filter(|t| !t.is_empty() && *t != "•")
                .skip(1)
                .collect();
            Some(RemoteArtist {
                browse_id: opens(row, ARTIST)?,
                name: Some(runs_text(columns.first()?)).filter(|t| !t.is_empty())?,
                thumbnail: thumbnail(row.get("thumbnail")),
                subtitle: Some(detail.join(" • ")).filter(|d| !d.is_empty()),
            })
        })
        .collect()
}

fn album_rows(response: &Value) -> Vec<RemoteAlbum> {
    find_all(response, "musicResponsiveListItemRenderer")
        .into_iter()
        .filter_map(|row| {
            let columns = columns(row);
            Some(RemoteAlbum {
                browse_id: opens(row, ALBUM)?,
                title: Some(runs_text(columns.first()?)).filter(|t| !t.is_empty())?,
                subtitle: columns.get(1).map(|c| runs_text(c)).unwrap_or_default(),
                thumbnail: thumbnail(row.get("thumbnail")),
            })
        })
        .collect()
}

fn card_title(card: &Value) -> Option<String> {
    line(card, "/title/runs")
}

fn artist_page(response: &Value) -> Option<RemoteArtistPage> {
    let h = response.get("header")?;
    let h = h.get("musicImmersiveHeaderRenderer").or_else(|| h.get("musicVisualHeaderRenderer"))?;
    let sections = find_all(response, "sectionListRenderer").first().map(|s| list(s, "/contents")).unwrap_or_default();
    let songs = sections.iter().find_map(|s| s.get("musicShelfRenderer"));
    let (mut shelves, mut related) = (Vec::new(), Vec::new());
    for shelf in sections.iter().filter_map(|s| s.get("musicCarouselShelfRenderer")) {
        let title = line(shelf, "/header/musicCarouselShelfBasicHeaderRenderer/title/runs").unwrap_or_default();
        let cards: Vec<&Value> = list(shelf, "/contents").iter().filter_map(|c| c.get("musicTwoRowItemRenderer")).collect();
        let albums: Vec<RemoteAlbum> = cards
            .iter()
            .filter_map(|c| {
                Some(RemoteAlbum {
                    browse_id: opens(c, ALBUM)?,
                    title: card_title(c)?,
                    subtitle: line(c, "/subtitle/runs").unwrap_or_default(),
                    thumbnail: thumbnail(c.get("thumbnailRenderer")),
                })
            })
            .collect();
        let artists: Vec<RemoteArtist> = cards
            .iter()
            .filter_map(|c| {
                Some(RemoteArtist {
                    browse_id: opens(c, ARTIST)?,
                    name: card_title(c)?,
                    thumbnail: thumbnail(c.get("thumbnailRenderer")),
                    subtitle: line(c, "/subtitle/runs"),
                })
            })
            .collect();
        if !albums.is_empty() && albums.len() == cards.len() {
            shelves.push((title, albums));
        } else if !artists.is_empty() && artists.len() == cards.len() && related.is_empty() {
            related = artists;
        }
    }
    static SIZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=w\d+-h\d+").unwrap());
    Some(RemoteArtistPage {
        name: line(h, "/title/runs")?,
        banner: largest(h.get("thumbnail")).map(|url| SIZE.replace(&url, "=w1200-h500").into_owned()),
        listeners: line(h, "/monthlyListenerCount/runs"),
        top_songs: songs.map(items).unwrap_or_default(),
        top_songs_browse_id: songs
            .and_then(|s| list(s, "/title/runs").iter().find_map(|r| text_of(r, "/navigationEndpoint/browseEndpoint/browseId"))),
        shelves,
        related,
    })
}

fn album_page(response: &Value) -> Option<RemoteAlbumPage> {
    let h = *find_all(response, "musicResponsiveHeaderRenderer").first()?;
    let title = line(h, "/title/runs")?;
    let artist = line(h, "/straplineTextOne/runs");
    let cover = thumbnail(h.get("thumbnail"));
    // Album rows leave out the cover, and the artist when it is the album's.
    let tracks = items(response)
        .into_iter()
        .map(|mut t| {
            if t.artists.is_empty() {
                t.artists.extend(artist.clone());
            }
            t.album = t.album.or_else(|| Some(title.clone()));
            t.thumbnail = t.thumbnail.or_else(|| cover.clone());
            t
        })
        .collect();
    Some(RemoteAlbumPage {
        artist_browse_id: list(h, "/straplineTextOne/runs").iter().find_map(|r| opens(r, ARTIST)),
        kind: line(h, "/subtitle/runs"),
        meta: line(h, "/secondSubtitle/runs"),
        thumbnail: cover,
        title,
        artist,
        tracks,
    })
}

/// The genres, without the moods ("Party", "Focus") that come first: the second grid.
fn genre_tiles(response: &Value) -> Vec<RemoteGenre> {
    let mut grids: Vec<Vec<RemoteGenre>> = find_all(response, "gridRenderer")
        .into_iter()
        .map(|grid| {
            list(grid, "/items")
                .iter()
                .filter_map(|i| {
                    let button = i.get("musicNavigationButtonRenderer")?;
                    text_of(button, "/clickCommand/browseEndpoint/params")?;
                    Some(RemoteGenre {
                        title: text_of(button, "/buttonText/runs/0/text")?.trim().to_string(),
                        color: button.pointer("/solid/leftStripeColor").and_then(Value::as_i64).map(|c| c as u32 & 0xFF_FFFF),
                    })
                })
                .collect()
        })
        .filter(|g: &Vec<_>| !g.is_empty())
        .collect();
    match grids.len() {
        0 => Vec::new(),
        1 => grids.remove(0),
        _ => grids.remove(1),
    }
}

fn chart_shelves(response: &Value) -> RemoteCharts {
    let (mut playlists, mut artists) = (Vec::<RemoteChart>::new(), Vec::<RemoteArtist>::new());
    for content in find_all(response, "musicCarouselShelfRenderer").into_iter().flat_map(|s| list(s, "/contents")) {
        let chart = content.get("musicTwoRowItemRenderer").and_then(|card| {
            Some(RemoteChart {
                browse_id: opens(card, PLAYLIST).filter(|id| id.starts_with("VL"))?,
                title: card_title(card)?,
                thumbnail: thumbnail(card.get("thumbnailRenderer")),
            })
        });
        if let Some(chart) = chart.filter(|c| playlists.iter().all(|p| p.browse_id != c.browse_id)) {
            playlists.push(chart);
        }
        let artist = content.get("musicResponsiveListItemRenderer").and_then(|row| {
            let columns = columns(row);
            Some(RemoteArtist {
                browse_id: opens(row, ARTIST)?,
                name: Some(runs_text(columns.first()?)).filter(|t| !t.is_empty())?,
                thumbnail: thumbnail(row.get("thumbnail")),
                subtitle: columns.get(1).map(|c| runs_text(c)).filter(|t| !t.is_empty()),
            })
        });
        if let Some(artist) = artist.filter(|a| artists.iter().all(|x| x.browse_id != a.browse_id)) {
            artists.push(artist);
        }
    }
    RemoteCharts { playlists, artists }
}

fn distinct_shows(shows: impl Iterator<Item = RemotePodcast>) -> Vec<RemotePodcast> {
    let mut seen = HashSet::new();
    shows.filter(|s| seen.insert(s.browse_id.clone())).collect()
}

/// Shows of a search limited to podcasts; episodes and channels are left out.
fn show_rows(response: &Value) -> Vec<RemotePodcast> {
    distinct_shows(find_all(response, "musicResponsiveListItemRenderer").into_iter().filter_map(|row| {
        let columns = columns(row);
        let author = columns.get(1).and_then(|c| {
            c.iter()
                .filter_map(|r| r["text"].as_str().map(str::trim))
                .rfind(|t| !t.is_empty() && *t != "•" && !t.eq_ignore_ascii_case("podcast"))
        });
        Some(RemotePodcast {
            browse_id: opens(row, SHOW)?,
            title: Some(runs_text(columns.first()?)).filter(|t| !t.is_empty())?,
            author: author.map(str::to_string),
            thumbnail: thumbnail(row.get("thumbnail")),
        })
    }))
}

fn show_cards(response: &Value) -> Vec<RemotePodcast> {
    distinct_shows(find_all(response, "musicTwoRowItemRenderer").into_iter().filter_map(|card| {
        Some(RemotePodcast {
            browse_id: opens(card, SHOW)?,
            title: card_title(card)?,
            author: line(card, "/subtitle/runs"),
            thumbnail: thumbnail(card.get("thumbnailRenderer")),
        })
    }))
}

fn show_page(id: &str, response: &Value) -> Option<RemotePodcastPage> {
    let h = *find_all(response, "musicResponsiveHeaderRenderer").first()?;
    let description = h.get("description").and_then(|d| find_all(d, "description").into_iter().find_map(|n| line(n, "/runs")));
    Some(RemotePodcastPage {
        podcast: RemotePodcast {
            browse_id: id.to_string(),
            title: line(h, "/title/runs")?,
            author: line(h, "/straplineTextOne/runs"),
            thumbnail: thumbnail(h.get("thumbnail")),
        },
        description,
        episodes: episodes(response),
        more: continuation(response),
    })
}

fn episodes(response: &Value) -> Vec<RemoteEpisode> {
    let mut seen = HashSet::new();
    find_all(response, "musicMultiRowListItemRenderer")
        .into_iter()
        .filter_map(|node| {
            let spoken: Vec<&str> = list(node, "/playbackProgress/musicPlaybackProgressRenderer/durationText/runs")
                .iter()
                .filter_map(|r| r["text"].as_str())
                .collect();
            Some(RemoteEpisode {
                video_id: text_of(node, "/onTap/watchEndpoint/videoId")?,
                title: line(node, "/title/runs")?,
                description: line(node, "/description/runs"),
                published: line(node, "/subtitle/runs"),
                duration_ms: parse_spoken_duration(&spoken.join(" ")),
                thumbnail: thumbnail(node.get("thumbnail")),
            })
        })
        .filter(|e| seen.insert(e.video_id.clone()))
        .collect()
}

/// "2 h 43 min", "2 hr 43 min", "58 min", "45 s", as YouTube Music writes them.
fn parse_spoken_duration(text: &str) -> Option<i64> {
    static PARTS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [r"(\d+)\s*h(?:rs?|ours?|oras?)?\b", r"(\d+)\s*min", r"(\d+)\s*s\b"].map(|p| Regex::new(p).unwrap())
    });
    let value = |i: usize| PARTS[i].captures(text).and_then(|c| c[1].parse::<i64>().ok()).unwrap_or(0);
    Some((value(0) * 3600 + value(1) * 60 + value(2)) * 1000).filter(|ms| *ms > 0)
}

// ---- From the catalog to the library ----

/// Official audio has clean fields; other videos need artist and title read from the title.
pub fn to_track(song: &RemoteSong, provider: Provider, album: Option<String>) -> ImportedTrack {
    let (artist, title) = if song.is_song {
        let line = song.artist_line();
        (if line.is_empty() { "Artista desconhecido".into() } else { line }, song.title.clone())
    } else {
        parse_video_title(&song.title, &song.artist_line())
    };
    ImportedTrack {
        title,
        artist,
        album: album.or_else(|| song.album.clone()),
        duration_ms: song.duration_ms,
        provider: Some(provider),
        external_id: Some(song.video_id.clone()),
        artwork: song.thumbnail.clone(),
    }
}

/// Turns a YouTube video title and channel into artist and song title. YouTube has no artist
/// field, so this follows the conventions most music uploads use.
fn parse_video_title(video: &str, channel: &str) -> (String, String) {
    let channel = channel.trim();
    // Auto-generated "Artist - Topic" channels carry clean song titles.
    if let Some(artist) = channel.strip_suffix(" - Topic") {
        return (artist.trim().to_string(), clean_video_title(video));
    }
    let title = video.split(" | ").next().unwrap_or(video).trim();
    for separator in [" - ", " – ", " — "] {
        if let Some((artist, song)) = title.split_once(separator) {
            let song = clean_video_title(song);
            if !artist.trim().is_empty() && !song.is_empty() {
                return (artist.trim().to_string(), song);
            }
        }
    }
    let artist = channel.strip_suffix("VEVO").unwrap_or(channel).trim();
    let song = clean_video_title(title);
    (
        if artist.is_empty() { "Artista desconhecido".into() } else { artist.to_string() },
        if song.is_empty() { video.trim().to_string() } else { song },
    )
}

/// Drops "(Official Video)", "[Lyrics]" and similar, keeping "(feat. X)" or "(Remix)".
fn clean_video_title(text: &str) -> String {
    static BRACKETED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[(\[【]([^)\]】]*)[)\]】]").unwrap());
    static NOISE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(official|oficial|video|vídeo|audio|áudio|lyrics?|letra|visuali[sz]er|clipe|mv|hd|4k|hq)\b").unwrap()
    });
    let kept = BRACKETED.replace_all(text, |c: &regex::Captures| if NOISE.is_match(&c[1]) { String::new() } else { c[0].to_string() });
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_video_titles() {
        let parse = |t, c| parse_video_title(t, c);
        assert_eq!(parse("Djavan - Samurai (Official Video)", "x"), ("Djavan".into(), "Samurai".into()));
        assert_eq!(parse("Samurai", "Djavan - Topic"), ("Djavan".into(), "Samurai".into()));
        assert_eq!(parse("Halo [Lyrics]", "BeyoncéVEVO"), ("Beyoncé".into(), "Halo".into()));
        assert_eq!(clean_video_title("Song (feat. X) (Remix) [HD]"), "Song (feat. X) (Remix)");
    }

    #[test]
    fn reads_durations() {
        assert_eq!(parse_clock("1:02:03"), 3_723_000);
        assert!(is_duration("3:45") && !is_duration("2024") && !is_duration("3:4"));
        assert_eq!(parse_spoken_duration("2 h 43 min"), Some(9_780_000));
        assert_eq!(parse_spoken_duration("45 s"), Some(45_000));
        assert_eq!(parse_spoken_duration(""), None);
    }

    #[test]
    fn reads_a_song_row() {
        let row = json!({
            "playlistItemData": { "videoId": "abc" },
            "flexColumns": [
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Samurai" }] } } },
                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Djavan" }, { "text": " • " }, { "text": "Luz" }, { "text": " • " }, { "text": "5:09" }] } } }
            ],
            "thumbnail": { "thumbnails": [{ "url": "https://x/y=w60-h60-l90" }] }
        });
        let song = item(&row).unwrap();
        assert_eq!((song.title.as_str(), song.artists.as_slice()), ("Samurai", &["Djavan".to_string()][..]));
        assert_eq!(song.duration_ms, Some(309_000));
        assert!(!song.is_upload);
        assert_eq!(song.thumbnail.unwrap(), "https://x/y=w544-h544-l90");
    }

    #[test]
    fn tells_uploads_from_official_videos() {
        let row = |kind: &str| {
            json!({
                "playlistItemData": { "videoId": "abc" },
                "overlay": { "watchEndpoint": { "watchEndpointMusicConfig": { "musicVideoType": kind } } },
                "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Samurai" }] } } }]
            })
        };
        let kinds = |kind| item(&row(kind)).map(|s| (s.is_song, s.is_upload)).unwrap();
        assert_eq!(kinds("MUSIC_VIDEO_TYPE_ATV"), (true, false));
        assert_eq!(kinds("MUSIC_VIDEO_TYPE_OMV"), (false, false));
        assert_eq!(kinds("MUSIC_VIDEO_TYPE_UGC"), (false, true));
    }

    /// Asks the real service; run with `cargo test -- --ignored` to see whether it changed.
    #[tokio::test]
    #[ignore]
    async fn live_catalog() {
        let songs = search("djavan samurai", SearchKind::Songs).await.unwrap();
        assert!(songs[0].is_song && songs[0].duration_ms.is_some() && songs[0].thumbnail.is_some(), "{:?}", songs[0]);
        assert!(songs[0].album_id.is_some() && !songs[0].artist_ids.is_empty(), "{:?}", songs[0]);
        assert!(search_albums("djavan luz").await.unwrap().iter().any(|a| a.title == "Luz"));
        assert!(radio(&songs[0].video_id).await.unwrap().len() > 10);
        let artists = search_artists("djavan").await.unwrap();
        let page = artist(&artists[0].browse_id).await.unwrap();
        assert!(!page.top_songs.is_empty() && !page.shelves.is_empty() && !page.related.is_empty());
        let album_page = album(&page.shelves[0].1[0].browse_id).await.unwrap();
        assert!(!album_page.tracks.is_empty());
        assert!(genres("pt").await.unwrap().len() > 5);
        let charts = charts("BR", "pt").await.unwrap();
        assert!(!charts.playlists.is_empty() && !charts.artists.is_empty());
        let shows = popular_podcasts().await.unwrap();
        assert!(!podcast(&shows[0].browse_id).await.unwrap().episodes.is_empty());
        assert!(!search_podcasts("ciência").await.unwrap().is_empty());
    }
}
