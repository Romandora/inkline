//! The real `inkline` binary, started as a process: every command in text and in `--json`
//! mode, the exit codes, and `inkline mcp` spoken to over its pipes (docs/04, Milestone 3).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::Duration;

use inkline_core::testutil::{EpubBuilder, TocSrc};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Where `cargo` put the binary under test.
const EXE: &str = env!("CARGO_BIN_EXE_inkline");

/// The eight tools, as the contract orders them.
const TOOLS: [&str; 8] = [
    "library_list",
    "book_open_or_info",
    "book_toc",
    "book_read_chapter",
    "book_search",
    "book_annotations_list",
    "book_annotation_add",
    "book_export_notes",
];

/// What one run of the binary printed, and how it ended.
struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

/// A directory of its own: the book files on one side, the library database on the other.
struct Fixture {
    _dir: TempDir,
    files: PathBuf,
    data_dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("books")).unwrap();
        Self {
            files: dir.path().join("books"),
            data_dir: dir.path().join("data"),
            _dir: dir,
        }
    }

    fn write_book(&self, name: &str, builder: EpubBuilder) -> PathBuf {
        let path = self.files.join(name);
        std::fs::write(&path, builder.build()).unwrap();
        path
    }

    /// The binary over this fixture's database, with `INKLINE_DATA_DIR` out of the way.
    fn command(&self) -> Command {
        let mut command = Command::new(EXE);
        command
            .env_remove("INKLINE_DATA_DIR")
            .arg("--data-dir")
            .arg(&self.data_dir);
        command
    }

    fn run(&self, args: &[&str]) -> Run {
        let output = self.command().args(args).output().unwrap();
        Run {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// A successful run that said nothing on standard error.
    fn ok(&self, args: &[&str]) -> Run {
        let run = self.run(args);
        assert_eq!(run.status, 0, "{args:?}: {}", run.stderr);
        assert_eq!(run.stderr, "", "{args:?}");
        run
    }

    /// A failed run, with the exit code the contract gives its kind of failure.
    fn fails(&self, args: &[&str], code: i32) -> Run {
        let run = self.run(args);
        assert_eq!(
            run.status, code,
            "{args:?}: stdout {:?}, stderr {:?}",
            run.stdout, run.stderr
        );
        run
    }

    /// A successful run in `--json` mode, with the one value it printed.
    fn json(&self, args: &[&str]) -> Value {
        let mut all = args.to_vec();
        all.push("--json");
        let run = self.ok(&all);
        serde_json::from_str(&run.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: not JSON ({error}): {}", run.stdout))
    }

    /// Puts the sample book in the library and answers its id.
    fn add_sample(&self) -> String {
        let path = self.write_book("book.epub", sample_book());
        self.json(&["library", "add", path.to_str().unwrap()])["summary"]["book_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

fn sample_book() -> EpubBuilder {
    EpubBuilder::epub3()
        .title("设计数据密集型应用")
        .author("Martin Kleppmann")
        .language("zh")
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

/// The plain text of the sample book's chapters.
const CHAPTER_ONE: &str = "系统架构设计是一门艺术。\nThe Quick Brown Fox jumps over the lazy dog.";
const CHAPTER_TWO: &str = "第二章 存储与检索\nSQLite 的 WAL 模式让读写互不阻塞。";

/// The names of an object's members, sorted: what a JSON answer has to align with.
fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {value}"))
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

fn sorted<const N: usize>(names: [&str; N]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    names.sort();
    names
}

#[test]
fn the_library_is_listed_added_to_and_removed_from_in_text_and_json() {
    let fx = Fixture::new();
    let path = fx.write_book("book.epub", sample_book());

    // Empty.
    let listed = fx.ok(&["library", "list"]);
    assert!(
        listed.stdout.contains("The library is empty"),
        "{}",
        listed.stdout
    );
    assert_eq!(fx.json(&["library", "list"]), json!([]));

    // Added: text.
    let added = fx.ok(&["library", "add", path.to_str().unwrap()]);
    assert!(
        added.stdout.contains("Added \"设计数据密集型应用\" ("),
        "{}",
        added.stdout
    );
    assert!(
        added.stdout.contains("Indexed 2 chapters"),
        "{}",
        added.stdout
    );

    // Added again, in JSON: the same book, with what the contract says about it.
    let added = fx.json(&["library", "add", path.to_str().unwrap()]);
    assert_eq!(added["index"]["chapters_indexed"], 2);
    assert!(added["index"]["total_chars"].as_u64().unwrap() > 0);
    assert_eq!(added["index"]["book_id"], added["summary"]["book_id"]);
    assert_eq!(
        keys(&added["summary"]),
        sorted([
            "book_id",
            "title",
            "authors",
            "language",
            "file_path",
            "spine_count",
            "overall_percent",
            "last_opened_at",
            "has_cover",
        ])
    );
    assert_eq!(added["summary"]["title"], "设计数据密集型应用");
    assert_eq!(added["summary"]["authors"], json!(["Martin Kleppmann"]));
    assert_eq!(added["summary"]["language"], "zh");
    assert_eq!(added["summary"]["spine_count"], 2);
    assert_eq!(added["summary"]["has_cover"], false);
    let book_id = added["summary"]["book_id"].as_str().unwrap().to_owned();
    assert_eq!(book_id.len(), 64);

    // Listed: text and JSON, by the same book.
    let listed = fx.ok(&["library", "list"]);
    let line = listed.stdout.trim();
    assert!(line.starts_with(&book_id[..12]), "{line}");
    assert!(line.contains("设计数据密集型应用") && line.contains("Martin Kleppmann"));
    assert!(line.contains("  0%  "), "{line}");
    let books = fx.json(&["library", "list"]);
    assert_eq!(books, json!([added["summary"].clone()]));
    assert_eq!(fx.json(&["library", "list", "--query", "Martin"]), books);
    assert_eq!(fx.json(&["library", "list", "--query", "没有"]), json!([]));
    assert_eq!(fx.json(&["library", "list", "--limit", "0"]), json!([]));
    assert!(
        fx.ok(&["library", "list", "--query", "没有"])
            .stdout
            .contains("No book matches.")
    );

    // Removed, by a prefix of its id; the file is still there.
    let removed = fx.ok(&["library", "remove", &book_id[..8]]);
    assert_eq!(removed.stdout, format!("Removed {}.\n", &book_id[..8]));
    assert!(path.exists());
    assert_eq!(fx.json(&["library", "list"]), json!([]));

    // Added once more, and removed in JSON, by the whole id.
    fx.json(&["library", "add", path.to_str().unwrap()]);
    assert_eq!(
        fx.json(&["library", "remove", &book_id]),
        json!({ "removed": book_id })
    );
    assert_eq!(fx.json(&["library", "list"]), json!([]));
}

#[test]
fn info_toc_read_search_and_notes_take_a_path_or_an_id() {
    let fx = Fixture::new();
    let path = fx.write_book("book.epub", sample_book());
    let book_id = fx.add_sample();
    let id = book_id.as_str();
    let file = path.to_str().unwrap();

    // info
    let info = fx.ok(&["info", file]);
    for line in [
        "title:        设计数据密集型应用",
        "authors:      Martin Kleppmann",
        &format!("id:           {id}"),
        "chapters:     2",
        "progress:     0.0% (chapter 0, offset 0)",
        "annotations:  0",
        "bookmarks:    0",
        "language:     zh",
    ] {
        assert!(
            info.stdout.contains(&format!("{line}\n")),
            "{line}\n{}",
            info.stdout
        );
    }
    let info = fx.json(&["info", &id[..8]]);
    assert_eq!(info["summary"]["book_id"], id);
    assert_eq!(keys(&info["summary"]).len(), 9);
    assert_eq!(info["progress"]["spine_index"], 0);
    assert_eq!(
        (
            info["annotation_count"].as_u64(),
            info["bookmark_count"].as_u64()
        ),
        (Some(0), Some(0))
    );

    // toc
    let toc = fx.ok(&["toc", id]);
    assert_eq!(
        toc.stdout,
        "- 数据系统的基石 [chapter 0]\n- 存储与检索 [chapter 1]\n"
    );
    let toc = fx.json(&["toc", file]);
    assert_eq!(toc["toc"].as_array().unwrap().len(), 2);
    assert_eq!(
        keys(&toc["toc"][0]),
        sorted(["id", "label", "href", "fragment", "spine_index", "children"])
    );
    assert_eq!(
        (
            toc["toc"][1]["spine_index"].as_u64(),
            toc["toc"][1]["children"].clone()
        ),
        (Some(1), json!([]))
    );

    // read: the whole chapter, a slice of it, as Markdown, by path and by id.
    let chars = |text: &str, skip: usize, take: usize| -> String {
        text.chars().skip(skip).take(take).collect()
    };
    assert_eq!(
        fx.ok(&["read", id, "-c", "1"]).stdout,
        format!("{CHAPTER_TWO}\n")
    );
    assert_eq!(
        fx.ok(&["read", file, "--chapter", "1", "--offset", "5"])
            .stdout,
        format!("{}\n", chars(CHAPTER_TWO, 5, usize::MAX))
    );
    let slice = fx.json(&["read", id, "-c", "0", "--offset", "10", "--max-chars", "5"]);
    assert_eq!(
        keys(&slice),
        sorted([
            "book_id",
            "spine_index",
            "chapter_title",
            "total_chars",
            "offset",
            "text",
            "has_more",
            "next_offset"
        ])
    );
    assert_eq!(slice["text"], chars(CHAPTER_ONE, 10, 5));
    assert_eq!(
        (
            slice["offset"].as_u64(),
            slice["has_more"].as_bool(),
            slice["next_offset"].as_u64()
        ),
        (Some(10), Some(true), Some(15))
    );
    assert_eq!(slice["chapter_title"], "数据系统的基石");
    assert_eq!(slice["total_chars"], CHAPTER_ONE.chars().count());
    let whole = fx.json(&["read", id, "-c", "0"]);
    assert_eq!(whole["text"], CHAPTER_ONE);
    assert_eq!(
        (whole["has_more"].as_bool(), whole["next_offset"].as_u64()),
        (Some(false), None)
    );
    let markdown = fx.ok(&["read", id, "-c", "0", "--format", "md"]);
    assert!(
        markdown.stdout.contains("系统架构设计是一门艺术"),
        "{}",
        markdown.stdout
    );
    // Cut short in text mode: the text alone on stdout, where to continue on stderr.
    let cut = fx.run(&["read", id, "-c", "0", "--max-chars", "10"]);
    assert_eq!(cut.status, 0);
    assert_eq!(
        cut.stdout,
        format!(
            "{}
",
            chars(CHAPTER_ONE, 0, 10)
        )
    );
    assert_eq!(
        cut.stderr,
        format!(
            "[10 of {} characters from offset 0; continue with --offset 10]\n",
            CHAPTER_ONE.chars().count()
        )
    );

    // search, in one book and in the whole library
    let hits = fx.json(&["search", "架构", "--book", id]);
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(
        keys(&hits[0]),
        sorted([
            "book_id",
            "spine_index",
            "chapter_title",
            "char_offset",
            "match_len",
            "snippet",
            "highlight_start",
            "highlight_end",
        ])
    );
    assert_eq!(
        (
            hits[0]["spine_index"].as_u64(),
            hits[0]["char_offset"].as_u64()
        ),
        (Some(0), Some(2))
    );
    assert_eq!(hits[0]["book_id"], id);
    assert_eq!(
        fx.json(&["search", "SQLite", "--book", file])[0]["spine_index"],
        1
    );
    assert_eq!(fx.json(&["search", "SQLite"])[0]["spine_index"], 1);
    assert_eq!(fx.json(&["search", "没有这个词"]), json!([]));
    let found = fx.ok(&["search", "架构", "--book", id]);
    assert_eq!(found.stdout.lines().count(), 2);
    assert!(
        found
            .stdout
            .contains(&format!("{}  chapter 0 @ 2  数据系统的基石", &id[..12])),
        "{}",
        found.stdout
    );
    assert_eq!(fx.ok(&["search", "没有这个词"]).stdout, "No hits.\n");

    // notes: nothing yet — the CLI has no command that writes notes, the MCP server has.
    assert_eq!(fx.ok(&["notes", "list", id]).stdout, "No annotations.\n");
    assert_eq!(fx.json(&["notes", "list", file]), json!([]));
    let exported = fx.json(&["notes", "export", id]);
    assert_eq!(keys(&exported), sorted(["markdown"]));
    assert_eq!(
        fx.ok(&["notes", "export", id]).stdout,
        "# 设计数据密集型应用\n"
    );
    let notes_md = fx.files.join("notes.md");
    let written = fx.ok(&["notes", "export", id, "-o", notes_md.to_str().unwrap()]);
    assert_eq!(written.stdout, format!("Wrote {}.\n", notes_md.display()));
    assert_eq!(
        std::fs::read_to_string(&notes_md).unwrap(),
        "# 设计数据密集型应用\n"
    );
    assert_eq!(
        fx.json(&["notes", "export", id, "--out", notes_md.to_str().unwrap()]),
        json!({ "out": notes_md })
    );
}

#[test]
fn exit_codes_follow_the_contract() {
    let fx = Fixture::new();
    let book_id = fx.add_sample();
    let path = fx.files.join("book.epub");

    // 0: success, help and version included.
    assert_eq!(fx.ok(&["--help"]).status, 0);
    assert_eq!(
        fx.ok(&["--version"]).stdout,
        format!("inkline {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert!(
        Fixture::new()
            .ok(&["library", "list"])
            .stdout
            .contains("The library is empty")
    );

    // 2: asked for wrongly.
    let clap = fx.fails(&["read", &book_id, "-c", "nine"], 2);
    assert!(
        clap.stderr.starts_with("error: invalid value 'nine'"),
        "{}",
        clap.stderr
    );
    assert_eq!(
        fx.fails(&["read", &book_id, "-c", "9"], 2).stderr,
        "error: chapter index out of bounds: 9 (total 2)\n"
    );
    let usage = fx.fails(&["library", "add"], 2);
    assert!(
        usage.stderr.contains("Usage: inkline library add"),
        "{}",
        usage.stderr
    );
    fx.fails(&["library", "list", "--limit", "-1"], 2);
    fx.fails(&["no-such-command"], 2);

    // 3: not there.
    assert_eq!(
        fx.fails(&["info", "000000"], 3).stderr,
        "error: book not found in library: 000000\n"
    );
    fx.fails(
        &[
            "library",
            "add",
            fx.files.join("missing.epub").to_str().unwrap(),
        ],
        3,
    );
    fx.fails(&["info", "missing.epub"], 3);
    fx.fails(&["toc", "abc"], 3);

    // 4: there, but no EPUB.
    let broken = fx.write_book(
        "broken.epub",
        EpubBuilder::default().entry("hello.txt", b"not a zip"),
    );
    let run = fx.fails(&["library", "add", broken.to_str().unwrap()], 4);
    assert!(
        run.stderr.contains("invalid epub archive"),
        "{}",
        run.stderr
    );
    fx.fails(&["info", broken.to_str().unwrap()], 4);

    // 1: anything else — here a data directory that cannot be.
    let run = Command::new(EXE)
        .arg("--data-dir")
        .arg(&path)
        .args(["library", "list"])
        .output()
        .unwrap();
    assert_eq!(
        run.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );

    // In JSON mode an error is JSON on stdout, with its code, and nothing on stderr.
    let failed = fx.fails(&["info", "000000", "--json"], 3);
    assert_eq!(failed.stderr, "");
    let error: Value = serde_json::from_str(&failed.stdout).unwrap();
    assert_eq!(
        (
            error["error"]["code"].as_str(),
            error["error"]["message"].as_str()
        ),
        (
            Some("book_not_found"),
            Some("book not found in library: 000000")
        )
    );
    let code = |args: &[&str], code: i32| -> String {
        let run = fx.fails(args, code);
        assert_eq!(run.stderr, "", "{args:?}");
        let error: Value = serde_json::from_str(&run.stdout).unwrap();
        error["error"]["code"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        code(&["read", &book_id, "-c", "9", "--json"], 2),
        "chapter_out_of_bounds"
    );
    assert_eq!(
        code(&["library", "add", broken.to_str().unwrap(), "--json"], 4),
        "invalid_epub"
    );
    assert_eq!(
        code(&["info", "missing.epub", "--json"], 3),
        "file_not_found"
    );
}

#[test]
fn data_dir_beats_the_environment_and_the_environment_beats_the_default() {
    let fx = Fixture::new();
    let path = fx.write_book("book.epub", sample_book());
    let env_dir = fx.files.join("by-env");
    let flag_dir = fx.files.join("by-flag");
    let book = path.to_str().unwrap();
    // The binary as a user starts it, with no data directory of ours on the command line.
    let plain = || {
        let mut command = Command::new(EXE);
        command.env_remove("INKLINE_DATA_DIR");
        command
    };
    let in_env = |args: &[&str]| -> Value {
        let run = plain()
            .env("INKLINE_DATA_DIR", &env_dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            run.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        serde_json::from_slice(&run.stdout).unwrap()
    };

    // Both given: the flag wins, whatever the environment says.
    let run = plain()
        .env("INKLINE_DATA_DIR", &env_dir)
        .arg("--data-dir")
        .arg(&flag_dir)
        .args(["library", "add", book, "--json"])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(0));
    assert!(flag_dir.join("inkline.db").exists());
    assert!(!env_dir.exists(), "the environment was ignored");

    // Only the environment: that is where the library lives.
    assert_eq!(in_env(&["library", "list", "--json"]), json!([]));
    in_env(&["library", "add", book, "--json"]);
    assert_eq!(
        in_env(&["library", "list", "--json"])
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Three libraries, and none of them is another.
    let run = plain()
        .arg("--data-dir")
        .arg(&flag_dir)
        .args(["library", "list", "--json"])
        .output()
        .unwrap();
    let in_flag: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(in_flag.as_array().unwrap().len(), 1);
    assert_eq!(fx.json(&["library", "list"]), json!([]));
}

/// `inkline mcp` as a client has it: requests into its stdin, one line of response out of
/// its stdout, read on a thread of its own so that a server that stops answering fails the
/// test instead of hanging it.
struct Mcp {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    reader: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<String>>,
}

impl Mcp {
    fn spawn(data_dir: &Path) -> Self {
        let mut child = Command::new(EXE)
            .env_remove("INKLINE_DATA_DIR")
            .args(["mcp", "--data-dir"])
            .arg(data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let (sender, lines) = mpsc::channel();
        let reader = {
            let stdout = child.stdout.take().unwrap();
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let _ = sender.send(line.unwrap_or_default());
                }
            })
        };
        let stderr = {
            let pipe = child.stderr.take().unwrap();
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = BufReader::new(pipe).read_to_string(&mut text);
                text
            })
        };
        Self {
            child: Some(child),
            stdin: Some(stdin),
            lines,
            reader: Some(reader),
            stderr: Some(stderr),
        }
    }

    fn send_line(&mut self, line: &str) {
        writeln!(self.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    /// The next line the server wrote, checked to be a JSON-RPC 2.0 message.
    fn next(&self) -> Value {
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(120))
            .expect("the server answers");
        let reply: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("not JSON-RPC on stdout ({error}): {line:?}"));
        assert_eq!(reply["jsonrpc"], "2.0", "{line}");
        assert!(
            reply.get("result").is_some() ^ reply.get("error").is_some(),
            "{line}"
        );
        reply
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send_line(
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string(),
        );
        let reply = self.next();
        assert_eq!(
            reply["id"], id,
            "answered out of turn or to something else: {reply}"
        );
        reply
    }

    fn notify(&mut self, method: &str) {
        self.send_line(&json!({ "jsonrpc": "2.0", "method": method }).to_string());
    }

    /// Closes the input, waits for the server to end, and answers its exit code and
    /// whatever it wrote to stderr — and what it still had to say on stdout.
    fn finish(mut self) -> (i32, String, Vec<String>) {
        drop(self.stdin.take());
        let mut child = self.child.take().unwrap();
        let mut waited = Duration::ZERO;
        let status = loop {
            match child.try_wait().unwrap() {
                Some(status) => break status,
                None if waited < Duration::from_secs(30) => {
                    std::thread::sleep(Duration::from_millis(20));
                    waited += Duration::from_millis(20);
                }
                None => {
                    let _ = child.kill();
                    panic!("the server did not end when its input did");
                }
            }
        };
        self.reader.take().unwrap().join().unwrap();
        let stderr = self.stderr.take().unwrap().join().unwrap();
        let unsaid: Vec<String> = self.lines.try_iter().collect();
        (status.code().unwrap_or(-1), stderr, unsaid)
    }
}

/// The data a tool sent as text, when that text is its data as JSON.
fn data_of(result: &Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn mcp_serves_the_eight_tools_and_the_cli_reads_what_it_wrote() {
    let fx = Fixture::new();
    let path = fx.write_book("book.epub", sample_book());
    let mut mcp = Mcp::spawn(&fx.data_dir);

    let initialized = mcp.request(
        1,
        "initialize",
        json!({ "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "e2e", "version": "0" } }),
    );
    assert_eq!(initialized["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(initialized["result"]["serverInfo"]["name"], "inkline");
    assert_eq!(
        initialized["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
    mcp.notify("notifications/initialized");
    // The notification was not answered: what comes next is the ping's.
    assert_eq!(
        mcp.request(2, "ping", json!({})),
        json!({ "jsonrpc": "2.0", "id": 2, "result": {} })
    );

    let listed = mcp.request(3, "tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, TOOLS);

    let mut next_id = 10;
    let mut call = |mcp: &mut Mcp, name: &str, arguments: Value| -> Value {
        next_id += 1;
        let reply = mcp.request(
            next_id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        assert!(reply.get("error").is_none(), "{name}: {reply}");
        assert_ne!(reply["result"]["isError"], true, "{name}: {reply}");
        reply["result"].clone()
    };

    assert_eq!(
        data_of(&call(&mut mcp, "library_list", json!({}))),
        json!({ "books": [] })
    );

    // A book the library does not know: opened by its file, which puts it in.
    let opened = call(&mut mcp, "book_open_or_info", json!({ "file_path": path }));
    assert!(
        opened.get("structuredContent").is_none(),
        "not under 2024-11-05"
    );
    let info = data_of(&opened);
    assert_eq!(info["summary"]["title"], "设计数据密集型应用");
    assert_eq!(info["summary"]["spine_count"], 2);
    let book_id = info["summary"]["book_id"].as_str().unwrap().to_owned();

    let toc = data_of(&call(
        &mut mcp,
        "book_toc",
        json!({ "book_id": &book_id[..8] }),
    ));
    assert_eq!(toc["toc"].as_array().unwrap().len(), 2);
    assert_eq!(toc["toc"][1]["spine_index"], 1);

    // A chapter in slices: the first cut short, the second to the end.
    let first = call(
        &mut mcp,
        "book_read_chapter",
        json!({ "book_id": book_id, "spine_index": 0, "max_chars": 20 }),
    );
    let about: Value = serde_json::from_str(first["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        (about["has_more"].as_bool(), about["next_offset"].as_u64()),
        (Some(true), Some(20))
    );
    let first_text = first["content"][1]["text"].as_str().unwrap();
    assert_eq!(first_text.chars().count(), 20);
    let rest = call(
        &mut mcp,
        "book_read_chapter",
        json!({ "book_id": book_id, "spine_index": 0, "offset": 20 }),
    );
    let rest_text = rest["content"][1]["text"].as_str().unwrap();
    let about: Value = serde_json::from_str(rest["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        (about["has_more"].as_bool(), about["next_offset"].as_u64()),
        (Some(false), None)
    );
    // Both slices together are what `inkline read` prints.
    assert_eq!(
        format!("{first_text}{rest_text}\n"),
        fx.ok(&["read", &book_id, "-c", "0"]).stdout
    );

    let found = data_of(&call(
        &mut mcp,
        "book_search",
        json!({ "query": "架构", "book_id": book_id }),
    ));
    assert_eq!(found["hits"][0]["char_offset"], 2);
    assert_eq!(found["hits"][0]["chapter_title"], "数据系统的基石");

    assert_eq!(
        data_of(&call(
            &mut mcp,
            "book_annotations_list",
            json!({ "book_id": book_id })
        )),
        json!({ "annotations": [] })
    );
    let added = data_of(&call(
        &mut mcp,
        "book_annotation_add",
        json!({ "book_id": book_id, "spine_index": 0, "quote_exact": "Quick Brown Fox", "note": "来自 Agent 的批注", "color": "blue" }),
    ));
    let start = CHAPTER_ONE[..CHAPTER_ONE.find("Quick").unwrap()]
        .chars()
        .count();
    assert_eq!(
        (
            added["annotation"]["start_char"].as_u64(),
            added["annotation"]["end_char"].as_u64()
        ),
        (Some(start as u64), Some((start + 15) as u64))
    );
    assert_eq!(added["annotation"]["color"], "blue");
    let listed = data_of(&call(
        &mut mcp,
        "book_annotations_list",
        json!({ "book_id": book_id }),
    ));
    assert_eq!(listed["annotations"].as_array().unwrap().len(), 1);
    let notes = call(&mut mcp, "book_export_notes", json!({ "book_id": book_id }));
    let markdown = notes["content"][0]["text"].as_str().unwrap();
    assert!(
        markdown.contains("> Quick Brown Fox") && markdown.contains("来自 Agent 的批注"),
        "{markdown}"
    );

    // The server ends when the client does, quietly, having said nothing else.
    let (status, stderr, unsaid) = mcp.finish();
    assert_eq!(status, 0);
    assert_eq!(stderr, "", "nothing may be logged by a server on stdio");
    assert_eq!(unsaid, Vec::<String>::new(), "stray output on stdout");

    // The CLI finds the agent's annotation in the same database.
    let notes = fx.json(&["notes", "list", &book_id]);
    assert_eq!(notes.as_array().unwrap().len(), 1);
    assert_eq!(notes[0]["id"], added["annotation"]["id"]);
    assert_eq!(
        (notes[0]["note"].as_str(), notes[0]["color"].as_str()),
        (Some("来自 Agent 的批注"), Some("blue"))
    );
    assert_eq!(fx.json(&["info", &book_id])["annotation_count"], 1);
    let listed = fx.ok(&["notes", "list", &book_id]).stdout;
    assert!(
        listed.contains("来自 Agent 的批注") && listed.contains("blue"),
        "{listed}"
    );
    assert!(
        fx.ok(&["notes", "export", &book_id])
            .stdout
            .contains("来自 Agent 的批注")
    );
}

#[test]
fn mcp_answers_what_it_cannot_read_and_goes_on() {
    let fx = Fixture::new();
    let mut mcp = Mcp::spawn(&fx.data_dir);

    mcp.send_line("{not json");
    let reply = mcp.next();
    assert_eq!(
        (reply["error"]["code"].as_i64(), reply["id"].clone()),
        (Some(-32700), Value::Null)
    );
    mcp.send_line("[]");
    assert_eq!(mcp.next()["error"]["code"], -32600);
    mcp.send_line("");
    assert_eq!(
        mcp.request(1, "no/such/method", json!({}))["error"]["code"],
        -32601
    );

    for (id, params, complaint) in [
        (2, json!({}), "\"name\" is required"),
        (3, json!({ "name": "book_toc" }), "\"book_id\" is required"),
        (
            4,
            json!({ "name": "no_such_tool" }),
            "unknown tool: no_such_tool",
        ),
        (
            5,
            json!({ "name": "book_read_chapter", "arguments": { "book_id": "abcdef", "spine_index": "x" } }),
            "\"spine_index\" has to be a non-negative integer",
        ),
    ] {
        let reply = mcp.request(id, "tools/call", params);
        assert_eq!(reply["error"]["code"], -32602);
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains(complaint),
            "{reply}"
        );
    }

    // A line far too long, with a request right behind it that must still be answered.
    let mut huge = json!({ "jsonrpc": "2.0", "id": 6, "method": "ping" }).to_string();
    huge.extend(std::iter::repeat_n(' ', inkline_mcp::MAX_LINE_BYTES + 10));
    mcp.send_line(&huge);
    let reply = mcp.next();
    assert_eq!(
        (reply["error"]["code"].as_i64(), reply["id"].clone()),
        (Some(-32600), Value::Null)
    );
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("at most")
    );
    assert_eq!(
        mcp.request(7, "ping", json!({})),
        json!({ "jsonrpc": "2.0", "id": 7, "result": {} })
    );

    // A tool that fails says so in its result; the server is well.
    mcp.request(8, "initialize", json!({ "protocolVersion": "2025-06-18" }));
    let reply = mcp.request(
        9,
        "tools/call",
        json!({ "name": "book_toc", "arguments": { "book_id": "000000" } }),
    );
    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], true);
    assert_eq!(
        reply["result"]["structuredContent"]["error"]["code"],
        "book_not_found"
    );

    mcp.notify("notifications/cancelled");
    assert_eq!(
        mcp.request(10, "ping", json!({})),
        json!({ "jsonrpc": "2.0", "id": 10, "result": {} })
    );

    let (status, stderr, unsaid) = mcp.finish();
    assert_eq!(status, 0);
    assert_eq!(stderr, "");
    assert_eq!(unsaid, Vec::<String>::new());
}

#[test]
fn mcp_keeps_standard_output_to_itself_even_when_it_cannot_start() {
    let fx = Fixture::new();
    let file = fx.write_book("book.epub", sample_book());
    // A data directory that is a file: the library cannot be opened there, and the server
    // never starts. Standard output is still the protocol's alone (M3-03).
    for json in [false, true] {
        let mut command = Command::new(EXE);
        command
            .env_remove("INKLINE_DATA_DIR")
            .arg("--data-dir")
            .arg(&file)
            .args(["mcp"]);
        if json {
            command.arg("--json");
        }
        let run = command.output().unwrap();
        assert_eq!(run.status.code(), Some(1), "--json {json}");
        assert_eq!(
            run.stdout, b"",
            "--json {json}: standard output belongs to the protocol"
        );
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(stderr.starts_with("error:"), "--json {json}: {stderr}");
    }
}
