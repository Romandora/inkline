//! How the tools describe themselves in `tools/list` (docs/03 §3.2).

use serde_json::{Value, json};

use crate::tools::{
    DEFAULT_CHAPTER_CHARS, DEFAULT_LIBRARY_LIMIT, DEFAULT_SEARCH_LIMIT, MAX_CHAPTER_CHARS,
    MAX_LIBRARY_LIMIT, MAX_SEARCH_LIMIT,
};

/// The tools, in the order of the contract: name, description and input schema.
pub(crate) fn list() -> Value {
    json!({ "tools": [
        tool(
            "library_list",
            "Lists the books of the library, most recently opened first. Each comes with its \
             book_id, which the other tools take.",
            json!({
                "query": {
                    "type": "string",
                    "description": "Only the books whose title or one of its authors contains this text.",
                },
                "limit": limit(DEFAULT_LIBRARY_LIMIT, MAX_LIBRARY_LIMIT, "books"),
            }),
            &[],
        ),
        tool(
            "book_open_or_info",
            "Opens a book by its file — which registers it in the library — or says what is \
             known about a book by its id: metadata, reading progress and the number of \
             chapters. Give book_id or file_path, not both.",
            json!({
                "book_id": book_id(),
                "file_path": {
                    "type": "string",
                    "description": "The EPUB file to open, for a book that is not in the library yet.",
                },
            }),
            &[],
        ),
        tool(
            "book_toc",
            "The table of contents of a book, nested; each entry that points into the book \
             carries the number of its chapter.",
            json!({ "book_id": book_id() }),
            &["book_id"],
        ),
        tool(
            "book_read_chapter",
            "Reads part of one chapter, as plain text or Markdown. Offsets and lengths count \
             Unicode characters. A slice is at most max_chars long; when has_more is true, \
             call again with offset set to next_offset.",
            json!({
                "book_id": book_id(),
                "spine_index": chapter(),
                "format": {
                    "type": "string",
                    "enum": ["text", "markdown"],
                    "description": "text unless given.",
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Where the slice starts, in characters; 0 unless given.",
                },
                "max_chars": limit(DEFAULT_CHAPTER_CHARS, MAX_CHAPTER_CHARS, "characters"),
            }),
            &["book_id", "spine_index"],
        ),
        tool(
            "book_search",
            "Searches the text of one book, or of every book in the library. The query is \
             taken literally; each occurrence is a hit with its chapter, its offset and a \
             snippet around it.",
            json!({
                "query": {
                    "type": "string",
                    "description": "What to find; three characters or more go through the index, shorter queries scan.",
                },
                "book_id": {
                    "type": "string",
                    "description": "Only this book; every book of the library unless given.",
                },
                "limit": limit(DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT, "hits"),
            }),
            &["query"],
        ),
        tool(
            "book_annotations_list",
            "The highlights and annotations of a book in reading order — of one chapter only \
             when spine_index is given.",
            json!({ "book_id": book_id(), "spine_index": chapter() }),
            &["book_id"],
        ),
        tool(
            "book_annotation_add",
            "Highlights a passage of a chapter and attaches a note to it. Give the passage as \
             quote_exact, copied from book_read_chapter; where it is in the chapter is found \
             from that. Only the library is written, never the EPUB.",
            json!({
                "book_id": book_id(),
                "spine_index": chapter(),
                "quote_exact": {
                    "type": "string",
                    "description": "The text to highlight. It has to occur in the chapter.",
                },
                "note": {
                    "type": "string",
                    "description": "The note to attach, in Markdown.",
                },
                "color": {
                    "type": "string",
                    "enum": ["amber", "blue", "green", "rose", "slate"],
                    "description": "amber unless given.",
                },
            }),
            &["book_id", "spine_index", "quote_exact"],
        ),
        tool(
            "book_export_notes",
            "The highlights and annotations of a book as Markdown notes, grouped by chapter.",
            json!({ "book_id": book_id() }),
            &["book_id"],
        ),
    ] })
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    json!({ "name": name, "description": description, "inputSchema": schema })
}

/// A book's id, as every tool that needs one takes it.
fn book_id() -> Value {
    json!({
        "type": "string",
        "description": "The book's id, or a unique prefix of at least 6 characters.",
    })
}

/// A chapter's number.
fn chapter() -> Value {
    json!({
        "type": "integer",
        "minimum": 0,
        "description": "A chapter's number, as book_toc gives it (spine_index).",
    })
}

/// A size that has a default and cannot exceed a maximum; larger values are cut down to it.
fn limit(default: usize, max: usize, what: &str) -> Value {
    json!({
        "type": "integer",
        "minimum": 1,
        "maximum": max,
        "description": format!("At most this many {what}; {default} unless given."),
    })
}
