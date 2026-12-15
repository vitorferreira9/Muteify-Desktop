//! Lyrics from LRCLIB (lrclib.net): free, open and keyless, with synced (LRC) lyrics for most
//! popular songs. The chosen result is kept per track on disk, misses for a day, so a song's
//! lyrics are fetched once.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use crate::core::text::{clean_title, first_artist, text_key};
use crate::core::{http, info};

/// Lyrics for a song: timed lines (milliseconds, text) when available, otherwise plain text.
#[derive(Clone, PartialEq, Debug)]
pub enum Lyrics {
    Synced(Vec<(i64, String)>),
    Plain(String),
    Instrumental,
}

/// One LRCLIB result, also the cached form; [`Record::miss`] marks a song without lyrics.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    duration: Option<f64>,
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

fn filled(text: &Option<String>) -> Option<&str> {
    text.as_deref().filter(|t| !t.trim().is_empty())
}

impl Record {
    fn miss() -> Self {
        Self { duration: Some(-1.0), ..Default::default() }
    }
    fn lyrics(&self) -> Option<Lyrics> {
        if *self == Self::miss() {
            return None;
        }
        if self.instrumental {
            return Some(Lyrics::Instrumental);
        }
        let synced = filled(&self.synced_lyrics).map(parse_lrc).filter(|l| !l.is_empty()).map(Lyrics::Synced);
        synced.or_else(|| filled(&self.plain_lyrics).map(|t| Lyrics::Plain(t.trim().to_string())))
    }
}

pub struct LyricsStore {
    dir: PathBuf,
    /// Text lines per title and artist, so a refined search asks LRCLIB once.
    lines: Mutex<HashMap<String, Vec<String>>>,
}

impl LyricsStore {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Self { dir, lines: Mutex::default() }
    }

    /// Lyrics for a track, or None when LRCLIB has none (or cannot be reached).
    pub async fn for_track(&self, id: i64, title: &str, artist: &str, duration_ms: Option<i64>) -> Option<Lyrics> {
        let file = self.dir.join(format!("{id}.json"));
        if let Some(record) = read(&file) {
            return record.lyrics();
        }
        let record = fetch(title, artist, duration_ms).await?;
        if let Ok(text) = serde_json::to_string(&record) {
            let _ = std::fs::write(file, text);
        }
        record.lyrics()
    }

    /// Text lines of a song's lyrics, for matching a snippet the user typed.
    pub async fn lines_for(&self, title: &str, artist: &str, duration_ms: Option<i64>) -> Vec<String> {
        let key = text_key(&format!("{artist}|{title}"));
        if let Some(lines) = self.lines.lock().unwrap().get(&key) {
            return lines.clone();
        }
        let mut lines: Vec<String> = match fetch(title, artist, duration_ms).await.and_then(|r| r.lyrics()) {
            Some(Lyrics::Synced(lines)) => lines.into_iter().map(|(_, text)| text).collect(),
            Some(Lyrics::Plain(text)) => text.lines().map(str::to_string).collect(),
            _ => Vec::new(),
        };
        lines.retain(|l| !l.trim().is_empty());
        self.lines.lock().unwrap().insert(key, lines.clone());
        lines
    }
}

fn read(file: &std::path::Path) -> Option<Record> {
    let record: Record = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let age = file.metadata().ok()?.modified().ok()?.elapsed().unwrap_or_default();
    (record != Record::miss() || age < Duration::from_secs(86_400)).then_some(record)
}

async fn fetch(title: &str, artist: &str, duration_ms: Option<i64>) -> Option<Record> {
    let (name, artist) = (clean_title(title), first_artist(artist));
    let found = async {
        let exact = ask(&[("track_name", &name), ("artist_name", &artist)]).await?;
        if let Some(record) = best_for(exact, duration_ms) {
            return Ok(record);
        }
        let any = ask(&[("q", &format!("{artist} {name}"))]).await?;
        anyhow::Ok(best_for(any, duration_ms).unwrap_or_else(Record::miss))
    };
    // Offline or LRCLIB down: try again next time, nothing cached.
    found.await.inspect_err(|e| log::warn!("lyrics lookup failed for '{artist} - {title}': {e}")).ok()
}

async fn ask(query: &[(&str, &str)]) -> anyhow::Result<Vec<Record>> {
    let url = url::Url::parse_with_params("https://lrclib.net/api/search", query)?;
    let response = http::get(url.as_str(), &[("User-Agent", info::USER_AGENT)]).await?;
    Ok(if response.code == 200 { serde_json::from_str(&response.body)? } else { Vec::new() })
}

/// The result closest in length to the song, preferring synced lyrics; without a known length,
/// the first result with lyrics.
fn best_for(records: Vec<Record>, duration_ms: Option<i64>) -> Option<Record> {
    /// Versions further apart than this are probably another recording.
    const MAX_GAP: f64 = 8.0;
    let seconds = duration_ms.filter(|d| *d > 0).map(|d| d as f64 / 1000.0);
    let gap = |r: &Record| seconds.map_or(0.0, |s| r.duration.map_or(f64::MAX, |d| (d - s).abs()));
    records
        .into_iter()
        .filter(|r| r.instrumental || filled(&r.synced_lyrics).is_some() || filled(&r.plain_lyrics).is_some())
        .filter(|r| gap(r) <= MAX_GAP)
        .min_by(|a, b| {
            let key = |r: &Record| (filled(&r.synced_lyrics).is_none(), gap(r));
            key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal)
        })
}

/// Parses LRC text. A line may carry several timestamps (a repeated chorus); metadata tags
/// such as `[ar:...]` are skipped. Lines come back sorted by time.
fn parse_lrc(lrc: &str) -> Vec<(i64, String)> {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]").unwrap());
    let mut lines = Vec::new();
    for raw in lrc.lines() {
        let stamps: Vec<_> = STAMP.captures_iter(raw).collect();
        let (Some(first), Some(last)) = (stamps.first(), stamps.last()) else { continue };
        if first.get(0).unwrap().start() != 0 {
            continue;
        }
        let text = raw[last.get(0).unwrap().end()..].trim();
        for stamp in &stamps {
            let number = |i: usize| stamp.get(i).and_then(|m| m.as_str().parse::<i64>().ok()).unwrap_or(0);
            let scale = match stamp.get(3).map_or(0, |m| m.len()) {
                1 => 100,
                2 => 10,
                _ => 1,
            };
            lines.push((number(1) * 60_000 + number(2) * 1000 + number(3) * scale, text.to_string()));
        }
    }
    lines.sort_by_key(|(time, _)| *time);
    lines
}

/// Index of the line being sung at `position`, or None before the first one.
pub fn line_at(lines: &[(i64, String)], position: i64) -> Option<usize> {
    lines.partition_point(|(time, _)| *time <= position).checked_sub(1)
}

// ---- Finding a song by a line of it ----

/// The snippet itself, without a lead-in such as "aquela que fala".
pub fn snippet(query: &str) -> String {
    // "que" is required, so a line that starts with "tem" or "diz" is left alone.
    static LEAD_IN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:aquela|aquela musica|a musica|musica|uma|essa|esse)\s+)?que\s+(?:fala|diz|canta)\s+(?:assim\s+|que\s+)?")
            .unwrap()
    });
    let key = text_key(query);
    let text = LEAD_IN.replace(&key, "").trim().to_string();
    if text.is_empty() { key } else { text }
}

/// Four words or more read as a line of a song rather than a title or a name.
pub fn looks_like_lyrics(query: &str) -> bool {
    snippet(query).split_whitespace().count() >= 4
}

/// The one or two consecutive lines that hold most of the snippet's words, in any order
/// (people misremember a word or two). None under 75 %.
pub fn find_line(lines: &[String], query: &str) -> Option<String> {
    let text = snippet(query);
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return None;
    }
    let keyed: Vec<(&String, HashSet<String>)> = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| (l, text_key(l).split(' ').map(str::to_string).collect()))
        .collect();
    let mut best: Option<(String, f32)> = None;
    for span in 1..=2 {
        for window in keyed.windows(span) {
            let held = words.iter().filter(|w| window.iter().any(|(_, v)| v.contains(**w))).count();
            let coverage = held as f32 / words.len() as f32;
            // A shorter window wins a tie: it points at the line itself.
            if best.as_ref().is_none_or(|(_, c)| coverage > *c) {
                best = Some((window.iter().map(|(l, _)| l.trim()).collect::<Vec<_>>().join(" / "), coverage));
            }
        }
    }
    best.filter(|(_, c)| *c >= 0.75).map(|(line, _)| line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc() {
        let lines = parse_lrc("[ar:X]\n[00:12.50]dois\n[00:01.5][01:00]um\n");
        assert_eq!(lines, [(1_500, "um".to_string()), (12_500, "dois".into()), (60_000, "um".into())]);
        assert_eq!(line_at(&lines, 0), None);
        assert_eq!(line_at(&lines, 13_000), Some(1));
    }

    #[test]
    fn prefers_synced_and_close() {
        let record = |d: f64, synced: bool| Record {
            duration: Some(d),
            plain_lyrics: Some("x".into()),
            synced_lyrics: synced.then(|| "[00:01]x".into()),
            ..Default::default()
        };
        let found = best_for(vec![record(200.0, false), record(205.0, true), record(300.0, true)], Some(200_000));
        assert_eq!(found, Some(record(205.0, true)));
    }

    #[test]
    fn finds_a_line() {
        assert_eq!(snippet("aquela que fala o sol nasceu"), "o sol nasceu");
        assert!(looks_like_lyrics("o sol nasceu hoje") && !looks_like_lyrics("djavan samurai"));
        let lines = ["a lua sumiu".to_string(), "o sol nasceu hoje cedo".into()];
        assert_eq!(find_line(&lines, "o sol nasceu cedo"), Some("o sol nasceu hoje cedo".into()));
        assert_eq!(find_line(&lines, "nada parecido com isso"), None);
    }
}
