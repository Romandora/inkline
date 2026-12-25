//! Store behaviour on a temporary database: schema, CRUD, cascade and search.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use inkline_core::book_id::BookId;
use inkline_core::epub::BookMetadata;
use tempfile::TempDir;

use super::schema::SCHEMA_VERSION;
use super::{
    Annotation, BookRecord, Bookmark, ChapterText, HighlightColor, InklineError, ReadingProgress,
    Store,
};

fn open(dir: &TempDir) -> Store {
    Store::open(&dir.path().join("inkline.db")).unwrap()
}

/// A synthetic id: `hex` repeated to 64 characters.
fn id(hex: &str) -> BookId {
    BookId::parse(&hex.repeat(64 / hex.len())).unwrap()
}

fn record(id: BookId, title: &str, last_opened_at: i64) -> BookRecord {
    BookRecord {
        book_id: id,
        file_path: format!("/books/{title}.epub"),
        file_size: 1,
        metadata: BookMetadata {
            title: title.to_owned(),
            authors: vec!["作者".to_owned()],
            language: Some("zh".to_owned()),
            publisher: None,
            description: None,
            identifier: None,
        },
        cover_href: None,
        spine_count: 2,
        added_at: 1,
        last_opened_at,
        indexed_at: None,
    }
}

fn index(store: &Store, id: &BookId, texts: &[&str], at: i64) {
    let chapters: Vec<ChapterText> = texts
        .iter()
        .enumerate()
        .map(|(spine_index, plain_text)| ChapterText {
            spine_index,
            chapter_title: format!("Chapter {}", spine_index + 1),
            plain_text: (*plain_text).to_owned(),
        })
        .collect();
    store.replace_chapter_texts(id, &chapters, at).unwrap();
}

fn annotation(id: &str, book_id: &BookId, start: usize, end: usize) -> Annotation {
    Annotation {
        id: id.to_owned(),
        book_id: book_id.to_string(),
        spine_index: 1,
        start_char: start,
        end_char: end,
        quote_exact: "quote".to_owned(),
        quote_prefix: String::new(),
        quote_suffix: String::new(),
        color: HighlightColor::Amber,
        note: String::new(),
        created_at: 10,
        updated_at: 10,
    }
}

const FIRST: &str = "系统架构设计是一门艺术。The Quick Brown Fox jumps over the lazy dog.\
人工智能 AI 技术正在改变架构。100% 纯棉 a_b OR NEAR (x) \"quoted\" *star -dash ^caret colon: value";
const SECOND: &str = "SQLite 的 WAL 模式让读写互不阻塞。Database design matters.";
const OTHER: &str = "另一本书也谈架构。More architecture here.";

#[test]
fn schema_is_applied_idempotently_with_the_required_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("inkline.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let store = Store::open(&path).unwrap();
    // Opening again is a no-op, and a second handle shares the file.
    drop(Store::open(&path).unwrap());

    let conn = store.connection();
    let version: i64 = conn.pragma_query_one(None, "user_version").unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    let foreign_keys: i64 = conn.pragma_query_one(None, "foreign_keys").unwrap();
    assert_eq!(foreign_keys, 1);
    let busy_timeout: i64 = conn.pragma_query_one(None, "busy_timeout").unwrap();
    assert_eq!(busy_timeout, 5000);
    let synchronous: i64 = conn.pragma_query_one(None, "synchronous").unwrap();
    assert_eq!(synchronous, 1, "NORMAL");

    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master \
             WHERE type IN ('table', 'index', 'trigger') AND name NOT LIKE 'sqlite_%'",
        )
        .unwrap();
    let names: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for expected in [
        "books",
        "idx_books_last_opened",
        "reading_progress",
        "bookmarks",
        "idx_bookmarks_book",
        "annotations",
        "idx_annotations_book_spine",
        "chapter_texts",
        "chapter_fts",
        "chapter_texts_ai",
        "chapter_texts_ad",
        "chapter_texts_au",
        "settings",
    ] {
        assert!(
            names.contains(&expected.to_owned()),
            "{expected} is missing"
        );
    }
    // The index really is a trigram FTS5 table over the chapter texts.
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'chapter_fts'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let lower = sql.to_ascii_lowercase();
    assert!(lower.contains("fts5") && lower.contains("trigram"), "{sql}");
    assert!(lower.contains("content='chapter_texts'"), "{sql}");
}

#[test]
fn a_newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inkline.db");
    drop(Store::open(&path).unwrap());
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.pragma_update(None, "user_version", 99_i64).unwrap();
    drop(raw);
    assert!(matches!(Store::open(&path), Err(InklineError::Storage(_))));
}

#[test]
fn books_are_upserted_listed_resolved_and_removed_with_cascade() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let first = id("ab");
    let second = id("ac");
    let third = id("ff");
    store
        .upsert_book(&record(first.clone(), "Zeta", 10))
        .unwrap();
    store
        .upsert_book(&record(second.clone(), "Alpha", 30))
        .unwrap();
    store
        .upsert_book(&record(third.clone(), "Beta", 20))
        .unwrap();

    // Opening a known book again refreshes where it is, not when it was added.
    let mut moved = record(first.clone(), "Zeta", 40);
    moved.file_path = "/elsewhere/zeta.epub".to_owned();
    moved.added_at = 999;
    store.upsert_book(&moved).unwrap();
    let record = store.get_book(&first).unwrap().unwrap();
    assert_eq!(record.file_path, "/elsewhere/zeta.epub");
    assert_eq!(record.added_at, 1);
    assert_eq!(record.last_opened_at, 40);
    assert_eq!(record.metadata.authors, vec!["作者".to_owned()]);
    assert!(store.get_book(&id("00")).unwrap().is_none());

    // Most recently opened first.
    let titles: Vec<String> = store
        .list_books(None, 10)
        .unwrap()
        .into_iter()
        .map(|(record, _)| record.metadata.title)
        .collect();
    assert_eq!(titles, ["Zeta", "Alpha", "Beta"]);
    assert_eq!(store.list_books(None, 2).unwrap().len(), 2);
    assert_eq!(store.list_books(Some("  "), 10).unwrap().len(), 3);
    // Title and author search; `%` and `_` are literal, and ASCII case does not matter.
    let found = |query: &str| store.list_books(Some(query), 10).unwrap().len();
    assert_eq!(found("beta"), 1);
    assert_eq!(found("作者"), 3);
    assert_eq!(found("100%_"), 0);

    // A prefix has to name one book.
    let ids = store.book_ids_with_prefix("ababab").unwrap();
    assert_eq!(ids, vec![first.to_string()]);
    assert_eq!(store.book_ids_with_prefix("a").unwrap().len(), 2);
    assert!(store.book_ids_with_prefix("ab").unwrap().len() == 1);

    // Everything that belonged to a book goes with it.
    store
        .save_progress(&ReadingProgress {
            book_id: first.to_string(),
            spine_index: 1,
            char_offset: 5,
            scroll_ratio: 0.5,
            overall_percent: 60.0,
            updated_at: 50,
        })
        .unwrap();
    store
        .insert_bookmark(&Bookmark {
            id: "bm".to_owned(),
            book_id: first.to_string(),
            spine_index: 0,
            char_offset: 0,
            excerpt: "ex".to_owned(),
            label: None,
            created_at: 1,
        })
        .unwrap();
    store
        .insert_annotation(&annotation("an", &first, 0, 4))
        .unwrap();
    index(&store, &first, &[FIRST, SECOND], 60);
    assert!(
        !store
            .search(Some(&first), "架构设计", 10)
            .unwrap()
            .is_empty()
    );

    assert!(store.remove_book(&first).unwrap());
    assert!(!store.remove_book(&first).unwrap());
    assert!(store.get_book(&first).unwrap().is_none());
    assert!(store.get_progress(&first).unwrap().is_none());
    assert!(store.list_bookmarks(&first).unwrap().is_empty());
    assert!(store.list_annotations(&first, None).unwrap().is_empty());
    assert_eq!(store.index_summary(&first).unwrap(), None);
    assert!(
        store
            .search(Some(&first), "架构设计", 10)
            .unwrap()
            .is_empty()
    );
    assert!(store.search(None, "架构设计", 10).unwrap().is_empty());
    // The other books are untouched.
    assert_eq!(store.list_books(None, 10).unwrap().len(), 2);
}

#[test]
fn progress_bookmarks_and_annotations_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let book = id("11");
    store.upsert_book(&record(book.clone(), "One", 1)).unwrap();

    // A book that is not in the library cannot get progress: the foreign key holds.
    assert!(matches!(
        store.save_progress(&ReadingProgress {
            book_id: id("22").to_string(),
            spine_index: 0,
            char_offset: 0,
            scroll_ratio: 0.0,
            overall_percent: 0.0,
            updated_at: 1,
        }),
        Err(InklineError::Storage(_))
    ));
    let progress = |spine_index, char_offset, updated_at| ReadingProgress {
        book_id: book.to_string(),
        spine_index,
        char_offset,
        scroll_ratio: 0.25,
        overall_percent: 12.5,
        updated_at,
    };
    store.save_progress(&progress(0, 3, 1)).unwrap();
    store.save_progress(&progress(2, 900, 2)).unwrap();
    assert_eq!(
        store.get_progress(&book).unwrap(),
        Some(progress(2, 900, 2))
    );

    let bookmark = |id: &str, spine_index, char_offset| Bookmark {
        id: id.to_owned(),
        book_id: book.to_string(),
        spine_index,
        char_offset,
        excerpt: format!("excerpt {id}"),
        label: Some(format!("label {id}")),
        created_at: 1,
    };
    store.insert_bookmark(&bookmark("b2", 1, 10)).unwrap();
    store.insert_bookmark(&bookmark("b1", 0, 50)).unwrap();
    store.insert_bookmark(&bookmark("b3", 1, 5)).unwrap();
    let listed = store.list_bookmarks(&book).unwrap();
    assert_eq!(
        listed.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
        ["b1", "b3", "b2"]
    );
    assert!(store.delete_bookmark("b1").unwrap());
    assert!(!store.delete_bookmark("b1").unwrap());

    store
        .insert_annotation(&annotation("a1", &book, 0, 4))
        .unwrap();
    store
        .insert_annotation(&annotation("a2", &book, 10, 20))
        .unwrap();
    assert!(matches!(
        store.insert_annotation(&annotation("bad", &book, 7, 7)),
        Err(InklineError::Storage(_))
    ));

    // A partial update leaves the other fields alone.
    let updated = store
        .update_annotation("a2", Some(HighlightColor::Rose), Some("see p. 3"), 99)
        .unwrap()
        .unwrap();
    assert_eq!(updated.color, HighlightColor::Rose);
    assert_eq!(updated.note, "see p. 3");
    assert_eq!(updated.updated_at, 99);
    assert_eq!(updated.created_at, 10);
    assert_eq!(updated.quote_exact, "quote");
    let untouched = store
        .update_annotation("a2", None, None, 100)
        .unwrap()
        .unwrap();
    assert_eq!(
        (untouched.color.as_str(), untouched.note.as_str()),
        ("rose", "see p. 3")
    );
    assert_eq!(
        store.update_annotation("missing", None, None, 1).unwrap(),
        None
    );

    let all = store.list_annotations(&book, None).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].color, HighlightColor::Amber);
    let first_chapter = store.list_annotations(&book, Some(1)).unwrap();
    assert_eq!(first_chapter.len(), 2);
    assert!(store.list_annotations(&book, Some(0)).unwrap().is_empty());
    assert_eq!(first_chapter[0].id, "a1");
    assert!(store.list_annotations(&book, Some(7)).unwrap().is_empty());

    assert!(store.delete_annotation("a1").unwrap());
    assert!(!store.delete_annotation("a1").unwrap());
    assert_eq!(store.list_annotations(&book, None).unwrap().len(), 1);

    // The JSON shape the contract promises.
    let json = serde_json::to_string(&annotation("a", &book, 0, 4)).unwrap();
    assert!(json.contains("\"color\":\"amber\""), "{json}");
    assert_eq!(
        serde_json::to_string(&HighlightColor::Slate).unwrap(),
        "\"slate\""
    );
    assert_eq!(
        HighlightColor::from_name("rose"),
        Some(HighlightColor::Rose)
    );
    assert_eq!(HighlightColor::from_name("pink"), None);

    assert_eq!(store.get_setting("reader").unwrap(), None);
    store.set_setting("reader", "{\"a\":1}", 5).unwrap();
    store.set_setting("reader", "{\"a\":2}", 6).unwrap();
    assert_eq!(
        store.get_setting("reader").unwrap().as_deref(),
        Some("{\"a\":2}")
    );
}

#[test]
fn search_routes_by_query_length_and_treats_fts_syntax_literally() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let book = id("ab");
    let other = id("cd");
    store
        .upsert_book(&record(book.clone(), "First", 10))
        .unwrap();
    store
        .upsert_book(&record(other.clone(), "Other", 20))
        .unwrap();
    index(&store, &book, &[FIRST, SECOND], 10);
    index(&store, &other, &[OTHER], 20);
    let chapters = [FIRST, SECOND];
    let search = |query: &str, limit| store.search(Some(&book), query, limit).unwrap();

    // (query, chapters of `book` that contain it)
    for (query, expected) in [
        // Two characters of Chinese, two of English: the fallback scan.
        ("架构", vec![0]),
        ("AI", vec![0]),
        ("读写", vec![1]),
        // Three or more: FTS5 trigram, case-insensitive.
        ("架构设计", vec![0]),
        ("dog", vec![0]),
        ("Quick Brown Fox", vec![0]),
        ("WAL", vec![1]),
        ("Database design", vec![1]),
        // FTS5 syntax and LIKE wildcards are ordinary characters in both engines.
        ("100%", vec![0]),
        ("a_b", vec![0]),
        ("OR", vec![0]),
        ("NEAR", vec![0]),
        ("(x)", vec![0]),
        ("\"quoted\"", vec![0]),
        ("*star", vec![0]),
        ("-dash", vec![0]),
        ("^caret", vec![0]),
        ("colon:", vec![0]),
        ("-", vec![0]),
        ("%", vec![0]),
        ("OR AND NOT", vec![]),
        ("zzz", vec![]),
        ("zz", vec![]),
    ] {
        let hits = search(query, 10);
        let mut found: Vec<usize> = hits.iter().map(|hit| hit.spine_index).collect();
        found.dedup(); // chapters, however often each one contains the query
        assert_eq!(found, expected, "{query:?}");
        for hit in &hits {
            let text = chapters[hit.spine_index];
            let matched: String = text
                .chars()
                .skip(hit.char_offset)
                .take(hit.match_len)
                .collect();
            assert_eq!(
                matched.to_lowercase(),
                query.to_lowercase(),
                "{query:?} at {}",
                hit.char_offset
            );
            assert_eq!(matched.chars().count(), hit.match_len);
            // The highlighted part of the snippet is the match, and the offset points at it.
            let highlighted: String = hit
                .snippet
                .chars()
                .skip(hit.highlight_start)
                .take(hit.highlight_end - hit.highlight_start)
                .collect();
            assert_eq!(highlighted, matched, "{query:?}");
            let window_start = hit.char_offset.saturating_sub(40);
            assert_eq!(hit.highlight_start, hit.char_offset - window_start);
            assert_eq!(
                hit.snippet,
                text.chars()
                    .skip(window_start)
                    .take(40 + hit.match_len + 40)
                    .collect::<String>()
            );
            assert_eq!(
                hit.chapter_title,
                format!("Chapter {}", hit.spine_index + 1)
            );
            assert_eq!(hit.book_id, book.to_string());
        }
    }
    // Offsets are Unicode scalar values: 系统 then 架构 at 2; after the 44-character English
    // sentence and 人工智能 AI 技术正在改变, again at 70. Several matches, several hits.
    let hits = search("架构", 10);
    assert_eq!(
        hits.iter().map(|hit| hit.char_offset).collect::<Vec<_>>(),
        [2, 70]
    );
    assert_eq!(search("架构", 1).len(), 1);
    // Empty, blank and NUL-only queries are not errors.
    assert!(search("", 10).is_empty());
    assert!(search("  \t\n", 10).is_empty());
    assert!(search("\0", 10).is_empty());
    assert!(search("架构", 0).is_empty());

    // Library-wide: every book, the most recently opened one first in the fallback.
    let all = store.search(None, "架构", 10).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].book_id, other.to_string());
    assert_eq!(all[1].book_id, book.to_string());
    assert_eq!(all[1].char_offset, 2);
    let unknown = store.search(Some(&id("00")), "架构", 10).unwrap();
    assert!(unknown.is_empty());

    assert_eq!(
        store.index_summary(&book).unwrap(),
        Some(super::IndexSummary {
            chapters_indexed: 2,
            total_chars: FIRST.chars().count() + SECOND.chars().count(),
            indexed_at: 10,
        })
    );
    assert_eq!(
        store.chapter_char_counts(&book).unwrap(),
        vec![(0, FIRST.chars().count()), (1, SECOND.chars().count())]
    );
    assert_eq!(
        store.chapter_titles(&book).unwrap(),
        vec![(0, "Chapter 1".to_owned()), (1, "Chapter 2".to_owned())]
    );
}

#[test]
fn the_fts_index_follows_chapter_texts() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let book = id("ab");
    store.upsert_book(&record(book.clone(), "One", 1)).unwrap();
    index(&store, &book, &[FIRST], 1);
    assert!(
        !store
            .search(None, "Quick Brown Fox", 10)
            .unwrap()
            .is_empty()
    );

    // Re-indexing replaces the text everywhere, the FTS5 index included.
    index(&store, &book, &[OTHER], 2);
    assert!(
        store
            .search(None, "Quick Brown Fox", 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        !store
            .search(None, "More architecture", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.index_summary(&book).unwrap().unwrap().indexed_at, 2);
}

#[test]
fn letters_fold_the_same_way_in_the_index_and_in_the_snippet() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let book = id("ef");
    store
        .upsert_book(&record(book.clone(), "Accents", 1))
        .unwrap();
    // Written with code points, so that the letters are what the case says they are:
    // `ΟΔΟΣ` ends in sigma, `ſ` is the long s, `µ` the micro sign.
    index(
        &store,
        &book,
        &[
            "École À ÉCOUTER \u{0130}stanbul \u{039F}\u{0394}\u{039F}\u{03A3}",
            "a\u{0345}bq a\u{1FBE}\u{03B1}z a\u{1E9B}zq \u{017F}tra\u{00DF}e x \u{00B5}m",
        ],
        1,
    );
    let search = |query: &str| store.search(Some(&book), query, 10).unwrap();

    // Three characters or more: FTS5 folds letters of any alphabet, and the occurrence it
    // matched is located again on the Rust side, in Unicode scalar values.
    for (query, spine_index, at, len) in [
        ("école", 0, 0, 5),
        ("ÉCOLE", 0, 0, 5),
        ("écouter", 0, 8, 7),
        ("\u{0130}STANBUL", 0, 16, 8),
        // Case folding identifies letters that lower-casing leaves apart.
        ("\u{03BF}\u{03B4}\u{03BF}\u{03C2}", 0, 25, 4), // final sigma for capital sigma
        ("a\u{03B9}bq", 1, 0, 4),                       // iota for ypogegrammeni
        ("a\u{03B9}\u{03B1}z", 1, 5, 4),                // iota for prosgegrammeni
        ("a\u{1E61}zq", 1, 10, 4),                      // ṡ for ẛ
        ("stra", 1, 15, 4),                             // s for the long s
        ("x \u{03BC}m", 1, 22, 4),                      // μ for the micro sign
    ] {
        let hits = search(query);
        assert_eq!(hits.len(), 1, "{query:?}: {hits:?}");
        assert_eq!(
            (hits[0].spine_index, hits[0].char_offset, hits[0].match_len,),
            (spine_index, at, len),
            "{query:?}"
        );
    }

    // Short queries fold case like the index does (M2-07): `éc` finds `Éc` although
    // SQLite's own `lower()` would not.
    for query in ["Éc", "éc", "éC"] {
        assert_eq!(
            search(query)
                .iter()
                .map(|hit| hit.char_offset)
                .collect::<Vec<_>>(),
            [0, 8],
            "{query:?}"
        );
    }
}

#[test]
fn short_queries_fold_non_ascii_case_like_long_ones_do() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let book = id("34");
    let other = id("56");
    store
        .upsert_book(&record(book.clone(), "First", 10))
        .unwrap();
    store
        .upsert_book(&record(other.clone(), "Other", 20))
        .unwrap();
    let text = "Éclair and Übung \u{03A3}\u{038A}\u{03A3}\u{03A5}\u{03A6}\u{039F}\u{03A3}";
    index(&store, &book, &[text], 10);
    index(&store, &other, &["übungen überall"], 20);
    let search = |query: &str| store.search(Some(&book), query, 10).unwrap();

    // One or two characters with a non-ASCII letter in them: found whatever their case.
    for (query, expected) in [
        ("üb", vec![11]),
        ("Üb", vec![11]),
        ("bu", vec![12]),
        ("é", vec![0]),
        ("\u{03C3}\u{038A}", vec![17]),
        // Still literal, and still no operators.
        ("%b", Vec::new()),
        ("ün", Vec::new()),
        ("zz", Vec::new()),
    ] {
        let hits = search(query);
        let offsets: Vec<usize> = hits.iter().map(|hit| hit.char_offset).collect();
        assert_eq!(offsets, expected, "{query:?}");
        for hit in hits {
            let matched: String = text
                .chars()
                .skip(hit.char_offset)
                .take(hit.match_len)
                .collect();
            assert_eq!(matched.to_lowercase(), query.to_lowercase(), "{query:?}");
        }
    }
    // The fast path as it was: queries that ASCII `lower()` handles completely.
    assert_eq!(search("an").len(), 1);
    assert_eq!(search("bu").len(), 1);
    // Library-wide, the most recently opened book first, and `limit` counts hits.
    // Library-wide, the most recently opened book first, and `limit` counts hits: `other`
    // holds the query twice.
    let all: Vec<String> = store
        .search(None, "üb", 10)
        .unwrap()
        .iter()
        .map(|hit| hit.book_id.clone())
        .collect();
    assert_eq!(
        all,
        [other.to_string(), other.to_string(), book.to_string()]
    );
    assert_eq!(store.search(None, "ü", 1).unwrap().len(), 1);
}

#[test]
fn the_library_search_matches_titles_and_authors_not_the_json_around_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let mut clean = record(id("9a"), "Clean Book", 1);
    clean.metadata.authors = vec!["Alice".to_owned()];
    store.upsert_book(&clean).unwrap();
    let found = |query: &str| store.list_books(Some(query), 10).unwrap().len();
    for punctuation in ["[", "]", "\"", ",", "[\"", "authors"] {
        assert_eq!(found(punctuation), 0, "{punctuation:?}");
    }
    assert_eq!(found("Alice"), 1);
    assert_eq!(found("alice"), 1);
    assert_eq!(found("clean"), 1);
    assert_eq!(found("Bob"), 0);
}
