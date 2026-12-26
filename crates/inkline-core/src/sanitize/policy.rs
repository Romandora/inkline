//! The single allow-list that decides what survives sanitization (docs/02 §2.1).
//!
//! Sanitizing is allow-list based: an element, attribute or URL scheme that is not explicitly
//! listed here is removed. The text extractor walks the *sanitized* tree, so these rules also
//! define which text is indexable.

use std::collections::HashSet;

use scraper::node::Element;

use super::css;
use super::url::{self, UrlDecision, UrlPolicy};

pub(crate) const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// Markup vocabulary of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ns {
    Html,
    Svg,
}

/// What sanitization does with a source element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// Keep the element, with filtered attributes.
    Keep,
    /// Drop the element but keep its children in place.
    Unwrap,
    /// Drop the element together with its whole subtree.
    Drop,
}

/// Elements removed with their content: docs/02 §2.1 plus other containers whose content a
/// browser never renders (fallbacks for unsupported features, form controls, templates).
const HTML_DROP: &[&str] = &[
    "script", "noscript", "iframe", "frame", "frameset", "object", "embed", "applet", "base",
    "form", "input", "button", "textarea", "select", "template", "canvas", "noembed", "noframes",
    "datalist", "optgroup", "option", "keygen", "basefont", "bgsound", "isindex",
];

/// Elements that are kept. Every other HTML element (unknown custom tags, `font`, `marquee`,
/// MathML, ...) is unwrapped so its text survives.
const HTML_KEEP: &[&str] = &[
    "html",
    "head",
    "body",
    "title",
    "style",
    "link",
    "meta",
    "article",
    "section",
    "nav",
    "aside",
    "header",
    "footer",
    "main",
    "address",
    "hgroup",
    "figure",
    "figcaption",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "p",
    "div",
    "blockquote",
    "pre",
    "hr",
    "br",
    "wbr",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "details",
    "summary",
    "a",
    "em",
    "strong",
    "b",
    "i",
    "u",
    "s",
    "small",
    "span",
    "sub",
    "sup",
    "code",
    "kbd",
    "samp",
    "var",
    "cite",
    "q",
    "abbr",
    "dfn",
    "mark",
    "ins",
    "del",
    "bdi",
    "bdo",
    "ruby",
    "rb",
    "rp",
    "rt",
    "rtc",
    "data",
    "time",
    "img",
    "audio",
    "video",
    "source",
    "track",
    "table",
    "caption",
    "colgroup",
    "col",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "svg",
];

/// Elements without end tag.
pub(crate) const HTML_VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements that start a new line in the extracted text.
const HTML_BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "br",
    "caption",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

/// Attributes allowed on every kept HTML element. These are presentational only (no URLs, no script).
const HTML_LEGACY_ATTRS: &[&str] = &[
    "align", "valign", "width", "height", "border", "bgcolor", "hspace", "vspace", "nowrap",
    "clear",
];

/// Safe SVG drawing elements (docs/02 §2.1) plus `style`, which holds the same sanitized CSS.
/// `a` is unwrapped (its shapes are kept); every other SVG element — `script`, `foreignObject`,
/// `animate`, `set`, gradients, filters, ... — is dropped with its content.
const SVG_KEEP: &[&str] = &[
    "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text",
    "tspan", "image", "defs", "use", "title", "desc", "style",
];

/// Geometry and layout attributes of SVG elements.
const SVG_STRUCTURE_ATTRS: &[&str] = &[
    "viewbox",
    "preserveaspectratio",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "width",
    "height",
    "d",
    "points",
    "transform",
    "transform-origin",
    "pathlength",
    "dx",
    "dy",
    "rotate",
    "textlength",
    "lengthadjust",
    "xml:space",
    "offset",
];

/// SVG presentation attributes. Their values are parsed as CSS by the browser, so they go
/// through [`svg_value_is_safe`].
const SVG_PRESENTATION_ATTRS: &[&str] = &[
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "opacity",
    "color",
    "display",
    "visibility",
    "clip-path",
    "clip-rule",
    "mask",
    "filter",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "text-anchor",
    "dominant-baseline",
    "alignment-baseline",
    "baseline-shift",
    "letter-spacing",
    "word-spacing",
    "text-decoration",
    "text-rendering",
    "shape-rendering",
    "image-rendering",
    "paint-order",
    "vector-effect",
    "overflow",
    "pointer-events",
    "stop-color",
    "stop-opacity",
    "unicode-bidi",
    "direction",
    "writing-mode",
];

/// The HTML parser lower-cases attribute names; XML (standalone SVG) is case-sensitive, so the
/// camelCase spelling is restored on output.
const SVG_CAMEL_CASE_ATTRS: &[(&str, &str)] = &[
    ("viewbox", "viewBox"),
    ("preserveaspectratio", "preserveAspectRatio"),
    ("textlength", "textLength"),
    ("lengthadjust", "lengthAdjust"),
    ("pathlength", "pathLength"),
];

pub(crate) fn namespace(ns: &str) -> Option<Ns> {
    match ns {
        HTML_NAMESPACE => Some(Ns::Html),
        SVG_NAMESPACE => Some(Ns::Svg),
        _ => None,
    }
}

pub(crate) fn action_for(ns: Option<Ns>, name: &str) -> Action {
    match ns {
        Some(Ns::Html) if HTML_DROP.contains(&name) => Action::Drop,
        Some(Ns::Html) if HTML_KEEP.contains(&name) => Action::Keep,
        Some(Ns::Html) => Action::Unwrap,
        Some(Ns::Svg) if SVG_KEEP.contains(&name) => Action::Keep,
        Some(Ns::Svg) if name == "a" => Action::Unwrap,
        Some(Ns::Svg) => Action::Drop,
        // MathML and anything else is flattened to its text.
        None => Action::Unwrap,
    }
}

/// `meta` is only kept as a harmless name/content pair or a charset declaration, `link` only
/// as a stylesheet reference.
pub(crate) fn element_is_allowed(el: &Element) -> bool {
    match el.name() {
        "meta" => {
            el.attr("http-equiv").is_none()
                && (el.attr("name").is_some() || el.attr("charset").is_some())
        }
        "link" => has_token(el, "rel", "stylesheet"),
        _ => true,
    }
}

pub(crate) fn has_token(el: &Element, attribute: &str, token: &str) -> bool {
    el.attr(attribute).is_some_and(|value| {
        value
            .split_ascii_whitespace()
            .any(|t| t.eq_ignore_ascii_case(token))
    })
}

/// Attribute the sanitizer sets on external links, so the reader bridge can handle their clicks.
pub(crate) const EXTERNAL_LINK_ATTR: &str = "data-inkline-external";

/// Filters the attributes of a kept element, in source order.
pub(crate) fn sanitize_attrs(ns: Ns, element: &str, el: &Element) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    // Output names already written. A set, not a scan: an element may carry as many
    // attributes as the size limit allows.
    let mut seen: HashSet<String> = HashSet::new();
    for (qual_name, value) in &el.attrs {
        let name: &str = &qual_name.local;
        let value: &str = value;
        // The external-link marker is reserved: only the sanitizer may set it.
        if name == EXTERNAL_LINK_ATTR || is_forbidden(name) {
            continue;
        }
        let Some(kept) = filter_attr(ns, element, name, value) else {
            continue;
        };
        if !seen.insert(kept.name.clone()) {
            continue;
        }
        let is_external_link = ns == Ns::Html && element == "a" && kept.is_external;
        out.push((kept.name, kept.value));
        if is_external_link {
            out.push((EXTERNAL_LINK_ATTR.to_owned(), "true".to_owned()));
        }
    }
    out
}

struct Kept {
    name: String,
    value: String,
    is_external: bool,
}

impl Kept {
    fn plain(name: &str, value: String) -> Self {
        Self {
            name: name.to_owned(),
            value,
            is_external: false,
        }
    }
}

fn filter_attr(ns: Ns, element: &str, name: &str, raw: &str) -> Option<Kept> {
    if let Some(policy) = url_policy_for(ns, element, name) {
        return match url::check(raw, policy) {
            UrlDecision::Remove => None,
            UrlDecision::Keep => Some(Kept::plain(name, raw.to_owned())),
            UrlDecision::KeepExternal => Some(Kept {
                name: name.to_owned(),
                value: raw.to_owned(),
                is_external: true,
            }),
        };
    }
    let plain = || Some(Kept::plain(name, raw.to_owned()));
    match ns {
        Ns::Html => match name {
            "style" => Some(Kept::plain(name, css::sanitize_css(raw))),
            "class" | "id" | "title" | "lang" | "xml:lang" | "dir" | "role" | "epub:type" => {
                plain()
            }
            _ if HTML_LEGACY_ATTRS.contains(&name) => plain(),
            _ if is_data_or_aria(name) => plain(),
            _ => html_element_attr(element, name).then(|| Kept::plain(name, raw.to_owned())),
        },
        Ns::Svg => {
            // The parser restores camelCase SVG attribute names; the lists are lower-case.
            let lowered = name.to_ascii_lowercase();
            let display = svg_attr_name(&lowered);
            let keep = || Some(Kept::plain(display, raw.to_owned()));
            match lowered.as_str() {
                "style" => Some(Kept::plain(display, css::sanitize_css(raw))),
                "class" | "id" | "title" | "lang" | "role" => keep(),
                _ if is_data_or_aria(&lowered) => keep(),
                _ if SVG_STRUCTURE_ATTRS.contains(&lowered.as_str()) => keep(),
                _ if SVG_PRESENTATION_ATTRS.contains(&lowered.as_str()) => {
                    svg_value_is_safe(raw).then(|| Kept::plain(display, raw.to_owned()))
                }
                _ => None,
            }
        }
    }
}

/// Which URL policy applies to a URL-bearing attribute, if any. `xlink:href` arrives with its
/// namespace stripped to the local name `href`, and is written back as `href` (SVG 2).
fn url_policy_for(ns: Ns, element: &str, attr: &str) -> Option<UrlPolicy> {
    match (ns, attr, element) {
        (Ns::Html, "href", "a") => Some(UrlPolicy::Link),
        (_, "href", "image") => Some(UrlPolicy::Image),
        (_, "href", _) => Some(UrlPolicy::Resource),
        (Ns::Html, "src", "img") => Some(UrlPolicy::Image),
        (Ns::Html, "src" | "poster" | "cite", _) => Some(UrlPolicy::Resource),
        _ => None,
    }
}

fn html_element_attr(element: &str, name: &str) -> bool {
    match element {
        "a" => matches!(name, "rel" | "name"),
        "img" => name == "alt",
        "ol" => matches!(name, "start" | "reversed" | "type"),
        "li" => matches!(name, "value" | "type"),
        "table" => matches!(
            name,
            "summary" | "frame" | "rules" | "cellpadding" | "cellspacing"
        ),
        "td" | "th" => matches!(name, "colspan" | "rowspan" | "headers" | "scope" | "abbr"),
        "col" | "colgroup" => name == "span",
        "audio" | "video" => matches!(
            name,
            "controls" | "loop" | "muted" | "preload" | "playsinline"
        ),
        "source" => matches!(name, "type" | "media"),
        "track" => matches!(name, "kind" | "srclang" | "label" | "default"),
        "details" => name == "open",
        "time" => name == "datetime",
        "meta" => matches!(name, "name" | "content" | "charset"),
        "link" => matches!(name, "rel" | "type" | "media"),
        "style" => matches!(name, "type" | "media"),
        _ => false,
    }
}

/// Belt and braces in front of the allow-lists: event handlers and friends never pass.
fn is_forbidden(name: &str) -> bool {
    name.starts_with("on") || matches!(name, "srcdoc" | "formaction" | "nonce" | "is" | "slot")
}

fn is_data_or_aria(name: &str) -> bool {
    let is_prefixed = name.starts_with("data-") || name.starts_with("aria-");
    is_prefixed
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.' | b':')
        })
}

fn svg_attr_name(name: &str) -> &str {
    SVG_CAMEL_CASE_ATTRS
        .iter()
        .find(|(lower, _)| *lower == name)
        .map_or(name, |(_, canonical)| *canonical)
}

/// Presentation attribute values are CSS: only same-document `url(#id)` references are allowed,
/// and a backslash (CSS escape, e.g. `u\72l(`) rejects the value outright.
pub(crate) fn svg_value_is_safe(value: &str) -> bool {
    if value.contains('\\') {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        if !rest[at + 4..].trim_start().starts_with('#') {
            return false;
        }
        rest = &rest[at + 4..];
    }
    !(lower.contains("javascript:")
        || lower.contains("expression(")
        || lower.contains("@import")
        || lower.contains("http:")
        || lower.contains("https:")
        || lower.contains("data:"))
}

pub(crate) fn attr_display_name(ns: Ns, name: &str) -> &str {
    if ns == Ns::Svg {
        svg_attr_name(name)
    } else {
        name
    }
}

pub(crate) fn is_void(ns: Ns, name: &str) -> bool {
    ns == Ns::Html && HTML_VOID.contains(&name)
}

/// Elements that start a new line in the extracted text. SVG `text` is excluded: it is inline
/// in SVG, and the whole `svg` already breaks the line.
pub(crate) fn is_block(name: &str) -> bool {
    HTML_BLOCK.contains(&name) || name == "svg"
}

/// Elements whose content a reader never sees as text: titles and stylesheets in either
/// vocabulary, and the parts of an SVG image that are not rendered (`desc`, `defs`).
pub(crate) fn is_no_text(ns: Ns, name: &str) -> bool {
    matches!(
        (ns, name),
        (_, "title" | "style") | (Ns::Svg, "desc" | "defs")
    )
}
