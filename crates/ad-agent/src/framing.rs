//! LSP framing: `Content-Length: N\r\n\r\n` then N bytes of UTF-8 JSON.
//!
//! The reader is incremental (a pipe delivers any chunk sizes) and bounded:
//! a header longer than [`MAX_HEADER`] or a body longer than [`MAX_BODY`] is
//! a fatal error — the stream cannot be trusted to resynchronise.
use serde_json::Value;

/// Bodies above this close the stream: only a guard against a runaway
/// writer (ADR-0085, soft limits).
pub const MAX_BODY: usize = 64 << 20;
/// The header block (all lines and the blank line) must fit in this.
pub const MAX_HEADER: usize = 8 << 10;

/// Every framing error closes the connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// No blank line within [`MAX_HEADER`] bytes.
    HeaderTooLong,
    /// Not ASCII, a line without `:`, or a `Content-Length` that is not a
    /// number. Fatal.
    BadHeader(String),
    /// The header has no `Content-Length`. Fatal.
    MissingLength,
    /// The announced body is above [`MAX_BODY`]. Fatal.
    BodyTooLarge(usize),
}

/// One complete frame: its JSON, or why the body is not JSON (not fatal:
/// the frame boundary is known, the session answers a parse error).
pub type Frame = Result<Value, String>;

#[derive(Default)]
pub struct FrameReader {
    buffer: Vec<u8>,
    /// Body length of the frame whose header was read.
    pending: Option<usize>,
    failed: bool,
}
impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }
    /// Appends bytes read from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        if !self.failed {
            self.buffer.extend_from_slice(bytes);
        }
    }
    /// The next complete frame, `None` while more bytes are needed. After a
    /// fatal error the reader yields nothing more.
    pub fn next_frame(&mut self) -> Option<Result<Frame, FrameError>> {
        if self.failed {
            return None;
        }
        let length = match self.pending {
            Some(length) => length,
            None => match self.header() {
                Ok(Some(length)) => length,
                Ok(None) => return None,
                Err(error) => {
                    self.failed = true;
                    self.buffer.clear();
                    return Some(Err(error));
                }
            },
        };
        self.pending = Some(length);
        if self.buffer.len() < length {
            return None;
        }
        let body: Vec<u8> = self.buffer.drain(..length).collect();
        self.pending = None;
        Some(Ok(match std::str::from_utf8(&body) {
            Ok(text) => serde_json::from_str(text).map_err(|e| e.to_string()),
            Err(_) => Err("the body is not UTF-8".into()),
        }))
    }
    /// Reads and removes a complete header; the body length.
    fn header(&mut self) -> Result<Option<usize>, FrameError> {
        let Some(end) = self.buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
            return if self.buffer.len() > MAX_HEADER {
                Err(FrameError::HeaderTooLong)
            } else {
                Ok(None)
            };
        };
        if end + 4 > MAX_HEADER {
            return Err(FrameError::HeaderTooLong);
        }
        let header: Vec<u8> = self.buffer.drain(..end + 4).collect();
        let text = std::str::from_utf8(&header[..end])
            .ok()
            .filter(|t| t.is_ascii())
            .ok_or_else(|| FrameError::BadHeader("not ASCII".into()))?;
        let mut length = None;
        for line in text.split("\r\n") {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| FrameError::BadHeader(format!("no ':' in {line:?}")))?;
            if name.trim().eq_ignore_ascii_case("content-length") {
                let value = value.trim();
                let parsed = value
                    .parse::<usize>()
                    .ok()
                    .filter(|_| value.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or_else(|| FrameError::BadHeader(format!("length {value:?}")))?;
                length = Some(parsed);
            }
        }
        let length = length.ok_or(FrameError::MissingLength)?;
        if length > MAX_BODY {
            return Err(FrameError::BodyTooLarge(length));
        }
        Ok(Some(length))
    }
}

/// One message as it goes on the wire.
pub fn encode(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frames(reader: &mut FrameReader) -> Vec<Result<Frame, FrameError>> {
        std::iter::from_fn(|| reader.next_frame()).collect()
    }

    #[test]
    fn frames_survive_any_chunking() {
        let mut wire = encode(&json!({"a": 1}));
        wire.extend(encode(&json!({"b": "ж"})));
        for chunk in 1..wire.len() {
            let mut reader = FrameReader::new();
            let mut got = Vec::new();
            for part in wire.chunks(chunk) {
                reader.push(part);
                got.extend(frames(&mut reader));
            }
            assert_eq!(
                got,
                vec![Ok(Ok(json!({"a": 1}))), Ok(Ok(json!({"b": "ж"})))],
                "chunk {chunk}"
            );
        }
    }

    #[test]
    fn broken_json_is_a_frame_error_but_not_fatal() {
        let mut reader = FrameReader::new();
        reader.push(b"Content-Length: 3\r\n\r\n{x}");
        reader.push(&encode(&json!(7)));
        let got = frames(&mut reader);
        assert!(matches!(got[0], Ok(Err(_))));
        assert_eq!(got[1], Ok(Ok(json!(7))));
        reader.push(b"Content-Length: 2\r\n\r\n\xff\xfe");
        assert!(matches!(reader.next_frame(), Some(Ok(Err(_)))));
    }

    #[test]
    fn hostile_headers_are_fatal_and_stop_the_reader() {
        let cases: Vec<(Vec<u8>, FrameError)> = vec![
            (vec![b'a'; MAX_HEADER + 1], FrameError::HeaderTooLong),
            (
                format!("X: {}\r\n\r\n", "a".repeat(MAX_HEADER)).into_bytes(),
                FrameError::HeaderTooLong,
            ),
            (
                b"Content-Type: json\r\n\r\n{}".to_vec(),
                FrameError::MissingLength,
            ),
            (
                b"Content-Length: -1\r\n\r\n".to_vec(),
                FrameError::BadHeader("length \"-1\"".into()),
            ),
            (
                b"Content-Length: 99999999999999999999999\r\n\r\n".to_vec(),
                FrameError::BadHeader("length \"99999999999999999999999\"".into()),
            ),
            (
                b"garbage\r\n\r\n".to_vec(),
                FrameError::BadHeader("no ':' in \"garbage\"".into()),
            ),
            (
                format!("Content-Length: {}\r\n\r\n", MAX_BODY + 1).into_bytes(),
                FrameError::BodyTooLarge(MAX_BODY + 1),
            ),
            (
                "Content-Length: 1\r\nИмя: x\r\n\r\n".as_bytes().to_vec(),
                FrameError::BadHeader("not ASCII".into()),
            ),
        ];
        for (wire, expected) in cases {
            let mut reader = FrameReader::new();
            reader.push(&wire);
            assert_eq!(reader.next_frame(), Some(Err(expected.clone())));
            reader.push(&encode(&json!(1)));
            assert_eq!(reader.next_frame(), None, "a failed reader stays closed");
        }
    }

    #[test]
    fn a_partial_body_waits_for_the_rest() {
        let mut reader = FrameReader::new();
        reader.push(b"Content-Length: 5\r\n\r\n[1,");
        assert_eq!(reader.next_frame(), None);
        reader.push(b"2]");
        assert_eq!(reader.next_frame(), Some(Ok(Ok(json!([1, 2])))));
    }
}
