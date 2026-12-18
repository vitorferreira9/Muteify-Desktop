//! Which song was asked for. The search takes care of how it was spelled; this compares what it
//! found with what was said.

use crate::core::text::text_key;
use crate::data::matching::core_title;
use crate::model::RemoteSong;

/// How alike two words are to be the same one, as names are often misheard.
const SAME: f32 = 0.6;

/// What to search for: all that was said, and the same without its first word, usually a verb.
pub fn searches(said: &str) -> (String, String) {
    let key = text_key(said);
    let rest = key.split_once(' ').map(|(_, rest)| rest.to_string()).unwrap_or_default();
    (key, rest)
}

/// The place among `songs`, the likeliest first, of the one that sounds most like what was said.
pub fn meant(said: &str, songs: &[RemoteSong]) -> Option<usize> {
    let key = text_key(said);
    let words: Vec<&str> = key.split(' ').collect();
    let mut best: Option<(usize, f32)> = None;
    for (i, song) in songs.iter().enumerate() {
        let artist = song.artists.iter().map(|a| heard(&text_key(a), &words)).fold(0.0, f32::max);
        let score = heard(&core_title(&song.title), &words) + artist;
        if best.is_none_or(|(_, b)| score > b + 0.01) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| i)
}

/// How much of `name` is among the `words` said, 0 to 1, by its letters.
fn heard(name: &str, words: &[&str]) -> f32 {
    let (mut found, mut all) = (0.0, 0.0);
    for word in name.split(' ') {
        let letters = word.chars().count() as f32;
        // A letter alone says nothing, but a number tells part 1 from part 2.
        if letters < 2.0 && word.parse::<u8>().is_err() {
            continue;
        }
        let closest = words.iter().map(|w| alike(word, w)).fold(0.0, f32::max);
        all += letters;
        found += if closest >= SAME { closest * letters } else { 0.0 };
    }
    if all > 0.0 { found / all } else { 0.0 }
}

/// 1 for equal texts, less for each letter to change, down to 0.
fn alike(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 0.0;
    }
    // Levenshtein's distance, one row at a time.
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = i;
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let changed = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    1.0 - row[b.len()] as f32 / longest as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_with_and_without_the_verb() {
        assert_eq!(searches("Toca Saturno do BIN."), ("toca saturno do bin".into(), "saturno do bin".into()));
        assert_eq!(searches("Evidências"), ("evidencias".into(), String::new()));
    }

    #[test]
    fn picks_what_sounds_like_the_request() {
        let song = |title: &str, artist: &str| RemoteSong { title: title.into(), artists: vec![artist.into()], ..Default::default() };
        let songs = [
            song("Vida Louca", "Neo Beats"),
            song("Vida Loka, Pt. 1", "Racionais Mc's"),
            song("Vida Loka, Pt. 2", "Racionais Mc's"),
            song("Vida Eterna", "Liberdade Condicional Rap"),
            song("Até Que Durou", "Péricles"),
        ];
        assert_eq!(meant("Vida louca racionais.", &songs), Some(1));
        assert_eq!(meant("Toca Vida Luka parte 2 Racionais MC", &songs), Some(2));
        assert_eq!(meant("Vizaloca dos racionais", &songs), Some(1));
        assert_eq!(meant("Toca uma música do Péricles", &songs), Some(4));
        assert_eq!(meant("Vida louca", &songs), Some(0));
        assert_eq!(meant("nada", &[]), None);
    }
}
