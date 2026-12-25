//! Plain-text normalization, Unicode-scalar offsets and Markdown rendering.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::error::InklineError;
use crate::testutil::xhtml_titled;
use crate::text::{ExtractedChapter, char_range, extract_chapter_markdown, extract_chapter_text};

#[test]
fn plain_text_collapses_whitespace_and_breaks_blocks() {
    let chapter = extract_chapter_text(
        xhtml_titled(
            "Chapter & Title",
            r#"
        <h1>  Heading	with	tabs   and
        newlines </h1>
        <p>First <em>paragraph</em>   with&nbsp;nbsp.</p>
        <p>a<br>b</p>
        <ul><li>one</li><li>two</li></ul>
        <table><tr><td>r1c1</td><td>r1c2</td></tr></table>
        "#,
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(chapter.title.as_deref(), Some("Chapter & Title"));
    assert_eq!(
        chapter.plain_text,
        "Heading with tabs and newlines\n\
         First paragraph with\u{a0}nbsp.\n\
         a\nb\n\
         one\ntwo\n\
         r1c1\nr1c2"
    );
    assert_eq!(chapter.char_count, chapter.plain_text.chars().count());
}

#[test]
fn pre_content_is_preserved() {
    let source = "<html><head><title>pre</title></head><body><p>before</p>\
        <pre>  line 1\n\tline <b>2</b>  \nline 3\n</pre><p>after</p></body></html>";
    let chapter = extract_chapter_text(source.as_bytes()).unwrap();
    assert_eq!(
        chapter.plain_text,
        "before\n  line 1\n\tline 2  \nline 3\nafter"
    );
}

#[test]
fn cjk_offsets_are_unicode_scalars() {
    let chapter =
        extract_chapter_text(xhtml_titled("字", "<p>中🚀文𠀋字👨‍👩‍👧‍👦abc</p>").as_bytes()).unwrap();
    // 5 scalars, then a 7-scalar ZWJ family (4 emoji, 3 joiners), then 3 ASCII.
    let expected = "中🚀文𠀋字👨‍👩‍👧‍👦abc";
    assert_eq!(chapter.plain_text, expected);
    assert_eq!(chapter.char_count, 15);
    assert_ne!(chapter.char_count, expected.len());
    let text = &chapter.plain_text;
    assert_eq!(char_range(text, 0, 1).unwrap(), "中");
    assert_eq!(char_range(text, 3, 5).unwrap(), "𠀋字");
    assert_eq!(char_range(text, 5, 12).unwrap(), "👨‍👩‍👧‍👦");
    assert_eq!(char_range(text, 12, 15).unwrap(), "abc");
    assert_eq!(char_range(text, 15, 15).unwrap(), "");
    // Offsets must land on scalar boundaries and inside the text.
    assert!(matches!(
        char_range(text, 14, 16),
        Err(InklineError::InvalidArgument(_))
    ));
    assert!(matches!(
        char_range(text, 5, 3),
        Err(InklineError::InvalidArgument(_))
    ));
    assert_eq!(
        char_range(text, 1, 2).unwrap().chars().count(),
        1,
        "a 4-byte emoji is one character"
    );
}

#[test]
fn text_skips_non_visible_content() {
    let source = "<html><head><title>Doc title</title><style>p{}</style></head><body>\
        <p>visible</p><script>var invisible = 1;</script><noscript>noscript text</noscript>\
        <template>template text</template><input value=\"form value\">\
        <svg><title>svg tooltip</title><text>svg label</text></svg><p>last</p></body></html>";
    let chapter = extract_chapter_text(source.as_bytes()).unwrap();
    assert_eq!(chapter.plain_text, "visible\nsvg label\nlast");
    assert_eq!(chapter.title.as_deref(), Some("Doc title"));
    // Title preference: first h1 beats an empty title, h1 beats h2.
    let by_heading = extract_chapter_text(
        xhtml_titled(
            "",
            "<div><h2>skipped</h2></div><p>x</p><h1>Real Heading</h1>",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(by_heading.title.as_deref(), Some("Real Heading"));
}

#[test]
fn markdown_keeps_structure() {
    let source = xhtml_titled(
        "Title",
        r#"
        <h1>Chapter *1*</h1>
        <p>Some <em>emphasis</em>, <strong>bold</strong>, <code>a `b`</code> and a <a href="text/ch2.xhtml#p (1)">link</a>.</p>
        <p>Plot <img src="images/plot.png" alt="the plot"> follows.</p>
        <blockquote><p>Quoted line</p></blockquote>
        <ul><li>first</li><li>second<ul><li>nested</li></ul></li></ul>
        <ol><li>one</li><li>two</li></ol>
        <pre><code>if (a &lt; b) { x(); }</code></pre>
        <table><tr><th>k</th><th>v</th></tr><tr><td>1</td><td>a | b</td></tr></table>
        <hr>
        <p># not a heading</p>
        <p><script>hidden()</script><a href="https://example.com/x">external</a> and <b>unterminated</p>
        "#,
    );
    let markdown = extract_chapter_markdown(source.as_bytes()).unwrap();
    let expected = [
        "# Chapter \\*1\\*",
        "Some *emphasis*, **bold**, `` a `b` `` and a [link](<text/ch2.xhtml#p (1)>).",
        "Plot ![the plot](<images/plot.png>) follows.",
        "> Quoted line",
        "- first\n- second\n  - nested",
        "1. one\n2. two",
        "```\nif (a < b) { x(); }\n```",
        "| k | v |\n| --- | --- |\n| 1 | a \\| b |",
        "---",
        "\\# not a heading",
        "[external](<https://example.com/x>) and **unterminated**",
    ]
    .join("\n\n");
    assert_eq!(markdown, expected);
}

#[test]
fn empty_or_bodyless_documents_yield_empty_text() {
    assert_eq!(
        extract_chapter_text(b"").unwrap(),
        ExtractedChapter::default()
    );
    let titled =
        extract_chapter_text(b"<html><head><title>only a title</title></head></html>").unwrap();
    assert_eq!(titled.plain_text, "");
    assert_eq!(titled.char_count, 0);
    assert_eq!(titled.title.as_deref(), Some("only a title"));
    let frameset =
        extract_chapter_text(b"<!DOCTYPE html><frameset><frame src=\"x\"></frameset>").unwrap();
    assert_eq!(frameset.plain_text, "");
    assert_eq!(
        extract_chapter_markdown(b"<frameset></frameset>").unwrap(),
        ""
    );
}

#[test]
fn styles_and_svg_descriptions_are_not_text() {
    // Review M1-05: inline CSS and the non-rendered parts of an SVG image are not chapter text.
    let source = "<html><head><title>T</title></head><body><style>p { color: red; }</style><p>Hello</p>\
        <svg><style>.a{fill:red}</style><desc>hidden description</desc><defs><text>hidden definition</text></defs>\
        <title>tip</title><text>Diagram</text></svg><pre>code<style>x{}</style>tail</pre></body></html>";
    let chapter = extract_chapter_text(source.as_bytes()).unwrap();
    assert_eq!(chapter.plain_text, "Hello\nDiagram\ncodetail");
    assert_eq!(
        extract_chapter_markdown(source.as_bytes()).unwrap(),
        "Hello\n\nDiagram\n\n```\ncodetail\n```"
    );
}

#[test]
fn markdown_headings_carry_their_level() {
    // Review M1-06: the level is the digit in the tag name, and an empty heading is dropped.
    let source = xhtml_titled(
        "T",
        "<h1>H1</h1><h2>H2 <em>em</em></h2><h3>H3</h3><h4>H4</h4><h5>H5</h5><h6>H6</h6>\
         <h1></h1><h2>   </h2><h4><span></span></h4><h7>not a heading</h7>",
    );
    assert_eq!(
        extract_chapter_markdown(source.as_bytes()).unwrap(),
        "# H1\n\n## H2 *em*\n\n### H3\n\n#### H4\n\n##### H5\n\n###### H6\n\nnot a heading"
    );
}
