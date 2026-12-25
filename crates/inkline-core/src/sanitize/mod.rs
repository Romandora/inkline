//! Whitelist sanitizer for untrusted XHTML / SVG / CSS, plus theme and nonce-bridge injection
//! (docs/02 §2).
//!
//! Pipeline: parse with an HTML5 tree builder → rebuild the tree through the allow-list in
//! [`policy`] into a fresh arena → serialize with a strict writer. The text extractor walks the
//! sanitized arena, so what gets indexed is exactly what the WebView renders.
//!
//! The tree walk and the serializer are iterative, so deeply nested input cannot overflow the
//! stack. The HTML tree builder scans its stack of open elements for many start tags, so its
//! running time grows with tags × depth: input that exhausts the budgets of [`parse_html`] is
//! abandoned while it is being parsed, and a document nested deeper than [`MAX_NESTING_DEPTH`]
//! is refused once it is parsed. Nothing is copied verbatim from the source: element names come
//! from the allow-list, text and attribute values are escaped, URL-bearing attributes go through
//! [`url`], and CSS is re-serialized from tokens by [`css`] — which is what defeats mutation-XSS
//! payloads that smuggle `</style>` or `"><img onerror=...>` through attribute values and strings.

mod css;
pub(crate) mod policy;
mod theme;
mod url;

pub use theme::{FontPreset, ReaderTheme, ThemeMode};

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::{Cell, Ref};
use std::rc::Rc;

use ego_tree::{NodeId, NodeRef};
use html5ever::tendril::StrTendril;
use html5ever::tendril::stream::TendrilSink;
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::{Attribute, QualName};
use scraper::Node;
use scraper::html::HtmlTreeSink;
use scraper::node::Element;

use crate::error::InklineError;
use crate::limits::Limits;
use crate::path::contains_ignore_ascii_case;
use policy::{Action, Ns};

/// Id of the style element that carries the reader theme.
const THEME_STYLE_ID: &str = "inkline-theme";

/// A node of a sanitized document.
pub(crate) enum SanNode {
    Element(SanElement),
    Text(String),
}

/// An element of a sanitized document. Children are indices into the document's node list.
pub(crate) struct SanElement {
    ns: Ns,
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<usize>,
}

impl SanElement {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn is(&self, ns: Ns, name: &str) -> bool {
        self.ns == ns && self.name == name
    }

    /// Whether the element's content is never shown to the reader as text.
    pub(crate) fn is_no_text(&self) -> bool {
        policy::is_no_text(self.ns, &self.name)
    }

    /// Elements whose text is not escaped on output. Their content is either produced here
    /// (stylesheets) or validated to be unable to close the element (the bridge script).
    fn is_raw_text(&self) -> bool {
        self.ns == Ns::Html && matches!(self.name.as_str(), "style" | "script")
    }
}

/// A parsed and sanitized document.
///
/// Only [`sanitize_xhtml`] and [`sanitize_svg`] create one, so the theme and bridge injectors
/// can only ever run on a tree that has already been through the allow-list.
pub struct SanitizedDocument {
    nodes: Vec<SanNode>,
    root: usize,
    is_svg: bool,
}

/// Sanitizes an untrusted XHTML (or tag-soup HTML) document.
///
/// The input is parsed the way a browser parses `text/html`, which is also how the WebView will
/// parse the output, so the sanitized tree is the tree the reader ends up seeing.
pub fn sanitize_xhtml(html: &[u8]) -> Result<SanitizedDocument, InklineError> {
    build(html, false)
}

/// Sanitizes a standalone SVG image.
pub fn sanitize_svg(svg: &[u8]) -> Result<SanitizedDocument, InklineError> {
    build(svg, true)
}

/// Sanitizes a stylesheet (a `<link rel="stylesheet">` target inside the book).
pub fn sanitize_css(css: &[u8]) -> Result<String, InklineError> {
    check_size(css, "stylesheet")?;
    Ok(css::sanitize_css(&String::from_utf8_lossy(css)))
}

fn check_size(bytes: &[u8], what: &str) -> Result<(), InklineError> {
    let limit = Limits::default().max_text_entry_bytes;
    if bytes.len() as u64 > limit {
        return Err(InklineError::ResourceTooLarge(format!(
            "{what} is {} bytes, the text entry limit is {limit}",
            bytes.len()
        )));
    }
    Ok(())
}

/// Documents whose deepest element sits below this level are refused. Real chapters stay
/// below 30.
const MAX_NESTING_DEPTH: usize = 256;

/// Upper bound on the work the tree builder may spend on one document, counted in visits to
/// its stack of open elements. That is the only part of HTML parsing which is not linear in
/// the input: the scope checks of many start tags walk the stack, so time grows with
/// tags × depth. A chapter of 300 KiB needs about a million.
const PARSE_WORK_BUDGET: usize = 100_000_000;

/// Upper bound on the nodes one document may create, which caps the memory its DOM takes.
const MAX_PARSE_NODES: usize = 500_000;

/// Input reaches the parser in pieces of this size so that the budgets can be checked while a
/// hostile document is still being parsed. The work inside one piece is bounded by its tags
/// times the depth reached so far, which is at most [`MAX_PARSE_NODES`].
const PARSE_CHUNK_BYTES: usize = 256;

/// The single entry point for the HTML parser. Oversized input is refused up front, input
/// that exhausts a parse budget is abandoned, and a document nested deeper than
/// [`MAX_NESTING_DEPTH`] is refused once it is parsed.
pub(crate) fn parse_html(bytes: &[u8], what: &str) -> Result<scraper::Html, InklineError> {
    parse_html_within(
        bytes,
        what,
        ParseBudgets {
            work: PARSE_WORK_BUDGET,
            nodes: MAX_PARSE_NODES,
        },
    )
}

struct ParseBudgets {
    work: usize,
    nodes: usize,
}

fn parse_html_within(
    bytes: &[u8],
    what: &str,
    budgets: ParseBudgets,
) -> Result<scraper::Html, InklineError> {
    check_size(bytes, what)?;
    let text = String::from_utf8_lossy(bytes);
    let meter = Rc::new(ParseMeter::default());
    let sink = MeteredSink {
        inner: HtmlTreeSink::new(scraper::Html::new_document()),
        meter: Rc::clone(&meter),
    };
    let mut parser = html5ever::parse_document(sink, Default::default());
    let mut start = 0;
    while start < text.len() {
        let end = chunk_end(&text, start);
        parser.process(text[start..end].into());
        start = end;
        if meter.work.get() > budgets.work {
            return Err(InklineError::InvalidEpub(format!(
                "{what} exceeds the HTML parsing work budget"
            )));
        }
        if meter.nodes.get() > budgets.nodes {
            return Err(InklineError::InvalidEpub(format!(
                "{what} contains more than {} elements",
                budgets.nodes
            )));
        }
    }
    let dom = parser.finish();
    if max_depth(&dom) > MAX_NESTING_DEPTH {
        return Err(InklineError::InvalidEpub(format!(
            "{what} is nested deeper than {MAX_NESTING_DEPTH} elements"
        )));
    }
    Ok(dom)
}

/// End of the next input piece: up to [`PARSE_CHUNK_BYTES`] long, cut at a character boundary.
fn chunk_end(text: &str, start: usize) -> usize {
    let mut end = (start + PARSE_CHUNK_BYTES).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// Number of elements on the deepest path from the document root.
fn max_depth(dom: &scraper::Html) -> usize {
    // Each queued node carries the number of elements above it.
    let mut stack = vec![(dom.tree.root(), 0usize)];
    let mut max = 0;
    while let Some((node, above)) = stack.pop() {
        let below = above + usize::from(node.value().as_element().is_some());
        max = max.max(below);
        stack.extend(node.children().map(|child| (child, below)));
    }
    max
}

/// Work counters of one parse, shared between the tree sink and the parse loop.
#[derive(Default)]
struct ParseMeter {
    /// Visits the tree builder paid to its stack of open elements.
    work: Cell<usize>,
    /// Nodes created so far.
    nodes: Cell<usize>,
}

/// scraper's tree sink behind a [`ParseMeter`]. Every step with which html5ever walks its
/// stack of open elements goes through `elem_name` or `same_node`, so counting those two
/// calls measures exactly the work that grows faster than the input.
struct MeteredSink {
    inner: HtmlTreeSink,
    meter: Rc<ParseMeter>,
}

impl TreeSink for MeteredSink {
    type Output = scraper::Html;
    type Handle = NodeId;
    type ElemName<'a> = Ref<'a, QualName>;

    fn finish(self) -> scraper::Html {
        self.inner.finish()
    }

    fn parse_error(&self, msg: Cow<'static, str>) {
        self.inner.parse_error(msg)
    }

    fn get_document(&self) -> NodeId {
        self.inner.get_document()
    }

    fn elem_name<'a>(&'a self, target: &'a NodeId) -> Ref<'a, QualName> {
        self.meter.work.set(self.meter.work.get() + 1);
        self.inner.elem_name(target)
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> NodeId {
        self.meter.nodes.set(self.meter.nodes.get() + 1);
        self.inner.create_element(name, attrs, flags)
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.meter.nodes.set(self.meter.nodes.get() + 1);
        self.inner.create_comment(text)
    }

    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        self.meter.nodes.set(self.meter.nodes.get() + 1);
        self.inner.create_pi(target, data)
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        self.inner.append(parent, child)
    }

    fn append_based_on_parent_node(
        &self,
        element: &NodeId,
        prev_element: &NodeId,
        child: NodeOrText<NodeId>,
    ) {
        self.inner
            .append_based_on_parent_node(element, prev_element, child)
    }

    fn append_doctype_to_document(
        &self,
        name: StrTendril,
        public_id: StrTendril,
        system_id: StrTendril,
    ) {
        self.inner
            .append_doctype_to_document(name, public_id, system_id)
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        self.inner.get_template_contents(target)
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool {
        self.meter.work.set(self.meter.work.get() + 1);
        self.inner.same_node(x, y)
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.inner.set_quirks_mode(mode)
    }

    fn append_before_sibling(&self, sibling: &NodeId, new_node: NodeOrText<NodeId>) {
        self.inner.append_before_sibling(sibling, new_node)
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        self.inner.add_attrs_if_missing(target, attrs)
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.inner.remove_from_parent(target)
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        self.inner.reparent_children(node, new_parent)
    }

    fn mark_script_already_started(&self, node: &NodeId) {
        self.inner.mark_script_already_started(node)
    }
}

fn build(bytes: &[u8], is_svg: bool) -> Result<SanitizedDocument, InklineError> {
    let dom = parse_html(
        bytes,
        if is_svg {
            "SVG image"
        } else {
            "XHTML document"
        },
    )?;
    let source = dom.tree.root();
    let root_source = if is_svg {
        find_element(source, |el| el.name() == "svg" && is_svg_element(el)).ok_or_else(|| {
            InklineError::InvalidEpub("SVG image has no <svg> root element".to_owned())
        })?
    } else {
        find_element(source, |el| el.name() == "html" && is_html(el)).ok_or_else(|| {
            InklineError::InvalidEpub("XHTML document has no <html> root element".to_owned())
        })?
    };
    let root = convert_element(root_source).ok_or_else(|| {
        InklineError::InvalidEpub("document root element did not survive sanitization".to_owned())
    })?;
    let mut doc = SanitizedDocument {
        nodes: vec![SanNode::Element(root)],
        root: 0,
        is_svg,
    };
    let mut stack: Vec<(NodeRef<'_, Node>, usize)> = Vec::new();
    push_children(&mut stack, root_source, 0);
    while let Some((node, parent)) = stack.pop() {
        match node.value() {
            Node::Element(_) => match action_of(node, is_svg) {
                Action::Drop => {}
                Action::Unwrap => push_children(&mut stack, node, parent),
                Action::Keep => {
                    if let Some(converted) = convert_element(node) {
                        let is_style = converted.name == "style";
                        let created = doc.push(SanNode::Element(converted), parent);
                        if is_style {
                            // Style elements carry one text node: the stylesheet, sanitized.
                            let stylesheet = css::sanitize_css(&text_below(node));
                            if !stylesheet.is_empty() {
                                doc.push(SanNode::Text(stylesheet), created);
                            }
                        } else {
                            push_children(&mut stack, node, created);
                        }
                    }
                }
            },
            Node::Text(text) => {
                doc.push(SanNode::Text(text.text.to_string()), parent);
            }
            // Comments, doctypes and processing instructions are not carried over.
            _ => {}
        }
    }
    Ok(doc)
}

fn action_of(node: NodeRef<'_, Node>, is_svg: bool) -> Action {
    node.value().as_element().map_or(Action::Drop, |el| {
        let action = policy::action_for(policy::namespace(&el.name.ns), el.name());
        // A standalone SVG image is written as XML, which an HTML element would break — void
        // elements have no end tag. Their children and text are kept in place instead.
        match action {
            Action::Drop => action,
            _ if is_svg && is_html(el) => Action::Unwrap,
            _ => action,
        }
    })
}

/// Builds the sanitized counterpart of one element: `None` when the element is removed
/// although its vocabulary would allow it (a `<meta>` without a name, a `<link>` whose
/// stylesheet reference was rejected).
fn convert_element(node: NodeRef<'_, Node>) -> Option<SanElement> {
    let el = node.value().as_element()?;
    if !policy::element_is_allowed(el) {
        return None;
    }
    let ns = policy::namespace(&el.name.ns).unwrap_or(Ns::Html);
    let attrs = policy::sanitize_attrs(ns, el.name(), el);
    if el.name() == "link" && !attrs.iter().any(|(name, _)| name == "href") {
        return None;
    }
    Some(SanElement {
        ns,
        name: el.name().to_owned(),
        attrs,
        children: Vec::new(),
    })
}

/// Concatenates every text node at and below `node`.
fn text_below(node: NodeRef<'_, Node>) -> String {
    let mut out = String::new();
    for node in node.descendants() {
        if let Node::Text(text) = node.value() {
            out.push_str(&text.text);
        }
    }
    out
}

/// Queues the children of `node` so that they are visited in document order.
fn push_children<'a>(
    stack: &mut Vec<(NodeRef<'a, Node>, usize)>,
    node: NodeRef<'a, Node>,
    parent: usize,
) {
    let children: Vec<NodeRef<'a, Node>> = node.children().collect();
    stack.extend(children.into_iter().rev().map(|child| (child, parent)));
}

pub(crate) fn is_html(el: &Element) -> bool {
    policy::namespace(&el.name.ns) == Some(Ns::Html)
}

fn is_svg_element(el: &Element) -> bool {
    policy::namespace(&el.name.ns) == Some(Ns::Svg)
}

/// First element at or below `start` that satisfies `pred` (depth-first, document order).
pub(crate) fn find_element<'a>(
    start: NodeRef<'a, Node>,
    pred: impl Fn(&Element) -> bool,
) -> Option<NodeRef<'a, Node>> {
    start.descendants().find_map(|node| {
        let el = node.value().as_element()?;
        pred(el).then_some(node)
    })
}

impl SanitizedDocument {
    pub(crate) fn root(&self) -> usize {
        self.root
    }

    /// The `<body>` element, when the document has one.
    pub(crate) fn body(&self) -> Option<usize> {
        self.find_child(self.root, |el| el.is(Ns::Html, "body"))
    }

    pub(crate) fn element(&self, idx: usize) -> Option<&SanElement> {
        match self.nodes.get(idx)? {
            SanNode::Element(el) => Some(el),
            SanNode::Text(_) => None,
        }
    }

    pub(crate) fn text(&self, idx: usize) -> Option<&str> {
        match self.nodes.get(idx)? {
            SanNode::Text(text) => Some(text),
            SanNode::Element(_) => None,
        }
    }

    /// Children of an element, in document order (empty for text nodes).
    pub(crate) fn children(&self, idx: usize) -> &[usize] {
        self.element(idx).map_or(&[], |el| el.children.as_slice())
    }

    pub(crate) fn find_child(
        &self,
        parent: usize,
        pred: impl Fn(&SanElement) -> bool,
    ) -> Option<usize> {
        self.children(parent)
            .iter()
            .copied()
            .find(|&idx| self.element(idx).is_some_and(&pred))
    }

    /// Nodes at and below `from`, in document order.
    pub(crate) fn descendants(&self, from: usize) -> impl Iterator<Item = usize> + '_ {
        let mut stack = vec![from];
        std::iter::from_fn(move || {
            let idx = stack.pop()?;
            if let Some(el) = self.element(idx) {
                stack.extend(el.children.iter().rev().copied());
            }
            Some(idx)
        })
    }

    pub(crate) fn find_in(&self, from: usize, pred: impl Fn(&SanElement) -> bool) -> Option<usize> {
        self.descendants(from)
            .find(|&idx| self.element(idx).is_some_and(&pred))
    }

    /// Concatenation of every text node at or below `from`, exactly as stored — except inside
    /// the elements a reader never sees as text ([`SanElement::is_no_text`]).
    pub(crate) fn raw_text(&self, from: usize) -> String {
        let mut out = String::new();
        let mut stack = vec![from];
        while let Some(idx) = stack.pop() {
            if let Some(el) = self.element(idx) {
                if idx != from && el.is_no_text() {
                    continue;
                }
                stack.extend(el.children.iter().rev().copied());
            } else if let Some(text) = self.text(idx) {
                out.push_str(text);
            }
        }
        out
    }

    fn push(&mut self, node: SanNode, parent: usize) -> usize {
        let idx = self.nodes.len();
        self.nodes.push(node);
        if let Some(children) = self.children_mut(parent) {
            children.push(idx);
        }
        idx
    }

    fn children_mut(&mut self, idx: usize) -> Option<&mut Vec<usize>> {
        match self.nodes.get_mut(idx)? {
            SanNode::Element(el) => Some(&mut el.children),
            SanNode::Text(_) => None,
        }
    }

    /// Serialized HTML for the WebView.
    pub fn to_html(&self) -> String {
        let mut out = String::from("<!DOCTYPE html>");
        self.write_tree(&[], &mut out);
        out
    }

    /// Serialized XML of a standalone SVG image: it parses with any XML 1.0 parser.
    pub fn to_svg_xml(&self) -> String {
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        self.write_tree(&[("xmlns", "http://www.w3.org/2000/svg")], &mut out);
        // XML 1.0 has no way to write most C0 controls or the noncharacters at the end of a
        // plane, not even as character references. The HTML parser keeps them, so they go.
        out.retain(|c| {
            matches!(
                c,
                '\t' | '\n' | '\r'
                    | '\u{20}'..='\u{D7FF}'
                    | '\u{E000}'..='\u{FFFD}'
                    | '\u{10000}'..='\u{10FFFF}'
            )
        });
        out
    }

    fn write_tree(&self, root_attrs: &[(&str, &str)], out: &mut String) {
        enum Op {
            Open(usize, bool),
            Close(usize),
        }
        let mut ops = vec![Op::Open(self.root, false)];
        while let Some(op) = ops.pop() {
            match op {
                Op::Close(idx) => {
                    if let Some(el) = self.element(idx) {
                        out.push_str("</");
                        out.push_str(&el.name);
                        out.push('>');
                    }
                }
                Op::Open(idx, raw) => match self.nodes.get(idx) {
                    Some(SanNode::Text(text)) if raw => out.push_str(text),
                    Some(SanNode::Text(text)) => escape(text, out),
                    Some(SanNode::Element(el)) => {
                        // Only the root carries the extra declarations of the output format.
                        let extra: &[(&str, &str)] =
                            if idx == self.root { root_attrs } else { &[] };
                        write_start_tag(el, extra, out);
                        if policy::is_void(el.ns, &el.name) {
                            continue;
                        }
                        let first = el.children.first().and_then(|&first| self.text(first));
                        // A newline right after <pre> would be dropped when the output is parsed again.
                        if el.is(Ns::Html, "pre")
                            && first.is_some_and(|text| text.starts_with('\n'))
                        {
                            out.push('\n');
                        }
                        ops.push(Op::Close(idx));
                        let raw = el.is_raw_text();
                        for &child in el.children.iter().rev() {
                            ops.push(Op::Open(child, raw));
                        }
                    }
                    None => {}
                },
            }
        }
    }

    /// Appends `<style id="{id}">` with the given CSS to `<head>`.
    pub fn inject_style(&mut self, id: &str, css: &str) -> Result<(), InklineError> {
        self.require_html()?;
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(InklineError::InvalidArgument(format!(
                "style element id must be 1..=128 of [A-Za-z0-9_-], got {id:?}"
            )));
        }
        // Style text is serialized raw, so it must not be able to close the element.
        if contains_ignore_ascii_case(css, "</style") {
            return Err(InklineError::InvalidArgument(
                "style text must not contain </style".to_owned(),
            ));
        }
        let head = self.ensure_root_child("head");
        let style = self.append_element(head, "style", vec![("id".to_owned(), id.to_owned())]);
        self.append_text(style, css.to_owned());
        Ok(())
    }

    /// Appends the reader bridge as `<script nonce="{nonce}">` to the end of `<body>`.
    ///
    /// The nonce comes from the host's Content-Security-Policy; the sanitizer strips `nonce`
    /// from every element of the book, so the bridge is the only script that can run.
    pub fn inject_script(&mut self, nonce: &str, source: &str) -> Result<(), InklineError> {
        self.require_html()?;
        let nonce_is_well_formed = (16..=128).contains(&nonce.len())
            && nonce.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'=' | b'-')
            });
        if !nonce_is_well_formed {
            return Err(InklineError::InvalidArgument(
                "script nonce must be 16..=128 characters of base64".to_owned(),
            ));
        }
        // `<!--` and `<script` switch the HTML tokenizer into its escaped script states, in
        // which `</script>` no longer closes the element; refuse them along with `</script`.
        for forbidden in ["</script", "<script", "<!--"] {
            if contains_ignore_ascii_case(source, forbidden) {
                return Err(InklineError::InvalidArgument(format!(
                    "bridge script must not contain {forbidden:?}"
                )));
            }
        }
        let body = self.ensure_root_child("body");
        let script =
            self.append_element(body, "script", vec![("nonce".to_owned(), nonce.to_owned())]);
        self.append_text(script, source.to_owned());
        Ok(())
    }

    /// Applies a reader theme (docs/02 §2.3): one style element, never a change to the book.
    pub fn apply_theme(&mut self, theme: &ReaderTheme) -> Result<(), InklineError> {
        self.inject_style(THEME_STYLE_ID, &theme.to_css()?)
    }

    fn require_html(&self) -> Result<(), InklineError> {
        if self.is_svg {
            return Err(InklineError::InvalidArgument(
                "theme and bridge injection apply to XHTML documents only".to_owned(),
            ));
        }
        Ok(())
    }

    /// The child of the root element called `name`, created empty when the document lacks one
    /// (a `<frameset>` document, for example, has no `<body>`).
    fn ensure_root_child(&mut self, name: &str) -> usize {
        if let Some(existing) = self.find_child(self.root, |el| el.is(Ns::Html, name)) {
            return existing;
        }
        self.append_element(self.root, name, Vec::new())
    }

    fn append_element(&mut self, parent: usize, name: &str, attrs: Vec<(String, String)>) -> usize {
        let element = SanElement {
            ns: Ns::Html,
            name: name.to_owned(),
            attrs,
            children: Vec::new(),
        };
        self.push(SanNode::Element(element), parent)
    }

    fn append_text(&mut self, parent: usize, text: String) {
        self.push(SanNode::Text(text), parent);
    }
}

fn write_start_tag(el: &SanElement, root_attrs: &[(&str, &str)], out: &mut String) {
    out.push('<');
    out.push_str(&el.name);
    let mut write = |name: &str, value: &str| {
        out.push(' ');
        out.push_str(policy::attr_display_name(el.ns, name));
        out.push_str("=\"");
        escape(value, out);
        out.push('"');
    };
    for (name, value) in root_attrs {
        write(name, value);
    }
    for (name, value) in &el.attrs {
        write(name, value);
    }
    out.push('>');
}

/// Escapes text for both element content and double-quoted attribute values. `>` and `"` are
/// escaped too: nothing in the output may look like markup to any parser, lenient or strict.
fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}
