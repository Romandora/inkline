//! CSS sanitization for `<style>` elements, `style` attributes and standalone `.css` files.
//!
//! The input is tokenized with `cssparser` — so CSS escapes such as `u\72l(` are seen for what
//! they are — and re-serialized from the tokens that pass the rules:
//!
//! * `url(...)`, `url("...")` and `@import "..."` must target a local resource; external and
//!   unsafe `data:` targets are removed, and an `@import` that is not local is dropped whole;
//! * `expression(...)`, comments and the legacy `<!--` / `-->` tokens are removed;
//! * strings that are arguments of `image-set(...)` are treated as URLs;
//! * nothing is nested deeper than [`MAX_BLOCK_DEPTH`], be it blocks, functions or the prelude
//!   of an `@import`;
//! * no serialized token contains a raw `<`, so the result can never close a `<style>` element.
//!
//! Sanitizing its own output yields the same text (the serializer is a fixed point), which
//! keeps re-parsing a sanitized document stable.

use std::fmt::Write as _;

use cssparser::{BasicParseError, CowRcStr, ParseError, Parser, ToCss, Token};

use super::url;

/// Blocks and functions nested deeper than this are emptied; valid stylesheets never get close.
pub(super) const MAX_BLOCK_DEPTH: usize = 64;

/// Result of consuming one nested block.
type Nested = Result<(), ParseError<BasicParseError>>;

pub(crate) fn sanitize_css(input: &str) -> String {
    let mut parser = Parser::new(input);
    let mut out = String::with_capacity(input.len());
    filter(&mut parser, &mut out, false, 0);
    out
}

fn nested_ok() -> Nested {
    Ok(())
}

/// At most one space in a row, and none at the start: whitespace that surrounded a removed
/// token would otherwise leave two spaces that merge into one on the next round, and the
/// serializer is meant to be a fixed point.
fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

fn filter<'i>(parser: &mut Parser<'i>, out: &mut String, strings_are_urls: bool, depth: usize) {
    // The token borrows the parser; own it so that nested blocks can be consumed below.
    while let Some(token) = parser
        .next_including_whitespace_and_comments()
        .ok()
        .cloned()
    {
        match &token {
            Token::Comment(_)
            | Token::BadUrl(_)
            | Token::BadString(_)
            | Token::CDO
            | Token::CDC
            | Token::Delim('<') => {}
            Token::WhiteSpace(_) => push_space(out),
            Token::UnquotedUrl(target) => {
                if url::is_css_url_local(target) {
                    let mut serialized = String::new();
                    let _ = token.to_css(&mut serialized);
                    out.push_str(&serialized.replace('<', "\\3c "));
                }
            }
            Token::QuotedString(value) => {
                if !strings_are_urls || url::is_css_url_local(value) {
                    write_string(value, out);
                }
            }
            Token::Function(name) => function(parser, name, out, depth),
            Token::AtKeyword(name) if name.eq_ignore_ascii_case("import") => {
                at_import(parser, out, depth)
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                block(parser, &token, out, strings_are_urls, depth)
            }
            other => {
                let _ = other.to_css(out);
            }
        }
    }
}

fn function<'i>(parser: &mut Parser<'i>, name: &CowRcStr<'i>, out: &mut String, depth: usize) {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "expression" => {
            let _ = parser.parse_nested_block(|_| nested_ok());
        }
        "url" => {
            let _ = parser.parse_nested_block(|nested| {
                if let Some(target) = quoted_target(nested)
                    && url::is_css_url_local(&target)
                {
                    out.push_str("url(");
                    write_string(&target, out);
                    out.push(')');
                }
                nested_ok()
            });
        }
        _ => {
            let _ = cssparser::serialize_identifier(name, out);
            out.push('(');
            let strings_are_urls = lower.ends_with("image-set");
            contents(parser, out, strings_are_urls, depth);
            out.push(')');
        }
    }
}

/// The inside of the block or function opened at nesting level `depth`: filtered one level
/// deeper, or left empty once [`MAX_BLOCK_DEPTH`] is reached.
fn contents<'i>(parser: &mut Parser<'i>, out: &mut String, strings_are_urls: bool, depth: usize) {
    let _ = parser.parse_nested_block(|nested| {
        if depth < MAX_BLOCK_DEPTH {
            filter(nested, out, strings_are_urls, depth + 1);
        }
        nested_ok()
    });
}

fn block<'i>(
    parser: &mut Parser<'i>,
    token: &Token<'i>,
    out: &mut String,
    strings_are_urls: bool,
    depth: usize,
) {
    let (open, close) = match token {
        Token::ParenthesisBlock => ("(", ")"),
        Token::SquareBracketBlock => ("[", "]"),
        _ => ("{", "}"),
    };
    out.push_str(open);
    contents(parser, out, strings_are_urls, depth);
    out.push_str(close);
}

/// `@import` is the one at-rule whose prelude contains a URL. The whole rule is buffered and
/// only emitted when that URL is local. The prelude continues the nesting count of the level
/// the rule itself sits at.
fn at_import<'i>(parser: &mut Parser<'i>, out: &mut String, depth: usize) {
    let mut rule = String::from("@import ");
    let mut is_local: Option<bool> = None;
    // Whitespace right after the keyword is not copied: the rule supplies its own single space.
    let mut has_prelude = false;
    while let Some(token) = parser
        .next_including_whitespace_and_comments()
        .ok()
        .cloned()
    {
        if matches!(token, Token::WhiteSpace(_)) && !has_prelude {
            continue;
        }
        has_prelude = true;
        match &token {
            Token::Semicolon => break,
            Token::WhiteSpace(_) => push_space(&mut rule),
            Token::Comment(_)
            | Token::BadUrl(_)
            | Token::BadString(_)
            | Token::CDO
            | Token::CDC
            | Token::Delim('<') => {}
            Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                let _ = parser.parse_nested_block(|nested| {
                    if let Some(target) = quoted_target(nested) {
                        if url::is_css_url_local(&target) {
                            rule.push_str("url(");
                            write_string(&target, &mut rule);
                            rule.push(')');
                            is_local.get_or_insert(true);
                        } else {
                            is_local.get_or_insert(false);
                        }
                    }
                    nested_ok()
                });
            }
            Token::Function(name) => {
                let _ = cssparser::serialize_identifier(name, &mut rule);
                rule.push('(');
                contents(parser, &mut rule, false, depth);
                rule.push(')');
            }
            Token::UnquotedUrl(target) => {
                let local = url::is_css_url_local(target);
                is_local.get_or_insert(local);
                if local {
                    let mut serialized = String::new();
                    let _ = token.to_css(&mut serialized);
                    rule.push_str(&serialized.replace('<', "\\3c "));
                }
            }
            Token::QuotedString(target) => {
                // `@import "file.css";` — the first string of the prelude is the URL.
                is_local.get_or_insert(url::is_css_url_local(target));
                write_string(target, &mut rule);
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                block(parser, &token, &mut rule, false, depth);
            }
            other => {
                let _ = other.to_css(&mut rule);
            }
        }
    }
    if is_local == Some(true) {
        out.push_str(&rule);
        out.push(';');
    }
}

/// The string inside `url("...")`, if that is how the block continues.
fn quoted_target<'i>(parser: &mut Parser<'i>) -> Option<CowRcStr<'i>> {
    loop {
        match parser.next_including_whitespace_and_comments() {
            Ok(Token::WhiteSpace(_)) | Ok(Token::Comment(_)) => {}
            Ok(Token::QuotedString(target)) => return Some(target.clone()),
            _ => return None,
        }
    }
}

/// Serializes a string token. `<` becomes the escape `\3c ` so that no string can contain
/// `</style>`; the escape decodes back to `<` in the CSS string value.
fn write_string(value: &str, out: &mut String) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\a "),
            '<' => out.push_str("\\3c "),
            c if c <= '\u{1f}' => {
                let _ = write!(out, "\\{:x} ", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
