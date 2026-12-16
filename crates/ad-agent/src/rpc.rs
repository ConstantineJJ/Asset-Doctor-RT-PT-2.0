//! JSON-RPC 2.0 messages: what came in, and the answers AD sends.
use serde_json::{Map, Value, json};

/// Request id: a number or a string (JSON-RPC 2.0; null is not accepted).
#[derive(Clone, Debug, PartialEq)]
pub enum Id {
    Number(i64),
    Text(String),
}
impl Id {
    pub fn to_json(&self) -> Value {
        match self {
            Id::Number(n) => json!(n),
            Id::Text(s) => json!(s),
        }
    }
}

/// A well-formed message from the client.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Request {
        id: Id,
        method: String,
        params: Map<String, Value>,
    },
    /// No id: no answer is sent (v1 defines none from the client).
    Notification {
        method: String,
        params: Map<String, Value>,
    },
}

/// Error codes: JSON-RPC's own, then AD's (ADR-0085).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    ParseError,
    InvalidRequest,
    MethodNotFound,
    InvalidParams,
    Internal,
    NotInitialized,
    StaleRevision,
    UnknownDocument,
    NotAllowed,
    Busy,
    TooLarge,
    NotFound,
    UnsupportedProtocol,
    NotScanned,
    UnknownTool,
}
impl Code {
    pub fn number(self) -> i64 {
        match self {
            Code::ParseError => -32700,
            Code::InvalidRequest => -32600,
            Code::MethodNotFound => -32601,
            Code::InvalidParams => -32602,
            Code::Internal => -32603,
            Code::NotInitialized => -32001,
            Code::StaleRevision => -32002,
            Code::UnknownDocument => -32003,
            Code::NotAllowed => -32004,
            Code::Busy => -32005,
            Code::TooLarge => -32006,
            Code::NotFound => -32007,
            Code::UnsupportedProtocol => -32008,
            Code::NotScanned => -32009,
            Code::UnknownTool => -32010,
        }
    }
    /// Stable machine name in `error.data.reason`.
    pub fn name(self) -> &'static str {
        match self {
            Code::ParseError => "parse_error",
            Code::InvalidRequest => "invalid_request",
            Code::MethodNotFound => "method_not_found",
            Code::InvalidParams => "invalid_params",
            Code::Internal => "internal",
            Code::NotInitialized => "not_initialized",
            Code::StaleRevision => "stale_revision",
            Code::UnknownDocument => "unknown_document",
            Code::NotAllowed => "not_allowed",
            Code::Busy => "busy",
            Code::TooLarge => "too_large",
            Code::NotFound => "not_found",
            Code::UnsupportedProtocol => "unsupported_protocol",
            Code::NotScanned => "not_scanned",
            Code::UnknownTool => "unknown_tool",
        }
    }
}

/// An error answer before it gets its id.
#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: Code,
    pub message: String,
    /// Extra facts (merged into `data` next to `reason`).
    pub data: Map<String, Value>,
}
impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: Map::new(),
        }
    }
    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.data.insert(key.into(), value);
        self
    }
    /// The answer to `id` (None: the id could not be read).
    pub fn to_json(&self, id: Option<&Id>) -> Value {
        let mut data = self.data.clone();
        data.insert("reason".into(), json!(self.code.name()));
        json!({
            "jsonrpc": "2.0",
            "id": id.map_or(Value::Null, Id::to_json),
            "error": {"code": self.code.number(), "message": self.message, "data": data},
        })
    }
}

/// A successful answer.
pub fn result(id: &Id, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id.to_json(), "result": result})
}

/// A notification from AD.
pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

/// Reads one JSON value as a message. On failure, the id if it was readable.
pub fn parse(value: &Value) -> Result<Incoming, (Option<Id>, Error)> {
    let invalid = |id: Option<Id>, why: &str| Err((id, Error::new(Code::InvalidRequest, why)));
    let Some(object) = value.as_object() else {
        return invalid(
            None,
            "a message is a JSON object (batches are not supported)",
        );
    };
    let id = match object.get("id") {
        None => None,
        Some(Value::Number(n)) => match n.as_i64() {
            Some(n) => Some(Id::Number(n)),
            None => return invalid(None, "id must be an integer or a string"),
        },
        Some(Value::String(s)) if s.len() <= 128 => Some(Id::Text(s.clone())),
        Some(_) => return invalid(None, "id must be an integer or a string (≤ 128 bytes)"),
    };
    if object.get("jsonrpc") != Some(&json!("2.0")) {
        return invalid(id, "jsonrpc must be \"2.0\"");
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return invalid(id, "method must be a string");
    };
    if method.is_empty() || method.len() > 64 {
        return invalid(id, "method must be 1–64 bytes");
    }
    let params = match object.get("params") {
        None => Map::new(),
        Some(Value::Object(params)) => params.clone(),
        Some(_) => {
            return Err((
                id,
                Error::new(Code::InvalidParams, "params must be an object"),
            ));
        }
    };
    let method = method.to_owned();
    Ok(match id {
        Some(id) => Incoming::Request { id, method, params },
        None => Incoming::Notification { method, params },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_notifications_are_told_apart() {
        assert_eq!(
            parse(&json!({"jsonrpc": "2.0", "id": 3, "method": "documents/list"})),
            Ok(Incoming::Request {
                id: Id::Number(3),
                method: "documents/list".into(),
                params: Map::new()
            })
        );
        assert!(matches!(
            parse(&json!({"jsonrpc": "2.0", "method": "x", "params": {"a": 1}})),
            Ok(Incoming::Notification { .. })
        ));
    }

    #[test]
    fn malformed_messages_are_refused_with_the_id_when_readable() {
        let refused = |v: Value| parse(&v).unwrap_err();
        assert_eq!(refused(json!([1, 2])).0, None);
        assert_eq!(
            refused(json!({"jsonrpc": "2.0", "id": 1.5, "method": "a"})).0,
            None
        );
        assert_eq!(
            refused(json!({"jsonrpc": "2.0", "id": null, "method": "a"})).0,
            None
        );
        let (id, error) = refused(json!({"jsonrpc": "1.0", "id": "x", "method": "a"}));
        assert_eq!(id, Some(Id::Text("x".into())));
        assert_eq!(error.code, Code::InvalidRequest);
        let (_, error) = refused(json!({"jsonrpc": "2.0", "id": 1, "method": "a", "params": [1]}));
        assert_eq!(error.code, Code::InvalidParams);
        let (_, error) = refused(json!({"jsonrpc": "2.0", "id": 1, "method": "a".repeat(65)}));
        assert_eq!(error.code, Code::InvalidRequest);
        let (id, _) = refused(json!({"jsonrpc": "2.0", "id": "x".repeat(129), "method": "a"}));
        assert_eq!(id, None);
    }

    #[test]
    fn error_answers_carry_a_stable_reason() {
        let answer = Error::new(Code::StaleRevision, "old")
            .with("revision", json!(7))
            .to_json(Some(&Id::Number(1)));
        assert_eq!(answer["error"]["code"], json!(-32002));
        assert_eq!(answer["error"]["data"]["reason"], json!("stale_revision"));
        assert_eq!(answer["error"]["data"]["revision"], json!(7));
        assert_eq!(answer["id"], json!(1));
        assert_eq!(
            Error::new(Code::ParseError, "x").to_json(None)["id"],
            Value::Null
        );
    }
}
