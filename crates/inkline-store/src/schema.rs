//! The database schema of docs/02 §4.2 and its `user_version` migration (docs/02 §4.1).

use std::time::{Duration, Instant};

use rusqlite::{Connection, TransactionBehavior};

use inkline_core::InklineError;

use crate::error::{Result, storage};

/// The schema version this build creates and understands.
pub const SCHEMA_VERSION: i64 = 1;

/// How long a statement waits for a lock held by another connection (docs/02 §4.1).
const BUSY_TIMEOUT_MS: u64 = 5000;

/// Connection settings applied every time a database is opened (docs/02 §4.1).
pub(crate) fn configure(conn: &Connection) -> Result<()> {
    // Before anything else: what follows may have to wait for a lock another connection
    // holds — another process, or another thread of this one starting at the same moment.
    conn.busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))
        .map_err(|e| storage("cannot set the busy timeout", e))?;
    // `journal_mode` answers with the mode it actually set. On a file system without the shared
    // memory that WAL needs it falls back silently, which must not go unnoticed.
    let mode = switch_to_wal(conn)
        .map_err(|e| storage("cannot switch the database to WAL journaling", e))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(InklineError::Storage(format!(
            "WAL journaling is unavailable for this database (journal_mode is {mode})"
        )));
    }
    conn.pragma_update(None, "foreign_keys", "ON")
        .and_then(|()| conn.pragma_update(None, "synchronous", "NORMAL"))
        .map_err(|e| storage("cannot apply the connection pragmas", e))
}

/// Switches the database to WAL journaling and answers with the mode it ended up in.
///
/// The switch takes a read lock and then upgrades it to a write lock to touch the file
/// header. SQLite gives up on such an upgrade at once, without consulting the busy handler
/// — waiting could deadlock — so connections that open one fresh database at the same
/// moment get `SQLITE_BUSY` here. They try again, a little later each time, for as long as
/// the busy timeout lasts; after the first of them succeeds the others only have to read.
fn switch_to_wal(conn: &Connection) -> rusqlite::Result<String> {
    let start = Instant::now();
    let mut attempt = 0u32;
    loop {
        let switched = conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        });
        match switched {
            Ok(mode) => return Ok(mode),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::DatabaseBusy
                    && start.elapsed() < Duration::from_millis(BUSY_TIMEOUT_MS) => {}
            Err(error) => return Err(error),
        }
        std::thread::sleep(Duration::from_millis(1 << attempt.min(5)));
        attempt += 1;
    }
}

/// Brings the schema up to [`SCHEMA_VERSION`]. On an up-to-date database it does nothing and
/// takes no lock; a migration runs inside one transaction, so an interrupted one leaves either
/// the old or the new state, never half of it.
pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    if user_version(conn)? == SCHEMA_VERSION {
        return Ok(());
    }
    // The write lock is taken at once rather than upgraded to mid-way — an upgrade can be
    // refused without waiting — and the version is read again: whoever was opening the
    // database at the same moment may have finished the migration since.
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| storage("cannot start the schema migration", e))?;
    let version = user_version(&tx)?;
    if version > SCHEMA_VERSION {
        return Err(InklineError::Storage(format!(
            "the database uses schema version {version}; this build understands up to {SCHEMA_VERSION}"
        )));
    }
    if version < SCHEMA_VERSION {
        if version < 1 {
            tx.execute_batch(V1)
                .map_err(|e| storage("schema v1 could not be applied", e))?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)
            .and_then(|()| tx.commit())
            .map_err(|e| storage("cannot record the schema version", e))?;
    }
    Ok(())
}

fn user_version(conn: &Connection) -> Result<i64> {
    conn.pragma_query_one(None, "user_version")
        .map_err(|e| storage("cannot read PRAGMA user_version", e))
}

/// Everything of v1, verbatim from docs/02 §4.2: seven tables (one of them the FTS5 index)
/// and the triggers that keep the index in step with `chapter_texts`.
const V1: &str = r"
CREATE TABLE IF NOT EXISTS books (
    book_id         TEXT PRIMARY KEY,
    file_path       TEXT NOT NULL,
    file_size       INTEGER NOT NULL,
    title           TEXT NOT NULL,
    authors_json    TEXT NOT NULL DEFAULT '[]',
    language        TEXT,
    publisher       TEXT,
    description     TEXT,
    cover_href      TEXT,
    spine_count     INTEGER NOT NULL,
    added_at        INTEGER NOT NULL,
    last_opened_at  INTEGER NOT NULL,
    indexed_at      INTEGER
);
CREATE INDEX IF NOT EXISTS idx_books_last_opened ON books(last_opened_at DESC);

CREATE TABLE IF NOT EXISTS reading_progress (
    book_id         TEXT PRIMARY KEY REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL DEFAULT 0,
    char_offset     INTEGER NOT NULL DEFAULT 0,
    scroll_ratio    REAL NOT NULL DEFAULT 0.0,
    overall_percent REAL NOT NULL DEFAULT 0.0,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS bookmarks (
    id              TEXT PRIMARY KEY,
    book_id         TEXT NOT NULL REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL,
    char_offset     INTEGER NOT NULL,
    excerpt         TEXT NOT NULL,
    label           TEXT,
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bookmarks_book ON bookmarks(book_id, spine_index, char_offset);

CREATE TABLE IF NOT EXISTS annotations (
    id              TEXT PRIMARY KEY,
    book_id         TEXT NOT NULL REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL,
    start_char      INTEGER NOT NULL,
    end_char        INTEGER NOT NULL,
    quote_exact     TEXT NOT NULL,
    quote_prefix    TEXT NOT NULL DEFAULT '',
    quote_suffix    TEXT NOT NULL DEFAULT '',
    color           TEXT NOT NULL DEFAULT 'amber',
    note            TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    CHECK (end_char > start_char)
);

CREATE INDEX IF NOT EXISTS idx_annotations_book_spine ON annotations(book_id, spine_index, start_char);

CREATE TABLE IF NOT EXISTS chapter_texts (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    book_id         TEXT NOT NULL REFERENCES books(book_id) ON DELETE CASCADE,
    spine_index     INTEGER NOT NULL,
    chapter_title   TEXT NOT NULL DEFAULT '',
    char_count      INTEGER NOT NULL DEFAULT 0,
    plain_text      TEXT NOT NULL,
    UNIQUE(book_id, spine_index)
);

CREATE VIRTUAL TABLE IF NOT EXISTS chapter_fts USING fts5(
    plain_text,
    content='chapter_texts',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS chapter_texts_ai AFTER INSERT ON chapter_texts BEGIN
    INSERT INTO chapter_fts(rowid, plain_text) VALUES (new.id, new.plain_text);
END;
CREATE TRIGGER IF NOT EXISTS chapter_texts_ad AFTER DELETE ON chapter_texts BEGIN
    INSERT INTO chapter_fts(chapter_fts, rowid, plain_text) VALUES('delete', old.id, old.plain_text);
END;
CREATE TRIGGER IF NOT EXISTS chapter_texts_au AFTER UPDATE ON chapter_texts BEGIN
    INSERT INTO chapter_fts(chapter_fts, rowid, plain_text) VALUES('delete', old.id, old.plain_text);
    INSERT INTO chapter_fts(rowid, plain_text) VALUES (new.id, new.plain_text);
END;

CREATE TABLE IF NOT EXISTS settings (
    key             TEXT PRIMARY KEY,
    value_json      TEXT NOT NULL,
    updated_at      INTEGER NOT NULL
);
";
