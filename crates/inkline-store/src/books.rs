//! The `books` table: the library. A book is keyed by the hash of its content, so its path,
//! size and metadata are refreshed on every open (ADR-03).

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use inkline_core::InklineError;
use inkline_core::book_id::BookId;
use inkline_core::epub::BookMetadata;

use crate::Store;
use crate::error::{Result, count, storage};

/// The columns of `books`, for a `FROM books b` clause.
const COLUMNS: &str = "b.book_id, b.file_path, b.file_size, b.title, b.authors_json, b.language, b.publisher, \
     b.description, b.cover_href, b.spine_count, b.added_at, b.last_opened_at, b.indexed_at";

/// One row of the `books` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookRecord {
    /// SHA-256 of the EPUB file, as 64 lowercase hex characters.
    pub book_id: BookId,
    /// Absolute path of the file at its last opening.
    pub file_path: String,
    /// Size of the file at its last opening, in bytes.
    pub file_size: u64,
    /// Package metadata (`dc:title`, authors, ...).
    pub metadata: BookMetadata,
    /// Normalized archive path of the cover image, when the book declares one.
    pub cover_href: Option<String>,
    /// Number of spine items.
    pub spine_count: usize,
    /// When the book entered the library: Unix epoch milliseconds.
    pub added_at: i64,
    /// When the book was last opened: Unix epoch milliseconds.
    pub last_opened_at: i64,
    /// When the full-text index was built: Unix epoch milliseconds; `None` until then.
    pub indexed_at: Option<i64>,
}

fn read_book(row: &rusqlite::Row<'_>) -> rusqlite::Result<BookRecord> {
    let invalid_text = |index: usize, e: Box<dyn std::error::Error + Send + Sync>| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, e)
    };
    let book_id: String = row.get(0)?;
    let file_size: i64 = row.get(2)?;
    let authors_json: String = row.get(4)?;
    Ok(BookRecord {
        book_id: BookId::parse(&book_id).map_err(|e| invalid_text(0, Box::new(e)))?,
        file_path: row.get(1)?,
        file_size: u64::try_from(file_size)
            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(2, file_size))?,
        metadata: BookMetadata {
            title: row.get(3)?,
            authors: serde_json::from_str(&authors_json)
                .map_err(|e| invalid_text(4, Box::new(e)))?,
            language: row.get(5)?,
            publisher: row.get(6)?,
            description: row.get(7)?,
            identifier: None,
        },
        cover_href: row.get(8)?,
        spine_count: count(row.get(9)?)?,
        added_at: row.get(10)?,
        last_opened_at: row.get(11)?,
        indexed_at: row.get(12)?,
    })
}

impl Store {
    /// Inserts the book, or — when its id is already known — refreshes its file location,
    /// size, metadata and `last_opened_at`. `added_at` and `indexed_at` of a known book are
    /// kept.
    pub fn upsert_book(&self, book: &BookRecord) -> Result<()> {
        let file_size = i64::try_from(book.file_size).map_err(|_| {
            storage(
                "book file size",
                rusqlite::Error::IntegralValueOutOfRange(2, i64::MAX),
            )
        })?;
        let spine_count = i64::try_from(book.spine_count).map_err(|_| {
            storage(
                "spine count",
                rusqlite::Error::IntegralValueOutOfRange(9, i64::MAX),
            )
        })?;
        let authors_json = serde_json::to_string(&book.metadata.authors).map_err(|e| {
            InklineError::Storage(format!("cannot encode the authors of a book: {e}"))
        })?;
        self.lock()
            .execute(
                "INSERT INTO books (book_id, file_path, file_size, title, authors_json, language, publisher, \
                 description, cover_href, spine_count, added_at, last_opened_at, indexed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL) \
                 ON CONFLICT(book_id) DO UPDATE SET \
                 file_path = excluded.file_path, file_size = excluded.file_size, \
                 title = excluded.title, authors_json = excluded.authors_json, \
                 language = excluded.language, publisher = excluded.publisher, \
                 description = excluded.description, cover_href = excluded.cover_href, \
                 spine_count = excluded.spine_count, last_opened_at = excluded.last_opened_at",
                params![
                    book.book_id.as_str(),
                    book.file_path,
                    file_size,
                    book.metadata.title,
                    authors_json,
                    book.metadata.language,
                    book.metadata.publisher,
                    book.metadata.description,
                    book.cover_href,
                    spine_count,
                    book.added_at,
                    book.last_opened_at,
                ],
            )
            .map_err(|e| storage("cannot record the book", e))?;
        Ok(())
    }

    /// The book with exactly this id.
    pub fn get_book(&self, book_id: &BookId) -> Result<Option<BookRecord>> {
        self.lock()
            .query_row(
                &format!("SELECT {COLUMNS} FROM books b WHERE b.book_id = ?1"),
                [book_id.as_str()],
                read_book,
            )
            .optional()
            .map_err(|e| storage("cannot read the book", e))
    }

    /// Removes the book and, through the foreign keys, its progress, bookmarks, annotations
    /// and full-text index. Answers whether the book was known. Never touches a file.
    pub fn remove_book(&self, book_id: &BookId) -> Result<bool> {
        let removed = self
            .lock()
            .execute("DELETE FROM books WHERE book_id = ?1", [book_id.as_str()])
            .map_err(|e| storage("cannot remove the book", e))?;
        Ok(removed > 0)
    }

    /// Ids of every book that starts with `prefix`, in ascending order.
    pub fn book_ids_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare("SELECT book_id FROM books WHERE substr(book_id, 1, ?1) = ?2 ORDER BY book_id")
            .map_err(|e| storage("cannot look up the book id prefix", e))?;
        let rows = stmt
            .query_map(params![prefix.len() as i64, prefix], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|e| storage("cannot look up the book id prefix", e))?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(|e| storage("cannot look up the book id prefix", e))?);
        }
        Ok(ids)
    }

    /// The most recently opened books, at most `limit` of them, each with how far the reader
    /// has got in it in percent. With `query`, only the books whose title or one of its
    /// authors contains it (ASCII case-insensitively, literally — `%` and `_` are ordinary
    /// characters). Authors are matched one by one; the JSON that holds them is not searched.
    pub fn list_books(&self, query: Option<&str>, limit: usize) -> Result<Vec<(BookRecord, f32)>> {
        let query = query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());
        let conn = self.lock();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {COLUMNS}, COALESCE(rp.overall_percent, 0) FROM books b \
                 LEFT JOIN reading_progress rp ON rp.book_id = b.book_id \
                 WHERE (?1 IS NULL OR instr(lower(b.title), ?1) > 0 \
                        OR EXISTS (SELECT 1 FROM json_each(b.authors_json) AS a \
                                   WHERE instr(lower(a.value), ?1) > 0)) \
                 ORDER BY b.last_opened_at DESC, b.book_id LIMIT ?2"
            ))
            .map_err(|e| storage("cannot list the books", e))?;
        let rows = stmt
            .query_map(params![query, limit.min(i64::MAX as usize) as i64], |row| {
                Ok((read_book(row)?, row.get(13)?))
            })
            .map_err(|e| storage("cannot list the books", e))?;
        let mut books = Vec::new();
        for row in rows {
            books.push(row.map_err(|e| storage("cannot list the books", e))?);
        }
        Ok(books)
    }
}
