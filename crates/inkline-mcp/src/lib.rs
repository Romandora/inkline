//! Inkline for AI agents: a Model Context Protocol server speaking JSON-RPC 2.0 over stdio,
//! one message per line (docs/03 §3).
//!
//! [`serve`] reads requests from anything line-oriented and writes responses to anything that
//! takes bytes — for `inkline mcp` the process's stdin and stdout — and [`McpServer`] answers
//! a single line, which is what tests and embedders want. Only responses ever reach the
//! output: logs, panics and errors belong to stderr, and nothing a client sends makes the
//! server exit.
//!
//! The server holds no logic of its own. Every tool reads its arguments, checks them, and
//! calls [`inkline_ops::InklineApp`].

mod protocol;
mod schema;
mod tools;

#[cfg(test)]
mod tests;

use std::io::{BufRead, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, MutexGuard, PoisonError};

use inkline_ops::InklineApp;
use serde_json::{Value, json};

/// The oldest protocol version this server speaks; the one assumed until `initialize`.
pub const OLDEST_PROTOCOL_VERSION: &str = "2024-11-05";

/// The newest protocol version this server speaks; what a client asking for a version this
/// server does not know is offered.
pub const NEWEST_PROTOCOL_VERSION: &str = "2025-06-18";

/// Every protocol version this server speaks, oldest first.
pub const PROTOCOL_VERSIONS: &[&str] = &[
    OLDEST_PROTOCOL_VERSION,
    "2025-03-26",
    NEWEST_PROTOCOL_VERSION,
];

/// From this version on, a tool's answer also carries its data as `structuredContent`.
const STRUCTURED_CONTENT_SINCE: &str = "2025-06-18";

/// Longest request line that is read to the end; a longer one is refused as a whole.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Answers MCP requests. Create one with [`McpServer::new`], or let [`serve`] do it.
pub struct McpServer {
    app: InklineApp,
    /// The protocol version agreed on in `initialize`; the oldest one until then.
    negotiated: Mutex<&'static str>,
}

impl McpServer {
    /// A server that answers from this application (and its data directory).
    pub fn new(app: InklineApp) -> Self {
        Self {
            app,
            negotiated: Mutex::new(OLDEST_PROTOCOL_VERSION),
        }
    }

    /// Answers one request line: the response line, or `None` for a notification, which is
    /// never answered. A line that is not a request at all is answered with an error.
    pub fn answer(&self, line: &str) -> Option<String> {
        let message = match protocol::classify(line) {
            Ok(message) => message,
            Err(protocol::Rejected::Unparsable) => {
                return Some(protocol::failure(
                    &Value::Null,
                    protocol::PARSE_ERROR,
                    "the line is not JSON",
                ));
            }
            Err(protocol::Rejected::Invalid { id, reason }) => {
                return Some(protocol::failure(&id, protocol::INVALID_REQUEST, reason));
            }
        };
        let (id, method, params) = match message {
            protocol::Message::Request { id, method, params } => (id, method, params),
            protocol::Message::Notification => return None,
        };
        // A panic in a tool is the server's fault, not the client's: it is reported as such
        // and the server goes on.
        Some(
            catch_unwind(AssertUnwindSafe(|| self.dispatch(&id, &method, params))).unwrap_or_else(
                |_| protocol::failure(&id, protocol::INTERNAL_ERROR, "internal error"),
            ),
        )
    }

    fn dispatch(&self, id: &Value, method: &str, params: Value) -> String {
        match method {
            "initialize" => match tools::initialize(&params) {
                Ok((result, version)) => {
                    *self.negotiated() = version;
                    protocol::success(id, result)
                }
                Err(rejected) => protocol::failure(id, protocol::INVALID_PARAMS, rejected.message),
            },
            "ping" => protocol::success(id, json!({})),
            "tools/list" => protocol::success(id, schema::list()),
            "tools/call" => match tools::call(&self.app, &params, *self.negotiated()) {
                Ok(result) => protocol::success(id, result),
                Err(rejected) => protocol::failure(id, protocol::INVALID_PARAMS, rejected.message),
            },
            other => protocol::failure(
                id,
                protocol::METHOD_NOT_FOUND,
                format!("unknown method: {other}"),
            ),
        }
    }

    fn negotiated(&self) -> MutexGuard<'_, &'static str> {
        self.negotiated
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Runs the server on a line-oriented input and an output, until the input ends.
///
/// Blank lines are skipped. A line that is not a usable request is answered with an error
/// and forgotten. A line longer than [`MAX_LINE_BYTES`] is dropped whole — the rest of it is
/// never held in memory — and said so. The output gets nothing but one-line responses.
pub fn serve(
    app: InklineApp,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> std::io::Result<()> {
    let server = McpServer::new(app);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut *input)
            .take(MAX_LINE_BYTES as u64)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let ended = line.last() == Some(&b'\n');
        if !ended && read == MAX_LINE_BYTES {
            skip_line(input)?;
            respond(
                output,
                &protocol::failure(
                    &Value::Null,
                    protocol::INVALID_REQUEST,
                    format!("a request line may be at most {MAX_LINE_BYTES} bytes long"),
                ),
            )?;
            continue;
        }
        // A client may end its lines with CRLF.
        let body = &line[..line.len() - usize::from(ended)];
        let body = body.strip_suffix(b"\r").unwrap_or(body);
        match std::str::from_utf8(body) {
            Ok(text) if !text.trim().is_empty() => {
                if let Some(response) = server.answer(text) {
                    respond(output, &response)?;
                }
            }
            Ok(_) => {}
            Err(_) => respond(
                output,
                &protocol::failure(&Value::Null, protocol::PARSE_ERROR, "the line is not UTF-8"),
            )?,
        }
        if !ended {
            // The input is over; this was its last line.
            return Ok(());
        }
    }
}

fn respond(output: &mut impl Write, response: &str) -> std::io::Result<()> {
    writeln!(output, "{response}")?;
    output.flush()
}

/// Reads and drops what is left of a line that was too long — and nothing beyond its end,
/// where the next request begins — holding no more than a small buffer of it.
fn skip_line(input: &mut impl BufRead) -> std::io::Result<()> {
    const CHUNK: u64 = 8192;
    let mut chunk = Vec::with_capacity(CHUNK as usize);
    loop {
        chunk.clear();
        let read = (&mut *input).take(CHUNK).read_until(b'\n', &mut chunk)?;
        if read == 0 || chunk.last() == Some(&b'\n') {
            return Ok(());
        }
    }
}
