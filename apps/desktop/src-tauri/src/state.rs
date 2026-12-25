//! What the host remembers between commands, and who is allowed to frame a chapter.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use inkline_ops::{BookDetail, InklineApp, InklineError};
use serde::Serialize;

/// The window that shows the UI: the only one that loads books.
pub(crate) const MAIN_WINDOW: &str = "main";

/// Event emitted to the main window when a second process forwards `.epub` paths to us.
pub(crate) const OPEN_FILES_EVENT: &str = "inkline://open-files";

/// The library behind the window.
pub(crate) struct AppState {
    /// Everything the commands do is done by it.
    pub(crate) app: InklineApp,
    /// The books whose resources the protocol serves — those with a tab — by full id.
    sessions: Mutex<HashMap<String, Arc<BookDetail>>>,
    /// `.epub` paths passed on the command line at cold start, drained once by the UI.
    launch_files: Mutex<Vec<String>>,
    /// The one origin allowed to frame a chapter: that of the main window.
    pub(crate) frame_ancestors: String,
}

/// What opening a book tells the UI (docs/03 §4.1).
#[derive(Debug, Clone, Serialize)]
pub struct BookOpenPayload {
    /// The book, with its table of contents, its spine and its progress.
    pub detail: BookDetail,
    /// Where the chapters of the book are served from on this platform.
    pub protocol_origin: &'static str,
}

impl AppState {
    /// The host over the default library (`INKLINE_DATA_DIR`, else the operating system's).
    pub(crate) fn new(
        frame_ancestors: String,
        launch_files: Vec<String>,
    ) -> Result<Self, InklineError> {
        Self::over(InklineApp::open_default()?, frame_ancestors, launch_files)
    }

    /// The host over a library of the caller's choosing, framed by the app's release origin:
    /// for tests.
    #[cfg(test)]
    pub(crate) fn open_at(
        data_dir: std::path::PathBuf,
        launch_files: Vec<String>,
    ) -> Result<Self, InklineError> {
        Self::over(
            InklineApp::open_at(data_dir)?,
            "http://tauri.localhost".to_owned(),
            launch_files,
        )
    }

    fn over(
        app: InklineApp,
        frame_ancestors: String,
        launch_files: Vec<String>,
    ) -> Result<Self, InklineError> {
        Ok(Self {
            app,
            sessions: Mutex::new(HashMap::new()),
            launch_files: Mutex::new(launch_files),
            frame_ancestors,
        })
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<String, Arc<BookDetail>>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drains and returns the `.epub` file paths passed at process launch.
    pub(crate) fn take_launch_files(&self) -> Vec<String> {
        std::mem::take(
            &mut *self
                .launch_files
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Opens the book to the protocol — from here on its chapters can be loaded — and
    /// shapes what the UI is told about it.
    pub(crate) fn admitted(&self, detail: BookDetail) -> BookOpenPayload {
        let payload = BookOpenPayload {
            protocol_origin: protocol_origin(),
            detail,
        };
        let book_id = payload.detail.summary.book_id.clone();
        self.sessions()
            .insert(book_id, Arc::new(payload.detail.clone()));
        payload
    }

    /// The book of a full id, when it is open.
    pub(crate) fn session(&self, book_id: &str) -> Option<Arc<BookDetail>> {
        self.sessions().get(book_id).cloned()
    }

    /// Closes a book to the protocol.
    pub(crate) fn forget(&self, book_id: &str) {
        self.sessions().remove(book_id);
    }
}

/// Where a book's resources are addressed on this platform (ADR-01). WebView2 maps the
/// `inkline` scheme to `http://inkline.localhost`; WebKit and WebKitGTK keep the scheme.
pub(crate) fn protocol_origin() -> &'static str {
    if cfg!(windows) {
        "http://inkline.localhost"
    } else {
        "inkline://localhost"
    }
}

/// The origin of the main window, the one a chapter's `frame-ancestors` names: the
/// development server while developing, and the app's own origin in a release. Never `*`.
pub(crate) fn app_origin(dev_url: Option<&str>) -> String {
    match dev_url {
        Some(url) => tauri::Url::parse(url)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_else(|_| url.to_owned()),
        None if cfg!(windows) => "http://tauri.localhost".to_owned(),
        None => "tauri://localhost".to_owned(),
    }
}
