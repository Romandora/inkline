//! The `reading_progress` table: one row per book, its latest reading position.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use inkline_core::book_id::BookId;

use crate::Store;
use crate::error::{Result, count, storage};

/// Where a reader stopped in a book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadingProgress {
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Spine index of the chapter being read.
    pub spine_index: usize,
    /// Position inside that chapter, in Unicode scalar values.
    pub char_offset: usize,
    /// How far the viewport has scrolled through the chapter, `0.0..=1.0`.
    pub scroll_ratio: f32,
    /// Estimated position in the whole book, `0.0..=100.0`.
    pub overall_percent: f32,
    /// When the position was saved: Unix epoch milliseconds.
    pub updated_at: i64,
}

fn read_progress(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReadingProgress> {
    Ok(ReadingProgress {
        book_id: row.get(0)?,
        spine_index: count(row.get(1)?)?,
        char_offset: count(row.get(2)?)?,
        scroll_ratio: row.get(3)?,
        overall_percent: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

impl Store {
    /// The saved position of a book that has one.
    pub fn get_progress(&self, book_id: &BookId) -> Result<Option<ReadingProgress>> {
        self.lock()
            .query_row(
                "SELECT book_id, spine_index, char_offset, scroll_ratio, overall_percent, updated_at \
                 FROM reading_progress WHERE book_id = ?1",
                [book_id.as_str()],
                read_progress,
            )
            .optional()
            .map_err(|e| storage("cannot read the reading progress", e))
    }

    /// Replaces the saved position of a book. The book has to be in the library.
    pub fn save_progress(&self, progress: &ReadingProgress) -> Result<()> {
        self.lock()
            .execute(
                "INSERT INTO reading_progress \
                 (book_id, spine_index, char_offset, scroll_ratio, overall_percent, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(book_id) DO UPDATE SET \
                 spine_index = excluded.spine_index, char_offset = excluded.char_offset, \
                 scroll_ratio = excluded.scroll_ratio, \
                 overall_percent = excluded.overall_percent, updated_at = excluded.updated_at",
                params![
                    progress.book_id,
                    progress.spine_index as i64,
                    progress.char_offset as i64,
                    progress.scroll_ratio,
                    progress.overall_percent,
                    progress.updated_at,
                ],
            )
            .map_err(|e| storage("cannot save the reading progress", e))?;
        Ok(())
    }
}
