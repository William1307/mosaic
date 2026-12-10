//! Wire types for the Mosaic window-sync protocol (see `protocol/PROTOCOL.md`).
//!
//! The spec is the source of truth. If you change a type here, change the spec and the
//! fixtures in `protocol/fixtures/` in the same commit; the tests below decode every fixture.

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};

/// Protocol version carried in `hello`. Bump on breaking changes only.
pub const PROTOCOL_VERSION: u32 = 2;

/// Default TCP port of the side channel.
pub const DEFAULT_PORT: u16 = 48100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    Normal,
    Dialog,
    Popup,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub id: u64,
    pub pid: u32,
    pub process: String,
    pub title: String,
    pub rect: Rect,
    pub kind: WindowKind,
    pub owner: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Host,
    Client,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub role: Role,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<Size>,
}

/// Every message on the wire. Direction is documented per variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// Both directions.
    Hello(Hello),
    /// Both directions.
    Error { message: String },
    /// Host → client.
    WindowOpened { window: Window },
    /// Host → client. Full state, not a diff.
    WindowUpdated { window: Window },
    /// Host → client.
    WindowClosed { id: u64 },
    /// Host → client. `None` = no tracked window has focus.
    FocusChanged { id: Option<u64> },
    /// Host → client. End of the initial snapshot.
    SnapshotComplete,
    /// Client → host.
    FocusWindow { id: u64 },
    /// Client → host.
    CloseWindow { id: u64 },
}

impl Message {
    /// The `type` string of this message, as it appears on the wire.
    pub fn type_name(&self) -> &'static str {
        match self {
            Message::Hello(_) => "hello",
            Message::Error { .. } => "error",
            Message::WindowOpened { .. } => "window_opened",
            Message::WindowUpdated { .. } => "window_updated",
            Message::WindowClosed { .. } => "window_closed",
            Message::FocusChanged { .. } => "focus_changed",
            Message::SnapshotComplete => "snapshot_complete",
            Message::FocusWindow { .. } => "focus_window",
            Message::CloseWindow { .. } => "close_window",
        }
    }
}

/// Every `type` value in the protocol. Each must have a fixture in `protocol/fixtures/`.
pub const ALL_TYPES: &[&str] = &[
    "hello",
    "error",
    "window_opened",
    "window_updated",
    "window_closed",
    "focus_changed",
    "snapshot_complete",
    "focus_window",
    "close_window",
];

/// Result of decoding one line.
#[derive(Debug)]
pub enum Decoded {
    Message(Message),
    /// Valid JSON object with a `type` we don't know: log and ignore (forward compatibility).
    Unknown(String),
}

#[derive(Debug)]
pub enum DecodeError {
    Json(serde_json::Error),
    NotAnObject,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::Json(e) => write!(f, "invalid JSON: {e}"),
            DecodeError::NotAnObject => write!(f, "line is not a JSON object with a string `type`"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Decode one NDJSON line (without the trailing newline).
pub fn decode_line(line: &str) -> Result<Decoded, DecodeError> {
    let value: serde_json::Value = serde_json::from_str(line).map_err(DecodeError::Json)?;
    let ty = value
        .get("type")
        .and_then(|t| t.as_str())
        .ok_or(DecodeError::NotAnObject)?
        .to_owned();
    if !ALL_TYPES.contains(&ty.as_str()) {
        return Ok(Decoded::Unknown(ty));
    }
    serde_json::from_value(value)
        .map(Decoded::Message)
        .map_err(DecodeError::Json)
}

/// Encode a message as one line, including the trailing `\n`.
pub fn encode_line(msg: &Message) -> String {
    // Serializing these types cannot fail: no maps with non-string keys, no custom impls.
    let mut s = serde_json::to_string(msg).expect("message serialization is infallible");
    s.push('\n');
    s
}

/// Write one message and flush.
pub fn write_message<W: Write>(w: &mut W, msg: &Message) -> io::Result<()> {
    w.write_all(encode_line(msg).as_bytes())?;
    w.flush()
}

/// Read the next message. `Ok(None)` = clean EOF. Blank lines are skipped;
/// unknown types are returned as `Decoded::Unknown` for the caller to log.
pub fn read_message<R: BufRead>(r: &mut R) -> io::Result<Option<Decoded>> {
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        return decode_line(trimmed)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures")
    }

    #[test]
    fn every_type_has_a_fixture_and_round_trips() {
        for ty in ALL_TYPES {
            let path = fixtures_dir().join(format!("{ty}.json"));
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("missing fixture {}: {e}", path.display()));
            let msg = match decode_line(text.trim()).expect("fixture decodes") {
                Decoded::Message(m) => m,
                Decoded::Unknown(t) => panic!("fixture {ty} decoded as unknown type {t}"),
            };
            assert_eq!(
                msg.type_name(),
                *ty,
                "fixture file name must match its type"
            );
            let again = match decode_line(encode_line(&msg).trim()).unwrap() {
                Decoded::Message(m) => m,
                Decoded::Unknown(_) => unreachable!(),
            };
            assert_eq!(msg, again, "{ty} must round-trip");
        }
    }

    #[test]
    fn no_stray_fixtures() {
        for entry in std::fs::read_dir(fixtures_dir()).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let stem = name.trim_end_matches(".json");
            assert!(
                ALL_TYPES.contains(&stem),
                "fixture {name} has no matching type in ALL_TYPES"
            );
        }
    }

    #[test]
    fn unknown_type_is_not_an_error() {
        match decode_line(r#"{"type":"from_the_future","x":1}"#).unwrap() {
            Decoded::Unknown(t) => assert_eq!(t, "from_the_future"),
            other => panic!("expected Unknown, got {other:?}"),
        }
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let line = r#"{"type":"window_closed","id":7,"reason":"later-version field"}"#;
        assert!(matches!(
            decode_line(line).unwrap(),
            Decoded::Message(Message::WindowClosed { id: 7 })
        ));
    }

    #[test]
    fn encoded_line_is_single_line() {
        let msg = Message::Error {
            message: "a\nb".into(),
        };
        let line = encode_line(&msg);
        assert_eq!(line.matches('\n').count(), 1);
        assert!(line.ends_with('\n'));
    }

    #[test]
    fn read_message_skips_blank_lines_and_stops_at_eof() {
        let input = b"\n{\"type\":\"snapshot_complete\"}\n\n";
        let mut r = &input[..];
        assert!(matches!(
            read_message(&mut r).unwrap(),
            Some(Decoded::Message(Message::SnapshotComplete))
        ));
        assert!(read_message(&mut r).unwrap().is_none());
    }
}
