//! Virtual path normalization for ZIP-internal paths (docs/02 §1.2).
//!
//! EPUB internal paths are messy in the wild: backslashes, leading slashes, `..` segments,
//! percent-encoding and fragments. [`normalize_epub_path`] folds all of that into one
//! canonical relative path and refuses everything that could escape the archive.

use serde::{Deserialize, Serialize};

use crate::error::InklineError;

/// An EPUB-internal resource reference after normalization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedHref {
    /// Canonical ZIP-internal path: `/` separators, no leading slash, no `.` or `..` segments.
    /// Empty when the href has no path part.
    pub path: String,
    /// Everything after the first `#`, kept verbatim (never percent-decoded).
    pub fragment: Option<String>,
}

/// Normalizes `href` relative to `base_dir` (the directory of the file that contains the href).
///
/// Steps (docs/02 §1.2):
///
/// 1. split off the `#fragment`;
/// 2. percent-decode the path **once** — a path that still contains encoded dots or NUL after
///    this single round is a double-encoding attempt and is rejected;
/// 3. turn `\` into `/`; reject NUL bytes with [`InklineError::PathTraversal`] and absolute
///    URLs (`http:`, `javascript:`, `file:`, `C:`, ...) with [`InklineError::InvalidEpub`];
/// 4. resolve `.` and `..` segment by segment, starting from `base_dir` — or from the archive
///    root when the path begins with `/`, which makes it root-relative — so that a `..` that
///    climbs past the root is a path-traversal attempt and yields [`InklineError::PathTraversal`];
/// 5. join the remaining segments with `/`, which gives a relative ZIP path.
///
/// `base_dir` is trusted (it is derived by Inkline itself); only `href` is untrusted input.
pub fn normalize_epub_path(base_dir: &str, href: &str) -> Result<NormalizedHref, InklineError> {
    let (raw_path, fragment) = match href.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment.to_owned())),
        None => (href, None),
    };
    if raw_path.contains('\0') {
        return Err(InklineError::PathTraversal(href.to_owned()));
    }
    let decoded = percent_decode_once(raw_path)?;
    if decoded.contains('\0')
        || contains_ignore_ascii_case(&decoded, "%2e")
        || contains_ignore_ascii_case(&decoded, "%00")
    {
        return Err(InklineError::PathTraversal(href.to_owned()));
    }
    let unified = decoded.replace('\\', "/");
    if let Some(scheme) = scheme_of(&unified) {
        return Err(InklineError::InvalidEpub(format!(
            "absolute URL used as a local resource reference: {scheme}:"
        )));
    }
    let mut segments: Vec<&str> = Vec::new();
    // A leading `/` addresses the archive root: `base_dir` does not apply.
    let base = if unified.starts_with('/') {
        ""
    } else {
        base_dir
    };
    for segment in base.split('/').chain(unified.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(InklineError::PathTraversal(href.to_owned()));
                }
            }
            other => segments.push(other),
        }
    }
    Ok(NormalizedHref {
        path: segments.join("/"),
        fragment,
    })
}

/// Directory part of a normalized ZIP-internal path (`""` when the file sits in the archive root).
pub(crate) fn parent_dir(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

/// Decodes valid `%XX` triplets once; a lone `%` or an incomplete triplet is left as written.
fn percent_decode_once(input: &str) -> Result<String, InklineError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let high = bytes.get(i + 1).and_then(|b| hex_value(*b));
            let low = bytes.get(i + 2).and_then(|b| hex_value(*b));
            if let (Some(high), Some(low)) = (high, low) {
                out.push(high << 4 | low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| {
        InklineError::InvalidEpub(format!(
            "href is not valid UTF-8 after percent-decoding: {input}"
        ))
    })
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Returns the URL scheme at the start of `path`, if any.
///
/// ASCII whitespace is stripped first because the WHATWG URL parser ignores tab and newline
/// characters inside URLs (`java\tscript:` is `javascript:` for a browser).
fn scheme_of(path: &str) -> Option<String> {
    let probe: String = path
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let probe = probe.trim_matches(|c: char| c <= ' ');
    let (scheme, _) = probe.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let is_scheme = first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    is_scheme.then(|| scheme.to_owned())
}

/// Case-insensitive ASCII substring test (both inputs are ASCII).
pub(crate) fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn norm(base: &str, href: &str) -> String {
        normalize_epub_path(base, href).unwrap().path
    }

    #[test]
    fn resolves_relative_and_parent_segments() {
        assert_eq!(norm("OEBPS/Text", "../Images/a.png"), "OEBPS/Images/a.png");
        assert_eq!(norm("OEBPS/Text", "./ch2.xhtml"), "OEBPS/Text/ch2.xhtml");
        assert_eq!(norm("OEBPS/Text", "../../x/../top.xhtml"), "top.xhtml");
        assert_eq!(norm("", "OEBPS/Text/ch1.xhtml"), "OEBPS/Text/ch1.xhtml");
        // Parent references are fine as long as they stay inside the archive.
        assert_eq!(norm("OEBPS/Text", "../../x"), "x");
    }

    #[test]
    fn decodes_percent_encoding_exactly_once() {
        assert_eq!(
            norm(
                "OEBPS",
                "Text/%E7%AC%AC%201%20%E7%AB%A0%20(%E4%BF%AE%E8%AE%A2%E7%89%88).xhtml"
            ),
            "OEBPS/Text/第 1 章 (修订版).xhtml"
        );
        // A literal percent sign is written `%25`; incomplete triplets are kept as written.
        assert_eq!(norm("", "100%25.png"), "100%.png");
        assert_eq!(norm("", "a%zzb.png"), "a%zzb.png");
        // `%252e%252e` decodes once to the literal text `%2e%2e`, which must never become `..`.
        assert!(matches!(
            normalize_epub_path("", "%252e%252e/x"),
            Err(InklineError::PathTraversal(_))
        ));
    }

    #[test]
    fn blocks_traversal_nul_and_schemes() {
        for href in [
            "../../../Windows/win.ini",
            "..\\secret.txt",
            "%2e%2e/%2e%2e/x",
            "a/../../b",
            "a\0b",
            "a%00b",
        ] {
            assert!(
                matches!(
                    normalize_epub_path("", href),
                    Err(InklineError::PathTraversal(_))
                ),
                "{href:?} should be rejected as traversal"
            );
        }
        for href in [
            "http://evil.test/x",
            "HTTPS://evil.test/x",
            "javascript:alert(1)",
            "file:///C:/Windows/win.ini",
            "data:text/html,x",
            "C:\\Windows\\win.ini",
        ] {
            assert!(
                matches!(
                    normalize_epub_path("", href),
                    Err(InklineError::InvalidEpub(_))
                ),
                "{href:?} should be rejected as an absolute URL"
            );
        }
    }

    #[test]
    fn keeps_fragment_verbatim_and_tolerates_messy_separators() {
        let href = normalize_epub_path("OEBPS/Text", "Images\\fig%201.png#section%20two").unwrap();
        assert_eq!(href.path, "OEBPS/Text/Images/fig 1.png");
        assert_eq!(href.fragment.as_deref(), Some("section%20two"));
        assert_eq!(norm("", "/OEBPS/content.opf"), "OEBPS/content.opf");
        assert_eq!(norm("OEBPS/Text", "ch1.xhtml#"), "OEBPS/Text/ch1.xhtml");
        assert_eq!(norm("OEBPS/Text", ""), "OEBPS/Text");
        assert_eq!(normalize_epub_path("", "").unwrap().path, "");
        assert_eq!(norm("", "#top"), "");
    }

    /// Review M1-08, docs/02 §1.2: a leading `/` makes the href root-relative, so it is
    /// resolved from the archive root without `base_dir` — and a `..` above the root is a
    /// traversal attempt.
    #[test]
    fn resolves_root_relative_hrefs_from_the_archive_root() {
        assert_eq!(
            norm("OEBPS/Text", "/OEBPS/Images/a.png"),
            "OEBPS/Images/a.png"
        );
        assert_eq!(
            norm("OEBPS/Text", "/Images/../Styles/a.css"),
            "Styles/a.css"
        );
        let href = normalize_epub_path("OEBPS/Text", "/Images\\fig%201.png#section%20two").unwrap();
        assert_eq!(href.path, "Images/fig 1.png");
        assert_eq!(href.fragment.as_deref(), Some("section%20two"));
        // The href of the original fragment test: from the archive root, `..` has nothing to pop.
        for traversal in [
            "/..\\Images\\fig%201.png#section%20two",
            "/../secret.txt",
            "/..\\secret.txt",
            "/a/../../x",
        ] {
            assert!(
                matches!(
                    normalize_epub_path("OEBPS/Text", traversal),
                    Err(InklineError::PathTraversal(_))
                ),
                "{traversal:?} must be rejected as traversal"
            );
        }
    }

    #[test]
    fn rejects_invalid_utf8_produced_by_decoding() {
        assert!(matches!(
            normalize_epub_path("", "%FF%FE.xhtml"),
            Err(InklineError::InvalidEpub(_))
        ));
    }
}
