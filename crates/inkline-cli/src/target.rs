//! A book as a command names it (docs/03 §2: `<PATH_OR_ID>`): by the path of its file or by
//! its id.

use std::path::Path;

use inkline_core::InklineError;
use inkline_ops::{BookDetail, InklineApp};

/// Opens the book a command points at. A value that could be an id — 6 to 64 hexadecimal
/// characters, a whole id or a unique prefix — is tried as one first; anything else, and an
/// id-like value the library does not know, is taken for the path of a file.
pub(crate) fn open(app: &InklineApp, target: &str) -> Result<BookDetail, InklineError> {
    let target = target.trim();
    if looks_like_an_id(target) {
        match app.get_book(target) {
            Ok(detail) => return Ok(detail),
            // No book of the library goes by that id: a file of that name may still exist.
            Err(error @ InklineError::BookNotFound(_)) => {
                if !Path::new(target).exists() {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
    }
    app.open_book(Path::new(target))
}

fn looks_like_an_id(value: &str) -> bool {
    (6..=64).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
