use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Serialize)]
pub struct Request<'a> {
    pub id: u64,
    pub method: &'a str,
    pub params: &'a Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    AuthExpired,
    Network,
    Unplayable,
    Upstream,
    Timeout,
    BadRequest,
    Internal,
    /// The bridge isn't running (set on the Rust side only).
    BridgeDown,
    CursorExpired,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireError {
    pub kind: ErrorKind,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Incoming {
    Response {
        id: u64,
        ok: bool,
        #[serde(default)]
        result: Value,
        error: Option<WireError>,
    },
    Event {
        event: String,
        #[serde(default)]
        data: Value,
    },
}
