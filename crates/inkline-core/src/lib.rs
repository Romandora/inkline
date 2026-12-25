//! Pure-Rust core of Inkline.
//!
//! `inkline-core` has zero database, UI and network dependencies. It turns untrusted
//! EPUB byte streams into safe, structured data:
//!
//! * [`zip_guard`]: [`SafeZipArchive`](zip_guard::SafeZipArchive) — ZIP defense (entry count,
//!   decompressed-size caps, zip-bomb ratio guard, traversal-safe entry names).
//! * [`path`]: [`normalize_epub_path`](path::normalize_epub_path) — virtual path normalization.
//! * [`epub`]: EPUB 2 / EPUB 3 package parsing (container, OPF, DRM detection, 3-level TOC).
//! * [`sanitize`]: allow-list sanitizer for XHTML / SVG / CSS plus theme and nonce-bridge injection.
//! * [`text`]: plain-text extraction with Unicode-scalar offsets and lightweight Markdown.
//! * [`book_id`]: content-addressed [`BookId`](book_id::BookId) (SHA-256).
//!
//! Every function returns a structured [`InklineError`] instead of panicking.

pub mod book_id;
pub mod epub;
pub mod error;
pub mod limits;
pub mod path;
pub mod sanitize;
pub mod text;
pub mod zip_guard;

pub use error::InklineError;
pub use limits::Limits;

#[cfg(any(test, feature = "testutil"))]
pub mod testutil;
