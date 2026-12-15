//! Single entry point to the library on this computer. All data lives in the local database.

use rusqlite::{params, Connection, Result, Row};
use std::collections::HashSet;
use std::sync::Arc;

use crate::core::db::{first, rows, Db};
use crate::core::text::{playlist_cover_from, text_key};
use crate::core::{info, now_ms};
use crate::model::*;

/// `source_provider` of playlists made in Muteify.
const LOCAL_SOURCE: &str = "local";
const DAY_MS: i64 = 86_400_000;

const TRACK: &str = "SELECT t.id, t.title, t.artist_name, t.album_title, t.duration_ms, t.artwork_uri, \
    (f.track_id IS NOT NULL) FROM tracks t LEFT JOIN favorites f ON f.track_id = t.id";
const SUMMARY: &str = "SELECT p.id, p.name, p.description, p.artwork_uri, p.source_provider, p.pinned_at, p.folder_id, \
    COUNT(pt.track_id), COALESCE(SUM(t.duration_ms), 0) FROM playlists p \
    LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id LEFT JOIN tracks t ON t.id = pt.track_id";

fn track(r: &Row) -> Result<Track> {
    Ok(Track {
        id: r.get(0)?,
        title: r.get(1)?,
        artist: r.get(2)?,
        album: r.get(3)?,
        duration_ms: r.get(4)?,
        artwork: r.get(5)?,
        favorite: r.get(6)?,
    })
}

fn summary(r: &Row) -> Result<PlaylistSummary> {
    let source: String = r.get(4)?;
    let local = source == LOCAL_SOURCE;
    let pinned_at: Option<i64> = r.get(5)?;
    Ok(PlaylistSummary {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        artwork: r.get(3)?,
        source_label: match Provider::from_id(&source) {
            _ if local => info::NAME.to_string(),
            Some(provider) => provider.label().to_string(),
            None => source,
        },
        track_count: r.get(7)?,
        total_duration_ms: r.get(8)?,
        local,
        pinned: pinned_at.is_some(),
        pinned_at,
        folder_id: r.get(6)?,
    })
}

/// One row of a playlist as stored.
#[derive(Clone, PartialEq, Debug)]
struct Entry {
    track_id: i64,
    user_added: bool,
}

/// Result of a resync that changed the playlist; counts tracks, not positions.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SyncChange {
    pub added: usize,
    pub removed: usize,
}

impl SyncChange {
    fn between(before: &[i64], after: &[i64]) -> Self {
        let old: HashSet<_> = before.iter().collect();
        let new: HashSet<_> = after.iter().collect();
        Self { added: new.difference(&old).count(), removed: old.difference(&new).count() }
    }
}

/// What sharing a playlist needs: its name, its songs in order and, for an imported playlist
/// the user did not add songs to, the link it came from.
pub struct PlaylistForSharing {
    pub name: String,
    pub source_url: Option<String>,
    pub track_ids: Vec<i64>,
}

/// What a track's metadata gives the matcher.
#[derive(Clone, Debug)]
pub struct TrackSource {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub provider: Option<Provider>,
    pub external_id: Option<String>,
}

#[derive(Clone)]
pub struct Library {
    db: Arc<Db>,
}

impl Library {
    pub fn new(db: Arc<Db>) -> Self {
        Self { db }
    }

    pub fn playlists(&self) -> Result<Vec<PlaylistSummary>> {
        self.db.read(|c| rows(c, &format!("{SUMMARY} GROUP BY p.id ORDER BY p.updated_at DESC"), [], summary))
    }
    pub fn playlist(&self, id: i64) -> Result<Option<PlaylistSummary>> {
        self.db.read(|c| first(c, &format!("{SUMMARY} WHERE p.id = ? GROUP BY p.id"), [id], summary))
    }
    pub fn search_playlists(&self, query: &str) -> Result<Vec<PlaylistSummary>> {
        let sql = format!("{SUMMARY} WHERE p.name LIKE '%' || ? || '%' GROUP BY p.id ORDER BY p.name COLLATE NOCASE");
        self.db.read(|c| rows(c, &sql, [query.trim()], summary))
    }
    pub fn playlist_entries(&self, id: i64) -> Result<Vec<PlaylistEntry>> {
        let sql = "SELECT t.id, t.title, t.artist_name, t.album_title, t.duration_ms, t.artwork_uri, \
            (f.track_id IS NOT NULL), pt.user_added FROM playlist_tracks pt JOIN tracks t ON t.id = pt.track_id \
            LEFT JOIN favorites f ON f.track_id = t.id WHERE pt.playlist_id = ? ORDER BY pt.position";
        self.db.read(|c| rows(c, sql, [id], |r| Ok(PlaylistEntry { track: track(r)?, user_added: r.get(7)? })))
    }
    fn tracks(&self, tail: &str, params: impl rusqlite::Params) -> Result<Vec<Track>> {
        self.db.read(|c| rows(c, &format!("{TRACK} {tail}"), params, track))
    }
    pub fn track(&self, id: i64) -> Result<Option<Track>> {
        self.db.read(|c| first(c, &format!("{TRACK} WHERE t.id = ?"), [id], track))
    }
    pub fn recent_tracks(&self, limit: i64) -> Result<Vec<Track>> {
        self.tracks("ORDER BY t.added_at DESC, t.id DESC LIMIT ?", [limit])
    }
    pub fn favorites(&self) -> Result<Vec<Track>> {
        self.tracks("WHERE f.track_id IS NOT NULL ORDER BY f.added_at DESC", [])
    }
    pub fn album_tracks(&self, id: i64) -> Result<Vec<Track>> {
        self.tracks("WHERE t.album_id = ? ORDER BY t.id", [id])
    }
    /// Songs the user listened to, latest first, each once.
    pub fn recently_played(&self, limit: i64) -> Result<Vec<Track>> {
        self.tracks(
            "JOIN (SELECT track_id, MAX(played_at) AS last_played FROM playback_history GROUP BY track_id) h \
             ON h.track_id = t.id ORDER BY h.last_played DESC LIMIT ?",
            [limit],
        )
    }
    /// Songs matching `query` that are favorited or in a playlist.
    pub fn search_saved(&self, query: &str) -> Result<Vec<Track>> {
        self.tracks(
            "WHERE (t.title_key LIKE '%' || ?1 || '%' OR t.artist_key LIKE '%' || ?1 || '%') \
             AND (f.track_id IS NOT NULL OR EXISTS (SELECT 1 FROM playlist_tracks pt WHERE pt.track_id = t.id)) \
             ORDER BY t.title COLLATE NOCASE LIMIT 50",
            [text_key(query)],
        )
    }
    /// Songs matching `query` that were played but not kept, latest first.
    pub fn search_played(&self, query: &str) -> Result<Vec<Track>> {
        self.tracks(
            "JOIN (SELECT track_id, MAX(played_at) AS last_played FROM playback_history GROUP BY track_id) h \
             ON h.track_id = t.id WHERE (t.title_key LIKE '%' || ?1 || '%' OR t.artist_key LIKE '%' || ?1 || '%') \
             AND f.track_id IS NULL AND NOT EXISTS (SELECT 1 FROM playlist_tracks pt WHERE pt.track_id = t.id) \
             ORDER BY h.last_played DESC LIMIT 20",
            [text_key(query)],
        )
    }
    pub fn albums(&self) -> Result<Vec<AlbumSummary>> {
        let sql = "SELECT al.id, al.title, ar.name, COUNT(t.id), MAX(t.artwork_uri) FROM albums al \
            LEFT JOIN artists ar ON ar.id = al.artist_id JOIN tracks t ON t.album_id = al.id \
            GROUP BY al.id ORDER BY al.title COLLATE NOCASE";
        self.db.read(|c| {
            rows(c, sql, [], |r| {
                Ok(AlbumSummary { id: r.get(0)?, title: r.get(1)?, artist: r.get(2)?, track_count: r.get(3)?, artwork: r.get(4)? })
            })
        })
    }
    /// Artists to offer mixes of, favoring what was played in the last 30 days.
    pub fn mix_seeds(&self, limit: usize) -> Result<Vec<MixSeed>> {
        let sql = "SELECT a.id, a.name, \
            (SELECT COUNT(*) FROM playback_history h JOIN tracks ht ON ht.id = h.track_id \
             WHERE ht.artist_id = a.id AND h.played_at > ?1) AS plays, COUNT(t.id) AS track_count, \
            (SELECT st.id FROM tracks st WHERE st.artist_id = a.id ORDER BY \
             (SELECT COUNT(*) FROM playback_history sh WHERE sh.track_id = st.id) DESC, st.id LIMIT 1), \
            (SELECT st.artwork_uri FROM tracks st WHERE st.artist_id = a.id AND st.artwork_uri IS NOT NULL ORDER BY \
             (SELECT COUNT(*) FROM playback_history sh WHERE sh.track_id = st.id) DESC, st.id LIMIT 1) \
            FROM artists a JOIN tracks t ON t.artist_id = a.id GROUP BY a.id \
            ORDER BY plays DESC, track_count DESC, a.name COLLATE NOCASE LIMIT ?2";
        // Several artist rows can share a main artist ("A, B" and "A, C"): ask for more rows
        // and keep the most played one per main artist.
        let found = self.db.read(|c| {
            rows(c, sql, params![now_ms() - 30 * DAY_MS, limit as i64 * 3], |r| {
                let name: String = r.get(1)?;
                Ok(MixSeed { artist_id: r.get(0)?, artist: main_artist(&name), seed_track_id: r.get(4)?, artwork: r.get(5)? })
            })
        })?;
        let mut seen = HashSet::new();
        Ok(found.into_iter().filter(|m| seen.insert(m.artist.to_lowercase())).take(limit).collect())
    }
    pub fn most_played_playlists(&self, count: usize) -> Result<Vec<PlaylistSummary>> {
        let sql = "SELECT CAST(substr(source, 10) AS INTEGER) FROM playback_history \
            WHERE source LIKE 'playlist:%' AND played_at >= ? GROUP BY source ORDER BY COUNT(*) DESC, MAX(played_at) DESC LIMIT ?";
        let ids = self.db.read(|c| rows(c, sql, params![now_ms() - 30 * DAY_MS, count as i64], |r| r.get::<_, i64>(0)))?;
        Ok(most_played_first(&ids, self.playlists()?, count))
    }
    /// Records a listen: the history behind "Recently played" and the mixes.
    pub fn record_play(&self, track_id: i64, position_ms: i64, completed: bool, source: Option<&str>) -> Result<()> {
        self.db.write(|c| {
            c.execute(
                "INSERT INTO playback_history (track_id, played_at, position_ms, completed, source) VALUES (?, ?, ?, ?, ?)",
                params![track_id, now_ms(), position_ms, completed, source],
            )?;
            Ok(())
        })
    }

    fn run(&self, sql: &str, params: impl rusqlite::Params) -> Result<()> {
        self.db.write(|c| c.execute(sql, params).map(|_| ()))
    }
    pub fn folders(&self) -> Result<Vec<Folder>> {
        let sql = "SELECT f.id, f.name, f.pinned_at, (SELECT COUNT(*) FROM playlists p WHERE p.folder_id = f.id) \
            FROM playlist_folders f ORDER BY f.created_at DESC";
        self.db.read(|c| {
            rows(c, sql, [], |r| Ok(Folder { id: r.get(0)?, name: r.get(1)?, pinned_at: r.get(2)?, playlist_count: r.get(3)? }))
        })
    }
    pub fn create_folder(&self, name: &str) -> Result<()> {
        self.run("INSERT INTO playlist_folders (name, created_at) VALUES (?, ?)", params![name.trim(), now_ms()])
    }
    pub fn rename_folder(&self, id: i64, name: &str) -> Result<()> {
        self.run("UPDATE playlist_folders SET name = ? WHERE id = ?", params![name.trim(), id])
    }
    /// Deletes the folder; its playlists go back to the top level.
    pub fn delete_folder(&self, id: i64) -> Result<()> {
        self.db.write(|c| {
            c.execute("UPDATE playlists SET folder_id = NULL WHERE folder_id = ?", [id])?;
            c.execute("DELETE FROM playlist_folders WHERE id = ?", [id])?;
            Ok(())
        })
    }
    pub fn pin_folder(&self, id: i64, pinned: bool) -> Result<()> {
        self.run("UPDATE playlist_folders SET pinned_at = ? WHERE id = ?", params![pinned.then(now_ms), id])
    }
    pub fn pin_playlist(&self, id: i64, pinned: bool) -> Result<()> {
        self.run("UPDATE playlists SET pinned_at = ? WHERE id = ?", params![pinned.then(now_ms), id])
    }
    /// Puts the playlist in a folder, or back at the top level when None.
    pub fn move_to_folder(&self, id: i64, folder: Option<i64>) -> Result<()> {
        self.run("UPDATE playlists SET folder_id = ? WHERE id = ?", params![folder, id])
    }
    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<()> {
        self.run("UPDATE playlists SET name = ?, updated_at = ? WHERE id = ?", params![name.trim(), now_ms(), id])
    }
    pub fn delete_playlist(&self, id: i64) -> Result<()> {
        self.run("DELETE FROM playlists WHERE id = ?", [id])
    }
    pub fn is_favorite(&self, track_id: i64) -> Result<bool> {
        self.db.read(|c| c.query_row("SELECT EXISTS(SELECT 1 FROM favorites WHERE track_id = ?)", [track_id], |r| r.get(0)))
    }
    pub fn set_favorite(&self, track_id: i64, favorite: bool) -> Result<()> {
        if favorite {
            self.run("INSERT OR IGNORE INTO favorites (track_id, added_at) VALUES (?, ?)", params![track_id, now_ms()])
        } else {
            self.run("DELETE FROM favorites WHERE track_id = ?", [track_id])
        }
    }

    /// Creates an empty playlist of the user's own.
    pub fn create_playlist(&self, name: &str) -> Result<i64> {
        self.db.write(|c| insert_playlist(c, name, None, None, LOCAL_SOURCE, ""))
    }
    /// Appends a library track to the end of a playlist.
    pub fn add_to_playlist(&self, playlist: i64, track_id: i64) -> Result<()> {
        self.db.write(|c| append(c, playlist, track_id))
    }
    /// Appends a track from the catalog, adding it to the library when new.
    pub fn add_imported_to_playlist(&self, playlist: i64, item: &ImportedTrack) -> Result<()> {
        self.db.write(|c| {
            let id = find_or_insert(c, item, now_ms(), false)?;
            append(c, playlist, id)
        })
    }
    /// Removes the entry at `index` (playlist order); later entries move up one place.
    pub fn remove_from_playlist(&self, playlist: i64, index: usize) -> Result<()> {
        self.rewrite(playlist, |entries| {
            if index < entries.len() {
                entries.remove(index);
            }
        })
    }
    /// Moves the entry at `from` to `to` (both in playlist order).
    pub fn move_in_playlist(&self, playlist: i64, from: usize, to: usize) -> Result<()> {
        self.rewrite(playlist, |entries| {
            if from < entries.len() && to < entries.len() {
                let entry = entries.remove(from);
                entries.insert(to, entry);
            }
        })
    }
    fn rewrite(&self, playlist: i64, change: impl FnOnce(&mut Vec<Entry>)) -> Result<()> {
        self.db.write(|c| {
            let mut entries = read_entries(c, playlist)?;
            let before = entries.clone();
            change(&mut entries);
            if entries != before {
                store_entries(c, playlist, &entries)?;
                refresh_own_cover(c, playlist)?;
            }
            Ok(())
        })
    }
    /// The library id of `item`, saving it when new. With `exact`, only the same video counts:
    /// a live take or clip of a song already saved becomes a track of its own.
    pub fn track_id_for(&self, item: &ImportedTrack, exact: bool) -> Result<i64> {
        self.db.write(|c| find_or_insert(c, item, now_ms(), exact))
    }
    pub fn playlist_id_by_source(&self, url: &str) -> Result<Option<i64>> {
        self.db.read(|c| first(c, "SELECT id FROM playlists WHERE source_url = ? LIMIT 1", [url], |r| r.get(0)))
    }
    pub fn playlist_source_url(&self, id: i64) -> Result<Option<String>> {
        self.db.read(|c| first(c, "SELECT source_url FROM playlists WHERE id = ?", [id], |r| r.get(0)))
    }
    /// Saves an imported playlist in one transaction. Tracks already in the library are reused;
    /// playlist order and repeated entries are kept as given. A shared one becomes the user's.
    pub fn save_imported(&self, name: &str, playlist: &ImportedPlaylist, description: Option<&str>) -> Result<i64> {
        self.db.write(|c| {
            let now = now_ms();
            let id = if playlist.shared {
                insert_playlist(c, name, description, None, LOCAL_SOURCE, "")?
            } else {
                insert_playlist(c, name, description, playlist.artwork.as_deref(), playlist.provider.id(), &playlist.source_url)?
            };
            let ids = playlist.tracks.iter().map(|item| find_or_insert(c, item, now, false)).collect::<Result<Vec<_>>>()?;
            insert_entries(c, id, &ids.into_iter().map(|track_id| Entry { track_id, user_added: false }).collect::<Vec<_>>())?;
            refresh_own_cover(c, id)?;
            Ok(id)
        })
    }
    pub fn playlist_for_sharing(&self, id: i64) -> Result<Option<PlaylistForSharing>> {
        self.db.read(|c| {
            let found = first(c, "SELECT name, source_url, source_provider FROM playlists WHERE id = ?", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?;
            let Some((name, url, provider)) = found else { return Ok(None) };
            let entries = read_entries(c, id)?;
            let untouched = provider != LOCAL_SOURCE && !url.is_empty() && entries.iter().all(|e| !e.user_added);
            Ok(Some(PlaylistForSharing {
                name,
                source_url: untouched.then_some(url),
                track_ids: entries.iter().map(|e| e.track_id).collect(),
            }))
        })
    }
    /// Source ids of `provider`'s tracks that already have a cover, so a resync skips them.
    pub fn source_ids_with_artwork(&self, provider: Provider) -> Result<HashSet<String>> {
        let sql = "SELECT source_external_id FROM tracks WHERE source_provider = ? AND source_external_id IS NOT NULL AND artwork_uri IS NOT NULL";
        self.db.read(|c| Ok(rows(c, sql, [provider.id()], |r| r.get(0))?.into_iter().collect()))
    }
    /// What a resync to `items` would change, without changing anything: None when the source
    /// lists the same songs in the same order. Songs the user added are left out.
    pub fn preview_resync(&self, id: i64, items: &[ImportedTrack]) -> Result<Option<SyncChange>> {
        self.db.read(|c| {
            let before = source_ids(&read_entries(c, id)?);
            // A song not in the library yet gets a stand-in id below zero, one per position.
            let after = items
                .iter()
                .enumerate()
                .map(|(i, item)| Ok(find_track(c, item, false)?.unwrap_or(-(i as i64) - 1)))
                .collect::<Result<Vec<_>>>()?;
            Ok((before != after).then(|| SyncChange::between(&before, &after)))
        })
    }
    /// Makes a playlist match what its source lists now. Songs the user added keep their
    /// places, and the source's move down around them. None when nothing changed.
    pub fn resync(&self, id: i64, items: &[ImportedTrack], artwork: Option<&str>) -> Result<Option<SyncChange>> {
        self.db.write(|c| {
            let now = now_ms();
            // The name is left alone, since the user may have renamed the playlist.
            if let Some(artwork) = artwork {
                c.execute("UPDATE playlists SET artwork_uri = ? WHERE id = ?", params![artwork, id])?;
            }
            let current = read_entries(c, id)?;
            let source = items.iter().map(|item| find_or_insert(c, item, now, false)).collect::<Result<Vec<_>>>()?;
            let merged = merge_user_entries(&current, &source);
            if merged == current {
                return Ok(None);
            }
            store_entries(c, id, &merged)?;
            Ok(Some(SyncChange::between(&source_ids(&current), &source)))
        })
    }

    // ---- Matching: where each track plays from ----

    pub fn track_source(&self, id: i64) -> Result<Option<TrackSource>> {
        self.db.read(|c| first(c, &format!("SELECT {TRACK_SOURCE} FROM tracks t WHERE t.id = ?"), [id], track_source))
    }
    /// The stored answer for a track: Some(Some(video)) matched, Some(None) not found.
    pub fn stored_match(&self, track_id: i64) -> Result<Option<Option<String>>> {
        let sql = "SELECT status, external_id FROM provider_sources WHERE track_id = ? AND provider = 'youtube' LIMIT 1";
        self.db.read(|c| {
            first(c, sql, [track_id], |r| {
                let status: String = r.get(0)?;
                Ok(if status == "matched" { Some(r.get(1)?) } else { None })
            })
        })
    }
    /// One result per track: a new match replaces the old one.
    pub fn store_match(&self, track_id: i64, video: Option<&str>, score: f32) -> Result<()> {
        self.db.write(|c| {
            c.execute("DELETE FROM provider_sources WHERE track_id = ? AND provider = 'youtube'", [track_id])?;
            c.execute(
                "INSERT INTO provider_sources (track_id, provider, external_id, playback_uri, match_score, status, resolved_at) \
                 VALUES (?, 'youtube', ?, ?, ?, ?, ?)",
                params![
                    track_id,
                    video.unwrap_or_default(),
                    video.map(|v| format!("https://music.youtube.com/watch?v={v}")),
                    score,
                    if video.is_some() { "matched" } else { "not_found" },
                    now_ms()
                ],
            )?;
            Ok(())
        })
    }
    /// Distinct tracks of a playlist that have no result yet.
    pub fn unresolved(&self, playlist: i64) -> Result<Vec<TrackSource>> {
        let sql = format!(
            "SELECT {TRACK_SOURCE} FROM playlist_tracks pt JOIN tracks t ON t.id = pt.track_id WHERE pt.playlist_id = ? \
             AND NOT EXISTS (SELECT 1 FROM provider_sources ps WHERE ps.track_id = t.id AND ps.provider = 'youtube') \
             GROUP BY t.id ORDER BY MIN(pt.position)"
        );
        self.db.read(|c| rows(c, &sql, [playlist], track_source))
    }
    /// The playlist's tracks found missing since `since`.
    pub fn recent_misses(&self, playlist: i64, since: i64) -> Result<Vec<TrackSource>> {
        let sql = format!(
            "SELECT {TRACK_SOURCE} FROM provider_sources ps JOIN tracks t ON t.id = ps.track_id WHERE ps.provider = 'youtube' \
             AND ps.status = 'not_found' AND ps.resolved_at >= ? \
             AND ps.track_id IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = ?)"
        );
        self.db.read(|c| rows(c, &sql, params![since, playlist], track_source))
    }
    /// Forgets the playlist's misses found before `before`, so they are searched again.
    pub fn forget_misses(&self, playlist: i64, before: i64) -> Result<()> {
        self.run(
            "DELETE FROM provider_sources WHERE provider = 'youtube' AND status = 'not_found' AND resolved_at < ? \
             AND track_id IN (SELECT track_id FROM playlist_tracks WHERE playlist_id = ?)",
            params![before, playlist],
        )
    }
    /// (total, resolved, matched) songs of a playlist.
    pub fn match_progress(&self, playlist: i64) -> Result<(i64, i64, i64)> {
        let sql = "SELECT COUNT(DISTINCT pt.track_id), COUNT(DISTINCT ps.track_id), \
            COUNT(DISTINCT CASE WHEN ps.status = 'matched' THEN ps.track_id END) FROM playlist_tracks pt \
            LEFT JOIN provider_sources ps ON ps.track_id = pt.track_id AND ps.provider = 'youtube' WHERE pt.playlist_id = ?";
        self.db.read(|c| c.query_row(sql, [playlist], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))))
    }
    /// Ids of tracks searched for and not found.
    pub fn missing(&self, playlist: i64) -> Result<HashSet<i64>> {
        let sql = "SELECT ps.track_id FROM provider_sources ps JOIN playlist_tracks pt ON pt.track_id = ps.track_id \
            WHERE pt.playlist_id = ? AND ps.provider = 'youtube' AND ps.status = 'not_found'";
        self.db.read(|c| Ok(rows(c, sql, [playlist], |r| r.get(0))?.into_iter().collect()))
    }
}

const TRACK_SOURCE: &str =
    "t.id, t.title, t.artist_name, t.album_title, t.duration_ms, t.source_provider, t.source_external_id";

fn track_source(r: &Row) -> Result<TrackSource> {
    Ok(TrackSource {
        id: r.get(0)?,
        title: r.get(1)?,
        artist: r.get(2)?,
        album: r.get(3)?,
        duration_ms: r.get(4)?,
        provider: r.get::<_, Option<String>>(5)?.and_then(|p| Provider::from_id(&p)),
        external_id: r.get(6)?,
    })
}

fn insert_playlist(c: &Connection, name: &str, description: Option<&str>, artwork: Option<&str>, provider: &str, url: &str) -> Result<i64> {
    let now = now_ms();
    c.execute(
        "INSERT INTO playlists (name, description, artwork_uri, source_provider, source_url, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![name.trim(), description, artwork, provider, url, now, now],
    )?;
    Ok(c.last_insert_rowid())
}

fn read_entries(c: &Connection, playlist: i64) -> Result<Vec<Entry>> {
    rows(c, "SELECT track_id, user_added FROM playlist_tracks WHERE playlist_id = ? ORDER BY position", [playlist], |r| {
        Ok(Entry { track_id: r.get(0)?, user_added: r.get(1)? })
    })
}

fn insert_entries(c: &Connection, playlist: i64, entries: &[Entry]) -> Result<()> {
    let mut insert =
        c.prepare_cached("INSERT INTO playlist_tracks (playlist_id, position, track_id, user_added) VALUES (?, ?, ?, ?)")?;
    for (i, e) in entries.iter().enumerate() {
        insert.execute(params![playlist, i as i64, e.track_id, e.user_added])?;
    }
    Ok(())
}

fn store_entries(c: &Connection, playlist: i64, entries: &[Entry]) -> Result<()> {
    c.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?", [playlist])?;
    insert_entries(c, playlist, entries)?;
    touch(c, playlist)
}

fn touch(c: &Connection, playlist: i64) -> Result<()> {
    c.execute("UPDATE playlists SET updated_at = ? WHERE id = ?", params![now_ms(), playlist]).map(|_| ())
}

fn append(c: &Connection, playlist: i64, track_id: i64) -> Result<()> {
    c.execute(
        "INSERT INTO playlist_tracks (playlist_id, position, track_id, user_added) \
         VALUES (?1, (SELECT COALESCE(MAX(position) + 1, 0) FROM playlist_tracks WHERE playlist_id = ?1), ?2, 1)",
        params![playlist, track_id],
    )?;
    touch(c, playlist)?;
    refresh_own_cover(c, playlist)
}

/// A playlist of one's own shows a mosaic of its first four distinct track covers (or the
/// first one). Imported playlists keep their source's cover.
fn refresh_own_cover(c: &Connection, playlist: i64) -> Result<()> {
    let provider: Option<String> = first(c, "SELECT source_provider FROM playlists WHERE id = ?", [playlist], |r| r.get(0))?;
    if provider.as_deref() != Some(LOCAL_SOURCE) {
        return Ok(());
    }
    let covers = rows(
        c,
        "SELECT t.artwork_uri FROM playlist_tracks pt JOIN tracks t ON t.id = pt.track_id WHERE pt.playlist_id = ? \
         AND t.artwork_uri IS NOT NULL GROUP BY t.artwork_uri ORDER BY MIN(pt.position) LIMIT 4",
        [playlist],
        |r| r.get::<_, String>(0),
    )?;
    c.execute("UPDATE playlists SET artwork_uri = ? WHERE id = ?", params![playlist_cover_from(&covers), playlist]).map(|_| ())
}

fn find_track(c: &Connection, item: &ImportedTrack, exact: bool) -> Result<Option<i64>> {
    if let (Some(provider), Some(external)) = (item.provider, &item.external_id) {
        let sql = "SELECT id FROM tracks WHERE source_provider = ? AND source_external_id = ? LIMIT 1";
        if let Some(id) = first(c, sql, params![provider.id(), external], |r| r.get(0))? {
            return Ok(Some(id));
        }
    }
    if exact {
        return Ok(None);
    }
    let sql = "SELECT id FROM tracks WHERE title_key = ? AND artist_key = ? LIMIT 1";
    first(c, sql, params![text_key(&item.title), text_key(&item.artist)], |r| r.get(0))
}

fn find_or_insert(c: &Connection, item: &ImportedTrack, now: i64, exact: bool) -> Result<i64> {
    if let Some(id) = find_track(c, item, exact)? {
        c.execute("UPDATE tracks SET artwork_uri = ? WHERE id = ? AND artwork_uri IS NULL", params![item.artwork, id])?;
        return Ok(id);
    }
    let artist_key = text_key(&item.artist);
    let artist_id: Option<i64> = if artist_key.is_empty() {
        None
    } else {
        c.execute("INSERT OR IGNORE INTO artists (name, name_key) VALUES (?, ?)", params![item.artist.trim(), artist_key])?;
        first(c, "SELECT id FROM artists WHERE name_key = ?", [&artist_key], |r| r.get(0))?
    };
    let album_id = match item.album.as_deref().map(|a| (a.trim(), text_key(a))) {
        Some((title, key)) if !key.is_empty() => {
            let find = "SELECT id FROM albums WHERE title_key = ? AND artist_id IS ?";
            match first(c, find, params![key, artist_id], |r| r.get::<_, i64>(0))? {
                Some(id) => Some(id),
                None => {
                    c.execute("INSERT INTO albums (title, title_key, artist_id) VALUES (?, ?, ?)", params![title, key, artist_id])?;
                    Some(c.last_insert_rowid())
                }
            }
        }
        _ => None,
    };
    c.execute(
        "INSERT INTO tracks (title, title_key, artist_name, artist_key, album_title, artist_id, album_id, duration_ms, \
         artwork_uri, source_provider, source_external_id, added_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![
            item.title,
            text_key(&item.title),
            item.artist,
            artist_key,
            item.album,
            artist_id,
            album_id,
            item.duration_ms,
            item.artwork,
            item.provider.map(Provider::id),
            item.external_id,
            now
        ],
    )?;
    Ok(c.last_insert_rowid())
}

fn source_ids(entries: &[Entry]) -> Vec<i64> {
    entries.iter().filter(|e| !e.user_added).map(|e| e.track_id).collect()
}

/// The source's songs (in its order) around the songs the user added: each of the user's
/// keeps its index, and the source's fill the other places in order. User songs past the new
/// end go last, in their order.
fn merge_user_entries(current: &[Entry], source: &[i64]) -> Vec<Entry> {
    let mut user = current.iter().enumerate().filter(|(_, e)| e.user_added).peekable();
    let mut source = source.iter().peekable();
    let mut result = Vec::new();
    loop {
        match (user.peek(), source.peek()) {
            (None, None) => return result,
            (Some((index, _)), rest) if rest.is_none() || *index <= result.len() => {
                result.push(user.next().expect("peeked").1.clone());
            }
            _ => result.push(Entry { track_id: *source.next().expect("peeked"), user_added: false }),
        }
    }
}

/// "BK, FYE & Nansy" is stored as one artist; the first name is the one to show and search.
pub fn main_artist(name: &str) -> String {
    let cut = [",", " & ", " feat. ", " ft. "].iter().filter_map(|s| name.find(s)).min().unwrap_or(name.len());
    let main = name[..cut].trim();
    if main.is_empty() { name } else { main }.to_string()
}

/// `ids` in order, then the rest of `all` (already latest first), `count` at most.
fn most_played_first(ids: &[i64], all: Vec<PlaylistSummary>, count: usize) -> Vec<PlaylistSummary> {
    let (mut played, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| ids.contains(&p.id));
    played.sort_by_key(|p| ids.iter().position(|id| *id == p.id));
    played.into_iter().chain(rest).take(count).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str) -> ImportedTrack {
        ImportedTrack {
            title: title.into(),
            artist: artist.into(),
            artwork: Some(format!("cover-{title}")),
            provider: Some(Provider::Spotify),
            external_id: Some(format!("{title}-{artist}")),
            ..Default::default()
        }
    }
    fn playlist(tracks: Vec<ImportedTrack>) -> ImportedPlaylist {
        ImportedPlaylist {
            title: "P".into(),
            owner: None,
            artwork: None,
            provider: Provider::Spotify,
            source_url: "https://open.spotify.com/playlist/x".into(),
            tracks,
            skipped: 0,
            truncated: false,
            total_available: None,
            shared: false,
        }
    }
    fn titles(library: &Library, id: i64) -> Vec<String> {
        library.playlist_entries(id).unwrap().into_iter().map(|e| e.track.title).collect()
    }

    #[test]
    fn saving_reuses_tracks_and_keeps_order_and_repeats() {
        let library = Library::new(Arc::new(Db::in_memory()));
        let items = vec![song("A", "X"), song("B", "X"), song("A", "X")];
        let id = library.save_imported("One", &playlist(items.clone()), None).unwrap();
        library.save_imported("Two", &playlist(items), None).unwrap();
        assert_eq!(titles(&library, id), ["A", "B", "A"]);
        assert_eq!(library.recent_tracks(10).unwrap().len(), 2);
        assert_eq!(library.playlists().unwrap().len(), 2);
        assert_eq!(library.playlist(id).unwrap().unwrap().track_count, 3);
    }

    #[test]
    fn resync_keeps_the_users_songs_in_place() {
        let library = Library::new(Arc::new(Db::in_memory()));
        let id = library.save_imported("One", &playlist(vec![song("A", "X"), song("B", "X")]), None).unwrap();
        library.add_imported_to_playlist(id, &song("Mine", "Y")).unwrap();
        library.move_in_playlist(id, 2, 1).unwrap();
        assert_eq!(titles(&library, id), ["A", "Mine", "B"]);
        let remote = vec![song("C", "X"), song("A", "X"), song("B", "X")];
        assert_eq!(library.preview_resync(id, &remote).unwrap(), Some(SyncChange { added: 1, removed: 0 }));
        assert_eq!(library.resync(id, &remote, None).unwrap(), Some(SyncChange { added: 1, removed: 0 }));
        assert_eq!(titles(&library, id), ["C", "Mine", "A", "B"]);
        assert_eq!(library.resync(id, &remote, None).unwrap(), None);
    }

    #[test]
    fn own_playlists_get_a_mosaic() {
        let library = Library::new(Arc::new(Db::in_memory()));
        let id = library.create_playlist("Mine").unwrap();
        for t in ["A", "B", "C", "D"] {
            library.add_imported_to_playlist(id, &song(t, "X")).unwrap();
        }
        assert!(library.playlist(id).unwrap().unwrap().artwork.unwrap().starts_with("mosaic:"));
        library.remove_from_playlist(id, 0).unwrap();
        assert_eq!(library.playlist(id).unwrap().unwrap().artwork.unwrap(), "cover-B");
    }

    #[test]
    fn plays_favorites_mixes_and_folders() {
        let library = Library::new(Arc::new(Db::in_memory()));
        let id = library.save_imported("One", &playlist(vec![song("A", "X, Z"), song("B", "X")]), None).unwrap();
        let track = library.playlist_entries(id).unwrap()[0].track.id;
        library.record_play(track, 30_000, false, Some(&format!("playlist:{id}"))).unwrap();
        library.set_favorite(track, true).unwrap();
        assert_eq!(library.recently_played(5).unwrap()[0].id, track);
        assert_eq!(library.favorites().unwrap().len(), 1);
        assert_eq!(library.mix_seeds(6).unwrap().len(), 1);
        assert_eq!(library.most_played_playlists(8).unwrap()[0].id, id);
        library.create_folder("F").unwrap();
        let folder = library.folders().unwrap()[0].id;
        library.move_to_folder(id, Some(folder)).unwrap();
        assert_eq!(library.folders().unwrap()[0].playlist_count, 1);
        library.delete_folder(folder).unwrap();
        assert_eq!(library.playlist(id).unwrap().unwrap().folder_id, None);
        assert_eq!(library.search_saved("a").unwrap().len(), 1);
    }
}
