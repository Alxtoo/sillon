//! Keeps one bridge process alive: spawn, handshake, resend session, restart with backoff.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use super::{
    BridgeClient, BridgeError, BridgeEvent, DEFAULT_TIMEOUT, PROTOCOL_VERSION, SESSION_TIMEOUT,
    STREAM_TIMEOUT,
};
use crate::models::{HistoryReport, ResolvedStream, UpNext};
use crate::session::CookieJar;

// Session setup plus PO-token generation peaks above 128 MiB; leave headroom to avoid OOM restarts.
const NODE_HEAP_LIMIT: &str = "--max-old-space-size=512";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct BridgeConfig {
    pub node: PathBuf,
    pub script: PathBuf,
    pub script_args: Vec<String>,
    /// A process that lived this long resets the backoff.
    pub healthy_after: Duration,
    pub session_timeout: Duration,
}

impl BridgeConfig {
    pub fn new(node: PathBuf, script: PathBuf) -> Self {
        Self {
            node,
            script,
            script_args: Vec::new(),
            healthy_after: Duration::from_secs(60),
            session_timeout: SESSION_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeStatus {
    Starting,
    Ready,
    Restarting {
        attempt: u32,
    },
    /// Unrecoverable (e.g. protocol mismatch); the supervisor has stopped.
    Failed(String),
}

#[derive(Debug, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub youtubei: String,
}

pub struct Backoff {
    attempt: u32,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

impl Backoff {
    const BASE: Duration = Duration::from_millis(500);
    const MAX: Duration = Duration::from_secs(30);

    pub fn new() -> Self {
        Self { attempt: 0 }
    }

    pub fn next_delay(&mut self) -> Duration {
        let delay = Self::BASE
            .saturating_mul(1 << self.attempt.min(6))
            .min(Self::MAX);
        self.attempt = self.attempt.saturating_add(1);
        delay
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

struct Inner {
    client: watch::Sender<Option<BridgeClient>>,
    status: watch::Sender<BridgeStatus>,
    events: broadcast::Sender<BridgeEvent>,
    session: Mutex<SessionState>,
    session_gate: Arc<tokio::sync::Mutex<()>>,
    session_timeout: Duration,
}

#[derive(Default)]
struct SessionState {
    generation: u64,
    /// What the bridge should hold: `Some(jar)` signed in, `None` signed out.
    current: Option<(u64, Option<CookieJar>)>,
    pending: Option<PendingSession>,
}

struct PendingSession {
    generation: u64,
    previous: Option<(u64, Option<CookieJar>)>,
    kind: SessionKind,
    ack: Option<oneshot::Sender<Result<(), BridgeError>>>,
    // The supervisor owns serialization even if the caller cancels its wait.
    _guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

enum SessionKind {
    Replace,
    Clear,
}

#[derive(Clone)]
pub struct BridgeHandle {
    inner: Arc<Inner>,
    commands: mpsc::UnboundedSender<()>,
    _lifetime: watch::Sender<()>,
}

enum Exit {
    Restart,
    Fatal(String),
    Stop,
}

impl BridgeHandle {
    pub fn start(config: BridgeConfig) -> Self {
        let (events, _) = broadcast::channel(64);
        let inner = Arc::new(Inner {
            client: watch::channel(None).0,
            status: watch::channel(BridgeStatus::Starting).0,
            events,
            session: Mutex::new(SessionState::default()),
            session_gate: Arc::new(tokio::sync::Mutex::new(())),
            session_timeout: config.session_timeout,
        });
        let (commands, mut requests) = mpsc::unbounded_channel();
        let state = inner.clone();
        let (lifetime, mut stop) = watch::channel(());
        tokio::spawn(async move {
            tokio::select! {
                _ = supervise(state.clone(), config, &mut requests) => {},
                _ = stop.changed() => {},
            }
            state.client.send_replace(None);
        });
        Self {
            inner,
            commands,
            _lifetime: lifetime,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BridgeEvent> {
        self.inner.events.subscribe()
    }

    pub fn status(&self) -> watch::Receiver<BridgeStatus> {
        self.inner.status.subscribe()
    }

    pub fn current_session(&self) -> Option<CookieJar> {
        self.inner
            .session
            .lock()
            .unwrap()
            .current
            .as_ref()
            .and_then(|(_, jar)| jar.clone())
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<T, BridgeError> {
        if method == "session.set" {
            return Err(BridgeError::Protocol(
                "use set_session for session.set".into(),
            ));
        }
        if method == "session.clear" {
            return Err(BridgeError::Protocol(
                "use clear_session for session.clear".into(),
            ));
        }
        tokio::time::timeout(timeout, async {
            self.ready_client()
                .await?
                .call(method, params, timeout)
                .await
        })
        .await
        .map_err(|_| BridgeError::Timeout)?
    }

    /// Index-only calls retain their sequencing boundary through cancellation acknowledgement.
    pub async fn index_call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, BridgeError> {
        if !matches!(method, "library" | "playlist" | "more") {
            return Err(BridgeError::Protocol("invalid index method".into()));
        }
        let client = tokio::time::timeout(DEFAULT_TIMEOUT, self.ready_client())
            .await
            .map_err(|_| BridgeError::Timeout)??;
        let value = client.index_call(method, params, DEFAULT_TIMEOUT).await?;
        serde_json::from_value(value)
            .map_err(|_| BridgeError::Protocol("unexpected response type".into()))
    }

    /// Stores the jar (resent after every restart) and sends it to the running bridge.
    /// If the caller times out or stops waiting, the previous session is restored.
    pub async fn set_session(&self, jar: CookieJar) -> Result<(), BridgeError> {
        self.apply(Some(jar)).await
    }

    /// Sets signed-out as desired state immediately, superseding pending replacements.
    pub async fn clear_session(&self) -> Result<(), BridgeError> {
        self.apply(None).await
    }

    async fn apply(&self, jar: Option<CookieJar>) -> Result<(), BridgeError> {
        let timeout = self.inner.session_timeout;
        let replacing = jar.is_some();
        let guard = if replacing {
            Some(
                tokio::time::timeout(timeout, self.inner.session_gate.clone().lock_owned())
                    .await
                    .map_err(|_| BridgeError::Timeout)?,
            )
        } else {
            None
        };
        let (ack, reply) = oneshot::channel();
        let generation = {
            let mut session = self.inner.session.lock().unwrap();
            let guard = if replacing {
                guard
            } else if let Some(pending) = session.pending.take() {
                if let Some(ack) = pending.ack {
                    let _ = ack.send(Err(BridgeError::Down));
                }
                pending._guard
            } else {
                self.inner.session_gate.clone().try_lock_owned().ok()
            };
            session.generation += 1;
            let generation = session.generation;
            let previous = session.current.replace((generation, jar));
            session.pending = Some(PendingSession {
                generation,
                previous,
                kind: if replacing {
                    SessionKind::Replace
                } else {
                    SessionKind::Clear
                },
                ack: Some(ack),
                _guard: guard,
            });
            generation
        };
        let mut waiter = Abandon {
            inner: &self.inner,
            commands: &self.commands,
            generation,
            armed: replacing,
        };
        if self.commands.send(()).is_err() {
            waiter.armed = false;
            finish_session(&self.inner, Some(generation), Err(BridgeError::Down));
            return Err(BridgeError::Down);
        }
        let result = tokio::time::timeout(timeout, async {
            let mut status = self.status();
            tokio::select! {
                result = reply => Some(result.unwrap_or(Err(BridgeError::Down))),
                _ = status.wait_for(|s| matches!(s, BridgeStatus::Failed(_))) => None,
            }
        })
        .await;
        match result {
            Ok(Some(result)) => {
                waiter.armed = false;
                result
            }
            Ok(None) => Err(BridgeError::Down),
            Err(_) => Err(BridgeError::Timeout),
        }
    }

    /// Up next / radio for a track (the seed is usually the first entry).
    pub async fn up_next(&self, video_id: &str) -> Result<UpNext, BridgeError> {
        self.call("next", json!({ "video_id": video_id }), DEFAULT_TIMEOUT)
            .await
    }

    pub async fn report_history(
        &self,
        video_id: &str,
        report: &HistoryReport,
    ) -> Result<(), BridgeError> {
        self.call::<Value>("history.report", report.params(video_id), DEFAULT_TIMEOUT)
            .await
            .map(|_| ())
    }

    pub async fn resolve_stream(&self, video_id: &str) -> Result<ResolvedStream, BridgeError> {
        self.call(
            "stream.resolve",
            json!({ "video_id": video_id }),
            STREAM_TIMEOUT,
        )
        .await
    }

    pub async fn refresh_session(&self) -> Result<(), BridgeError> {
        self.call::<Value>("session.refresh", json!({}), self.inner.session_timeout)
            .await
            .map(|_| ())
    }

    async fn ready_client(&self) -> Result<BridgeClient, BridgeError> {
        let mut rx = self.inner.client.subscribe();
        let mut status = self.status();
        loop {
            match *status.borrow() {
                BridgeStatus::Failed(_) => return Err(BridgeError::Down),
                // A first restart is quick (0.5 s); a crash loop is not worth waiting for.
                BridgeStatus::Restarting { attempt } if attempt >= 2 => {
                    return Err(BridgeError::Down);
                }
                _ => {}
            }
            if let Some(client) = rx.borrow().clone() {
                return Ok(client);
            }
            tokio::select! {
                r = rx.changed() => r.map_err(|_| BridgeError::Down)?,
                r = status.changed() => r.map_err(|_| BridgeError::Down)?,
            }
        }
    }
}

/// Restore a retained bridge session exactly, or resend it under a fresh generation.
fn rollback_session(session: &mut SessionState, mut pending: PendingSession, retained: bool) {
    if retained {
        session.current = pending.previous;
    } else {
        session.generation += 1;
        pending.generation = session.generation;
        session.current = Some((
            pending.generation,
            pending.previous.take().and_then(|(_, jar)| jar),
        ));
        pending.ack = None;
        session.pending = Some(pending);
    }
}

struct Abandon<'a> {
    inner: &'a Inner,
    commands: &'a mpsc::UnboundedSender<()>,
    generation: u64,
    armed: bool,
}

impl Drop for Abandon<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut session = self.inner.session.lock().unwrap();
        let Some(pending) = session.pending.take_if(|p| p.generation == self.generation) else {
            return;
        };
        rollback_session(&mut session, pending, false);
        drop(session);
        let _ = self.commands.send(());
    }
}

fn finish_session(inner: &Inner, generation: Option<u64>, result: Result<(), BridgeError>) {
    let mut session = inner.session.lock().unwrap();
    if generation.is_some_and(|generation| {
        session
            .pending
            .as_ref()
            .is_none_or(|p| p.generation != generation)
    }) {
        return;
    }
    if let Some(mut pending) = session.pending.take() {
        let ack = pending.ack.take();
        if let Err(error) = &result {
            if matches!(pending.kind, SessionKind::Replace) && ack.is_some() {
                rollback_session(
                    &mut session,
                    pending,
                    matches!(error, BridgeError::Remote { .. }),
                );
            } else {
                // A clear or internal rollback remains desired until the bridge confirms it.
                session.pending = Some(pending);
            }
        }
        if let Some(ack) = ack {
            let _ = ack.send(result);
        }
    }
}

async fn send_session(inner: &Inner, client: &BridgeClient) -> Result<(), BridgeError> {
    let Some((generation, jar)) = inner.session.lock().unwrap().current.clone() else {
        return Ok(());
    };
    let (method, params) = match jar {
        Some(jar) => (
            "session.set",
            json!({ "cookies": jar, "session_generation": generation }),
        ),
        None => ("session.clear", json!({ "session_generation": generation })),
    };
    let result = client
        .call::<Value>(method, params, inner.session_timeout)
        .await
        .and_then(|reply| {
            if reply["session_generation"].as_u64() == Some(generation) {
                Ok(())
            } else {
                Err(BridgeError::Protocol("session generation mismatch".into()))
            }
        });
    finish_session(inner, Some(generation), result.clone());
    result
}

async fn forward_events(inner: Arc<Inner>, mut rx: broadcast::Receiver<BridgeEvent>) {
    loop {
        let event = match rx.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        };
        if let BridgeEvent::Log { level, message } = &event {
            tracing::info!(target: "bridge", level = %crate::redact::redact(level), "{}", crate::redact::redact(message));
        }
        let _ = inner.events.send(event);
    }
}

async fn supervise(
    inner: Arc<Inner>,
    config: BridgeConfig,
    requests: &mut mpsc::UnboundedReceiver<()>,
) {
    let mut backoff = Backoff::new();
    loop {
        let started = Instant::now();
        let exit = run_once(&inner, &config, requests).await;
        match exit {
            Exit::Fatal(reason) => {
                tracing::error!("bridge stopped: {reason}");
                inner.client.send_replace(None);
                inner.status.send_replace(BridgeStatus::Failed(reason));
                return;
            }
            Exit::Stop => return,
            Exit::Restart => {}
        }
        inner.client.send_replace(None);
        if started.elapsed() >= config.healthy_after {
            backoff.reset();
        }
        let delay = backoff.next_delay();
        inner.status.send_replace(BridgeStatus::Restarting {
            attempt: backoff.attempt(),
        });
        tracing::warn!(?delay, "bridge exited; restarting");
        tokio::time::sleep(delay).await;
    }
}

async fn run_once(
    inner: &Arc<Inner>,
    config: &BridgeConfig,
    requests: &mut mpsc::UnboundedReceiver<()>,
) -> Exit {
    let mut cmd = tokio::process::Command::new(&config.node);
    cmd.arg(NODE_HEAP_LIMIT)
        .arg(&config.script)
        .args(&config.script_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("could not start bridge: {e}");
            finish_session(inner, None, Err(BridgeError::Down));
            return Exit::Restart;
        }
    };
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Exit::Restart;
    };
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::info!(target: "bridge", "{}", crate::redact::redact(&line));
        }
    });

    let (events, rx) = broadcast::channel(64);
    let relay = tokio::spawn(forward_events(inner.clone(), rx));
    let state = inner.clone();
    let (client, mut done) =
        BridgeClient::connect_with_cookie_updates(stdout, stdin, events, move |jar, generation| {
            let mut session = state.session.lock().unwrap();
            if let Some((current_generation, Some(current))) = &mut session.current
                && generation == Some(*current_generation)
            {
                *current = jar;
                return true;
            }
            if let Some(pending) = &mut session.pending
                && let Some((previous_generation, Some(previous))) = &mut pending.previous
                && generation == Some(*previous_generation)
            {
                *previous = jar;
            }
            false
        });
    match client
        .call::<Hello>("hello", json!({}), DEFAULT_TIMEOUT)
        .await
    {
        Ok(h) if h.protocol == PROTOCOL_VERSION => tracing::info!("bridge ready"),
        Ok(h) => {
            finish_session(inner, None, Err(BridgeError::Down));
            let _ = child.kill().await;
            return Exit::Fatal(format!(
                "bridge protocol {} != expected {PROTOCOL_VERSION}",
                h.protocol
            ));
        }
        Err(e) => {
            finish_session(inner, None, Err(e.clone()));
            tracing::warn!(
                "bridge handshake failed: {}",
                crate::redact::redact(&e.to_string())
            );
            let _ = child.kill().await;
            return Exit::Restart;
        }
    }
    if send_session(inner, &client).await.is_err() {
        let _ = child.kill().await;
        return Exit::Restart;
    }
    inner.client.send_replace(Some(client.clone()));
    inner.status.send_replace(BridgeStatus::Ready);

    let exit = loop {
        tokio::select! {
            _ = &mut done => break Exit::Restart,
            _ = child.wait() => break Exit::Restart,
            command = requests.recv() => {
                let Some(()) = command else { break Exit::Stop; };
                let pending = inner.session.lock().unwrap().pending.is_some();
                if pending && let Err(error) = send_session(inner, &client).await
                    && (!matches!(error, BridgeError::Remote { .. })
                        || inner.session.lock().unwrap().pending.is_some()) {
                    break Exit::Restart;
                }
            }
        }
    };
    inner.client.send_replace(None);
    let _ = child.kill().await;
    if !done.is_finished() {
        let _ = done.await;
    }
    let _ = relay.await;
    exit
}

#[cfg(test)]
mod capture_config_tests {
    use super::*;

    #[test]
    fn script_args_default_empty() {
        assert!(
            BridgeConfig::new("node".into(), "bridge.mjs".into())
                .script_args
                .is_empty()
        );
    }
}
