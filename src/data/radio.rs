//! Songs from the online catalog beyond the library: autoplay (the radio after the current
//! song), the Home mixes, an artist's popular songs, what to add to a playlist and the other
//! versions of a song. They stay out of the library until they actually play.

use futures_util::future::join_all;
use rand::seq::SliceRandom;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use super::library::Library;
use super::matching::{artist_names, core_title, has_word, search_query, similarity, Matching};
use super::youtube;
use crate::core::text::{self, text_key};
use crate::model::*;
use crate::player::queue::QueueItem;

pub struct Radio {
    library: Library,
    matching: Arc<Matching>,
    /// Full details of the suggestions handed out, by video id, for saving them later.
    pending: Mutex<HashMap<String, ImportedTrack>>,
}

impl Radio {
    pub fn new(matching: Arc<Matching>) -> Arc<Self> {
        Arc::new(Self { library: matching.library().clone(), matching, pending: Mutex::default() })
    }

    /// Songs like `video`'s, as items not yet in the library.
    pub async fn related(&self, video: &str) -> anyhow::Result<Vec<QueueItem>> {
        Ok(youtube::radio(video).await?.iter().map(|s| QueueItem { suggested: true, ..self.queue_item(s, false) }).collect())
    }

    /// A mix: `seed` (a library song) and then its YouTube Music radio. Empty when the seed
    /// has no video on YouTube Music.
    pub async fn mix(&self, seed: QueueItem) -> anyhow::Result<Vec<QueueItem>> {
        let Some(video) = self.matching.video_for(seed.track_id, &[]).await? else { return Ok(Vec::new()) };
        let rest = youtube::radio(&video).await?;
        let mut queue = vec![seed];
        queue.extend(rest.iter().filter(|s| s.video_id != video).map(|s| self.queue_item(s, false)));
        Ok(queue)
    }


    /// Catalog songs as a queue; each joins the library when it plays.
    pub fn queue_items(&self, songs: &[RemoteSong]) -> Vec<QueueItem> {
        songs.iter().map(|s| self.queue_item(s, false)).collect()
    }

    /// With `exact_version`, the song is saved as its own track, never merged into another.
    pub fn queue_item(&self, song: &RemoteSong, exact_version: bool) -> QueueItem {
        let track = to_imported(song);
        let item = QueueItem {
            video_id: Some(song.video_id.clone()),
            exact_version,
            ..QueueItem::new(0, &track.title, &track.artist, track.artwork.clone(), track.duration_ms)
        };
        self.pending.lock().unwrap().insert(song.video_id.clone(), track);
        item
    }

    /// Saves a song of the catalog in the library when its turn comes; returns its track id.
    pub fn track_id_for(&self, item: &QueueItem) -> anyhow::Result<i64> {
        let video = item.video_id.clone().ok_or_else(|| anyhow::anyhow!("suggestion without a video"))?;
        let track = self.pending.lock().unwrap().remove(&video).unwrap_or_else(|| ImportedTrack {
            title: item.title.clone(),
            artist: item.artist.clone(),
            album: None,
            duration_ms: item.duration_ms,
            provider: Some(Provider::YouTubeMusic),
            external_id: Some(video),
            artwork: item.artwork.clone(),
        });
        Ok(self.library.track_id_for(&track, item.exact_version)?)
    }

    /// Up to ten songs to add to a playlist: a mix of the radios of a few of its songs, without
    /// the ones it holds or those in `skip` (song keys already shown). Each call picks other
    /// seeds, so a refresh brings other songs.
    pub async fn suggestions(&self, tracks: &[Track], skip: &HashSet<String>) -> Vec<RemoteSong> {
        let mut exclude = keys(tracks);
        exclude.extend(skip.iter().cloned());
        let mut ids: Vec<i64> = tracks.iter().map(|t| t.id).collect::<HashSet<_>>().into_iter().collect();
        ids.shuffle(&mut rand::rng());
        let radios = join_all(ids.into_iter().take(5).map(|id| async move {
            let video = self.matching.video_for(id, &[]).await.ok().flatten()?;
            let mut songs = youtube::radio(&video).await.ok()?;
            songs.retain(|s| s.video_id != video);
            songs.shuffle(&mut rand::rng());
            Some(songs)
        }))
        .await;
        let radios: Vec<Vec<RemoteSong>> = radios.into_iter().flatten().collect();
        interleave(&radios, exclude).into_iter().take(SUGGESTIONS).collect()
    }

    /// YouTube Music songs for `query`, the ones already in `tracks` left out.
    pub async fn search_to_add(&self, query: &str, tracks: &[Track]) -> anyhow::Result<Vec<RemoteSong>> {
        let mut seen = keys(tracks);
        let found = youtube::search(query, SearchKind::Songs).await?;
        Ok(found.into_iter().filter(|s| seen.insert(song_key(s))).take(SUGGESTIONS).collect())
    }
}

const SUGGESTIONS: usize = 10;

fn keys(tracks: &[Track]) -> HashSet<String> {
    tracks.iter().map(|t| text::song_key(&t.title, &t.artist)).collect()
}

/// How a song of the catalog is saved.
pub fn to_imported(song: &RemoteSong) -> ImportedTrack {
    youtube::to_track(song, Provider::YouTubeMusic, None)
}

/// [`text::song_key`] of `song` as it would be saved, so it compares with the library's.
pub fn song_key(song: &RemoteSong) -> String {
    let track = to_imported(song);
    text::song_key(&track.title, &track.artist)
}

/// Takes from each radio in turn, so the mix leans on no single song.
fn interleave(radios: &[Vec<RemoteSong>], mut seen: HashSet<String>) -> Vec<RemoteSong> {
    let longest = radios.iter().map(Vec::len).max().unwrap_or(0);
    (0..longest)
        .flat_map(|i| radios.iter().filter_map(move |r| r.get(i)))
        .filter(|s| seen.insert(song_key(s)))
        .cloned()
        .collect()
}

// ---- Other versions of a song ----

/// What sets a version of a song apart from the studio recording, in the order shown.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum VersionKind {
    Studio,
    Video,
    Live,
    Acoustic,
    Remix,
    Instrumental,
    Cover,
}

/// The studio recording, its video, live and acoustic takes, remixes, instrumentals and covers.
pub async fn versions(title: &str, artist: &str) -> anyhow::Result<Vec<(RemoteSong, VersionKind)>> {
    let query = search_query(title, artist);
    let (songs, videos) = tokio::join!(youtube::search(&query, SearchKind::Songs), youtube::search(&query, SearchKind::Videos));
    // Videos only add live takes and clips: the list still shows when they fail.
    let mut all = songs?;
    all.extend(videos.unwrap_or_default());
    Ok(pick_versions(title, artist, all))
}

/// What users uploaded for `query`: covers, live takes and songs never released officially.
pub async fn uploads(query: &str) -> anyhow::Result<Vec<RemoteSong>> {
    Ok(pick_uploads(query, youtube::search(query, SearchKind::Videos).await?))
}

/// The uploads whose title or channel holds most words of `query` first, else in the order given.
fn pick_uploads(query: &str, candidates: Vec<RemoteSong>) -> Vec<RemoteSong> {
    let key = text_key(query);
    let words: HashSet<&str> = key.split_whitespace().collect();
    let mut seen = HashSet::new();
    let mut found: Vec<_> = candidates.into_iter().filter(|s| s.is_upload && seen.insert(s.video_id.clone())).collect();
    found.sort_by_cached_key(|s| {
        let text = text_key(&format!("{} {}", s.title, s.artist_line()));
        std::cmp::Reverse(words.iter().filter(|w| has_word(&text, w)).count())
    });
    found
}

/// Same song, not a lyric video, no repeats: the artist's own first, then by kind.
fn pick_versions(title: &str, artist: &str, candidates: Vec<RemoteSong>) -> Vec<(RemoteSong, VersionKind)> {
    let core = core_title(title);
    let artists = artist_names(artist);
    let mut seen = HashSet::new();
    let mut found: Vec<_> = candidates
        .into_iter()
        .filter(|s| seen.insert(s.video_id.clone()))
        .filter(|s| similarity(&core, &core_title(&s.title)) >= 0.6)
        .filter(|s| !has_any(&version_text(s), &["lyric", "lyrics", "letra", "legendado", "traducao"]))
        .map(|s| {
            let kind = kind_of(&s, &artists);
            (s, kind)
        })
        .collect();
    found.sort_by_key(|(s, kind)| (by_others(s, &artists), *kind));
    found.truncate(30);
    found
}

fn kind_of(song: &RemoteSong, artists: &[String]) -> VersionKind {
    let text = version_text(song);
    let has = |words: &[&str]| has_any(&text, words);
    if has(&["remix", "mix", "sped up", "slowed", "nightcore", "8d", "reverb", "mashup"]) {
        VersionKind::Remix
    } else if has(&["instrumental", "karaoke", "playback"]) {
        VersionKind::Instrumental
    } else if has(&["acoustic", "acustico", "unplugged", "voz e violao"]) {
        VersionKind::Acoustic
    } else if has(&["live", "ao vivo", "en vivo", "en directo"]) {
        VersionKind::Live
    } else if by_others(song, artists) {
        VersionKind::Cover
    } else if !song.is_song {
        VersionKind::Video
    } else {
        VersionKind::Studio
    }
}

/// None of `artists` is credited: someone else's recording.
fn by_others(song: &RemoteSong, artists: &[String]) -> bool {
    let found: Vec<String> = song.artists.iter().flat_map(|a| artist_names(a)).collect();
    !artists.is_empty() && !found.is_empty() && !found.iter().any(|a| artists.contains(a))
}

fn version_text(song: &RemoteSong) -> String {
    text_key(&format!("{} {}", song.title, song.album.as_deref().unwrap_or_default()))
}

fn has_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| has_word(text, w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str, artist: &str) -> RemoteSong {
        RemoteSong {
            video_id: id.into(),
            title: title.into(),
            artists: vec![artist.into()],
            album: None,
            duration_ms: None,
            thumbnail: None,
            is_song: true,
            ..Default::default()
        }
    }

    #[test]
    fn uploads_closest_to_the_query_come_first() {
        let upload = |id: &str, title: &str| RemoteSong { is_song: false, is_upload: true, ..song(id, title, "Canal") };
        let found = pick_uploads(
            "Rogério Som preciso desabafar",
            vec![
                upload("other", "ROGÉRIO SOM - Saudades"),
                song("official", "Preciso Desabafar", "Rogerio Som"),
                upload("same", "Rogerio Som - Preciso Desabafar"),
                upload("same", "Rogerio Som - Preciso Desabafar"),
            ],
        );
        assert_eq!(found.iter().map(|s| s.video_id.as_str()).collect::<Vec<_>>(), ["same", "other"]);
    }

    #[test]
    fn mixes_radios_in_turn() {
        let radios = vec![vec![song("1", "A", "x"), song("2", "B", "x")], vec![song("3", "C", "x"), song("4", "A", "x")]];
        let ids: Vec<String> = interleave(&radios, HashSet::from([text::song_key("C", "x")])).into_iter().map(|s| s.video_id).collect();
        assert_eq!(ids, ["1", "2"]);
    }

    #[test]
    fn sorts_versions() {
        let found = pick_versions(
            "Halo",
            "Beyoncé",
            vec![song("c", "Halo", "Outra"), song("l", "Halo (Ao Vivo)", "Beyoncé"), song("s", "Halo", "Beyoncé"),
                song("y", "Halo (Lyrics)", "Beyoncé"), song("o", "Crazy in Love", "Beyoncé")],
        );
        let kinds: Vec<_> = found.iter().map(|(s, k)| (s.video_id.as_str(), *k)).collect();
        assert_eq!(kinds, [("s", VersionKind::Studio), ("l", VersionKind::Live), ("c", VersionKind::Cover)]);
    }
}
