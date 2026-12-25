//! Strict XML helpers for the package-level documents (container, OPF, NCX, encryption).
//!
//! roxmltree never resolves external entities, which makes XXE impossible by construction.
//! Internal `<!ENTITY` declarations are refused before parsing starts so that nested entity
//! bombs ("billion laughs") never get the chance to expand.

use roxmltree::{Document, Node};

use crate::error::InklineError;
use crate::path::contains_ignore_ascii_case;

/// Decodes a document as UTF-8 — a byte-order mark is tolerated, as Windows editors add one —
/// and rejects DTD entity declarations.
pub(crate) fn decode(bytes: &[u8], what: &str) -> Result<String, InklineError> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes)
        .map_err(|_| InklineError::InvalidEpub(format!("{what} is not valid UTF-8")))?;
    if contains_ignore_ascii_case(text, "<!entity") {
        return Err(InklineError::InvalidEpub(format!(
            "{what} contains a DTD entity declaration, which is not supported"
        )));
    }
    Ok(text.to_owned())
}

/// Parses well-formed XML into a borrowed document.
///
/// A `<!DOCTYPE …>` declaration is tolerated — practically every EPUB 2 `toc.ncx` has one — but
/// it is never followed: roxmltree does not load external entities.
pub(crate) fn parse<'a>(text: &'a str, what: &str) -> Result<Document<'a>, InklineError> {
    Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| InklineError::InvalidEpub(format!("{what} is not well-formed XML: {e}")))
}

/// Local name of an element, whatever namespace prefix it was written with.
pub(crate) fn local<'a, 'input>(node: Node<'a, 'input>) -> &'input str {
    node.tag_name().name()
}

/// Attribute value by local name; the attribute name is matched case-insensitively.
pub(crate) fn attr<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name().eq_ignore_ascii_case(name))
        .map(|attribute| attribute.value())
}

/// Concatenates every text node below `node`, in document order.
pub(crate) fn descendant_text<'a, 'input>(node: Node<'a, 'input>) -> String {
    let mut out = String::new();
    for node in node.descendants() {
        // `text()` also answers for elements (with their first text child), so ask for text nodes only.
        if node.is_text()
            && let Some(text) = node.text()
        {
            out.push_str(text);
        }
    }
    out
}
