//! ZIP defense: every byte that leaves an archive passes through this module (docs/02 §1.1).
//!
//! [`SafeZipArchive`] enforces, on every read:
//!
//! * the number of entries in the archive ([`InklineError::ArchiveLimitExceeded`]);
//! * traversal-safe entry names — `..` segments, absolute and drive-letter paths are refused
//!   when the archive is opened ([`InklineError::PathTraversal`]);
//! * a decompressed-size cap per entry kind ([`InklineError::ResourceTooLarge`]);
//! * a zip-bomb heuristic on the *streamed* expansion ratio ([`InklineError::ZipBombSuspected`]).
//!
//! Entries are never extracted to disk and never buffered whole before being measured: the
//! reader stops as soon as a limit is crossed, so peak memory stays bounded by the caps.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use zip::ZipArchive;
use zip::result::ZipError;

use crate::error::InklineError;
use crate::limits::Limits;

/// Read chunk used while streaming an entry; every chunk is measured before it is buffered.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// File extensions that get the (larger) media cap. Everything else — including unknown
/// extensions — gets the smaller text cap.
const MEDIA_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ttf", "otf", "woff", "woff2",
    "mp3", "mp4", "m4a", "m4b", "m4v", "ogg", "oga", "ogv", "opus", "wav", "flac", "webm", "pdf",
];

struct EntryInfo {
    archive_index: usize,
    name: String,
    encrypted: bool,
    uncompressed_size: u64,
    compressed_size: u64,
}

/// Counts the compressed bytes actually pulled from the source while an entry is decompressed.
struct CountingReader<R> {
    inner: R,
    consumed: Arc<AtomicU64>,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.consumed.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl<R: Seek> Seek for CountingReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// A ZIP archive that applies the safety limits of [`Limits`] to every read.
///
/// All methods take `&self`; the archive is shared through an internal lock, so it can be put
/// behind an `Arc` and used from several threads.
pub struct SafeZipArchive<R> {
    archive: Mutex<ZipArchive<CountingReader<R>>>,
    /// Bytes pulled from the underlying reader so far; the expansion-ratio check reads it.
    consumed: Arc<AtomicU64>,
    entries: Vec<EntryInfo>,
    by_name: HashMap<String, usize>,
    limits: Limits,
}

impl<R: Read + Seek> SafeZipArchive<R> {
    /// Opens an archive from a seekable reader and indexes its entries.
    pub fn new(reader: R, limits: Limits) -> Result<Self, InklineError> {
        let consumed = Arc::new(AtomicU64::new(0));
        let archive = ZipArchive::new(CountingReader {
            inner: reader,
            consumed: Arc::clone(&consumed),
        })
        .map_err(|e| map_zip_error(e, "cannot read zip archive"))?;

        let count = archive.len();
        if count > limits.max_entries {
            return Err(InklineError::ArchiveLimitExceeded(format!(
                "{count} entries (limit {})",
                limits.max_entries
            )));
        }
        let mut entries = Vec::with_capacity(count);
        let mut by_name = HashMap::with_capacity(count);
        for archive_index in 0..count {
            let entry = archive
                .by_index_data(archive_index)
                .map_err(|e| map_zip_error(e, "cannot read zip entry metadata"))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry
                .name()
                .map_err(|e| map_zip_error(e, "cannot decode zip entry name"))?;
            let name = canonicalize(&name)?;
            by_name.entry(name.clone()).or_insert(entries.len());
            entries.push(EntryInfo {
                archive_index,
                name,
                encrypted: entry.encrypted(),
                uncompressed_size: entry.size(),
                compressed_size: entry.compressed_size(),
            });
        }
        Ok(Self {
            archive: Mutex::new(archive),
            consumed,
            entries,
            by_name,
            limits,
        })
    }

    /// The limits this archive enforces.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Number of file entries (directory entries are not counted).
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Names of all file entries, in archive order.
    pub fn entry_names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// Whether an entry with exactly this name exists.
    pub fn contains(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.name == name)
    }

    /// Reads one entry completely, streaming it through the size and zip-bomb guards.
    ///
    /// `name` is an archive-internal path, the way [`Self::entry_names`] reports it and
    /// [`normalize_epub_path`](crate::path::normalize_epub_path) produces it. It is not a URL:
    /// `#`, `%` and their encodings are ordinary characters, so a URL is resolved once by the
    /// caller. Lookups try an exact name first, then an ASCII case-insensitive match, and a
    /// path that escapes the archive is refused like it is when the archive is opened.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, InklineError> {
        let path = canonicalize(name)?;
        let index = self
            .by_name
            .get(&path)
            .copied()
            .or_else(|| {
                self.entries
                    .iter()
                    .position(|entry| entry.name.eq_ignore_ascii_case(&path))
            })
            .ok_or_else(|| InklineError::InvalidEpub(format!("zip entry not found: {path}")))?;
        let info = &self.entries[index];
        if info.encrypted {
            return Err(InklineError::DrmProtected);
        }
        let limit = self.limit_for(&path);
        // Fail fast on the declared sizes; the streaming guard below re-checks the real stream,
        // because headers can lie.
        enforce(
            self.limits,
            info.uncompressed_size,
            info.compressed_size,
            limit,
            &path,
        )?;

        let consumed = Arc::clone(&self.consumed);
        let start = consumed.load(Ordering::Relaxed);
        let mut archive = self.lock();
        let mut entry = archive
            .by_index(info.archive_index)
            .map_err(|e| map_zip_error(e, &format!("cannot open zip entry {path}")))?;
        let mut out = Vec::with_capacity(info.uncompressed_size.min(limit) as usize);
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        let mut produced: u64 = 0;
        loop {
            let n = entry.read(&mut buf).map_err(map_io_error)?;
            if n == 0 {
                break;
            }
            produced += n as u64;
            // Bytes the decompressor pulled for this entry. The declared size stands in when the
            // reader saw no traffic (an archive buffered wholesale by the zip crate).
            let streamed = consumed.load(Ordering::Relaxed) - start;
            let compressed = if streamed > 0 {
                streamed
            } else {
                info.compressed_size
            };
            enforce(self.limits, produced, compressed, limit, &path)?;
            out.extend_from_slice(&buf[..n]);
        }
        Ok(out)
    }

    fn lock(&self) -> MutexGuard<'_, ZipArchive<CountingReader<R>>> {
        self.archive.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn limit_for(&self, path: &str) -> u64 {
        let is_media = path.rsplit_once('.').is_some_and(|(_, extension)| {
            MEDIA_EXTENSIONS
                .iter()
                .any(|media| media.eq_ignore_ascii_case(extension))
        });
        if is_media {
            self.limits.max_media_entry_bytes
        } else {
            self.limits.max_text_entry_bytes
        }
    }
}

impl SafeZipArchive<BufReader<File>> {
    /// Opens an archive from disk. The file is only ever opened read-only.
    pub fn open_path(path: &Path, limits: Limits) -> Result<Self, InklineError> {
        let file = File::open(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => InklineError::FileNotFound(path.display().to_string()),
            _ => InklineError::Io(error),
        })?;
        Self::new(BufReader::new(file), limits)
    }
}

/// The zip-bomb verdict comes first because it is the more precise one; then the size cap.
fn enforce(
    limits: Limits,
    produced: u64,
    compressed: u64,
    limit: u64,
    path: &str,
) -> Result<(), InklineError> {
    if produced > limits.bomb_threshold_bytes
        && produced > limits.bomb_ratio.saturating_mul(compressed)
    {
        return Err(InklineError::ZipBombSuspected(path.to_owned()));
    }
    if produced > limit {
        return Err(InklineError::ResourceTooLarge(format!(
            "{path} decompresses to more than {limit} bytes"
        )));
    }
    Ok(())
}

/// Brings an archive-internal path into the form entries are indexed under: backslashes
/// (Windows-built archives) become `/`, and empty and `.` segments are dropped, so
/// `./a//b.xhtml` and `a/b.xhtml` are one entry. A path that escapes the archive is refused.
/// Nothing is percent-decoded and no `#` is split off: this is a path, not a URL.
fn canonicalize(name: &str) -> Result<String, InklineError> {
    let unified = name.replace('\\', "/");
    if let Some(reason) = entry_name_violation(&unified) {
        return Err(InklineError::PathTraversal(format!("{name} ({reason})")));
    }
    Ok(unified
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect::<Vec<_>>()
        .join("/"))
}

/// Why an entry name must not be addressed at all. `name` already uses `/` separators.
fn entry_name_violation(name: &str) -> Option<&'static str> {
    if name.contains('\0') {
        return Some("NUL byte");
    }
    if name.starts_with('/') {
        return Some("absolute path");
    }
    let bytes = name.as_bytes();
    if bytes.first().is_some_and(|b| b.is_ascii_alphabetic()) && bytes.get(1) == Some(&b':') {
        return Some("drive-letter path");
    }
    if name.split('/').any(|segment| segment == "..") {
        return Some("parent-directory segment");
    }
    None
}

fn map_zip_error(error: ZipError, what: &str) -> InklineError {
    let invalid = |detail: &str| InklineError::InvalidEpub(format!("{what}: {detail}"));
    match error {
        ZipError::Io(inner) => map_io_error(inner),
        ZipError::InvalidPassword => InklineError::DrmProtected,
        ZipError::InvalidArchive(detail) => invalid(&detail),
        ZipError::UnsupportedArchive(detail) => invalid(detail),
        ZipError::FileNotFound => invalid("entry not found"),
        other => invalid(&other.to_string()),
    }
}

/// Unwraps the `ZipError` that the zip crate hides inside `io::Error`s raised while reading.
fn map_io_error(error: io::Error) -> InklineError {
    match error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ZipError>())
    {
        Some(ZipError::InvalidPassword) => InklineError::DrmProtected,
        Some(ZipError::InvalidArchive(detail)) => InklineError::InvalidEpub(detail.to_string()),
        Some(ZipError::UnsupportedArchive(detail)) => {
            InklineError::InvalidEpub((*detail).to_owned())
        }
        _ => InklineError::Io(error),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::io::Cursor;

    use zip::CompressionMethod;

    use super::*;
    use crate::testutil::EpubBuilder;

    const KIB: usize = 1024;

    fn small_limits() -> Limits {
        Limits {
            max_text_entry_bytes: 64 * 1024,
            max_media_entry_bytes: 128 * 1024,
            max_entries: 8,
            bomb_threshold_bytes: 16 * 1024,
            bomb_ratio: 100,
        }
    }

    /// Incompressible pseudo-random bytes, so size caps can be tested without tripping the
    /// zip-bomb heuristic (a xorshift64 stream, no external RNG dependency).
    fn noisy(len: usize) -> Vec<u8> {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn reads_entries_exactly_then_case_insensitively() -> Result<(), Box<dyn std::error::Error>> {
        let bytes = EpubBuilder::default()
            .entry("OEBPS/Images/a.png", vec![1, 2, 3])
            .entry_as("OEBPS/Big.JPG", vec![4, 5], CompressionMethod::Deflated)
            .build();
        let zip = SafeZipArchive::new(Cursor::new(bytes), Limits::default())?;
        assert_eq!(zip.entry_count(), 2);
        assert!(zip.contains("OEBPS/Images/a.png"));
        assert_eq!(zip.read("OEBPS/Images/a.png")?, vec![1, 2, 3]);
        assert_eq!(zip.read("OEBPS/images/A.PNG")?, vec![1, 2, 3]);
        assert_eq!(zip.read("oebps/big.jpg")?, vec![4, 5]);
        assert!(matches!(
            zip.read("OEBPS/missing.png"),
            Err(InklineError::InvalidEpub(_))
        ));
        // Lookups go through the same traversal guard as every other path.
        assert!(matches!(
            zip.read("../../etc/passwd"),
            Err(InklineError::PathTraversal(_))
        ));
        Ok(())
    }

    #[test]
    fn blocks_archives_with_too_many_entries() {
        let mut builder = EpubBuilder::default();
        for i in 0..9 {
            builder = builder.entry(&format!("e{i}"), vec![0u8; 1]);
        }
        let result = SafeZipArchive::new(Cursor::new(builder.build()), small_limits());
        assert!(
            matches!(result, Err(InklineError::ArchiveLimitExceeded(_))),
            "9 entries must exceed the limit of 8"
        );
    }

    #[test]
    fn blocks_entries_over_the_size_cap_at_the_exact_boundary()
    -> Result<(), Box<dyn std::error::Error>> {
        let bytes = EpubBuilder::default()
            .entry_as("exact.xhtml", noisy(64 * KIB), CompressionMethod::Deflated)
            .entry_as(
                "over.xhtml",
                noisy(64 * KIB + 1),
                CompressionMethod::Deflated,
            )
            // Unknown extension → text cap (64 KiB).
            .entry_as("media.bin", noisy(96 * KIB), CompressionMethod::Deflated)
            // Image extension → media cap (128 KiB).
            .entry_as("image.png", noisy(96 * KIB), CompressionMethod::Deflated)
            .build();
        let zip = SafeZipArchive::new(Cursor::new(bytes), small_limits())?;
        assert_eq!(zip.read("exact.xhtml")?.len(), 64 * KIB);
        assert!(matches!(
            zip.read("over.xhtml"),
            Err(InklineError::ResourceTooLarge(_))
        ));
        assert!(matches!(
            zip.read("media.bin"),
            Err(InklineError::ResourceTooLarge(_))
        ));
        assert_eq!(zip.read("image.png")?.len(), 96 * KIB);
        Ok(())
    }

    #[test]
    fn aborts_suspiciously_compressible_entries_as_zip_bombs()
    -> Result<(), Box<dyn std::error::Error>> {
        // ~20 KiB of deflate that expands to 20 MiB of zeros: an expansion ratio near 1000:1.
        let bytes = EpubBuilder::default()
            .entry_as(
                "OEBPS/chapter.xhtml",
                vec![0u8; 20 << 20],
                CompressionMethod::Deflated,
            )
            .build();
        assert!(bytes.len() < 64 * KIB, "fixture must really be a bomb");
        let zip = SafeZipArchive::new(Cursor::new(bytes), Limits::default())?;
        match zip.read("OEBPS/chapter.xhtml") {
            Err(InklineError::ZipBombSuspected(entry)) => assert_eq!(entry, "OEBPS/chapter.xhtml"),
            Err(other) => return Err(format!("expected ZipBombSuspected, got {other}").into()),
            Ok(data) => {
                return Err(format!("expected ZipBombSuspected, got {} bytes", data.len()).into());
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_entries_whose_names_escape_the_archive() -> Result<(), Box<dyn std::error::Error>> {
        for name in [
            "../../etc/passwd",
            "..\\secret.txt",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
            "a/../../b",
        ] {
            let bytes = EpubBuilder::default().entry(name, b"x").build();
            let result = SafeZipArchive::new(Cursor::new(bytes), Limits::default());
            assert!(
                matches!(result, Err(InklineError::PathTraversal(_))),
                "{name:?} must be rejected when the archive is opened"
            );
        }
        assert_eq!(entry_name_violation("a\0b"), Some("NUL byte"));
        // Backslashes and `./` are normalized away rather than rejected.
        let bytes = EpubBuilder::default()
            .entry("./OEBPS\\Text\\a.xhtml", b"x")
            .build();
        let zip = SafeZipArchive::new(Cursor::new(bytes), Limits::default())?;
        assert_eq!(zip.read("OEBPS/Text/a.xhtml")?, b"x");
        Ok(())
    }

    #[test]
    fn refuses_to_read_password_protected_entries() -> Result<(), Box<dyn std::error::Error>> {
        let mut bytes = EpubBuilder::default()
            .entry("OEBPS/chapter.xhtml", b"secret")
            .build();
        // Set the "encrypted" general-purpose flag in the local file header (flags at offset 6)
        // and in the central directory header (flags at offset 8); the payload stays plaintext.
        for (signature, flags_at) in [([0x50, 0x4b, 0x03, 0x04], 6), ([0x50, 0x4b, 0x01, 0x02], 8)]
        {
            let offset = bytes
                .windows(4)
                .position(|window| window == signature)
                .unwrap();
            bytes[offset + flags_at] |= 0x01;
        }
        let zip = SafeZipArchive::new(Cursor::new(bytes), Limits::default())?;
        assert!(matches!(
            zip.read("OEBPS/chapter.xhtml"),
            Err(InklineError::DrmProtected)
        ));
        Ok(())
    }

    /// Review M1-07: an entry name is a path, not a URL — `#` and `%` are never interpreted.
    #[test]
    fn entry_names_are_addressed_verbatim() -> Result<(), Box<dyn std::error::Error>> {
        let bytes = EpubBuilder::default()
            .entry("OEBPS/text/ch#1.xhtml", b"hash")
            .entry("OEBPS/text/100%.xhtml", b"percent")
            .entry("OEBPS/text/lit%2Feral.xhtml", b"encoded")
            .build();
        let zip = SafeZipArchive::new(Cursor::new(bytes), Limits::default())?;
        assert_eq!(zip.read("OEBPS/text/ch#1.xhtml")?, b"hash");
        assert_eq!(zip.read("OEBPS/text/100%.xhtml")?, b"percent");
        assert_eq!(zip.read("OEBPS/text/lit%2Feral.xhtml")?, b"encoded");
        assert_eq!(zip.read("oebps\\text\\CH#1.XHTML")?, b"hash");
        // The encoded forms name other entries, which do not exist.
        for absent in [
            "OEBPS/text/ch%231.xhtml",
            "OEBPS/text/100%25.xhtml",
            "OEBPS/text/lit/eral.xhtml",
        ] {
            assert!(
                matches!(zip.read(absent), Err(InklineError::InvalidEpub(_))),
                "{absent}"
            );
        }
        Ok(())
    }
}
