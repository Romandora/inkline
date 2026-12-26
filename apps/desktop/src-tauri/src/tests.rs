//! The host without its window: the commands over the mock runtime Tauri provides for
//! exactly that, and the protocol answering straight from the state.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use inkline_core::testutil::{EpubBuilder, TocSrc, xhtml_titled};
use inkline_ops::BRIDGE_SCRIPT;
use serde_json::{Value, json};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, get_ipc_response, mock_builder, mock_context, noop_assets};
use tauri::webview::InvokeRequest;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tempfile::TempDir;

use super::state::MAIN_WINDOW;
use super::{commands, protocol, state};

/// A picture and a cover: the protocol does not look at the bytes, so any will do.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nINKLINE-PICTURE";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0INKLINE-COVER";
const FONT: &[u8] = b"wOF2INKLINE-FONT";

/// A book with everything a chapter frame may ask for: chapters, a picture, a stylesheet, a
/// vector image, a font, a page outside the spine, and a file nothing should ever link to.
fn rich_book() -> EpubBuilder {
    EpubBuilder::epub3()
        .title("深入理解计算机系统")
        .author("Randal E. Bryant")
        .chapter(
            "c1",
            "text/ch1.xhtml",
            "<h1>第一章 计算机系统漫游</h1>\
             <p>信息就是位<script>alert('x')</script>加上下文。</p>\
             <p><img src=\"../Images/fig.png\" alt=\"figure\"/>\
             <a href=\"text/ch2.xhtml#note\">见注</a> <img src=\"https://tracker.example/p.png\"/>\
             <a href=\"https://example.com/\">外链</a></p>",
        )
        .chapter(
            "c2",
            "text/ch2.xhtml",
            "<h1>第二章 信息的表示</h1><p id=\"note\">注释。</p>\
             <link rel=\"stylesheet\" type=\"text/css\" href=\"../Styles/main.css\"/>",
        )
        .item("fig", "Images/fig.png", "image/png", "", PNG)
        .item(
            "diagram",
            "Images/diagram.svg",
            "image/svg+xml",
            "",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"><script>alert(2)</script>\
              <a xlink:href=\"javascript:alert(3)\"><rect width=\"4\" height=\"4\"/></a><circle r=\"2\"/></svg>",
        )
        .item(
            "style",
            "Styles/main.css",
            "text/css",
            "",
            b"@import url('https://evil.example/x.css');\n\
              body { background: url(http://evil.example/p.png); }\n\
              p { background: url(\"../Images/fig.png\") }\n\
              @font-face { font-family: 'X'; src: url('../Fonts/x.woff2') }",
        )
        .item("font", "Fonts/x.woff2", "font/woff2", "", FONT)
        .item("cover", "Images/cover.jpg", "image/jpeg", "cover-image", JPEG)
        .item(
            "aside",
            "text/aside.xhtml",
            "application/xhtml+xml",
            "",
            xhtml_titled("Aside", "<p>outside the spine</p><script>alert(0)</script>").as_bytes(),
        )
        .item("private", "private.txt", "text/plain", "", b"nothing links here")
        .nav(&[
            TocSrc::leaf("计算机系统漫游", "text/ch1.xhtml"),
            TocSrc::leaf("信息的表示", "text/ch2.xhtml"),
        ])
}

fn plain_book() -> EpubBuilder {
    EpubBuilder::epub3().title("设计数据密集型应用").chapter(
        "c1",
        "text/c1.xhtml",
        "<p>数据系统的基石。</p>",
    )
}

/// The host over a library in a directory of its own, its commands installed as the app has
/// them.
struct Host {
    _dir: TempDir,
    files: PathBuf,
    window: tauri::WebviewWindow<tauri::test::MockRuntime>,
}

impl Host {
    fn new() -> Self {
        Self::with_launch_files(Vec::new())
    }

    fn with_launch_files(launch_files: Vec<String>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("books");
        std::fs::create_dir(&files).unwrap();
        let app =
            Self::app(state::AppState::open_at(dir.path().join("data"), launch_files).unwrap());
        let window =
            WebviewWindowBuilder::new(&app, MAIN_WINDOW, WebviewUrl::App("index.html".into()))
                .build()
                .unwrap();
        Self {
            _dir: dir,
            files,
            window,
        }
    }

    fn app(host: state::AppState) -> tauri::App<tauri::test::MockRuntime> {
        mock_builder()
            .manage(host)
            .invoke_handler(tauri::generate_handler![
                commands::cmd_open_book,
                commands::cmd_open_book_by_id,
                commands::cmd_list_library,
                commands::cmd_remove_book,
                commands::cmd_ensure_indexed,
                commands::cmd_search_book,
                commands::cmd_save_progress,
                commands::cmd_list_bookmarks,
                commands::cmd_add_bookmark,
                commands::cmd_delete_bookmark,
                commands::cmd_list_annotations,
                commands::cmd_add_annotation,
                commands::cmd_update_annotation,
                commands::cmd_delete_annotation,
                commands::cmd_export_annotations_markdown,
                commands::cmd_get_settings,
                commands::cmd_save_settings,
                commands::cmd_get_workspace_tabs,
                commands::cmd_save_workspace_tabs,
                commands::cmd_protocol_origin,
                commands::cmd_export_annotations_markdown_to,
                commands::cmd_take_launch_files,
            ])
            .build(mock_context(noop_assets()))
            .unwrap()
    }

    fn write_book(&self, name: &str, book: EpubBuilder) -> PathBuf {
        let path = self.files.join(name);
        std::fs::write(&path, book.build()).unwrap();
        path
    }

    /// One command, called the way the UI calls it — a JSON message with camelCase keys.
    fn call(&self, command: &str, arguments: Value) -> Result<Value, Value> {
        get_ipc_response(
            &self.window,
            InvokeRequest {
                cmd: command.to_owned(),
                callback: CallbackFn(0),
                error: CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: InvokeBody::Json(arguments),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_owned(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    fn ok(&self, command: &str, arguments: Value) -> Value {
        self.call(command, arguments)
            .unwrap_or_else(|error| panic!("{command} failed: {error}"))
    }

    fn fails(&self, command: &str, arguments: Value) -> String {
        match self.call(command, arguments) {
            Ok(answer) => panic!("{command} was answered: {answer}"),
            Err(error) => {
                let Some(object) = error.as_object() else {
                    panic!("{command} rejected with something that is not an error object: {error}")
                };
                let keys: Vec<&str> = object.keys().map(String::as_str).collect();
                assert_eq!(keys, ["code", "message"], "{error}");
                assert!(
                    error["message"].as_str().is_some_and(|m| !m.is_empty()),
                    "{error}"
                );
                error["code"].as_str().unwrap().to_owned()
            }
        }
    }

    /// What the protocol answers the main window.
    fn get(&self, book_id: &str, path: &str) -> tauri::http::Response<Vec<u8>> {
        let host = self.window.state::<state::AppState>();
        let origin = if cfg!(windows) {
            "http://"
        } else {
            "inkline://"
        };
        protocol::respond(
            &host,
            MAIN_WINDOW,
            &format!("{origin}inkline.localhost/book/{book_id}/raw/{path}"),
        )
    }

    /// Opens a book through the command and answers its id with what the command said.
    fn open(&self, path: &Path) -> (String, Value) {
        let opened = self.ok("cmd_open_book", json!({ "path": path }));
        let book_id = opened["detail"]["summary"]["book_id"]
            .as_str()
            .unwrap()
            .to_owned();
        (book_id, opened)
    }
}

fn header<'a>(response: &'a tauri::http::Response<Vec<u8>>, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_else(|| panic!("no {name} header"))
}

fn text_of(response: &tauri::http::Response<Vec<u8>>) -> String {
    String::from_utf8(response.body().to_vec()).unwrap()
}

/// The nonce a chapter's bridge is served under.
fn nonce_of(response: &tauri::http::Response<Vec<u8>>) -> String {
    let html = text_of(response);
    let after = html
        .split("<script nonce=\"")
        .nth(1)
        .expect("the bridge is in the chapter");
    after.split('"').next().unwrap().to_owned()
}

const CHAPTER_ONE: &str = "信息就是位加上下文。";

#[test]
fn a_chapter_is_served_sanitized_under_a_nonce_of_its_own() {
    let host = Host::new();
    let path = host.write_book("book.epub", rich_book());
    let (book_id, opened) = host.open(&path);
    assert_eq!(opened["detail"]["summary"]["title"], "深入理解计算机系统");
    assert_eq!(opened["detail"]["spine"].as_array().unwrap().len(), 2);
    assert_eq!(opened["detail"]["toc"].as_array().unwrap().len(), 2);
    assert_eq!(
        opened["protocol_origin"],
        if cfg!(windows) {
            "http://inkline.localhost"
        } else {
            "inkline://localhost"
        }
    );

    let chapter = host.get(&book_id, "OEBPS/Text/ch1.xhtml");
    assert_eq!(chapter.status(), 200);
    assert_eq!(header(&chapter, "content-type"), "text/html; charset=utf-8");
    assert_eq!(header(&chapter, "x-content-type-options"), "nosniff");
    assert_eq!(header(&chapter, "cache-control"), "no-store");

    // What the book tried to run and to send is gone; what is its own stays.
    let html = text_of(&chapter);
    assert!(
        !html.contains("<script>alert"),
        "a script of the book survived:\n{html}"
    );
    assert!(
        !html.contains("tracker.example"),
        "a tracking picture survived:\n{html}"
    );
    assert!(
        html.contains("src=\"../Images/fig.png\""),
        "a relative path was rewritten:\n{html}"
    );
    assert!(html.contains("href=\"text/ch2.xhtml#note\""), "{html}");
    assert!(html.contains("data-inkline-external=\"true\""), "{html}");
    assert!(html.contains(CHAPTER_ONE), "{html}");

    // The bridge is the one script, under the nonce of this rendering — and the policy
    // admits that nonce and nothing else, framed by the main window and nothing else.
    let nonce = nonce_of(&chapter);
    assert_eq!(nonce.len(), 32, "{nonce}");
    assert!(
        html.contains(&format!("<script nonce=\"{nonce}\">")),
        "{html}"
    );
    assert!(
        html.contains(BRIDGE_SCRIPT),
        "the bridge is not in the chapter as it is"
    );
    assert_eq!(html.matches("<script").count(), 1, "{html}");
    assert_eq!(html.matches("nonce=").count(), 1, "{html}");
    let csp = header(&chapter, "content-security-policy");
    for wanted in [
        "default-src 'none'",
        "script-src 'nonce-",
        "connect-src 'none'",
        "img-src 'self' data: blob:",
        "style-src 'self' 'unsafe-inline'",
        "font-src 'self' data:",
        "frame-ancestors http://tauri.localhost",
        "base-uri 'none'",
    ] {
        assert!(csp.contains(wanted), "{wanted:?} is missing from {csp}");
    }
    assert!(!csp.contains("frame-ancestors *"), "{csp}");
    // The one source of scripts is the nonce, alone.
    assert!(
        csp.contains(&format!("script-src 'nonce-{nonce}';")),
        "{csp}"
    );

    // Every rendering has a nonce of its own.
    let again = host.get(&book_id, "OEBPS/Text/ch1.xhtml");
    assert_ne!(nonce_of(&again), nonce);
    let other = host.get(&book_id, "OEBPS/text/Ch2.XHTML#note");
    assert_ne!(nonce_of(&other), nonce);
    assert_eq!(
        header(&other, "content-security-policy"),
        csp.replace(&nonce, &nonce_of(&other))
    );
}

#[test]
fn resources_come_back_sanitized_or_as_they_are_stored() {
    let host = Host::new();
    let path = host.write_book("book.epub", rich_book());
    let (book_id, _) = host.open(&path);

    // A picture: as stored, under its type, kept for an hour, never sniffed.
    let picture = host.get(&book_id, "OEBPS/Images/fig.png");
    assert_eq!(picture.status(), 200);
    assert_eq!(header(&picture, "content-type"), "image/png");
    assert_eq!(header(&picture, "cache-control"), "private, max-age=3600");
    assert_eq!(header(&picture, "x-content-type-options"), "nosniff");
    assert_eq!(picture.body(), PNG);

    // A font, by its extension.
    let font = host.get(&book_id, "OEBPS/Fonts/x.woff2");
    assert_eq!(header(&font, "content-type"), "font/woff2");
    assert_eq!(font.body(), FONT);

    // A stylesheet: the remote imports and pictures are gone, the relative ones stay.
    let css = host.get(&book_id, "OEBPS/Styles/main.css");
    assert_eq!(css.status(), 200);
    assert_eq!(header(&css, "content-type"), "text/css; charset=utf-8");
    let css = text_of(&css);
    assert!(!css.contains("evil.example"), "{css}");
    assert!(
        css.contains("url(\"../Images/fig.png\")") && css.contains("x.woff2"),
        "{css}"
    );

    // A vector image: safe to show, whoever looks at it.
    let svg = host.get(&book_id, "OEBPS/Images/diagram.svg");
    assert_eq!(svg.status(), 200);
    assert_eq!(header(&svg, "content-type"), "image/svg+xml");
    assert!(header(&svg, "content-security-policy").contains("sandbox"));
    let svg = text_of(&svg);
    assert!(svg.contains("<circle") && svg.contains("<rect"), "{svg}");
    for gone in ["<script", "onload", "javascript:"] {
        assert!(
            !svg.to_ascii_lowercase().contains(gone),
            "{gone:?} survived in {svg}"
        );
    }

    // A page outside the spine: sanitized, and without the bridge.
    let aside = host.get(&book_id, "OEBPS/Text/aside.xhtml");
    assert_eq!(aside.status(), 200);
    let aside = text_of(&aside);
    assert!(
        aside.contains("outside the spine") && !aside.contains("<script"),
        "{aside}"
    );

    // Text: served as text, never as a page.
    let text = host.get(&book_id, "OEBPS/private.txt");
    assert_eq!(header(&text, "content-type"), "text/plain");
    assert!(header(&text, "content-security-policy").contains("sandbox"));

    // Every one of them is framed where a chapter may be framed, and says what it is.
    for path in [
        "OEBPS/Images/fig.png",
        "OEBPS/Styles/main.css",
        "OEBPS/Fonts/x.woff2",
    ] {
        let response = host.get(&book_id, path);
        assert_eq!(header(&response, "x-content-type-options"), "nosniff");
        let csp = header(&response, "content-security-policy");
        assert!(
            csp.contains("frame-ancestors http://tauri.localhost") && !csp.contains("*"),
            "{csp}"
        );
    }
}

#[test]
fn what_is_not_open_or_not_in_the_book_is_not_served() {
    let host = Host::new();
    let path = host.write_book("book.epub", rich_book());
    let (book_id, _) = host.open(&path);
    let stranger = "0123456789abcdef".repeat(4);
    let host_state = host.window.state::<state::AppState>();
    let windows = if cfg!(windows) {
        "http://"
    } else {
        "inkline://"
    };
    let ask = |window: &str, uri: &str| protocol::respond(&host_state, window, uri);

    // A book without a tab, though its id is well formed.
    let response = ask(
        MAIN_WINDOW,
        &format!("{windows}inkline.localhost/book/{stranger}/raw/OEBPS/Text/ch1.xhtml"),
    );
    assert_eq!(response.status(), 404);
    // Another window of the app.
    let response = ask(
        "about",
        &format!("{windows}inkline.localhost/book/{book_id}/raw/OEBPS/Text/ch1.xhtml"),
    );
    assert_eq!(response.status(), 403);
    assert_eq!(text_of(&response), "only the main window loads books");
    // No book at all, a malformed id, another host, another scheme, another route, no path,
    // a climb out of the book, a NUL byte.
    for uri in [
        format!("{windows}inkline.localhost/book/x/raw/OEBPS/Text/ch1.xhtml"),
        format!("{windows}inkline.localhost/book/{book_id}/OEBPS/Text/ch1.xhtml"),
        format!("{windows}inkline.localhost/book/{book_id}/raw/"),
        format!("{windows}inkline.localhost/book/{book_id}/raw/OEBPS/../../private.txt"),
        format!("{windows}inkline.localhost/book/{book_id}/raw/../private.txt"),
        format!("{windows}inkline.localhost/book/{book_id}/raw/OEBPS/Text/ch1.xhtml%00.xhtml"),
        format!("{windows}evil.localhost/book/{book_id}/raw/OEBPS/Text/ch1.xhtml"),
        format!("https://example.com/book/{book_id}/raw/OEBPS/Text/ch1.xhtml"),
        "inkline://localhost/book".to_owned(),
        "not a url".to_owned(),
    ] {
        let response = ask(MAIN_WINDOW, &uri);
        assert_eq!(response.status(), 400, "{uri}");
        assert_eq!(text_of(&response), "bad address");
    }
    // An address inside the book that holds nothing: 404, not an error.
    for path in [
        "OEBPS/Text/nope.xhtml",
        "/etc/passwd",
        "%E4%B8%AD%E6%96%87.xhtml",
    ] {
        let response = host.get(&book_id, path);
        assert_eq!(response.status(), 404, "{path}: {}", text_of(&response));
        assert_eq!(text_of(&response), "no such resource");
    }
    // The OPF and the container are files like any other, but not of a type that is served.
    let response = host.get(&book_id, "META-INF/container.xml");
    assert_eq!(response.status(), 200, "served as octets, never as a page");
    assert_eq!(
        header(&response, "content-type"),
        "application/octet-stream"
    );
    assert!(header(&response, "content-security-policy").contains("sandbox"));

    // Removed from the library: closed to the protocol, and gone (even when removed by prefix).
    host.ok("cmd_remove_book", json!({ "bookId": &book_id[..8] }));
    assert!(
        host.window
            .state::<state::AppState>()
            .session(&book_id)
            .is_none()
    );
    let response = ask(
        MAIN_WINDOW,
        &format!("{windows}inkline.localhost/book/{book_id}/raw/OEBPS/Text/ch1.xhtml"),
    );
    assert_eq!(response.status(), 404);
    assert_eq!(
        host.ok("cmd_list_library", json!({}))
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(path.exists(), "the file is never touched");
}

#[test]
fn the_commands_do_what_the_contract_says() {
    let host = Host::new();
    let path = host.write_book("book.epub", rich_book());
    host.write_book("plain.epub", plain_book());

    // Nothing is open: no tabs, the default settings.
    assert_eq!(
        host.ok("cmd_get_workspace_tabs", json!({})),
        json!({ "tabs": [], "active_book_id": null })
    );
    let settings = host.ok("cmd_get_settings", json!({}));
    assert_eq!(settings["theme"], "dark");
    assert_eq!(settings["layout_mode"], "scrolled");

    // Open, by file and by a prefix of the id.
    let (book_id, _) = host.open(&path);
    let again = host.ok("cmd_open_book_by_id", json!({ "bookId": &book_id[..8] }));
    assert_eq!(again["detail"]["summary"]["book_id"], book_id);
    assert_eq!(
        again["protocol_origin"],
        if cfg!(windows) {
            "http://inkline.localhost"
        } else {
            "inkline://localhost"
        }
    );
    assert_eq!(
        host.fails("cmd_open_book_by_id", json!({ "bookId": "abcdef" })),
        "book_not_found"
    );

    let library = host.ok("cmd_list_library", json!({ "query": null }));
    assert_eq!(library.as_array().unwrap().len(), 1);
    assert_eq!(library[0]["book_id"], book_id);
    assert_eq!(
        host.ok("cmd_list_library", json!({ "query": "Bryant" }))[0]["book_id"],
        book_id
    );
    assert_eq!(
        host.ok("cmd_list_library", json!({ "query": "没有" })),
        json!([])
    );

    // Index, search, progress.
    let stats = host.ok("cmd_ensure_indexed", json!({ "bookId": book_id }));
    assert_eq!(
        (stats["chapters_indexed"].as_u64(), stats["book_id"].clone()),
        (Some(2), json!(book_id))
    );
    let hits = host.ok(
        "cmd_search_book",
        json!({ "bookId": book_id, "query": "加上下", "limit": null }),
    );
    assert_eq!(
        (
            hits[0]["spine_index"].as_u64(),
            hits[0]["char_offset"].as_u64()
        ),
        (Some(0), Some(17))
    );
    assert_eq!(
        host.ok(
            "cmd_search_book",
            json!({ "bookId": book_id, "query": "x", "limit": 0 })
        ),
        json!([])
    );
    let progress = host.ok(
        "cmd_save_progress",
        json!({ "input": { "book_id": book_id, "spine_index": 1, "char_offset": 0, "scroll_ratio": 0.5 } }),
    );
    assert_eq!(progress["spine_index"], 1);
    assert!(
        progress["overall_percent"].as_f64().unwrap() > 50.0,
        "{progress}"
    );

    // Bookmarks.
    let bookmark = host.ok(
        "cmd_add_bookmark",
        json!({ "input": { "book_id": book_id, "spine_index": 0, "char_offset": 17, "label": "here" } }),
    );
    assert!(
        bookmark["excerpt"].as_str().unwrap().contains("加上下"),
        "{bookmark}"
    );
    assert_eq!(
        host.ok("cmd_list_bookmarks", json!({ "bookId": book_id }))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    host.ok(
        "cmd_delete_bookmark",
        json!({ "bookmarkId": bookmark["id"] }),
    );
    assert_eq!(
        host.ok("cmd_list_bookmarks", json!({ "bookId": book_id })),
        json!([])
    );
    assert_eq!(
        host.fails(
            "cmd_delete_bookmark",
            json!({ "bookmarkId": "00000000-0000-4000-8000-000000000000" })
        ),
        "invalid_argument"
    );

    // Annotations, anchored on the offsets the text contract gives.
    let annotation = host.ok(
        "cmd_add_annotation",
        json!({ "input": {
            "book_id": book_id, "spine_index": 0, "start_char": 17, "end_char": 20,
            "quote_exact": "加上下", "quote_prefix": "信息就是位", "quote_suffix": "文。",
            "color": "rose", "note": "重点",
        } }),
    );
    assert_eq!(
        (
            annotation["start_char"].as_u64(),
            annotation["end_char"].as_u64()
        ),
        (Some(17), Some(20))
    );
    let edited = host.ok(
        "cmd_update_annotation",
        json!({ "input": { "id": annotation["id"], "color": "blue", "note": null } }),
    );
    assert_eq!(edited["color"], "blue");
    assert_eq!(
        host.ok(
            "cmd_list_annotations",
            json!({ "bookId": book_id, "spineIndex": 1 })
        ),
        json!([])
    );
    assert_eq!(
        host.ok(
            "cmd_list_annotations",
            json!({ "bookId": book_id, "spineIndex": null })
        )
        .as_array()
        .unwrap()
        .len(),
        1
    );
    let markdown = host.ok(
        "cmd_export_annotations_markdown",
        json!({ "bookId": book_id }),
    );
    assert!(
        markdown.as_str().unwrap().contains("# 深入理解计算机系统"),
        "{markdown}"
    );
    host.ok(
        "cmd_delete_annotation",
        json!({ "annotationId": annotation["id"] }),
    );
    assert_eq!(
        host.ok(
            "cmd_list_annotations",
            json!({ "bookId": book_id, "spineIndex": null })
        ),
        json!([])
    );

    // Settings and the workspace are kept.
    let changed = json!({
        "theme": "sepia", "font_family": "mono", "font_size_px": 21,
        "line_height": 1.5, "max_width_ch": 40, "layout_mode": "paginated",
    });
    host.ok("cmd_save_settings", json!({ "settings": changed }));
    assert_eq!(host.ok("cmd_get_settings", json!({})), changed);
    assert_eq!(
        host.fails(
            "cmd_save_settings",
            json!({ "settings": { "theme": "dark", "font_family": "serif", "font_size_px": 400, "line_height": 1.75, "max_width_ch": 68, "layout_mode": "scrolled" } })
        ),
        "invalid_argument"
    );
    let workspace = json!({ "tabs": [{ "book_id": book_id, "spine_index": 1, "char_offset": 3 }], "active_book_id": book_id });
    host.ok("cmd_save_workspace_tabs", json!({ "state": workspace }));
    assert_eq!(host.ok("cmd_get_workspace_tabs", json!({})), workspace);

    // cmd_protocol_origin reports the platform origin without opening any book.
    assert_eq!(
        host.ok("cmd_protocol_origin", json!({})),
        json!(if cfg!(windows) {
            "http://inkline.localhost"
        } else {
            "inkline://localhost"
        })
    );

    // Failures come back typed, with a code and nothing else.
    assert_eq!(
        host.fails(
            "cmd_open_book",
            json!({ "path": host.files.join("missing.epub") })
        ),
        "file_not_found"
    );
}

#[test]
fn notes_are_written_to_a_file_but_never_over_a_book() {
    let host = Host::new();
    let book = host.write_book("book.epub", rich_book());
    let before = std::fs::read(&book).unwrap();
    let (book_id, _) = host.open(&book);

    // Whatever path the UI sends, a book is not written to.
    for path in [book.clone(), host.files.join("OTHER.EPUB")] {
        assert_eq!(
            host.fails(
                "cmd_export_annotations_markdown_to",
                json!({ "bookId": book_id, "path": path })
            ),
            "invalid_argument"
        );
    }
    assert!(!host.files.join("OTHER.EPUB").exists());
    assert_eq!(std::fs::read(&book).unwrap(), before);

    let notes = host.files.join("notes.md");
    let written = host.ok(
        "cmd_export_annotations_markdown_to",
        json!({ "bookId": book_id, "path": notes }),
    );
    assert_eq!(written, json!(notes));
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "# 深入理解计算机系统\n"
    );
    assert_eq!(
        std::fs::read(&book).unwrap(),
        before,
        "the book is never touched"
    );
}

#[test]
fn a_chapter_is_framed_by_the_window_that_shows_it_and_by_nothing_else() {
    use state::app_origin;
    // While developing, the window is the development server.
    assert_eq!(
        app_origin(Some("http://localhost:1420/")),
        "http://localhost:1420"
    );
    assert_eq!(
        app_origin(Some("http://localhost:1420/index.html?x#y")),
        "http://localhost:1420"
    );
    // In a release it is the app's own origin, whatever was configured.
    let release = app_origin(None);
    assert_eq!(
        release,
        if cfg!(windows) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        }
    );
    assert_eq!(
        app_origin(Some("http://localhost:1420/")),
        "http://localhost:1420"
    );

    for (framed_by, wanted) in [
        (
            "http://tauri.localhost",
            "frame-ancestors http://tauri.localhost;",
        ),
        ("tauri://localhost", "frame-ancestors tauri://localhost;"),
        (
            "http://localhost:1420",
            "frame-ancestors http://localhost:1420;",
        ),
        ("", "frame-ancestors 'none';"),
        ("*", "frame-ancestors 'none';"),
        ("http://tauri.localhost *", "frame-ancestors 'none';"),
        (
            "http://tauri.localhost; script-src *",
            "frame-ancestors 'none';",
        ),
    ] {
        let policy = protocol::chapter_policy("0123456789abcdef0123456789abcdef", framed_by);
        assert!(policy.contains(wanted), "{framed_by:?}: {policy}");
        assert!(!policy.contains("frame-ancestors *"), "{policy}");
    }
}

#[test]
fn a_book_whose_epub_file_was_deleted_can_still_be_removed_and_its_session_cleared() {
    let host = Host::new();
    let path = host.write_book("gone.epub", plain_book());
    let (book_id, _) = host.open(&path);
    assert!(
        host.window
            .state::<state::AppState>()
            .session(&book_id)
            .is_some()
    );

    // Delete the underlying .epub from disk: removing the zombie entry must still succeed
    // via SQLite resolution alone and clear the in-memory session cache.
    std::fs::remove_file(&path).unwrap();
    assert!(!path.exists());

    host.ok("cmd_remove_book", json!({ "bookId": &book_id[..8] }));
    assert!(
        host.window
            .state::<state::AppState>()
            .session(&book_id)
            .is_none(),
        "session must be cleared even after prefix removal of a deleted book"
    );
    assert_eq!(host.ok("cmd_list_library", json!({})), json!([]));
}

#[test]
fn non_chapter_assets_with_hash_in_filename_and_svg_covers_are_served_correctly() {
    const SVG_COVER: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\">\
        <script>evil()</script><rect width=\"10\" height=\"10\"/></svg>";
    const HASH_PNG: &[u8] = b"\x89PNG\r\n\x1a\nHASH-FILE-BYTES";

    let host = Host::new();
    let path = host.write_book(
        "special.epub",
        EpubBuilder::epub3()
            .title("Special Assets")
            .chapter("c1", "text/ch1.xhtml", "<p>body</p>")
            .item("hash_fig", "Images/fig#1.png", "image/png", "", HASH_PNG)
            .item(
                "svg_cover",
                "Images/cover.svg",
                "image/svg+xml",
                "cover-image",
                SVG_COVER,
            ),
    );
    let (book_id, _) = host.open(&path);

    // M4-05: percent-encoded `#` in an image filename must decode once and hit the ZIP entry.
    let response = host.get(&book_id, "OEBPS/Images/fig%231.png");
    assert_eq!(response.status(), 200, "fig%231.png should return 200 OK");
    assert_eq!(header(&response, "content-type"), "image/png");
    assert_eq!(response.body(), HASH_PNG);

    // V2-04: `/cover/{book_id}` serves sanitized SVG cover with `image/svg+xml`, sandbox CSP
    // and 24h cache.
    let host_state = host.window.state::<state::AppState>();
    let prefix = if cfg!(windows) {
        "http://inkline.localhost"
    } else {
        "inkline://localhost"
    };
    let svg_cover = protocol::respond(
        &host_state,
        MAIN_WINDOW,
        &format!("{prefix}/cover/{book_id}"),
    );
    assert_eq!(svg_cover.status(), 200);
    assert_eq!(header(&svg_cover, "content-type"), "image/svg+xml");
    assert_eq!(header(&svg_cover, "x-content-type-options"), "nosniff");
    assert_eq!(
        header(&svg_cover, "cache-control"),
        "private, max-age=86400"
    );
    assert!(header(&svg_cover, "content-security-policy").contains("sandbox"));
    let svg_text = text_of(&svg_cover);
    assert!(svg_text.contains("<rect"), "{svg_text}");
    assert!(
        !svg_text.contains("<script") && !svg_text.contains("onload"),
        "{svg_text}"
    );

    // V2-04: all 5 `/cover/{book_id}` scenarios (JPEG 200 + cache, SVG above, no-cover 404,
    // invalid id 400, non-main window 403).
    let jpeg_path = host.write_book(
        "jpeg_cover.epub",
        EpubBuilder::epub3()
            .title("JPEG Cover")
            .chapter("c1", "text/ch1.xhtml", "<p>body</p>")
            .item(
                "cover",
                "Images/cover.jpg",
                "image/jpeg",
                "cover-image",
                JPEG,
            ),
    );
    let (jpeg_id, _) = host.open(&jpeg_path);
    let jpeg_res = protocol::respond(
        &host_state,
        MAIN_WINDOW,
        &format!("{prefix}/cover/{jpeg_id}"),
    );
    assert_eq!(jpeg_res.status(), 200);
    assert_eq!(header(&jpeg_res, "content-type"), "image/jpeg");
    assert_eq!(header(&jpeg_res, "x-content-type-options"), "nosniff");
    assert_eq!(header(&jpeg_res, "cache-control"), "private, max-age=86400");
    assert!(header(&jpeg_res, "content-security-policy").contains("sandbox"));
    assert_eq!(jpeg_res.body(), JPEG);

    let no_cover_path = host.write_book("no_cover.epub", plain_book());
    let (no_cover_id, _) = host.open(&no_cover_path);
    let missing_res = protocol::respond(
        &host_state,
        MAIN_WINDOW,
        &format!("{prefix}/cover/{no_cover_id}"),
    );
    assert_eq!(missing_res.status(), 404);

    let bad_id_res = protocol::respond(
        &host_state,
        MAIN_WINDOW,
        &format!("{prefix}/cover/not-a-sha256"),
    );
    assert_eq!(bad_id_res.status(), 400);

    let other_window_res = protocol::respond(
        &host_state,
        "other-window",
        &format!("{prefix}/cover/{jpeg_id}"),
    );
    assert_eq!(other_window_res.status(), 403);
}

#[test]
fn launch_args_filter_epub_files_and_cmd_take_launch_files_drains_once() {
    use super::launch;

    // Argument filtering: keeps .epub (case-insensitive) in order, drops flags & other files.
    let from_env = launch::epub_paths_from_args([
        "--flag",
        "readme.txt",
        "books/first.epub",
        "notes.md",
        "C:\\Books\\SECOND.EPUB",
    ]);
    assert_eq!(from_env, vec!["books/first.epub", "C:\\Books\\SECOND.EPUB"]);

    // Single-instance forwarded args resolve relative paths against the second process's cwd.
    let cwd = std::env::temp_dir().join("inkline-cwd");
    let resolved = launch::resolve_with_cwd("book.epub", &cwd.to_string_lossy());
    assert_eq!(
        launch::epub_paths_from_args([resolved]),
        vec![cwd.join("book.epub").to_string_lossy().into_owned()]
    );
    let abs = cwd.join("already-abs.epub");
    let abs_resolved = launch::resolve_with_cwd(&abs.to_string_lossy(), &cwd.to_string_lossy());
    assert_eq!(
        launch::epub_paths_from_args([abs_resolved]),
        vec![abs.to_string_lossy().into_owned()]
    );

    // cmd_take_launch_files hands over the queued paths once and empties the queue.
    let host = Host::with_launch_files(vec![
        "/books/one.epub".to_owned(),
        "/books/two.epub".to_owned(),
    ]);
    assert_eq!(
        host.ok("cmd_take_launch_files", json!({})),
        json!(["/books/one.epub", "/books/two.epub"])
    );
    assert_eq!(host.ok("cmd_take_launch_files", json!({})), json!([]));
}
