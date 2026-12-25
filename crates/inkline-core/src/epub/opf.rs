//! OPF package document: metadata, manifest, spine and cover (docs/02 §1.3 step 2).

use roxmltree::Node;
use serde::{Deserialize, Serialize};

use super::xml;
use crate::error::InklineError;
use crate::path::{normalize_epub_path, parent_dir};
use crate::text::collapse_ws;

/// EPUB revision declared by `<package version="...">`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EpubVersion {
    /// EPUB 2.x.
    Epub2,
    /// EPUB 3.x.
    Epub3,
}

/// Dublin Core metadata of the package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookMetadata {
    /// `dc:title`, or the file name (without extension) when the book has none.
    pub title: String,
    /// Every `dc:creator`, in document order.
    pub authors: Vec<String>,
    /// `dc:language`.
    pub language: Option<String>,
    /// `dc:publisher`.
    pub publisher: Option<String>,
    /// `dc:description` with nested markup flattened to text.
    pub description: Option<String>,
    /// The `dc:identifier` named by `unique-identifier`, else the first one.
    pub identifier: Option<String>,
}

/// One `<item>` of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestItem {
    /// The `id` referenced by spine `<itemref idref="...">`.
    pub id: String,
    /// Normalized archive-internal path of the file.
    pub href: String,
    /// Declared media type.
    pub media_type: String,
    /// Whitespace-separated `properties` tokens (`nav`, `cover-image`, ...).
    pub properties: Vec<String>,
}

/// One `<itemref>` of the spine, in reading order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpineItem {
    /// Position in the spine (`0`-based, dense: skipped itemrefs leave no gap).
    pub index: usize,
    /// The manifest `id` this entry points at.
    pub idref: String,
    /// Normalized archive-internal path of the content document.
    pub href: String,
    /// `false` for `linear="no"`: such items are kept but are not part of the linear reading order.
    pub linear: bool,
    /// Human readable title, taken from the TOC or the document itself.
    pub title: Option<String>,
}

/// One node of the table of contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocEntry {
    /// Stable id, unique inside one book (`toc-1`, `toc-2`, ...).
    pub id: String,
    /// Display text.
    pub label: String,
    /// Normalized archive-internal path; empty for headings without a link.
    pub href: String,
    /// Fragment (`#...`) of the link, if any.
    pub fragment: Option<String>,
    /// Spine index of `href`, when it is a spine document.
    pub spine_index: Option<usize>,
    /// Nested entries.
    pub children: Vec<TocEntry>,
}

/// A fully parsed package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpubBook {
    /// EPUB revision.
    pub version: EpubVersion,
    /// Normalized archive-internal path of the OPF.
    pub opf_path: String,
    /// Package metadata.
    pub metadata: BookMetadata,
    /// Manifest items in document order.
    pub manifest: Vec<ManifestItem>,
    /// Spine in reading order.
    pub spine: Vec<SpineItem>,
    /// Table of contents (already resolved through the three-level fallback).
    pub toc: Vec<TocEntry>,
    /// Normalized archive-internal path of the cover image, if the book declares one.
    pub cover_href: Option<String>,
    /// Non-fatal problems found while parsing (dangling `idref`s, ...).
    pub warnings: Vec<String>,
}

impl EpubBook {
    /// Iterates every TOC entry in reading order, parents before their children.
    pub fn toc_entries(&self) -> impl Iterator<Item = &TocEntry> {
        let mut stack: Vec<&TocEntry> = self.toc.iter().rev().collect();
        std::iter::from_fn(move || {
            let entry = stack.pop()?;
            stack.extend(entry.children.iter().rev());
            Some(entry)
        })
    }
}

/// The parsed OPF, before the TOC is resolved.
pub(crate) struct Opf {
    pub version: EpubVersion,
    pub metadata: BookMetadata,
    pub manifest: Vec<ManifestItem>,
    pub spine: Vec<SpineItem>,
    /// Manifest id of the NCX referenced by `<spine toc="...">`.
    pub toc_idref: Option<String>,
    pub cover_href: Option<String>,
    pub warnings: Vec<String>,
}

pub(crate) fn parse(
    opf_path: &str,
    bytes: &[u8],
    fallback_title: &str,
) -> Result<Opf, InklineError> {
    let text = xml::decode(bytes, "OPF")?;
    let doc = xml::parse(&text, "OPF")?;
    let package = doc.root_element();
    if xml::local(package) != "package" {
        return Err(InklineError::InvalidEpub(
            "OPF root element is not <package>".to_owned(),
        ));
    }
    let opf_dir = parent_dir(opf_path);
    let unique_id = xml::attr(package, "unique-identifier");
    let mut opf = Opf {
        version: EpubVersion::Epub2,
        metadata: BookMetadata::default(),
        manifest: Vec::new(),
        spine: Vec::new(),
        toc_idref: None,
        cover_href: None,
        warnings: Vec::new(),
    };
    let mut legacy_cover_id = None;

    let sections = || package.children().filter(|node| node.is_element());
    // The spine references manifest ids, so metadata and manifest are read first.
    for section in sections() {
        match xml::local(section) {
            "metadata" => read_metadata(
                section,
                unique_id,
                fallback_title,
                &mut opf.metadata,
                &mut legacy_cover_id,
            ),
            "manifest" => read_manifest(section, opf_dir, &mut opf.manifest)?,
            _ => {}
        }
    }
    for section in sections() {
        if xml::local(section) == "spine" {
            opf.toc_idref = xml::attr(section, "toc").map(str::to_owned);
            read_spine(section, &opf.manifest, &mut opf.spine, &mut opf.warnings);
        }
    }

    opf.version = match xml::attr(package, "version").map(str::trim) {
        Some(version) if version.starts_with('3') => EpubVersion::Epub3,
        Some(_) => EpubVersion::Epub2,
        None if has_property(&opf.manifest, "nav") => EpubVersion::Epub3,
        None => EpubVersion::Epub2,
    };
    // EPUB 3 `properties="cover-image"` wins; EPUB 2 `<meta name="cover">` is the fallback.
    opf.cover_href = find_property(&opf.manifest, "cover-image")
        .or_else(|| {
            legacy_cover_id
                .as_deref()
                .and_then(|id| find_id(&opf.manifest, id))
        })
        .map(|item| item.href.clone());
    Ok(opf)
}

fn find_property<'a>(manifest: &'a [ManifestItem], property: &str) -> Option<&'a ManifestItem> {
    manifest
        .iter()
        .find(|item| item.properties.iter().any(|p| p == property))
}

fn has_property(manifest: &[ManifestItem], property: &str) -> bool {
    find_property(manifest, property).is_some()
}

fn find_id<'a>(manifest: &'a [ManifestItem], id: &str) -> Option<&'a ManifestItem> {
    manifest.iter().find(|item| item.id == id)
}

fn read_metadata(
    section: Node<'_, '_>,
    unique_id: Option<&str>,
    fallback_title: &str,
    metadata: &mut BookMetadata,
    legacy_cover_id: &mut Option<String>,
) {
    let text_of = |node: Node<'_, '_>| collapse_ws(&xml::descendant_text(node));
    let set_once = |slot: &mut Option<String>, node: Node<'_, '_>| {
        let value = text_of(node);
        if !value.is_empty() && slot.is_none() {
            *slot = Some(value);
        }
    };
    for field in section.children().filter(|node| node.is_element()) {
        match xml::local(field) {
            "title" => {
                if metadata.title.is_empty() {
                    metadata.title = text_of(field);
                }
            }
            "creator" => {
                let author = text_of(field);
                if !author.is_empty() {
                    metadata.authors.push(author);
                }
            }
            "language" => set_once(&mut metadata.language, field),
            "publisher" => set_once(&mut metadata.publisher, field),
            "description" => set_once(&mut metadata.description, field),
            "identifier"
                if metadata.identifier.is_none()
                    || unique_id.is_some_and(|id| xml::attr(field, "id") == Some(id)) =>
            {
                let value = text_of(field);
                if !value.is_empty() {
                    metadata.identifier = Some(value);
                }
            }
            "meta"
                if xml::attr(field, "name")
                    .is_some_and(|name| name.eq_ignore_ascii_case("cover")) =>
            {
                *legacy_cover_id = xml::attr(field, "content").map(str::to_owned);
            }
            _ => {}
        }
    }
    if metadata.title.is_empty() {
        metadata.title = fallback_title.to_owned();
    }
}

fn read_manifest(
    section: Node<'_, '_>,
    opf_dir: &str,
    manifest: &mut Vec<ManifestItem>,
) -> Result<(), InklineError> {
    for item in section.children().filter(|node| node.is_element()) {
        if xml::local(item) != "item" {
            continue;
        }
        let (Some(id), Some(href)) = (
            xml::attr(item, "id").map(str::trim),
            xml::attr(item, "href").map(str::trim),
        ) else {
            continue;
        };
        if id.is_empty() || find_id(manifest, id).is_some() {
            continue;
        }
        // A manifest href that escapes the container fails the whole package.
        let href = normalize_epub_path(opf_dir, href)?.path;
        let properties = xml::attr(item, "properties")
            .unwrap_or_default()
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect();
        manifest.push(ManifestItem {
            id: id.to_owned(),
            href,
            media_type: xml::attr(item, "media-type").unwrap_or_default().to_owned(),
            properties,
        });
    }
    Ok(())
}

fn read_spine(
    section: Node<'_, '_>,
    manifest: &[ManifestItem],
    spine: &mut Vec<SpineItem>,
    warnings: &mut Vec<String>,
) {
    for itemref in section.children().filter(|node| node.is_element()) {
        if xml::local(itemref) != "itemref" {
            continue;
        }
        let idref = xml::attr(itemref, "idref").unwrap_or_default().trim();
        match find_id(manifest, idref) {
            Some(item) => spine.push(SpineItem {
                index: spine.len(),
                idref: idref.to_owned(),
                href: item.href.clone(),
                linear: !xml::attr(itemref, "linear")
                    .is_some_and(|value| value.eq_ignore_ascii_case("no")),
                title: None,
            }),
            None => warnings.push(format!(
                "spine itemref '{idref}' has no manifest item; skipped"
            )),
        }
    }
}
