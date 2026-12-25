//! Use cases of Inkline: the one business facade every front end calls (docs/03 §1).
//!
//! [`InklineApp`] coordinates `inkline-core` (parsing, sanitizing, text) and `inkline-store`
//! (the SQLite database). Opening a book computes the hash of its content, registers it in the
//! library and keeps its archive in a small in-memory cache, so progress, bookmarks and
//! annotations follow a book wherever its file moves (ADR-03). The desktop app, the CLI and
//! the MCP server call nothing else: they hold no business logic of their own.
//!
//! Every method takes `&self`; an `InklineApp` can be shared between threads. Nothing panics:
//! failures are structured [`InklineError`] values.

mod app;
mod assets;
mod bridge;
mod cache;
mod error;
mod export;
pub mod model;

pub use app::InklineApp;
pub use bridge::BRIDGE_SCRIPT;
pub use error::error_code;
pub use inkline_core::InklineError;
pub use inkline_store::{Annotation, Bookmark, HighlightColor, ReadingProgress, SearchHit};
pub use model::{
    AddAnnotationByQuoteInput, AssetPayload, BookDetail, BookSummary, ChapterContent,
    CreateAnnotationInput, CreateBookmarkInput, IndexStats, LayoutMode, ReaderSettings, SpineEntry,
    TextFormat, TocEntry, UpdateAnnotationInput, UpdateProgressInput, WorkspaceTab,
    WorkspaceTabsState,
};
