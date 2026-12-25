//! [`InklineApp`]: every public use case of Inkline (docs/03 §1.3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use inkline_core::InklineError;
use inkline_core::book_id::BookId;
use inkline_core::epub::{BookMetadata, EpubArchive};
use inkline_core::sanitize::sanitize_xhtml;
use inkline_core::text::{
    chapter_title, char_range, extract_chapter_markdown, extract_chapter_text,
};
use inkline_store::{
    Annotation, BookRecord, Bookmark, ChapterText, IndexSummary, Store, is_blank_query,
};
use uuid::Uuid;

use crate::assets;
use crate::bridge::BRIDGE_SCRIPT;
use crate::cache::{ArchiveCache, SharedArchive};
use crate::export::annotations_markdown;
use crate::model::{
    AddAnnotationByQuoteInput, AssetPayload, BookDetail, BookSummary, ChapterContent,
    CreateAnnotationInput, CreateBookmarkInput, IndexStats, ReaderSettings, ReadingProgress,
    SearchHit, TextFormat, UpdateAnnotationInput, UpdateProgressInput, WorkspaceTabsState,
};

/// Archives that stay open at once; the least recently used one is closed first.
const ARCHIVE_CACHE_CAPACITY: usize = 8;

/// A book id may be abbreviated, but not below this many characters: a shorter prefix
/// would be a guess rather than an identification.
const MIN_BOOK_ID_PREFIX: usize = 6;

/// File name of the database inside the data directory (ADR-02).
const DB_FILE: &str = "inkline.db";

/// The `settings` key the reader preferences are stored under.
const SETTINGS_KEY: &str = "reader";

/// The `settings` key the tabs of the desktop workspace are stored under.
const WORKSPACE_TABS_KEY: &str = "workspace_tabs";

/// Characters of chapter text kept around a bookmark (docs/02 §4.2: `excerpt`).
const BOOKMARK_EXCERPT_CHARS: usize = 60;

/// Characters of context an annotation keeps on either side of its quote (ADR-04).
const ANCHOR_CONTEXT_CHARS: usize = 32;

const MAX_BOOKMARK_LABEL_CHARS: usize = 512;
const MAX_QUOTE_CHARS: usize = 16_384;
const MAX_NOTE_CHARS: usize = 65_536;

/// The whole of Inkline behind one type: the library, the open books, the index and the
/// reader's notes.
///
/// Create one with [`InklineApp::open_default`] (the OS data directory, or `INKLINE_DATA_DIR`)
/// or [`InklineApp::open_at`], then share it freely: every method takes `&self`.
pub struct InklineApp {
    data_dir: PathBuf,
    store: Store,
    archives: Mutex<ArchiveCache>,
}

impl InklineApp {
    /// Opens the default data directory: `INKLINE_DATA_DIR` when it is set, otherwise the
    /// operating system's application data directory (ADR-02).
    pub fn open_default() -> Result<Self, InklineError> {
        Self::open_in(default_data_dir()?)
    }

    /// Opens (creating it when needed) the given data directory.
    pub fn open_at(data_dir: PathBuf) -> Result<Self, InklineError> {
        Self::open_in(data_dir)
    }

    /// The directory the database lives in.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn open_in(data_dir: PathBuf) -> Result<Self, InklineError> {
        std::fs::create_dir_all(&data_dir).map_err(|e| {
            InklineError::Storage(format!(
                "cannot create the data directory {}: {e}",
                data_dir.display()
            ))
        })?;
        let store = Store::open(&data_dir.join(DB_FILE))?;
        Ok(Self {
            data_dir,
            store,
            archives: Mutex::new(ArchiveCache::new(ARCHIVE_CACHE_CAPACITY)),
        })
    }

    // ── Library and opening ────────────────────────────────────────────────────────────

    /// Opens a book: hashes it, parses it, records it in the library (refreshing its path
    /// when it was moved) and keeps its archive open. Progress, bookmarks and annotations
    /// that were saved for this content are there again.
    pub fn open_book(&self, path: &Path) -> Result<BookDetail, InklineError> {
        let path = absolute(path)?;
        // The hash is the identity, so it comes first — and reports a missing file.
        let book_id = BookId::compute_file(&path)?;
        let archive: SharedArchive = Arc::new(EpubArchive::open(&path)?);
        self.record_open(&book_id, &path, &archive)?;
        self.detail(&book_id, &archive)
    }

    /// An opened book, by id or by a unique prefix of at least 6 characters.
    pub fn get_book(&self, book_id_or_prefix: &str) -> Result<BookDetail, InklineError> {
        let book_id = self.resolve_book_id(book_id_or_prefix)?;
        let archive = self.archive(&book_id)?;
        self.detail(&book_id, &archive)
    }

    /// The library, most recently opened first, at most `limit` books. With `query`, only the
    /// books whose title or one of its authors contains it.
    pub fn list_library(
        &self,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<BookSummary>, InklineError> {
        // One query: the position of every book comes back with the book itself.
        let listed = self.store.list_books(query, limit)?;
        let mut books = Vec::with_capacity(listed.len());
        for (record, overall_percent) in listed {
            books.push(BookSummary {
                book_id: record.book_id.to_string(),
                title: record.metadata.title,
                authors: record.metadata.authors,
                language: record.metadata.language,
                file_path: record.file_path,
                spine_count: record.spine_count,
                overall_percent,
                last_opened_at: record.last_opened_at,
                has_cover: record.cover_href.is_some(),
            });
        }
        Ok(books)
    }

    /// Forgets a book together with its progress, bookmarks, annotations and index, returning
    /// its resolved full 64-character id. Resolves solely against SQLite and never touches the
    /// `.epub` file on disk, so a book whose file was deleted or moved can still be removed.
    pub fn remove_book_resolved(&self, book_id: &str) -> Result<String, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        self.cache().remove(&book_id);
        if !self.store.remove_book(&book_id)? {
            return Err(InklineError::BookNotFound(book_id.to_string()));
        }
        Ok(book_id.to_string())
    }

    /// Forgets a book together with its progress, bookmarks, annotations and index. The EPUB
    /// file is never touched.
    pub fn remove_book(&self, book_id: &str) -> Result<(), InklineError> {
        self.remove_book_resolved(book_id).map(|_| ())
    }

    // ── Chapter content and resources ──────────────────────────────────────────────────

    /// A slice of a chapter's text, starting `offset` characters in and at most `max_chars`
    /// long. Offsets and lengths are Unicode scalar values.
    pub fn read_chapter_text(
        &self,
        book_id: &str,
        spine_index: usize,
        format: TextFormat,
        offset: usize,
        max_chars: usize,
    ) -> Result<ChapterContent, InklineError> {
        if max_chars == 0 {
            return Err(InklineError::InvalidArgument(
                "max_chars must be at least 1".to_owned(),
            ));
        }
        let book_id = self.resolve_book_id(book_id)?;
        let archive = self.archive(&book_id)?;
        let bytes = archive.read_spine_item(spine_index)?;
        let (text, extracted_title) = match format {
            TextFormat::Text => {
                let chapter = extract_chapter_text(&bytes)?;
                (chapter.plain_text, chapter.title)
            }
            TextFormat::Markdown => (extract_chapter_markdown(&bytes)?, chapter_title(&bytes)?),
        };
        let total_chars = text.chars().count();
        if offset > total_chars {
            return Err(InklineError::InvalidArgument(format!(
                "offset {offset} is beyond the end of chapter {spine_index} ({total_chars} chars)"
            )));
        }
        let end = offset.saturating_add(max_chars).min(total_chars);
        Ok(ChapterContent {
            book_id: book_id.to_string(),
            spine_index,
            chapter_title: chapter_title_of(&archive, spine_index, extracted_title),
            total_chars,
            offset,
            text: char_range(&text, offset, end)?.to_owned(),
            has_more: end < total_chars,
        })
    }

    /// A chapter as the WebView gets it: sanitized, with the reader theme and the bridge
    /// script carrying the host's `nonce`.
    pub fn render_chapter_html(
        &self,
        book_id: &str,
        spine_index: usize,
        settings: &ReaderSettings,
        nonce: &str,
    ) -> Result<String, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        let archive = self.archive(&book_id)?;
        let bytes = archive.read_spine_item(spine_index)?;
        let mut document = sanitize_xhtml(&bytes)?;
        document.apply_theme(&settings.theme()?)?;
        document.inject_script(nonce, BRIDGE_SCRIPT)?;
        Ok(document.to_html())
    }

    /// One resource of a book by its archive-internal path. XHTML, SVG and CSS come back
    /// sanitized under their own type; everything else as it is stored, under a type a host
    /// can serve without fear — `application/octet-stream` when the book names none.
    pub fn read_book_asset(
        &self,
        book_id: &str,
        internal_path: &str,
    ) -> Result<AssetPayload, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        let archive = self.archive(&book_id)?;
        assets::read_asset(&archive, internal_path)
    }

    /// One resource of a book by an already-normalized archive path (e.g. decoded once by the
    /// custom protocol handler). Skips a second round of percent-decoding / `#fragment` splitting
    /// so filenames containing `#` or `%` resolve cleanly.
    pub fn read_book_asset_canonical(
        &self,
        book_id: &str,
        canonical_path: &str,
    ) -> Result<AssetPayload, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        let archive = self.archive(&book_id)?;
        assets::read_canonical_asset(&archive, canonical_path)
    }

    /// The cover image of a book that declares one.
    pub fn read_book_cover(&self, book_id: &str) -> Result<Option<AssetPayload>, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        let archive = self.archive(&book_id)?;
        let Some(cover_href) = archive.package().cover_href.as_deref() else {
            return Ok(None);
        };
        // The cover was addressed by the book itself: its path is normalized already.
        assets::read_canonical_asset(&archive, cover_href).map(Some)
    }

    // ── Index and search ───────────────────────────────────────────────────────────────

    /// Builds the full-text index of a book unless it already has one. Reading does not wait
    /// for this; a search does (ADR-05).
    pub fn ensure_indexed(&self, book_id: &str) -> Result<IndexStats, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        let IndexSummary {
            chapters_indexed,
            total_chars,
            indexed_at,
        } = self.index_book(&book_id)?;
        Ok(IndexStats {
            book_id: book_id.to_string(),
            chapters_indexed,
            total_chars,
            indexed_at,
        })
    }

    /// Searches a book — indexing it first when necessary — for `query`, taken literally,
    /// whether it is one Chinese character or a phrase with quotes and operators in it.
    pub fn search_book(
        &self,
        book_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        // Nothing can come of it, so the book is not indexed for it either.
        if limit == 0 || is_blank_query(query) {
            return Ok(Vec::new());
        }
        self.index_book(&book_id)?;
        self.store.search(Some(&book_id), query, limit)
    }

    /// Searches every book of the library, most recently opened ones first. Books that were
    /// never indexed are indexed now; one whose file is gone is searched as it was last
    /// indexed.
    pub fn search_library(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, InklineError> {
        if limit == 0 || is_blank_query(query) {
            return Ok(Vec::new());
        }
        for (record, _) in self.store.list_books(None, usize::MAX)? {
            if record.indexed_at.is_none() {
                let _ = self.index_book(&record.book_id);
            }
        }
        self.store.search(None, query, limit)
    }

    // ── Progress, bookmarks and annotations ────────────────────────────────────────────

    /// Saves where the reader is. The overall position is estimated from the chapter lengths
    /// once the book is indexed, and from the chapter count before that.
    pub fn save_progress(
        &self,
        progress: UpdateProgressInput,
    ) -> Result<ReadingProgress, InklineError> {
        let book_id = self.resolve_book_id(&progress.book_id)?;
        let spine_count = self.record(&book_id)?.spine_count;
        if progress.spine_index >= spine_count {
            return Err(InklineError::ChapterOutOfBounds {
                index: progress.spine_index,
                total: spine_count,
            });
        }
        if !progress.scroll_ratio.is_finite() || !(0.0..=1.0).contains(&progress.scroll_ratio) {
            return Err(InklineError::InvalidArgument(format!(
                "scroll_ratio must be within 0.0..=1.0, got {}",
                progress.scroll_ratio
            )));
        }
        let overall_percent = self.overall_percent(
            &book_id,
            spine_count,
            progress.spine_index,
            progress.char_offset,
            f64::from(progress.scroll_ratio),
        );
        let saved = ReadingProgress {
            book_id: book_id.to_string(),
            spine_index: progress.spine_index,
            char_offset: progress.char_offset,
            scroll_ratio: progress.scroll_ratio,
            overall_percent: overall_percent as f32,
            updated_at: now_ms(),
        };
        self.store.save_progress(&saved)?;
        Ok(saved)
    }

    /// The bookmarks of a book, in reading order.
    pub fn list_bookmarks(&self, book_id: &str) -> Result<Vec<Bookmark>, InklineError> {
        let book_id = self.known_book_id(book_id)?;
        self.store.list_bookmarks(&book_id)
    }

    /// Adds a bookmark. Its excerpt is taken from the chapter text around the position.
    pub fn add_bookmark(&self, input: CreateBookmarkInput) -> Result<Bookmark, InklineError> {
        let book_id = self.resolve_book_id(&input.book_id)?;
        let text = self.chapter_plain_text(&book_id, input.spine_index)?;
        let total_chars = text.chars().count();
        if input.char_offset > total_chars {
            return Err(InklineError::InvalidArgument(format!(
                "char_offset {} is beyond the end of chapter {} ({total_chars} chars)",
                input.char_offset, input.spine_index
            )));
        }
        let label = input
            .label
            .map(|label| label.trim().to_owned())
            .filter(|label| !label.is_empty());
        if label
            .as_ref()
            .is_some_and(|label| label.chars().count() > MAX_BOOKMARK_LABEL_CHARS)
        {
            return Err(InklineError::InvalidArgument(format!(
                "a bookmark label may have at most {MAX_BOOKMARK_LABEL_CHARS} characters"
            )));
        }
        let bookmark = Bookmark {
            id: Uuid::new_v4().to_string(),
            book_id: book_id.to_string(),
            spine_index: input.spine_index,
            char_offset: input.char_offset,
            excerpt: text
                .chars()
                .skip(input.char_offset.saturating_sub(BOOKMARK_EXCERPT_CHARS / 2))
                .take(BOOKMARK_EXCERPT_CHARS)
                .collect(),
            label,
            created_at: now_ms(),
        };
        self.store.insert_bookmark(&bookmark)?;
        Ok(bookmark)
    }

    /// Removes a bookmark.
    pub fn delete_bookmark(&self, bookmark_id: &str) -> Result<(), InklineError> {
        if self.store.delete_bookmark(bookmark_id)? {
            return Ok(());
        }
        Err(InklineError::InvalidArgument(format!(
            "there is no bookmark with id {bookmark_id:?}"
        )))
    }

    /// The annotations of a book in reading order — of one chapter only when `spine_index`
    /// is given.
    pub fn list_annotations(
        &self,
        book_id: &str,
        spine_index: Option<usize>,
    ) -> Result<Vec<Annotation>, InklineError> {
        let book_id = self.known_book_id(book_id)?;
        self.store.list_annotations(&book_id, spine_index)
    }

    /// Adds a highlight with its two anchors: the character range and the quoted text with
    /// its context. The range has to lie inside the chapter.
    pub fn add_annotation(&self, input: CreateAnnotationInput) -> Result<Annotation, InklineError> {
        let book_id = self.resolve_book_id(&input.book_id)?;
        let total_chars = self
            .chapter_plain_text(&book_id, input.spine_index)?
            .chars()
            .count();
        if input.start_char >= input.end_char {
            return Err(InklineError::InvalidArgument(
                "end_char must be greater than start_char".to_owned(),
            ));
        }
        if input.end_char > total_chars {
            return Err(InklineError::InvalidArgument(format!(
                "end_char {} is beyond the end of chapter {} ({total_chars} chars)",
                input.end_char, input.spine_index
            )));
        }
        let quote_chars = input.quote_exact.chars().count();
        if quote_chars == 0 || quote_chars > MAX_QUOTE_CHARS {
            return Err(InklineError::InvalidArgument(format!(
                "quote_exact must have 1..={MAX_QUOTE_CHARS} characters, got {quote_chars}"
            )));
        }
        check_note_length(&input.note)?;
        let now = now_ms();
        let annotation = Annotation {
            id: Uuid::new_v4().to_string(),
            book_id: book_id.to_string(),
            spine_index: input.spine_index,
            start_char: input.start_char,
            end_char: input.end_char,
            quote_exact: input.quote_exact,
            // The prefix is cut at its start and the suffix at its end: what stays is the
            // context next to the quote, which is what an anchor is matched against.
            quote_prefix: take_last_chars(&input.quote_prefix, ANCHOR_CONTEXT_CHARS),
            quote_suffix: take_chars(&input.quote_suffix, ANCHOR_CONTEXT_CHARS),
            color: input.color,
            note: input.note,
            created_at: now,
            updated_at: now,
        };
        self.store.insert_annotation(&annotation)?;
        Ok(annotation)
    }

    /// Adds a highlight by its text alone: the quote is looked up in the chapter, and the
    /// range and the context around it follow from where it is found — the first occurrence
    /// is the one annotated. The lookup does not mind how whitespace is written, so a quote
    /// copied with its line breaks collapsed is found all the same.
    pub fn add_annotation_by_quote(
        &self,
        input: AddAnnotationByQuoteInput,
    ) -> Result<Annotation, InklineError> {
        let book_id = self.resolve_book_id(&input.book_id)?;
        let text = self.chapter_plain_text(&book_id, input.spine_index)?;
        let (start, end) = locate_quote(&text, input.quote.trim())?;
        let total_chars = text.chars().count();
        self.add_annotation(CreateAnnotationInput {
            book_id: book_id.to_string(),
            spine_index: input.spine_index,
            start_char: start,
            end_char: end,
            // The chapter's own wording, not the caller's: it is what re-anchoring matches.
            quote_exact: char_range(&text, start, end)?.to_owned(),
            quote_prefix: char_range(&text, start.saturating_sub(ANCHOR_CONTEXT_CHARS), start)?
                .to_owned(),
            quote_suffix: char_range(&text, end, (end + ANCHOR_CONTEXT_CHARS).min(total_chars))?
                .to_owned(),
            color: input.color,
            note: input.note,
        })
    }

    /// Changes the color and the note of an annotation.
    pub fn update_annotation(
        &self,
        input: UpdateAnnotationInput,
    ) -> Result<Annotation, InklineError> {
        if let Some(note) = input.note.as_deref() {
            check_note_length(note)?;
        }
        self.store
            .update_annotation(&input.id, input.color, input.note.as_deref(), now_ms())?
            .ok_or_else(|| {
                InklineError::InvalidArgument(format!(
                    "there is no annotation with id {:?}",
                    input.id
                ))
            })
    }

    /// Removes an annotation.
    pub fn delete_annotation(&self, annotation_id: &str) -> Result<(), InklineError> {
        if self.store.delete_annotation(annotation_id)? {
            return Ok(());
        }
        Err(InklineError::InvalidArgument(format!(
            "there is no annotation with id {annotation_id:?}"
        )))
    }

    /// The annotations of a book as Markdown notes, grouped by chapter.
    pub fn export_annotations_markdown(&self, book_id: &str) -> Result<String, InklineError> {
        let book_id = self.resolve_book_id(book_id)?;
        let record = self.record(&book_id)?;
        let annotations = self.store.list_annotations(&book_id, None)?;
        let mut titles: HashMap<usize, String> =
            self.store.chapter_titles(&book_id)?.into_iter().collect();
        // A book that was never indexed has no titles in the store. They are taken from the
        // book then — as long as its file is around — exactly as the index would take them,
        // so that the notes do not depend on whether the book was ever searched.
        let untitled = annotations
            .iter()
            .any(|annotation| !titles.contains_key(&annotation.spine_index));
        if untitled && let Ok(archive) = self.archive(&book_id) {
            for annotation in &annotations {
                let spine_index = annotation.spine_index;
                titles.entry(spine_index).or_insert_with(|| {
                    let document = archive
                        .read_spine_item(spine_index)
                        .ok()
                        .and_then(|bytes| chapter_title(&bytes).ok().flatten());
                    chapter_title_of(&archive, spine_index, document)
                });
            }
        }
        Ok(annotations_markdown(
            &record.metadata.title,
            &annotations,
            &titles,
        ))
    }

    // ── Preferences ─────────────────────────────────────────────────────────────────────

    /// The reader's preferences; the defaults when none were saved, or the saved ones cannot
    /// be read or are out of range.
    pub fn get_settings(&self) -> Result<ReaderSettings, InklineError> {
        let Some(json) = self.store.get_setting(SETTINGS_KEY)? else {
            return Ok(ReaderSettings::default());
        };
        // Preferences must never keep a reader from opening a chapter: unreadable or
        // out-of-range ones are replaced by the defaults rather than reported.
        let settings: ReaderSettings = serde_json::from_str(&json).unwrap_or_default();
        if settings.theme().is_ok() {
            Ok(settings)
        } else {
            Ok(ReaderSettings::default())
        }
    }

    /// Saves the reader's preferences. Out-of-range values are rejected.
    pub fn save_settings(&self, settings: &ReaderSettings) -> Result<(), InklineError> {
        settings.theme()?;
        let json = serde_json::to_string(settings)
            .map_err(|e| InklineError::Storage(format!("cannot encode the settings: {e}")))?;
        self.store.set_setting(SETTINGS_KEY, &json, now_ms())
    }

    // ── The desktop workspace ────────────────────────────────────────────────────────────

    /// The tabs the desktop app had open when it was last closed: none when it never was, or
    /// when what was saved cannot be read.
    pub fn get_workspace_tabs(&self) -> Result<WorkspaceTabsState, InklineError> {
        let Some(json) = self.store.get_setting(WORKSPACE_TABS_KEY)? else {
            return Ok(WorkspaceTabsState::default());
        };
        Ok(serde_json::from_str(&json).unwrap_or_default())
    }

    /// Remembers the open tabs for the next start.
    pub fn save_workspace_tabs(&self, state: &WorkspaceTabsState) -> Result<(), InklineError> {
        let json = serde_json::to_string(state)
            .map_err(|e| InklineError::Storage(format!("cannot encode the workspace: {e}")))?;
        self.store.set_setting(WORKSPACE_TABS_KEY, &json, now_ms())
    }

    // ── Internals ───────────────────────────────────────────────────────────────────────

    fn cache(&self) -> MutexGuard<'_, ArchiveCache> {
        self.archives.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The full id of a book given by its id or by a unique prefix of at least
    /// [`MIN_BOOK_ID_PREFIX`] characters.
    fn resolve_book_id(&self, book_id_or_prefix: &str) -> Result<BookId, InklineError> {
        let prefix = book_id_or_prefix.trim().to_ascii_lowercase();
        let is_hex = (MIN_BOOK_ID_PREFIX..=64).contains(&prefix.len())
            && prefix.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_hex {
            return Err(InklineError::InvalidArgument(format!(
                "a book id is 64 hex characters or a unique prefix of at least \
                 {MIN_BOOK_ID_PREFIX} of them, got {book_id_or_prefix:?}"
            )));
        }
        let matches = self.store.book_ids_with_prefix(&prefix)?;
        match matches.as_slice() {
            [] => Err(InklineError::BookNotFound(prefix)),
            [only] => BookId::parse(only),
            several => Err(InklineError::AmbiguousBookId {
                prefix,
                count: several.len(),
            }),
        }
    }

    /// The library record of a book, or `BookNotFound`.
    fn record(&self, book_id: &BookId) -> Result<BookRecord, InklineError> {
        self.store
            .get_book(book_id)?
            .ok_or_else(|| InklineError::BookNotFound(book_id.to_string()))
    }

    /// Resolves an id and makes sure the book is in the library.
    fn known_book_id(&self, book_id_or_prefix: &str) -> Result<BookId, InklineError> {
        let book_id = self.resolve_book_id(book_id_or_prefix)?;
        self.record(&book_id)?;
        Ok(book_id)
    }

    /// The archive of a book: from the cache, or opened from its recorded path after
    /// checking that the file still holds this book's content.
    fn archive(&self, book_id: &BookId) -> Result<SharedArchive, InklineError> {
        if let Some(archive) = self.cache().get(book_id) {
            return Ok(archive);
        }
        let record = self.record(book_id)?;
        let path = Path::new(&record.file_path);
        let actual = BookId::compute_file(path)?;
        if actual != *book_id {
            return Err(InklineError::InvalidEpub(format!(
                "{} no longer holds this book: its content hashes to {actual}",
                record.file_path
            )));
        }
        let archive: SharedArchive = Arc::new(EpubArchive::open(path)?);
        self.cache().insert(book_id.clone(), Arc::clone(&archive));
        Ok(archive)
    }

    fn record_open(
        &self,
        book_id: &BookId,
        path: &Path,
        archive: &SharedArchive,
    ) -> Result<(), InklineError> {
        let now = now_ms();
        let package = archive.package();
        let file_size = std::fs::metadata(path).map_err(|e| {
            InklineError::Storage(format!("cannot read the size of {}: {e}", path.display()))
        })?;
        self.store.upsert_book(&BookRecord {
            book_id: book_id.clone(),
            file_path: path.display().to_string(),
            file_size: file_size.len(),
            metadata: package.metadata.clone(),
            cover_href: package.cover_href.clone(),
            spine_count: package.spine.len(),
            added_at: now,
            last_opened_at: now,
            indexed_at: None,
        })?;
        self.cache().insert(book_id.clone(), Arc::clone(archive));
        Ok(())
    }

    fn detail(
        &self,
        book_id: &BookId,
        archive: &SharedArchive,
    ) -> Result<BookDetail, InklineError> {
        let BookRecord {
            book_id: _,
            file_path,
            file_size: _,
            metadata,
            cover_href,
            spine_count,
            added_at: _,
            last_opened_at,
            indexed_at: _,
        } = self.record(book_id)?;
        let progress = self
            .store
            .get_progress(book_id)?
            .unwrap_or(ReadingProgress {
                book_id: book_id.to_string(),
                spine_index: 0,
                char_offset: 0,
                scroll_ratio: 0.0,
                overall_percent: 0.0,
                updated_at: 0,
            });
        let package = archive.package();
        let BookMetadata {
            title,
            authors,
            language,
            publisher,
            description,
            identifier: _,
        } = metadata;
        Ok(BookDetail {
            summary: BookSummary {
                book_id: book_id.to_string(),
                title,
                authors,
                language,
                file_path,
                spine_count,
                overall_percent: progress.overall_percent,
                last_opened_at,
                has_cover: cover_href.is_some(),
            },
            publisher,
            description,
            toc: package.toc.clone(),
            spine: package.spine.clone(),
            progress,
        })
    }

    /// Brings the index of a library book up to date and reports what it holds.
    fn index_book(&self, book_id: &BookId) -> Result<IndexSummary, InklineError> {
        let archive = self.archive(book_id)?;
        if let Some(summary) = self.store.index_summary(book_id)? {
            return Ok(summary);
        }
        let spine_count = archive.package().spine.len();
        let mut chapters = Vec::with_capacity(spine_count);
        for spine_index in 0..spine_count {
            // A chapter that cannot be read or sanitized is indexed as empty: one broken file
            // must not make the whole book unsearchable.
            let extracted = archive
                .read_spine_item(spine_index)
                .ok()
                .and_then(|bytes| extract_chapter_text(&bytes).ok());
            let (title, plain_text) = extracted.map_or((None, String::new()), |chapter| {
                (chapter.title, chapter.plain_text)
            });
            chapters.push(ChapterText {
                spine_index,
                chapter_title: chapter_title_of(&archive, spine_index, title),
                plain_text,
            });
        }
        let summary = IndexSummary {
            chapters_indexed: chapters.len(),
            total_chars: chapters
                .iter()
                .map(|chapter| chapter.plain_text.chars().count())
                .sum(),
            indexed_at: now_ms(),
        };
        self.store
            .replace_chapter_texts(book_id, &chapters, summary.indexed_at)?;
        Ok(summary)
    }

    /// The plain text of a chapter, exactly as it is indexed.
    fn chapter_plain_text(
        &self,
        book_id: &BookId,
        spine_index: usize,
    ) -> Result<String, InklineError> {
        let archive = self.archive(book_id)?;
        let bytes = archive.read_spine_item(spine_index)?;
        Ok(extract_chapter_text(&bytes)?.plain_text)
    }

    /// Position in the whole book in percent. Once the book is indexed every chapter counts
    /// for its length; before that, they all count the same.
    fn overall_percent(
        &self,
        book_id: &BookId,
        spine_count: usize,
        spine_index: usize,
        char_offset: usize,
        scroll_ratio: f64,
    ) -> f64 {
        let counts = self.store.chapter_char_counts(book_id).unwrap_or_default();
        let (done, total) = if counts.len() == spine_count {
            let length = |index: usize| {
                counts
                    .iter()
                    .find(|(candidate, _)| *candidate == index)
                    .map_or(0.0, |(_, chars)| *chars as f64)
            };
            let current = length(spine_index);
            let in_chapter = (char_offset as f64 / current.max(1.0)).max(scroll_ratio);
            let before: f64 = counts
                .iter()
                .filter(|(candidate, _)| *candidate < spine_index)
                .map(|(_, chars)| *chars as f64)
                .sum();
            let whole: f64 = counts.iter().map(|(_, chars)| *chars as f64).sum();
            (before + current * in_chapter.clamp(0.0, 1.0), whole)
        } else {
            (
                spine_index as f64 + scroll_ratio.clamp(0.0, 1.0),
                spine_count as f64,
            )
        };
        if total <= 0.0 {
            return 0.0;
        }
        (done / total * 100.0).clamp(0.0, 100.0)
    }
}

/// The data directory `open_default` uses (ADR-02).
fn default_data_dir() -> Result<PathBuf, InklineError> {
    if let Some(dir) = std::env::var_os("INKLINE_DATA_DIR").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let base = dirs::data_dir().ok_or_else(|| {
        InklineError::Storage(
            "cannot locate the user's data directory; set INKLINE_DATA_DIR".to_owned(),
        )
    })?;
    // Linux convention is a lower-case directory; Windows and macOS keep the application's name.
    let application = if cfg!(target_os = "linux") {
        "inkline"
    } else {
        "Inkline"
    };
    Ok(base.join(application))
}

/// An absolute path, without resolving links or touching the file.
fn absolute(path: &Path) -> Result<PathBuf, InklineError> {
    std::path::absolute(path).map_err(|e| {
        InklineError::InvalidArgument(format!("{} is not a usable path: {e}", path.display()))
    })
}

/// The first `max` characters of a text.
fn take_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The last `max` characters of a text.
fn take_last_chars(text: &str, max: usize) -> String {
    let start = text.chars().count().saturating_sub(max);
    text.chars().skip(start).collect()
}

/// Where `quote` is found in `text`, as a range of Unicode scalar values. Exactly if it can
/// be; otherwise with every run of whitespace taken as one space on either side, so that the
/// range still lies on the text as it is.
fn locate_quote(text: &str, quote: &str) -> Result<(usize, usize), InklineError> {
    let not_found = || {
        InklineError::InvalidArgument(format!(
            "the quote is not in the chapter: {:?}",
            quote.chars().take(80).collect::<String>()
        ))
    };
    if quote.is_empty() {
        return Err(InklineError::InvalidArgument(
            "the quote must have at least one character".to_owned(),
        ));
    }
    if let Some(at) = text.find(quote) {
        let start = text[..at].chars().count();
        return Ok((start, start + quote.chars().count()));
    }
    // `folded` is the text with whitespace runs as single spaces; `starts` maps each of its
    // characters to the character of the text it begins at.
    let mut folded = String::new();
    let mut starts = Vec::new();
    let mut after_space = false;
    for (index, c) in text.chars().enumerate() {
        if c.is_whitespace() {
            if after_space {
                continue;
            }
            after_space = true;
            folded.push(' ');
        } else {
            after_space = false;
            folded.push(c);
        }
        starts.push(index);
    }
    let needle: String = quote
        .split(char::is_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let Some(at) = folded.find(&needle) else {
        return Err(not_found());
    };
    let first = folded[..at].chars().count();
    let past_last = first + needle.chars().count();
    // The range ends where the character after the quote begins — or at the end of the text.
    let end = starts
        .get(past_last)
        .copied()
        .unwrap_or(text.chars().count());
    Ok((starts.get(first).copied().unwrap_or(0), end))
}

fn check_note_length(note: &str) -> Result<(), InklineError> {
    if note.chars().count() > MAX_NOTE_CHARS {
        return Err(InklineError::InvalidArgument(format!(
            "a note may have at most {MAX_NOTE_CHARS} characters"
        )));
    }
    Ok(())
}

/// The title a chapter goes by: the one the table of contents gives it, else the one from
/// the document itself, else a number.
fn chapter_title_of(
    archive: &SharedArchive,
    spine_index: usize,
    extracted_title: Option<String>,
) -> String {
    let non_empty = |title: Option<String>| title.filter(|title| !title.is_empty());
    non_empty(
        archive
            .package()
            .spine
            .get(spine_index)
            .and_then(|item| item.title.clone()),
    )
    .or(non_empty(extracted_title))
    .unwrap_or_else(|| format!("Chapter {}", spine_index + 1))
}

/// Now, as Unix epoch milliseconds.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |passed| {
            i64::try_from(passed.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    fn is_send_and_sync<T: Send + Sync>() {}

    #[test]
    fn the_app_can_be_shared_between_threads() {
        is_send_and_sync::<super::InklineApp>();
    }
}
