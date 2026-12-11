//! Request/response correlation over the bridge's stdio.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc, oneshot};

use super::protocol::{ErrorKind, Incoming, Request, WireError};
use crate::session::{Cookie, CookieJar};

#[derive(Debug, Clone, thiserror::Error)]
pub enum BridgeError {
    #[error("{kind:?}: {message}")]
    Remote {
        kind: ErrorKind,
        message: String,
        retryable: bool,
    },
    #[error("bridge request timed out")]
    Timeout,
    #[error("bridge is not running")]
    Down,
    #[error("bridge protocol error: {0}")]
    Protocol(String),
}

impl BridgeError {
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Remote { retryable, .. } => *retryable,
            Self::Timeout | Self::Down => true,
            Self::Protocol(_) => false,
        }
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Remote { kind, .. } => *kind,
            Self::Timeout => ErrorKind::Timeout,
            Self::Down => ErrorKind::BridgeDown,
            Self::Protocol(_) => ErrorKind::Internal,
        }
    }
}

#[derive(Debug, Clone)]
pub enum BridgeEvent {
    CookiesUpdated(CookieJar),
    Log { level: String, message: String },
    Other { event: String },
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, BridgeError>>>>>;

fn close(pending: &Pending, closed: &AtomicBool) {
    // Store before draining so a racing registration observes closure or is drained.
    closed.store(true, Ordering::SeqCst);
    for (_, tx) in pending.lock().unwrap().drain() {
        let _ = tx.send(Err(BridgeError::Down));
    }
}

struct PendingCall<'a> {
    pending: &'a Pending,
    id: u64,
}

impl Drop for PendingCall<'_> {
    fn drop(&mut self) {
        self.pending.lock().unwrap().remove(&self.id);
    }
}

#[derive(Clone)]
pub struct BridgeClient {
    next_id: Arc<AtomicU64>,
    index_gate: Arc<tokio::sync::Mutex<bool>>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    out: mpsc::UnboundedSender<String>,
}

impl BridgeClient {
    pub fn connect<R, W>(
        reader: R,
        writer: W,
        events: broadcast::Sender<BridgeEvent>,
    ) -> (Self, tokio::task::JoinHandle<()>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_with_cookie_updates(reader, writer, events, |_, _| true)
    }

    pub(super) fn connect_with_cookie_updates<R, W>(
        reader: R,
        mut writer: W,
        events: broadcast::Sender<BridgeEvent>,
        update_cookies: impl Fn(CookieJar, Option<u64>) -> bool + Send + 'static,
    ) -> (Self, tokio::task::JoinHandle<()>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let pending: Pending = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (out, mut out_rx) = mpsc::unbounded_channel::<String>();

        let writer_pending = pending.clone();
        let writer_closed = closed.clone();
        tokio::spawn(async move {
            while let Some(line) = out_rx.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err()
                {
                    close(&writer_pending, &writer_closed);
                    break;
                }
            }
        });

        let reader_pending = pending.clone();
        let reader_closed = closed.clone();
        let done = tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                handle_line(&line, &reader_pending, &events, &update_cookies);
            }
            close(&reader_pending, &reader_closed);
        });

        (
            Self {
                next_id: Arc::new(AtomicU64::new(1)),
                index_gate: Arc::default(),
                pending,
                closed,
                out,
            },
            done,
        )
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<T, BridgeError> {
        let value = self.call_value(method, params, timeout, None).await?;
        // Serde errors can quote response values, including credentials or stream URLs.
        serde_json::from_value(value)
            .map_err(|_| BridgeError::Protocol("unexpected response type".into()))
    }

    /// Serializes index operations across callers; an unconfirmed drain poisons this process.
    pub(super) async fn index_call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, BridgeError> {
        let mut blocked = self.index_gate.lock().await;
        if *blocked {
            return Err(BridgeError::Down);
        }
        *blocked = true; // Cancellation of this future must also fail closed.
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let result = self.call_value(method, params, timeout, Some(id)).await;
        if matches!(result, Err(BridgeError::Timeout)) {
            let ack = self
                .call_value(
                    "cancel",
                    serde_json::json!({ "id": id }),
                    Duration::from_secs(5),
                    None,
                )
                .await;
            if ack.as_ref().is_ok_and(|v| v["completed"] == true) {
                *blocked = false;
            }
        } else {
            *blocked = false;
        }
        result
    }

    async fn call_value(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        id: Option<u64>,
    ) -> Result<Value, BridgeError> {
        let id = id.unwrap_or_else(|| self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let _guard = PendingCall {
            pending: &self.pending,
            id,
        };
        if self.closed.load(Ordering::SeqCst) {
            return Err(BridgeError::Down);
        }
        let mut line = serde_json::to_string(&Request {
            id,
            method,
            params: &params,
        })
        .map_err(|e| BridgeError::Protocol(e.to_string()))?;
        line.push('\n');
        if self.out.send(line).is_err() {
            close(&self.pending, &self.closed);
            return Err(BridgeError::Down);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(BridgeError::Down),
            Err(_) => Err(BridgeError::Timeout),
        }
    }
}

fn handle_line(
    line: &str,
    pending: &Pending,
    events: &broadcast::Sender<BridgeEvent>,
    update_cookies: &impl Fn(CookieJar, Option<u64>) -> bool,
) {
    match serde_json::from_str::<Incoming>(line) {
        Ok(Incoming::Response {
            id,
            ok,
            result,
            error,
        }) => {
            let Some(tx) = pending.lock().unwrap().remove(&id) else {
                return;
            };
            let reply = if ok {
                Ok(result)
            } else {
                let e = error.unwrap_or(WireError {
                    kind: ErrorKind::Internal,
                    message: "error without details".into(),
                    retryable: false,
                });
                Err(BridgeError::Remote {
                    kind: e.kind,
                    message: e.message,
                    retryable: e.retryable,
                })
            };
            let _ = tx.send(reply);
        }
        Ok(Incoming::Event { event, data }) => {
            let generation = data["session_generation"].as_u64();
            let event = parse_event(event, data);
            if let BridgeEvent::CookiesUpdated(jar) = &event {
                // Persist rotations before lossy fan-out or any later response wakes a caller.
                if !update_cookies(jar.clone(), generation) {
                    return;
                }
            }
            let _ = events.send(event);
        }
        // Never log the line itself: it may contain cookies or stream URLs.
        Err(_) => tracing::warn!("ignoring malformed bridge line"),
    }
}

#[derive(serde::Deserialize)]
struct CookiesPayload {
    cookies: Vec<Cookie>,
}

fn parse_event(event: String, data: Value) -> BridgeEvent {
    match event.as_str() {
        "cookies.updated" => match serde_json::from_value::<CookiesPayload>(data) {
            Ok(p) => BridgeEvent::CookiesUpdated(CookieJar::new(p.cookies)),
            Err(_) => BridgeEvent::Other { event },
        },
        "log" => BridgeEvent::Log {
            level: data["level"].as_str().unwrap_or("info").to_owned(),
            message: data["message"].as_str().unwrap_or_default().to_owned(),
        },
        _ => BridgeEvent::Other { event },
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

    struct FakeBridge {
        requests: tokio::io::Lines<BufReader<tokio::io::ReadHalf<DuplexStream>>>,
        out: tokio::io::WriteHalf<DuplexStream>,
    }

    impl FakeBridge {
        async fn next_request(&mut self) -> serde_json::Value {
            serde_json::from_str(&self.requests.next_line().await.unwrap().unwrap()).unwrap()
        }
        async fn send(&mut self, v: serde_json::Value) {
            self.out
                .write_all(format!("{v}\n").as_bytes())
                .await
                .unwrap();
        }
    }

    fn setup() -> (
        BridgeClient,
        FakeBridge,
        broadcast::Receiver<BridgeEvent>,
        tokio::task::JoinHandle<()>,
    ) {
        let (client_io, bridge_io) = tokio::io::duplex(1 << 16);
        let (cr, cw) = tokio::io::split(client_io);
        let (br, bw) = tokio::io::split(bridge_io);
        let (events, rx) = broadcast::channel(16);
        let (client, done) = BridgeClient::connect(cr, cw, events);
        (
            client,
            FakeBridge {
                requests: BufReader::new(br).lines(),
                out: bw,
            },
            rx,
            done,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn index_timeout_holds_gate_until_ack_and_missing_ack_blocks_next_refresh() {
        for acknowledge in [true, false] {
            let (client, mut bridge, _events, _done) = setup();
            let first = tokio::spawn({
                let c = client.clone();
                async move { c.index_call("library", json!({}), T).await }
            });
            let request = bridge.next_request().await;
            tokio::time::advance(T).await;
            let cancel = bridge.next_request().await;
            assert_eq!(cancel["method"], "cancel");
            assert_eq!(cancel["params"]["id"], request["id"]);
            let next = tokio::spawn({
                let c = client.clone();
                async move { c.index_call("playlist", json!({}), T).await }
            });
            tokio::task::yield_now().await;
            assert!(!first.is_finished() && !next.is_finished());
            if acknowledge {
                bridge
                    .send(json!({"id":cancel["id"],"ok":true,"result":{"completed":true}}))
                    .await;
                let next_request = bridge.next_request().await;
                assert_eq!(next_request["method"], "playlist");
                bridge
                    .send(json!({"id":next_request["id"],"ok":true,"result":null}))
                    .await;
                assert!(next.await.unwrap().is_ok());
            } else {
                tokio::time::advance(Duration::from_secs(5)).await;
                assert!(matches!(next.await.unwrap(), Err(BridgeError::Down)));
                assert!(matches!(
                    client.index_call("more", json!({}), T).await,
                    Err(BridgeError::Down)
                ));
            }
            assert!(matches!(first.await.unwrap(), Err(BridgeError::Timeout)));
        }
    }

    const T: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn mismatched_response_type_does_not_expose_payload() {
        let (client, mut bridge, _rx, _done) = setup();
        let call = tokio::spawn(async move { client.call::<u64>("hello", json!({}), T).await });
        let req = bridge.next_request().await;
        bridge
            .send(json!({"id": req["id"], "ok": true, "result": "fake-sensitive-value"}))
            .await;
        let error = call.await.unwrap().unwrap_err();
        assert!(matches!(error, BridgeError::Protocol(_)));
        assert!(!error.to_string().contains("fake-sensitive-value"));
        assert!(!format!("{error:?}").contains("fake-sensitive-value"));
        assert_eq!(error.kind(), ErrorKind::Internal);
        assert!(!error.is_retryable());
    }

    #[test]
    fn event_fallbacks_and_local_error_classification() {
        assert!(
            matches!(parse_event("cookies.updated".into(), json!({"cookies": [{}]})), BridgeEvent::Other { event } if event == "cookies.updated")
        );
        assert!(
            matches!(parse_event("future".into(), Value::Null), BridgeEvent::Other { event } if event == "future")
        );
        assert!(
            matches!(parse_event("log".into(), json!({"level": "warn", "message": "safe"})), BridgeEvent::Log { level, message } if level == "warn" && message == "safe")
        );
        assert!(
            matches!(parse_event("log".into(), Value::Null), BridgeEvent::Log { level, message } if level == "info" && message.is_empty())
        );
        for (error, kind) in [
            (BridgeError::Timeout, ErrorKind::Timeout),
            (BridgeError::Down, ErrorKind::BridgeDown),
        ] {
            assert_eq!(error.kind(), kind);
            assert!(error.is_retryable());
        }
    }

    #[tokio::test]
    async fn aborted_index_waiter_keeps_process_blocked() {
        let (client, mut bridge, _rx, _done) = setup();
        let call = tokio::spawn({
            let c = client.clone();
            async move { c.index_call("library", json!({}), T).await }
        });
        bridge.next_request().await;
        call.abort();
        assert!(call.await.unwrap_err().is_cancelled());
        assert!(matches!(
            client.index_call("playlist", json!({}), T).await,
            Err(BridgeError::Down)
        ));
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancelled_call_removes_pending_entry() {
        let (client, mut bridge, _rx, _done) = setup();
        let call = tokio::spawn({
            let c = client.clone();
            async move { c.call::<()>("hello", json!({}), T).await }
        });
        let _ = bridge.next_request().await;
        assert_eq!(client.pending.lock().unwrap().len(), 1);
        call.abort();
        assert!(call.await.unwrap_err().is_cancelled());
        assert!(client.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn writer_failure_closes_and_fails_all_pending_calls() {
        for fail_flush in [false, true] {
            let (reader, _keep_reader_open) = tokio::io::duplex(64);
            let (events, _rx) = broadcast::channel(16);
            let (client, done) =
                BridgeClient::connect(reader, FailingWriter { fail_flush }, events);
            let (a, b) = tokio::time::timeout(Duration::from_secs(1), async {
                tokio::join!(
                    client.call::<()>("hello", json!({}), T),
                    client.call::<()>("hello", json!({}), T)
                )
            })
            .await
            .expect("writer failure must fail pending calls promptly");
            assert!(matches!(a, Err(BridgeError::Down)));
            assert!(matches!(b, Err(BridgeError::Down)));
            assert!(client.closed.load(Ordering::SeqCst));
            assert!(client.pending.lock().unwrap().is_empty());
            assert!(matches!(
                client.call::<()>("hello", json!({}), T).await,
                Err(BridgeError::Down)
            ));
            assert!(
                !done.is_finished(),
                "reader handle must wait for output EOF"
            );
            drop(_keep_reader_open);
            done.await.unwrap();
        }
    }

    struct FailingWriter {
        fail_flush: bool,
    }

    impl AsyncWrite for FailingWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            bytes: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(if self.fail_flush {
                Ok(bytes.len())
            } else {
                Err(std::io::ErrorKind::BrokenPipe.into())
            })
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn responses_are_matched_by_id_even_out_of_order() {
        let (client, mut bridge, _rx, _done) = setup();
        let a = tokio::spawn({
            let c = client.clone();
            async move { c.call::<String>("a", json!({}), T).await }
        });
        let first = bridge.next_request().await;
        let b = tokio::spawn({
            let c = client.clone();
            async move { c.call::<String>("b", json!({}), T).await }
        });
        let second = bridge.next_request().await;
        bridge
            .send(json!({"id": second["id"], "ok": true, "result": "B"}))
            .await;
        bridge
            .send(json!({"id": first["id"], "ok": true, "result": "A"}))
            .await;
        assert_eq!(a.await.unwrap().unwrap(), "A");
        assert_eq!(b.await.unwrap().unwrap(), "B");
    }

    #[tokio::test]
    async fn remote_errors_keep_kind_and_retryable() {
        let (client, mut bridge, _rx, _done) = setup();
        let call = tokio::spawn(async move { client.call::<()>("x", json!({}), T).await });
        let req = bridge.next_request().await;
        bridge
            .send(json!({"id": req["id"], "ok": false, "error": {"kind": "auth_expired", "message": "m", "retryable": false}}))
            .await;
        let err = call.await.unwrap().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AuthExpired);
        assert!(!err.is_retryable());
    }

    #[tokio::test]
    async fn unknown_error_kind_does_not_break_parsing() {
        let (client, mut bridge, _rx, _done) = setup();
        let call = tokio::spawn(async move { client.call::<()>("x", json!({}), T).await });
        let req = bridge.next_request().await;
        bridge.send(json!({"id": req["id"], "ok": false, "error": {"kind": "from_the_future", "message": "m"}})).await;
        assert_eq!(call.await.unwrap().unwrap_err().kind(), ErrorKind::Other);
    }

    #[tokio::test]
    async fn timeout_returns_timeout_and_late_reply_is_ignored() {
        let (client, mut bridge, _rx, _done) = setup();
        let err = client
            .call::<()>("slow", json!({}), Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(matches!(err, BridgeError::Timeout));
        let req = bridge.next_request().await;
        bridge
            .send(json!({"id": req["id"], "ok": true, "result": null}))
            .await;
        let echo = tokio::spawn({
            let c = client.clone();
            async move { c.call::<i32>("echo", json!({}), T).await }
        });
        let req2 = bridge.next_request().await;
        bridge
            .send(json!({"id": req2["id"], "ok": true, "result": 5}))
            .await;
        assert_eq!(echo.await.unwrap().unwrap(), 5);
    }

    #[tokio::test]
    async fn eof_fails_in_flight_calls_fast() {
        let (client, mut bridge, _rx, done) = setup();
        let started = std::time::Instant::now();
        let call = tokio::spawn({
            let c = client.clone();
            async move { c.call::<()>("x", json!({}), Duration::from_secs(10)).await }
        });
        let _ = bridge.next_request().await;
        drop(bridge);
        assert!(matches!(
            call.await.unwrap().unwrap_err(),
            BridgeError::Down
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        done.await.unwrap();
    }

    #[tokio::test]
    async fn call_after_close_fails_immediately() {
        let (client, bridge, _rx, done) = setup();
        drop(bridge);
        done.await.unwrap();
        let started = std::time::Instant::now();
        assert!(matches!(
            client
                .call::<()>("x", json!({}), Duration::from_secs(10))
                .await,
            Err(BridgeError::Down)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    async fn large_response_line_is_read_whole() {
        let (client, mut bridge, _rx, _done) = setup();
        let call = tokio::spawn(async move { client.call::<String>("big", json!({}), T).await });
        let req = bridge.next_request().await;
        let big = "x".repeat(1_500_000);
        bridge
            .send(json!({"id": req["id"], "ok": true, "result": big}))
            .await;
        assert_eq!(call.await.unwrap().unwrap().len(), 1_500_000);
    }

    #[tokio::test]
    async fn events_are_broadcast_and_malformed_lines_skipped() {
        let (client, mut bridge, mut rx, _done) = setup();
        bridge.out.write_all(b"{garbage\n").await.unwrap();
        bridge
            .send(json!({"event": "cookies.updated", "data": {"cookies": [
                {"name": "SAPISID", "value": "fake-sapisid", "domain": ".youtube.com", "include_subdomains": true, "path": "/", "expires": null, "secure": true, "http_only": false}
            ]}}))
            .await;
        match rx.recv().await.unwrap() {
            BridgeEvent::CookiesUpdated(jar) => {
                assert!(jar.is_signed_in(0));
                assert_eq!(jar.cookies().len(), 1);
                assert!(jar.cookies()[0].include_subdomains);
                assert_eq!(jar.cookies()[0].value, "fake-sapisid");
            }
            other => panic!("unexpected {other:?}"),
        }
        let call = tokio::spawn(async move { client.call::<i32>("ok", json!({}), T).await });
        let req = bridge.next_request().await;
        bridge
            .send(json!({"id": req["id"], "ok": true, "result": 1}))
            .await;
        assert_eq!(call.await.unwrap().unwrap(), 1);
    }
}
