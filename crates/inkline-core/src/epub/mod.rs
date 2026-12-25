//! EPUB parsing (docs/02 §1.3): OCF container → OPF package → table of contents.

mod opf;
mod toc;
mod xml;

#[cfg(test)]
mod tests;

pub use opf::{BookMetadata, EpubBook, EpubVersion, ManifestItem, SpineItem, TocEntry};

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use crate::error::InklineError;
use crate::limits::Limits;
use crate::path::normalize_epub_path;
use crate::zip_guard::SafeZipArchive;

const CONTAINER_PATH: &str = "META-INF/container.xml";
const ENCRYPTION_PATH: &str = "META-INF/encryption.xml";
const OEBPS_PACKAGE_MEDIA_TYPE: &str = "application/oebps-package+xml";

/// Font obfuscation algorithms (IDPF and Adobe): the only encryption a readable EPUB carries.
/// <https://www.w3.org/publishing/epub/epub_specs.html#obfuscation>
const FONT_OBFUSCATION_ALGORITHMS: &[&str] = &[
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

/// An opened EPUB: the guarded archive plus the parsed package.
pub struct EpubArchive<R = BufReader<File>> {
    zip: SafeZipArchive<R>,
    package: EpubBook,
}

impl EpubArchive<BufReader<File>> {
    /// Opens an EPUB from disk with the default limits. The file is only ever read.
    pub fn open(path: &Path) -> Result<Self, InklineError> {
        Self::open_with_limits(path, Limits::default())
    }

    /// Opens an EPUB from disk. The title falls back to the file name when the package has none.
    pub fn open_with_limits(path: &Path, limits: Limits) -> Result<Self, InklineError> {
        let fallback_title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .unwrap_or("Untitled")
            .to_owned();
        let zip = SafeZipArchive::open_path(path, limits)?;
        let package = parse_package(&zip, &fallback_title)?;
        Ok(Self { zip, package })
    }
}

impl<R: Read + Seek> EpubArchive<R> {
    /// Parses an EPUB from a seekable reader, with the default limits.
    pub fn from_reader(reader: R, fallback_title: &str) -> Result<Self, InklineError> {
        Self::from_reader_with_limits(reader, fallback_title, Limits::default())
    }

    /// Parses an EPUB from a seekable reader.
    pub fn from_reader_with_limits(
        reader: R,
        fallback_title: &str,
        limits: Limits,
    ) -> Result<Self, InklineError> {
        let zip = SafeZipArchive::new(reader, limits)?;
        let package = parse_package(&zip, fallback_title)?;
        Ok(Self { zip, package })
    }

    /// The parsed package: metadata, manifest, spine and table of contents.
    pub fn package(&self) -> &EpubBook {
        &self.package
    }

    /// Raw bytes of one archive entry, after the size and zip-bomb checks.
    ///
    /// `path` is an archive-internal path, the way [`ManifestItem::href`] holds it — not a URL.
    /// Percent-encoding and `#fragment` are not interpreted here; resolve a URL once with
    /// [`normalize_epub_path`] before calling.
    pub fn read_entry(&self, path: &str) -> Result<Vec<u8>, InklineError> {
        self.zip.read(path)
    }

    /// Raw bytes of the spine item at `index`.
    pub fn read_spine_item(&self, index: usize) -> Result<Vec<u8>, InklineError> {
        let item = self
            .package
            .spine
            .get(index)
            .ok_or(InklineError::ChapterOutOfBounds {
                index,
                total: self.package.spine.len(),
            })?;
        self.zip.read(&item.href)
    }

    /// The cover image, when the book declares one that can be read.
    pub fn read_cover(&self) -> Option<Vec<u8>> {
        self.zip.read(self.package.cover_href.as_deref()?).ok()
    }
}

fn parse_package<R: Read + Seek>(
    zip: &SafeZipArchive<R>,
    fallback_title: &str,
) -> Result<EpubBook, InklineError> {
    let opf_path = locate_opf(zip)?;
    check_drm(zip)?;
    let bytes = zip.read(&opf_path)?;
    let parsed = opf::parse(&opf_path, &bytes, fallback_title)?;
    let toc = toc::build(zip, &parsed)?;
    let mut spine = parsed.spine;
    for entry in &toc {
        let mut pending = vec![entry];
        while let Some(entry) = pending.pop() {
            pending.extend(entry.children.iter().rev());
            // The first entry of the table of contents that points at an item names it.
            if let Some(item) = entry.spine_index.and_then(|index| spine.get_mut(index))
                && item.title.is_none()
                && !entry.label.is_empty()
            {
                item.title = Some(entry.label.clone());
            }
        }
    }
    Ok(EpubBook {
        version: parsed.version,
        opf_path,
        metadata: parsed.metadata,
        manifest: parsed.manifest,
        spine,
        toc,
        cover_href: parsed.cover_href,
        warnings: parsed.warnings,
    })
}

/// `META-INF/container.xml` names the OPF package. A rootfile with the package media type (or
/// none at all) is preferred over one with some other media type.
fn locate_opf<R: Read + Seek>(zip: &SafeZipArchive<R>) -> Result<String, InklineError> {
    let has_container = zip
        .entry_names()
        .any(|name| name.eq_ignore_ascii_case(CONTAINER_PATH));
    if !has_container {
        return Err(InklineError::InvalidEpub(
            "missing META-INF/container.xml".to_owned(),
        ));
    }
    let bytes = zip.read(CONTAINER_PATH)?;
    let text = xml::decode(&bytes, CONTAINER_PATH)?;
    let doc = xml::parse(&text, CONTAINER_PATH)?;
    let mut first = None;
    let mut preferred = None;
    for rootfile in doc
        .descendants()
        .filter(|node| node.is_element() && xml::local(*node) == "rootfile")
    {
        let Some(full_path) = xml::attr(rootfile, "full-path") else {
            continue;
        };
        let path = normalize_epub_path("", full_path.trim())?.path;
        let is_package = xml::attr(rootfile, "media-type")
            .is_none_or(|media_type| media_type.eq_ignore_ascii_case(OEBPS_PACKAGE_MEDIA_TYPE));
        if first.is_none() {
            first = Some(path.clone());
        }
        if is_package && preferred.is_none() {
            preferred = Some(path);
        }
    }
    preferred
        .or(first)
        .ok_or_else(|| InklineError::InvalidEpub("container.xml names no rootfile".to_owned()))
}

/// A book is DRM-protected when `META-INF/encryption.xml` lists an encryption that is not font
/// obfuscation. An encryption file that is present but unreadable counts as DRM: when in doubt,
/// the book is not opened.
fn check_drm<R: Read + Seek>(zip: &SafeZipArchive<R>) -> Result<(), InklineError> {
    let has_encryption = zip
        .entry_names()
        .any(|name| name.eq_ignore_ascii_case(ENCRYPTION_PATH));
    if !has_encryption {
        return Ok(());
    }
    let Ok(bytes) = zip.read(ENCRYPTION_PATH) else {
        return Err(InklineError::DrmProtected);
    };
    if encryption_is_only_font_obfuscation(&bytes) {
        Ok(())
    } else {
        Err(InklineError::DrmProtected)
    }
}

fn encryption_is_only_font_obfuscation(bytes: &[u8]) -> bool {
    let Ok(text) = xml::decode(bytes, ENCRYPTION_PATH) else {
        return false;
    };
    let Ok(doc) = xml::parse(&text, ENCRYPTION_PATH) else {
        return false;
    };
    doc.descendants()
        .filter(|node| node.is_element() && xml::local(*node) == "EncryptedData")
        .all(|data| {
            data.children()
                .find(|method| method.is_element() && xml::local(*method) == "EncryptionMethod")
                .and_then(|method| xml::attr(method, "Algorithm"))
                .is_some_and(|algorithm| {
                    FONT_OBFUSCATION_ALGORITHMS
                        .iter()
                        .any(|known| algorithm.eq_ignore_ascii_case(known))
                })
        })
}
