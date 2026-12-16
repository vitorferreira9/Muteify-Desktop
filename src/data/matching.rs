//! Finds each playlist track on YouTube Music and stores the video id. Tracks imported from
//! YouTube already are their own source. Results are kept per track, so a song shared by
//! several playlists is searched once.

use futures_util::future::join_all;
use regex::Regex;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::{watch, Semaphore};

use super::library::{Library, TrackSource};
use super::youtube;
use crate::core::text::text_key;
use crate::core::{now_ms, rt};
use crate::model::{Provider, RemoteSong, SearchKind};

/// Searches at once in the background. The song about to play does not wait for them.
const CONCURRENCY: usize = 3;
/// A miss older than this is searched again on the next run.
const MISS_TTL_MS: i64 = 12 * 3_600_000;

pub struct Matching {
    library: Library,
    background: Semaphore,
    /// Playlists being matched right now.
    active: watch::Sender<HashSet<i64>>,
}

impl Matching {
    pub fn new(library: Library) -> Arc<Self> {
        Arc::new(Self { library, background: Semaphore::new(CONCURRENCY), active: watch::Sender::default() })
    }
    pub fn library(&self) -> &Library {
        &self.library
    }
    pub fn active(&self) -> watch::Receiver<HashSet<i64>> {
        self.active.subscribe()
    }

    /// Starts matching in the background; a second call for the same playlist is ignored.
    pub fn match_playlist(self: &Arc<Self>, playlist: i64, retry_misses: bool) {
        if !self.active.send_if_modified(|a| a.insert(playlist)) {
            return;
        }
        let this = self.clone();
        rt::spawn(async move {
            if let Err(e) = this.run(playlist, retry_misses).await {
                log::warn!("matching playlist {playlist} failed: {e}");
            }
            this.active.send_modify(|a| {
                a.remove(&playlist);
            });
        });
    }

    async fn run(&self, playlist: i64, retry_misses: bool) -> rusqlite::Result<()> {
        let started = now_ms();
        // Misses are searched again when asked, and on their own once they are old: a song can
        // reach YouTube Music later, and a miss can be a hiccup.
        self.library.forget_misses(playlist, if retry_misses { i64::MAX } else { started - MISS_TTL_MS })?;
        join_all(self.library.unresolved(playlist)?.into_iter().map(|track| async move {
            let _permit = self.background.acquire().await;
            // A failed search stays unresolved for a later run.
            let _ = self.resolve(&track, &[]).await;
        }))
        .await;
        // Songs missed in this run get one more, slower try: with many searches at once
        // YouTube Music sometimes answers poorly, and a lone search finds them.
        let missed = self.library.recent_misses(playlist, started)?;
        if !missed.is_empty() {
            tokio::time::sleep(Duration::from_millis(1_500)).await;
            for track in missed {
                let _ = self.resolve(&track, &[]).await;
            }
        }
        Ok(())
    }

    /// Video to play for a track: the stored match, or a search right now. `exclude` lists
    /// videos that refused to play, so the next best one is found. None means YouTube Music has
    /// no match; a network or service failure is an error, never taken for a missing song.
    pub async fn video_for(&self, track_id: i64, exclude: &[String]) -> anyhow::Result<Option<String>> {
        if let Some(Some(video)) = self.library.stored_match(track_id)? {
            if !exclude.contains(&video) {
                return Ok(Some(video));
            }
        }
        match self.library.track_source(track_id)? {
            Some(track) => self.resolve(&track, exclude).await,
            None => Ok(None),
        }
    }

    async fn resolve(&self, track: &TrackSource, exclude: &[String]) -> anyhow::Result<Option<String>> {
        let own = track.external_id.as_ref().filter(|id| {
            matches!(track.provider, Some(Provider::YouTube | Provider::YouTubeMusic)) && !exclude.contains(id)
        });
        if let Some(id) = own {
            self.library.store_match(track.id, Some(id), 1.0)?;
            return Ok(Some(id.clone()));
        }
        let found = search(track, exclude).await.inspect_err(|e| {
            log::warn!("search failed for '{} - {}': {e}", track.artist, track.title);
        })?;
        match found {
            Some((song, score)) => {
                self.library.store_match(track.id, Some(&song.video_id), score)?;
                Ok(Some(song.video_id))
            }
            None => {
                self.library.store_match(track.id, None, 0.0)?;
                Ok(None)
            }
        }
    }
}

/// Official audio first; music videos only when no song is close enough.
async fn search(track: &TrackSource, exclude: &[String]) -> anyhow::Result<Option<(RemoteSong, f32)>> {
    let text = search_query(&track.title, &track.artist);
    let playable = |list: Vec<RemoteSong>| list.into_iter().filter(|s| !exclude.contains(&s.video_id)).collect::<Vec<_>>();
    let songs = youtube::search(&text, SearchKind::Songs).await?;
    let no_songs = songs.is_empty();
    if let Some(found) = best(track, playable(songs)) {
        return Ok(Some(found));
    }
    let videos = youtube::search(&text, SearchKind::Videos).await?;
    // YouTube Music has results for nearly any words; none at all is a throttled or broken
    // answer, not a missing song, so nothing is stored and a later run tries again.
    anyhow::ensure!(!(no_songs && videos.is_empty()), "no results for '{text}'");
    Ok(best(track, playable(videos)))
}

// ---- Scoring: title and artist must agree, the duration must be close when both are known,
// and versions the source does not mention (live, remix, cover…) are pushed down so the
// studio recording wins. ----

const ACCEPT: f32 = 0.72;
const VERSION_WORDS: [&str; 19] = [
    "live", "ao vivo", "en vivo", "acoustic", "acustico", "remix", "cover", "karaoke", "instrumental", "sped up",
    "slowed", "nightcore", "8d", "reverb", "lyric", "letra", "edit", "mashup", "medley",
];

fn best(track: &TrackSource, candidates: Vec<RemoteSong>) -> Option<(RemoteSong, f32)> {
    let mut top: Option<(RemoteSong, f32)> = None;
    for song in candidates {
        let score = score(track, &song);
        if score >= ACCEPT && top.as_ref().is_none_or(|(_, s)| score > *s) {
            top = Some((song, score));
        }
    }
    top
}

fn score(track: &TrackSource, c: &RemoteSong) -> f32 {
    let title = similarity(&core_title(&track.title), &core_title(&c.title));
    let artist = artist_score(&track.artist, c);
    let duration = duration_score(track.duration_ms, c.duration_ms);
    let source = text_key(&format!("{} {}", track.title, track.album.as_deref().unwrap_or_default()));
    let found = text_key(&format!("{} {}", c.title, c.album.as_deref().unwrap_or_default()));
    let unwanted = VERSION_WORDS.iter().filter(|w| has_word(&found, w) && !has_word(&source, w)).count();
    // Each signal can veto: a perfect title by the wrong artist is a different song.
    if title < 0.5 || artist < 0.5 || duration == 0.0 {
        return 0.0;
    }
    let bonus = if c.is_song { 0.05 } else { 0.0 };
    (0.45 * title + 0.30 * artist + 0.25 * duration - 0.30 * unwanted as f32 + bonus).clamp(0.0, 1.0)
}

/// "Song (feat. X) - Remastered 2011" and "Song" share the core "song".
pub fn core_title(title: &str) -> String {
    static TAILS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [r"\s*[(\[][^)\]]*[)\]]", r"(?i)\s+(feat\.?|ft\.?|featuring|part\.?|com)\s+.*$", r"\s+-\s+.*$"]
            .map(|p| Regex::new(p).unwrap())
    });
    let core = text_key(&TAILS.iter().fold(title.to_string(), |t, re| re.replace_all(&t, "").into_owned()));
    if core.is_empty() { text_key(title) } else { core }
}

pub fn artist_names(text: &str) -> Vec<String> {
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\s*(,|&|\be\b|\band\b|\bx\b|\bfeat\.?|\bft\.?|\bcom\b)\s*").unwrap());
    SPLIT.split(text).map(text_key).filter(|n| !n.is_empty()).collect()
}

/// Search text: primary artist plus core title, which finds the studio version first.
pub fn search_query(title: &str, artist: &str) -> String {
    let names = artist_names(artist);
    format!("{} {}", names.first().map_or(artist, String::as_str), core_title(title)).trim().to_string()
}

fn artist_score(artist: &str, c: &RemoteSong) -> f32 {
    let wanted = artist_names(artist);
    let Some(primary) = wanted.first() else { return 0.5 };
    let found: Vec<String> = c.artists.iter().flat_map(|a| artist_names(a)).collect();
    if found.is_empty() {
        // Uploads by fan channels: the artist may only appear in the video title.
        let title = text_key(&c.title);
        return if wanted.iter().any(|w| has_word(&title, w)) { 0.8 } else { 0.0 };
    }
    let closest = |name: &str| found.iter().map(|f| similarity(name, f)).fold(0.0, f32::max);
    let any = wanted.iter().map(|w| closest(w)).fold(0.0, f32::max);
    closest(primary).max(any * 0.85)
}

fn duration_score(wanted: Option<i64>, found: Option<i64>) -> f32 {
    let (Some(wanted), Some(found)) = (wanted, found) else { return 0.6 };
    match (wanted - found).abs() / 1000 {
        0..=3 => 1.0,
        4..=8 => 0.8,
        9..=20 => 0.4,
        _ => 0.0,
    }
}

/// Dice coefficient over words; equal strings score 1.
pub fn similarity(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let x: HashSet<&str> = a.split_whitespace().collect();
    let y: HashSet<&str> = b.split_whitespace().collect();
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    2.0 * x.intersection(&y).count() as f32 / (x.len() + y.len()) as f32
}

pub fn has_word(text: &str, word: &str) -> bool {
    format!(" {text} ").contains(&format!(" {word} "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str) -> TrackSource {
        TrackSource {
            id: 1,
            title: title.into(),
            artist: artist.into(),
            album: None,
            duration_ms: Some(200_000),
            provider: None,
            external_id: None,
        }
    }
    fn song(id: &str, title: &str, artist: &str, seconds: i64) -> RemoteSong {
        RemoteSong {
            video_id: id.into(),
            title: title.into(),
            artists: vec![artist.into()],
            album: None,
            duration_ms: Some(seconds * 1000),
            thumbnail: None,
            is_song: true,
            ..Default::default()
        }
    }

    #[test]
    fn prefers_the_studio_recording() {
        let found = best(
            &track("Halo", "Beyoncé"),
            vec![song("live", "Halo (Ao Vivo)", "Beyoncé", 201), song("studio", "Halo", "Beyoncé", 202)],
        );
        assert_eq!(found.unwrap().0.video_id, "studio");
    }

    #[test]
    fn refuses_other_artists_and_lengths() {
        assert!(best(&track("Halo", "Beyoncé"), vec![song("a", "Halo", "Depeche Mode", 200)]).is_none());
        assert!(best(&track("Halo", "Beyoncé"), vec![song("a", "Halo", "Beyoncé", 260)]).is_none());
    }

    #[test]
    fn accepts_a_version_the_source_names() {
        assert!(best(&track("Halo - Ao Vivo", "Beyoncé"), vec![song("a", "Halo (Ao Vivo)", "Beyoncé", 200)]).is_some());
    }

    #[test]
    fn writes_the_query() {
        assert_eq!(search_query("Samurai (feat. X) - Remastered", "Djavan & Stevie"), "djavan samurai");
    }
}
