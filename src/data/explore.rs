//! What Home and Search show from outside the library: Spotify's charts, YouTube Music's genres
//! and charts by country, and the covers of the genre tiles. Pages are kept in memory for an
//! hour, so moving between tabs does not load them again.

use futures_util::future::join_all;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

use super::library::Library;
use super::{links, youtube};
use crate::core::{now_ms, strings::t};
use crate::model::*;

const TTL: Duration = Duration::from_secs(3600);

/// One of Spotify's public chart playlists shown on Home: (playlist id, title, subtitle key).
pub struct Chart {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
}

pub const CHARTS: [Chart; 5] = [
    Chart { id: "37i9dQZEVXbMXbN3EUUhlg", title: "Top 50 Brasil", subtitle: "chart_most_played_brazil" },
    Chart { id: "37i9dQZF1DX0FOF1IUWK1W", title: "Top Brasil", subtitle: "chart_hits_now" },
    Chart { id: "37i9dQZEVXbMDoHDwVN2tF", title: "Top 50 Global", subtitle: "chart_most_played_world" },
    Chart { id: "37i9dQZEVXbLRQDuF5jeBp", title: "Top 50 EUA", subtitle: "chart_most_played_usa" },
    Chart { id: "37i9dQZF1DXcBWIGoYBM5M", title: "Today's Top Hits", subtitle: "chart_international_hits" },
];

/// Countries YouTube Music has charts for.
pub const COUNTRIES: [&str; 68] = [
    "AE", "AR", "AT", "AU", "BE", "BO", "BR", "CA", "CH", "CL", "CO", "CR", "CZ", "DE", "DK", "DO", "EC", "EE", "EG",
    "ES", "FI", "FR", "GB", "GT", "HK", "HN", "HU", "ID", "IE", "IL", "IN", "IS", "IT", "JP", "KE", "KR", "LU", "MX",
    "MY", "NG", "NI", "NL", "NO", "NZ", "PA", "PE", "PH", "PL", "PT", "PY", "RO", "RS", "RU", "SA", "SE", "SG", "SV",
    "TH", "TR", "TW", "TZ", "UA", "UG", "US", "UY", "VN", "ZA", "ZW",
];

/// Values by key, forgotten after [`TTL`].
struct Timed<T>(Mutex<HashMap<String, (Instant, T)>>);

impl<T: Clone> Timed<T> {
    fn new() -> Self {
        Self(Mutex::default())
    }
    async fn get<E>(&self, key: String, load: impl Future<Output = Result<T, E>>) -> Result<T, E> {
        if let Some((at, value)) = self.0.lock().unwrap().get(&key) {
            if at.elapsed() < TTL {
                return Ok(value.clone());
            }
        }
        let value = load.await?;
        self.0.lock().unwrap().insert(key, (Instant::now(), value.clone()));
        Ok(value)
    }
}

pub struct Explore {
    library: Library,
    chart_covers: Timed<Vec<Option<String>>>,
    genres: Timed<Vec<RemoteGenre>>,
    charts: Timed<RemoteCharts>,
    /// Cover of each genre's top song and when it was found; kept for a week on disk.
    covers: Mutex<HashMap<String, (String, i64)>>,
    covers_file: PathBuf,
    /// A grid opens a dozen tiles at once; a few searches at a time is enough.
    searches: Semaphore,
}

impl Explore {
    pub fn new(library: Library, covers_file: PathBuf) -> Self {
        let covers = std::fs::read_to_string(&covers_file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Self {
            library,
            chart_covers: Timed::new(),
            genres: Timed::new(),
            charts: Timed::new(),
            covers: Mutex::new(covers),
            covers_file,
            searches: Semaphore::new(3),
        }
    }

    /// Covers of [`CHARTS`], as Spotify currently has them; None where it failed.
    pub async fn chart_covers(&self) -> Vec<Option<String>> {
        let load = async {
            let covers = join_all(CHARTS.iter().map(|c| async { links::spotify_cover(c.id).await.ok().flatten() })).await;
            if covers.iter().any(Option::is_some) { Ok(covers) } else { Err(covers) }
        };
        self.chart_covers.get(String::new(), load).await.unwrap_or_else(|covers| covers)
    }

    /// Library id of one of [`CHARTS`]: the saved copy, or a new import.
    pub async fn open_spotify(&self, chart: &Chart) -> anyhow::Result<i64> {
        let url = format!("https://open.spotify.com/playlist/{}", chart.id);
        links::open(&self.library, &url, chart.title, &t("chart_description"), None).await
    }

    /// Library id of a country's chart: the saved copy, or a new import.
    pub async fn open(&self, chart: &RemoteChart) -> anyhow::Result<i64> {
        let id = chart.browse_id.trim_start_matches("VL");
        let url = format!("https://music.youtube.com/playlist?list={id}");
        links::open(&self.library, &url, &chart.title, &t("explore_chart_description"), chart.thumbnail.clone()).await
    }

    /// YouTube Music's genres named in `language`; a short built-in list when offline.
    pub async fn genres(&self, language: &str) -> Vec<RemoteGenre> {
        let load = async { youtube::genres(language).await.ok().filter(|g| !g.is_empty()).ok_or(()) };
        self.genres.get(language.to_string(), load).await.unwrap_or_else(|()| fallback_genres())
    }

    pub async fn charts(&self, country: &str, language: &str) -> anyhow::Result<RemoteCharts> {
        self.charts.get(format!("{country}:{language}"), youtube::charts(country, language)).await
    }

    /// The saved cover of a genre, even if old; None when none was found yet.
    pub fn cached_cover(&self, query: &str) -> Option<String> {
        self.covers.lock().unwrap().get(query).map(|(url, _)| url.clone())
    }

    /// The genre's cover, searched again when the saved one is older than a week.
    pub async fn genre_cover(&self, query: &str) -> Option<String> {
        let saved = self.covers.lock().unwrap().get(query).cloned();
        if let Some((url, at)) = &saved {
            if now_ms() - at < 7 * 86_400_000 {
                return Some(url.clone());
            }
        }
        let _permit = self.searches.acquire().await;
        let found = youtube::search(query, SearchKind::Songs).await.ok().and_then(|s| s.into_iter().find_map(|s| s.thumbnail));
        let Some(url) = found else { return saved.map(|(url, _)| url) };
        let mut covers = self.covers.lock().unwrap();
        covers.insert(query.to_string(), (url.clone(), now_ms()));
        if let Ok(text) = serde_json::to_string(&*covers) {
            let _ = std::fs::write(&self.covers_file, text);
        }
        Some(url)
    }
}

/// Built-in genres for when YouTube Music cannot be reached.
pub fn fallback_genres() -> Vec<RemoteGenre> {
    ["Pop", "Rock", "Hip-hop", "R&B", "Jazz", "K-Pop", "Reggae", "Metal", "Country", "Blues"]
        .map(str::to_string)
        .into_iter()
        .chain([t("genre_electronic"), t("genre_classical")])
        .map(|title| RemoteGenre { title, color: None })
        .collect()
}

/// The country of Windows when YouTube Music has charts for it.
pub fn device_country() -> Option<String> {
    let locale = sys_locale::get_locale()?;
    let country = locale.split(['-', '_']).next_back()?.to_uppercase();
    COUNTRIES.contains(&country.as_str()).then_some(country)
}

/// A country's name in the language of the system web view is the UI's to write; see
/// `Intl.DisplayNames` in `app.js`. This is the country chosen last, else the device's.
pub fn chosen_country(saved: Option<String>) -> String {
    saved.or_else(device_country).unwrap_or_else(|| youtube::GLOBAL_CHARTS.to_string())
}
