//! What the source of a song leaves out: its album, release date and the pages of its album and
//! artists in the catalog. Album and date are looked up once per song, as a playlist opens, and
//! kept in the library.

use futures_util::future::join_all;
use regex::Regex;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use super::library::{Library, SongDetails, TrackSource};
use super::links;
use super::matching::{artist_names, core_title, search_query, similarity};
use super::youtube;
use crate::core::rt;
use crate::core::text::text_key;
use crate::model::{Provider, RemoteSong, SearchKind};

/// Songs looked up at once, and saved together.
const BATCH: usize = 6;
/// A song whose search failed is not asked for again before this.
const RETRY: Duration = Duration::from_secs(10 * 60);

pub struct Details {
    library: Library,
    tried: Mutex<HashMap<i64, Instant>>,
    /// Release years by album page, since songs of one album come together.
    years: Mutex<HashMap<String, Option<String>>>,
}

impl Details {
    pub fn new(library: Library) -> Arc<Self> {
        Arc::new(Self { library, tried: Mutex::default(), years: Mutex::default() })
    }

    /// Finds, in the background, what is missing about the songs `ids`.
    pub fn look_up(self: &Arc<Self>, ids: Vec<i64>) {
        let now = Instant::now();
        let ids: Vec<i64> = {
            let mut tried = self.tried.lock().unwrap();
            let mut due = |id: &i64| {
                let due = tried.get(id).is_none_or(|at| now.duration_since(*at) >= RETRY);
                if due {
                    tried.insert(*id, now);
                }
                due
            };
            ids.into_iter().filter(|id| due(id)).collect()
        };
        if ids.is_empty() {
            return;
        }
        let this = self.clone();
        rt::spawn(async move {
            if let Err(e) = this.run(&ids).await {
                log::warn!("could not keep song details: {e}");
            }
        });
    }

    async fn run(&self, ids: &[i64]) -> rusqlite::Result<()> {
        for group in self.library.without_details(ids)?.chunks(BATCH) {
            let answers = join_all(group.iter().map(|track| async move { (track.id, self.read(track).await) })).await;
            let found: Vec<(i64, SongDetails)> = answers.into_iter().filter_map(|(id, d)| Some((id, d.ok()?))).collect();
            // Offline, or asked too much: the rest waits for another time.
            if found.is_empty() {
                return Ok(());
            }
            self.library.store_details(&found)?;
        }
        Ok(())
    }

    async fn read(&self, track: &TrackSource) -> anyhow::Result<SongDetails> {
        if let (Some(Provider::Spotify), Some(id)) = (track.provider, &track.external_id) {
            if let Some(details) = links::spotify_details(id).await? {
                return Ok(details);
            }
        }
        let Some((id, title)) = album_of(&track.title, &track.artist, track.album.as_deref()).await? else {
            return Ok(SongDetails::default());
        };
        let known = self.years.lock().unwrap().get(&id).cloned();
        let released = match known {
            Some(year) => year,
            None => {
                let year = youtube::album(&id).await?.kind.as_deref().and_then(year_in);
                self.years.lock().unwrap().insert(id, year.clone());
                year
            }
        };
        Ok(SongDetails { album: Some(title), released })
    }
}

/// The year in "Álbum • 2000".
fn year_in(text: &str) -> Option<String> {
    static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:19|20)\d{2}\b").unwrap());
    YEAR.find(text).map(|m| m.as_str().to_string())
}

/// Id and title of the album page of a song; None when the catalog has no album for it.
/// `album` is its name, when known.
pub async fn album_of(title: &str, artist: &str, album: Option<&str>) -> anyhow::Result<Option<(String, String)>> {
    let songs = youtube::search(&search_query(title, artist), SearchKind::Songs).await?;
    let found = pick_album(&songs, title, artist, album);
    let Some(album) = album.filter(|a| !found.as_ref().is_some_and(|(_, title)| same_album(title, a))) else { return Ok(found) };
    // The song also came out elsewhere: its own album is looked for by name.
    let names = artist_names(artist);
    let query = format!("{} {album}", names.first().map_or(artist, String::as_str));
    let named = youtube::search_albums(&query).await?.into_iter().find(|a| {
        let about = text_key(&a.subtitle);
        same_album(&a.title, album) && names.iter().any(|n| about.contains(n.as_str()))
    });
    Ok(named.map(|a| (a.browse_id, a.title)).or(found))
}

fn same_album(a: &str, b: &str) -> bool {
    core_title(a) == core_title(b)
}

/// The album of the first of `songs` that is the song, one named `album` first.
fn pick_album(songs: &[RemoteSong], title: &str, artist: &str, album: Option<&str>) -> Option<(String, String)> {
    let (core, names) = (core_title(title), artist_names(artist));
    let found: Vec<(String, String)> = songs
        .iter()
        .filter(|s| similarity(&core, &core_title(&s.title)) >= 0.6)
        .filter(|s| s.artists.iter().flat_map(|a| artist_names(a)).any(|a| names.contains(&a)))
        .filter_map(|s| Some((s.album_id.clone()?, s.album.clone()?)))
        .collect();
    let named = album.and_then(|album| found.iter().find(|(_, title)| same_album(title, album)));
    named.or(found.first()).cloned()
}

/// Id and name of an artist's page. Names repeat, so the artist is first looked for among those
/// of the song `title`, where there is one.
pub async fn artist_of(name: &str, title: Option<&str>) -> anyhow::Result<Option<(String, String)>> {
    let key = text_key(name);
    if let Some(title) = title {
        let songs = youtube::search(&search_query(title, name), SearchKind::Songs).await?;
        if let Some((name, id)) = songs.into_iter().flat_map(|s| s.artist_ids).find(|(n, _)| text_key(n) == key) {
            return Ok(Some((id, name)));
        }
    }
    let artists = youtube::search_artists(name).await?;
    let exact = artists.iter().find(|a| text_key(&a.name) == key);
    let found = exact.or_else(|| artists.iter().find(|a| similarity(&text_key(&a.name), &key) >= 0.5));
    Ok(found.map(|a| (a.browse_id.clone(), a.name.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_album_of_the_song() {
        let song = |title: &str, artist: &str, album: &str| RemoteSong {
            title: title.into(),
            artists: vec![artist.into()],
            album: Some(album.into()),
            album_id: Some(format!("id-{album}")),
            ..Default::default()
        };
        let songs = [song("Samurai", "Outro", "Covers"), song("Samurai (Ao Vivo)", "Djavan", "Ao Vivo"), song("Samurai", "Djavan", "Luz")];
        let pick = |album| pick_album(&songs, "Samurai", "Djavan, Stevie Wonder", album).map(|(_, title)| title);
        assert_eq!(pick(Some("Luz (Remastered)")).as_deref(), Some("Luz"));
        assert_eq!(pick(None).as_deref(), Some("Ao Vivo"));
        assert_eq!(pick_album(&songs, "Oceano", "Djavan", None), None);
    }

    #[test]
    fn reads_the_year() {
        assert_eq!(year_in("Álbum • 2000").as_deref(), Some("2000"));
        assert_eq!(year_in("Single"), None);
    }

    #[tokio::test]
    #[ignore]
    async fn live_pages() {
        assert_eq!(album_of("Final Feliz", "Jorge Vercillo, Djavan", Some("Leve")).await.unwrap().unwrap().1, "Leve");
        assert_eq!(artist_of("BK", Some("Te Devo Nada")).await.unwrap().unwrap().1, "BK");
    }
}
