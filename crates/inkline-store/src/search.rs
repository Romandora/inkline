//! Full-text search: the FTS5 `trigram` index for queries of at least three characters, a
//! scan for shorter ones, and the snippet every hit carries (docs/02 §4.3, ADR-05).
//!
//! Both engines answer the same way. The query is always matched literally — it is handed to
//! FTS5 as a quoted phrase with its quotes doubled, and to the scan through `instr` rather than
//! `LIKE`, so `"`, `*`, `OR`, `NEAR` and `(` are ordinary characters and nothing can inject
//! query syntax. Positions are then located on the Rust side, folding case the way the
//! tokenizer does (see [`fold`]), and counted in Unicode scalar values, the unit of every
//! offset in Inkline.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use inkline_core::book_id::BookId;

use crate::Store;
use crate::error::{Result, count, storage};

/// Queries shorter than this, in Unicode scalar values, go to the fallback scan: the trigram
/// tokenizer cannot see anything under three characters.
pub const FTS_MIN_QUERY_CHARS: usize = 3;

/// How many characters of context a snippet shows on either side of a match.
pub const SNIPPET_CONTEXT_CHARS: usize = 40;

/// Chapters are read in this order of relevance. `?2 IS NULL` searches the whole library.
const FTS_SQL: &str = "SELECT ct.book_id, ct.spine_index, ct.chapter_title, ct.plain_text \
     FROM chapter_fts \
     JOIN chapter_texts ct ON ct.id = chapter_fts.rowid \
     WHERE chapter_fts MATCH ?1 AND (?2 IS NULL OR ct.book_id = ?2) \
     ORDER BY bm25(chapter_fts), ct.book_id, ct.spine_index \
     LIMIT ?3";

/// The short-query fallback (docs/02 §4.3): most recently opened books first.
const SCAN_SQL: &str = "SELECT ct.book_id, ct.spine_index, ct.chapter_title, ct.plain_text \
     FROM chapter_texts ct \
     JOIN books b ON b.book_id = ct.book_id \
     WHERE instr(lower(ct.plain_text), lower(?1)) > 0 AND (?2 IS NULL OR ct.book_id = ?2) \
     ORDER BY b.last_opened_at DESC, ct.book_id, ct.spine_index \
     LIMIT ?3";

/// The fallback for a query with a letter beyond ASCII in it. SQLite's `lower()` folds ASCII
/// only, so such a query is not filtered here at all: the chapters are handed to the Rust
/// side, which folds case as the index does.
const SCAN_FOLDING_SQL: &str = "SELECT ct.book_id, ct.spine_index, ct.chapter_title, ct.plain_text \
     FROM chapter_texts ct \
     JOIN books b ON b.book_id = ct.book_id \
     WHERE ?2 IS NULL OR ct.book_id = ?2 \
     ORDER BY b.last_opened_at DESC, ct.book_id, ct.spine_index \
     LIMIT ?3";

/// Whether a query can match anything: a blank one, or one made of NUL characters only,
/// cannot — and need not be searched for at all.
pub fn is_blank_query(query: &str) -> bool {
    query.trim().chars().all(|c| c == '\0')
}

/// One occurrence of the query in a chapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Title the chapter was indexed under.
    pub chapter_title: String,
    /// Where the match starts in the chapter's plain text, in Unicode scalar values.
    pub char_offset: usize,
    /// Length of the match, in Unicode scalar values.
    pub match_len: usize,
    /// The text around the match: up to [`SNIPPET_CONTEXT_CHARS`] characters on either side.
    pub snippet: String,
    /// Start of the match inside `snippet`, in Unicode scalar values.
    pub highlight_start: usize,
    /// End of the match inside `snippet`, in Unicode scalar values (exclusive).
    pub highlight_end: usize,
}

/// One chapter's plain text, the content the index is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterText {
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Title the chapter is listed under in search results.
    pub chapter_title: String,
    /// Normalized plain text (docs/02 §3).
    pub plain_text: String,
}

/// What is known about the index of a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexSummary {
    /// Number of chapters in the index.
    pub chapters_indexed: usize,
    /// Sum of their character counts, in Unicode scalar values.
    pub total_chars: usize,
    /// When the index was built: Unix epoch milliseconds.
    pub indexed_at: i64,
}

struct MatchedChapter {
    book_id: String,
    spine_index: usize,
    chapter_title: String,
    plain_text: String,
}

fn read_chapter(row: &rusqlite::Row<'_>) -> rusqlite::Result<MatchedChapter> {
    Ok(MatchedChapter {
        book_id: row.get(0)?,
        spine_index: count(row.get(1)?)?,
        chapter_title: row.get(2)?,
        plain_text: row.get(3)?,
    })
}

/// Whether a query has a letter beyond ASCII whose case the index folds and SQLite's
/// `lower()` does not: filtering in SQL could then miss an occurrence.
fn folds_case_beyond_ascii(query: &str) -> bool {
    query.chars().any(|c| {
        !c.is_ascii()
            && c.to_lowercase().collect::<String>() != c.to_uppercase().collect::<String>()
    })
}

/// The hits for `query` in one book (`book_id`) or in the whole library (`None`), best first
/// and at most `limit` of them. Chapters are read one at a time, and only as many as it
/// takes: the scan that cannot filter in SQL never holds more than one of them.
fn search_hits(
    conn: &Connection,
    book_id: Option<&BookId>,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchHit>> {
    let (sql, pattern, chapter_limit) = if query.chars().count() >= FTS_MIN_QUERY_CHARS {
        // A quoted phrase is matched literally; inside it, a quote is written twice.
        (
            FTS_SQL,
            format!("\"{}\"", query.replace('"', "\"\"")),
            limit,
        )
    } else if folds_case_beyond_ascii(query) {
        (SCAN_FOLDING_SQL, query.to_owned(), usize::MAX)
    } else {
        (SCAN_SQL, query.to_owned(), limit)
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| storage("cannot prepare the search", e))?;
    let mut rows = stmt
        .query_map(
            params![
                pattern,
                book_id.map(BookId::as_str),
                chapter_limit.min(i64::MAX as usize) as i64
            ],
            read_chapter,
        )
        .map_err(|e| storage("cannot run the search", e))?;
    let mut hits = Vec::with_capacity(limit.min(64));
    while hits.len() < limit {
        let Some(chapter) = rows
            .next()
            .transpose()
            .map_err(|e| storage("cannot run the search", e))?
        else {
            break;
        };
        for (start, len) in find_matches(&chapter.plain_text, query) {
            if hits.len() == limit {
                return Ok(hits);
            }
            hits.push(hit(&chapter, start, len));
        }
    }
    Ok(hits)
}

/// A character as both engines compare it. Case folding, which the FTS5 tokenizer applies,
/// identifies a few lower-case letters with other ones that lower-casing leaves apart; they
/// are mapped the same way here, so that an occurrence the index reported is found again.
fn fold(c: char) -> std::char::ToLowercase {
    let c = match c {
        '\u{00B5}' => '\u{03BC}', // micro sign, with Greek small letter mu
        '\u{017F}' => 's',        // Latin small letter long s, with s
        '\u{0345}' | '\u{1FBE}' => '\u{03B9}', // Greek ypogegrammeni and prosgegrammeni, with iota
        '\u{03C2}' => '\u{03C3}', // Greek final sigma, with sigma
        '\u{1E9B}' => '\u{1E61}', // long s with dot above, with s with dot above
        other => other,
    };
    c.to_lowercase()
}

/// Every occurrence of `needle` in `text`, ignoring case as FTS5 does, as `(start, length)`
/// ranges of Unicode scalar values. Occurrences are not overlapped.
fn find_matches(text: &str, needle: &str) -> Vec<(usize, usize)> {
    // Folding a character can yield several (`İ` → `i̇`), so matches are found in the folded
    // text and mapped back through the offset at which each character starts.
    let mut folded = String::with_capacity(text.len());
    let mut starts = Vec::with_capacity(text.len());
    for c in text.chars() {
        starts.push(folded.len());
        folded.extend(fold(c));
    }
    starts.push(folded.len());
    let needle_folded: String = needle.chars().flat_map(fold).collect();
    let mut found = Vec::new();
    if needle_folded.is_empty() {
        return found;
    }
    let mut from = 0;
    while let Some(at) = folded.as_bytes()[from..]
        .windows(needle_folded.len())
        .position(|window| window == needle_folded.as_bytes())
    {
        let start_byte = from + at;
        from = start_byte + needle_folded.len();
        // An occurrence that starts or ends inside a multi-character fold has no range of its
        // own in the original text and is left out.
        if let (Ok(start), Ok(end)) = (
            starts.binary_search(&start_byte),
            starts.binary_search(&(start_byte + needle_folded.len())),
        ) {
            found.push((start, end - start));
        }
    }
    found
}

fn hit(chapter: &MatchedChapter, start: usize, len: usize) -> SearchHit {
    let window_start = start.saturating_sub(SNIPPET_CONTEXT_CHARS);
    let window_len = SNIPPET_CONTEXT_CHARS + len + SNIPPET_CONTEXT_CHARS;
    SearchHit {
        book_id: chapter.book_id.clone(),
        spine_index: chapter.spine_index,
        chapter_title: chapter.chapter_title.clone(),
        char_offset: start,
        match_len: len,
        snippet: chapter
            .plain_text
            .chars()
            .skip(window_start)
            .take(window_len)
            .collect(),
        highlight_start: start - window_start,
        highlight_end: start - window_start + len,
    }
}

impl Store {
    /// Replaces every indexed chapter of a book and marks the book indexed, in one
    /// transaction. The book has to be in the library.
    pub fn replace_chapter_texts(
        &self,
        book_id: &BookId,
        chapters: &[ChapterText],
        indexed_at: i64,
    ) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn
            .transaction()
            .map_err(|e| storage("cannot start writing the index", e))?;
        tx.execute(
            "DELETE FROM chapter_texts WHERE book_id = ?1",
            [book_id.as_str()],
        )
        .map_err(|e| storage("cannot clear the old index", e))?;
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO chapter_texts (book_id, spine_index, chapter_title, char_count, plain_text) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|e| storage("cannot prepare the index write", e))?;
            for chapter in chapters {
                insert
                    .execute(params![
                        book_id.as_str(),
                        chapter.spine_index as i64,
                        chapter.chapter_title,
                        chapter.plain_text.chars().count() as i64,
                        chapter.plain_text,
                    ])
                    .map_err(|e| storage("cannot write an indexed chapter", e))?;
            }
        }
        tx.execute(
            "UPDATE books SET indexed_at = ?2 WHERE book_id = ?1",
            params![book_id.as_str(), indexed_at],
        )
        .map_err(|e| storage("cannot record the indexing time", e))?;
        tx.commit()
            .map_err(|e| storage("cannot finish writing the index", e))
    }

    /// What the index of a book holds; `None` while the book is not indexed (or unknown).
    pub fn index_summary(&self, book_id: &BookId) -> Result<Option<IndexSummary>> {
        let conn = self.lock();
        let indexed_at = conn
            .query_row(
                "SELECT indexed_at FROM books WHERE book_id = ?1",
                [book_id.as_str()],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(|e| storage("cannot read the indexing time", e))?;
        let Some(indexed_at) = indexed_at.flatten() else {
            return Ok(None);
        };
        let (chapters, chars) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(char_count), 0) FROM chapter_texts WHERE book_id = ?1",
                [book_id.as_str()],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .map_err(|e| storage("cannot read the index size", e))?;
        Ok(Some(IndexSummary {
            chapters_indexed: count(chapters).map_err(|e| storage("index size", e))?,
            total_chars: count(chars).map_err(|e| storage("index size", e))?,
            indexed_at,
        }))
    }

    /// `(spine_index, char_count)` of every indexed chapter of a book, in reading order.
    pub fn chapter_char_counts(&self, book_id: &BookId) -> Result<Vec<(usize, usize)>> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT spine_index, char_count FROM chapter_texts \
                 WHERE book_id = ?1 ORDER BY spine_index",
            )
            .map_err(|e| storage("cannot read the chapter lengths", e))?;
        let rows = stmt
            .query_map([book_id.as_str()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| storage("cannot read the chapter lengths", e))?;
        let mut counts = Vec::new();
        for row in rows {
            let (index, chars) = row.map_err(|e| storage("cannot read the chapter lengths", e))?;
            counts.push((
                count(index).map_err(|e| storage("chapter lengths", e))?,
                count(chars).map_err(|e| storage("chapter lengths", e))?,
            ));
        }
        Ok(counts)
    }

    /// `(spine_index, chapter_title)` of every indexed chapter of a book, in reading order.
    pub fn chapter_titles(&self, book_id: &BookId) -> Result<Vec<(usize, String)>> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT spine_index, chapter_title FROM chapter_texts \
                 WHERE book_id = ?1 ORDER BY spine_index",
            )
            .map_err(|e| storage("cannot read the chapter titles", e))?;
        let rows = stmt
            .query_map([book_id.as_str()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| storage("cannot read the chapter titles", e))?;
        let mut titles = Vec::new();
        for row in rows {
            let (index, title) = row.map_err(|e| storage("cannot read the chapter titles", e))?;
            titles.push((
                count(index).map_err(|e| storage("chapter titles", e))?,
                title,
            ));
        }
        Ok(titles)
    }

    /// Searches one book (`book_id`) or the whole library (`None`). An empty query is not an
    /// error and yields no hits. At most `limit` hits are returned, best first.
    pub fn search(
        &self,
        book_id: Option<&BookId>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        if limit == 0 || is_blank_query(query) {
            return Ok(Vec::new());
        }
        let needle: String = query.trim().chars().filter(|c| *c != '\0').collect();
        search_hits(&self.lock(), book_id, &needle, limit)
    }
}
