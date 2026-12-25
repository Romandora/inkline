//! Where a command writes: standard output, as text or as JSON. Errors go to standard error
//! in text mode; in JSON mode, where everything read from the output is JSON, they go to
//! standard output as one JSON object instead.

use std::io::{self, Write};

use inkline_core::InklineError;
use inkline_ops::error_code;
use serde::Serialize;
use serde_json::json;

pub(crate) struct Output {
    json: bool,
    stdout: io::StdoutLock<'static>,
}

impl Output {
    pub(crate) fn new(json: bool) -> Self {
        Self {
            json,
            stdout: io::stdout().lock(),
        }
    }

    pub(crate) fn is_json(&self) -> bool {
        self.json
    }

    /// A line of the text report; in JSON mode the command prints one value instead.
    pub(crate) fn line(&mut self, line: impl AsRef<str>) -> Result<(), InklineError> {
        if !self.json {
            writeln!(self.stdout, "{}", line.as_ref())?;
        }
        Ok(())
    }

    /// Text as it is, in both modes: a chapter, a page of Markdown.
    pub(crate) fn raw(&mut self, text: &str) -> Result<(), InklineError> {
        if self.json {
            return Ok(());
        }
        write!(self.stdout, "{text}")?;
        if !text.ends_with('\n') {
            writeln!(self.stdout)?;
        }
        Ok(())
    }

    /// The one value a command answers with; in text mode it has printed its report instead.
    pub(crate) fn value(&mut self, value: &impl Serialize) -> Result<(), InklineError> {
        if self.json {
            let json = serde_json::to_string_pretty(value)
                .map_err(|e| InklineError::Storage(format!("cannot encode the answer: {e}")))?;
            writeln!(self.stdout, "{json}")?;
        }
        Ok(())
    }

    /// A remark for the person at the terminal, never part of the report: standard error
    /// in both modes.
    pub(crate) fn note(&mut self, note: impl AsRef<str>) -> Result<(), InklineError> {
        writeln!(io::stderr().lock(), "{}", note.as_ref())?;
        Ok(())
    }

    /// Says why a command failed.
    pub(crate) fn error(&mut self, error: &InklineError) {
        let reported = if self.json {
            writeln!(
                self.stdout,
                "{}",
                json!({ "error": { "code": error_code(error), "message": error.to_string() } })
            )
        } else {
            writeln!(io::stderr().lock(), "error: {error}")
        };
        // Nothing can be done about a failure to report a failure.
        let _ = reported;
    }
}
