//! The library database: the same tables as the Android app's Room schema, version 5.

use rusqlite::{Connection, Row};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use tokio::sync::watch;

const VERSION: i64 = 5;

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
    fn prepare(connection: Connection) -> rusqlite::Result<Self> {
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
        connection.execute_batch(include_str!("schema.sql"))?;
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
