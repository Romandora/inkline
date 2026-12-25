//! Safety limits for untrusted input (docs/02 §1.1).

const MIB: u64 = 1024 * 1024;

/// Hard caps applied while reading an archive. Production code uses [`Limits::DEFAULT`];
/// tests override individual fields to exercise the guards with small inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Maximum decompressed size of a text-like entry (XHTML, XML, CSS, SVG, ...).
    pub max_text_entry_bytes: u64,
    /// Maximum decompressed size of a media entry (images, fonts, audio, video).
    pub max_media_entry_bytes: u64,
    /// Maximum number of entries in one archive.
    pub max_entries: usize,
    /// Decompressed size above which the expansion ratio starts to matter.
    pub bomb_threshold_bytes: u64,
    /// Expansion ratio (decompressed ÷ compressed) that marks an entry as a zip bomb.
    pub bomb_ratio: u64,
}

impl Limits {
    /// The production limits from docs/02 §1.1.
    pub const DEFAULT: Limits = Limits {
        max_text_entry_bytes: 16 * MIB,
        max_media_entry_bytes: 64 * MIB,
        max_entries: 20_000,
        bomb_threshold_bytes: 16 * MIB,
        bomb_ratio: 100,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
