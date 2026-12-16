//! One client connection (ADR-0085): `initialize` first, then `tools/list`
//! and `tools/call`. Malformed messages are answered, never punished; only a
//! broken frame header closes the stream (it cannot resynchronise).
use crate::{
    PROTOCOL,
    framing::{Frame, FrameError},
    rpc::{self, Code, Error, Id, Incoming},
    tools::{self, Call, Registry},
};
use serde_json::{Value, json};
use std::sync::Arc;

/// Answers above this become a `too_large` error (a guard, not a policy:
/// lists page and pictures are sized by the agent).
pub const MAX_REPLY: usize = 64 << 20;

/// A checked request for AD to answer on its own thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// `tools/list`: AD answers with the registry and its switches.
    ListTools,
    /// `tools/call`: the tool, checked arguments and warnings.
    Call(Call),
}

/// What the connection does after one frame.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// Written back at once.
    pub reply: Option<Value>,
    /// For AD to answer (from the document's snapshot, or as an edit).
    pub dispatch: Option<(Id, Request)>,
    /// Close the connection; the reason for the journal.
    pub close: Option<String>,
}

pub struct Session {
    ad_version: String,
    session: String,
    registry: Arc<Registry>,
    client: Option<(String, String)>,
}
impl Session {
    /// `session`: AD's run id, so a client can tell a restarted AD apart.
    pub fn new(
        ad_version: impl Into<String>,
        session: impl Into<String>,
        registry: Arc<Registry>,
    ) -> Self {
        Self {
            ad_version: ad_version.into(),
            session: session.into(),
            registry,
            client: None,
        }
    }
    /// The client's name and version after `initialize`.
    pub fn client(&self) -> Option<(&str, &str)> {
        self.client.as_ref().map(|(n, v)| (n.as_str(), v.as_str()))
    }
    pub fn on_frame(&mut self, frame: Result<Frame, FrameError>) -> Outcome {
        let reply = |id: Option<&Id>, error: Error| Outcome {
            reply: Some(error.to_json(id)),
            ..Outcome::default()
        };
        let value = match frame {
            Err(error) => {
                return Outcome {
                    close: Some(format!("framing: {error:?}")),
                    ..Outcome::default()
                };
            }
            Ok(Err(why)) => {
                return reply(
                    None,
                    Error::new(Code::ParseError, format!("not JSON: {why}")),
                );
            }
            Ok(Ok(value)) => value,
        };
        let (id, method, params) = match rpc::parse(&value) {
            Err((id, error)) => return reply(id.as_ref(), error),
            // The client sends no notifications in v1; they are ignored.
            Ok(Incoming::Notification { .. }) => return Outcome::default(),
            Ok(Incoming::Request { id, method, params }) => (id, method, params),
        };
        match (method.as_str(), self.client.is_some()) {
            ("initialize", false) => self.initialize(&id, &params),
            ("initialize", true) => reply(
                Some(&id),
                Error::new(Code::InvalidRequest, "already initialized"),
            ),
            (_, false) => reply(
                Some(&id),
                Error::new(Code::NotInitialized, "call initialize first"),
            ),
            ("tools/list", true) => Outcome {
                dispatch: Some((id, Request::ListTools)),
                ..Outcome::default()
            },
            ("tools/call", true) => match tools::call(&self.registry, &params) {
                Ok(call) => Outcome {
                    dispatch: Some((id, Request::Call(call))),
                    ..Outcome::default()
                },
                Err(error) => reply(Some(&id), error),
            },
            (other, true) => reply(
                Some(&id),
                Error::new(
                    Code::MethodNotFound,
                    format!("{other:?}: AD answers initialize, tools/list and tools/call"),
                ),
            ),
        }
    }
    fn initialize(&mut self, id: &Id, params: &serde_json::Map<String, Value>) -> Outcome {
        let error = |error: Error| Outcome {
            reply: Some(error.to_json(Some(id))),
            ..Outcome::default()
        };
        let protocol = params.get("protocol").and_then(Value::as_str).unwrap_or("");
        if protocol != PROTOCOL && !protocol.starts_with(&format!("{PROTOCOL}.")) {
            return error(
                Error::new(Code::UnsupportedProtocol, format!("AD speaks {PROTOCOL}"))
                    .with("supported", json!([PROTOCOL])),
            );
        }
        let client = params.get("client");
        let name = client
            .and_then(|c| c.get("name"))
            .and_then(Value::as_str)
            .map(|n| {
                n.chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect::<String>()
            })
            .filter(|n| !n.trim().is_empty());
        let Some(name) = name else {
            return error(
                Error::new(
                    Code::InvalidParams,
                    "client.name is required (shown to the owner)",
                )
                .with("argument", json!("client.name")),
            );
        };
        let version = client
            .and_then(|c| c.get("version"))
            .and_then(Value::as_str)
            .map(|v| v.chars().filter(|c| !c.is_control()).take(64).collect())
            .unwrap_or_default();
        self.client = Some((name, version));
        Outcome {
            reply: Some(rpc::result(
                id,
                json!({
                    "protocol": PROTOCOL,
                    "ad_version": self.ad_version,
                    "session": self.session,
                    "tools": self.registry.len(),
                    "notifications": [
                        "document/changed", "task/progress", "task/finished", "handoff/ready",
                    ],
                }),
            )),
            ..Outcome::default()
        }
    }
}

/// AD's answer to a dispatched request, checked against [`MAX_REPLY`].
pub fn answer(id: &Id, answer: Result<Value, Error>) -> Value {
    let message = match answer {
        Ok(value) => rpc::result(id, value),
        Err(error) => error.to_json(Some(id)),
    };
    let size = message.to_string().len();
    if size > MAX_REPLY {
        return Error::new(
            Code::TooLarge,
            "the answer is too large; ask for a smaller page",
        )
        .with("bytes", json!(size))
        .to_json(Some(id));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::{FrameReader, encode};
    use crate::tools::{Kind, Tool};

    fn registry() -> Arc<Registry> {
        let mut registry = Registry::new();
        registry
            .add(Tool {
                name: "model_summary".into(),
                title: "Сводка".into(),
                description: "Counts, bounds and scan state of a model.".into(),
                kind: Kind::Read,
                input_schema: json!({
                    "type": "object",
                    "properties": {"document": {"type": "integer"}},
                    "required": ["document"],
                }),
            })
            .expect("registered");
        Arc::new(registry)
    }
    fn session() -> Session {
        Session::new("2.21.0", "run-1", registry())
    }
    fn send(session: &mut Session, message: Value) -> Outcome {
        session.on_frame(Ok(Ok(message)))
    }
    fn request(id: i64, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }
    fn reason(outcome: &Outcome) -> Value {
        outcome.reply.as_ref().expect("reply")["error"]["data"]["reason"].clone()
    }
    fn init() -> Value {
        request(
            1,
            "initialize",
            json!({"protocol": PROTOCOL, "client": {"name": "ConHub"}}),
        )
    }

    #[test]
    fn initialize_comes_first_and_only_once() {
        let mut session = session();
        let early = send(&mut session, request(1, "tools/list", json!({})));
        assert_eq!(reason(&early), json!("not_initialized"));
        assert_eq!(early.dispatch, None);
        let wrong = send(
            &mut session,
            request(
                2,
                "initialize",
                json!({"protocol": "ad.agent/2", "client": {"name": "x"}}),
            ),
        );
        assert_eq!(reason(&wrong), json!("unsupported_protocol"));
        let nameless = send(
            &mut session,
            request(
                2,
                "initialize",
                json!({"protocol": PROTOCOL, "client": {"name": "\u{7}"}}),
            ),
        );
        assert_eq!(reason(&nameless), json!("invalid_params"));
        let ok = send(&mut session, init());
        let reply = ok.reply.expect("reply");
        assert_eq!(reply["result"]["protocol"], json!(PROTOCOL));
        assert_eq!(reply["result"]["tools"], json!(1));
        assert_eq!(session.client(), Some(("ConHub", "")));
        assert_eq!(
            reason(&send(&mut session, init())),
            json!("invalid_request")
        );
    }

    #[test]
    fn tools_are_listed_and_called_through_ad() {
        let mut session = session();
        send(&mut session, init());
        let list = send(&mut session, request(2, "tools/list", json!({})));
        assert_eq!(list.dispatch, Some((Id::Number(2), Request::ListTools)));
        let call = send(
            &mut session,
            request(
                3,
                "tools/call",
                json!({"name": "model_summary", "arguments": {"document": 4, "why": "curious"}}),
            ),
        );
        let Some((Id::Number(3), Request::Call(call))) = call.dispatch else {
            panic!("dispatched call expected");
        };
        assert_eq!(call.arguments["document"], json!(4));
        assert_eq!(call.warnings.len(), 1, "the unknown argument is reported");
        let unknown = send(
            &mut session,
            request(4, "tools/call", json!({"name": "teleport"})),
        );
        assert_eq!(reason(&unknown), json!("unknown_tool"));
        let method = send(&mut session, request(5, "documents/list", json!({})));
        assert_eq!(reason(&method), json!("method_not_found"));
    }

    #[test]
    fn malformed_messages_are_answered_and_the_connection_stays() {
        let mut session = session();
        send(&mut session, init());
        for _ in 0..10 {
            let outcome = session.on_frame(Ok(Err("x".into())));
            assert_eq!(reason(&outcome), json!("parse_error"));
            assert_eq!(outcome.close, None);
            assert_eq!(send(&mut session, json!([1])).close, None);
        }
        let still = send(&mut session, request(9, "tools/list", json!({})));
        assert!(still.dispatch.is_some());
    }

    #[test]
    fn a_broken_frame_header_closes_at_once() {
        let mut session = session();
        let mut reader = FrameReader::new();
        reader.push(b"Content-Length: 99999999\r\n\r\n");
        let outcome = session.on_frame(reader.next_frame().expect("frame"));
        assert!(outcome.close.expect("closed").contains("BodyTooLarge"));
        assert_eq!(outcome.reply, None);
    }

    #[test]
    fn junk_never_reaches_ad_before_initialize() {
        let mut session = session();
        let mut reader = FrameReader::new();
        for frame in [
            encode(&json!(null)),
            encode(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": {"name": "model_summary", "arguments": {"document": 1}}})),
            b"Content-Length: 1\r\n\r\n}".to_vec(),
            encode(&json!({"method": 7})),
        ] {
            reader.push(&frame);
            while let Some(frame) = reader.next_frame() {
                assert_eq!(session.on_frame(frame).dispatch, None);
            }
        }
    }

    #[test]
    fn oversized_answers_become_too_large_errors() {
        let id = Id::Number(4);
        assert_eq!(answer(&id, Ok(json!({"a": 1})))["result"]["a"], json!(1));
        let big = answer(&id, Ok(json!("x".repeat(MAX_REPLY))));
        assert_eq!(big["error"]["data"]["reason"], json!("too_large"));
        let error = answer(&id, Err(Error::new(Code::NotFound, "no such finding")));
        assert_eq!(error["error"]["data"]["reason"], json!("not_found"));
    }
}
