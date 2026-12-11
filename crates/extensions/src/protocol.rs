use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::time::Instant;

use crate::manifest::Capability;

pub const MAX_LINE: usize = 64 * 1024;
pub type Job<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub duration_s: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueueItem {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub current: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Next,
    Previous,
    Seek(f64),
    Add { video_ids: Vec<String>, next: bool },
}
pub trait Backend: Send + Sync + 'static {
    // Implementations must be cancellation-safe: no detached work can issue a late command.
    fn command(&self, command: Command) -> Job<'_, Result<(), ()>>;
}
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub track: Option<Track>,
    pub queue: Vec<QueueItem>,
}
#[derive(Debug, Clone)]
pub struct Event {
    pub capability: Capability,
    pub method: &'static str,
    pub params: Value,
}

pub fn error(id: Value, code: i32, message: &'static str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub jsonrpc: String,
    pub id: Value,
    pub method: String,
    #[serde(default = "empty")]
    pub params: Value,
}
fn empty() -> Value {
    json!({})
}

pub fn parse(line: &[u8]) -> Result<Request, &'static str> {
    let request: Request = serde_json::from_slice(line).map_err(|_| "protocol")?;
    if request.jsonrpc != "2.0"
        || !(request.id.is_i64()
            || request.id.is_u64()
            || request.id.as_str().is_some_and(|s| s.len() <= 128))
    {
        return Err("protocol");
    }
    Ok(request)
}

pub async fn line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Vec<u8>, &'static str> {
    let mut result = Vec::new();
    loop {
        let buf = reader.fill_buf().await.map_err(|_| "io")?;
        if buf.is_empty() {
            return Err("exit");
        }
        let end = buf.iter().position(|b| *b == b'\n');
        let n = end.map_or(buf.len(), |i| i + 1);
        if result.len() + n > MAX_LINE {
            return Err("line_limit");
        }
        result.extend_from_slice(&buf[..n]);
        reader.consume(n);
        if end.is_some() {
            return Ok(result);
        }
    }
}

pub struct RateLimit(VecDeque<Instant>);
impl Default for RateLimit {
    fn default() -> Self {
        Self(VecDeque::with_capacity(20))
    }
}
impl RateLimit {
    pub fn allow(&mut self, now: Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1))
        {
            self.0.pop_front();
        }
        if self.0.len() == 20 {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

pub fn required(method: &str) -> Option<Capability> {
    match method {
        "now_playing.get" => Some(Capability::Track),
        "queue.get" => Some(Capability::ReadQueue),
        "playback.play" | "playback.pause" | "playback.next" | "playback.previous"
        | "playback.seek" => Some(Capability::ControlPlayback),
        "queue.add" => Some(Capability::ControlQueue),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seek {
    position_s: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    video_ids: Vec<String>,
    next: bool,
}
pub fn video_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub async fn dispatch(
    request: Request,
    caps: &BTreeSet<Capability>,
    snapshot: &Snapshot,
    backend: &dyn Backend,
) -> (Value, bool) {
    let Request {
        id, method, params, ..
    } = request;
    let Some(cap) = required(&method) else {
        return (error(id, -32601, "method not found"), false);
    };
    if !caps.contains(&cap) {
        return (error(id, -32003, "not permitted"), false);
    }
    let invalid = || (error(id.clone(), -32602, "invalid params"), false);
    let command = match method.as_str() {
        "playback.seek" => match serde_json::from_value::<Seek>(params) {
            Ok(p) if p.position_s.is_finite() && p.position_s >= 0. => {
                Some(Command::Seek(p.position_s))
            }
            _ => return invalid(),
        },
        "queue.add" => match serde_json::from_value::<Add>(params) {
            Ok(p)
                if !p.video_ids.is_empty()
                    && p.video_ids.len() <= 50
                    && p.video_ids.iter().all(|id| video_id(id)) =>
            {
                Some(Command::Add {
                    video_ids: p.video_ids,
                    next: p.next,
                })
            }
            _ => return invalid(),
        },
        _ => {
            if params != empty() {
                return invalid();
            }
            match method.as_str() {
                "now_playing.get" => {
                    return (
                        json!({"jsonrpc":"2.0","id":id,"result":snapshot.track}),
                        false,
                    );
                }
                "queue.get" => {
                    let mut budget = 60 * 1024;
                    let items: Vec<_> = snapshot
                        .queue
                        .iter()
                        .take(500)
                        .take_while(|item| {
                            let size = serde_json::to_vec(item).map_or(usize::MAX, |v| v.len() + 1);
                            if size > budget {
                                return false;
                            }
                            budget -= size;
                            true
                        })
                        .collect();
                    return (json!({"jsonrpc":"2.0","id":id,"result":items}), false);
                }
                "playback.play" => Some(Command::Play),
                "playback.pause" => Some(Command::Pause),
                "playback.next" => Some(Command::Next),
                "playback.previous" => Some(Command::Previous),
                _ => unreachable!(),
            }
        }
    };
    match tokio::time::timeout(Duration::from_secs(2), backend.command(command.unwrap())).await {
        Ok(Ok(())) => (json!({"jsonrpc":"2.0","id":id,"result":{}}), false),
        Ok(Err(())) => (error(id, -32000, "command unavailable"), false),
        Err(_) => (error(id, -32001, "request timed out"), true),
    }
}
