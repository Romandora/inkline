//! The JSON-RPC 2.0 envelope of MCP over stdio: what a line may hold, and how it is answered.

use serde_json::{Value, json};

/// The line is not JSON, or not one JSON value: there is no id to answer to.
pub(crate) const PARSE_ERROR: i64 = -32700;

/// The line is JSON, but not a well-formed request or notification.
pub(crate) const INVALID_REQUEST: i64 = -32600;

/// The method is not one this server implements.
pub(crate) const METHOD_NOT_FOUND: i64 = -32601;

/// The method is, but its parameters are not what it takes.
pub(crate) const INVALID_PARAMS: i64 = -32602;

/// The server failed on a well-formed request.
pub(crate) const INTERNAL_ERROR: i64 = -32603;

/// What a line holds once it is read.
pub(crate) enum Message {
    /// A request: it carries an id and expects an answer with the same id.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// A notification: no id, and never an answer.
    Notification,
}

/// How a line failed to be a message.
pub(crate) enum Rejected {
    /// Not JSON at all, or not a single value: answered with a null id.
    Unparsable,
    /// JSON, but not a request object; answered with whatever id it carries.
    Invalid { id: Value, reason: String },
}

/// Reads a line as a request or a notification, going by the rules of JSON-RPC 2.0: an object
/// with `jsonrpc: "2.0"` and a string `method`; an object with an `id` is a request, one
/// without it a notification.
pub(crate) fn classify(line: &str) -> Result<Message, Rejected> {
    let value: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => return Err(Rejected::Unparsable),
    };
    let invalid = |id: Value, reason: &str| Rejected::Invalid {
        id,
        reason: reason.to_owned(),
    };
    let Value::Object(fields) = value else {
        return Err(invalid(Value::Null, "a request has to be a JSON object"));
    };
    // JSON-RPC 2.0: an id is a string or a number. Nothing else is echoed back.
    let id = match fields.get("id") {
        None | Some(Value::Null) => Value::Null,
        Some(id @ (Value::String(_) | Value::Number(_))) => id.clone(),
        Some(_) => {
            return Err(invalid(
                Value::Null,
                "\"id\" has to be a string or a number",
            ));
        }
    };
    let Some(method) = fields.get("method") else {
        return Err(invalid(id, "\"method\" is missing"));
    };
    let Value::String(method) = method else {
        return Err(invalid(id, "\"method\" has to be a string"));
    };
    if method.is_empty() {
        return Err(invalid(id, "\"method\" is empty"));
    }
    if fields.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid(id, "\"jsonrpc\" has to be \"2.0\""));
    }
    // Clients that have no parameters to send may leave `params` out or send it as null.
    let params = match fields.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(params @ Value::Object(_)) => params.clone(),
        Some(_) => return Err(invalid(id, "\"params\" has to be an object")),
    };
    if fields.contains_key("id") {
        Ok(Message::Request {
            id,
            method: method.clone(),
            params,
        })
    } else {
        Ok(Message::Notification)
    }
}

/// The one-line response to a request that succeeded.
pub(crate) fn success(id: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

/// The one-line response to a request that could not be served.
pub(crate) fn failure(id: &Value, code: i64, message: impl std::fmt::Display) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.to_string() },
    })
    .to_string()
}
