//! The library database: the tables of the Android app's Room schema, version 5, and what the
//! computer adds to them (the order of the library, dates of the songs).

use rusqlite::{Connection, Row};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use tokio::sync::watch;

const VERSION: i64 = 7;

pub struct Db {
    connection: Mutex<Connection>,
    /// Grows with every write; screens read their data again when it does.
    revision: watch::Sender<u64>,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        Self::prepare(Connection::open(path)?)
    }
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::prepare(Connection::open_in_memory().unwrap()).unwrap()
    }
    fn prepare(mut connection: Connection) -> rusqlite::Result<Self> {
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        connection.execute_batch(include_str!("schema.sql"))?;
        let transaction = connection.transaction()?;
        upgrade(&transaction)?;
        transaction.commit()?;
        connection.pragma_update(None, "user_version", VERSION)?;
        Ok(Self { connection: Mutex::new(connection), revision: watch::Sender::new(0) })
    }
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }
    pub fn read<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> rusqlite::Result<R> {
        f(&self.lock())
    }
    /// Runs `f` in one transaction and tells the screens something changed.
    pub fn write<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> rusqlite::Result<R> {
        let result = {
            let mut connection = self.lock();
            let transaction = connection.transaction()?;
            let result = f(&transaction)?;
            transaction.commit()?;
            result
        };
        self.revision.send_modify(|r| *r += 1);
        Ok(result)
    }
}

/// Adds the columns a database made before version 7 lacks.
fn upgrade(c: &Connection) -> rusqlite::Result<()> {
    let has = |table: &str, column: &str| c.prepare("SELECT 1 FROM pragma_table_info(?) WHERE name = ?")?.exists([table, column]);
    if !has("playlists", "position")? {
        c.execute_batch(
            "ALTER TABLE playlists ADD COLUMN position INTEGER; \
             ALTER TABLE playlists ADD COLUMN custom_order INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has("playlists", "own_cover")? {
        c.execute_batch("ALTER TABLE playlists ADD COLUMN own_cover TEXT;")?;
    }
    if !has("playlist_folders", "position")? {
        c.execute_batch("ALTER TABLE playlist_folders ADD COLUMN position INTEGER;")?;
    }
    if !has("playlist_tracks", "added_at")? {
        // The closest known date: when the song and the playlist were both in the library.
        c.execute_batch(
            "ALTER TABLE playlist_tracks ADD COLUMN added_at INTEGER NOT NULL DEFAULT 0; \
             UPDATE playlist_tracks SET added_at = MAX( \
                 (SELECT created_at FROM playlists WHERE id = playlist_id), (SELECT added_at FROM tracks WHERE id = track_id));",
        )?;
    }
    Ok(())
}

/// All rows of a query, mapped.
pub fn rows<T>(
    c: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    c.prepare_cached(sql)?.query_map(params, map)?.collect()
}

/// The first row of a query, if any.
pub fn first<T>(
    c: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: impl FnOnce(&Row) -> rusqlite::Result<T>,
) -> rusqlite::Result<Option<T>> {
    use rusqlite::OptionalExtension;
    c.prepare_cached(sql)?.query_row(params, map).optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_an_older_database() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE playlists (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, name TEXT NOT NULL, description TEXT, artwork_uri TEXT, \
                 source_provider TEXT NOT NULL, source_url TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, pinned_at INTEGER, folder_id INTEGER); \
             CREATE TABLE playlist_folders (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, name TEXT NOT NULL, pinned_at INTEGER, created_at INTEGER NOT NULL); \
             CREATE TABLE playlist_tracks (playlist_id INTEGER NOT NULL, position INTEGER NOT NULL, track_id INTEGER NOT NULL, user_added INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(playlist_id, position)); \
             CREATE TABLE tracks (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, title TEXT NOT NULL, title_key TEXT NOT NULL, artist_name TEXT NOT NULL, artist_key TEXT NOT NULL, \
                 album_title TEXT, artist_id INTEGER, album_id INTEGER, duration_ms INTEGER, isrc TEXT, artwork_uri TEXT, local_uri TEXT, source_provider TEXT, source_external_id TEXT, added_at INTEGER NOT NULL); \
             INSERT INTO playlists (id, name, source_provider, source_url, created_at, updated_at) VALUES (1, 'P', 'local', '', 500, 500); \
             INSERT INTO tracks (id, title, title_key, artist_name, artist_key, added_at) VALUES (1, 'A', 'a', 'X', 'x', 100), (2, 'B', 'b', 'X', 'x', 900); \
             INSERT INTO playlist_tracks (playlist_id, position, track_id) VALUES (1, 0, 1), (1, 1, 2);",
        )
        .unwrap();
        let db = Db::prepare(c).unwrap();
        let dates = db.read(|c| rows(c, "SELECT added_at FROM playlist_tracks ORDER BY position", [], |r| r.get::<_, i64>(0))).unwrap();
        assert_eq!(dates, [500, 900]);
        db.read(upgrade).unwrap();
    }
}
