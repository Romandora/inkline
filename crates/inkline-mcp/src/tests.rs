//! The server over a library of one book, in memory: the protocol, the tools and the limits.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Cursor;
use std::path::PathBuf;

use inkline_core::testutil::{EpubBuilder, TocSrc};
use inkline_ops::InklineApp;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::tools::{DEFAULT_CHAPTER_CHARS, MAX_CHAPTER_CHARS};
use super::{MAX_LINE_BYTES, McpServer, NEWEST_PROTOCOL_VERSION, OLDEST_PROTOCOL_VERSION, serve};

/// The first chapter of the sample book, as its plain text.
const CHAPTER_ONE: &str = "系统架构设计是一门艺术。\nThe Quick Brown Fox jumps over the lazy dog.";

const INVALID_PARAMS: i64 = -32602;

/// The JSON-RPC error codes, for the assertions.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;

/// A data directory that holds one opened book. A new application and server are made for
/// each test from the same database.
struct Library {
    _dir: TempDir,
    path: PathBuf,
    book_id: String,
}

impl Library {
    fn new() -> Self {
        Self::with_books(sample_book(), Vec::new())
    }

    /// Adds `extra` books next to the sample one.
    fn with_books(sample: EpubBuilder, extra: Vec<EpubBuilder>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = InklineApp::open_at(dir.path().join("data")).unwrap();
        for (index, book) in extra.into_iter().enumerate() {
            let path = dir.path().join(format!("extra-{index}.epub"));
            std::fs::write(&path, book.build()).unwrap();
            app.open_book(&path).unwrap();
        }
        let path = dir.path().join("book.epub");
        std::fs::write(&path, sample.build()).unwrap();
        let book_id = app.open_book(&path).unwrap().summary.book_id;
        Self {
            _dir: dir,
            path,
            book_id,
        }
    }

    fn server(&self) -> McpServer {
        McpServer::new(self.app())
    }

    fn app(&self) -> InklineApp {
        InklineApp::open_at(self._dir.path().join("data")).unwrap()
    }
}

fn sample_book() -> EpubBuilder {
    EpubBuilder::epub3()
        .title("设计数据密集型应用")
        .author("Martin Kleppmann")
        .chapter(
            "c1",
            "text/ch1.xhtml",
            "<p>系统架构设计是一门艺术。</p><p>The Quick Brown Fox jumps over the lazy dog.</p>",
        )
        .chapter(
            "c2",
            "text/ch2.xhtml",
            "<h1>第二章 存储与检索</h1><p>SQLite 的 WAL 模式让读写互不阻塞。</p>",
        )
        .nav(&[
            TocSrc::leaf("数据系统的基石", "text/ch1.xhtml"),
            TocSrc::leaf("存储与检索", "text/ch2.xhtml"),
        ])
}

/// Sends a request and returns the whole response object.
fn rpc(server: &McpServer, id: u64, method: &str, params: Value) -> Value {
    let line =
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
    let response = server.answer(&line).expect("a request is answered");
    assert!(!response.contains('\n'), "a response is one line");
    let reply: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(reply["jsonrpc"], "2.0");
    assert_eq!(reply["id"], id);
    reply
}

/// Agrees on a protocol version, as a client does before anything else.
fn negotiate(server: &McpServer, version: &str) {
    let reply = rpc(
        server,
        1,
        "initialize",
        json!({ "protocolVersion": version, "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
    );
    assert_eq!(reply["result"]["protocolVersion"], version);
}

/// Calls a tool and returns the whole response object.
fn call(server: &McpServer, name: &str, arguments: Value) -> Value {
    rpc(
        server,
        100,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
}

/// Calls `book_read_chapter` on a book with the given arguments; the chapter is the first
/// one unless the arguments name another.
fn read_chapter(server: &McpServer, book_id: &str, arguments: Value) -> Value {
    let mut arguments = arguments;
    arguments["book_id"] = json!(book_id);
    if arguments["spine_index"].is_null() {
        arguments["spine_index"] = json!(0);
    }
    call(server, "book_read_chapter", arguments)
}

#[test]
fn initialize_agrees_on_a_protocol_version() {
    let library = Library::new();
    let server = library.server();
    for version in ["2024-11-05", "2025-03-26", "2025-06-18"] {
        negotiate(&server, version);
        let reply = rpc(
            &server,
            1,
            "initialize",
            json!({ "protocolVersion": version }),
        );
        assert_eq!(reply["result"]["serverInfo"]["name"], "inkline");
        assert_eq!(
            reply["result"]["capabilities"]["tools"]["listChanged"],
            false
        );
    }
    // A version this server does not know: an older client is offered the oldest one, a newer
    // client the newest one.
    for (asked, agreed) in [
        ("2023-06-01", OLDEST_PROTOCOL_VERSION),
        ("2030-01-01", NEWEST_PROTOCOL_VERSION),
    ] {
        let reply = rpc(
            &server,
            1,
            "initialize",
            json!({ "protocolVersion": asked }),
        );
        assert_eq!(reply["result"]["protocolVersion"], agreed);
    }
    let reply = rpc(&server, 1, "initialize", json!({}));
    assert_eq!(reply["result"]["protocolVersion"], NEWEST_PROTOCOL_VERSION);
    let reply = rpc(&server, 1, "initialize", json!({ "protocolVersion": 2024 }));
    assert_eq!(reply["error"]["code"], INVALID_PARAMS);
}

#[test]
fn the_eight_tools_are_listed_as_the_contract_names_them() {
    let library = Library::new();
    let reply = rpc(&library.server(), 1, "tools/list", json!({}));
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "library_list",
            "book_open_or_info",
            "book_toc",
            "book_read_chapter",
            "book_search",
            "book_annotations_list",
            "book_annotation_add",
            "book_export_notes",
        ]
    );
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
    }
    let schema_of =
        |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"].clone();
    assert_eq!(schema_of("library_list")["required"], Value::Null);
    assert_eq!(schema_of("book_open_or_info")["required"], Value::Null);
    assert_eq!(schema_of("book_toc")["required"], json!(["book_id"]));
    assert_eq!(
        schema_of("book_read_chapter")["required"],
        json!(["book_id", "spine_index"])
    );
    assert_eq!(
        schema_of("book_read_chapter")["properties"]["max_chars"]["maximum"],
        MAX_CHAPTER_CHARS
    );
    assert_eq!(schema_of("book_search")["required"], json!(["query"]));
    assert_eq!(
        schema_of("book_annotation_add")["required"],
        json!(["book_id", "spine_index", "quote_exact"])
    );
    assert_eq!(
        schema_of("book_export_notes")["required"],
        json!(["book_id"])
    );
}

#[test]
fn every_tool_answers_from_the_library() {
    let library = Library::new();
    let server = library.server();
    let book_id = library.book_id.as_str();
    // The client's first words after `initialize` are a notification: nothing is answered.
    assert_eq!(
        server.answer(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        None
    );
    negotiate(&server, "2025-06-18");

    let none = call(&server, "library_list", json!({ "query": "没有这本书" }))["result"].clone();
    assert_eq!(none["structuredContent"], json!({ "books": [] }));
    let listed = call(&server, "library_list", json!({}))["result"].clone();
    assert_eq!(listed["structuredContent"]["books"][0]["book_id"], book_id);
    assert_eq!(listed["content"][0]["type"], "text");

    // By id — a prefix is enough — and by file.
    let info = call(
        &server,
        "book_open_or_info",
        json!({ "book_id": &book_id[..8] }),
    )["result"]
        .clone();
    assert_eq!(
        info["structuredContent"]["summary"]["title"],
        "设计数据密集型应用"
    );
    assert_eq!(info["structuredContent"]["summary"]["spine_count"], 2);
    assert_eq!(
        info["structuredContent"]["progress"]["overall_percent"],
        0.0
    );
    let by_file = call(
        &server,
        "book_open_or_info",
        json!({ "file_path": library.path }),
    )["result"]
        .clone();
    assert_eq!(by_file["structuredContent"]["summary"]["book_id"], book_id);

    let toc = call(&server, "book_toc", json!({ "book_id": book_id }))["result"].clone();
    let entries = toc["structuredContent"]["toc"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        (
            entries[1]["label"].as_str(),
            entries[1]["spine_index"].as_u64()
        ),
        (Some("存储与检索"), Some(1))
    );

    // A slice of a chapter: where it is first, then the text itself.
    let page = read_chapter(&server, book_id, json!({ "max_chars": 10 }))["result"].clone();
    assert_eq!(page["isError"], Value::Null);
    assert_eq!(page["structuredContent"]["has_more"], true);
    assert_eq!(page["structuredContent"]["next_offset"], 10);
    let text = page["structuredContent"]["text"].as_str().unwrap();
    assert_eq!(text, CHAPTER_ONE.chars().take(10).collect::<String>());
    let about: Value = serde_json::from_str(page["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(about["next_offset"], 10);
    assert_eq!(about["chapter_title"], "数据系统的基石");
    assert_eq!(page["content"][1]["text"], text);
    let rest = read_chapter(
        &server,
        book_id,
        json!({ "offset": 10, "format": "markdown" }),
    )["result"]
        .clone();
    assert_eq!(rest["structuredContent"]["has_more"], false);
    assert_eq!(rest["structuredContent"]["next_offset"], Value::Null);
    assert_eq!(rest["structuredContent"]["offset"], 10);

    let search = call(
        &server,
        "book_search",
        json!({ "query": "架构", "book_id": book_id }),
    )["result"]
        .clone();
    assert_eq!(search["structuredContent"]["hits"][0]["spine_index"], 0);
    assert_eq!(search["structuredContent"]["hits"][0]["char_offset"], 2);
    let everywhere = call(&server, "book_search", json!({ "query": "SQLite" }))["result"].clone();
    assert_eq!(everywhere["structuredContent"]["hits"][0]["spine_index"], 1);

    assert_eq!(
        call(
            &server,
            "book_annotations_list",
            json!({ "book_id": book_id })
        )["result"]["structuredContent"],
        json!({ "annotations": [] })
    );
    let added = call(
        &server,
        "book_annotation_add",
        json!({
            "book_id": book_id,
            "spine_index": 0,
            "quote_exact": "Quick Brown Fox",
            "note": "经典例句",
            "color": "rose",
        }),
    )["result"]
        .clone();
    let annotation = &added["structuredContent"]["annotation"];
    let start = CHAPTER_ONE[..CHAPTER_ONE.find("Quick").unwrap()]
        .chars()
        .count();
    assert_eq!(annotation["start_char"], start);
    assert_eq!(annotation["quote_exact"], "Quick Brown Fox");
    assert_eq!(
        (annotation["color"].as_str(), annotation["note"].as_str()),
        (Some("rose"), Some("经典例句"))
    );
    let other_chapter = call(
        &server,
        "book_annotations_list",
        json!({ "book_id": book_id, "spine_index": 1 }),
    )["result"]
        .clone();
    assert_eq!(
        other_chapter["structuredContent"]["annotations"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let listed = call(
        &server,
        "book_annotations_list",
        json!({ "book_id": book_id }),
    )["result"]
        .clone();
    assert_eq!(
        listed["structuredContent"]["annotations"][0]["id"],
        annotation["id"]
    );
    let notes = call(&server, "book_export_notes", json!({ "book_id": book_id }))["result"].clone();
    let markdown = notes["content"][0]["text"].as_str().unwrap();
    assert!(
        markdown.contains("> Quick Brown Fox\n\n经典例句"),
        "{markdown}"
    );
    assert_eq!(notes["structuredContent"]["markdown"], markdown);
}

#[test]
fn answers_stay_within_their_limits() {
    // One chapter far longer than any slice, and other books so that `library_list` has
    // something to cut down.
    let paragraph = "<p>这是一段用来测试分页上限的文字，重复很多次也不会改变结论。</p>";
    let long = EpubBuilder::epub3()
        .title("长书")
        .chapter("c1", "text/c1.xhtml", &paragraph.repeat(1500))
        .chapter("c2", "text/c2.xhtml", "<p>短</p>");
    let extra: Vec<EpubBuilder> = (0..130)
        .map(|index| {
            EpubBuilder::epub3()
                .title(&format!("别的书 {index}"))
                .chapter("c", "c.xhtml", "<p>x</p>")
        })
        .collect();
    let library = Library::with_books(long, extra);
    let server = library.server();
    negotiate(&server, "2025-06-18");
    let book_id = library.book_id.as_str();

    let total = read_chapter(&server, book_id, json!({ "max_chars": 1 }))["result"]
        ["structuredContent"]["total_chars"]
        .as_u64()
        .unwrap() as usize;
    assert!(total > MAX_CHAPTER_CHARS, "{total}");
    let default = read_chapter(&server, book_id, json!({}))["result"].clone();
    assert_eq!(
        default["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        DEFAULT_CHAPTER_CHARS
    );
    assert_eq!(
        default["structuredContent"]["next_offset"],
        DEFAULT_CHAPTER_CHARS
    );
    let capped = read_chapter(&server, book_id, json!({ "max_chars": 999_999 }))["result"].clone();
    assert_eq!(
        capped["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        MAX_CHAPTER_CHARS
    );
    assert_eq!(
        capped["structuredContent"]["next_offset"],
        MAX_CHAPTER_CHARS
    );
    // Walking on from where each slice ends reaches the end of the chapter exactly.
    let mut offset = 0;
    let mut slices = 0;
    while slices < 10 {
        let page = read_chapter(&server, book_id, json!({ "offset": offset }))["result"].clone();
        slices += 1;
        let length = page["structuredContent"]["text"]
            .as_str()
            .unwrap()
            .chars()
            .count();
        if page["structuredContent"]["has_more"] == false {
            assert_eq!(offset + length, total);
            break;
        }
        offset = page["structuredContent"]["next_offset"].as_u64().unwrap() as usize;
    }
    assert_eq!(slices, 4, "12000 + 12000 + 12000 + the rest");

    let hits = call(
        &server,
        "book_search",
        json!({ "query": "重复", "limit": 999_999 }),
    )["result"]["structuredContent"]["hits"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(hits, 50);
    let default_hits = call(&server, "book_search", json!({ "query": "重复" }))["result"]
        ["structuredContent"]["hits"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(default_hits, 10);
    let books = call(&server, "library_list", json!({ "limit": 999_999 }))["result"]
        ["structuredContent"]["books"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(books, 100);
    let default_books =
        call(&server, "library_list", json!({}))["result"]["structuredContent"]["books"]
            .as_array()
            .unwrap()
            .len();
    assert_eq!(default_books, 20);
}

#[test]
fn calls_that_do_not_make_sense_are_rejected_before_anything_runs() {
    let library = Library::new();
    let server = library.server();
    let book_id = library.book_id.as_str();
    for (name, arguments, complaint) in [
        ("book_toc", json!({}), "\"book_id\" is required"),
        (
            "book_toc",
            json!({ "book_id": 42 }),
            "\"book_id\" has to be a string",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id }),
            "\"spine_index\" is required",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id, "spine_index": "two" }),
            "\"spine_index\" has to be a non-negative integer",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id, "spine_index": -1 }),
            "\"spine_index\" has to be a non-negative integer",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id, "spine_index": 1.5 }),
            "\"spine_index\" has to be a non-negative integer",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id, "spine_index": 0, "max_chars": 0 }),
            "\"max_chars\" has to be at least 1",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id, "spine_index": 0, "offset": -5 }),
            "\"offset\" has to be a non-negative integer",
        ),
        (
            "book_read_chapter",
            json!({ "book_id": book_id, "spine_index": 0, "format": "html" }),
            "\"format\" has to be \"text\" or \"markdown\"",
        ),
        (
            "book_open_or_info",
            json!({}),
            "\"book_id\" or \"file_path\" is required",
        ),
        (
            "book_open_or_info",
            json!({ "book_id": "a", "file_path": "b" }),
            "not both",
        ),
        ("book_search", json!({}), "\"query\" is required"),
        (
            "book_search",
            json!({ "query": "x", "limit": 0 }),
            "\"limit\" has to be at least 1",
        ),
        (
            "book_annotation_add",
            json!({ "book_id": book_id, "spine_index": 0 }),
            "\"quote_exact\" is required",
        ),
        (
            "book_annotation_add",
            json!({ "book_id": book_id, "spine_index": 0, "quote_exact": "x", "color": "purple" }),
            "\"color\" has to be one of amber",
        ),
        ("no_such_tool", json!({}), "unknown tool: no_such_tool"),
    ] {
        let reply = call(&server, name, arguments);
        assert_eq!(reply["error"]["code"], INVALID_PARAMS, "{name}");
        assert!(reply.get("result").is_none(), "{name}");
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(message.contains(complaint), "{name}: {message}");
    }
    for (params, complaint) in [
        (json!({}), "\"name\" is required"),
        (json!({ "name": 7 }), "\"name\" has to be a string"),
        (json!({ "name": "ping" }), "unknown tool: ping"),
        (
            json!({ "name": "library_list", "arguments": [] }),
            "\"arguments\" has to be an object",
        ),
    ] {
        let reply = rpc(&server, 1, "tools/call", params);
        assert_eq!(reply["error"]["code"], INVALID_PARAMS);
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains(complaint)
        );
    }
}

#[test]
fn a_tool_that_fails_says_so_in_its_result() {
    let library = Library::new();
    let server = library.server();
    negotiate(&server, "2025-06-18");
    let book_id = library.book_id.as_str();

    let unknown = call(&server, "book_toc", json!({ "book_id": "000000" }));
    assert!(unknown.get("error").is_none(), "{unknown}");
    assert_eq!(unknown["result"]["isError"], true);
    assert_eq!(
        unknown["result"]["structuredContent"]["error"]["code"],
        "book_not_found"
    );
    assert!(
        unknown["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("book_not_found: "),
        "{unknown}"
    );
    let outside = read_chapter(&server, book_id, json!({ "spine_index": 9 }));
    assert_eq!(outside["result"]["isError"], true);
    assert_eq!(
        outside["result"]["structuredContent"]["error"]["code"],
        "chapter_out_of_bounds"
    );
    let absent = call(
        &server,
        "book_annotation_add",
        json!({ "book_id": book_id, "spine_index": 0, "quote_exact": "not in the chapter" }),
    );
    assert_eq!(absent["result"]["isError"], true);
    assert_eq!(
        absent["result"]["structuredContent"]["error"]["code"],
        "invalid_argument"
    );
    assert_eq!(
        call(
            &server,
            "book_annotations_list",
            json!({ "book_id": book_id })
        )["result"]["structuredContent"],
        json!({ "annotations": [] })
    );
}

#[test]
fn structured_content_follows_the_negotiated_version() {
    let library = Library::new();
    let server = library.server();
    let listed = || call(&server, "library_list", json!({}))["result"].clone();
    assert!(
        listed().get("structuredContent").is_none(),
        "before initialize"
    );
    for (asked, agreed, structured) in [
        ("2024-11-05", "2024-11-05", false),
        ("2025-03-26", "2025-03-26", false),
        ("2025-06-18", "2025-06-18", true),
        ("2030-01-01", "2025-06-18", true),
    ] {
        let reply = rpc(
            &server,
            1,
            "initialize",
            json!({ "protocolVersion": asked }),
        );
        assert_eq!(reply["result"]["protocolVersion"], agreed);
        let result = listed();
        assert_eq!(
            result.get("structuredContent").is_some(),
            structured,
            "{asked}"
        );
        assert!(result["content"].is_array());
    }
}

#[test]
fn what_is_not_a_request_is_answered_with_an_error_and_the_id_there_is() {
    let server = Library::new().server();
    let cases: &[(&str, i64, Value)] = &[
        ("", PARSE_ERROR, Value::Null),
        ("{not json", PARSE_ERROR, Value::Null),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"} {}"#,
            PARSE_ERROR,
            Value::Null,
        ),
        ("[]", INVALID_REQUEST, Value::Null),
        ("\"ping\"", INVALID_REQUEST, Value::Null),
        (r#"{"jsonrpc":"2.0"}"#, INVALID_REQUEST, Value::Null),
        (r#"{"jsonrpc":"2.0","id":5}"#, INVALID_REQUEST, json!(5)),
        (
            r#"{"jsonrpc":"1.0","id":6,"method":"ping"}"#,
            INVALID_REQUEST,
            json!(6),
        ),
        (
            r#"{"jsonrpc":"2.0","id":7,"method":42}"#,
            INVALID_REQUEST,
            json!(7),
        ),
        (
            r#"{"jsonrpc":"2.0","id":8,"method":"ping","params":[]}"#,
            INVALID_REQUEST,
            json!(8),
        ),
        (
            r#"{"jsonrpc":"2.0","id":9,"method":"no/such/method"}"#,
            METHOD_NOT_FOUND,
            json!(9),
        ),
    ];
    for (line, code, id) in cases {
        let response = server
            .answer(line)
            .unwrap_or_else(|| panic!("not answered: {line}"));
        let reply: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(reply["error"]["code"], *code, "{line}");
        assert_eq!(reply["id"], *id, "{line}");
        assert!(reply.get("result").is_none(), "{line}");
    }
    // Whatever id a request carries is the id of its answer.
    for id in [json!("abc"), json!(-3), json!(1.5)] {
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": "ping" }).to_string();
        let reply: Value = serde_json::from_str(&server.answer(&line).unwrap()).unwrap();
        assert_eq!(reply["id"], id);
        assert_eq!(reply["result"], json!({}));
    }
    // Notifications are not answered, known or not.
    for line in [
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#,
        r#"{"jsonrpc":"2.0","method":"nothing/known"}"#,
    ] {
        assert_eq!(server.answer(line), None, "{line}");
    }
}

#[test]
fn null_params_are_no_params_and_an_id_is_a_string_or_a_number() {
    let server = Library::new().server();
    // A client that has nothing to pass sends `params: null`, as often as it leaves the
    // member out: both are no parameters (M3-01).
    for (id, method) in [(1, "ping"), (2, "tools/list")] {
        let line =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": null }).to_string();
        let reply: Value = serde_json::from_str(&server.answer(&line).unwrap()).unwrap();
        assert_eq!(reply["id"], id, "{line}");
        assert!(reply.get("error").is_none(), "{line}: {reply}");
    }
    let listed = call(&server, "library_list", Value::Null);
    assert!(listed.get("error").is_none(), "{listed}");
    assert!(listed["result"]["content"].is_array(), "{listed}");
    for line in [
        r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":null}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":null}"#,
    ] {
        assert_eq!(
            server.answer(line),
            None,
            "a notification is never answered: {line}"
        );
    }
    // Anything else but an object or null is still not parameters.
    for bad in [json!([]), json!("x"), json!(3)] {
        let line =
            json!({ "jsonrpc": "2.0", "id": 3, "method": "ping", "params": bad }).to_string();
        let reply: Value = serde_json::from_str(&server.answer(&line).unwrap()).unwrap();
        assert_eq!(reply["error"]["code"], INVALID_REQUEST, "{line}");
        assert_eq!(reply["id"], 3, "{line}");
    }

    // An id is a string or a number (M3-02); nothing else of it is echoed back.
    for bad in [json!({ "id": 1 }), json!([1]), json!(true)] {
        let line = json!({ "jsonrpc": "2.0", "id": bad, "method": "ping" }).to_string();
        let reply: Value = serde_json::from_str(&server.answer(&line).unwrap()).unwrap();
        assert_eq!(reply["error"]["code"], INVALID_REQUEST, "{line}");
        assert_eq!(
            reply["id"],
            Value::Null,
            "nothing of the id is echoed: {line}"
        );
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("\"id\" has to be a string or a number"),
            "{line}"
        );
    }
    // A null id is a request like any other, answered with that same null.
    let line = r#"{"jsonrpc":"2.0","id":null,"method":"ping","params":null}"#;
    let reply: Value = serde_json::from_str(&server.answer(line).unwrap()).unwrap();
    assert_eq!(
        (reply["id"].clone(), reply["result"].clone()),
        (Value::Null, json!({}))
    );
}

#[test]
fn serve_reads_to_the_end_and_puts_nothing_but_responses_on_the_output() {
    let library = Library::new();
    let mut input: Vec<u8> = Vec::new();
    input.extend_from_slice(b"\n   \n{not json\r\n\xff\xfe\n[]\n");
    input.extend_from_slice(
        b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
          {\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
    );
    let mut too_long = b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}".to_vec();
    too_long.extend(std::iter::repeat_n(b' ', MAX_LINE_BYTES));
    too_long.extend_from_slice(b"tail\n");
    input.extend(too_long);
    input.extend_from_slice(
        b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"nope\"}\n\
          {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}",
    );
    let mut output = Vec::new();
    serve(library.app(), &mut Cursor::new(input), &mut output).unwrap();

    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 7, "{text}");
    let replies: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .collect();
    for reply in &replies {
        assert_eq!(reply["jsonrpc"], "2.0");
        assert!(
            reply.get("result").is_some() ^ reply.get("error").is_some(),
            "{reply}"
        );
    }
    let codes: Vec<i64> = replies
        .iter()
        .map(|reply| reply["error"]["code"].as_i64().unwrap_or(0))
        .collect();
    assert_eq!(
        codes,
        [
            PARSE_ERROR,
            PARSE_ERROR,
            INVALID_REQUEST,
            0,
            INVALID_REQUEST,
            METHOD_NOT_FOUND,
            0
        ]
    );
    assert_eq!(
        (replies[3]["id"].as_u64(), replies[6]["id"].as_u64()),
        (Some(1), Some(3))
    );
    assert!(replies[3]["result"].is_object() && replies[6]["result"].is_object());
    assert!(
        replies[4]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("at most"),
        "{}",
        replies[4]
    );
    // A line exactly at the limit is a request like any other.
    let mut at_limit = b"{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"ping\"}".to_vec();
    at_limit.extend(std::iter::repeat_n(
        b' ',
        MAX_LINE_BYTES - at_limit.len() - 1,
    ));
    at_limit.push(b'\n');
    assert_eq!(at_limit.len(), MAX_LINE_BYTES);
    at_limit.extend_from_slice(b"{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"}\n");
    let mut output = Vec::new();
    serve(library.app(), &mut Cursor::new(at_limit), &mut output).unwrap();
    let tail = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = tail.lines().collect();
    assert_eq!(lines.len(), 2, "both requests answered");
    for (line, id) in [(lines[0], 4), (lines[1], 5)] {
        let reply: Value = serde_json::from_str(line).unwrap();
        assert_eq!(reply["id"], id);
        assert_eq!(reply["result"], json!({}));
    }
}
