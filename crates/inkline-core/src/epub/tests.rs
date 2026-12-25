//! EPUB packages built in memory by `EpubBuilder`: well-formed EPUB 2 / 3, boundary cases and
//! malicious archives. No binary fixture is downloaded or checked in.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;

use super::{EpubArchive, EpubBook, EpubVersion};
use crate::book_id::BookId;
use crate::error::InklineError;
use crate::testutil::{
    EpubBuilder, OPF_PATH, TocSrc, XHTML_MEDIA_TYPE, container_xml, xhtml, xhtml_titled,
};
use zip::CompressionMethod;

fn open(bytes: &[u8]) -> Result<EpubArchive<Cursor<&[u8]>>, InklineError> {
    EpubArchive::from_reader(Cursor::new(bytes), "fallback title")
}

/// Builds the fixture and opens it; the archive owns the bytes.
fn open_built(builder: EpubBuilder) -> Result<EpubArchive<Cursor<Vec<u8>>>, InklineError> {
    EpubArchive::from_reader(Cursor::new(builder.build()), "fallback title")
}

fn toc_shape(book: &EpubBook) -> Vec<(String, Option<usize>)> {
    book.toc
        .iter()
        .map(|entry| (entry.label.clone(), entry.spine_index))
        .collect()
}

#[test]
fn epub3_parses_package_nav_toc_and_cover() {
    let bytes = EpubBuilder::epub3()
        .title("三国演义")
        .author("罗贯中")
        .language("zh")
        .chapter(
            "c1",
            "text/ch1.xhtml",
            "<h1>第一回</h1><p>话说天下大势。</p>",
        )
        .chapter("c2", "text/ch2.xhtml", "<p>第二回正文</p>")
        .item(
            "cover",
            "images/cover.jpg",
            "image/jpeg",
            "cover-image",
            b"\xff\xd8jpeg-bytes",
        )
        .nav(&[
            TocSrc::leaf("第一回", "text/ch1.xhtml"),
            TocSrc::node(
                "第二部",
                "",
                vec![TocSrc::leaf("第二回", "text/ch2.xhtml#part2")],
            ),
        ])
        .build();
    let archive = open(&bytes).unwrap();
    let book = archive.package();
    assert_eq!(book.version, EpubVersion::Epub3);
    assert_eq!(book.opf_path, "OEBPS/content.opf");
    assert_eq!(book.metadata.title, "三国演义");
    assert_eq!(book.metadata.authors, vec!["罗贯中".to_owned()]);
    assert_eq!(book.metadata.language.as_deref(), Some("zh"));
    assert_eq!(
        book.metadata.identifier.as_deref(),
        Some("urn:uuid:12345678-1234-1234-1234-123456789abc")
    );
    assert_eq!(book.manifest.len(), 4);
    assert_eq!(book.manifest[0].href, "OEBPS/text/ch1.xhtml");
    assert_eq!(
        book.spine
            .iter()
            .map(|item| item.href.as_str())
            .collect::<Vec<_>>(),
        vec!["OEBPS/text/ch1.xhtml", "OEBPS/text/ch2.xhtml"]
    );
    assert_eq!(book.spine[0].title.as_deref(), Some("第一回"));
    assert_eq!(book.spine[1].title.as_deref(), Some("第二回"));
    assert_eq!(book.cover_href.as_deref(), Some("OEBPS/images/cover.jpg"));
    assert_eq!(
        archive.read_cover().as_deref(),
        Some(b"\xff\xd8jpeg-bytes".as_slice())
    );
    assert_eq!(
        toc_shape(book),
        vec![("第一回".to_owned(), Some(0)), ("第二部".to_owned(), None)]
    );
    let nested = &book.toc[1].children[0];
    assert_eq!(
        (nested.label.as_str(), nested.href.as_str()),
        ("第二回", "OEBPS/text/ch2.xhtml")
    );
    assert_eq!(nested.fragment.as_deref(), Some("part2"));
    assert_eq!(nested.spine_index, Some(1));
    assert_eq!(
        book.toc_entries()
            .map(|entry| entry.label.as_str())
            .collect::<Vec<_>>(),
        vec!["第一回", "第二部", "第二回"]
    );
    assert!(book.warnings.is_empty(), "{:?}", book.warnings);
    assert_eq!(
        archive.read_spine_item(0).unwrap(),
        xhtml("<h1>第一回</h1><p>话说天下大势。</p>").as_bytes()
    );
}

#[test]
fn epub2_parses_ncx_toc_and_legacy_cover_meta() {
    let bytes = EpubBuilder::epub2()
        .chapter("c1", "ch1.xhtml", "<p>One</p>")
        .chapter("c2", "ch2.xhtml", "<p>Two</p>")
        .item("img", "cover.jpg", "image/jpeg", "", b"jpeg-bytes")
        .metadata_extra("<meta name=\"cover\" content=\"img\"/>")
        .ncx(&[
            TocSrc::leaf("Chapter One", "ch1.xhtml"),
            TocSrc::leaf("Chapter Two", "ch2.xhtml"),
        ])
        .build();
    let archive = open(&bytes).unwrap();
    let book = archive.package();
    assert_eq!(book.version, EpubVersion::Epub2);
    assert_eq!(book.metadata.title, "Test Book");
    assert_eq!(book.cover_href.as_deref(), Some("OEBPS/cover.jpg"));
    assert_eq!(
        archive.read_cover().as_deref(),
        Some(b"jpeg-bytes".as_slice())
    );
    assert_eq!(
        toc_shape(book),
        vec![
            ("Chapter One".to_owned(), Some(0)),
            ("Chapter Two".to_owned(), Some(1))
        ]
    );
    assert_eq!(
        archive.read_spine_item(1).unwrap(),
        xhtml("<p>Two</p>").as_bytes()
    );
}

#[test]
fn toc_falls_back_from_nav_to_ncx_to_flat_spine() {
    // A readable nav wins even when an NCX is present.
    let both = open_built(
        EpubBuilder::epub3()
            .chapter("c1", "ch1.xhtml", "<p>a</p>")
            .nav(&[TocSrc::leaf("From nav", "ch1.xhtml")])
            .ncx(&[TocSrc::leaf("From ncx", "ch1.xhtml")]),
    )
    .unwrap();
    assert_eq!(
        toc_shape(both.package()),
        vec![("From nav".to_owned(), Some(0))]
    );

    // An empty nav falls through to the NCX.
    let ncx = open_built(
        EpubBuilder::epub3()
            .chapter("c1", "ch1.xhtml", "<p>a</p>")
            .nav(&[])
            .ncx(&[TocSrc::leaf("From ncx", "ch1.xhtml")]),
    )
    .unwrap();
    assert_eq!(
        toc_shape(ncx.package()),
        vec![("From ncx".to_owned(), Some(0))]
    );

    // Without either, the spine itself is the table of contents.
    let flat = open_built(
        EpubBuilder::epub3()
            .chapter("c1", "ch1.xhtml", "<h1>First Heading</h1><p>a</p>")
            .entry("OEBPS/ch2.xhtml", xhtml_titled("Second Title", "<p>b</p>"))
            .manifest("c2", "ch2.xhtml", XHTML_MEDIA_TYPE)
            .spine("c2", true)
            .chapter("c3", "ch3.xhtml", "<p>no title anywhere</p>"),
    )
    .unwrap();
    let book = flat.package();
    assert_eq!(
        toc_shape(book),
        vec![
            ("First Heading".to_owned(), Some(0)),
            ("Second Title".to_owned(), Some(1)),
            ("Chapter 3".to_owned(), Some(2)),
        ]
    );
    assert_eq!(book.spine[2].title.as_deref(), Some("Chapter 3"));
    assert_eq!(
        flat.read_spine_item(1).unwrap(),
        xhtml_titled("Second Title", "<p>b</p>").as_bytes()
    );
}

#[test]
fn missing_dc_title_falls_back_to_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("我的书 (第2版).epub");
    std::fs::write(
        &path,
        EpubBuilder::epub3()
            .no_title()
            .chapter("c1", "ch1.xhtml", "<p>a</p>")
            .build(),
    )
    .unwrap();
    assert_eq!(
        EpubArchive::open(&path).unwrap().package().metadata.title,
        "我的书 (第2版)"
    );
    assert!(matches!(
        EpubArchive::open(&dir.path().join("missing.epub")),
        Err(InklineError::FileNotFound(_))
    ));
    // From a reader there is no file name: the caller's fallback is used.
    assert_eq!(
        open(&EpubBuilder::epub2().no_title().build())
            .unwrap()
            .package()
            .metadata
            .title,
        "fallback title"
    );
}

fn encryption_xml(algorithm: &str) -> String {
    format!(
        "<encryption xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" xmlns:enc=\"http://www.w3.org/2001/04/xmlenc#\">\
         <enc:EncryptedData><enc:EncryptionMethod Algorithm=\"{algorithm}\"/>\
         <enc:CipherData><enc:CipherReference URI=\"OEBPS/fonts/a.otf\"/></enc:CipherData></enc:EncryptedData></encryption>"
    )
}

#[test]
fn drm_is_detected_but_font_obfuscation_is_allowed() {
    let base = EpubBuilder::epub3().chapter("c1", "ch1.xhtml", "<p>a</p>");
    assert!(
        open(
            &base
                .clone()
                .entry(
                    "META-INF/encryption.xml",
                    encryption_xml("http://www.idpf.org/2008/embedding")
                )
                .build()
        )
        .is_ok()
    );
    assert!(
        open(
            &base
                .clone()
                .entry(
                    "META-INF/encryption.xml",
                    encryption_xml("http://ns.adobe.com/pdf/enc#RC")
                )
                .build()
        )
        .is_ok()
    );
    let drm = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .entry(
            "META-INF/encryption.xml",
            encryption_xml("http://www.w3.org/2001/04/xmlenc#aes256-cbc"),
        )
        .entry("META-INF/rights.xml", "<rights/>")
        .build();
    assert!(matches!(open(&drm), Err(InklineError::DrmProtected)));
    // Present but unreadable: the doubt resolves against opening the book.
    let unreadable = base
        .entry("META-INF/encryption.xml", "this is not xml")
        .build();
    assert!(matches!(open(&unreadable), Err(InklineError::DrmProtected)));
}

#[test]
fn percent_encoded_and_raw_cjk_hrefs_resolve() {
    // 第 = E7 AC AC, 一 = E4 B8 80, 章 = E7 AB A0
    let bytes = EpubBuilder::epub3()
        .entry("OEBPS/text/第一章.xhtml", xhtml("<p>encoded</p>"))
        .manifest(
            "c1",
            "text/%E7%AC%AC%E4%B8%80%E7%AB%A0.xhtml",
            XHTML_MEDIA_TYPE,
        )
        .spine("c1", true)
        .chapter("c2", "text/第二章.xhtml", "<p>raw</p>")
        .nav(&[
            TocSrc::leaf("One", "text/%E7%AC%AC%E4%B8%80%E7%AB%A0.xhtml"),
            TocSrc::leaf("Two", "text/第二章.xhtml"),
        ])
        .build();
    let archive = open(&bytes).unwrap();
    let book = archive.package();
    assert_eq!(
        book.spine
            .iter()
            .map(|item| item.href.as_str())
            .collect::<Vec<_>>(),
        vec!["OEBPS/text/第一章.xhtml", "OEBPS/text/第二章.xhtml"]
    );
    assert_eq!(
        toc_shape(book),
        vec![("One".to_owned(), Some(0)), ("Two".to_owned(), Some(1))]
    );
    assert_eq!(
        archive.read_spine_item(0).unwrap(),
        xhtml("<p>encoded</p>").as_bytes()
    );
    // Lookups take the archive-internal name and tolerate ASCII case differences. The encoded
    // URL form is resolved once, by the manifest; the archive does not decode again (M1-07).
    assert!(archive.read_entry("OEBPS/text/第一章.xhtml").is_ok());
    assert!(archive.read_entry("oebps/text/第二章.xhtml").is_ok());
    assert!(matches!(
        archive.read_entry("OEBPS/text/%E7%AC%AC%E4%B8%80%E7%AB%A0.xhtml"),
        Err(InklineError::InvalidEpub(_))
    ));
}

#[test]
fn traversal_in_structural_documents_is_blocked() {
    let base = || EpubBuilder::epub3().chapter("c1", "ch1.xhtml", "<p>a</p>");
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "manifest href",
            base()
                .manifest("evil", "../../etc/passwd", XHTML_MEDIA_TYPE)
                .spine("evil", true)
                .build(),
        ),
        (
            "container rootfile",
            base().container(&container_xml("../../escape.opf")).build(),
        ),
        (
            "nav href",
            base()
                .nav(&[TocSrc::leaf("Escape", "../../secret.xhtml")])
                .build(),
        ),
        (
            "ncx src",
            base()
                .ncx(&[TocSrc::leaf("Escape", "text/..%2F..%2F..%2Fsecret.xhtml")])
                .build(),
        ),
        (
            "ncx double-encoded src",
            base()
                .ncx(&[TocSrc::leaf("Escape", "%252e%252e%252fsecret.xhtml")])
                .build(),
        ),
    ];
    for (what, bytes) in cases {
        assert!(
            matches!(open(&bytes), Err(InklineError::PathTraversal(_))),
            "{what} was not blocked"
        );
    }
    // Absolute URLs are not paths at all; a leading slash is folded (docs/02 §1.2).
    assert!(matches!(
        open(
            &base()
                .manifest("remote", "http://evil.example/x.xhtml", XHTML_MEDIA_TYPE)
                .build()
        ),
        Err(InklineError::InvalidEpub(_))
    ));
}

#[test]
fn dangling_idrefs_are_skipped_with_a_warning_and_nonlinear_items_flagged() {
    let bytes = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .spine("ghost", true)
        .chapter("c2", "ch2.xhtml", "<p>b</p>")
        .spine("c1", false)
        .build();
    let archive = open(&bytes).unwrap();
    let book = archive.package();
    let spine: Vec<(usize, &str, bool)> = book
        .spine
        .iter()
        .map(|item| (item.index, item.idref.as_str(), item.linear))
        .collect();
    assert_eq!(
        spine,
        vec![(0, "c1", true), (1, "c2", true), (2, "c1", false)]
    );
    assert_eq!(book.warnings.len(), 1, "{:?}", book.warnings);
    assert!(book.warnings[0].contains("'ghost'"), "{}", book.warnings[0]);
    assert_eq!(
        toc_shape(book),
        vec![
            ("Chapter 1".to_owned(), Some(0)),
            ("Chapter 2".to_owned(), Some(1)),
            ("Chapter 3".to_owned(), Some(2))
        ]
    );
    assert!(archive.read_spine_item(2).is_ok());
    assert!(matches!(
        archive.read_spine_item(3),
        Err(InklineError::ChapterOutOfBounds { index: 3, total: 3 })
    ));
    assert!(matches!(
        archive.read_entry("OEBPS/missing.xhtml"),
        Err(InklineError::InvalidEpub(_))
    ));
}

#[test]
fn container_edge_cases_and_malformed_packages_are_typed() {
    let base = || EpubBuilder::epub3().chapter("c1", "ch1.xhtml", "<p>a</p>");
    // No media type on the rootfile is accepted.
    let untyped = base().container(r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#).build();
    assert_eq!(
        open(&untyped).unwrap().package().opf_path,
        "OEBPS/content.opf"
    );
    // The package rootfile is preferred over a foreign one listed first.
    let preferred = base()
        .container(
            r#"<container><rootfiles><rootfile full-path="OEBPS/extra.xml" media-type="application/xml"/><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        )
        .build();
    assert_eq!(
        open(&preferred).unwrap().package().opf_path,
        "OEBPS/content.opf"
    );
    // A leading slash is folded: paths never leave the archive root.
    let rooted = base()
        .container(&container_xml("/OEBPS/content.opf"))
        .build();
    assert_eq!(
        open(&rooted).unwrap().package().opf_path,
        "OEBPS/content.opf"
    );

    let broken: Vec<(&str, Vec<u8>)> = vec![
        (
            "missing container",
            base().remove_entry("META-INF/container.xml").build(),
        ),
        (
            "no rootfile",
            base()
                .container("<container><rootfiles/></container>")
                .build(),
        ),
        (
            "container not xml",
            base().container("<container><rootfiles>").build(),
        ),
        (
            "opf is not a package",
            base().opf("<book><metadata/></book>").build(),
        ),
        (
            "opf not well-formed",
            base().opf("<package><metadata>").build(),
        ),
        (
            "rootfile missing",
            base().container(&container_xml("OEBPS/absent.opf")).build(),
        ),
        (
            "not a zip",
            b"PK\x03\x04this is not really a zip archive".to_vec(),
        ),
    ];
    for (what, bytes) in broken {
        assert!(
            matches!(open(&bytes), Err(InklineError::InvalidEpub(_))),
            "{what} was accepted"
        );
    }
}

#[test]
fn xml_entity_declarations_are_rejected() {
    // "Billion laughs": nested internal entities, refused before any parser sees them.
    let laughs = r#"<?xml version="1.0"?><!DOCTYPE package [
        <!ENTITY a "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa">
        <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
        <!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">
        <!ENTITY d "&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;">]>
        <package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="pub-id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="pub-id">x</dc:identifier><dc:title>&d;</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
    let bytes = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .opf(laughs)
        .build();
    assert!(matches!(open(&bytes), Err(InklineError::InvalidEpub(_))));
    // An NCX with entities only loses its TOC level: the spine fallback takes over.
    let ncx = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .manifest("ncx", "toc.ncx", "application/x-dtbncx+xml")
        .entry(
            "OEBPS/toc.ncx",
            "<?xml version=\"1.0\"?><!DOCTYPE ncx [<!ENTITY x \"y\">]><ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\"><navMap/></ncx>",
        )
        .build();
    assert_eq!(
        toc_shape(open(&ncx).unwrap().package()),
        vec![("Chapter 1".to_owned(), Some(0))]
    );
    // An external entity is never fetched: roxmltree does not resolve entities at all.
    let external = r#"<?xml version="1.0"?><!DOCTYPE package SYSTEM "file:///C:/Windows/win.ini"><package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="pub-id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="pub-id">x</dc:identifier><dc:title>External DTD ignored</dc:title></metadata><manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#;
    let bytes = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .opf(external)
        .build();
    assert_eq!(
        open(&bytes).unwrap().package().metadata.title,
        "External DTD ignored"
    );
}

#[test]
#[allow(clippy::permissions_set_readonly_false)] // restores the file for the temp-dir cleanup
fn source_file_is_never_modified_even_when_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("book.epub");
    std::fs::write(
        &path,
        EpubBuilder::epub3()
            .chapter("c1", "ch1.xhtml", "<p>a</p>")
            .build(),
    )
    .unwrap();
    let hash_before = BookId::compute_file(&path).unwrap();
    let file_before = std::fs::metadata(&path).unwrap();
    assert!(file_before.len() > 0);

    let mut permissions = file_before.permissions().clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();

    let archive = EpubArchive::open(&path).unwrap();
    archive.read_cover();
    archive.read_entry("OEBPS/content.opf").unwrap();
    archive.read_spine_item(0).unwrap();

    let file_after = std::fs::metadata(&path).unwrap();
    assert_eq!(file_after.len(), file_before.len());
    assert_eq!(
        file_after.modified().unwrap(),
        file_before.modified().unwrap()
    );
    assert_eq!(BookId::compute_file(&path).unwrap(), hash_before);

    // Give the file back its write bit so the temporary directory can be removed.
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
}

#[test]
fn zip_bomb_chapters_fail_typed_and_toc_falls_back() {
    let bomb = || vec![0u8; 20 * 1024 * 1024];
    let bytes = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>small</p>")
        .manifest("bomb", "bomb.xhtml", XHTML_MEDIA_TYPE)
        .spine("bomb", true)
        .entry_as("OEBPS/bomb.xhtml", bomb(), CompressionMethod::Deflated)
        .build();
    let archive = open(&bytes).unwrap();
    assert!(matches!(
        archive.read_spine_item(1),
        Err(InklineError::ZipBombSuspected(_))
    ));
    assert_eq!(archive.package().spine.len(), 2);
    assert_eq!(
        archive.package().spine[1].title.as_deref(),
        Some("Chapter 2")
    );
    assert!(archive.read_spine_item(0).is_ok());

    // A bomb in the nav document only costs the nav level of the table of contents.
    let with_bomb_nav = EpubBuilder::epub3()
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .nav(&[TocSrc::leaf("Bomb label", "ch1.xhtml")])
        .ncx(&[TocSrc::leaf("Ncx label", "ch1.xhtml")])
        .entry_as("OEBPS/nav.xhtml", bomb(), CompressionMethod::Deflated)
        .build();
    assert_eq!(
        toc_shape(open(&with_bomb_nav).unwrap().package()),
        vec![("Ncx label".to_owned(), Some(0))]
    );
}

#[test]
fn utf8_bom_in_xml_documents_is_accepted() {
    const OPF: &str = "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"pub-id\">\
        <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"pub-id\">x</dc:identifier><dc:title>Byte Order Mark</dc:title></metadata>\
        <manifest><item id=\"c1\" href=\"ch1.xhtml\" media-type=\"application/xhtml+xml\"/></manifest>\
        <spine><itemref idref=\"c1\"/></spine></package>";
    let bytes = EpubBuilder::epub3()
        .opf(&format!("\u{FEFF}{OPF}"))
        .container(&format!("\u{FEFF}{}", container_xml(OPF_PATH)))
        .chapter("c1", "ch1.xhtml", "<p>a</p>")
        .build();
    assert_eq!(
        open(&bytes).unwrap().package().metadata.title,
        "Byte Order Mark"
    );
    // A BOM does not excuse bytes that are not UTF-8.
    let mut latin1 = b"\xEF\xBB\xBF<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"pub-id\">\
        <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"pub-id\">x</dc:identifier><dc:title>caf".to_vec();
    latin1.extend_from_slice(b"\xE9</dc:title></metadata><manifest/><spine/></package>");
    let latin1 = EpubBuilder::default()
        .entry("META-INF/container.xml", container_xml(OPF_PATH))
        .entry(OPF_PATH, latin1)
        .build();
    assert!(matches!(open(&latin1), Err(InklineError::InvalidEpub(_))));
}

/// Review M1-07: an archive-internal path is not a URL. `#` and `%` are ordinary characters
/// in it — the manifest resolved the encoded href once already.
#[test]
fn entries_with_hash_and_percent_in_their_names_resolve() {
    let bytes = EpubBuilder::epub3()
        .entry("OEBPS/text/ch#1.xhtml", xhtml("<p>hash</p>"))
        .entry("OEBPS/text/100%.xhtml", xhtml("<p>percent</p>"))
        .manifest("c1", "text/ch%231.xhtml", XHTML_MEDIA_TYPE)
        .manifest("c2", "text/100%25.xhtml", XHTML_MEDIA_TYPE)
        .spine("c1", true)
        .spine("c2", true)
        .nav(&[TocSrc::leaf("Hash", "text/ch%231.xhtml#note")])
        .build();
    let archive = open(&bytes).unwrap();
    let book = archive.package();
    assert_eq!(
        book.spine
            .iter()
            .map(|item| item.href.as_str())
            .collect::<Vec<_>>(),
        vec!["OEBPS/text/ch#1.xhtml", "OEBPS/text/100%.xhtml"]
    );
    assert_eq!(
        archive.read_spine_item(0).unwrap(),
        xhtml("<p>hash</p>").as_bytes()
    );
    assert_eq!(
        archive.read_spine_item(1).unwrap(),
        xhtml("<p>percent</p>").as_bytes()
    );
    let entry = &book.toc[0];
    assert_eq!(entry.href, "OEBPS/text/ch#1.xhtml");
    assert_eq!(entry.fragment.as_deref(), Some("note"));
    assert_eq!(entry.spine_index, Some(0));
}

/// Review M1-09: without a `unique-identifier` the first `dc:identifier` wins; with one, the
/// identifier it names wins wherever it is listed.
#[test]
fn package_identifier_follows_unique_identifier_else_the_first() {
    let opf = |unique: &str, ids: [&str; 2]| {
        format!(
            "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\"{unique}>\
             <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier{}>first-id</dc:identifier>\
             <dc:identifier{}>second-id</dc:identifier><dc:title>Ids</dc:title></metadata>\
             <manifest><item id=\"c1\" href=\"ch1.xhtml\" media-type=\"application/xhtml+xml\"/></manifest>\
             <spine><itemref idref=\"c1\"/></spine></package>",
            ids[0], ids[1]
        )
    };
    let identifier = |unique: &str, ids: [&str; 2]| {
        open_built(
            EpubBuilder::epub3()
                .chapter("c1", "ch1.xhtml", "<p>a</p>")
                .opf(&opf(unique, ids)),
        )
        .unwrap()
        .package()
        .metadata
        .identifier
        .clone()
    };
    assert_eq!(identifier("", ["", ""]).as_deref(), Some("first-id"));
    assert_eq!(
        identifier(" unique-identifier=\"pub-id\"", [" id=\"pub-id\"", ""]).as_deref(),
        Some("first-id")
    );
    assert_eq!(
        identifier(" unique-identifier=\"pub-id\"", ["", " id=\"pub-id\""]).as_deref(),
        Some("second-id")
    );
    // A `unique-identifier` that names nothing does not make every later identifier win.
    assert_eq!(
        identifier(" unique-identifier=\"missing\"", ["", ""]).as_deref(),
        Some("first-id")
    );
}
