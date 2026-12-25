//! The value objects of the `InklineApp` contract (docs/03 §1.2) and the inputs of its
//! write methods.

use serde::{Deserialize, Serialize};

use inkline_core::InklineError;
use inkline_core::sanitize::{FontPreset, ReaderTheme, ThemeMode};

pub use inkline_core::epub::{SpineItem as SpineEntry, TocEntry};
pub use inkline_store::{Annotation, Bookmark, HighlightColor, ReadingProgress, SearchHit};

/// A book as the library lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookSummary {
    /// SHA-256 of the EPUB file, as 64 hex characters.
    pub book_id: String,
    /// `dc:title`.
    pub title: String,
    /// Every `dc:creator`.
    pub authors: Vec<String>,
    /// `dc:language`.
    pub language: Option<String>,
    /// Absolute path of the file at its last opening.
    pub file_path: String,
    /// Number of spine items.
    pub spine_count: usize,
    /// How far the reader has got, `0.0..=100.0`.
    pub overall_percent: f32,
    /// When the book was last opened: Unix epoch milliseconds.
    pub last_opened_at: i64,
    /// Whether the book declares a cover image.
    pub has_cover: bool,
}

/// A book, opened: its summary, the rest of its metadata, the table of contents, the spine
/// and the reading position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookDetail {
    /// The book as the library lists it.
    pub summary: BookSummary,
    /// `dc:publisher`.
    pub publisher: Option<String>,
    /// `dc:description`.
    pub description: Option<String>,
    /// Table of contents, already resolved through the three-level fallback.
    pub toc: Vec<TocEntry>,
    /// Spine in reading order.
    pub spine: Vec<SpineEntry>,
    /// The saved reading position.
    pub progress: ReadingProgress,
}

/// How chapter text is returned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextFormat {
    /// Normalized plain text, the text that offsets refer to.
    #[default]
    Text,
    /// Lightweight Markdown (headings, lists, quotes, code) for people and language models.
    Markdown,
}

/// A slice of one chapter's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterContent {
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Title the chapter goes by.
    pub chapter_title: String,
    /// Length of the whole chapter text, in Unicode scalar values.
    pub total_chars: usize,
    /// Where this slice starts, in Unicode scalar values.
    pub offset: usize,
    /// The slice itself.
    pub text: String,
    /// Whether there is more text after this slice.
    pub has_more: bool,
}

/// A resource read out of a book, ready to be served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetPayload {
    /// MIME type, with a `charset` for text.
    pub mime_type: String,
    /// The bytes. Markup (XHTML, SVG, CSS) has been through the sanitizer.
    pub data: Vec<u8>,
}

/// What building the full-text index of a book yielded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStats {
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Number of chapters in the index.
    pub chapters_indexed: usize,
    /// Sum of their character counts, in Unicode scalar values.
    pub total_chars: usize,
    /// When the index was built: Unix epoch milliseconds.
    pub indexed_at: i64,
}

/// How pages are laid out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutMode {
    /// One continuous column.
    #[default]
    Scrolled,
    /// Page by page, horizontally.
    Paginated,
}

/// The reader's preferences.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReaderSettings {
    /// Color scheme.
    pub theme: ThemeMode,
    /// Font stack.
    pub font_family: FontPreset,
    /// Body font size in CSS pixels, `8..=96`.
    pub font_size_px: u16,
    /// Body line height, unitless, `0.8..=4.0`.
    pub line_height: f32,
    /// Maximum line length of the text column, in `ch`, `20..=200`.
    pub max_width_ch: u16,
    /// Scrolled or paginated.
    pub layout_mode: LayoutMode,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            font_family: FontPreset::Serif,
            font_size_px: 18,
            line_height: 1.75,
            max_width_ch: 68,
            layout_mode: LayoutMode::Scrolled,
        }
    }
}

impl ReaderSettings {
    /// The theme these settings paint a chapter with. Out-of-range values are rejected.
    pub fn theme(&self) -> Result<ReaderTheme, InklineError> {
        ReaderTheme::new(
            self.theme,
            self.font_family,
            self.font_size_px,
            self.line_height,
            self.max_width_ch,
        )
    }
}

/// The tabs the desktop app had open, to open them again next time (docs/03 §4.1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceTabsState {
    /// One tab per open book, in the order the tabs are shown.
    pub tabs: Vec<WorkspaceTab>,
    /// The book whose tab was in front, when any tab was.
    pub active_book_id: Option<String>,
}

/// One open tab of the desktop workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceTab {
    /// The book, as 64 hex characters.
    pub book_id: String,
    /// Spine index of the chapter the tab shows.
    pub spine_index: usize,
    /// First visible character of that chapter, in Unicode scalar values.
    pub char_offset: usize,
}

/// A new reading position to save.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateProgressInput {
    /// The book: its id, or a unique prefix of at least 6 characters.
    pub book_id: String,
    /// Spine index of the chapter being read.
    pub spine_index: usize,
    /// First visible character of the chapter, in Unicode scalar values.
    pub char_offset: usize,
    /// How far the viewport has scrolled through the chapter, `0.0..=1.0`.
    pub scroll_ratio: f32,
}

/// A bookmark to create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateBookmarkInput {
    /// The book: its id, or a unique prefix of at least 6 characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Position in the chapter, in Unicode scalar values.
    pub char_offset: usize,
    /// Optional name; blank means none.
    pub label: Option<String>,
}

/// A highlight with an optional note to create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateAnnotationInput {
    /// The book: its id, or a unique prefix of at least 6 characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// Start of the highlighted range, in Unicode scalar values (inclusive).
    pub start_char: usize,
    /// End of the highlighted range, in Unicode scalar values (exclusive).
    pub end_char: usize,
    /// The highlighted text.
    pub quote_exact: String,
    /// Up to 32 characters that precede the quote; longer input keeps its end, the part next
    /// to the quote.
    pub quote_prefix: String,
    /// Up to 32 characters that follow the quote; longer input keeps its start.
    pub quote_suffix: String,
    /// Color of the highlight.
    pub color: HighlightColor,
    /// The reader's note, Markdown plain text.
    pub note: String,
}

/// A highlight to create from its text alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddAnnotationByQuoteInput {
    /// The book: its id, or a unique prefix of at least 6 characters.
    pub book_id: String,
    /// Spine index of the chapter.
    pub spine_index: usize,
    /// The text to highlight. It has to occur in the chapter, although runs of whitespace
    /// may be written differently in it than in the chapter.
    pub quote: String,
    /// Color of the highlight.
    pub color: HighlightColor,
    /// The reader's note, Markdown plain text.
    pub note: String,
}

/// Changes to an annotation; `None` leaves a field as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAnnotationInput {
    /// Id of the annotation.
    pub id: String,
    /// New color.
    pub color: Option<HighlightColor>,
    /// New note.
    pub note: Option<String>,
}
