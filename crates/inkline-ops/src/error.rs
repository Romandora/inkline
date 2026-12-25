//! Reporting errors to machines: a short, stable name for every [`InklineError`], for the
//! fronts whose output is parsed rather than read — the CLI in `--json` mode and the MCP
//! server.

use inkline_core::InklineError;

/// A short, stable name for an error, the same whatever words it is reported in.
pub fn error_code(error: &InklineError) -> &'static str {
    match error {
        InklineError::FileNotFound(_) => "file_not_found",
        InklineError::BookNotFound(_) => "book_not_found",
        InklineError::AmbiguousBookId { .. } => "ambiguous_book_id",
        InklineError::InvalidEpub(_) => "invalid_epub",
        InklineError::DrmProtected => "drm_protected",
        InklineError::PathTraversal(_) => "path_traversal",
        InklineError::ResourceTooLarge(_) => "resource_too_large",
        InklineError::ArchiveLimitExceeded(_) => "archive_limit_exceeded",
        InklineError::ZipBombSuspected(_) => "zip_bomb_suspected",
        InklineError::ChapterOutOfBounds { .. } => "chapter_out_of_bounds",
        InklineError::InvalidArgument(_) => "invalid_argument",
        InklineError::Storage(_) => "storage",
        InklineError::Io(_) => "io",
    }
}
