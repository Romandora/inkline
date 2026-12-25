//! What a failed command tells the UI.

use inkline_ops::InklineError;
use inkline_ops::error_code;
use serde::Serialize;

/// An error as the UI receives it: the code the CLI and the MCP server give the same
/// failure, and the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SerializableError {
    /// One of the codes of [`error_code`], such as `book_not_found`.
    pub code: &'static str,
    /// What went wrong, in words.
    pub message: String,
}

impl From<InklineError> for SerializableError {
    fn from(error: InklineError) -> Self {
        Self {
            code: error_code(&error),
            message: error.to_string(),
        }
    }
}
