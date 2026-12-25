//! Deterministic EPUB fixtures generated in memory (docs/04 §0.4). Test support only.
//!
//! Nothing is downloaded and no file on disk is required: every test builds the exact bytes it
//! needs — valid EPUB 2 / EPUB 3 packages as well as malicious and malformed archives — through
//! [`EpubBuilder`].
//!
//! The crate's own tests get this module through `#[cfg(test)]`; the tests of other crates get
//! it by enabling the `testutil` feature of `inkline-core`. A production build never compiles
//! it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Archive path of the package document the generated fixtures use.
pub const OPF_PATH: &str = "OEBPS/content.opf";
const OPF_DIR: &str = "OEBPS/";
/// Media type of XHTML content documents.
pub const XHTML_MEDIA_TYPE: &str = "application/xhtml+xml";
const NCX_MEDIA_TYPE: &str = "application/x-dtbncx+xml";
const DEFAULT_TITLE: &str = "Test Book";

#[derive(Clone)]
struct Item {
    id: String,
    href: String,
    media_type: String,
    properties: String,
}

/// One entry of a `nav.xhtml` or `toc.ncx` table of contents. An empty `href` yields a
/// heading without a link (`<span>` / `navPoint` without `<content>`).
#[derive(Clone, Debug)]
pub struct TocSrc<'a> {
    /// Display text.
    pub label: &'a str,
    /// Target relative to the OPF directory, with an optional `#fragment`.
    pub href: &'a str,
    /// Nested entries.
    pub children: Vec<TocSrc<'a>>,
}

impl<'a> TocSrc<'a> {
    /// An entry without children.
    pub fn leaf(label: &'a str, href: &'a str) -> Self {
        Self {
            label,
            href,
            children: Vec::new(),
        }
    }

    /// An entry with nested children.
    pub fn node(label: &'a str, href: &'a str, children: Vec<TocSrc<'a>>) -> Self {
        Self {
            label,
            href,
            children,
        }
    }
}

#[derive(Clone, Default)]
struct Opf {
    version: String,
    title: Option<String>,
    authors: Vec<String>,
    language: Option<String>,
    metadata_extra: String,
    items: Vec<Item>,
    spine: Vec<(String, bool)>,
    toc_idref: Option<String>,
}

/// Builds EPUB byte streams in memory.
///
/// * `EpubBuilder::epub3()` / `EpubBuilder::epub2()` generate `container.xml` and a matching
///   OPF from the chapters, items and TOC that are added;
/// * `EpubBuilder::default()` generates no package at all, which is what raw-archive tests
///   need;
/// * every helper can be overridden (`container`, `opf`, `entry_as`, `remove_entry`) to craft
///   malformed or hostile archives.
///
/// Every method consumes and returns the builder, so calls chain. Output is byte-for-byte
/// deterministic for the same calls.
#[derive(Clone, Default)]
pub struct EpubBuilder {
    entries: BTreeMap<String, (Vec<u8>, CompressionMethod)>,
    removed: BTreeSet<String>,
    opf: Opf,
    raw_opf: Option<String>,
    raw_container: Option<String>,
    generate_package: bool,
}

impl EpubBuilder {
    /// An EPUB 3 package: `version="3.0"`, with a title and nothing else yet.
    pub fn epub3() -> Self {
        let mut builder = Self::package("3.0");
        builder.generate_package = true;
        builder
    }

    /// An EPUB 2 package: `version="2.0"`, with a title and nothing else yet.
    pub fn epub2() -> Self {
        let mut builder = Self::package("2.0");
        builder.generate_package = true;
        builder
    }

    fn package(version: &str) -> Self {
        let mut builder = Self::default();
        builder.opf.version = version.to_owned();
        builder.opf.title = Some(DEFAULT_TITLE.to_owned());
        builder
    }

    /// Sets `dc:title`.
    pub fn title(mut self, title: &str) -> Self {
        self.opf.title = Some(title.to_owned());
        self
    }

    /// Leaves the package without a `dc:title` (the reader has to fall back).
    pub fn no_title(mut self) -> Self {
        self.opf.title = None;
        self
    }

    /// Appends a `dc:creator`.
    pub fn author(mut self, name: &str) -> Self {
        self.opf.authors.push(name.to_owned());
        self
    }

    /// Sets `dc:language`.
    pub fn language(mut self, language: &str) -> Self {
        self.opf.language = Some(language.to_owned());
        self
    }

    /// Appends raw XML to `<metadata>` (for example EPUB 2's `<meta name="cover" .../>`).
    pub fn metadata_extra(mut self, xml: &str) -> Self {
        self.opf.metadata_extra.push_str(xml);
        self
    }

    /// Adds a chapter: its XHTML document, a manifest item and a linear spine entry.
    /// `href` is relative to the OPF directory (`OEBPS/`); `body` goes inside `<body>`.
    pub fn chapter(mut self, id: &str, href: &str, body: &str) -> Self {
        let data = xhtml(body).into_bytes();
        self.put(
            &format!("{OPF_DIR}{href}"),
            data,
            CompressionMethod::Deflated,
        );
        self.opf.items.push(Item {
            id: id.to_owned(),
            href: href.to_owned(),
            media_type: XHTML_MEDIA_TYPE.to_owned(),
            properties: String::new(),
        });
        self.opf.spine.push((id.to_owned(), true));
        self
    }

    /// Adds a file plus its manifest item. `href` is relative to the OPF directory.
    pub fn item(
        mut self,
        id: &str,
        href: &str,
        media_type: &str,
        properties: &str,
        data: &[u8],
    ) -> Self {
        self.put(
            &format!("{OPF_DIR}{href}"),
            data.to_vec(),
            CompressionMethod::Deflated,
        );
        self.opf.items.push(Item {
            id: id.to_owned(),
            href: href.to_owned(),
            media_type: media_type.to_owned(),
            properties: properties.to_owned(),
        });
        self
    }

    /// Adds only a manifest item (pair with [`Self::entry`] to control the stored bytes).
    pub fn manifest(mut self, id: &str, href: &str, media_type: &str) -> Self {
        self.opf.items.push(Item {
            id: id.to_owned(),
            href: href.to_owned(),
            media_type: media_type.to_owned(),
            properties: String::new(),
        });
        self
    }

    /// Adds a spine `<itemref>`. `idref` may point at an item that does not exist.
    pub fn spine(mut self, idref: &str, linear: bool) -> Self {
        self.opf.spine.push((idref.to_owned(), linear));
        self
    }

    /// Adds an EPUB 3 `nav.xhtml` and marks it with `properties="nav"` in the manifest.
    pub fn nav(mut self, items: &[TocSrc]) -> Self {
        let data = nav_html(items).into_bytes();
        self.put("OEBPS/nav.xhtml", data, CompressionMethod::Deflated);
        self.opf.items.push(Item {
            id: "nav".to_owned(),
            href: "nav.xhtml".to_owned(),
            media_type: XHTML_MEDIA_TYPE.to_owned(),
            properties: "nav".to_owned(),
        });
        self
    }

    /// Adds an EPUB 2 `toc.ncx` and points `<spine toc="...">` at it.
    pub fn ncx(mut self, items: &[TocSrc]) -> Self {
        let data = ncx_xml(items).into_bytes();
        self.put("OEBPS/toc.ncx", data, CompressionMethod::Deflated);
        self.opf.items.push(Item {
            id: "ncx".to_owned(),
            href: "toc.ncx".to_owned(),
            media_type: NCX_MEDIA_TYPE.to_owned(),
            properties: String::new(),
        });
        self.opf.toc_idref = Some("ncx".to_owned());
        self
    }

    /// Adds or replaces a deflated entry with an arbitrary archive-internal name.
    pub fn entry(mut self, name: &str, data: impl Into<Vec<u8>>) -> Self {
        self.put(name, data.into(), CompressionMethod::Deflated);
        self
    }

    /// Like [`Self::entry`] but with an explicit compression method (zip-bomb fixtures,
    /// stored entries).
    pub fn entry_as(mut self, name: &str, data: Vec<u8>, method: CompressionMethod) -> Self {
        self.put(name, data, method);
        self
    }

    /// Removes an entry and stops the package generator from re-adding it.
    pub fn remove_entry(mut self, name: &str) -> Self {
        self.entries.remove(name);
        self.removed.insert(name.to_owned());
        self
    }

    /// Replaces `META-INF/container.xml` with raw XML.
    pub fn container(mut self, xml: &str) -> Self {
        self.raw_container = Some(xml.to_owned());
        self
    }

    /// Replaces the generated OPF with raw XML.
    pub fn opf(mut self, xml: &str) -> Self {
        self.raw_opf = Some(xml.to_owned());
        self
    }

    fn put(&mut self, name: &str, data: Vec<u8>, method: CompressionMethod) {
        if self.removed.contains(name) {
            return;
        }
        self.entries.insert(name.to_owned(), (data, method));
    }

    /// Writes the archive and returns its bytes.
    pub fn build(mut self) -> Vec<u8> {
        if self.generate_package {
            if self.raw_container.is_none() {
                let data = container_xml(OPF_PATH).into_bytes();
                self.put("META-INF/container.xml", data, CompressionMethod::Deflated);
            }
            if self.raw_opf.is_none() {
                let data = render_opf(&self.opf).into_bytes();
                self.put(OPF_PATH, data, CompressionMethod::Deflated);
            }
        }
        if let Some(raw) = &self.raw_container {
            let data = raw.clone().into_bytes();
            self.put("META-INF/container.xml", data, CompressionMethod::Deflated);
        }
        if let Some(raw) = &self.raw_opf {
            let data = raw.clone().into_bytes();
            self.put(OPF_PATH, data, CompressionMethod::Deflated);
        }
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, (data, method)) in self.entries {
            let options = SimpleFileOptions::default().compression_method(method);
            zip.start_file(name, options).unwrap();
            zip.write_all(&data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
}

fn render_opf(opf: &Opf) -> String {
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"{}\" unique-identifier=\"pub-id\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n\
         <dc:identifier id=\"pub-id\">urn:uuid:12345678-1234-1234-1234-123456789abc</dc:identifier>\n",
        opf.version
    );
    if let Some(title) = &opf.title {
        xml.push_str(&format!("<dc:title>{}</dc:title>\n", xml_escape(title)));
    }
    for author in &opf.authors {
        xml.push_str(&format!(
            "<dc:creator opf:role=\"aut\">{}</dc:creator>\n",
            xml_escape(author)
        ));
    }
    if let Some(language) = &opf.language {
        xml.push_str(&format!("<dc:language>{language}</dc:language>\n"));
    }
    xml.push_str(&opf.metadata_extra);
    xml.push_str("</metadata>\n<manifest>\n");
    for item in &opf.items {
        xml.push_str(&format!(
            "<item id=\"{}\" href=\"{}\" media-type=\"{}\"",
            xml_escape(&item.id),
            xml_escape(&item.href),
            item.media_type
        ));
        if !item.properties.is_empty() {
            xml.push_str(&format!(" properties=\"{}\"", item.properties));
        }
        xml.push_str("/>\n");
    }
    xml.push_str("</manifest>\n<spine");
    if let Some(toc) = &opf.toc_idref {
        xml.push_str(&format!(" toc=\"{toc}\""));
    }
    xml.push_str(">\n");
    for (idref, linear) in &opf.spine {
        let linear = if *linear { "yes" } else { "no" };
        xml.push_str(&format!(
            "<itemref idref=\"{}\" linear=\"{linear}\"/>\n",
            xml_escape(idref)
        ));
    }
    xml.push_str("</spine>\n</package>\n");
    xml
}

/// A minimal XHTML content document with an empty `<title>`.
pub fn xhtml(body: &str) -> String {
    xhtml_titled("", body)
}

/// A minimal XHTML content document.
pub fn xhtml_titled(title: &str, body: &str) -> String {
    format!(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>{}</title></head><body>{body}</body></html>",
        xml_escape(title)
    )
}

/// A standard `META-INF/container.xml` pointing at `opf_path`.
pub fn container_xml(opf_path: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\
         <rootfiles><rootfile full-path=\"{}\" media-type=\"application/oebps-package+xml\"/></rootfiles>\
         </container>",
        xml_escape(opf_path)
    )
}

/// An EPUB 3 navigation document holding the given table of contents.
pub fn nav_html(items: &[TocSrc]) -> String {
    fn list(items: &[TocSrc], out: &mut String) {
        out.push_str("<ol>");
        for item in items {
            out.push_str("<li>");
            if item.href.is_empty() {
                out.push_str(&format!("<span>{}</span>", xml_escape(item.label)));
            } else {
                out.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    xml_escape(item.href),
                    xml_escape(item.label)
                ));
            }
            if !item.children.is_empty() {
                list(&item.children, out);
            }
            out.push_str("</li>");
        }
        out.push_str("</ol>");
    }
    let mut body = String::from("<nav epub:type=\"toc\" id=\"toc\"><h1>Contents</h1>");
    list(items, &mut body);
    body.push_str("</nav>");
    xhtml(&body)
}

/// An EPUB 2 NCX document holding the given table of contents.
pub fn ncx_xml(items: &[TocSrc]) -> String {
    fn points(items: &[TocSrc], out: &mut String, order: &mut usize) {
        for item in items {
            *order += 1;
            out.push_str(&format!(
                "<navPoint id=\"navPoint-{order}\" playOrder=\"{order}\">\
                 <navLabel><text>{}</text></navLabel>",
                xml_escape(item.label)
            ));
            if !item.href.is_empty() {
                out.push_str(&format!("<content src=\"{}\"/>", xml_escape(item.href)));
            }
            points(&item.children, out, order);
            out.push_str("</navPoint>");
        }
    }
    let mut body = String::new();
    points(items, &mut body, &mut 0);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\
         <head><meta name=\"dtb:uid\" content=\"id\"/></head>\
         <docTitle><text>Book</text></docTitle><navMap>{body}</navMap></ncx>"
    )
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}
