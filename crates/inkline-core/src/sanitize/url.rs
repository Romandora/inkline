//! URL policy for `href`, `src`, `xlink:href`, `poster` and `cite` (docs/02 §2.1).

/// How the URL of an attribute is used, which decides what is allowed for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlPolicy {
    /// A link the user may click (`<a href>`): external targets are kept and marked.
    Link,
    /// An image source: bitmap `data:` URLs are allowed.
    Image,
    /// Any other resource (stylesheets, audio, video, SVG `<use>`): only local targets.
    Resource,
}

/// Outcome of checking one URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UrlDecision {
    /// Local or fragment reference: keep as written.
    Keep,
    /// External `http(s)` link: keep, but mark it so the reader bridge handles the click.
    KeepExternal,
    /// Not allowed: remove the attribute.
    Remove,
}

const SAFE_DATA_IMAGE_HEADERS: &[&str] = &[
    "data:image/png;base64",
    "data:image/jpeg;base64",
    "data:image/jpg;base64",
    "data:image/gif;base64",
    "data:image/webp;base64",
];

/// What a stylesheet may embed on top of bitmap images: fonts.
const SAFE_DATA_FONT_HEADERS: &[&str] = &[
    "data:font/woff2;base64",
    "data:font/woff;base64",
    "data:font/ttf;base64",
    "data:font/otf;base64",
    "data:application/font-woff;base64",
    "data:application/font-woff2;base64",
];

pub(crate) fn check(raw: &str, policy: UrlPolicy) -> UrlDecision {
    let cleaned = clean(raw);
    match scheme_of(&cleaned).as_deref() {
        Some("http") | Some("https") => match policy {
            UrlPolicy::Link => UrlDecision::KeepExternal,
            _ => UrlDecision::Remove,
        },
        Some("data") => match policy {
            UrlPolicy::Image if is_safe_data(&cleaned, SAFE_DATA_IMAGE_HEADERS) => {
                UrlDecision::Keep
            }
            _ => UrlDecision::Remove,
        },
        Some(_) => UrlDecision::Remove,
        None if is_protocol_relative(&cleaned) => match policy {
            UrlPolicy::Link => UrlDecision::KeepExternal,
            _ => UrlDecision::Remove,
        },
        None => UrlDecision::Keep,
    }
}

/// Whether a CSS `url(...)` / `@import` target may load: a local file, or a `data:` payload of
/// an allow-listed media type (bitmap image or font) that is base64-encoded. `data:` is a
/// whitelist here as everywhere else — SVG, HTML and script payloads never pass, whatever
/// spacing, parameters or case they are written with.
pub(crate) fn is_css_url_local(raw: &str) -> bool {
    let cleaned = clean(raw);
    match scheme_of(&cleaned).as_deref() {
        None => !is_protocol_relative(&cleaned),
        Some("data") => {
            is_safe_data(&cleaned, SAFE_DATA_IMAGE_HEADERS)
                || is_safe_data(&cleaned, SAFE_DATA_FONT_HEADERS)
        }
        Some(_) => false,
    }
}

/// Removes the characters the WHATWG URL parser ignores: tab, newline, carriage return, and
/// leading/trailing ASCII whitespace and control characters. `java\tscript:` and
/// `"  JaVaScRiPt:"` become visible for what they are.
fn clean(raw: &str) -> String {
    let stripped: String = raw
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    stripped.trim_matches(|c: char| c <= ' ').to_owned()
}

/// Lower-cased URL scheme at the start of `value`, per the RFC 3986 `scheme = ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"` rule.
fn scheme_of(value: &str) -> Option<String> {
    let (scheme, _) = value.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    let is_scheme = first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    is_scheme.then(|| scheme.to_ascii_lowercase())
}

/// `//host/path` (and its backslash variants, which browsers treat the same for http URLs).
fn is_protocol_relative(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[..2].iter().all(|b| *b == b'/' || *b == b'\\')
}

/// `<header>,<payload>` with a header from `headers` and a base64 payload — nothing else. The
/// header has to match exactly, so no media-type parameter and no other encoding gets through.
fn is_safe_data(cleaned: &str, headers: &[&str]) -> bool {
    let Some((header, payload)) = cleaned.split_once(',') else {
        return false;
    };
    headers.contains(&header.to_ascii_lowercase().as_str()) && is_base64(payload)
}

/// Payload that a browser's forgiving-base64 decoder accepts: the base64 alphabet, padded or
/// unpadded. Whitespace inside is ignored by the URL parser, so it is ignored here.
fn is_base64(payload: &str) -> bool {
    let compact: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let body = compact.trim_end_matches('=');
    !body.is_empty()
        && compact.len() - body.len() <= 2
        && body.len() % 4 != 1
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
}
