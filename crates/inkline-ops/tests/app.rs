//! `InklineApp` end to end, on temporary EPUB files and temporary databases.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use inkline_core::book_id::BookId;
use inkline_core::epub::BookMetadata;
use inkline_core::sanitize::{FontPreset, ThemeMode};
use inkline_core::testutil::{EpubBuilder, TocSrc, XHTML_MEDIA_TYPE};
use inkline_ops::{
    AddAnnotationByQuoteInput, AssetPayload, CreateAnnotationInput, CreateBookmarkInput,
    HighlightColor, InklineApp, InklineError, LayoutMode, ReaderSettings, TextFormat,
    UpdateAnnotationInput, UpdateProgressInput,
};
use inkline_store::{BookRecord, Store};
use uuid::Uuid;

const NONCE: &str = "dGhpcy1pcy1hLXNpbXBsZS1ub25jZQ==";

struct Fixture {
    // Declared first so that it is dropped last: the applications reading from it go first.
    _dir: tempfile::TempDir,
    files: PathBuf,
    data_dir: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    Fixture {
        files: dir.path().join("books"),
        data_dir: dir.path().join("data"),
        _dir: dir,
    }
}

fn write_book(dir: &Path, name: &str, builder: EpubBuilder) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, builder.build()).unwrap();
    path
}

/// Two chapters with a table of contents, holding everything a search query can trip over.
fn sample_book() -> EpubBuilder {
    EpubBuilder::epub3()
        .title("设计数据密集型应用")
        .author("Martin Kleppmann")
        .language("zh")
        .chapter(
            "c1",
            "text/ch1.xhtml",
            r#"<h1>第一章 数据系统的基石</h1>
            <p>系统架构设计是一门艺术。The Quick Brown Fox jumps over the lazy dog.</p>
            <p>人工智能 AI 技术正在改变架构。100% 纯棉 a_b OR NEAR (x) "quoted" *star -dash ^caret colon: value</p>
            <p>Unicode 标量：中🚀文𠀋字</p>"#,
        )
        .chapter(
            "c2",
            "text/ch2.xhtml",
            "<h1>第二章 存储与检索</h1><p>SQLite 的 WAL 模式让读写互不阻塞。Database design matters.</p>",
        )
        .nav(&[
            TocSrc::leaf("数据系统的基石", "text/ch1.xhtml"),
            TocSrc::leaf("存储与检索", "text/ch2.xhtml#top"),
        ])
}

/// A chapter with active content plus one resource of every kind the host may serve.
fn rich_book() -> EpubBuilder {
    EpubBuilder::epub3()
        .title("带资源的书")
        .chapter(
            "c1",
            "text/ch1.xhtml",
            r#"<p onclick="alert(1)">Hello <script>alert(2)</script><img src="../images/cover.png" alt="cover"></p>"#,
        )
        .item(
            "cover",
            "images/cover.png",
            "image/png",
            "cover-image",
            b"\x89PNG\r\n\x1a\nnot-really-a-png",
        )
        .item(
            "style",
            "styles/main.css",
            "text/css",
            "",
            b"p{color:red}body{background:url(https://evil.example/x.png)}",
        )
        .item(
            "logo",
            "images/logo.svg",
            "image/svg+xml",
            "",
            br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(3)</script><rect width="1" height="1"/></svg>"#,
        )
        .item("font", "fonts/a.woff2", "font/woff2", "", b"wOF2fake")
        .item(
            "notes",
            "text/notes.xhtml",
            XHTML_MEDIA_TYPE,
            "",
            br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>note <script>alert(4)</script></p></body></html>"#,
        )
}

fn annotation(
    book_id: &str,
    spine_index: usize,
    start: usize,
    quote: &str,
    note: &str,
) -> CreateAnnotationInput {
    CreateAnnotationInput {
        book_id: book_id.to_owned(),
        spine_index,
        start_char: start,
        end_char: start + 4,
        quote_exact: quote.to_owned(),
        quote_prefix: String::new(),
        quote_suffix: String::new(),
        color: HighlightColor::Amber,
        note: note.to_owned(),
    }
}

fn is_invalid_argument<T: std::fmt::Debug>(result: Result<T, InklineError>) -> bool {
    matches!(result, Err(InklineError::InvalidArgument(_)))
}

/// Path, modification time and SHA-256 of every file under `dir`, sorted by path.
fn snapshot(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime, String)> {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            let sha256 = BookId::compute_file(&path).unwrap().to_string();
            (path, modified, sha256)
        })
        .collect()
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, files);
        } else {
            files.push(path);
        }
    }
}

/// Nothing was rewritten: every snapshotted file still has its modification time and its
/// content (docs/04: a source EPUB is never opened for writing).
fn assert_untouched(before: &[(PathBuf, std::time::SystemTime, String)]) {
    for (path, modified, sha256) in before {
        assert_eq!(
            std::fs::metadata(path).unwrap().modified().unwrap(),
            *modified,
            "{path:?} was rewritten"
        );
        assert_eq!(
            BookId::compute_file(path).unwrap().to_string(),
            *sha256,
            "{path:?} changed"
        );
    }
}

#[test]
fn moving_the_file_and_reopening_keeps_progress_bookmarks_and_annotations() {
    let fixture = fixture();
    let original = write_book(&fixture.files, "原版/book.epub", sample_book());
    let bytes = std::fs::read(&original).unwrap();
    let modified_before = std::fs::metadata(&original).unwrap().modified().unwrap();

    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let detail = app.open_book(&original).unwrap();
    let id = detail.summary.book_id.clone();
    assert_eq!(id, BookId::compute_file(&original).unwrap().to_string());
    assert_eq!(detail.summary.title, "设计数据密集型应用");
    assert_eq!(detail.summary.authors, vec!["Martin Kleppmann".to_owned()]);
    assert_eq!(detail.summary.language.as_deref(), Some("zh"));
    assert_eq!(detail.summary.spine_count, 2);
    assert_eq!(detail.spine.len(), 2);
    assert_eq!(detail.toc.len(), 2);
    assert_eq!(Path::new(&detail.summary.file_path), original);
    assert_eq!(detail.progress.overall_percent, 0.0);
    assert!(!detail.summary.has_cover);
    assert_eq!(
        app.list_library(None, 10).unwrap().len(),
        1,
        "opening a book puts it in the library"
    );

    let progress = app
        .save_progress(UpdateProgressInput {
            book_id: id.clone(),
            spine_index: 1,
            char_offset: 12,
            scroll_ratio: 0.5,
        })
        .unwrap();
    assert_eq!((progress.spine_index, progress.char_offset), (1, 12));
    // Before the index exists every chapter counts the same: the second of two, half seen.
    assert!(
        (progress.overall_percent - 75.0).abs() < 0.001,
        "{}",
        progress.overall_percent
    );
    let bookmark = app
        .add_bookmark(CreateBookmarkInput {
            book_id: id.clone(),
            spine_index: 0,
            char_offset: 5,
            label: Some("  起点  ".to_owned()),
        })
        .unwrap();
    assert_eq!(bookmark.label.as_deref(), Some("起点"));
    let saved = app
        .add_annotation(annotation(&id, 1, 0, "第二章 存储", "从这里继续"))
        .unwrap();

    // Nothing Inkline does changes the file.
    assert_eq!(std::fs::read(&original).unwrap(), bytes);
    assert_eq!(
        std::fs::metadata(&original).unwrap().modified().unwrap(),
        modified_before
    );

    let moved = fixture.files.join("挪走/重命名.epub");
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(&original, &moved).unwrap();
    let books_before = snapshot(&fixture.files);

    // A new application is a restart: nothing is cached, and the book is not where it was.
    let restarted = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    assert!(matches!(
        restarted.get_book(&id),
        Err(InklineError::FileNotFound(_))
    ));
    let library = restarted.list_library(None, 10).unwrap();
    assert_eq!(library.len(), 1);
    assert_eq!(library[0].overall_percent, 75.0);

    let reopened = restarted.open_book(&moved).unwrap();
    assert_eq!(reopened.summary.book_id, id, "the content is the identity");
    assert_eq!(Path::new(&reopened.summary.file_path), moved);
    assert_eq!(reopened.progress, progress);
    assert_eq!(restarted.list_bookmarks(&id).unwrap(), vec![bookmark]);
    assert_eq!(restarted.list_annotations(&id, None).unwrap(), vec![saved]);
    let chapter = restarted
        .read_chapter_text(&id, 1, TextFormat::Text, 0, usize::MAX)
        .unwrap();
    assert!(
        chapter.text.starts_with("第二章 存储与检索\nSQLite"),
        "{}",
        chapter.text
    );
    let library = restarted.list_library(None, 10).unwrap();
    assert_eq!(library.len(), 1);
    assert_eq!(Path::new(&library[0].file_path), moved);
    // The application that was running all along follows the book as well.
    assert_eq!(app.get_book(&id).unwrap().progress, progress);
    assert_eq!(
        Path::new(&app.get_book(&id).unwrap().summary.file_path),
        moved
    );
    // The file did not change through all of this either.
    assert_eq!(std::fs::read(&moved).unwrap(), bytes);
    assert_untouched(&books_before);
}

#[test]
fn search_finds_cjk_english_and_fts_symbols_by_query_length() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let chapter_text = |spine_index: usize| {
        app.read_chapter_text(&id, spine_index, TextFormat::Text, 0, usize::MAX)
            .unwrap()
            .text
    };
    let chapters = [chapter_text(0), chapter_text(1)];
    let titles = ["数据系统的基石", "存储与检索"];
    assert!(chapters[0].contains("架构设计") && chapters[1].contains("WAL"));

    // (query, chapters that contain it)
    for (query, expected) in [
        // One and two characters — Chinese and English — take the fallback scan.
        ("架", vec![0]),
        ("架构", vec![0]),
        ("Q", vec![0, 1]),
        ("AI", vec![0]),
        ("读写", vec![1]),
        // Three and more take the trigram index, case-insensitively.
        ("架构设计", vec![0]),
        ("dog", vec![0]),
        ("Quick Brown Fox", vec![0]),
        ("WAL", vec![1]),
        ("Database design", vec![1]),
        ("中🚀文", vec![0]),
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
        // Nothing contains these, as a phrase.
        ("OR AND NOT", vec![]),
        ("没有这个词", vec![]),
    ] {
        let hits = app.search_book(&id, query, 10).unwrap();
        let mut found: Vec<usize> = hits.iter().map(|hit| hit.spine_index).collect();
        found.dedup();
        assert_eq!(found, expected, "{query:?}");
        for hit in &hits {
            let text = &chapters[hit.spine_index];
            let matched: String = text
                .chars()
                .skip(hit.char_offset)
                .take(hit.match_len)
                .collect();
            assert_eq!(
                matched.to_lowercase(),
                query.to_lowercase(),
                "{query:?} reported at offset {}",
                hit.char_offset
            );
            // The highlighted part of the snippet is that very text.
            let highlighted: String = hit
                .snippet
                .chars()
                .skip(hit.highlight_start)
                .take(hit.highlight_end - hit.highlight_start)
                .collect();
            assert_eq!(highlighted, matched, "{query:?}");
            assert!(hit.snippet.chars().count() <= 40 + hit.match_len + 40);
            assert_eq!(hit.chapter_title, titles[hit.spine_index]);
            assert_eq!(hit.book_id, id);
        }
    }
    // Offsets count Unicode scalar values, never bytes: 架 is the third character.
    let hits = app.search_book(&id, "架构设计", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].spine_index, 0);
    let before: String = chapters[0].chars().take(hits[0].char_offset).collect();
    assert!(
        before.ends_with("第一章 数据系统的基石\n系统"),
        "{before:?}"
    );
    assert_eq!(
        app.search_book(&id, "架构", 10).unwrap().len(),
        2,
        "one hit per occurrence"
    );
    assert_eq!(
        app.search_book(&id, "架构", 1).unwrap().len(),
        1,
        "the limit counts hits, not chapters"
    );

    // Empty and blank queries are not errors.
    assert!(app.search_book(&id, "   ", 10).unwrap().is_empty());
    assert!(app.search_book(&id, "", 10).unwrap().is_empty());
    assert!(is_invalid_argument(
        app.search_book("abc", "架构", 10).map(|_| ())
    ));

    // Indexing is done once: a second call reports the same index.
    let stats = app.ensure_indexed(&id).unwrap();
    assert_eq!(stats.chapters_indexed, 2);
    assert_eq!(stats.book_id, id);
    assert_eq!(
        stats.total_chars,
        chapters
            .iter()
            .map(|text| text.chars().count())
            .sum::<usize>()
    );
    assert_eq!(app.ensure_indexed(&id).unwrap(), stats);

    // The contract's JSON shape.
    let json = serde_json::to_value(&hits[0]).unwrap();
    for key in [
        "book_id",
        "spine_index",
        "chapter_title",
        "char_offset",
        "match_len",
        "snippet",
        "highlight_start",
        "highlight_end",
    ] {
        assert!(json.get(key).is_some(), "{key} is missing from {json}");
    }
    assert_eq!(
        (json["spine_index"].as_u64(), json["match_len"].as_u64()),
        (Some(0), Some(4))
    );

    // A library search covers every book, the most recently opened one first.
    let other_path = write_book(
        &fixture.files,
        "other.epub",
        EpubBuilder::epub3().chapter("o", "o.xhtml", "<p>另一本书也谈架构。</p>"),
    );
    let other_id = app.open_book(&other_path).unwrap().summary.book_id;
    let all = app.search_library("架构", 10).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(
        (all[0].book_id.clone(), all[1].book_id.clone()),
        (other_id, id)
    );
    assert!(app.search_library("没有这个词", 10).unwrap().is_empty());
    assert_untouched(&books_before);
}

#[test]
fn concurrent_readers_and_writers_do_not_lock_up() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = Arc::new(InklineApp::open_at(fixture.data_dir.clone()).unwrap());
    let id = app.open_book(&path).unwrap().summary.book_id;
    app.ensure_indexed(&id).unwrap();
    // A second application on the same database — what the CLI or the MCP server is to the
    // desktop app — with a connection of its own.
    let other = Arc::new(InklineApp::open_at(fixture.data_dir.clone()).unwrap());
    other.get_book(&id).unwrap();

    const THREADS: usize = 8;
    const ROUNDS: usize = 20;
    let (done, finished) = mpsc::channel::<()>();
    for thread in 0..THREADS {
        let app = Arc::clone(if thread % 2 == 0 { &app } else { &other });
        let id = id.clone();
        let done = done.clone();
        std::thread::spawn(move || {
            for round in 0..ROUNDS {
                let spine_index = round % 2;
                app.save_progress(UpdateProgressInput {
                    book_id: id.clone(),
                    spine_index,
                    char_offset: round * 3,
                    scroll_ratio: 0.05 * (round as f32 % 20.0),
                })
                .unwrap();
                app.add_annotation(annotation(&id, spine_index, 0, "任意文字", ""))
                    .unwrap();
                app.search_book(&id, "架构", 10).unwrap();
                app.search_library("WAL", 10).unwrap();
                app.read_chapter_text(&id, spine_index, TextFormat::Text, 0, 200)
                    .unwrap();
                app.list_annotations(&id, None).unwrap();
                app.save_settings(&ReaderSettings::default()).unwrap();
            }
            let _ = done.send(());
        });
    }
    // A bounded wait: a deadlocked store fails the test instead of hanging the suite.
    for _ in 0..THREADS {
        finished
            .recv_timeout(Duration::from_secs(300))
            .expect("a thread did not finish: the store locked up");
    }
    let total = THREADS * ROUNDS;
    assert_eq!(app.list_annotations(&id, None).unwrap().len(), total);
    assert_eq!(other.list_annotations(&id, None).unwrap().len(), total);
    let progress = other.get_book(&id).unwrap().progress;
    assert!(
        (0.0..=100.0).contains(&progress.overall_percent),
        "{progress:?}"
    );
    assert_untouched(&books_before);
}

#[test]
fn bookmarks_and_annotations_crud_and_markdown_export() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let chapter0 = app
        .read_chapter_text(&id, 0, TextFormat::Text, 0, usize::MAX)
        .unwrap()
        .text;
    assert!(app.list_bookmarks(&id).unwrap().is_empty());
    assert!(app.list_annotations(&id, None).unwrap().is_empty());

    // Bookmarks, in reading order; a blank label means none; the excerpt is the text around.
    let second = app
        .add_bookmark(CreateBookmarkInput {
            book_id: id.clone(),
            spine_index: 1,
            char_offset: 3,
            label: None,
        })
        .unwrap();
    let first = app
        .add_bookmark(CreateBookmarkInput {
            book_id: id.clone(),
            spine_index: 0,
            char_offset: 5,
            label: Some("   ".to_owned()),
        })
        .unwrap();
    let third = app
        .add_bookmark(CreateBookmarkInput {
            book_id: id.clone(),
            spine_index: 1,
            char_offset: 30,
            label: Some("WAL".to_owned()),
        })
        .unwrap();
    assert_eq!(first.label, None);
    assert_eq!(first.excerpt, chapter0.chars().take(60).collect::<String>());
    let listed = app.list_bookmarks(&id).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|bookmark| bookmark.id.as_str())
            .collect::<Vec<_>>(),
        [first.id.as_str(), second.id.as_str(), third.id.as_str()]
    );
    assert_eq!(listed[2].label.as_deref(), Some("WAL"));
    assert!(Uuid::parse_str(&first.id).is_ok(), "ids are UUIDs");
    app.delete_bookmark(&second.id).unwrap();
    assert!(is_invalid_argument(app.delete_bookmark(&second.id)));
    assert_eq!(app.list_bookmarks(&id).unwrap().len(), 2);

    // A position has to exist.
    let chapter_chars = chapter0.chars().count();
    assert!(is_invalid_argument(app.add_bookmark(CreateBookmarkInput {
        book_id: id.clone(),
        spine_index: 0,
        char_offset: chapter_chars + 1,
        label: None,
    })));
    assert!(matches!(
        app.add_bookmark(CreateBookmarkInput {
            book_id: id.clone(),
            spine_index: 9,
            char_offset: 0,
            label: None,
        }),
        Err(InklineError::ChapterOutOfBounds { index: 9, total: 2 })
    ));

    // Annotations keep both anchors; the context is cut to 32 characters.
    let context = "前".repeat(60);
    let early = app
        .add_annotation(CreateAnnotationInput {
            quote_prefix: context.clone(),
            quote_suffix: context.clone(),
            color: HighlightColor::Blue,
            ..annotation(&id, 0, 2, "系统架构设计", "")
        })
        .unwrap();
    assert_eq!(
        (early.start_char, early.end_char, early.color),
        (2, 6, HighlightColor::Blue)
    );
    assert_eq!(early.quote_prefix.chars().count(), 32);
    assert_eq!(early.quote_suffix.chars().count(), 32);
    let multi_line = app
        .add_annotation(annotation(&id, 0, 20, "第一行\n第二行", "重点：**一致性**"))
        .unwrap();
    let in_second = app
        .add_annotation(annotation(&id, 1, 0, "WAL", "见 第 3 章"))
        .unwrap();
    let first_chapter = app.list_annotations(&id, Some(0)).unwrap();
    assert_eq!(
        first_chapter
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        [early.id.as_str(), multi_line.id.as_str()]
    );
    assert_eq!(app.list_annotations(&id, Some(1)).unwrap(), vec![in_second]);
    assert_eq!(app.list_annotations(&id, None).unwrap().len(), 3);

    // Malformed ranges and unknown books are refused.
    for bad in [
        CreateAnnotationInput {
            end_char: 5,
            ..annotation(&id, 0, 5, "x", "")
        },
        annotation(&id, 0, chapter_chars, "越界", ""),
        CreateAnnotationInput {
            quote_exact: String::new(),
            ..annotation(&id, 0, 0, "", "")
        },
        annotation(&"0".repeat(64), 0, 0, "未知", ""),
    ] {
        let error = app.add_annotation(bad).unwrap_err();
        assert!(
            matches!(
                error,
                InklineError::InvalidArgument(_) | InklineError::BookNotFound(_)
            ),
            "{error}"
        );
    }
    assert_eq!(app.list_annotations(&id, None).unwrap().len(), 3);

    // Updating changes what is given and leaves the rest.
    let updated = app
        .update_annotation(UpdateAnnotationInput {
            id: early.id.clone(),
            color: Some(HighlightColor::Rose),
            note: Some("批注".to_owned()),
        })
        .unwrap();
    assert_eq!(
        (updated.color, updated.note.as_str()),
        (HighlightColor::Rose, "批注")
    );
    assert_eq!(updated.created_at, early.created_at);
    assert!(updated.updated_at >= early.updated_at);
    assert_eq!(updated.quote_prefix, early.quote_prefix);
    let untouched = app
        .update_annotation(UpdateAnnotationInput {
            id: early.id.clone(),
            color: None,
            note: None,
        })
        .unwrap();
    assert_eq!(
        (untouched.color, untouched.note),
        (HighlightColor::Rose, "批注".to_owned())
    );
    assert!(is_invalid_argument(app.update_annotation(
        UpdateAnnotationInput {
            id: "missing".to_owned(),
            color: None,
            note: None,
        }
    )));

    // Chapters go by the titles of the table of contents, index or no index.
    let before_the_index = app.export_annotations_markdown(&id).unwrap();
    app.ensure_indexed(&id).unwrap();
    let markdown = app.export_annotations_markdown(&id).unwrap();
    assert_eq!(before_the_index, markdown);
    assert_eq!(
        markdown,
        "# 设计数据密集型应用\n\
         \n\
         ## 数据系统的基石\n\
         \n\
         > 系统架构设计\n\
         \n\
         批注\n\
         \n\
         > 第一行\n\
         > 第二行\n\
         \n\
         重点：**一致性**\n\
         \n\
         ## 存储与检索\n\
         \n\
         > WAL\n\
         \n\
         见 第 3 章\n"
    );

    app.delete_annotation(&multi_line.id).unwrap();
    assert!(is_invalid_argument(app.delete_annotation(&multi_line.id)));
    assert_eq!(app.list_annotations(&id, None).unwrap().len(), 2);
    assert_eq!(
        app.export_annotations_markdown(&id).unwrap(),
        "# 设计数据密集型应用\n\
         \n\
         ## 数据系统的基石\n\
         \n\
         > 系统架构设计\n\
         \n\
         批注\n\
         \n\
         ## 存储与检索\n\
         \n\
         > WAL\n\
         \n\
         见 第 3 章\n"
    );
    assert_untouched(&books_before);
}

#[test]
fn book_ids_resolve_by_unique_prefix() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;

    // Too short, not hex, empty, unknown.
    assert!(is_invalid_argument(app.get_book(&id[..5]).map(|_| ())));
    assert!(is_invalid_argument(app.get_book("zzzzzz").map(|_| ())));
    assert!(is_invalid_argument(app.get_book("").map(|_| ())));
    assert!(matches!(
        app.get_book("abcdefabcdef"),
        Err(InklineError::BookNotFound(prefix)) if prefix == "abcdefabcdef"
    ));

    // Six or more, in any case, from every method that takes a book.
    for prefix in [&id[..6], &id[..8], &id.to_ascii_uppercase()] {
        assert_eq!(
            app.get_book(prefix).unwrap().summary.book_id,
            id,
            "{prefix}"
        );
    }
    assert_eq!(
        app.get_book(&format!("  {}  ", &id[..12]))
            .unwrap()
            .summary
            .book_id,
        id
    );
    assert!(app.list_bookmarks(&id[..7]).unwrap().is_empty());
    assert!(!app.search_book(&id[..7], "架构", 10).unwrap().is_empty());

    // A second book whose id shares everything but the last character makes every shorter
    // prefix ambiguous. It is written straight into the database: no two real books can be
    // made to share a hash prefix on demand.
    let last = if id.ends_with('0') { "1" } else { "0" };
    let twin = format!("{}{last}", &id[..63]);
    Store::open(&fixture.data_dir.join("inkline.db"))
        .unwrap()
        .upsert_book(&BookRecord {
            book_id: BookId::parse(&twin).unwrap(),
            file_path: "/nowhere/twin.epub".to_owned(),
            file_size: 0,
            metadata: BookMetadata::default(),
            cover_href: None,
            spine_count: 0,
            added_at: 1,
            last_opened_at: 1,
            indexed_at: None,
        })
        .unwrap();
    assert!(matches!(
        app.get_book(&id[..8]),
        Err(InklineError::AmbiguousBookId { prefix, count: 2 }) if prefix == id[..8]
    ));
    assert!(matches!(
        app.list_annotations(&id[..63], None),
        Err(InklineError::AmbiguousBookId { count: 2, .. })
    ));
    assert!(app.get_book(&twin[..63]).is_err());
    // The full ids stay unambiguous.
    assert_eq!(app.get_book(&id).unwrap().summary.book_id, id);
    assert!(matches!(
        app.get_book(&twin),
        Err(InklineError::FileNotFound(_))
    ));
    assert_eq!(app.list_library(None, 10).unwrap().len(), 2);
    assert_untouched(&books_before);
}

#[test]
fn chapter_text_is_paged_in_unicode_scalars_in_both_formats() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;

    let whole = app
        .read_chapter_text(&id, 0, TextFormat::Text, 0, usize::MAX)
        .unwrap();
    assert_eq!(whole.chapter_title, "数据系统的基石");
    assert_eq!(whole.book_id, id);
    assert_eq!(whole.total_chars, whole.text.chars().count());
    assert!(!whole.has_more && whole.offset == 0);
    assert!(
        whole.text.contains('🚀'),
        "scalar offsets have to survive 4-byte characters"
    );

    let first = app
        .read_chapter_text(&id, 0, TextFormat::Text, 0, 10)
        .unwrap();
    assert_eq!(first.text, "第一章 数据系统的基");
    assert!(first.has_more);
    assert_eq!(first.total_chars, whole.total_chars);
    let rest = app
        .read_chapter_text(&id, 0, TextFormat::Text, 10, usize::MAX)
        .unwrap();
    assert_eq!(format!("{}{}", first.text, rest.text), whole.text);
    assert!(!rest.has_more && rest.offset == 10);
    // Right at the end is still a valid, empty slice.
    let end = app
        .read_chapter_text(&id, 0, TextFormat::Text, whole.total_chars, 10)
        .unwrap();
    assert_eq!((end.text.as_str(), end.has_more), ("", false));
    assert!(is_invalid_argument(app.read_chapter_text(
        &id,
        0,
        TextFormat::Text,
        whole.total_chars + 1,
        10
    )));
    assert!(is_invalid_argument(app.read_chapter_text(
        &id,
        0,
        TextFormat::Text,
        0,
        0
    )));
    assert!(matches!(
        app.read_chapter_text(&id, 2, TextFormat::Text, 0, 10),
        Err(InklineError::ChapterOutOfBounds { index: 2, total: 2 })
    ));
    assert!(matches!(
        app.read_chapter_text(&"0".repeat(64), 0, TextFormat::Text, 0, 10),
        Err(InklineError::BookNotFound(_))
    ));

    let markdown = app
        .read_chapter_text(&id, 0, TextFormat::Markdown, 0, usize::MAX)
        .unwrap();
    assert!(
        markdown
            .text
            .starts_with("# 第一章 数据系统的基石\n\n系统架构设计是一门艺术。The Quick Brown Fox"),
        "{}",
        markdown.text
    );
    assert_eq!(markdown.total_chars, markdown.text.chars().count());
    assert_eq!(markdown.chapter_title, whole.chapter_title);
    let piece = app
        .read_chapter_text(&id, 0, TextFormat::Markdown, 2, 5)
        .unwrap();
    assert_eq!(
        piece.text,
        markdown.text.chars().skip(2).take(5).collect::<String>()
    );
    assert!(piece.has_more);

    // The contract's JSON shape: lower-case names, the offsets a pager needs.
    assert_eq!(
        serde_json::to_string(&TextFormat::Markdown).unwrap(),
        "\"markdown\""
    );
    assert_eq!(
        serde_json::to_string(&TextFormat::Text).unwrap(),
        "\"text\""
    );
    let json = serde_json::to_value(&first).unwrap();
    assert_eq!(json["has_more"], true);
    assert_eq!(json["offset"], 0);
    assert_eq!(json["spine_index"], 0);
    assert_eq!(json["chapter_title"], "数据系统的基石");
    assert_untouched(&books_before);
}

#[test]
fn settings_round_trip_are_validated_and_serialize_in_lower_case() {
    let fixture = fixture();
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let defaults = app.get_settings().unwrap();
    assert_eq!(defaults, ReaderSettings::default());
    let json = serde_json::to_value(defaults).unwrap();
    assert_eq!(json["theme"], "dark");
    assert_eq!(json["font_family"], "serif");
    assert_eq!(json["layout_mode"], "scrolled");
    assert_eq!(json["font_size_px"], 18);

    let custom = ReaderSettings {
        theme: ThemeMode::Sepia,
        font_family: FontPreset::Mono,
        font_size_px: 22,
        line_height: 1.5,
        max_width_ch: 50,
        layout_mode: LayoutMode::Paginated,
    };
    app.save_settings(&custom).unwrap();
    let restarted = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    assert_eq!(restarted.get_settings().unwrap(), custom);

    for bad in [
        ReaderSettings {
            font_size_px: 500,
            ..custom
        },
        ReaderSettings {
            line_height: 0.1,
            ..custom
        },
        ReaderSettings {
            max_width_ch: 1,
            ..custom
        },
    ] {
        assert!(is_invalid_argument(app.save_settings(&bad)));
    }
    // Stored preferences that cannot be read fall back to the defaults instead of blocking.
    Store::open(&fixture.data_dir.join("inkline.db"))
        .unwrap()
        .set_setting("reader", "{not json", 1)
        .unwrap();
    assert_eq!(app.get_settings().unwrap(), ReaderSettings::default());
}

#[test]
fn removing_a_book_forgets_it_but_never_touches_the_file() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let bytes = std::fs::read(&path).unwrap();
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    app.add_annotation(annotation(&id, 0, 0, "第一章", ""))
        .unwrap();
    app.add_bookmark(CreateBookmarkInput {
        book_id: id.clone(),
        spine_index: 0,
        char_offset: 0,
        label: None,
    })
    .unwrap();
    app.ensure_indexed(&id).unwrap();

    app.remove_book(&id[..8]).unwrap();
    assert!(matches!(
        app.get_book(&id),
        Err(InklineError::BookNotFound(_))
    ));
    assert!(matches!(
        app.list_annotations(&id, None),
        Err(InklineError::BookNotFound(_))
    ));
    assert!(app.list_library(None, 10).unwrap().is_empty());
    assert!(matches!(
        app.remove_book(&id),
        Err(InklineError::BookNotFound(_))
    ));
    assert!(is_invalid_argument(app.remove_book("abc").map(|_| ())));
    // The file is still there, exactly as it was.
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    // Opening it again starts over: nothing of the old notes survives.
    let again = app.open_book(&path).unwrap();
    assert_eq!(again.summary.book_id, id);
    assert!(app.list_annotations(&id, None).unwrap().is_empty());
    assert!(app.list_bookmarks(&id).unwrap().is_empty());
    assert_eq!(app.ensure_indexed(&id).unwrap().chapters_indexed, 2);
    assert_untouched(&books_before);
}

#[test]
fn the_library_lists_the_most_recent_books_and_filters_by_title_or_author() {
    let fixture = fixture();
    let first = write_book(&fixture.files, "first.epub", sample_book());
    let second = write_book(
        &fixture.files,
        "second.epub",
        EpubBuilder::epub2()
            .title("Three Kingdoms")
            .author("罗贯中"),
    );
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let first_id = app.open_book(&first).unwrap().summary.book_id;
    let second_id = app.open_book(&second).unwrap().summary.book_id;

    let library = app.list_library(None, 10).unwrap();
    assert_eq!(
        library
            .iter()
            .map(|book| book.book_id.as_str())
            .collect::<Vec<_>>(),
        [second_id.as_str(), first_id.as_str()]
    );
    assert_eq!(library[0].title, "Three Kingdoms");
    assert_eq!(library[0].authors, vec!["罗贯中".to_owned()]);
    assert_eq!(library[0].spine_count, 0);
    assert_eq!(library[0].overall_percent, 0.0);
    assert_eq!(app.list_library(None, 1).unwrap().len(), 1);
    let found = |query: &str| {
        app.list_library(Some(query), 10)
            .unwrap()
            .into_iter()
            .map(|book| book.book_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(found("密集"), vec![first_id.clone()]);
    assert_eq!(found("KINGDOMS"), vec![second_id.clone()]);
    assert_eq!(found("罗贯中"), vec![second_id]);
    assert!(found("100%_").is_empty() && found("").len() == 2);
    assert_untouched(&books_before);
}

#[test]
fn rendering_and_resources_come_back_sanitized() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "rich.epub", rich_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    assert!(app.get_book(&id).unwrap().summary.has_cover);

    // The chapter: no active content, the reader theme, the bridge with the host's nonce.
    let html = app
        .render_chapter_html(&id, 0, &ReaderSettings::default(), NONCE)
        .unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<style id=\"inkline-theme\">"), "{html}");
    assert!(
        html.contains(&format!("<script nonce=\"{NONCE}\">")),
        "{html}"
    );
    assert!(!html.contains("alert("), "{html}");
    assert!(!html.contains("onclick"), "{html}");
    assert!(
        html.contains("<img src=\"../images/cover.png\" alt=\"cover\">"),
        "{html}"
    );
    let sepia = app
        .render_chapter_html(
            &id,
            0,
            &ReaderSettings {
                theme: ThemeMode::Sepia,
                font_size_px: 20,
                ..ReaderSettings::default()
            },
            NONCE,
        )
        .unwrap();
    assert!(sepia.contains("--inkline-bg:#F6F1E5") && sepia.contains("font-size:20px"));
    assert!(is_invalid_argument(
        app.render_chapter_html(&id, 0, &ReaderSettings::default(), "short")
            .map(|_| ())
    ));
    assert!(is_invalid_argument(
        app.render_chapter_html("nope", 0, &ReaderSettings::default(), NONCE)
            .map(|_| ())
    ));

    // Images and fonts are served as they are stored, under their declared type.
    let cover = app.read_book_cover(&id).unwrap().unwrap();
    assert_eq!(cover.mime_type, "image/png");
    assert_eq!(cover.data, b"\x89PNG\r\n\x1a\nnot-really-a-png");
    assert_eq!(
        app.read_book_asset(&id, "OEBPS/fonts/a.woff2").unwrap(),
        AssetPayload {
            mime_type: "font/woff2".to_owned(),
            data: b"wOF2fake".to_vec(),
        }
    );
    // Markup is sanitized on the way out.
    let css = app.read_book_asset(&id, "OEBPS/styles/main.css").unwrap();
    assert_eq!(css.mime_type, "text/css; charset=utf-8");
    assert_eq!(css.data, b"p{color:red}body{background:}");
    let svg = app.read_book_asset(&id, "OEBPS/images/logo.svg").unwrap();
    assert_eq!(svg.mime_type, "image/svg+xml");
    assert_eq!(
        String::from_utf8(svg.data).unwrap(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"></rect></svg>"
    );
    let notes = app.read_book_asset(&id, "OEBPS/text/notes.xhtml").unwrap();
    assert_eq!(notes.mime_type, "text/html; charset=utf-8");
    assert!(
        String::from_utf8(notes.data)
            .unwrap()
            .contains("<p>note </p>")
    );

    // The path is untrusted input: it is normalized, and it cannot leave the archive.
    assert_eq!(
        app.read_book_asset(&id, "OEBPS/../OEBPS/images/cover.png")
            .unwrap(),
        cover
    );
    for escape in ["../../../etc/passwd", "/../secret", "OEBPS/../../x.png"] {
        assert!(
            matches!(
                app.read_book_asset(&id, escape),
                Err(InklineError::PathTraversal(_))
            ),
            "{escape}"
        );
    }
    assert!(matches!(
        app.read_book_asset(&id, "OEBPS/images/missing.png"),
        Err(InklineError::InvalidEpub(_))
    ));
    assert!(matches!(
        app.read_book_asset(&"0".repeat(64), "OEBPS/images/cover.png"),
        Err(InklineError::BookNotFound(_))
    ));

    // A book without a cover has none.
    let plain = write_book(&fixture.files, "plain.epub", sample_book());
    let plain_id = app.open_book(&plain).unwrap().summary.book_id;
    assert!(app.read_book_cover(&plain_id).unwrap().is_none());
    assert_untouched(&books_before);
}

#[test]
fn broken_and_missing_files_are_reported_as_typed_errors() {
    let fixture = fixture();
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    assert!(matches!(
        app.open_book(&fixture.files.join("missing.epub")),
        Err(InklineError::FileNotFound(_))
    ));
    let broken = write_book(
        &fixture.files,
        "broken.epub",
        EpubBuilder::default().entry("hello.txt", b"not a zip"),
    );
    assert!(matches!(
        app.open_book(&broken),
        Err(InklineError::InvalidEpub(_))
    ));
    assert!(app.list_library(None, 10).unwrap().is_empty());
}

/// `INKLINE_DATA_DIR` is read when an application opens, so it is checked in a child process
/// of this very test binary, where the variable cannot leak into other tests.
#[test]
fn open_default_honors_inkline_data_dir() {
    const CHILD: &str = "INKLINE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "open_default_honors_inkline_data_dir"])
            .env("INKLINE_DATA_DIR", dir.path().join("override"))
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success(), "the child process failed");
        assert!(dir.path().join("override").join("inkline.db").exists());
        return;
    }
    let app = InklineApp::open_default().unwrap();
    assert_eq!(
        app.data_dir(),
        Path::new(std::env::var_os("INKLINE_DATA_DIR").unwrap().as_os_str())
    );
    assert!(app.list_library(None, 10).unwrap().is_empty());
}

// ── Milestone 2 review (docs/reviews/M2-review.md) ─────────────────────────────────────

const LYING_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><rect width="1" height="1"/></svg>"#;

const CLEAN_SVG: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg"><rect width="1" height="1"></rect></svg>"#;

/// A book whose manifest misdescribes its resources (M2-01, M2-02).
fn lying_book() -> EpubBuilder {
    EpubBuilder::epub3()
        .title("清单说谎的书")
        .chapter("c1", "text/ch1.xhtml", "<p>正文</p>")
        .item(
            "svg",
            "images/upper.svg",
            "IMAGE/SVG+XML",
            "",
            LYING_SVG,
        )
        .item(
            "html",
            "text/upper.xhtml",
            "TEXT/HTML",
            "",
            br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p onclick="alert(2)">x<script>alert(3)</script></p></body></html>"#,
        )
        .item(
            "css",
            "styles/upper.css",
            "TEXT/CSS",
            "",
            b"p{color:red}body{background:url(https://evil.example/x.png)}",
        )
        // Markup behind an innocent type: the file name gives it away.
        .item(
            "disguised",
            "images/cover.svg",
            "image/png",
            "cover-image",
            LYING_SVG,
        )
        .item(
            "script",
            "scripts/evil.js",
            "text/javascript",
            "",
            b"alert(4)",
        )
        .item("xml", "evil.xml", "application/xml", "", LYING_SVG)
        .item("odd", "odd.bin", "image/png x", "", b"\x00\x01")
        .entry("OEBPS/odder.dat", b"zz")
}

#[test]
fn markup_is_sanitized_whatever_case_and_type_the_manifest_declares() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "lying.epub", lying_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let asset = |internal_path: &str| app.read_book_asset(&id, internal_path).unwrap();

    // Declared in upper case.
    let svg = asset("OEBPS/images/upper.svg");
    assert_eq!(svg.mime_type, "image/svg+xml");
    assert_eq!(svg.data, CLEAN_SVG);
    let html = asset("OEBPS/text/upper.xhtml");
    assert_eq!(html.mime_type, "text/html; charset=utf-8");
    let html = String::from_utf8(html.data).unwrap();
    assert!(
        html.contains("<p>x</p>") && !html.contains("alert"),
        "{html}"
    );
    let css = asset("OEBPS/styles/upper.css");
    assert_eq!(css.mime_type, "text/css; charset=utf-8");
    assert_eq!(css.data, b"p{color:red}body{background:}");

    // Declared as a bitmap, named as markup: the name wins, and the cover is no exception.
    let cover = app.read_book_cover(&id).unwrap().unwrap();
    assert_eq!(cover.mime_type, "image/svg+xml");
    assert_eq!(cover.data, CLEAN_SVG);
    assert_untouched(&books_before);
}

#[test]
fn scripts_xml_and_malformed_types_are_served_as_opaque_bytes() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "lying.epub", lying_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let asset = |internal_path: &str| app.read_book_asset(&id, internal_path).unwrap();

    for (internal_path, bytes) in [
        ("OEBPS/scripts/evil.js", &b"alert(4)"[..]),
        ("OEBPS/evil.xml", LYING_SVG),
        ("OEBPS/odd.bin", b"\x00\x01"),
        ("OEBPS/odder.dat", b"zz"),
    ] {
        assert_eq!(
            asset(internal_path),
            AssetPayload {
                mime_type: "application/octet-stream".to_owned(),
                data: bytes.to_vec(),
            },
            "{internal_path}"
        );
    }
    assert_untouched(&books_before);
}

#[test]
fn a_cover_whose_file_name_contains_a_hash_is_read() {
    let fixture = fixture();
    let cover: &[u8] = b"\xff\xd8\xff\xe0not-really-a-jpeg";
    let book = EpubBuilder::epub3()
        .title("带封面的书")
        .chapter("c1", "text/ch1.xhtml", "<p>a</p>")
        .entry("OEBPS/images/cover#1.jpg", cover)
        .manifest("cover", "images/cover%231.jpg", "image/jpeg")
        .metadata_extra("<meta name=\"cover\" content=\"cover\"/>");
    let path = write_book(&fixture.files, "cover.epub", book);
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;

    let payload = app.read_book_cover(&id).unwrap().unwrap();
    assert_eq!(payload.mime_type, "image/jpeg");
    assert_eq!(payload.data, cover);
    // The same image, asked for by its URL.
    assert_eq!(
        app.read_book_asset(&id, "OEBPS/images/cover%231.jpg")
            .unwrap(),
        payload
    );
    assert_untouched(&books_before);
}

#[test]
fn a_cold_start_from_many_threads_at_once_always_succeeds() {
    let fixture = fixture();
    for round in 0..8 {
        // A directory of its own for every round: each is a cold start over a fresh database.
        let data_dir = fixture.data_dir.join(format!("round-{round}"));
        let start = Arc::new(std::sync::Barrier::new(12));
        let opens: Vec<_> = (0..12)
            .map(|_| {
                let data_dir = data_dir.clone();
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    InklineApp::open_at(data_dir).map(|_| ())
                })
            })
            .collect();
        for open in opens {
            open.join().unwrap().expect("the database opens");
        }
        std::fs::remove_dir_all(&data_dir).unwrap();
    }
}

#[test]
fn a_long_quote_prefix_keeps_the_characters_next_to_the_quote() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let saved = app
        .add_annotation(CreateAnnotationInput {
            book_id: id.clone(),
            spine_index: 0,
            start_char: 0,
            end_char: 4,
            quote_exact: "第一章 ".to_owned(),
            quote_prefix: format!("{}TAIL", "a".repeat(36)),
            quote_suffix: format!("HEAD{}", "z".repeat(36)),
            color: HighlightColor::Blue,
            note: String::new(),
        })
        .unwrap();
    // The prefix is cut at its start, the suffix at its end: what stays is next to the quote.
    assert_eq!(saved.quote_prefix, format!("{}TAIL", "a".repeat(28)));
    assert_eq!(saved.quote_suffix, format!("HEAD{}", "z".repeat(28)));
    assert_eq!(
        app.list_annotations(&id, None).unwrap()[0].quote_prefix,
        saved.quote_prefix
    );
    assert_untouched(&books_before);
}

#[test]
fn notes_are_exported_under_the_toc_titles_before_the_index_exists() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    app.add_annotation(annotation(&id, 1, 0, "第二章 存储", "从这里继续"))
        .unwrap();

    // The book was never indexed; its table of contents still names the chapter.
    let markdown = app.export_annotations_markdown(&id).unwrap();
    assert_eq!(
        markdown,
        "# 设计数据密集型应用\n\n## 存储与检索\n\n> 第二章 存储\n\n从这里继续\n"
    );
    let store = Store::open(&fixture.data_dir.join("inkline.db")).unwrap();
    assert_eq!(
        store.index_summary(&BookId::parse(&id).unwrap()).unwrap(),
        None
    );
    assert_untouched(&books_before);

    // Without the file there is no table of contents to ask — for an application that starts
    // now and holds nothing open — and the chapter goes by its number.
    std::fs::remove_file(&path).unwrap();
    let restarted = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    assert_eq!(
        restarted.export_annotations_markdown(&id).unwrap(),
        "# 设计数据密集型应用\n\n## Chapter 2\n\n> 第二章 存储\n\n从这里继续\n"
    );
}

#[test]
fn short_queries_find_non_ascii_letters_whatever_their_case() {
    let fixture = fixture();
    let book = EpubBuilder::epub3().title("Short").chapter(
        "c1",
        "text/c1.xhtml",
        "<p>Éclair and Übung</p>",
    );
    let path = write_book(&fixture.files, "short.epub", book);
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let found = |query: &str| {
        app.search_book(&id, query, 10)
            .unwrap()
            .iter()
            .map(|hit| hit.char_offset)
            .collect::<Vec<_>>()
    };
    assert_eq!(found("écl"), [0], "three characters: the trigram index");
    assert_eq!(found("üb"), [11], "two characters: the scan");
    assert_eq!(found("Üb"), [11]);
    assert_eq!(found("Ün"), Vec::<usize>::new());
    assert_untouched(&books_before);
}

#[test]
fn the_library_search_matches_authors_not_the_json_around_them() {
    let fixture = fixture();
    let book = EpubBuilder::epub3()
        .title("Clean Book")
        .author("Alice")
        .chapter("c1", "text/c1.xhtml", "<p>a</p>");
    let path = write_book(&fixture.files, "clean.epub", book);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    app.open_book(&path).unwrap();
    for punctuation in ["[", "]", "\"", ",", "[\""] {
        assert!(
            app.list_library(Some(punctuation), 10).unwrap().is_empty(),
            "{punctuation:?}"
        );
    }
    let found: Vec<String> = app
        .list_library(Some("ALICE"), 10)
        .unwrap()
        .into_iter()
        .map(|book| book.title)
        .collect();
    assert_eq!(found, ["Clean Book"]);
}

#[test]
fn settings_out_of_range_in_the_database_fall_back_to_the_defaults() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    // Nothing goes through `save_settings`: the row is written as a damaged file may hold it.
    let store = Store::open(&fixture.data_dir.join("inkline.db")).unwrap();
    for (field, value) in [
        ("font_size_px", serde_json::json!(9999)),
        ("line_height", serde_json::json!(0.1)),
        ("max_width_ch", serde_json::json!(0)),
    ] {
        let mut json = serde_json::to_value(ReaderSettings::default()).unwrap();
        json[field] = value;
        store.set_setting("reader", &json.to_string(), 1).unwrap();
        assert_eq!(app.get_settings().unwrap(), ReaderSettings::default());
        let settings = app.get_settings().unwrap();
        assert!(app.render_chapter_html(&id, 0, &settings, NONCE).is_ok());
    }
    assert_untouched(&books_before);
}

#[test]
fn a_search_that_cannot_match_does_not_build_the_index() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    for (query, limit) in [("", 10), ("  \t\n", 10), ("\0", 10), ("架构", 0)] {
        assert!(app.search_book(&id, query, limit).unwrap().is_empty());
    }
    assert!(app.search_library("", 10).unwrap().is_empty());
    let store = Store::open(&fixture.data_dir.join("inkline.db")).unwrap();
    assert_eq!(
        store.index_summary(&BookId::parse(&id).unwrap()).unwrap(),
        None,
        "nothing was searched for, so nothing was indexed"
    );
    assert_untouched(&books_before);
}

#[test]
fn exported_titles_do_not_depend_on_whether_the_book_was_indexed() {
    let fixture = fixture();
    // No table of contents: one chapter goes by its own heading, the other by its number.
    let book = EpubBuilder::epub3()
        .title("无目录的书")
        .chapter("c1", "text/ch1.xhtml", "<h1>第一章 文档标题</h1><p>a</p>")
        .chapter("c2", "text/ch2.xhtml", "<p>bbbb bbbb</p>");
    let path = write_book(&fixture.files, "untitled.epub", book);
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    app.add_annotation(annotation(&id, 0, 0, "第一章", "批注一"))
        .unwrap();
    app.add_annotation(annotation(&id, 1, 0, "b", "批注二"))
        .unwrap();

    let before = app.export_annotations_markdown(&id).unwrap();
    app.ensure_indexed(&id).unwrap();
    assert_eq!(app.export_annotations_markdown(&id).unwrap(), before);
    assert_eq!(
        before,
        "# 无目录的书\n\n## 第一章 文档标题\n\n> 第一章\n\n批注一\n\n## Chapter 2\n\n> b\n\n批注二\n"
    );
    assert_untouched(&books_before);
}

#[test]
fn resources_without_an_extension_go_by_the_type_the_manifest_declares() {
    let fixture = fixture();
    // No file name says what these are; only the manifest does (M2-11).
    let book = EpubBuilder::epub3()
        .title("无扩展名资源")
        .chapter("c1", "text/ch1.xhtml", "<p>a</p>")
        .item(
            "cover",
            "images/cover_blob",
            "image/jpeg",
            "cover-image",
            b"\xff\xd8jpeg",
        )
        .item("font", "fonts/myfont", "font/woff2", "", b"wOF2font")
        .item(
            "diagram",
            "images/diagram_blob",
            "IMAGE/SVG+XML",
            "",
            LYING_SVG,
        )
        .item(
            "photo",
            "images/photo_blob",
            "IMAGE/PNG",
            "",
            b"\x89PNG\r\n\x1a\n",
        );
    let path = write_book(&fixture.files, "blobs.epub", book);
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let asset = |internal_path: &str| app.read_book_asset(&id, internal_path).unwrap();

    assert_eq!(
        app.read_book_cover(&id).unwrap().unwrap(),
        AssetPayload {
            mime_type: "image/jpeg".to_owned(),
            data: b"\xff\xd8jpeg".to_vec(),
        }
    );
    assert_eq!(
        asset("OEBPS/fonts/myfont"),
        AssetPayload {
            mime_type: "font/woff2".to_owned(),
            data: b"wOF2font".to_vec(),
        }
    );
    assert_eq!(
        asset("OEBPS/images/photo_blob"),
        AssetPayload {
            mime_type: "image/png".to_owned(),
            data: b"\x89PNG\r\n\x1a\n".to_vec(),
        }
    );
    // Declared as markup in upper case: sanitized, under the type it is.
    let diagram = asset("OEBPS/images/diagram_blob");
    assert_eq!(diagram.mime_type, "image/svg+xml");
    assert_eq!(diagram.data, CLEAN_SVG);
    assert_untouched(&books_before);
}

#[test]
fn a_highlight_is_added_by_its_quote_alone() {
    let fixture = fixture();
    let path = write_book(&fixture.files, "book.epub", sample_book());
    let books_before = snapshot(&fixture.files);
    let app = InklineApp::open_at(fixture.data_dir.clone()).unwrap();
    let id = app.open_book(&path).unwrap().summary.book_id;
    let by_quote = |spine_index: usize, quote: &str| {
        app.add_annotation_by_quote(AddAnnotationByQuoteInput {
            book_id: id.clone(),
            spine_index,
            quote: quote.to_owned(),
            color: HighlightColor::Green,
            note: "why it matters".to_owned(),
        })
    };
    // The expectations follow from the chapter text itself.
    let chapter = |spine_index: usize| {
        app.read_chapter_text(&id, spine_index, TextFormat::Text, 0, usize::MAX)
            .unwrap()
            .text
    };
    let chars_before = |text: &str, byte: usize| text[..byte].chars().count();

    // Found as written: the range is the quote, the context is what surrounds it.
    let text = chapter(1);
    let found = by_quote(1, "WAL 模式").unwrap();
    let start = chars_before(&text, text.find("WAL 模式").unwrap());
    let end = start + "WAL 模式".chars().count();
    assert_eq!((found.start_char, found.end_char), (start, end));
    assert_eq!(found.quote_exact, "WAL 模式");
    let before: String = text.chars().take(start).collect();
    assert_eq!(
        found.quote_prefix,
        before
            .chars()
            .skip(before.chars().count().saturating_sub(32))
            .collect::<String>()
    );
    assert_eq!(
        found.quote_suffix,
        text.chars().skip(end).take(32).collect::<String>()
    );
    assert_eq!(
        (found.color.as_str(), found.note.as_str()),
        ("green", "why it matters")
    );

    // Blanks around the quote are not part of it.
    let trimmed = by_quote(1, "  WAL 模式 \n").unwrap();
    assert_eq!(
        (
            trimmed.start_char,
            trimmed.end_char,
            trimmed.quote_exact.as_str()
        ),
        (start, end, "WAL 模式")
    );

    // Found although its line break was collapsed into a space — and the highlight still lies
    // on the chapter as it is, break included.
    let text = chapter(0);
    let across = by_quote(0, "lazy dog. 人工智能").unwrap();
    let begin = chars_before(&text, text.find("lazy dog.").unwrap());
    let stop = chars_before(&text, text.find("人工智能").unwrap() + "人工智能".len());
    assert_eq!((across.start_char, across.end_char), (begin, stop));
    assert_eq!(across.quote_exact, "lazy dog.\n人工智能");

    // Not in the chapter, or nothing at all: refused, and nothing is stored.
    assert!(is_invalid_argument(by_quote(1, "这句话不在书里")));
    assert!(is_invalid_argument(by_quote(1, "   ")));
    assert_eq!(app.list_annotations(&id, None).unwrap().len(), 3);
    assert_untouched(&books_before);
}
