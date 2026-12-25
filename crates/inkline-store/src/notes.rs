//! Bookmarks and annotations: what a reader leaves in a book. An annotation carries both of
//! its anchors — the offsets and the quoted text with its context (ADR-04).

use rusqlite::OptionalExtension;
use rusqlite::types::Type;
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};

use inkline_core::book_id::BookId;

use crate::Store;
use crate::error::{Result, count, storage};

const BOOKMARK_COLUMNS: &str = "id, book_id, spine_index, char_offset, excerpt, label, created_at";
const ANNOTATION_COLUMNS: &str = "id, book_id, spine_index, start_char, end_char, quote_exact, \
     quote_prefix, quote_suffix, color, note, created_at, updated_at";

/// Color a highlight is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HighlightColor {
    /// Warm yellow, the default.
    Amber,
    /// Blue.
    Blue,
    /// Green.
    Green,
    /// Pink.
    Rose,
    /// Neutral gray.
    Slate,
}

impl HighlightColor {
    /// The name the column and the JSON contract use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Amber => "amber",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Rose => "rose",
            Self::Slate => "slate",
        }
    }

    /// The color of that name, if there is one.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Amber,
            Self::Blue,
            Self::Green,
            Self::Rose,
            Self::Slate,
        ]
        .into_iter()
        .find(|color| color.as_str() == name)
    }
}

/// A saved position in a book, with a short preview of the text around it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    /// UUID.
    pub id: String,
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Position inside that chapter, in Unicode scalar values.
    pub char_offset: usize,
    /// About 60 characters of chapter text around the position.
    pub excerpt: String,
    /// Name the reader gave the bookmark.
    pub label: Option<String>,
    /// Creation time: Unix epoch milliseconds.
    pub created_at: i64,
}

/// A highlighted range of chapter text with an optional note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    /// UUID.
    pub id: String,
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Start of the highlighted range, in Unicode scalar values (inclusive).
    pub start_char: usize,
    /// End of the highlighted range, in Unicode scalar values (exclusive).
    pub end_char: usize,
    /// The highlighted text.
    pub quote_exact: String,
    /// Up to 32 characters that precede the quote.
    pub quote_prefix: String,
    /// Up to 32 characters that follow the quote.
    pub quote_suffix: String,
    /// Color of the highlight.
    pub color: HighlightColor,
    /// The reader's note, Markdown plain text.
    pub note: String,
    /// Creation time: Unix epoch milliseconds.
    pub created_at: i64,
    /// Time of the last change: Unix epoch milliseconds.
    pub updated_at: i64,
}

fn read_bookmark(row: &Row<'_>) -> rusqlite::Result<Bookmark> {
    Ok(Bookmark {
        id: row.get(0)?,
        book_id: row.get(1)?,
        spine_index: count(row.get(2)?)?,
        char_offset: count(row.get(3)?)?,
        excerpt: row.get(4)?,
        label: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn read_annotation(row: &Row<'_>) -> rusqlite::Result<Annotation> {
    let color: String = row.get(8)?;
    Ok(Annotation {
        id: row.get(0)?,
        book_id: row.get(1)?,
        spine_index: count(row.get(2)?)?,
        start_char: count(row.get(3)?)?,
        end_char: count(row.get(4)?)?,
        quote_exact: row.get(5)?,
        quote_prefix: row.get(6)?,
        quote_suffix: row.get(7)?,
        color: HighlightColor::from_name(&color).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                8,
                Type::Text,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unknown highlight color {color:?}"),
                )),
            )
        })?,
        note: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn get_annotation(conn: &rusqlite::Connection, id: &str) -> Result<Option<Annotation>> {
    conn.query_row(
        &format!("SELECT {ANNOTATION_COLUMNS} FROM annotations WHERE id = ?1"),
        [id],
        read_annotation,
    )
    .optional()
    .map_err(|e| storage("cannot read the annotation", e))
}

impl Store {
    /// Bookmarks of a book in reading order.
    pub fn list_bookmarks(&self, book_id: &BookId) -> Result<Vec<Bookmark>> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {BOOKMARK_COLUMNS} FROM bookmarks WHERE book_id = ?1 \
                 ORDER BY spine_index, char_offset, created_at, id"
            ))
            .map_err(|e| storage("cannot list the bookmarks", e))?;
        let rows = stmt
            .query_map([book_id.as_str()], read_bookmark)
            .map_err(|e| storage("cannot list the bookmarks", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| storage("cannot list the bookmarks", e))?);
        }
        Ok(out)
    }

    /// Stores a new bookmark.
    pub fn insert_bookmark(&self, bookmark: &Bookmark) -> Result<()> {
        self.lock()
            .execute(
                "INSERT INTO bookmarks (id, book_id, spine_index, char_offset, excerpt, label, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    bookmark.id,
                    bookmark.book_id,
                    bookmark.spine_index as i64,
                    bookmark.char_offset as i64,
                    bookmark.excerpt,
                    bookmark.label,
                    bookmark.created_at,
                ],
            )
            .map_err(|e| storage("cannot save the bookmark", e))?;
        Ok(())
    }

    /// Removes a bookmark. Answers whether it existed.
    pub fn delete_bookmark(&self, id: &str) -> Result<bool> {
        let removed = self
            .lock()
            .execute("DELETE FROM bookmarks WHERE id = ?1", [id])
            .map_err(|e| storage("cannot remove the bookmark", e))?;
        Ok(removed > 0)
    }

    /// Annotations of a book in reading order — of one chapter only when `spine_index` is given.
    pub fn list_annotations(
        &self,
        book_id: &BookId,
        spine_index: Option<usize>,
    ) -> Result<Vec<Annotation>> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {ANNOTATION_COLUMNS} FROM annotations \
                 WHERE book_id = ?1 AND (?2 IS NULL OR spine_index = ?2) \
                 ORDER BY spine_index, start_char, created_at, id"
            ))
            .map_err(|e| storage("cannot list the annotations", e))?;
        let rows = stmt
            .query_map(
                params![book_id.as_str(), spine_index.map(|index| index as i64)],
                read_annotation,
            )
            .map_err(|e| storage("cannot list the annotations", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| storage("cannot list the annotations", e))?);
        }
        Ok(out)
    }

    /// Stores a new annotation.
    pub fn insert_annotation(&self, annotation: &Annotation) -> Result<()> {
        self.lock()
            .execute(
                "INSERT INTO annotations (id, book_id, spine_index, start_char, end_char, quote_exact, \
                 quote_prefix, quote_suffix, color, note, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    annotation.id,
                    annotation.book_id,
                    annotation.spine_index as i64,
                    annotation.start_char as i64,
                    annotation.end_char as i64,
                    annotation.quote_exact,
                    annotation.quote_prefix,
                    annotation.quote_suffix,
                    annotation.color.as_str(),
                    annotation.note,
                    annotation.created_at,
                    annotation.updated_at,
                ],
            )
            .map_err(|e| storage("cannot save the annotation", e))?;
        Ok(())
    }

    /// Changes the color and the note of an annotation; `None` leaves a field as it is.
    /// Answers the annotation as it is now, or `None` when there is none with that id.
    pub fn update_annotation(
        &self,
        id: &str,
        color: Option<HighlightColor>,
        note: Option<&str>,
        updated_at: i64,
    ) -> Result<Option<Annotation>> {
        let conn = self.lock();
        let changed = conn
            .execute(
                "UPDATE annotations \
                 SET color = COALESCE(?2, color), note = COALESCE(?3, note), updated_at = ?4 \
                 WHERE id = ?1",
                params![id, color.map(HighlightColor::as_str), note, updated_at],
            )
            .map_err(|e| storage("cannot update the annotation", e))?;
        if changed == 0 {
            return Ok(None);
        }
        get_annotation(&conn, id)
    }

    /// Removes an annotation. Answers whether it existed.
    pub fn delete_annotation(&self, id: &str) -> Result<bool> {
        let removed = self
            .lock()
            .execute("DELETE FROM annotations WHERE id = ?1", [id])
            .map_err(|e| storage("cannot remove the annotation", e))?;
        Ok(removed > 0)
    }
}
