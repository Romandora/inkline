//! The database handle: one connection, opened with the required pragmas and schema.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

use inkline_core::InklineError;

use crate::error::Result;
use crate::schema;

/// An open Inkline database.
///
/// All methods take `&self`; the connection is shared through an internal lock, so a `Store`
/// can be put behind an `Arc` and used from several threads.
pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// Opens the database at `path`, creating it when it does not exist yet. The directory
    /// has to exist.
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).map_err(|e| {
            InklineError::Storage(format!("cannot open database {}: {e}", path.display()))
        })?;
        schema::configure(&conn)?;
        let mut conn = conn;
        schema::migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// The connection, whatever happened to the thread that held it before.
    ///
    /// Library code never panics while holding the lock; if it still did, the connection is
    /// as usable as before — a poisoned lock must not turn one panic into a permanent outage.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The connection, for tests that look at pragmas or `sqlite_master` directly.
    #[cfg(test)]
    pub(crate) fn connection(&self) -> MutexGuard<'_, Connection> {
        self.lock()
    }
}
