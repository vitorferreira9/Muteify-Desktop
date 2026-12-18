//! What each version of the app brought. It comes with the app, so it needs no internet: the
//! changelog Release Please writes, and its translation.

use regex::Regex;
use std::sync::LazyLock;

use super::updater::release_notes;
use crate::core::strings;

const CHANGELOG: &str = include_str!("../../CHANGELOG.md");
const PORTUGUESE: &str = include_str!("../../assets/news-pt.md");

#[derive(Clone, PartialEq, Debug)]
pub struct Version {
    pub version: String,
    /// As 2026-12-18; empty in a translation.
    pub date: String,
    pub groups: Vec<Group>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Group {
    /// The name of its title's text.
    pub title: &'static str,
    pub notes: Vec<String>,
}

/// Every version up to this one, latest first, in the app's language where it is translated.
pub fn versions() -> Vec<Version> {
    let mut versions = read(CHANGELOG);
    if strings::code() == "pt" {
        let mut translated = read(PORTUGUESE);
        for version in &mut versions {
            if let Some(at) = translated.iter().position(|t| t.version == version.version) {
                version.groups = translated.swap_remove(at).groups;
            }
        }
    }
    versions
}

fn read(markdown: &str) -> Vec<Version> {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[?(\d+\.\d+\.\d+)(?:.*\((\d{4}-\d{2}-\d{2})\))?").unwrap());
    let sections = format!("\n{markdown}").replace('\r', "");
    sections
        .split("\n## ")
        .skip(1)
        .filter_map(|section| {
            let found = HEADING.captures(section)?;
            let groups = section.split("\n### ").skip(1).map(|group| Group { title: title(group.lines().next().unwrap_or_default()), notes: release_notes(group).iter().map(|n| capital(n)).collect() });
            Some(Version {
                version: found[1].to_string(),
                date: found.get(2).map_or(String::new(), |d| d.as_str().to_string()),
                groups: groups.filter(|g| !g.notes.is_empty()).collect(),
            })
        })
        .collect()
}

/// The text for a heading of Release Please.
fn title(heading: &str) -> &'static str {
    match heading.trim() {
        "Features" => "news_features",
        "Bug Fixes" => "news_fixes",
        "Performance Improvements" => "news_performance",
        _ => "news_other",
    }
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_changelog() {
        let text = "# Changelog\r\n\r\n## [0.2.0](https://x/y) (2026-12-15)\r\n\r\n\r\n### Features\r\n\r\n* drag playlists ([805d596](https://x/805d5966b5))\r\n\r\n\r\n### Bug Fixes\r\n\r\n* one installer\r\n\r\n## 0.1.0 (2026-12-14)\r\n";
        let read = read(text);
        assert_eq!(read.len(), 2);
        assert_eq!((read[0].version.as_str(), read[0].date.as_str()), ("0.2.0", "2026-12-15"));
        assert_eq!(read[0].groups[0], Group { title: "news_features", notes: vec!["Drag playlists".into()] });
        assert_eq!(read[0].groups[1].title, "news_fixes");
        assert_eq!((read[1].version.as_str(), read[1].date.as_str()), ("0.1.0", "2026-12-14"));
    }

    #[test]
    fn the_files_of_the_app_are_readable() {
        let versions = read(CHANGELOG);
        assert!(versions.iter().any(|v| v.version == "0.1.0"));
        assert!(versions.iter().all(|v| !v.date.is_empty() && !v.groups.is_empty()));
        let translated = read(PORTUGUESE);
        assert!(translated.len() >= 11);
        // The same notes as the changelog, up to the last version translated with it.
        for version in versions {
            if let Some(other) = translated.iter().find(|t| t.version == version.version) {
                assert!(!other.groups.is_empty(), "{}", version.version);
            }
        }
    }
}
