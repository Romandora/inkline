//! The `inkline` protocol (docs/02 §2.2): the one way a chapter frame gets a book's bytes.
//!
//! A request names a book and a path inside it, `{protocol_origin}/book/{book_id}/raw/{path}`,
//! so that the relative links of a chapter resolve by themselves. Only the main window is
//! served, and only a book the reader has open. A spine chapter comes back sanitized, with the
//! theme and the bridge under a nonce of its own, under a Content Security Policy that admits
//! that nonce alone; every other resource comes back sanitized too, or as it is stored when
//! it is a picture, a font or a sound.

use inkline_core::InklineError;
use inkline_core::book_id::BookId;
use inkline_core::path::normalize_epub_path;
use inkline_ops::{AssetPayload, error_code};
use tauri::Url;
use tauri::http::{HeaderValue, Response, StatusCode};
use uuid::Uuid;

use crate::state::{AppState, MAIN_WINDOW};

/// The scheme the protocol answers on.
pub(crate) const SCHEME: &str = "inkline";

/// How long a picture or a font is kept: it does not change while the book is open.
const ASSET_CACHE: &str = "private, max-age=3600";

/// How long a book cover is kept: covers are content-addressed by the book's SHA-256 `book_id`.
const COVER_CACHE: &str = "private, max-age=86400";

/// Which protocol endpoint a request targets.
enum Target {
    BookAsset { book_id: String, path: String },
    Cover { book_id: String },
}

/// Answers one request. Nothing in the answer says more than the UI needs to know.
pub(crate) fn respond(state: &AppState, webview: &str, uri: &str) -> Response<Vec<u8>> {
    match serve(state, webview, uri) {
        Ok(response) => response,
        Err(refusal) => response(
            refusal.status,
            &[("Content-Type", "text/plain".to_owned())],
            refusal.text.as_bytes().to_vec(),
        )
        .unwrap_or_else(|_| empty(StatusCode::INTERNAL_SERVER_ERROR)),
    }
}

/// A request the protocol does not serve, and what to say about it.
struct Refusal {
    status: StatusCode,
    text: &'static str,
}

fn serve(state: &AppState, webview: &str, uri: &str) -> Result<Response<Vec<u8>>, Refusal> {
    if webview != MAIN_WINDOW {
        return Err(Refusal {
            status: StatusCode::FORBIDDEN,
            text: "only the main window loads books",
        });
    }
    let Some(target) = address(uri) else {
        return Err(bad());
    };
    match target {
        Target::Cover { book_id } => {
            let cover = state.app.read_book_cover(&book_id).map_err(|error| {
                let status = status_of(&error);
                Refusal {
                    status,
                    text: match status {
                        StatusCode::NOT_FOUND => "no such resource",
                        StatusCode::BAD_REQUEST => "bad address",
                        _ => "the resource could not be read",
                    },
                }
            })?;
            let Some(asset) = cover else {
                return Err(missing());
            };
            cover_response(asset, &state.frame_ancestors)
        }
        Target::BookAsset { book_id, path } => {
            let Some(book) = state.session(&book_id) else {
                return Err(missing());
            };
            let in_spine = book
                .spine
                .iter()
                .position(|item| item.href.eq_ignore_ascii_case(&path));

            let answer = match in_spine {
                Some(index) => {
                    // A nonce per rendering: what was issued for one chapter never opens another.
                    let nonce = Uuid::new_v4().simple().to_string();
                    state
                        .app
                        .get_settings()
                        .and_then(|settings| {
                            state
                                .app
                                .render_chapter_html(&book_id, index, &settings, &nonce)
                        })
                        .map(|html| chapter_response(html, &nonce, &state.frame_ancestors))
                }
                None => state
                    .app
                    .read_book_asset_canonical(&book_id, &path)
                    .map(|asset| resource_response(asset, &state.frame_ancestors)),
            };
            answer
                .map_err(|error| Refusal {
                    status: status_of(&error),
                    text: match status_of(&error) {
                        StatusCode::NOT_FOUND => "no such resource",
                        StatusCode::BAD_REQUEST => "bad address",
                        _ => "the resource could not be read",
                    },
                })
                .and_then(|response| response)
        }
    }
}

/// The endpoint, book and archive path a request names, or `None` when it is invalid: the
/// scheme and host have to be the protocol's own and the id a full 64-char SHA-256 book id.
fn address(uri: &str) -> Option<Target> {
    let url = Url::parse(uri).ok()?;
    // The protocol's own two faces: `http://inkline.localhost` under WebView2, `inkline://localhost`
    // everywhere else.
    let is_ours = matches!(
        (url.scheme(), url.host_str()),
        ("http", Some("inkline.localhost")) | ("inkline", Some("localhost"))
    );
    if !is_ours {
        return None;
    }
    let path = url.path();
    if let Some(id) = path.strip_prefix("/cover/") {
        let id = BookId::parse(id).ok()?;
        return Some(Target::Cover {
            book_id: id.to_string(),
        });
    }
    let (id, rest) = path.strip_prefix("/book/")?.split_once('/')?;
    let id = BookId::parse(id).ok()?;
    let path = normalize_epub_path("", rest.strip_prefix("raw/")?)
        .ok()?
        .path;
    if path.is_empty() {
        return None;
    }
    Some(Target::BookAsset {
        book_id: id.to_string(),
        path,
    })
}

fn status_of(error: &InklineError) -> StatusCode {
    let not_in_book = matches!(error, InklineError::InvalidEpub(message) if message.starts_with("zip entry not found"));
    match error_code(error) {
        "book_not_found" | "file_not_found" | "chapter_out_of_bounds" => StatusCode::NOT_FOUND,
        "invalid_epub" if not_in_book => StatusCode::NOT_FOUND,
        "path_traversal" | "invalid_argument" => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn bad() -> Refusal {
    Refusal {
        status: StatusCode::BAD_REQUEST,
        text: "bad address",
    }
}

fn missing() -> Refusal {
    Refusal {
        status: StatusCode::NOT_FOUND,
        text: "no such resource",
    }
}

/// A chapter as a document of its own, under headers that hold it to the bridge (docs/02
/// §2.2): the policy admits exactly one script, the one carrying the nonce of this
/// rendering, and exactly one parent, the main window.
fn chapter_response(
    html: String,
    nonce: &str,
    framed_by: &str,
) -> Result<Response<Vec<u8>>, Refusal> {
    response(
        StatusCode::OK,
        &[
            ("Content-Type", "text/html; charset=utf-8".to_owned()),
            ("Content-Security-Policy", chapter_policy(nonce, framed_by)),
            ("X-Content-Type-Options", "nosniff".to_owned()),
            ("Cache-Control", "no-store".to_owned()),
        ],
        html.into_bytes(),
    )
}

/// The Content Security Policy of a chapter.
pub(crate) fn chapter_policy(nonce: &str, framed_by: &str) -> String {
    format!(
        "default-src 'none'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; \
         font-src 'self' data:; media-src 'self'; script-src 'nonce-{nonce}'; \
         connect-src 'none'; frame-ancestors {ancestors}; form-action 'none'; \
         base-uri 'none'; object-src 'none'",
        ancestors = ancestors(framed_by),
    )
}

/// Any other resource of a book. For a stylesheet, a picture or a font the policy changes
/// nothing; for a document that slipped through as one — an SVG, a page outside the spine —
/// it allows no script of any kind and frames it only where a chapter may be framed.
fn resource_response(asset: AssetPayload, framed_by: &str) -> Result<Response<Vec<u8>>, Refusal> {
    let content_type = if asset.mime_type == "text/css" {
        "text/css; charset=utf-8".to_owned()
    } else {
        asset.mime_type
    };
    response(
        StatusCode::OK,
        &[
            ("Content-Type", content_type),
            ("Content-Security-Policy", sandbox_policy(framed_by)),
            ("X-Content-Type-Options", "nosniff".to_owned()),
            ("Cache-Control", ASSET_CACHE.to_owned()),
        ],
        asset.data,
    )
}

/// A book cover served for the library grid: sanitized if SVG, sandboxed, and cached by
/// content-addressed `book_id`.
fn cover_response(asset: AssetPayload, framed_by: &str) -> Result<Response<Vec<u8>>, Refusal> {
    response(
        StatusCode::OK,
        &[
            ("Content-Type", asset.mime_type),
            ("Content-Security-Policy", sandbox_policy(framed_by)),
            ("X-Content-Type-Options", "nosniff".to_owned()),
            ("Cache-Control", COVER_CACHE.to_owned()),
        ],
        asset.data,
    )
}

fn sandbox_policy(framed_by: &str) -> String {
    format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; \
         font-src 'self' data:; media-src 'self'; frame-ancestors {ancestors}; \
         base-uri 'none'; form-action 'none'; object-src 'none'; sandbox",
        ancestors = ancestors(framed_by),
    )
}

/// The `frame-ancestors` value for an origin: the origin itself, or none at all when what
/// was configured is not an origin. It is never `*`.
fn ancestors(framed_by: &str) -> &str {
    let is_origin = framed_by.contains("://")
        && framed_by
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":/-._".contains(&b));
    if is_origin { framed_by } else { "'none'" }
}

fn response(
    status: StatusCode,
    headers: &[(&'static str, String)],
    body: Vec<u8>,
) -> Result<Response<Vec<u8>>, Refusal> {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        let value = HeaderValue::from_str(value).map_err(|_| broken())?;
        builder = builder.header(*name, value);
    }
    builder.body(body).map_err(|_| broken())
}

fn broken() -> Refusal {
    Refusal {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        text: "the resource could not be read",
    }
}

fn empty(status: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = status;
    response
}
