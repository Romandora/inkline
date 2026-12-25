//! Sanitizer behaviour on hostile markup: scripts, URL schemes, mXSS, deep nesting, and the
//! guards on theme / bridge injection.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{
    FontPreset, ReaderTheme, SanitizedDocument, ThemeMode, policy, sanitize_css, sanitize_svg,
    sanitize_xhtml,
};
use crate::error::InklineError;
use crate::text::extract_chapter_text;

fn html(body: &str) -> String {
    sanitize_xhtml(body.as_bytes()).unwrap().to_html()
}

/// Nothing in the sanitized tree may be a script or carry an event handler.
fn assert_no_active_content(doc: &SanitizedDocument) {
    for idx in doc.descendants(doc.root()) {
        if let Some(el) = doc.element(idx) {
            assert_ne!(el.name(), "script", "script element in {:?}", el.name());
            for (name, _) in &el.attrs {
                assert!(
                    !name.starts_with("on"),
                    "event handler {name} survived on {}",
                    el.name()
                );
            }
        }
    }
}

fn assert_absent(haystack: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            !haystack.contains(needle),
            "{needle:?} survived in:\n{haystack}"
        );
    }
}

#[test]
fn scripts_and_event_handlers_are_removed() {
    let out = html(
        r#"<html><head><title>T &amp; t</title><script>alert(1)</script></head><body onload="alert(2)"><p onclick="alert(3)" class="k" id="p">Hi &lt;b&gt;</p><img src="pic.png" alt="A" onerror="alert(4)" width="10"><svg onload="alert(5)"></svg><div data-x="1" aria-label="y" srcdoc="x" formaction="y" nonce="n" is="x">ok</div></body></html>"#,
    );
    assert_eq!(
        out,
        r#"<!DOCTYPE html><html><head><title>T &amp; t</title></head><body><p class="k" id="p">Hi &lt;b&gt;</p><img src="pic.png" alt="A" width="10"><svg></svg><div data-x="1" aria-label="y">ok</div></body></html>"#
    );
}

#[test]
fn javascript_and_data_urls_are_rejected() {
    let out = html(
        r##"<body><a id="a" href="javascript:alert(1)">x</a><a id="b" href="  JaVaScRiPt:alert(1)">x</a><a id="c" href="java&#9;script:alert(1)">x</a><a id="d" href="vbscript:msgbox(1)">x</a><a id="e" href="data:text/html;base64,PHNjcmlwdD4=">x</a><img id="f" src="data:text/html;base64,PHNjcmlwdD4=" alt="f"><img id="g" src="data:image/svg+xml;base64,PHN2Zy8+" alt="g"><img id="h" src="data:image/png;base64,iVBORw0KGgo=" alt="h"><a id="i" href="#fn1">x</a><a id="j" href="mailto:a@b.c">x</a><img id="k" src="//evil.example/t.png" alt="k"></body>"##,
    );
    assert_eq!(
        out,
        r##"<!DOCTYPE html><html><head></head><body><a id="a">x</a><a id="b">x</a><a id="c">x</a><a id="d">x</a><a id="e">x</a><img id="f" alt="f"><img id="g" alt="g"><img id="h" src="data:image/png;base64,iVBORw0KGgo=" alt="h"><a id="i" href="#fn1">x</a><a id="j">x</a><img id="k" alt="k"></body></html>"##
    );
}

#[test]
fn external_links_marked_and_external_resources_stripped() {
    let out = html(
        r#"<html><head>
        <link rel="stylesheet" href="https://evil.example/x.css">
        <link rel="stylesheet" href="style.css">
        <link rel="stylesheet" href="../shared/book.css">
        <base href="https://evil.example/">
        <link rel="import" href="x.html">
        </head><body>
        <a href="https://example.com/page">ext</a>
        <a href="//example.com/page">proto</a>
        <a href="HTTP://example.com/page">upper</a>
        <a href="ch2.xhtml#top">local</a>
        <a href="ch3.xhtml" data-inkline-external="true">spoof</a>
        <img src="https://evil.example/x.png" alt="t">
        <img src="../images/pic%20a.png" alt="local pic">
        <video src="https://evil.example/v.mp4" poster="https://evil.example/p.jpg"></video>
        <video src="media/v.mp4" poster="media/p.jpg"></video>
        <audio src="https://evil.example/a.mp3"></audio>
        </body></html>"#,
    );
    assert_absent(&out, &["evil.example", "<base", "rel=\"import\""]);
    for kept in [
        "<link rel=\"stylesheet\" href=\"style.css\">",
        "<link rel=\"stylesheet\" href=\"../shared/book.css\">",
        "<a href=\"https://example.com/page\" data-inkline-external=\"true\">ext</a>",
        "<a href=\"//example.com/page\" data-inkline-external=\"true\">proto</a>",
        "<a href=\"HTTP://example.com/page\" data-inkline-external=\"true\">upper</a>",
        "<a href=\"ch2.xhtml#top\">local</a>",
        "<a href=\"ch3.xhtml\">spoof</a>",
        "<img alt=\"t\">",
        "<img src=\"../images/pic%20a.png\" alt=\"local pic\">",
        "<video></video>",
        "<video src=\"media/v.mp4\" poster=\"media/p.jpg\"></video>",
        "<audio></audio>",
    ] {
        assert!(out.contains(kept), "{kept} missing from:\n{out}");
    }
    assert_eq!(out.matches(policy::EXTERNAL_LINK_ATTR).count(), 3);
}

#[test]
fn dangerous_elements_removed_with_content() {
    let out = html(
        r#"<body><iframe src="https://evil.example">fallback</iframe><object data="x">fallback</object>
        <embed src="x"><form action="x"><input name="q" value="v"><button>Go</button><textarea>text</textarea><select><option>o</option></select></form>
        <template><img src=x onerror=alert(1)></template><canvas>c</canvas><math><mi>x</mi></math>
        <font color="red" size="3">styled</font><marquee>scrolling</marquee><custom-tag data-x="1">custom</custom-tag>
        <noscript><p title="</noscript><img src=x onerror=alert(1)>">trailing text</p></noscript>
        <style>p{color:red}body{background:url(https://evil.example/x.png)}</style>
        <meta http-equiv="refresh" content="0;url=https://evil.example/"><meta name="viewport" content="width=device-width">
        </body>"#,
    );
    assert_absent(
        &out,
        &[
            "iframe",
            "object",
            "embed",
            "<form",
            "<input",
            "<button",
            "textarea",
            "<select",
            "<option",
            "template",
            "canvas",
            "math",
            "<mi",
            "<font",
            "marquee",
            "custom-tag",
            "noscript",
            "fallback",
            "onerror",
            "evil.example",
            "http-equiv",
        ],
    );
    for kept in [
        "styledscrollingcustom",
        "<style>p{color:red}body{background:}</style>",
        r#"<meta name="viewport" content="width=device-width">"#,
        // The classic </noscript> trick: what follows is parsed as ordinary body content, and
        // the smuggled image comes out without its event handler.
        "<img src=\"x\">&quot;&gt;trailing text<p></p>",
    ] {
        assert!(out.contains(kept), "{kept} missing from:\n{out}");
    }
}

#[test]
fn inline_svg_is_sanitized() {
    let out = html(
        r##"<body><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="50" onload="alert(1)" xmlns:xlink="http://www.w3.org/1999/xlink">
        <script>alert(1)</script><foreignObject><body xmlns="http://www.w3.org/1999/xhtml"><img src=x onerror=alert(1)></body></foreignObject>
        <animate attributeName="href" to="javascript:alert(1)"/><set attributeName="onmouseover" to="alert(1)"/>
        <a href="javascript:alert(1)"><rect width="10" height="10" fill="red" stroke="url(#grad)"/></a>
        <a xlink:href="https://evil.example/x"><circle r="5"/></a>
        <linearGradient id="grad"><stop stop-color="red"/></linearGradient>
        <image href="https://evil.example/x.png" width="10" height="10"/>
        <image href="data:image/svg+xml;base64,PHN2Zy8+" width="1" height="1"/>
        <image href="../images/a.png" xlink:href="../images/b.png" width="1" height="1"/>
        <image href="../images/c.png" fill="url(javascript:alert(1))"/>
        <use href="#grad" xlink:href="#grad"/>
        <text x="5" y="5" font-size="12">Hi</text><title>Tip</title><desc>D</desc>
        <path d="M0 0 L10 10" style="fill:url(#grad);stroke:url(https://evil.example/s)" transform="scale(2)"/>
        </svg></body>"##,
    );
    assert_absent(
        &out,
        &[
            "script",
            "foreignObject",
            "animate",
            "linearGradient",
            "<stop",
            "evil.example",
            "javascript",
            "onload",
            "onerror",
            "xmlns",
            "xlink",
            "data:image/svg",
            "<a",
            "<set",
        ],
    );
    for kept in [
        r#"<svg viewBox="0 0 100 100" width="50">"#,
        r#"<rect width="10" height="10" fill="red" stroke="url(#grad)"></rect>"#,
        r#"<circle r="5"></circle>"#,
        r#"<image width="10" height="10"></image>"#,
        r#"<image href="../images/a.png" width="1" height="1"></image>"#,
        r#"<image href="../images/c.png"></image>"#,
        r##"<use href="#grad"></use>"##,
        r##"<text x="5" y="5" font-size="12">Hi</text>"##,
        "<title>Tip</title><desc>D</desc>",
        r#"<path d="M0 0 L10 10" style="fill:url(#grad);stroke:" transform="scale(2)"></path>"#,
    ] {
        assert!(out.contains(kept), "{kept} missing from:\n{out}");
    }
}

#[test]
fn standalone_svg_is_sanitized_as_xml() {
    let svg = sanitize_svg(
        r##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><script>alert(1)</script><style>@import url(https://evil.example/x.css);path{fill:url(#g)}</style><path d="M0 0" fill="url(#g)"/><image href="http://evil.example/x.png"/><text y="1">你好</text></svg><script>alert(2)</script>"##
            .as_bytes(),
    )
    .unwrap();
    let xml = svg.to_svg_xml();
    assert_eq!(
        xml,
        r#"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><style>path{fill:url(#g)}</style><path d="M0 0" fill="url(#g)"></path><image></image><text y="1">你好</text></svg>"#
    );
    assert!(roxmltree::Document::parse(&xml).is_ok(), "{xml}");
    assert!(matches!(
        sanitize_svg(b"<html><body><p>no svg here</p></body></html>"),
        Err(InklineError::InvalidEpub(_))
    ));
}

#[test]
fn css_imports_and_external_urls_stripped_local_kept() {
    let css = sanitize_css(
        br#"@import url(https://evil.example/a.css);
        @import "local.css" screen;
        @import 'https://evil.example/b.css';
        a { background: url("https://evil.example/a.png") no-repeat; }
        b { background: url(../images/b.png) repeat-x; }
        c { background: URL(data:text/html;base64,PHM=); }
        d { width: expression(alert(1)); behavior: url(x.htc); }
        e::before { content: "</style><img src=x onerror=alert(1)>"; }
        f { background: u\72l(JaVaScRiPt:alert(1)); }
        g { background-image: image-set("https://evil.example/a.png" 1x, "local.png" 2x); }
        h { background: url("data:image/svg+xml;utf8,<svg onload=alert(1)>"); }
        i { filter: url(https://evil.example/f.svg#blur); }
        @media screen { j { color: red } }
        @font-face { font-family: X; src: url(fonts/x.woff2) format("woff2"); }
        <!-- k { color: blue } -->
    "#,
    )
    .unwrap();
    assert_absent(
        &css,
        &[
            "evil.example",
            "expression",
            "</style>",
            "<img",
            "javascript",
            "JaVaScRiPt",
            "data:text/html",
            "<svg",
            "<!--",
        ],
    );
    for kept in [
        "@import \"local.css\" screen;",
        "url(../images/b.png)",
        "url(x.htc)",
        "\\3c /style>\\3c img src=x onerror=alert(1)>",
        " 1x, \"local.png\" 2x)",
        "@media screen { j { color: red } }",
        "url(fonts/x.woff2) format(\"woff2\")",
    ] {
        assert!(css.contains(kept), "{kept} missing from:\n{css}");
    }
    // The serializer is a fixed point: sanitizing its own output changes nothing.
    assert_eq!(sanitize_css(css.as_bytes()).unwrap(), css);
}

#[test]
fn sanitizer_output_reparses_without_injection() {
    let hostile = r#"<html><head><title>&lt;/title&gt;&lt;img src=x onerror=alert(1)&gt;</title>
        <style>p{content:"</style><img src=x onerror=alert(1)>"}</style></head>
        <body><img src="x.png" alt="&lt;/img&gt;&lt;img src=y onerror=alert(1)&gt;">
        <div title="&quot;&gt;&lt;img src=z onerror=alert(1)&gt;" data-a="&#60;script&#62;alert(1)&lt;/script&#62;">t</div>
        <svg></p><style><a id="</style><img src=1 onerror=alert(1)>"></style></svg>
        <noscript><p title="</noscript><img src=x onerror=alert(1)>">x</p></noscript>
        <table><tr><td>a</td></tr>stray</table>
        <p>1<p>2
        <pre>
pre text</pre>
        <a href="https://example.com/?a=1&amp;b=2">link</a><a href="ch1.xhtml" data-inkline-external="true">marked</a></body></html>"#;
    let first = sanitize_xhtml(hostile.as_bytes()).unwrap();
    assert_no_active_content(&first);
    let output = first.to_html();
    // The payloads would only show up unescaped if they had broken out of their context.
    assert_absent(
        &output,
        &[
            "<img src=x",
            "<img src=y",
            "<img src=z",
            "<img src=1",
            "<script",
        ],
    );
    let second = sanitize_xhtml(output.as_bytes()).unwrap();
    assert_no_active_content(&second);
    assert_eq!(second.to_html(), output, "sanitizing is not idempotent");
}

#[test]
fn nonce_and_bridge_injection_validated() {
    let mut doc =
        sanitize_xhtml(b"<html><head><title>t</title></head><body><p>body text</p></body></html>")
            .unwrap();
    const NONCE: &str = "dGhpcy1pcy1hLXNpbXBsZS1ub25jZQ==";
    for bad_nonce in [
        "",
        "too-short",
        "has space in it and is long",
        "éééééééééééééééééééé",
    ] {
        assert!(
            matches!(
                doc.inject_script(bad_nonce, "x"),
                Err(InklineError::InvalidArgument(_))
            ),
            "{bad_nonce:?}"
        );
    }
    for bad_source in [
        "x</script><img src=1>",
        "<!-- comment",
        "a <SCRIPT",
        "</ScRiPt>",
    ] {
        assert!(
            matches!(
                doc.inject_script(NONCE, bad_source),
                Err(InklineError::InvalidArgument(_))
            ),
            "{bad_source:?}"
        );
    }
    for bad_id in ["", "has space", "<i>"] {
        assert!(
            matches!(
                doc.inject_style(bad_id, "p{}"),
                Err(InklineError::InvalidArgument(_))
            ),
            "{bad_id:?}"
        );
    }
    assert!(matches!(
        doc.inject_style(&"x".repeat(129), "p{}"),
        Err(InklineError::InvalidArgument(_))
    ));
    assert!(matches!(
        doc.inject_style("ok", "p{}</style><img src=1 onerror=alert(1)>"),
        Err(InklineError::InvalidArgument(_))
    ));

    doc.apply_theme(&ReaderTheme::default()).unwrap();
    doc.inject_script(NONCE, "if (a < b && c > d) { window.bridge.ready(); }")
        .unwrap();
    let out = doc.to_html();
    let (head, body) = out.split_once("</style></head>").unwrap();
    assert!(head.contains("<style id=\"inkline-theme\">:root{--inkline-bg:#16171A"));
    assert_eq!(
        body,
        "<body><p>body text</p><script nonce=\"dGhpcy1pcy1hLXNpbXBsZS1ub25jZQ==\">if (a < b && c > d) { window.bridge.ready(); }</script></body></html>"
    );

    let mut image = sanitize_svg(b"<svg><rect width=\"1\" height=\"1\"/></svg>").unwrap();
    assert!(matches!(
        image.apply_theme(&ReaderTheme::default()),
        Err(InklineError::InvalidArgument(_))
    ));
    assert!(matches!(
        image.inject_script(NONCE, "x"),
        Err(InklineError::InvalidArgument(_))
    ));
}

#[test]
fn themes_are_validated_and_serialize() {
    assert!(ReaderTheme::new(ThemeMode::Sepia, FontPreset::Sans, 20, 1.6, 60).is_ok());
    for (size, line_height, width) in [
        (7, 1.6, 60),
        (97, 1.6, 60),
        (20, 0.7, 60),
        (20, 4.1, 60),
        (20, 1.6, 19),
        (20, 1.6, 201),
    ] {
        assert!(
            ReaderTheme::new(ThemeMode::Light, FontPreset::Mono, size, line_height, width).is_err()
        );
    }
    let css = ReaderTheme::default().to_css().unwrap();
    assert_eq!(
        css,
        ":root{--inkline-bg:#16171A;--inkline-fg:#E4E6EB;--inkline-fg-muted:#8E939E;--inkline-link:#5B8DEF}\
         html{background:#16171A!important}\
         body{background-color:#16171A!important;color:#E4E6EB!important;font-family:\"Source Han Serif SC\", \"Noto Serif CJK SC\", \"Songti SC\", SimSun, serif!important;\
         font-size:18px!important;line-height:1.75!important;max-width:68ch;\
         margin:0 auto;padding:24px}\
         a{color:#5B8DEF}\
         img,svg,video{max-width:100%!important;height:auto}"
    );
    let sepia = ReaderTheme::new(ThemeMode::Sepia, FontPreset::Sans, 22, 1.5, 50)
        .unwrap()
        .to_css()
        .unwrap();
    assert!(sepia.contains("--inkline-bg:#F6F1E5"));
    assert!(sepia.contains("font-size:22px!important"));
    assert!(sepia.contains("line-height:1.5!important"));
    assert!(sepia.contains("max-width:50ch;"));
    assert_absent(&sepia, &["</style", "<"]);
}

#[test]
fn nesting_depth_is_bounded_on_the_parsed_tree() {
    // The depth is measured on the tree the HTML parser builds, so it is exact: no document
    // gets past the limit whatever its markup looks like, and nothing well-formed is refused.
    const LIMIT: usize = 256;
    // `nest` wraps its content in `<html><body>`, two of the counted levels.
    const OVER: usize = LIMIT - 1;
    const FINE: usize = LIMIT - 2;
    let nest = |start: &str, end: &str, depth: usize| {
        format!(
            "<html><body>{}leaf{}</body></html>",
            start.repeat(depth),
            end.repeat(depth)
        )
    };
    let is_refused = |source: &str| {
        matches!(
            sanitize_xhtml(source.as_bytes()),
            Err(InklineError::InvalidEpub(_))
        )
    };

    assert!(is_refused(&nest("<div>", "</div>", OVER)));
    assert!(is_refused(&nest("<div>", "</div>", 2_000)));
    let fine = nest("<div>", "</div>", FINE);
    assert_eq!(
        sanitize_xhtml(fine.as_bytes())
            .unwrap()
            .to_html()
            .matches("<div>")
            .count(),
        FINE
    );
    assert_eq!(
        extract_chapter_text(fine.as_bytes()).unwrap().plain_text,
        "leaf"
    );

    // In HTML content `/>` is ignored, so these do nest; void elements never do.
    assert!(is_refused(&nest("<x/>", "", OVER)));
    assert!(is_refused(&nest("<circle/>", "", OVER)));
    assert!(!is_refused(&nest("<br/>", "", 20_000)));
    // Inside SVG content `/>` closes the element.
    let shapes = format!("<svg>{}", "<path d='M0 0'/>".repeat(5_000));
    assert_eq!(
        sanitize_xhtml(shapes.as_bytes())
            .unwrap()
            .to_html()
            .matches("<path")
            .count(),
        5_000
    );

    // Each of these returns the parser to HTML content, where `/>` nests again.
    let nested = "<x/>".repeat(LIMIT + 1);
    for leaves_foreign_content in [
        format!("<p><svg></p>{nested}"),
        format!("<svg><p>{nested}"),
        format!("<svg><desc>{nested}"),
        format!("<svg><foreignObject>{nested}"),
        format!("<svg><g></p>{nested}"),
    ] {
        assert!(
            is_refused(&leaves_foreign_content),
            "{leaves_foreign_content:.60}"
        );
    }
    // A nested svg inside an integration point is foreign content again.
    assert!(!is_refused(&format!(
        "<svg><desc><svg>{}{}</desc></svg>",
        "<path/>".repeat(LIMIT + 1),
        "</svg>"
    )));

    // Breadth is not depth, and quoted attributes, raw text and `>` in text are not tags.
    assert!(!is_refused(&"<p>paragraph</p>".repeat(20_000)));
    assert!(!is_refused(&"<div class=\"a\">block</div>".repeat(20_000)));
    assert!(!is_refused(
        "<div title=\"a/>b \">text <b and <script>if (a<b) { x(); }</script> 3 < 4 > 2</div>"
    ));
}

/// Review M1-02. The depth guard used to be a lexical guess, and each of these slipped past
/// it. In the tree the HTML parser really builds, each is nested deeper than the limit.
#[test]
fn depth_guard_holds_against_tag_soup() {
    let deep = format!("{}leaf{}", "<div>".repeat(600), "</div>".repeat(600));
    // "In select" mode ignores every div tag, open or close, until `</select>`.
    let select = format!(
        "<div>{}<select>{}</select>{}leaf",
        "<div>".repeat(250),
        "</div>".repeat(250),
        "<div>".repeat(250)
    );
    for source in [
        // Text after a comment is not a tag, and an unclosed quote in it is not an attribute.
        format!("<!-- --> a=\"{deep}"),
        // `<!-->` is a complete comment; `<![CDATA[` in HTML content ends at the first `>`.
        format!("<!-->{deep}-->"),
        format!("<![CDATA[>{deep}"),
        // `<xscript>` does not end a script; `</script>` does, and what follows nests.
        format!("<script>var a = '<xscript>';</script>{deep}"),
        select,
        // MathML text integration points take HTML start tags, `/>` included.
        format!("<math><mi>{}leaf</mi></math>", "<x/>".repeat(300)),
    ] {
        assert!(
            matches!(
                sanitize_xhtml(source.as_bytes()),
                Err(InklineError::InvalidEpub(_))
            ),
            "{}",
            &source[..70]
        );
    }
}

#[test]
fn parse_budgets_stop_what_the_depth_limit_does_not() {
    use super::{ParseBudgets, parse_html_within};

    // Deep enough for every start tag to cost a scan of the open elements, and then many
    // tags: cheap to write, expensive to parse — and within the depth limit.
    let wide_deep = format!(
        "{}{}{}",
        "<div>".repeat(200),
        "<p>x</p>".repeat(400),
        "</div>".repeat(200)
    );
    let outcome = |work: usize, nodes: usize| match parse_html_within(
        wide_deep.as_bytes(),
        "chapter",
        ParseBudgets { work, nodes },
    ) {
        Err(InklineError::InvalidEpub(msg)) => msg,
        Err(other) => format!("unexpected error: {other}"),
        Ok(_) => "accepted".to_owned(),
    };
    assert_eq!(
        outcome(10_000, usize::MAX),
        "chapter exceeds the HTML parsing work budget"
    );
    assert_eq!(
        outcome(usize::MAX, 100),
        "chapter contains more than 100 elements"
    );
    // The shipped budgets are far above what any real document needs, this one included.
    assert!(sanitize_xhtml(wide_deep.as_bytes()).is_ok());
}

#[test]
fn parser_output_does_not_depend_on_input_pieces() {
    // Input reaches the parser in 256-byte pieces. Whatever falls on a piece boundary — a
    // multi-byte character, a tag, a raw-text element — must come out the same.
    let tail = "<p>你好 <b>世界</b></p><script>if (a<b) { x(); }</script><style>p{}</style>\
        <pre>\npre</pre><svg><desc><img src=\"a.png\"></desc></svg><p>end</p>";
    let expected = html(&format!("<p></p>{tail}"))
        .split_once("<p></p>")
        .unwrap()
        .1
        .to_owned();
    for pad in 0..700 {
        let rest = html(&format!("<p>{}</p>{tail}", "x".repeat(pad)))
            .split_once("</p>")
            .unwrap()
            .1
            .to_owned();
        assert_eq!(rest, expected, "boundary shifted by {pad} bytes");
    }
}

#[test]
fn oversized_inputs_are_refused() {
    let oversized = vec![b' '; 16 * 1024 * 1024 + 1];
    assert!(matches!(
        sanitize_xhtml(&oversized),
        Err(InklineError::ResourceTooLarge(_))
    ));
    assert!(matches!(
        sanitize_svg(&oversized),
        Err(InklineError::ResourceTooLarge(_))
    ));
    assert!(matches!(
        sanitize_css(&oversized),
        Err(InklineError::ResourceTooLarge(_))
    ));
}

/// Review M1-01: functions, blocks and `@import` preludes all count towards the nesting limit.
#[test]
fn css_nesting_is_bounded_everywhere() {
    use super::css::MAX_BLOCK_DEPTH;

    let functions = format!("{}1{}", "a(".repeat(500), ")".repeat(500));
    let blocks = format!(
        "@media {}p{{color:red}}{}",
        "{".repeat(500),
        "}".repeat(500)
    );
    let imports = format!("@import \"x.css\" supports({functions});");
    for (css, open, close) in [
        (functions.as_str(), "a(", ")"),
        (blocks.as_str(), "{", "}"),
        (imports.as_str(), "(", ")"),
    ] {
        let out = sanitize_css(css.as_bytes()).unwrap();
        // The block one level past the limit is kept, but emptied.
        assert_eq!(out.matches(open).count(), MAX_BLOCK_DEPTH + 1, "{out}");
        assert_eq!(out.matches(close).count(), MAX_BLOCK_DEPTH + 1, "{out}");
        assert_absent(&out, &["1", "color:red"]);
        assert_eq!(
            sanitize_css(out.as_bytes()).unwrap(),
            out,
            "not a fixed point"
        );
    }
    // The same holds for a stylesheet inside a document.
    let out = html(&format!("<head><style>{functions}</style></head>"));
    assert_eq!(out.matches("a(").count(), MAX_BLOCK_DEPTH + 1, "{out}");

    // Nesting up to the limit is kept exactly as it is.
    let fine = format!(
        "{}1{}",
        "a(".repeat(MAX_BLOCK_DEPTH),
        ")".repeat(MAX_BLOCK_DEPTH)
    );
    assert_eq!(sanitize_css(fine.as_bytes()).unwrap(), fine);
}

/// Review M1-03: `data:` in a stylesheet is a whitelist — bitmap images and fonts, base64.
#[test]
fn css_data_urls_are_a_whitelist() {
    for (css, kept) in [
        // The payloads of the review, with the spacing and case variants of the first.
        (
            "a{background:url(\"data: image/svg+xml;base64,PHN2Zy8+\")}",
            false,
        ),
        (
            "a{background:url(data:image/svg+xml;base64,PHN2Zy8+)}",
            false,
        ),
        (
            "a{background:URL(DATA:IMAGE/SVG+XML;base64,PHN2Zy8+)}",
            false,
        ),
        ("a{background:url(data:text/javascript,alert(1))}", false),
        (
            "a{background:url(data:application/xhtml+xml,<html/>)}",
            false,
        ),
        ("@import url(data:image/svg+xml;base64,PHN2Zy8+);", false),
        // A bitmap image type, but not base64 — or not valid base64, or with a parameter.
        ("a{background:url(data:image/png,iVBORw0KGgo)}", false),
        (
            "a{background:url(data:image/png;base64,iVBORw0KGgo!!!)}",
            false,
        ),
        ("a{background:url(data:image/png;base64,)}", false),
        (
            "a{background:url(data:image/png;charset=utf-8;base64,iVBORw0KGgo=)}",
            false,
        ),
        ("a{background:url(data:video/mp4;base64,AAAA)}", false),
        // Bitmap images and fonts, base64-encoded.
        (
            "a{background:url(data:image/png;base64,iVBORw0KGgo=)}",
            true,
        ),
        ("a{background:url(data:image/webp;base64,UklGRg==)}", true),
        (
            "@font-face{src:url(data:font/woff2;base64,d09GMgAB) format(\"woff2\")}",
            true,
        ),
        (
            "@font-face{src:url(data:application/font-woff;base64,d09GRgAB)}",
            true,
        ),
    ] {
        let out = sanitize_css(css.as_bytes()).unwrap();
        assert_eq!(
            out.to_ascii_lowercase().contains("data:"),
            kept,
            "{css} -> {out}"
        );
    }
}

/// Review M1-04: a standalone SVG image is serialized as XML, so nothing of the HTML
/// vocabulary and no character outside XML 1.0 may be in it.
#[test]
fn standalone_svg_is_well_formed_xml() {
    let svg = sanitize_svg(
        br#"<svg xmlns="http://www.w3.org/2000/svg"><desc><img src="a.png">before<br>after<hr><p>p</p></desc><title><b>t</b></title><text>a&#1;b&#xFFFE;c</text></svg>"#,
    )
    .unwrap();
    let xml = svg.to_svg_xml();
    assert_eq!(
        xml,
        r#"<?xml version="1.0" encoding="UTF-8"?><svg xmlns="http://www.w3.org/2000/svg"><desc>beforeafterp</desc><title>t</title><text>abc</text></svg>"#
    );
    assert!(roxmltree::Document::parse(&xml).is_ok(), "{xml}");
    // The same markup inside a chapter keeps its HTML elements: that output is HTML, not XML.
    assert!(
        html(r#"<body><svg><desc><img src="a.png"><br></desc></svg></body>"#)
            .contains("<desc><img src=\"a.png\"><br></desc>")
    );
}

/// Review M1-10: `<meta charset>` is a kept form of `meta`, so its attribute is reachable.
#[test]
fn meta_charset_is_kept() {
    let out = html(
        r#"<head><meta charset="utf-8"><meta charset="UTF-8" http-equiv="refresh" content="1"><meta></head><body><meta charset="gb18030"></body>"#,
    );
    assert!(out.contains(r#"<meta charset="utf-8">"#), "{out}");
    assert!(out.contains(r#"<meta charset="gb18030">"#), "{out}");
    assert_eq!(out.matches("<meta").count(), 2, "{out}");
}

/// An element may carry as many attributes as the size limit allows, and every `data-*` one is
/// kept: de-duplicating them must not take quadratic time. (Found while fixing M1-02.)
#[test]
fn many_attributes_are_kept_in_order() {
    let source: String = (0..20_000).map(|i| format!(" data-n{i}=\"{i}\"")).collect();
    let out = html(&format!("<p{source}>x</p>"));
    assert_eq!(out.matches(" data-n").count(), 20_000, "{out:.80}");
    assert!(out.contains(" data-n0=\"0\"") && out.contains(" data-n19999=\"19999\""));
}
