//! Plain-text and Markdown extraction with Unicode-scalar offsets (docs/02 §3).
//!
//! Text is extracted from the **sanitized** tree, so the offsets computed here address exactly
//! the text nodes the WebView receives. The normalization contract — which the Reader Bridge
//! Script of the desktop app has to reproduce character for character — is:
//!
//! 1. Only text inside `<body>` counts. `<title>` and `<style>` elements, the non-rendered
//!    parts of an SVG image (`desc`, `defs`), and everything sanitization removed (`script`,
//!    forms, ...) contribute nothing.
//! 2. Offsets count Unicode scalar values (`str::chars()`), never UTF-8 bytes or UTF-16 units.
//!    An emoji outside the BMP is one character, and so is every member of a combining sequence.
//! 3. Outside `<pre>`, runs of ASCII whitespace (space, tab, LF, FF, CR) collapse to one space,
//!    and that space is dropped at the start of the text and next to a line break.
//! 4. Block-level elements and `<br>` emit exactly one `\n` when entered and when left;
//!    consecutive line breaks collapse to one.
//! 5. Inside `<pre>` text nodes are appended exactly as the parser stored them.
//! 6. Leading and trailing ASCII whitespace of the finished text is trimmed.
//!
//! Entities have already been decoded by the parser; nothing is re-escaped.

use std::iter::once;

use crate::error::InklineError;
use crate::sanitize::policy::{Ns, is_block};
use crate::sanitize::{SanElement, SanitizedDocument, sanitize_xhtml};

/// Nesting deeper than this is rendered as plain text; it bounds recursion on hostile input.
const MAX_MARKDOWN_DEPTH: usize = 48;

/// A chapter reduced to the text a reader sees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractedChapter {
    /// Title taken from `<title>`, or the first `<h1>`–`<h3>`.
    pub title: Option<String>,
    /// Normalized plain text (see the module documentation for the exact rules).
    pub plain_text: String,
    /// Length of [`ExtractedChapter::plain_text`] in Unicode scalar values.
    pub char_count: usize,
}

/// Extracts the plain text of a chapter. The input is untrusted XHTML and is sanitized first,
/// so only text the reader can actually see is returned.
pub fn extract_chapter_text(xhtml: &[u8]) -> Result<ExtractedChapter, InklineError> {
    let doc = sanitize_xhtml(xhtml)?;
    let plain_text = plain_text_of(&doc);
    Ok(ExtractedChapter {
        title: chapter_title_of(&doc),
        char_count: plain_text.chars().count(),
        plain_text,
    })
}

/// Extracts a lightweight Markdown rendering (headings, emphasis, lists, tables, code) for
/// export and language models. Offsets are not defined on Markdown.
pub fn extract_chapter_markdown(xhtml: &[u8]) -> Result<String, InklineError> {
    let doc = sanitize_xhtml(xhtml)?;
    Ok(match doc.body() {
        Some(body) => md_blocks(&doc, body, 0).join("\n\n"),
        None => String::new(),
    })
}

/// The title of a chapter: `<title>`, else the first `<h1>`, `<h2>` or `<h3>`.
pub fn chapter_title(xhtml: &[u8]) -> Result<Option<String>, InklineError> {
    Ok(chapter_title_of(&sanitize_xhtml(xhtml)?))
}

/// The substring from Unicode-scalar offset `start` to `end` — the unit of
/// [`ExtractedChapter::char_count`] and of every range the selection bridge reports.
pub fn char_range(text: &str, start: usize, end: usize) -> Result<&str, InklineError> {
    let len = text.chars().count();
    if start > end || end > len {
        return Err(InklineError::InvalidArgument(format!(
            "char range [{start}, {end}) is outside a text of {len} chars"
        )));
    }
    Ok(&text[byte_offset(text, start)..byte_offset(text, end)])
}

fn byte_offset(text: &str, chars: usize) -> usize {
    text.char_indices()
        .map(|(byte, _)| byte)
        .nth(chars)
        .unwrap_or(text.len())
}

/// Label with runs of ASCII whitespace collapsed to single spaces, without line breaks.
pub(crate) fn collapse_ws(text: &str) -> String {
    let mut acc = TextAccumulator::default();
    acc.push_collapsed(text);
    acc.out
}

/// Collects text while collapsing whitespace. A space between two words is held back until the
/// next non-space character arrives, so it never lands next to a line break or at either end.
#[derive(Default)]
struct TextAccumulator {
    out: String,
    pending_space: bool,
}

impl TextAccumulator {
    fn push_collapsed(&mut self, text: &str) {
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                self.pending_space = true;
                continue;
            }
            if self.pending_space && !self.out.is_empty() && !self.out.ends_with('\n') {
                self.out.push(' ');
            }
            self.pending_space = false;
            self.out.push(c);
        }
    }

    fn newline(&mut self) {
        self.pending_space = false;
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }
}

enum Event {
    Enter(usize),
    Exit(usize),
    Text(usize),
}

fn plain_text_of(doc: &SanitizedDocument) -> String {
    let mut acc = TextAccumulator::default();
    if let Some(body) = doc.body() {
        let mut stack = vec![Event::Enter(body)];
        // Depth inside `<title>` (contributes no text) and inside `<pre>` (nothing collapsed).
        let mut skip_depth = 0usize;
        let mut pre_depth = 0usize;
        while let Some(event) = stack.pop() {
            match event {
                Event::Enter(idx) => {
                    let Some(el) = doc.element(idx) else { continue };
                    if el.is_no_text() {
                        skip_depth += 1;
                    } else if is_block(el.name()) {
                        acc.newline();
                    }
                    if el.is(Ns::Html, "pre") {
                        pre_depth += 1;
                    }
                    let mut events = vec![Event::Exit(idx)];
                    if skip_depth == 0 {
                        events.extend(doc.children(idx).iter().rev().map(|&child| {
                            if doc.element(child).is_some() {
                                Event::Enter(child)
                            } else {
                                Event::Text(child)
                            }
                        }));
                    }
                    stack.extend(events);
                }
                Event::Exit(idx) => {
                    let Some(el) = doc.element(idx) else { continue };
                    if el.is_no_text() {
                        skip_depth -= 1;
                        continue;
                    }
                    if el.is(Ns::Html, "pre") {
                        pre_depth -= 1;
                    }
                    if is_block(el.name()) {
                        acc.newline();
                    }
                }
                Event::Text(idx) => {
                    if skip_depth > 0 {
                        continue;
                    }
                    let Some(text) = doc.text(idx) else { continue };
                    if pre_depth > 0 {
                        acc.out.push_str(text);
                    } else {
                        acc.push_collapsed(text);
                    }
                }
            }
        }
    }
    while acc.out.ends_with(|c: char| c.is_ascii_whitespace()) {
        acc.out.pop();
    }
    acc.out
}

fn chapter_title_of(doc: &SanitizedDocument) -> Option<String> {
    once("title")
        .chain(["h1", "h2", "h3"])
        .filter_map(|name| doc.find_in(doc.root(), |el| el.is(Ns::Html, name)))
        .map(|idx| collapse_ws(&doc.raw_text(idx)))
        .find(|title| !title.is_empty())
}

/// Renders the children of `container` as blocks: consecutive inline content forms a paragraph.
fn md_blocks(doc: &SanitizedDocument, container: usize, depth: usize) -> Vec<String> {
    if depth > MAX_MARKDOWN_DEPTH {
        return vec![collapse_ws(&doc.raw_text(container))];
    }
    let mut blocks = Vec::new();
    let mut paragraph = TextAccumulator::default();
    for &child in doc.children(container) {
        match doc.element(child) {
            Some(el) if is_block(el.name()) => {
                flush(&mut paragraph, &mut blocks);
                if let Some(block) = md_block(doc, child, el, depth) {
                    blocks.push(block);
                }
            }
            Some(_) => paragraph.push_collapsed(&md_inline(doc, child)),
            None => paragraph.push_collapsed(&escape_markdown(doc.text(child).unwrap_or_default())),
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn flush(paragraph: &mut TextAccumulator, blocks: &mut Vec<String>) {
    if !paragraph.out.is_empty() {
        blocks.push(escape_line_start(std::mem::take(&mut paragraph.out)));
    }
    paragraph.pending_space = false;
}

/// A paragraph is written as one line; keep its first characters from being read back as a
/// heading, a quote, a list marker or a thematic break.
fn escape_line_start(line: String) -> String {
    let bytes = line.as_bytes();
    let is_list_item =
        matches!(bytes.first(), Some(b'-' | b'+' | b'*')) && bytes.get(1) == Some(&b' ');
    let is_thematic_break = line.starts_with("---") || line.starts_with("___");
    if is_list_item || is_thematic_break || line.starts_with('#') || line.starts_with('>') {
        format!("\\{line}")
    } else {
        line
    }
}

/// Renders one block-level element; `None` for elements that only separate blocks.
fn md_block(doc: &SanitizedDocument, idx: usize, el: &SanElement, depth: usize) -> Option<String> {
    match el.name() {
        "br" => None,
        "hr" => Some("---".to_owned()),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let inner = md_inline(doc, idx);
            (!inner.is_empty()).then(|| format!("{} {inner}", "#".repeat(heading_level(el))))
        }
        "pre" => Some(fenced(&doc.raw_text(idx))),
        "blockquote" => {
            let inner = md_blocks(doc, idx, depth + 1).join("\n\n");
            non_empty(
                inner
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
        "ul" => md_list(doc, idx, false, depth),
        "ol" => md_list(doc, idx, true, depth),
        "table" => md_table(doc, idx),
        "svg" => non_empty(collapse_ws(&doc.raw_text(idx))),
        _ => non_empty(md_blocks(doc, idx, depth + 1).join("\n\n")),
    }
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// `1` for `h1` … `6` for `h6`.
fn heading_level(heading: &SanElement) -> usize {
    heading.name().trim_start_matches('h').parse().unwrap_or(1)
}

/// Items are rendered tight (one line each); nested blocks are indented under their item.
fn md_list(doc: &SanitizedDocument, idx: usize, ordered: bool, depth: usize) -> Option<String> {
    let mut items = Vec::new();
    let mut number = 1usize;
    for &child in doc.children(idx) {
        if !doc.element(child).is_some_and(|el| el.name() == "li") {
            continue;
        }
        let marker = if ordered {
            format!("{number}. ")
        } else {
            "- ".to_owned()
        };
        number += 1;
        let mut blocks = md_blocks(doc, child, depth + 1);
        let mut lines = vec![format!(
            "{marker}{}",
            blocks.first().cloned().unwrap_or_default()
        )];
        let indent = " ".repeat(marker.len());
        for block in blocks.drain(..).skip(1) {
            lines.extend(block.split('\n').map(|line| format!("{indent}{line}")));
        }
        items.push(lines.join("\n"));
    }
    (!items.is_empty()).then(|| items.join("\n"))
}

/// The first row is the header row; a leading `<thead>` is how EPUBs declare it.
fn md_table(doc: &SanitizedDocument, idx: usize) -> Option<String> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for row in doc
        .descendants(idx)
        .filter(|&node| doc.element(node).is_some_and(|el| el.name() == "tr"))
    {
        let mut cells = Vec::new();
        for &cell in doc.children(row) {
            if doc
                .element(cell)
                .is_some_and(|el| matches!(el.name(), "td" | "th"))
            {
                cells.push(collapse_ws(&doc.raw_text(cell)).replace('|', "\\|"));
            }
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return None;
    }
    let mut lines = Vec::new();
    for (position, row) in rows.iter().enumerate() {
        let mut cells = row.clone();
        cells.resize(columns, String::new());
        lines.push(format!("| {} |", cells.join(" | ")));
        if position == 0 {
            lines.push(format!("| {} |", vec!["---"; columns].join(" | ")));
        }
    }
    Some(lines.join("\n"))
}

enum Inline {
    /// Already rendered; the children are not visited.
    Literal(String),
    /// Marks placed around the children.
    Wrap(String, String),
    /// No marks; the children are rendered in place.
    Passthrough,
}

fn md_inline_marks(doc: &SanitizedDocument, idx: usize, el: &SanElement) -> Inline {
    match el.name() {
        "img" => Inline::Literal(match el.attr("src") {
            Some(src) => format!(
                "![{}]({})",
                el.attr("alt").map(collapse_ws).unwrap_or_default(),
                md_destination(src)
            ),
            None => el.attr("alt").map(collapse_ws).unwrap_or_default(),
        }),
        "code" | "kbd" | "samp" => Inline::Literal(code_span(&doc.raw_text(idx))),
        "em" | "i" => Inline::Wrap("*".to_owned(), "*".to_owned()),
        "strong" | "b" => Inline::Wrap("**".to_owned(), "**".to_owned()),
        "del" | "s" => Inline::Wrap("~~".to_owned(), "~~".to_owned()),
        "a" => match el.attr("href") {
            Some(href) => Inline::Wrap("[".to_owned(), format!("]({})", md_destination(href))),
            None => Inline::Passthrough,
        },
        _ => Inline::Passthrough,
    }
}

/// Renders the subtree of an inline element. Iterative, like every walk over untrusted trees.
///
/// Each open element collects its own content, and its marks are only written when that content
/// is not empty: the HTML parser leaves empty formatting elements behind (an unterminated `<b>`
/// at the end of a paragraph), and those must not turn into `****`.
fn md_inline(doc: &SanitizedDocument, from: usize) -> String {
    enum Task {
        Visit(usize),
        Close,
    }
    let mut tasks = vec![Task::Visit(from)];
    let mut frames: Vec<(Inline, TextAccumulator)> =
        vec![(Inline::Passthrough, TextAccumulator::default())];
    while let Some(task) = tasks.pop() {
        match task {
            Task::Visit(idx) => {
                if let Some(text) = doc.text(idx) {
                    push_into(&mut frames, &escape_markdown(text));
                    continue;
                }
                let Some(el) = doc.element(idx) else { continue };
                if el.is_no_text() {
                    continue;
                }
                let inline = md_inline_marks(doc, idx, el);
                if let Inline::Literal(text) = &inline {
                    push_into(&mut frames, text);
                    continue;
                }
                tasks.push(Task::Close);
                tasks.extend(
                    doc.children(idx)
                        .iter()
                        .rev()
                        .map(|&child| Task::Visit(child)),
                );
                frames.push((inline, TextAccumulator::default()));
            }
            Task::Close => {
                let Some((inline, acc)) = frames.pop() else {
                    continue;
                };
                let TextAccumulator {
                    out: inner,
                    pending_space,
                } = acc;
                let wraps = matches!(inline, Inline::Wrap(..)) && !inner.is_empty();
                if let (Inline::Wrap(open, close), true) = (&inline, wraps) {
                    push_into(&mut frames, open);
                    push_into(&mut frames, &inner);
                    push_into(&mut frames, close);
                } else {
                    push_into(&mut frames, &inner);
                }
                // Whitespace that separated this element from its neighbours still separates.
                if let Some(parent) = frames.last_mut() {
                    parent.1.pending_space |= pending_space;
                }
            }
        }
    }
    match frames.pop() {
        Some((_, root)) => root.out,
        None => String::new(),
    }
}

fn push_into(frames: &mut [(Inline, TextAccumulator)], text: &str) {
    if let Some(frame) = frames.last_mut() {
        frame.1.push_collapsed(text);
    }
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '~' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Link destination in the `<...>` form, which tolerates the spaces and parentheses of
/// ordinary file names.
fn md_destination(url: &str) -> String {
    format!("<{}>", url.replace('<', "\\<").replace('>', "\\>"))
}

/// Inline code. The fence is one backtick longer than the longest run inside.
fn code_span(code: &str) -> String {
    let code = collapse_ws(code);
    let fence = backtick_fence(&code, 1);
    // Content that touches the fence with a backtick would merge into the fence's own run
    // (` ``a` `` `), so it is padded with a space, as CommonMark does.
    let padded = code.starts_with('`') || code.ends_with('`');
    let inner = if padded { format!(" {code} ") } else { code };
    format!("{fence}{inner}{fence}")
}

/// Fenced code block; `<pre>` content is taken verbatim, markup escaping included.
fn fenced(code: &str) -> String {
    let code = code.trim_end_matches(|c: char| c.is_ascii_whitespace());
    let fence = backtick_fence(code, 3);
    format!("{fence}\n{code}\n{fence}")
}

fn backtick_fence(text: &str, minimum: usize) -> String {
    let longest_run = text
        .split(|c: char| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    "`".repeat(minimum.max(longest_run + 1))
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
