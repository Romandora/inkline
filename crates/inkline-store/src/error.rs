//! Error plumbing: every SQLite failure becomes `InklineError::Storage` with its context.

pub(crate) type Result<T> = std::result::Result<T, InklineError>;

use inkline_core::InklineError;

pub(crate) fn storage(what: &str, error: rusqlite::Error) -> InklineError {
    InklineError::Storage(format!("{what}: {error}"))
}

/// A non-negative `INTEGER` column as `usize`. A negative value means the database file was
/// tampered with.
pub(crate) fn count(value: i64) -> rusqlite::Result<usize> {
    usize::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, value))
}
