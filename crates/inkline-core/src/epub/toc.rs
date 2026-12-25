//! TOC resolution with the three-level fallback: EPUB 3 `nav` → EPUB 2 NCX → flat spine.
//!
//! Each level is only used when the previous one is missing or empty. A level that cannot be
//! read (malformed, too large, ...) degrades to the next one — except for path traversal,
//! which fails the whole package.

use std::io::{Read, Seek};

use ego_tree::NodeRef;
use roxmltree::Node as XmlNode;
use scraper::Node;

use super::opf::{ManifestItem, Opf, TocEntry};
use super::xml;
use crate::error::InklineError;
use crate::path::{normalize_epub_path, parent_dir};
use crate::sanitize::{find_element, parse_html, policy};
use crate::text::{chapter_title, collapse_ws};
use crate::zip_guard::SafeZipArchive;

/// TOC nesting deeper than this is flattened, which bounds recursion on hostile inputs.
const MAX_TOC_DEPTH: usize = 64;
const NCX_MEDIA_TYPE: &str = "application/x-dtbncx+xml";

pub(crate) fn build<R: Read + Seek>(
    zip: &SafeZipArchive<R>,
    opf: &Opf,
) -> Result<Vec<TocEntry>, InklineError> {
    let mut ids = 0usize;
    let mut entries = fallback_unless_traversal(nav_entries(zip, opf, &mut ids))?;
    if entries.is_empty()
        && let Some(ncx) = find_ncx(opf)
    {
        let parsed = zip
            .read(&ncx.href)
            .and_then(|bytes| parse_ncx(&bytes, parent_dir(&ncx.href), &mut ids));
        entries = fallback_unless_traversal(parsed)?;
    }
    if entries.is_empty() {
        entries = flat_from_spine(zip, opf);
    }
    for entry in &mut entries {
        assign_spine(entry, &opf.spine);
    }
    Ok(entries)
}

/// Resolves each entry's `spine_index` from its own href. Recursion is bounded by the depth
/// limit of the TOC parsers.
fn assign_spine(entry: &mut TocEntry, spine: &[super::opf::SpineItem]) {
    // Entries made from the spine already know their exact position, which matters when one
    // document is listed twice.
    if entry.spine_index.is_none() {
        entry.spine_index = spine_index_of(spine, &entry.href);
    }
    for child in &mut entry.children {
        assign_spine(child, spine);
    }
}

fn spine_index_of(spine: &[super::opf::SpineItem], href: &str) -> Option<usize> {
    if href.is_empty() {
        return None;
    }
    spine
        .iter()
        .find(|item| item.href == href)
        .map(|item| item.index)
}

/// An unreadable TOC level yields an empty TOC (so the next level is tried); a traversal
/// attempt in a structural document is propagated.
fn fallback_unless_traversal(
    result: Result<Vec<TocEntry>, InklineError>,
) -> Result<Vec<TocEntry>, InklineError> {
    match result {
        Err(error @ InklineError::PathTraversal(_)) => Err(error),
        other => Ok(other.unwrap_or_default()),
    }
}

fn nav_entries<R: Read + Seek>(
    zip: &SafeZipArchive<R>,
    opf: &Opf,
    ids: &mut usize,
) -> Result<Vec<TocEntry>, InklineError> {
    let Some(nav) = find_property(opf, "nav") else {
        return Ok(Vec::new());
    };
    let bytes = zip.read(&nav.href)?;
    let dom = parse_html(&bytes, "nav document")?;
    let base_dir = parent_dir(&nav.href);
    let root = dom.tree.root();
    let is_nav_toc = |el: &scraper::node::Element| {
        is_html(el) && el.name() == "nav" && has_token(el, "epub:type", "toc")
    };
    let nav = find_element(root, is_nav_toc)
        .or_else(|| find_element(root, |el| is_html(el) && el.name() == "nav"));
    let Some(list) = nav.and_then(|nav| find_element(nav, |el| is_html(el) && el.name() == "ol"))
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    parse_nav_list(list, base_dir, 0, ids, &mut out)?;
    Ok(out)
}

fn parse_nav_list(
    list: NodeRef<'_, Node>,
    base_dir: &str,
    depth: usize,
    ids: &mut usize,
    out: &mut Vec<TocEntry>,
) -> Result<(), InklineError> {
    if depth > MAX_TOC_DEPTH {
        return Ok(());
    }
    for item in list.children().filter(|node| has_name(node.value(), "li")) {
        let link = item.children().find(|node| has_name(node.value(), "a"));
        let heading = item.children().find(|node| has_name(node.value(), "span"));
        let label_source = link.or(heading);
        let label = label_source
            .map(|node| collapse_ws(&text_of(node)))
            .unwrap_or_default();
        let (href, fragment) = resolve_href(
            base_dir,
            link.and_then(|node| node.value().as_element())
                .and_then(|el| el.attr("href")),
        )?;
        let mut children = Vec::new();
        if let Some(nested) = item.children().find(|node| has_name(node.value(), "ol")) {
            parse_nav_list(nested, base_dir, depth + 1, ids, &mut children)?;
        }
        if label.is_empty() && href.is_empty() && children.is_empty() {
            continue;
        }
        *ids += 1;
        out.push(TocEntry {
            id: format!("toc-{ids}"),
            label,
            href,
            fragment,
            spine_index: None,
            children,
        });
    }
    Ok(())
}

fn parse_ncx(bytes: &[u8], base_dir: &str, ids: &mut usize) -> Result<Vec<TocEntry>, InklineError> {
    let text = xml::decode(bytes, "toc.ncx")?;
    let doc = xml::parse(&text, "toc.ncx")?;
    let Some(map) = doc
        .descendants()
        .find(|node| node.is_element() && xml::local(*node) == "navMap")
    else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for point in map.children().filter(|node| is_named(node, "navPoint")) {
        parse_nav_point(point, base_dir, 0, ids, &mut out)?;
    }
    Ok(out)
}

fn parse_nav_point(
    point: XmlNode<'_, '_>,
    base_dir: &str,
    depth: usize,
    ids: &mut usize,
    out: &mut Vec<TocEntry>,
) -> Result<(), InklineError> {
    if depth > MAX_TOC_DEPTH {
        return Ok(());
    }
    let label = point
        .children()
        .find(|node| is_named(node, "navLabel"))
        .and_then(|label| label.children().find(|node| is_named(node, "text")))
        .map(|text| collapse_ws(&xml::descendant_text(text)))
        .unwrap_or_default();
    let src = point
        .children()
        .find(|node| is_named(node, "content"))
        .and_then(|content| xml::attr(content, "src"));
    let (href, fragment) = resolve_href(base_dir, src)?;
    let mut children = Vec::new();
    for child in point.children().filter(|node| is_named(node, "navPoint")) {
        parse_nav_point(child, base_dir, depth + 1, ids, &mut children)?;
    }
    if label.is_empty() && href.is_empty() && children.is_empty() {
        return Ok(());
    }
    *ids += 1;
    out.push(TocEntry {
        id: format!("toc-{ids}"),
        label,
        href,
        fragment,
        spine_index: None,
        children,
    });
    Ok(())
}

/// Level 3: a flat TOC made from the spine.
fn flat_from_spine<R: Read + Seek>(zip: &SafeZipArchive<R>, opf: &Opf) -> Vec<TocEntry> {
    opf.spine
        .iter()
        .enumerate()
        .map(|(position, item)| {
            let media_type =
                find_id(opf, &item.idref).map_or("", |entry| entry.media_type.as_str());
            let title = is_html_document(media_type)
                .then(|| zip.read(&item.href).ok())
                .flatten()
                .and_then(|bytes| chapter_title(&bytes).ok().flatten());
            TocEntry {
                id: format!("toc-{}", position + 1),
                label: title.unwrap_or_else(|| format!("Chapter {}", position + 1)),
                href: item.href.clone(),
                fragment: None,
                spine_index: Some(item.index),
                children: Vec::new(),
            }
        })
        .collect()
}

fn find_property<'a>(opf: &'a Opf, property: &str) -> Option<&'a ManifestItem> {
    opf.manifest
        .iter()
        .find(|item| item.properties.iter().any(|p| p == property))
}

fn find_id<'a>(opf: &'a Opf, id: &str) -> Option<&'a ManifestItem> {
    opf.manifest.iter().find(|item| item.id == id)
}

fn find_ncx(opf: &Opf) -> Option<&ManifestItem> {
    opf.toc_idref
        .as_deref()
        .and_then(|id| find_id(opf, id))
        .or_else(|| {
            opf.manifest
                .iter()
                .find(|item| item.media_type.eq_ignore_ascii_case(NCX_MEDIA_TYPE))
        })
}

fn is_html_document(media_type: &str) -> bool {
    media_type.eq_ignore_ascii_case("application/xhtml+xml")
        || media_type.eq_ignore_ascii_case("text/html")
}

/// Normalizes a TOC href. Traversal is propagated; other unusable hrefs (absolute URLs) keep
/// the entry as a plain label without a link.
fn resolve_href(
    base_dir: &str,
    href: Option<&str>,
) -> Result<(String, Option<String>), InklineError> {
    let Some(href) = href.map(str::trim).filter(|href| !href.is_empty()) else {
        return Ok((String::new(), None));
    };
    match normalize_epub_path(base_dir, href) {
        Ok(normalized) => Ok((normalized.path, normalized.fragment)),
        Err(error @ InklineError::PathTraversal(_)) => Err(error),
        Err(_) => Ok((String::new(), None)),
    }
}

fn is_html(el: &scraper::node::Element) -> bool {
    policy::namespace(&el.name.ns) == Some(policy::Ns::Html)
}

fn has_name(node: &Node, name: &str) -> bool {
    node.as_element()
        .is_some_and(|el| is_html(el) && el.name() == name)
}

fn is_named(node: &XmlNode<'_, '_>, name: &str) -> bool {
    node.is_element() && xml::local(*node) == name
}

fn has_token(el: &scraper::node::Element, attribute: &str, token: &str) -> bool {
    el.attr(attribute).is_some_and(|value| {
        value
            .split_ascii_whitespace()
            .any(|t| t.eq_ignore_ascii_case(token))
    })
}

/// Concatenates every text node below `node` (used for labels, so it is collapsed afterwards).
fn text_of(node: NodeRef<'_, Node>) -> String {
    let mut out = String::new();
    for node in node.descendants() {
        if let Node::Text(text) = node.value() {
            out.push_str(&text.text);
        }
    }
    out
}
