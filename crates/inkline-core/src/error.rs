//! The single error type shared by every Inkline layer (frozen contract, docs/03 §1.1).

/// Structured error returned by all library code instead of panicking.
#[derive(Debug, thiserror::Error)]
pub enum InklineError {
    /// The EPUB file does not exist on disk.
    #[error("file not found: {0}")]
    FileNotFound(String),
    /// The book is not registered in the local library.
    #[error("book not found in library: {0}")]
    BookNotFound(String),
    /// A book-id prefix matched more than one book.
    #[error("ambiguous book id prefix '{prefix}': matched {count} books")]
    AmbiguousBookId {
        /// The prefix that was given.
        prefix: String,
        /// How many books it matched.
        count: usize,
    },
    /// The archive is not a usable EPUB (missing container/OPF, malformed XML, ...).
    #[error("invalid epub archive: {0}")]
    InvalidEpub(String),
    /// The book carries DRM that Inkline does not circumvent.
    #[error("drm-protected epub is not supported")]
    DrmProtected,
    /// A path tried to climb out of the archive or is otherwise unsafe.
    #[error("path traversal blocked: {0}")]
    PathTraversal(String),
    /// An entry or document exceeds the decompressed-size cap.
    #[error("resource exceeds safety limit: {0}")]
    ResourceTooLarge(String),
    /// The archive has more entries than allowed.
    #[error("archive limit exceeded: {0}")]
    ArchiveLimitExceeded(String),
    /// An entry expands far beyond what its compressed size justifies.
    #[error("suspected zip bomb in entry: {0}")]
    ZipBombSuspected(String),
    /// The requested spine index does not exist.
    #[error("chapter index out of bounds: {index} (total {total})")]
    ChapterOutOfBounds {
        /// The index that was requested.
        index: usize,
        /// The number of spine items the book actually has.
        total: usize,
    },
    /// A caller-supplied value is malformed or out of range.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// The local SQLite store failed.
    #[error("storage error: {0}")]
    Storage(String),
    /// An I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
