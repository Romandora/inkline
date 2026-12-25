//! Reading a resource out of a book. Whatever is markup comes back sanitized, and everything
//! else under one of a few harmless types, so a host can serve whatever this returns without
//! a second thought (invariant 4).

use std::fs::File;
use std::io::BufReader;

use inkline_core::InklineError;
use inkline_core::epub::EpubArchive;
use inkline_core::path::normalize_epub_path;
use inkline_core::sanitize::{sanitize_css, sanitize_svg, sanitize_xhtml};

use crate::model::AssetPayload;

/// What has to happen to a resource before it is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Markup {
    Css,
    Svg,
    Html,
}

/// The kind of markup a media type names, whatever the case it is written in.
fn markup_of(media_type: &str) -> Option<Markup> {
    let media_type = media_type.to_ascii_lowercase();
    if media_type.contains("css") {
        Some(Markup::Css)
    } else if media_type.contains("svg") {
        Some(Markup::Svg)
    } else if media_type.contains("html") {
        Some(Markup::Html)
    } else {
        None
    }
}

/// The types a host may serve as they are: bitmaps, fonts, media and two kinds of plain text.
/// None of them is a document, so nothing served under one of them can run.
const SERVEABLE_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/tiff",
    "image/avif",
    "font/ttf",
    "font/otf",
    "font/woff",
    "font/woff2",
    "application/vnd.ms-opentype",
    "application/x-font-ttf",
    "application/font-woff",
    "application/font-woff2",
    "audio/mpeg",
    "audio/mp4",
    "audio/ogg",
    "audio/opus",
    "audio/wav",
    "audio/x-wav",
    "audio/x-m4a",
    "audio/flac",
    "video/webm",
    "video/mp4",
    "video/ogg",
    "text/plain",
    "application/json",
];

/// The type a manifest declares, when it is one a host may serve: its essence in lower case,
/// without parameters. A script, XML, an unknown type or one with odd characters in it is not.
fn serveable(media_type: &str) -> Option<&'static str> {
    let essence = media_type
        .split_once(';')
        .map_or(media_type, |(essence, _)| essence)
        .trim()
        .to_ascii_lowercase();
    SERVEABLE_TYPES
        .iter()
        .copied()
        .find(|known| *known == essence)
}

/// The media type a file name stands for.
fn media_type_of(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "xhtml" | "html" | "htm" => "application/xhtml+xml",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "mp3" => "audio/mpeg",
        "mp4" | "m4a" | "m4b" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "webm" => "video/webm",
        "m4v" => "video/mp4",
        "ogv" => "video/ogg",
        "json" => "application/json",
        "txt" => "text/plain",
        _ => return None,
    })
}

/// Reads one resource of an open book that the book itself addressed (`cover_href`): the
/// path is normalized already and is used as it is.
pub(crate) fn read_canonical_asset(
    archive: &EpubArchive<BufReader<File>>,
    path: &str,
) -> Result<AssetPayload, InklineError> {
    let data = archive.read_entry(path)?;
    // The manifest knows better than the file name; the file name is all there is otherwise.
    // Both are the book's own words, though, so neither is trusted on its own. Manifest hrefs
    // are archive paths already, normalized by the package parser.
    let declared = archive
        .package()
        .manifest
        .iter()
        .find(|item| item.href.eq_ignore_ascii_case(path))
        .map(|item| item.media_type.as_str())
        .filter(|media_type| !media_type.is_empty());
    let by_name = media_type_of(path);
    // Markup is sanitized when either of them names it, whatever the case they write it in.
    let markup = declared
        .and_then(markup_of)
        .or_else(|| by_name.and_then(markup_of));
    let (mime_type, data) = match markup {
        Some(Markup::Css) => (
            "text/css; charset=utf-8".to_owned(),
            sanitize_css(&data)?.into_bytes(),
        ),
        Some(Markup::Svg) => (
            "image/svg+xml".to_owned(),
            sanitize_svg(&data)?.to_svg_xml().into_bytes(),
        ),
        Some(Markup::Html) => (
            "text/html; charset=utf-8".to_owned(),
            sanitize_xhtml(&data)?.to_html().into_bytes(),
        ),
        // Everything else keeps its bytes and gets a type that cannot make them run.
        None => {
            let media_type = declared
                .and_then(serveable)
                .or_else(|| by_name.and_then(serveable))
                .unwrap_or("application/octet-stream");
            (media_type.to_owned(), data)
        }
    };
    Ok(AssetPayload { mime_type, data })
}

/// Reads one resource of an open book by a path from outside. `internal_path` is untrusted:
/// it goes through [`normalize_epub_path`] once, so `..`, absolute URLs and NUL are refused
/// here exactly as they are in the book itself, and the ZIP guards apply to the bytes.
pub(crate) fn read_asset(
    archive: &EpubArchive<BufReader<File>>,
    internal_path: &str,
) -> Result<AssetPayload, InklineError> {
    let path = normalize_epub_path("", internal_path)?.path;
    read_canonical_asset(archive, &path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{Markup, markup_of, media_type_of, serveable};

    #[test]
    fn markup_is_recognized_whatever_the_case() {
        for media_type in [
            "text/css",
            "TEXT/CSS",
            "image/svg+xml",
            "IMAGE/SVG+XML",
            "application/xhtml+xml",
            "text/html",
            "TEXT/HTML",
            "text/x-oeb1-css",
        ] {
            assert!(markup_of(media_type).is_some(), "{media_type}");
        }
        assert_eq!(markup_of("text/css"), Some(Markup::Css));
        assert_eq!(markup_of("IMAGE/SVG+XML"), Some(Markup::Svg));
        assert_eq!(markup_of("TEXT/HTML"), Some(Markup::Html));
        assert_eq!(markup_of("text/javascript"), None);
        assert_eq!(markup_of("application/xml"), None);
        assert_eq!(markup_of(""), None);
    }

    #[test]
    fn only_known_harmless_types_are_served_as_declared() {
        // The essence is compared in lower case, without parameters.
        assert_eq!(serveable("image/png"), Some("image/png"));
        assert_eq!(serveable("IMAGE/PNG"), Some("image/png"));
        assert_eq!(serveable("text/plain; charset=utf-8"), Some("text/plain"));
        assert_eq!(serveable(" image/png "), Some("image/png"));
        assert_eq!(serveable("font/woff2"), Some("font/woff2"));
        // Anything else is left to the file name.
        for media_type in [
            "text/javascript",
            "application/javascript",
            "text/ecmascript",
            "application/xml",
            "text/xml",
            "application/xhtml+xml",
            "image/svg+xml",
            "text/html",
            "image/png x",
            "image/png\u{7f}",
            "",
        ] {
            assert_eq!(serveable(media_type), None, "{media_type:?}");
        }
        // And the file name only ever names markup or harmless types.
        assert_eq!(media_type_of("a/b.PNG"), Some("image/png"));
        assert_eq!(media_type_of("toc.ncx"), None);
        assert_eq!(media_type_of("content.opf"), None);
        assert_eq!(media_type_of("x.xml"), None);
        assert_eq!(media_type_of("x.js"), None);
        assert_eq!(media_type_of("no-extension"), None);
        for path in ["a.png", "a.ttf", "a.mp3", "a.json", "a.txt"] {
            let media_type = media_type_of(path).expect("a known extension");
            assert_eq!(serveable(media_type), Some(media_type), "{path}");
        }
    }
}
