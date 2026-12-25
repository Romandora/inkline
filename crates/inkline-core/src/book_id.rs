//! Content-addressed book identity (ADR-03).
//!
//! A [`BookId`] is the SHA-256 of the EPUB file content, so progress, bookmarks and annotations
//! survive moves and renames and never depend on a mutable path.

use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::InklineError;

const READ_CHUNK_BYTES: usize = 64 * 1024;

/// SHA-256 of an EPUB file's content, as 64 lowercase hex characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BookId(String);

impl BookId {
    /// Validates a stored or user-supplied id (upper-case hex is accepted and lower-cased).
    pub fn parse(value: &str) -> Result<Self, InklineError> {
        let is_sha256_hex = value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit());
        if is_sha256_hex {
            Ok(Self(value.to_ascii_lowercase()))
        } else {
            Err(InklineError::InvalidArgument(format!(
                "book id must be 64 hex characters, got {value:?}"
            )))
        }
    }

    /// The id as lowercase hex.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Computes the id of a byte stream (the EPUB file content) without buffering it.
    pub fn compute(mut reader: impl Read) -> Result<Self, InklineError> {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; READ_CHUNK_BYTES];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(Self(format!("{:x}", hasher.finalize())))
    }

    /// Computes the id of a file on disk. The file is opened read-only; it is never modified.
    pub fn compute_file(path: &Path) -> Result<Self, InklineError> {
        let file = File::open(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => InklineError::FileNotFound(path.display().to_string()),
            _ => InklineError::Io(e),
        })?;
        Self::compute(BufReader::new(file))
    }
}

impl fmt::Display for BookId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn sha256_of_known_vector_is_lowercase_hex() -> Result<(), Box<dyn std::error::Error>> {
        let id = BookId::compute(&b"abc"[..])?;
        assert_eq!(
            id.as_str(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(id.to_string(), id.as_str());
        assert_eq!(
            BookId::parse("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD")?,
            id
        );
        assert!(BookId::parse("abc").is_err());
        assert!(BookId::parse(&"g".repeat(64)).is_err());
        assert!(BookId::parse("").is_err());
        Ok(())
    }

    #[test]
    fn file_hash_streams_in_chunks_and_missing_files_are_reported()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let data: Vec<u8> = (0..(3 * READ_CHUNK_BYTES + 7) as u32)
            .map(|i| i as u8)
            .collect();
        let path = dir.path().join("book.epub");
        std::fs::write(&path, &data)?;
        assert_eq!(BookId::compute_file(&path)?, BookId::compute(&data[..])?);
        assert!(matches!(
            BookId::compute_file(&dir.path().join("missing.epub")),
            Err(InklineError::FileNotFound(_))
        ));
        Ok(())
    }
}
