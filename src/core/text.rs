//! Keys that compare names and songs, and how durations are written.

use regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use super::strings::{plural, t, tf};

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

/// Normalized key for matching names: lower case, no accents, punctuation collapsed to single
/// spaces. "Beyoncé - Halo!" and "beyonce halo" give the same key.
pub fn text_key(value: &str) -> String {
    let plain: String = value.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase();
    plain.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

static TITLE_EXTRAS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\s*[(\[](?:part\.|feat\.?|ft\.?|with|com|ao vivo|live|remaster)[^)\]]*[)\]]"));
static TITLE_SUFFIX: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\s+-\s+(?:ao vivo|live|remaster).*$"));
static ARTIST_SEPARATORS: LazyLock<Regex> = LazyLock::new(|| re(r"(?i),|&| feat\.? | ft\.? "));

fn or(text: &str, fallback: &str) -> String {
    let text = text.trim();
    if text.is_empty() { fallback } else { text }.to_string()
}

/// "Samurai (part. Stevie Wonder)" and "Um Amor Puro - Ao Vivo" become the plain song name.
pub fn clean_title(title: &str) -> String {
    or(&TITLE_SUFFIX.replace(&TITLE_EXTRAS.replace_all(title, ""), ""), title)
}

/// First name of "A, B & C" or "A feat. B"; duos such as "Jorge e Mateus" stay whole.
pub fn first_artist(artist: &str) -> String {
    or(ARTIST_SEPARATORS.split(artist).next().unwrap_or_default(), artist)
}

/// The song's name alone, for telling apart versions of one song: "Halo (Ao Vivo)" is "halo".
pub fn title_key(title: &str) -> String {
    text_key(&clean_title(title))
}

/// The same song whatever its source or version. Used wherever songs are deduplicated.
pub fn song_key(title: &str, artist: &str) -> String {
    format!("{}|{}", title_key(title), text_key(&first_artist(artist)))
}

/// 3:05, or 1:02:09 past one hour.
pub fn duration(millis: i64) -> String {
    let total = millis / 1000;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// A playlist's total length, rounded to minutes: "19 min", "2 h 05 min".
pub fn total_duration(millis: i64) -> String {
    let minutes = (millis + 30_000) / 60_000;
    if minutes >= 60 {
        tf("duration_hours_minutes", &[&(minutes / 60), &(minutes % 60)])
    } else {
        tf("duration_minutes", &[&minutes])
    }
}

/// The names in "A, B", one by one; "Tyler, The Creator" is one name.
pub fn artists(line: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for part in line.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match names.last_mut() {
            Some(last) if part.to_lowercase().starts_with("the ") => last.push_str(&format!(", {part}")),
            _ => names.push(part.to_string()),
        }
    }
    names
}

/// "jan.", in the language shown.
fn month(number: u32) -> String {
    t("months_short").split(',').nth(number.saturating_sub(1) as usize).unwrap_or_default().to_string()
}

/// The day of a moment, here: "8 de nov. de 2026".
pub fn day(millis: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(at) = Local.timestamp_millis_opt(millis).single() else { return String::new() };
    tf("date_day", &[&at.day(), &month(at.month()), &at.year()])
}

/// A written date to the day: "2026-12-18" is "18 de dez. de 2026".
pub fn written_day(date: &str) -> String {
    use chrono::{Datelike, NaiveDate};
    let Ok(at) = date.parse::<NaiveDate>() else { return date.to_string() };
    tf("date_day", &[&at.day(), &month(at.month()), &at.year()])
}

/// A release date, to the month: "2000-01-31" is "jan. de 2000", and "2000" stays.
pub fn released(date: &str) -> String {
    let mut parts = date.split('-');
    let year = parts.next().unwrap_or_default();
    match parts.next().and_then(|m| m.parse().ok()) {
        Some(number) => tf("date_month", &[&month(number), &year]),
        None => year.to_string(),
    }
}

/// Joins the parts that are present with " · ": "Djavan · 3:45".
pub fn meta_line(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.trim().is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

pub fn song_count(count: i64) -> String {
    plural("song_count", count)
}

/// "1.2 GB", "340 MB", in the thousands Android's `Formatter` uses.
pub fn file_size(bytes: i64) -> String {
    let decimal = |v: f64, unit: &str| {
        let text = if v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") };
        let text = if super::strings::code() == "pt" { text.replace('.', ",") } else { text };
        format!("{text} {unit}")
    };
    match bytes as f64 {
        b if b >= 1e9 => decimal(b / 1e9, "GB"),
        b if b >= 1e6 => decimal(b / 1e6, "MB"),
        b if b >= 1e3 => decimal(b / 1e3, "kB"),
        b => format!("{b} B"),
    }
}

const MOSAIC_PREFIX: &str = "mosaic:";

/// Cover for a playlist from its first tracks' covers: four distinct ones make a 2 × 2 mosaic,
/// stored as one string; fewer use the first.
pub fn playlist_cover_from(covers: &[String]) -> Option<String> {
    let mut distinct: Vec<&str> = Vec::new();
    for c in covers {
        if !distinct.contains(&c.as_str()) {
            distinct.push(c);
        }
    }
    if distinct.len() >= 4 {
        Some(format!("{MOSAIC_PREFIX}{}", distinct[..4].join("\n")))
    } else {
        distinct.first().map(|c| c.to_string())
    }
}

/// The four covers of a mosaic made by [`playlist_cover_from`], or None for a plain image URL.
pub fn mosaic_urls(cover: &str) -> Option<Vec<String>> {
    let urls: Vec<String> = cover.strip_prefix(MOSAIC_PREFIX)?.split('\n').map(str::to_string).collect();
    (urls.len() == 4).then_some(urls)
}

/// `String.hashCode()` of the JVM, so generated covers get the same gradient as on the phone.
pub fn java_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

/// Initials of up to two words; those that start with a symbol or emoji are skipped.
pub fn initials(text: &str) -> String {
    let letters: String = text
        .split([' ', '-', '_'])
        .filter_map(|w| w.chars().next().filter(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if letters.is_empty() { "♪".into() } else { letters }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(text_key("Beyoncé - Halo!"), "beyonce halo");
        assert_eq!(clean_title("Samurai (part. Stevie Wonder)"), "Samurai");
        assert_eq!(clean_title("Um Amor Puro - Ao Vivo"), "Um Amor Puro");
        assert_eq!(first_artist("Jorge e Mateus"), "Jorge e Mateus");
        assert_eq!(song_key("Halo (Ao Vivo)", "Beyoncé, X"), song_key("halo", "Beyonce"));
    }

    #[test]
    fn writes_durations() {
        assert_eq!(duration(185_000), "3:05");
        assert_eq!(duration(3_729_000), "1:02:09");
    }

    #[test]
    fn splits_artists() {
        assert_eq!(artists("BK,\u{a0}FYE, JXNV$"), ["BK", "FYE", "JXNV$"]);
        assert_eq!(artists("Tyler, The Creator, Kali Uchis"), ["Tyler, The Creator", "Kali Uchis"]);
    }

    #[test]
    fn writes_release_dates() {
        assert_eq!(released("2000"), "2000");
        assert!(released("2000-01-31").contains("2000"));
        assert_eq!(t("months_short").split(',').count(), 12);
    }

    #[test]
    fn covers_and_initials() {
        let covers: Vec<String> = ["a", "b", "a", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(mosaic_urls(&playlist_cover_from(&covers).unwrap()).unwrap(), ["a", "b", "c", "d"]);
        assert_eq!(playlist_cover_from(&covers[..3]).unwrap(), "a");
        assert_eq!(initials("MPB 🇧🇷"), "M");
        assert_eq!(java_hash("playlist-1"), "playlist-1".bytes().fold(0i32, |h, b| h.wrapping_mul(31).wrapping_add(b as i32)));
    }
}
