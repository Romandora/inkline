//! The reader bridge as the chapter frame gets it: what it must never contain, and — where
//! Node and the ui's `jsdom` are installed — what it computes in a real DOM against chapters
//! Inkline rendered. The DOM check itself is `apps/desktop/ui/tests/bridge-check.mjs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use std::fs;
use std::path::Path;
use std::process::Command;

use inkline_core::sanitize::{FontPreset, ReaderTheme, ThemeMode};
use inkline_core::testutil::{EpubBuilder, xhtml_titled};
use inkline_ops::{BRIDGE_SCRIPT, InklineApp, ReaderSettings, TextFormat};
use tempfile::TempDir;

/// The ui package: its `jsdom` is what the DOM check runs a chapter in.
const UI_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/desktop/ui");

/// The DOM check.
const BRIDGE_CHECK: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/desktop/ui/tests/bridge-check.mjs"
);

/// The host lightbox URL whitelist check (docs/06 V2-02 DoD).
const LIGHTBOX_WHITELIST_CHECK: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/desktop/ui/tests/lightbox-whitelist.mjs"
);

const NONCE: &str = "0123456789abcdef0123456789abcdef";

/// Chapters that exercise every rule of the text contract at once: whitespace around and
/// between inline elements, pre, tables, lists, SVG, entities, characters of every width.
const CHAPTERS: &[(&str, &str)] = &[
    (
        "plain",
        "<p>系统架构设计是一门艺术。</p><p>The Quick Brown Fox jumps over the lazy dog.</p>",
    ),
    (
        "loose",
        "loose text at the top<b>bold</b><i>italic</i> tail   ",
    ),
    (
        "inline",
        "<p>Hello <em>wide   world</em>   again <b>now</b><i>here</i>!</p><p>a<b> </b>b</p>",
    ),
    ("breaks", "<p>one<br>two<br><br>three</p><hr><p>four</p>"),
    (
        "pre",
        "<pre>  line one\n\tline two\n\n    line four  </pre><p>after</p><div>before <pre>  x  </pre> after</div>",
    ),
    (
        "lists",
        "<ul><li>alpha</li><li>beta<ul><li>gamma</li></ul></li></ul><ol><li>one</li><li>two</li></ol>",
    ),
    (
        "table",
        "<table> <thead> <tr> <th>head one</th> <th>head two</th> </tr> </thead> <tbody> <tr> <td>cell</td> <td>2</td> </tr> </tbody> </table>",
    ),
    (
        "svg",
        "<p>before</p><svg viewBox=\"0 0 10 10\"><title>A title</title><desc>A description</desc><defs><path d=\"M0 0\"/></defs> <rect width=\"4\" height=\"4\"/> <text x=\"1\" y=\"2\">inside</text> </svg><p>after</p>",
    ),
    (
        "entities",
        "<p>&lt;tag&gt; &amp; &quot;quotes&quot; &#35; &#x1F600; caf&#233;</p><p>a&nbsp;b &nbsp; c</p>",
    ),
    (
        "wide",
        "<p>emoji 😀🎉 combining e\u{301}clair and \u{1F469}\u{200D}\u{1F4BB}, CJK 中文测试，全角标点。</p>",
    ),
    (
        "whitespace",
        "<p>\n\t leading and trailing \n </p>\n\n<p>form\x0Cfeed\x0Bvertical tab\r\ncarriage</p>   ",
    ),
    ("misnest", "<p>a<b>c<p>d</b>e<div>f</div>g</p><p>h<i>j</p>k"),
    ("empty", ""),
    ("blank", "   \n\t  "),
    (
        "style",
        "<p>kept</p><style>p{color:red}</style><p>also kept</p><span title=\"a tooltip\">hovered</span>",
    ),
    (
        "semantic",
        "<blockquote>quoted</blockquote><ruby>漢<rt>kan</rt>字</ruby> <code>x = 1</code> <sub>1</sub><sup>2</sup><figure><img src=\"../Images/x.png\" alt=\"nothing\"/><figcaption>a caption</figcaption></figure>",
    ),
    (
        "links",
        "<p><a href=\"ch2.xhtml#note\">a note</a> and <a href=\"https://example.com/\">outside</a></p><p id=\"note\">the note</p>",
    ),
    (
        "comments",
        "<p>a<!-- a comment -->b<!-- another -->c</p><div><!-- x --><span>d</span></div>",
    ),
    (
        "hidden",
        "<p style=\"display:none\">invisible words</p><p>visible</p>",
    ),
    (
        "interactive",
        "<p>Click <a id=\"ref1\" href=\"#fn1\">[1]</a>, <a id=\"ref2\" href=\"#fn2\">[2]</a>, <a id=\"ref3\" epub:type=\"noteref\" href=\"#explain1\">[3]</a> or jump to <a id=\"sec-link\" href=\"#sec2\">section two</a>.</p>\
         <p><img id=\"standalone-img\" src=\"../Images/fig.png\" alt=\"Figure 1\"/><a id=\"linked-img\" href=\"#sec2\"><img src=\"../Images/fig.png\" alt=\"Linked\"/></a></p>\
         <h2 id=\"sec2\">Section Two</h2>\
         <p>Cross-node emoji 😀🎉 and <em>inline text</em> here.</p>\
         <aside id=\"fn1\"><p>First footnote   with\t<strong>extra spaces</strong>.</p></aside>\
         <div id=\"fn2\"><p>{long_fn}</p></div>\
         <aside epub:type=\"footnote\" id=\"explain1\"><p>EPUB 3 semantic footnote.</p></aside>",
    ),
];

#[test]
fn the_bridge_cannot_close_its_own_element() {
    let lowered = BRIDGE_SCRIPT.to_ascii_lowercase();
    for forbidden in ["</script", "<script", "<!--"] {
        assert!(
            !lowered.contains(forbidden),
            "the bridge contains {forbidden:?}"
        );
    }
    assert!(
        !BRIDGE_SCRIPT.contains("\"#"),
        "the bridge would end its own literal"
    );

    // The injector takes it as it is, and the document carries it under the host's nonce.
    let mut document =
        inkline_core::sanitize::sanitize_xhtml(b"<html><body><p>x</p></body></html>").unwrap();
    document.inject_script(NONCE, BRIDGE_SCRIPT).unwrap();
    let html = document.to_html();
    let after = html
        .split(&format!("<script nonce=\"{NONCE}\">"))
        .nth(1)
        .unwrap();
    assert!(
        after.starts_with('\n'),
        "the script text is escaped or altered: {after}"
    );
    assert!(after.contains("function buildIndex()"), "{after}");
}

#[test]
fn the_bridge_paints_the_themes_the_theme_stylesheets_paint() {
    for mode in [ThemeMode::Dark, ThemeMode::Sepia, ThemeMode::Light] {
        let theme = ReaderTheme::new(mode, FontPreset::Serif, 18, 1.75, 68).unwrap();
        for color in [
            &theme.background,
            &theme.text,
            &theme.text_secondary,
            &theme.link,
        ] {
            assert!(BRIDGE_SCRIPT.contains(color.as_str()), "{mode:?}: {color}");
        }
    }
    for (font, name) in [
        (FontPreset::Serif, "Source Han Serif SC"),
        (FontPreset::Sans, "Source Han Sans SC"),
        (FontPreset::Mono, "Cascadia Mono"),
    ] {
        let theme = ReaderTheme::new(ThemeMode::Dark, font, 18, 1.75, 68).unwrap();
        assert!(theme.to_css().unwrap().contains(name), "{name}");
        assert!(BRIDGE_SCRIPT.contains(name), "{name}");
    }
    // Every color an annotation can have is one the bridge knows: amber is the mark's own
    // color, the others are classes of their own.
    for color in ["'amber'", "'blue'", "'green'", "'rose'", "'slate'"] {
        assert!(BRIDGE_SCRIPT.contains(color), "{color}");
    }
    for color in ["blue", "green", "rose", "slate"] {
        assert!(BRIDGE_SCRIPT.contains(&format!("inkline-hl-{color}")));
    }
}

#[test]
fn the_workspace_tabs_are_remembered() {
    let dir = TempDir::new().unwrap();
    let app = InklineApp::open_at(dir.path().join("data")).unwrap();
    assert_eq!(
        app.get_workspace_tabs().unwrap(),
        inkline_ops::WorkspaceTabsState::default()
    );

    let book = dir.path().join("book.epub");
    fs::write(
        &book,
        EpubBuilder::epub3()
            .chapter("c", "text/c.xhtml", "<p>one</p><p>two</p>")
            .build(),
    )
    .unwrap();
    let book_id = app.open_book(&book).unwrap().summary.book_id;
    let state = inkline_ops::WorkspaceTabsState {
        tabs: vec![inkline_ops::WorkspaceTab {
            book_id: book_id.clone(),
            spine_index: 1,
            char_offset: 4,
        }],
        active_book_id: Some(book_id.clone()),
    };
    app.save_workspace_tabs(&state).unwrap();

    // What was saved is there for the next start, in another connection.
    let again = InklineApp::open_at(dir.path().join("data")).unwrap();
    assert_eq!(again.get_workspace_tabs().unwrap(), state);

    // Nothing saved is no tabs.
    let empty = InklineApp::open_at(TempDir::new().unwrap().path().join("data")).unwrap();
    assert_eq!(empty.get_workspace_tabs().unwrap().tabs.len(), 0);
}

#[test]
fn in_a_real_dom_the_bridge_reads_what_inkline_core_reads() {
    let node = match dom_check_available() {
        Ok(node) => node,
        Err(reason) => {
            eprintln!("DOM check skipped: {reason}");
            return;
        }
    };
    let dir = TempDir::new().unwrap();
    let fixtures = dir.path().join("fixtures");
    fs::create_dir(&fixtures).unwrap();

    let mut chapters: Vec<(String, String)> = CHAPTERS
        .iter()
        .map(|(name, body)| {
            let rendered = if *name == "interactive" {
                body.replace("{long_fn}", &"脚注测试词".repeat(300))
            } else {
                (*body).to_owned()
            };
            ((*name).to_owned(), rendered)
        })
        .collect();
    // Nesting as deep as the sanitizer lets a document get.
    chapters.push((
        "deep".to_owned(),
        format!(
            "{}core{}{}",
            "<span>".repeat(250),
            "</span>".repeat(250),
            "<p>after</p>"
        ),
    ));
    // A long chapter, as real books have them.
    let paragraph = "<p>数据库只需要做两件事情：当你给它数据时，它应当把数据保存下来；当你向他提问时，它应当把数据还给你。</p>";
    chapters.push(("long".to_owned(), paragraph.repeat(900)));

    let mut builder = EpubBuilder::epub3().title("Bridge fixtures");
    for (name, body) in &chapters {
        builder = builder
            .item(
                name,
                &format!("text/{name}.xhtml"),
                "application/xhtml+xml",
                "",
                xhtml_titled("Chapter", body).as_bytes(),
            )
            .spine(name, true);
    }
    let book = dir.path().join("book.epub");
    fs::write(&book, builder.build()).unwrap();

    let app = InklineApp::open_at(dir.path().join("data")).unwrap();
    let book_id = app.open_book(&book).unwrap().summary.book_id;
    let settings = ReaderSettings::default();
    for index in 0..chapters.len() {
        let html = app
            .render_chapter_html(&book_id, index, &settings, NONCE)
            .unwrap();
        fs::write(fixtures.join(format!("{index}.html")), html).unwrap();
        let text = app
            .read_chapter_text(&book_id, index, TextFormat::Text, 0, usize::MAX)
            .unwrap()
            .text;
        fs::write(fixtures.join(format!("{index}.txt")), text).unwrap();
    }

    let output = Command::new(node)
        .arg(BRIDGE_CHECK)
        .arg(&fixtures)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "the DOM check failed:\n{stdout}\n{stderr}"
    );
    eprintln!("{}", stdout.trim());

    let wl_output = Command::new(node)
        .arg(LIGHTBOX_WHITELIST_CHECK)
        .output()
        .unwrap();
    let wl_stdout = String::from_utf8_lossy(&wl_output.stdout);
    let wl_stderr = String::from_utf8_lossy(&wl_output.stderr);
    assert!(
        wl_output.status.success(),
        "the lightbox whitelist check failed:\n{wl_stdout}\n{wl_stderr}"
    );
    eprintln!("{}", wl_stdout.trim());
}

/// Node and the ui's `jsdom`, or why the DOM check cannot run.
fn dom_check_available() -> Result<&'static str, String> {
    let Ok(output) = Command::new("node").arg("--version").output() else {
        return Err("node is not installed".to_owned());
    };
    if !output.status.success() {
        return Err("node does not start".to_owned());
    }
    if !Path::new(UI_DIR)
        .join("node_modules/jsdom/package.json")
        .exists()
    {
        return Err(
            "the ui's dependencies are not installed (npm install in apps/desktop/ui)".to_owned(),
        );
    }
    Ok("node")
}
