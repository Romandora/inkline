//! The IPC commands of docs/03 §4.1, and two more the UI needs. There is nothing in them:
//! each hands its arguments to `inkline-ops` and returns what it is given back.

use std::path::Path;

use inkline_ops::{
    Annotation, BookSummary, Bookmark, CreateAnnotationInput, CreateBookmarkInput, IndexStats,
    InklineError, ReaderSettings, ReadingProgress, SearchHit, UpdateAnnotationInput,
    UpdateProgressInput, WorkspaceTabsState,
};
use serde::Serialize;
use tauri::State;

use crate::error::SerializableError;
use crate::state::{AppState, BookOpenPayload};

/// Cover image bytes and MIME type for the library grid (M4-07: preserves `image/svg+xml`).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct CoverPayload {
    pub(crate) mime_type: String,
    pub(crate) data: Vec<u8>,
}

/// Hits at most in one book search, unless the UI asks for fewer.
const SEARCH_LIMIT: usize = 50;

/// Every book of the library in one listing.
const WHOLE_LIBRARY: usize = 10_000;

type Answer<T> = Result<T, SerializableError>;

/// Opens a book by its file and makes it the protocol's to serve.
#[tauri::command]
pub(crate) fn cmd_open_book(path: String, host: State<'_, AppState>) -> Answer<BookOpenPayload> {
    let detail = host.app.open_book(Path::new(&path))?;
    Ok(host.admitted(detail))
}

/// Opens a book that is in the library, by id or by a unique prefix of it.
#[tauri::command]
pub(crate) fn cmd_open_book_by_id(
    book_id: String,
    host: State<'_, AppState>,
) -> Answer<BookOpenPayload> {
    let detail = host.app.get_book(&book_id)?;
    Ok(host.admitted(detail))
}

/// The library, most recently opened first.
#[tauri::command]
pub(crate) fn cmd_list_library(
    query: Option<String>,
    host: State<'_, AppState>,
) -> Answer<Vec<BookSummary>> {
    Ok(host.app.list_library(query.as_deref(), WHOLE_LIBRARY)?)
}

/// Forgets a book; resolves solely against SQLite and never touches the `.epub` file on disk.
#[tauri::command]
pub(crate) fn cmd_remove_book(book_id: String, host: State<'_, AppState>) -> Answer<()> {
    let full_id = host.app.remove_book_resolved(&book_id)?;
    host.forget(&full_id);
    Ok(())
}

/// Builds the full-text index of a book that is not indexed yet.
#[tauri::command]
pub(crate) fn cmd_ensure_indexed(book_id: String, host: State<'_, AppState>) -> Answer<IndexStats> {
    Ok(host.app.ensure_indexed(&book_id)?)
}

/// Searches the text of one book.
#[tauri::command]
pub(crate) fn cmd_search_book(
    book_id: String,
    query: String,
    limit: Option<usize>,
    host: State<'_, AppState>,
) -> Answer<Vec<SearchHit>> {
    Ok(host
        .app
        .search_book(&book_id, &query, limit.unwrap_or(SEARCH_LIMIT))?)
}

/// Saves where the reader is in a book.
#[tauri::command]
pub(crate) fn cmd_save_progress(
    input: UpdateProgressInput,
    host: State<'_, AppState>,
) -> Answer<ReadingProgress> {
    Ok(host.app.save_progress(input)?)
}

/// The bookmarks of a book.
#[tauri::command]
pub(crate) fn cmd_list_bookmarks(
    book_id: String,
    host: State<'_, AppState>,
) -> Answer<Vec<Bookmark>> {
    Ok(host.app.list_bookmarks(&book_id)?)
}

/// Adds a bookmark.
#[tauri::command]
pub(crate) fn cmd_add_bookmark(
    input: CreateBookmarkInput,
    host: State<'_, AppState>,
) -> Answer<Bookmark> {
    Ok(host.app.add_bookmark(input)?)
}

/// Removes a bookmark.
#[tauri::command]
pub(crate) fn cmd_delete_bookmark(bookmark_id: String, host: State<'_, AppState>) -> Answer<()> {
    Ok(host.app.delete_bookmark(&bookmark_id)?)
}

/// The annotations of a book, or of one chapter of it.
#[tauri::command]
pub(crate) fn cmd_list_annotations(
    book_id: String,
    spine_index: Option<usize>,
    host: State<'_, AppState>,
) -> Answer<Vec<Annotation>> {
    Ok(host.app.list_annotations(&book_id, spine_index)?)
}

/// Adds an annotation on a range of a chapter's text.
#[tauri::command]
pub(crate) fn cmd_add_annotation(
    input: CreateAnnotationInput,
    host: State<'_, AppState>,
) -> Answer<Annotation> {
    Ok(host.app.add_annotation(input)?)
}

/// Changes the color or the note of an annotation.
#[tauri::command]
pub(crate) fn cmd_update_annotation(
    input: UpdateAnnotationInput,
    host: State<'_, AppState>,
) -> Answer<Annotation> {
    Ok(host.app.update_annotation(input)?)
}

/// Removes an annotation.
#[tauri::command]
pub(crate) fn cmd_delete_annotation(
    annotation_id: String,
    host: State<'_, AppState>,
) -> Answer<()> {
    Ok(host.app.delete_annotation(&annotation_id)?)
}

/// The annotations of a book as a Markdown document.
#[tauri::command]
pub(crate) fn cmd_export_annotations_markdown(
    book_id: String,
    host: State<'_, AppState>,
) -> Answer<String> {
    Ok(host.app.export_annotations_markdown(&book_id)?)
}

/// The reader's preferences.
#[tauri::command]
pub(crate) fn cmd_get_settings(host: State<'_, AppState>) -> Answer<ReaderSettings> {
    Ok(host.app.get_settings()?)
}

/// Saves the reader's preferences.
#[tauri::command]
pub(crate) fn cmd_save_settings(settings: ReaderSettings, host: State<'_, AppState>) -> Answer<()> {
    Ok(host.app.save_settings(&settings)?)
}

/// The tabs that were open when the app was last closed.
#[tauri::command]
pub(crate) fn cmd_get_workspace_tabs(host: State<'_, AppState>) -> Answer<WorkspaceTabsState> {
    Ok(host.app.get_workspace_tabs()?)
}

/// Remembers the open tabs for the next start.
#[tauri::command]
pub(crate) fn cmd_save_workspace_tabs(
    state: WorkspaceTabsState,
    host: State<'_, AppState>,
) -> Answer<()> {
    Ok(host.app.save_workspace_tabs(&state)?)
}

/// The cover of a book with its MIME type, for the library view; `None` when the book has
/// none. (Not in the contract: the view has no other way to show one, and SVG covers need
/// their `image/svg+xml` MIME type to render in WebView2.)
#[tauri::command]
pub(crate) fn cmd_read_book_cover(
    book_id: String,
    host: State<'_, AppState>,
) -> Answer<Option<CoverPayload>> {
    let cover = host.app.read_book_cover(&book_id)?;
    Ok(cover.map(|asset| CoverPayload {
        mime_type: asset.mime_type,
        data: asset.data,
    }))
}

/// Writes the notes of a book to the file the reader picked in the save dialog. (Not in the
/// contract: the export of the contract returns the text, and the UI cannot write files.)
///
/// This is the one place the desktop writes a file, and never a book: a path that names an
/// EPUB is refused whatever the UI says (docs/01 invariant 1).
#[tauri::command]
pub(crate) fn cmd_export_annotations_markdown_to(
    book_id: String,
    path: String,
    host: State<'_, AppState>,
) -> Answer<String> {
    let target = Path::new(&path);
    let is_a_book = target
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("epub"));
    if is_a_book {
        return Err(
            InklineError::InvalidArgument("notes are not written over a book".to_owned()).into(),
        );
    }
    let markdown = host.app.export_annotations_markdown(&book_id)?;
    std::fs::write(target, markdown).map_err(InklineError::Io)?;
    Ok(path)
}

/// Takes and clears the `.epub` paths passed on the command line when the app was launched.
#[tauri::command]
pub(crate) fn cmd_take_launch_files(host: State<'_, AppState>) -> Answer<Vec<String>> {
    Ok(host.take_launch_files())
}
