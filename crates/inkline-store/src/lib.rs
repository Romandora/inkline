//! Local store of Inkline: the one SQLite database every front end shares (ADR-02).
//!
//! * [`Store::open`] creates or opens `inkline.db`, applies the connection pragmas of docs/02
//!   §4.1 and brings the schema up to date through its `user_version` migrations.
//! * Books, reading progress, bookmarks, annotations and settings are plain CRUD over the
//!   seven tables of docs/02 §4.2. The foreign keys cascade, so removing a book removes
//!   everything that belonged to it, its rows of the full-text index included.
//! * [`Store::search`] routes a query to the FTS5 `trigram` index or, when it is shorter than
//!   three characters, to the fallback scan, and turns matches into [`SearchHit`]s whose
//!   offsets count Unicode scalar values.
//!
//! Every method takes `&self`; the connection sits behind a mutex, so a `Store` can be shared
//! between threads. WAL mode and `busy_timeout` keep other processes (CLI, MCP) from colliding
//! with a running desktop app. Nothing panics: failures are `InklineError::Storage`.

mod books;
mod error;
mod notes;
mod progress;
mod schema;
mod search;
mod settings;
mod store;

#[cfg(test)]
mod tests;

pub use books::BookRecord;
pub use inkline_core::InklineError;
pub use notes::{Annotation, Bookmark, HighlightColor};
pub use progress::ReadingProgress;
pub use search::{ChapterText, IndexSummary, SearchHit, is_blank_query};
pub use store::Store;
