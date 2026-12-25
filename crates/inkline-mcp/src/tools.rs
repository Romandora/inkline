//! The eight tools of docs/03 §3.2: how their arguments are checked and what they ask of the
//! application. A tool does nothing itself — it reads its arguments and shapes the answer,
//! within limits that keep one answer from flooding a model's context.

use std::path::Path;

use inkline_core::InklineError;
use inkline_ops::{AddAnnotationByQuoteInput, HighlightColor, InklineApp, TextFormat, error_code};
use serde_json::{Value, json};

use crate::{
    NEWEST_PROTOCOL_VERSION, OLDEST_PROTOCOL_VERSION, PROTOCOL_VERSIONS, STRUCTURED_CONTENT_SINCE,
};

/// Books at most in one `library_list` answer, and how many unless asked for otherwise.
pub(crate) const MAX_LIBRARY_LIMIT: usize = 100;
pub(crate) const DEFAULT_LIBRARY_LIMIT: usize = 20;

/// Hits at most in one `book_search` answer, and how many unless asked for otherwise.
pub(crate) const MAX_SEARCH_LIMIT: usize = 50;
pub(crate) const DEFAULT_SEARCH_LIMIT: usize = 10;

/// Characters at most in one `book_read_chapter` answer, and how many unless asked for
/// otherwise (docs/03 §3.2: a slice is never larger than a model should read at once).
pub const MAX_CHAPTER_CHARS: usize = 30_000;
pub const DEFAULT_CHAPTER_CHARS: usize = 12_000;

/// A call that is well-formed JSON-RPC but not a well-formed use of its method: answered
/// with an error of the protocol, not of the tool.
pub(crate) struct Rejected {
    pub message: String,
}

fn reject(message: impl Into<String>) -> Rejected {
    Rejected {
        message: message.into(),
    }
}

/// What a tool came back with.
struct Outcome {
    /// For the model, as text blocks in order.
    text: Vec<String>,
    /// The same as data, for the client.
    data: Value,
    /// Whether the tool failed; the text then says why.
    failed: bool,
}

impl Outcome {
    /// A successful answer: the data as it is, and the same as one block of text.
    fn data(data: Result<Value, InklineError>) -> Outcome {
        match data {
            Ok(data) => Outcome {
                text: vec![data.to_string()],
                data,
                failed: false,
            },
            Err(error) => Outcome::failure(&error),
        }
    }

    /// A successful answer that is a text to read rather than data to parse — a chapter, a
    /// page of notes —, with the data alongside.
    fn passage(text: Vec<String>, data: Value) -> Outcome {
        Outcome {
            text,
            data,
            failed: false,
        }
    }

    /// A failure of the tool itself — a book that is not there, a chapter out of range —,
    /// reported inside the result, where the model can read it and recover.
    fn failure(error: &InklineError) -> Outcome {
        Outcome {
            text: vec![format!("{}: {}", error_code(error), error)],
            data: json!({ "error": { "code": error_code(error), "message": error.to_string() } }),
            failed: true,
        }
    }
}

/// Answers `initialize`: what the server is and can do, under the protocol version both
/// sides agree on.
pub(crate) fn initialize(params: &Value) -> Result<(Value, &'static str), Rejected> {
    let agreed = match optional_string(params, "protocolVersion")? {
        Some(version) => match PROTOCOL_VERSIONS
            .iter()
            .copied()
            .find(|known| *known == version)
        {
            Some(known) => known,
            // A version this server does not know: the oldest one it has for a client that is
            // older still, the newest one for a client that is newer.
            None if version < OLDEST_PROTOCOL_VERSION => OLDEST_PROTOCOL_VERSION,
            None => NEWEST_PROTOCOL_VERSION,
        },
        None => NEWEST_PROTOCOL_VERSION,
    };
    let result = json!({
        "protocolVersion": agreed,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "inkline", "version": env!("CARGO_PKG_VERSION") },
    });
    Ok((result, agreed))
}

/// Answers `tools/call`. An unknown tool or a bad argument is a rejection; whatever goes
/// wrong inside the tool is reported in the result instead, for the model to act on.
pub(crate) fn call(app: &InklineApp, params: &Value, negotiated: &str) -> Result<Value, Rejected> {
    let name = required_string(params, "name")?;
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(value @ Value::Object(_)) => value.clone(),
        Some(_) => return Err(reject("\"arguments\" has to be an object")),
    };
    let outcome = match name {
        "library_list" => library_list(app, &arguments)?,
        "book_open_or_info" => book_open_or_info(app, &arguments)?,
        "book_toc" => {
            let book_id = required_string(&arguments, "book_id")?;
            Outcome::data(
                app.get_book(book_id)
                    .map(|detail| json!({ "toc": detail.toc })),
            )
        }
        "book_read_chapter" => book_read_chapter(app, &arguments)?,
        "book_search" => book_search(app, &arguments)?,
        "book_annotations_list" => {
            let book_id = required_string(&arguments, "book_id")?;
            let spine_index = optional_index(&arguments, "spine_index")?;
            Outcome::data(
                app.list_annotations(book_id, spine_index)
                    .map(|annotations| json!({ "annotations": annotations })),
            )
        }
        "book_annotation_add" => book_annotation_add(app, &arguments)?,
        "book_export_notes" => {
            let book_id = required_string(&arguments, "book_id")?;
            match app.export_annotations_markdown(book_id) {
                Ok(markdown) => {
                    Outcome::passage(vec![markdown.clone()], json!({ "markdown": markdown }))
                }
                Err(error) => Outcome::failure(&error),
            }
        }
        other => return Err(reject(format!("unknown tool: {other}"))),
    };
    Ok(result_of(outcome, negotiated))
}

/// A tool outcome as the result of `tools/call`: the text for the model always, the data
/// for clients that negotiated structured content.
fn result_of(outcome: Outcome, negotiated: &str) -> Value {
    let mut result = json!({
        "content": outcome
            .text
            .iter()
            .map(|text| json!({ "type": "text", "text": text }))
            .collect::<Vec<_>>(),
    });
    if outcome.failed {
        result["isError"] = json!(true);
    }
    if negotiated >= STRUCTURED_CONTENT_SINCE {
        result["structuredContent"] = outcome.data;
    }
    result
}

fn library_list(app: &InklineApp, args: &Value) -> Result<Outcome, Rejected> {
    let query = optional_string(args, "query")?;
    let limit = optional_count(args, "limit")?
        .unwrap_or(DEFAULT_LIBRARY_LIMIT)
        .min(MAX_LIBRARY_LIMIT);
    Ok(Outcome::data(
        app.list_library(query, limit)
            .map(|books| json!({ "books": books })),
    ))
}

fn book_open_or_info(app: &InklineApp, args: &Value) -> Result<Outcome, Rejected> {
    let book_id = optional_string(args, "book_id")?;
    let file_path = optional_string(args, "file_path")?;
    let detail = match (book_id, file_path) {
        (Some(book_id), None) => app.get_book(book_id),
        (None, Some(file_path)) => app.open_book(Path::new(file_path)),
        (Some(_), Some(_)) => {
            return Err(reject("give either \"book_id\" or \"file_path\", not both"));
        }
        (None, None) => return Err(reject("\"book_id\" or \"file_path\" is required")),
    };
    Ok(Outcome::data(detail.map(|detail| {
        json!({
            "summary": detail.summary,
            "publisher": detail.publisher,
            "description": detail.description,
            "progress": detail.progress,
        })
    })))
}

fn book_read_chapter(app: &InklineApp, args: &Value) -> Result<Outcome, Rejected> {
    let book_id = required_string(args, "book_id")?;
    let spine_index = required_index(args, "spine_index")?;
    let format = match optional_string(args, "format")? {
        None | Some("text") => TextFormat::Text,
        Some("markdown") => TextFormat::Markdown,
        Some(other) => {
            return Err(reject(format!(
                "\"format\" has to be \"text\" or \"markdown\", not {other:?}"
            )));
        }
    };
    let offset = optional_index(args, "offset")?.unwrap_or(0);
    let max_chars = optional_count(args, "max_chars")?
        .unwrap_or(DEFAULT_CHAPTER_CHARS)
        .min(MAX_CHAPTER_CHARS);
    let chapter = app.read_chapter_text(book_id, spine_index, format, offset, max_chars);
    Ok(match chapter {
        Err(error) => Outcome::failure(&error),
        Ok(chapter) => {
            // Where the next slice starts; there is none once the chapter is out.
            let next_offset = chapter
                .has_more
                .then(|| chapter.offset + chapter.text.chars().count());
            let about = json!({
                "book_id": chapter.book_id,
                "spine_index": chapter.spine_index,
                "chapter_title": chapter.chapter_title,
                "total_chars": chapter.total_chars,
                "offset": chapter.offset,
                "has_more": chapter.has_more,
                "next_offset": next_offset,
            });
            // The model gets where it is first, then the text itself — unwrapped, so that it
            // reads as text and costs no more than it says.
            let mut data = about.clone();
            data["text"] = Value::String(chapter.text.clone());
            Outcome::passage(vec![about.to_string(), chapter.text], data)
        }
    })
}

fn book_search(app: &InklineApp, args: &Value) -> Result<Outcome, Rejected> {
    let query = required_string(args, "query")?;
    let book_id = optional_string(args, "book_id")?;
    let limit = optional_count(args, "limit")?
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .min(MAX_SEARCH_LIMIT);
    let hits = match book_id {
        Some(book_id) => app.search_book(book_id, query, limit),
        None => app.search_library(query, limit),
    };
    Ok(Outcome::data(
        hits.map(|hits| json!({ "query": query, "hits": hits })),
    ))
}

fn book_annotation_add(app: &InklineApp, args: &Value) -> Result<Outcome, Rejected> {
    let book_id = required_string(args, "book_id")?;
    let spine_index = required_index(args, "spine_index")?;
    let quote_exact = required_string(args, "quote_exact")?;
    let note = optional_string(args, "note")?.unwrap_or_default();
    let color = match optional_string(args, "color")? {
        None => HighlightColor::Amber,
        Some(color) => HighlightColor::from_name(&color.to_ascii_lowercase()).ok_or_else(|| {
            reject(format!(
                "\"color\" has to be one of amber, blue, green, rose, slate, not {color:?}"
            ))
        })?,
    };
    Ok(Outcome::data(
        app.add_annotation_by_quote(AddAnnotationByQuoteInput {
            book_id: book_id.to_owned(),
            spine_index,
            quote: quote_exact.to_owned(),
            color,
            note: note.to_owned(),
        })
        .map(|annotation| json!({ "annotation": annotation })),
    ))
}

fn required_string<'a>(args: &'a Value, name: &str) -> Result<&'a str, Rejected> {
    optional_string(args, name)?.ok_or_else(|| reject(format!("\"{name}\" is required")))
}

/// A string argument; `null` counts as absent.
fn optional_string<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>, Rejected> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(reject(format!("\"{name}\" has to be a string"))),
    }
}

fn required_index(args: &Value, name: &str) -> Result<usize, Rejected> {
    optional_index(args, name)?.ok_or_else(|| reject(format!("\"{name}\" is required")))
}

/// A non-negative whole number; `null` counts as absent.
fn optional_index(args: &Value, name: &str) -> Result<Option<usize>, Rejected> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| reject(format!("\"{name}\" has to be a non-negative integer"))),
        Some(_) => Err(reject(format!(
            "\"{name}\" has to be a non-negative integer"
        ))),
    }
}

/// A size such as `limit` or `max_chars`: a whole number of at least 1.
fn optional_count(args: &Value, name: &str) -> Result<Option<usize>, Rejected> {
    match optional_index(args, name)? {
        Some(0) => Err(reject(format!("\"{name}\" has to be at least 1"))),
        other => Ok(other),
    }
}
