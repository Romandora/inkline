//! `inkline`: the command line over the library, with the MCP server on `inkline mcp`
//! (docs/03 §2). Arguments are parsed here, answers are printed here and exit codes are
//! chosen here — nothing else: everything a command does is done by `inkline-ops`.

mod output;
mod target;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use inkline_core::InklineError;
use inkline_ops::{InklineApp, TextFormat, TocEntry};
use serde_json::json;

use output::Output;

/// Hits at most in one `search` answer unless `--limit` says otherwise.
const DEFAULT_SEARCH_LIMIT: usize = 20;

/// The first characters of an id shown in text reports; enough to name the book by.
const SHORT_ID_CHARS: usize = 12;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // `mcp` has standard output to itself: when it cannot even start, the failure goes
            // to standard error, in `--json` mode too.
            let json = cli.json && !matches!(cli.command, Command::Mcp);
            Output::new(json).error(&error);
            ExitCode::from(exit_code(&error))
        }
    }
}

#[derive(Parser)]
#[command(
    name = "inkline",
    bin_name = "inkline",
    version,
    about = "A local-first EPUB library: read, search and take notes.",
    long_about = None
)]
struct Cli {
    /// Print the answer as JSON instead of text
    #[arg(long, global = true)]
    json: bool,

    /// Directory that holds the library database (overrides INKLINE_DATA_DIR)
    #[arg(long, global = true, value_name = "PATH")]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// The books of the library
    Library {
        #[command(subcommand)]
        action: Library,
    },
    /// Metadata, chapter count, progress and notes of a book
    Info { target: String },
    /// The table of contents, with chapter numbers
    Toc { target: String },
    /// One chapter as plain text or Markdown
    Read {
        target: String,
        /// The chapter to read, as `toc` numbers it
        #[arg(short = 'c', long)]
        chapter: usize,
        #[arg(long, value_enum, default_value_t = Format::Text)]
        format: Format,
        /// Where to start, in characters
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// At most this many characters; the whole chapter unless given
        #[arg(long)]
        max_chars: Option<usize>,
    },
    /// Search the text of one book, or of the whole library
    Search {
        query: String,
        /// The book to search, by path or id; every book unless given
        #[arg(long)]
        book: Option<String>,
        /// At most this many hits
        #[arg(long, default_value_t = DEFAULT_SEARCH_LIMIT)]
        limit: usize,
    },
    /// Highlights and annotations
    Notes {
        #[command(subcommand)]
        action: Notes,
    },
    /// Serve the Model Context Protocol over stdin and stdout
    Mcp,
}

#[derive(Subcommand)]
enum Library {
    /// List the books of the library, most recently opened first
    List {
        /// Only the books whose title or an author contains this text
        #[arg(long)]
        query: Option<String>,
        /// At most this many books
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Add a book to the library and index it
    Add { epub_path: PathBuf },
    /// Forget a book and its notes; its file is never touched
    Remove { book_id: String },
}

#[derive(Subcommand)]
enum Notes {
    /// List the highlights and annotations of a book
    List { target: String },
    /// Write the notes of a book as Markdown
    Export {
        target: String,
        /// The file to write; standard output unless given
        #[arg(short = 'o', long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    /// Plain text
    Text,
    /// Lightweight Markdown
    Md,
}

fn run(cli: &Cli) -> Result<(), InklineError> {
    let app = open_app(cli.data_dir.clone())?;
    let mut out = Output::new(cli.json);
    match &cli.command {
        Command::Library { action } => library(&app, action, &mut out)?,
        Command::Info { target } => info(&app, target, &mut out)?,
        Command::Toc { target } => toc(&app, target, &mut out)?,
        Command::Read {
            target,
            chapter,
            format,
            offset,
            max_chars,
        } => read(
            &app,
            &mut out,
            &Reading {
                target,
                chapter: *chapter,
                format: *format,
                offset: *offset,
                max_chars: *max_chars,
            },
        )?,
        Command::Search { query, book, limit } => {
            search(&app, &mut out, query, book.as_deref(), *limit)?;
        }
        Command::Notes { action } => notes(&app, action, &mut out)?,
        Command::Mcp => {
            // The protocol owns standard output from here on.
            drop(out);
            inkline_mcp::serve(
                app,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout().lock(),
            )?;
        }
    }
    Ok(())
}

fn open_app(data_dir: Option<PathBuf>) -> Result<InklineApp, InklineError> {
    match data_dir {
        Some(data_dir) => InklineApp::open_at(data_dir),
        None => InklineApp::open_default(),
    }
}

fn library(app: &InklineApp, action: &Library, out: &mut Output) -> Result<(), InklineError> {
    match action {
        Library::List { query, limit } => {
            let books = app.list_library(query.as_deref(), limit.unwrap_or(usize::MAX))?;
            if books.is_empty() {
                out.line(if query.is_some() {
                    "No book matches."
                } else {
                    "The library is empty; `inkline library add <file.epub>` puts one in."
                })?;
            }
            for book in &books {
                out.line(format!(
                    "{}  {:>3}%  {}{}",
                    short_id(&book.book_id),
                    book.overall_percent.round(),
                    book.title,
                    when_authors(&book.authors, " — ")
                ))?;
            }
            out.value(&books)?;
        }
        Library::Add { epub_path } => {
            let detail = app.open_book(epub_path)?;
            let index = app.ensure_indexed(&detail.summary.book_id)?;
            out.line(format!(
                "Added \"{}\" ({})",
                detail.summary.title, detail.summary.book_id
            ))?;
            out.line(format!(
                "Indexed {} chapters, {} characters.",
                index.chapters_indexed, index.total_chars
            ))?;
            out.value(&json!({ "summary": detail.summary, "index": index }))?;
        }
        Library::Remove { book_id } => {
            app.remove_book(book_id)?;
            out.line(format!("Removed {book_id}."))?;
            out.value(&json!({ "removed": book_id }))?;
        }
    }
    Ok(())
}

fn info(app: &InklineApp, target: &str, out: &mut Output) -> Result<(), InklineError> {
    let detail = target::open(app, target)?;
    let summary = &detail.summary;
    let annotations = app.list_annotations(&summary.book_id, None)?.len();
    let bookmarks = app.list_bookmarks(&summary.book_id)?;
    let progress = &detail.progress;
    out.line(format!("title:        {}", summary.title))?;
    out.line(format!(
        "authors:      {}",
        if summary.authors.is_empty() {
            "-".to_owned()
        } else {
            summary.authors.join(", ")
        }
    ))?;
    out.line(format!("id:           {}", summary.book_id))?;
    out.line(format!("file:         {}", summary.file_path))?;
    out.line(format!(
        "language:     {}",
        summary.language.as_deref().unwrap_or("-")
    ))?;
    out.line(format!(
        "publisher:    {}",
        detail.publisher.as_deref().unwrap_or("-")
    ))?;
    out.line(format!("chapters:     {}", summary.spine_count))?;
    out.line(format!(
        "progress:     {:.1}% (chapter {}, offset {})",
        progress.overall_percent, progress.spine_index, progress.char_offset
    ))?;
    out.line(format!("annotations:  {annotations}"))?;
    out.line(format!("bookmarks:    {}", bookmarks.len()))?;
    out.line(format!(
        "description:  {}",
        detail.description.as_deref().unwrap_or("-")
    ))?;
    out.value(&json!({
        "summary": detail.summary,
        "publisher": detail.publisher,
        "description": detail.description,
        "progress": detail.progress,
        "annotation_count": annotations,
        "bookmark_count": bookmarks.len(),
    }))
}

fn toc(app: &InklineApp, target: &str, out: &mut Output) -> Result<(), InklineError> {
    let detail = target::open(app, target)?;
    print_toc(out, &detail.toc, 0)?;
    out.value(&json!({ "toc": detail.toc }))
}

fn print_toc(out: &mut Output, entries: &[TocEntry], depth: usize) -> Result<(), InklineError> {
    let indent = "  ".repeat(depth);
    for entry in entries {
        match entry.spine_index {
            Some(spine_index) => {
                out.line(format!("{indent}- {} [chapter {spine_index}]", entry.label))?
            }
            None => out.line(format!("{indent}- {}", entry.label))?,
        }
        print_toc(out, &entry.children, depth + 1)?;
    }
    Ok(())
}

/// What `read` was asked for.
struct Reading<'a> {
    target: &'a str,
    chapter: usize,
    format: Format,
    offset: usize,
    max_chars: Option<usize>,
}

fn read(app: &InklineApp, out: &mut Output, reading: &Reading<'_>) -> Result<(), InklineError> {
    let detail = target::open(app, reading.target)?;
    let format = match reading.format {
        Format::Text => TextFormat::Text,
        Format::Md => TextFormat::Markdown,
    };
    let content = app.read_chapter_text(
        &detail.summary.book_id,
        reading.chapter,
        format,
        reading.offset,
        reading.max_chars.unwrap_or(usize::MAX),
    )?;
    if out.is_json() {
        let mut value = serde_json::to_value(&content)
            .map_err(|e| InklineError::Storage(format!("cannot encode the chapter: {e}")))?;
        value["next_offset"] = json!(
            content
                .has_more
                .then(|| content.offset + content.text.chars().count())
        );
        return out.value(&value);
    }
    out.raw(&content.text)?;
    if content.has_more {
        let next = content.offset + content.text.chars().count();
        out.note(format!(
            "[{} of {} characters from offset {}; continue with --offset {}]",
            content.text.chars().count(),
            content.total_chars,
            content.offset,
            next
        ))?;
    }
    Ok(())
}

fn search(
    app: &InklineApp,
    out: &mut Output,
    query: &str,
    book: Option<&str>,
    limit: usize,
) -> Result<(), InklineError> {
    let hits = match book {
        Some(target) => {
            let detail = target::open(app, target)?;
            app.search_book(&detail.summary.book_id, query, limit)?
        }
        None => app.search_library(query, limit)?,
    };
    if hits.is_empty() {
        out.line("No hits.")?;
    }
    for hit in &hits {
        out.line(format!(
            "{}  chapter {} @ {}  {}",
            short_id(&hit.book_id),
            hit.spine_index,
            hit.char_offset,
            hit.chapter_title
        ))?;
        out.line(format!("    {}", hit.snippet.replace('\n', " ")))?;
    }
    out.value(&hits)
}

fn notes(app: &InklineApp, action: &Notes, out: &mut Output) -> Result<(), InklineError> {
    match action {
        Notes::List { target } => {
            let detail = target::open(app, target)?;
            let annotations = app.list_annotations(&detail.summary.book_id, None)?;
            if annotations.is_empty() {
                out.line("No annotations.")?;
            }
            for annotation in &annotations {
                out.line(format!(
                    "{}  chapter {}  {}-{}  {}",
                    short_id(&annotation.id),
                    annotation.spine_index,
                    annotation.start_char,
                    annotation.end_char,
                    annotation.color.as_str()
                ))?;
                for line in annotation.quote_exact.lines() {
                    out.line(format!("  > {line}"))?;
                }
                for line in annotation.note.lines() {
                    out.line(format!("  {line}"))?;
                }
            }
            out.value(&annotations)
        }
        // `notes export` writes the Markdown to the file it was given, or prints it.
        Notes::Export { target, out: file } => {
            let detail = target::open(app, target)?;
            let markdown = app.export_annotations_markdown(&detail.summary.book_id)?;
            match file {
                None => {
                    if out.is_json() {
                        out.value(&json!({ "markdown": markdown }))
                    } else {
                        out.raw(&markdown)
                    }
                }
                Some(file) => {
                    std::fs::write(file, &markdown)?;
                    out.line(format!("Wrote {}.", file.display()))?;
                    out.value(&json!({ "out": file }))
                }
            }
        }
    }
}

/// The exit code of a failed command (docs/03 §2).
fn exit_code(error: &InklineError) -> u8 {
    match error {
        // Not there.
        InklineError::BookNotFound(_) | InklineError::FileNotFound(_) => 3,
        // There, but not a book that can be opened.
        InklineError::InvalidEpub(_)
        | InklineError::DrmProtected
        | InklineError::PathTraversal(_)
        | InklineError::ResourceTooLarge(_)
        | InklineError::ArchiveLimitExceeded(_)
        | InklineError::ZipBombSuspected(_) => 4,
        // Asked for wrongly.
        InklineError::InvalidArgument(_)
        | InklineError::AmbiguousBookId { .. }
        | InklineError::ChapterOutOfBounds { .. } => 2,
        InklineError::Storage(_) | InklineError::Io(_) => 1,
    }
}

/// The first characters of an id, as text reports show it.
fn short_id(id: &str) -> &str {
    id.get(..SHORT_ID_CHARS).unwrap_or(id)
}

/// Authors as one line: nothing when there are none, a separator and the names otherwise.
fn when_authors(authors: &[String], separator: &str) -> String {
    if authors.is_empty() {
        String::new()
    } else {
        format!("{separator}{}", authors.join(", "))
    }
}
