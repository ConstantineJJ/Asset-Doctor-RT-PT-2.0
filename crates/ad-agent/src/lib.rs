//! ADR-0085: the agent channel protocol `ad.agent/1`.
//!
//! Agents (through the ConHub MCP adapter) talk to AD over a named pipe:
//! LSP framing (`Content-Length`) around JSON-RPC 2.0. This crate holds the
//! pure part — framing, message parsing, the session rules, the registry of
//! AD's tools and the lenient check of their arguments — so every input is
//! tested without a window, a GPU or a pipe. AD stays the only writer: edit
//! tools take the same path as «Применить». The handlers live in ad-desktop.
pub mod framing;
pub mod rpc;
pub mod session;
pub mod tools;

/// Protocol name and major version; a client naming another major is refused.
pub const PROTOCOL: &str = "ad.agent/1";
