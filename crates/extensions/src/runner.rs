use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::{
    Session,
    manifest::Validated,
    process, protocol,
    queue::{Events, QueuedEvent},
};
use protocol::{Backend, RateLimit, Snapshot};

pub struct Config {
    pub extension: Validated,
    pub node: std::path::PathBuf,
    pub data: std::path::PathBuf,
    pub backend: Arc<dyn Backend>,
    pub snapshot: Arc<Mutex<Snapshot>>,
    pub events: Arc<Events>,
    pub session: watch::Receiver<Session>,
    pub generation: u64,
}

async fn write(writer: &mut (impl AsyncWrite + Unpin), value: &Value) -> Result<(), &'static str> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| "protocol")?;
    if bytes.len() + 1 > protocol::MAX_LINE {
        return Err("output_limit");
    }
    bytes.push(b'\n');
    tokio::time::timeout(Duration::from_secs(2), writer.write_all(&bytes))
        .await
        .map_err(|_| "write_timeout")?
        .map_err(|_| "io")
}

async fn write_event(
    writer: &mut (impl AsyncWrite + Unpin),
    queued: QueuedEvent,
    session: &mut watch::Receiver<Session>,
    generation: u64,
) -> Result<(), &'static str> {
    if queued.generation != generation || !session.borrow_and_update().accepts(generation) {
        return Ok(());
    }
    let event = queued.event;
    let value = json!({"jsonrpc":"2.0","method":event.method,"params":event.params});
    tokio::select! {
        biased;
        _ = session.changed() => Ok(()),
        result = write(writer, &value) => result,
    }
}

// Every task owns a guard: cancellation of the manager also cancels I/O helpers.
struct Abort(tokio::task::AbortHandle);
impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn run(
    config: &Config,
    stop: &mut watch::Receiver<bool>,
    started: impl FnOnce(),
) -> Result<(), &'static str> {
    let (mut child, job) = process::spawn(&config.extension, &config.node, &config.data)?;
    let mut stderr = child.stderr.take().ok_or("io")?;
    let tail = Arc::new(Mutex::new(std::collections::VecDeque::with_capacity(4096)));
    let captured = tail.clone();
    let mut drain = tokio::spawn(async move {
        let mut bytes = [0; 1024];
        while let Ok(n) = stderr.read(&mut bytes).await {
            if n == 0 {
                break;
            }
            let mut tail = captured.lock().unwrap();
            let discard = (tail.len() + n).saturating_sub(4096);
            tail.drain(..discard);
            tail.extend(&bytes[..n]);
        }
    });
    let _drain = Abort(drain.abort_handle());
    let result = communicate(config, stop, started, &mut child).await;
    drop(job);
    let _ = child.wait().await;
    // Kill the whole Job before waiting for EOF: descendants can hold stderr open.
    let _ = tokio::time::timeout(Duration::from_secs(1), &mut drain).await;
    drain.abort();
    if result.is_err() {
        let own = config.data.join(&config.extension.manifest.id);
        if crate::manifest::no_reparse(&config.data).is_ok()
            && crate::manifest::no_reparse(&own).is_ok()
        {
            use std::io::Write;
            // Do not follow a file planted by the child (including hard links).
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(own.join("last-error.txt"))
            {
                let bytes: Vec<u8> = tail.lock().unwrap().iter().copied().collect();
                let _ = file.write_all(&bytes);
            }
        }
    }
    result
}

async fn communicate(
    config: &Config,
    stop: &mut watch::Receiver<bool>,
    started: impl FnOnce(),
    child: &mut process::Child,
) -> Result<(), &'static str> {
    let mut input = child.stdin.take().ok_or("io")?;
    let mut output = BufReader::new(child.stdout.take().ok_or("io")?);
    let handshake = async {
        write(&mut input, &json!({"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{
            "api_version":1,"app_version":env!("CARGO_PKG_VERSION"),"capabilities":config.extension.manifest.capabilities
        }})).await?;
        let bytes = protocol::line(&mut output).await?;
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| "protocol")?;
        if response.get("jsonrpc") != Some(&json!("2.0"))
            || response.get("id") != Some(&json!("initialize"))
            || response.get("result").is_none()
            || response.get("error").is_some()
            || response.get("method").is_some()
        {
            return Err("handshake");
        }
        Ok(())
    };
    let initialized = tokio::select! {
        _ = stop.changed() => false,
        result = tokio::time::timeout(Duration::from_secs(5), handshake) => {
            result.map_err(|_| "handshake_timeout")??;
            true
        }
    };
    if !initialized {
        return Ok(());
    }
    started();
    let (responses, mut rx) = mpsc::channel::<Value>(32);
    let (failed, failure) = oneshot::channel();
    let queue = config.events.clone();
    let mut session = config.session.clone();
    let generation = config.generation;
    let writer = tokio::spawn(async move {
        let result = async {
            loop {
                let value = tokio::select! {
                    biased;
                    response = rx.recv() => match response { Some(v) => v, None => return Ok(()) },
                    event = queue.pop() => {
                        write_event(&mut input, event, &mut session, generation).await?;
                        continue;
                    },
                };
                write(&mut input, &value).await?;
            }
        }
        .await;
        let _ = failed.send(result);
    });
    let _writer = Abort(writer.abort_handle());
    let read = async {
        let mut rate = RateLimit::default();
        let mut timeouts = 0;
        loop {
            let bytes = protocol::line(&mut output).await?;
            let request = protocol::parse(&bytes)?;
            let response = if !rate.allow(Instant::now()) {
                protocol::error(request.id, -32029, "rate limited")
            } else {
                let snapshot = {
                    let current = config.snapshot.lock().unwrap();
                    match request.method.as_str() {
                        "now_playing.get" => Snapshot {
                            track: current.track.clone(),
                            queue: Vec::new(),
                        },
                        "queue.get" => Snapshot {
                            track: None,
                            queue: current.queue.clone(),
                        },
                        _ => Snapshot::default(),
                    }
                };
                let (reply, timed_out) = protocol::dispatch(
                    request,
                    &config.extension.manifest.capabilities,
                    &snapshot,
                    &*config.backend,
                )
                .await;
                timeouts = if timed_out { timeouts + 1 } else { 0 };
                if timeouts >= 3 {
                    return Err("request_timeout");
                }
                reply
            };
            responses.send(response).await.map_err(|_| "io")?;
        }
    };
    tokio::select! {
        _ = stop.changed() => {
            let _ = responses.try_send(json!({"jsonrpc":"2.0","method":"shutdown","params":{}}));
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
            Ok(())
        },
        result = read => result,
        _ = child.wait() => Err("exit"),
        result = failure => result.unwrap_or(Err("io")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Capability;

    fn queued(generation: u64, capability: Capability) -> QueuedEvent {
        QueuedEvent {
            generation,
            event: protocol::Event {
                capability,
                method: "test",
                params: json!(generation),
            },
        }
    }

    #[tokio::test]
    async fn worker_queue_rejects_obsolete_events_and_obsolete_workers() {
        let (ready, mut session) = watch::channel(Session {
            generation: 1,
            ready: true,
        });
        let queue = Events::default();
        for cap in [
            Capability::Track,
            Capability::Playback,
            Capability::Position,
        ] {
            queue.push(queued(1, cap));
        }
        ready.send_replace(Session {
            generation: 2,
            ready: false,
        });
        ready.send_replace(Session {
            generation: 3,
            ready: true,
        });
        let mut wire = Vec::new();
        for _ in 0..3 {
            write_event(&mut wire, queue.pop().await, &mut session, 3)
                .await
                .unwrap();
        }
        assert!(wire.is_empty(), "old events must not reach a new worker");
        write_event(&mut wire, queued(1, Capability::Track), &mut session, 1)
            .await
            .unwrap();
        assert!(
            wire.is_empty(),
            "old worker must discard its retained events"
        );
        write_event(&mut wire, queued(3, Capability::Track), &mut session, 1)
            .await
            .unwrap();
        assert!(
            wire.is_empty(),
            "old worker must not consume the new session's events"
        );
        ready.send_replace(Session {
            generation: 4,
            ready: false,
        });
        write_event(&mut wire, queued(4, Capability::Track), &mut session, 4)
            .await
            .unwrap();
        assert!(wire.is_empty(), "suspended session must not deliver events");
        ready.send_replace(Session {
            generation: 5,
            ready: true,
        });
        write_event(&mut wire, queued(5, Capability::Track), &mut session, 5)
            .await
            .unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&wire).unwrap()["params"], 5);
    }

    #[tokio::test(start_paused = true)]
    async fn session_change_cancels_a_blocked_event_write() {
        use tokio::io::AsyncReadExt;
        let (ready, mut session) = watch::channel(Session {
            generation: 1,
            ready: true,
        });
        let (mut input, mut output) = tokio::io::duplex(1);
        let writer = tokio::spawn(async move {
            write_event(&mut input, queued(1, Capability::Track), &mut session, 1).await
        });
        output.read_u8().await.unwrap();
        ready.send_replace(Session {
            generation: 2,
            ready: false,
        });
        tokio::time::timeout(Duration::from_millis(100), writer)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
