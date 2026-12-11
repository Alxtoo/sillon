//! Server side of Toolbelt's volume control pipe, protocol v1 (docs/local-apis.md §2).

use super::{publish, run_switch};
use crate::{
    ActionSink, IntegrationConfig, IntegrationStatus, LocalApiProblem, LocalApiStatus, MediaAction,
    hub::Snapshot,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions},
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{Duration, timeout},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
    core::{HSTRING, PWSTR},
};

const MAX_CLIENTS: usize = 4;
const LINE_LIMIT: u64 = 4096;
const READ_DEADLINE: Duration = Duration::from_secs(1);

pub fn pipe_name() -> String {
    format!(r"\\.\pipe\ytm-revamped-control-{}", std::process::id())
}

fn field(s: &mut IntegrationStatus) -> &mut LocalApiStatus {
    &mut s.control_pipe
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Get,
    Set {
        volume: Option<u8>,
        muted: Option<bool>,
    },
}

/// Every key is optional here so presence (including `null`) is checked below; the
/// derive rejects unknown and duplicate keys.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default, deserialize_with = "present")]
    v: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    op: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    volume: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    muted: Option<Value>,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

/// Strict request parsing; errors are fixed texts that never echo the request.
pub fn parse(line: &[u8]) -> Result<Request, &'static str> {
    // A derived struct would also accept a JSON array.
    if line.trim_ascii_start().first() != Some(&b'{') {
        return Err("bad request");
    }
    let raw: Raw = serde_json::from_slice(line).map_err(|_| "bad request")?;
    if raw.v.as_ref().and_then(Value::as_u64) != Some(1) {
        return Err("unsupported protocol version");
    }
    match raw.op.as_ref().and_then(Value::as_str) {
        Some("get") if raw.volume.is_none() && raw.muted.is_none() => Ok(Request::Get),
        Some("get") => Err("bad request"),
        Some("set") => {
            let volume = raw
                .volume
                .map(|v| match v {
                    Value::Number(n) => n
                        .as_i64()
                        .map(|i| i.clamp(0, 100) as u8)
                        .or_else(|| n.as_u64().map(|_| 100)),
                    _ => None,
                })
                .map(|v| v.ok_or("volume must be an integer"))
                .transpose()?;
            let muted = raw
                .muted
                .map(|m| m.as_bool().ok_or("muted must be true or false"))
                .transpose()?;
            if volume.is_none() && muted.is_none() {
                return Err("set needs volume or muted");
            }
            Ok(Request::Set { volume, muted })
        }
        _ => Err("unknown op"),
    }
}

/// Replies from the player's reported state; a `set` replies the requested values over it at
/// once, without waiting for the player. `open` gates every send (see `close`).
fn answer(
    line: &[u8],
    reported: (Option<f64>, bool),
    open: &Mutex<bool>,
    actions: &OnceLock<ActionSink>,
) -> String {
    let result = parse(line).and_then(|request| {
        let level = reported
            .0
            .filter(|v| v.is_finite())
            .map(|v| v.round().clamp(0.0, 100.0) as u8);
        let (volume, muted) = match request {
            Request::Get => (None, None),
            Request::Set { volume, muted } => (volume, muted),
        };
        let state = (
            volume.or(level).ok_or("volume not known yet")?,
            muted.unwrap_or(reported.1),
        );
        if request != Request::Get {
            // Held from the check to the last send, so nothing is sent once `close` took it.
            let open = open.lock().unwrap();
            let sink = actions
                .get()
                .filter(|_| *open)
                .ok_or("volume control unavailable")?;
            // Queued for the UI as one change, admitted or refused whole; a level never
            // unmutes by itself.
            if !sink(MediaAction::Volume {
                level: volume.map(f64::from),
                muted,
            }) {
                return Err("volume change not accepted");
            }
        }
        Ok(state)
    });
    let reply = match result {
        Ok((volume, muted)) => json!({"v": 1, "volume": volume, "muted": muted}),
        Err(error) => json!({"v": 1, "error": error}),
    };
    format!("{reply}\n")
}

/// `D:P(A;;GA;;;<current user SID>)`, as single_instance.rs builds for the activation pipe.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn current_user_only() -> io::Result<Descriptor> {
    // SAFETY: each output is a valid writable location; the token handle is owned and
    // closed on drop; the TOKEN_USER buffer is usize-aligned and outlives SID conversion.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let token = OwnedHandle::from_raw_handle(token.0);
        let token = HANDLE(token.as_raw_handle());
        let mut size = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
        let text = sid.to_string();
        let _ = LocalFree(Some(HLOCAL(sid.0.cast())));
        let sddl = HSTRING::from(format!("D:P(A;;GA;;;{})", text.map_err(io::Error::other)?));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        Ok(Descriptor(descriptor))
    }
}

fn create(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = current_user_only()?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: the attributes and their descriptor stay alive for the call.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .pipe_mode(PipeMode::Byte)
            // Clients being served plus the one listening instance.
            .max_instances(MAX_CLIENTS + 1)
            .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    }
}

async fn serve_client(
    mut pipe: NamedPipeServer,
    open: Arc<Mutex<bool>>,
    snapshots: watch::Receiver<Snapshot>,
    actions: Arc<OnceLock<ActionSink>>,
) {
    let mut line = Vec::new();
    let mut reader = BufReader::new(&mut pipe).take(LINE_LIMIT);
    let read = timeout(READ_DEADLINE, reader.read_until(b'\n', &mut line)).await;
    drop(reader);
    // Too long, too slow, or closed before a full line: close without a reply.
    if !matches!(read, Ok(Ok(_))) || line.pop() != Some(b'\n') {
        return;
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    let reported = {
        let s = snapshots.borrow();
        (s.volume, s.muted)
    };
    let reply = answer(&line, reported, &open, &actions);
    if !matches!(
        timeout(READ_DEADLINE, pipe.write_all(reply.as_bytes())).await,
        Ok(Ok(()))
    ) {
        return;
    }
    // Let the client read the reply and close first.
    let _ = timeout(READ_DEADLINE, pipe.read(&mut [0u8; 1])).await;
}

type Create = fn(&str, bool) -> io::Result<NamedPipeServer>;

struct Session {
    name: String,
    create: Create,
    open: Arc<Mutex<bool>>,
    snapshots: watch::Receiver<Snapshot>,
    actions: Arc<OnceLock<ActionSink>>,
    status: watch::Sender<IntegrationStatus>,
    clients: Arc<Clients>,
}

async fn serve(s: Session) {
    let mut server = match (s.create)(&s.name, true) {
        Ok(server) => server,
        Err(error) => {
            let in_use = error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32);
            tracing::warn!(code = ?error.raw_os_error(), "control pipe could not start");
            publish(
                &s.status,
                field,
                LocalApiStatus::Failed(if in_use {
                    LocalApiProblem::InUse
                } else {
                    LocalApiProblem::Unavailable
                }),
            );
            return;
        }
    };
    *s.open.lock().unwrap() = true;
    publish(&s.status, field, LocalApiStatus::Listening);
    tracing::info!("control pipe listening");
    let permits = Arc::new(Semaphore::new(MAX_CLIENTS));
    loop {
        while s.clients.lock().await.try_join_next().is_some() {}
        let permit = permits.clone().acquire_owned().await.expect("never closed");
        let connected = server.connect().await;
        // A new instance is listening before the connected client is served.
        let next = match (s.create)(&s.name, false) {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(code = ?error.raw_os_error(), "control pipe instance failed");
                // End the whole session before reporting: no client or instance outlives it.
                drop(server);
                close(&s.open, &s.clients).await;
                publish(
                    &s.status,
                    field,
                    LocalApiStatus::Failed(LocalApiProblem::Unavailable),
                );
                return;
            }
        };
        let client = std::mem::replace(&mut server, next);
        match connected {
            Ok(()) => {
                let (open, snapshots, actions) =
                    (s.open.clone(), s.snapshots.clone(), s.actions.clone());
                s.clients.lock().await.spawn(async move {
                    serve_client(client, open, snapshots, actions).await;
                    drop(permit);
                });
            }
            Err(error) => {
                tracing::debug!(code = ?error.raw_os_error(), "control pipe connect failed");
            }
        }
    }
}

const DRAIN: Duration = Duration::from_millis(500);

/// Served clients. Owned by the supervisor, outside the cancellable session future.
type Clients = tokio::sync::Mutex<JoinSet<()>>;

/// Stops sending actions, then aborts and awaits every client (bounded by `DRAIN`, well inside
/// the app's quit budget) so that no request acts and no pipe handle survives once it returns.
/// The clients stay in the shared set while they drain, so a close cancelled mid-drain (the
/// switch dropped the session) leaves them to the next close rather than detaching them.
async fn close(open: &Mutex<bool>, clients: &Clients) {
    // A request holds this lock from its check to its send, so none sends after this.
    *open.lock().unwrap() = false;
    let mut clients = clients.lock().await;
    clients.abort_all();
    let drained = timeout(DRAIN, async {
        while clients.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!(
            left = clients.len(),
            "control pipe clients did not stop in time"
        );
        // Dropping the set aborts whatever is left; nothing more is awaited.
        *clients = JoinSet::new();
    }
}

pub(crate) async fn supervise(
    config: watch::Receiver<IntegrationConfig>,
    stop: watch::Receiver<bool>,
    status: watch::Sender<IntegrationStatus>,
    snapshots: watch::Receiver<Snapshot>,
    actions: Arc<OnceLock<ActionSink>>,
    name: String,
) {
    supervise_with(config, stop, status, snapshots, actions, name, create).await;
}

async fn supervise_with(
    config: watch::Receiver<IntegrationConfig>,
    stop: watch::Receiver<bool>,
    status: watch::Sender<IntegrationStatus>,
    snapshots: watch::Receiver<Snapshot>,
    actions: Arc<OnceLock<ActionSink>>,
    name: String,
    create: Create,
) {
    let open = Arc::new(Mutex::new(false));
    let clients = Arc::new(Clients::default());
    let (open_ref, clients_ref, status_ref) = (&open, &clients, &status);
    run_switch(
        config,
        |c| c.control_pipe,
        stop,
        || {
            serve(Session {
                name: name.clone(),
                create,
                open: open.clone(),
                snapshots: snapshots.clone(),
                actions: actions.clone(),
                status: status.clone(),
                clients: clients.clone(),
            })
        },
        // Runs after the listening instance is dropped. The mute is real player state the app
        // shows, so nothing is restored.
        || async move {
            close(open_ref, clients_ref).await;
            publish(status_ref, field, LocalApiStatus::Off);
            tracing::info!("control pipe stopped");
        },
    )
    .await;
    close(&open, &clients).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::windows::named_pipe::ClientOptions;

    #[test]
    fn parser_table() {
        let set = |volume, muted| Ok(Request::Set { volume, muted });
        for (line, expected) in [
            (r#"{"v":1,"op":"get"}"#, Ok(Request::Get)),
            (r#" {"op":"get","v":1} "#, Ok(Request::Get)),
            (r#"{"v":1,"op":"set","volume":40}"#, set(Some(40), None)),
            (r#"{"v":1,"op":"set","muted":true}"#, set(None, Some(true))),
            (
                r#"{"v":1,"op":"set","volume":0,"muted":false}"#,
                set(Some(0), Some(false)),
            ),
            (r#"{"v":1,"op":"set","volume":150}"#, set(Some(100), None)),
            (r#"{"v":1,"op":"set","volume":-5}"#, set(Some(0), None)),
            (
                r#"{"v":1,"op":"set","volume":18446744073709551615}"#,
                set(Some(100), None),
            ),
            (
                r#"{"v":1,"op":"set","volume":40.5}"#,
                Err("volume must be an integer"),
            ),
            (
                r#"{"v":1,"op":"set","volume":40.0}"#,
                Err("volume must be an integer"),
            ),
            (
                r#"{"v":1,"op":"set","volume":1e2}"#,
                Err("volume must be an integer"),
            ),
            (
                r#"{"v":1,"op":"set","volume":"40"}"#,
                Err("volume must be an integer"),
            ),
            (
                r#"{"v":1,"op":"set","volume":null}"#,
                Err("volume must be an integer"),
            ),
            (
                r#"{"v":1,"op":"set","muted":1}"#,
                Err("muted must be true or false"),
            ),
            (r#"{"v":1,"op":"set"}"#, Err("set needs volume or muted")),
            (r#"{"v":1,"op":"get","volume":3}"#, Err("bad request")),
            (r#"{"v":1,"op":"get","extra":0}"#, Err("bad request")),
            (r#"{"v":1,"op":"get","op":"get"}"#, Err("bad request")),
            (r#"{"v":2,"op":"get"}"#, Err("unsupported protocol version")),
            (
                r#"{"v":1.0,"op":"get"}"#,
                Err("unsupported protocol version"),
            ),
            (
                r#"{"v":"1","op":"get"}"#,
                Err("unsupported protocol version"),
            ),
            (r#"{"op":"get"}"#, Err("unsupported protocol version")),
            (r#"{"v":1}"#, Err("unknown op")),
            (r#"{"v":1,"op":"mute"}"#, Err("unknown op")),
            (r#"{"v":1,"op":7}"#, Err("unknown op")),
            (r#"[1,"get"]"#, Err("bad request")),
            ("", Err("bad request")),
            ("not json", Err("bad request")),
            (r#"{"v":1,"op":"get"} {}"#, Err("bad request")),
        ] {
            assert_eq!(parse(line.as_bytes()), expected, "{line}");
        }
    }

    #[test]
    fn errors_are_short_and_never_echo_the_request() {
        let open = Mutex::new(true);
        let actions = OnceLock::new();
        let secret = "x".repeat(300);
        for line in [
            format!(r#"{{"v":1,"op":"{secret}"}}"#),
            format!(r#"{{"v":1,"op":"get","{secret}":1}}"#),
            r#"{"v":1,"op":"get"}"#.into(),
            r#"{"v":1,"op":"set","volume":3}"#.into(),
        ] {
            let reply = answer(line.as_bytes(), (None, false), &open, &actions);
            let value: Value = serde_json::from_str(&reply).unwrap();
            assert!(reply.ends_with('\n') && !reply.contains("xxx"));
            assert!(value["error"].as_str().unwrap().len() <= 200);
        }
    }

    fn recording() -> (Arc<Mutex<Vec<MediaAction>>>, Arc<OnceLock<ActionSink>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let actions = Arc::new(OnceLock::new());
        let record = sent.clone();
        let _ = actions.set(Arc::new(move |action| {
            record.lock().unwrap().push(action);
            true
        }) as ActionSink);
        (sent, actions)
    }

    #[test]
    fn replies_overlay_the_request_on_the_reported_state_and_send_each_field() {
        let (sent, actions) = recording();
        let open = Mutex::new(true);
        let reply = |line: &str, reported| -> Value {
            serde_json::from_str(&answer(line.as_bytes(), reported, &open, &actions)).unwrap()
        };
        let take = || std::mem::take(&mut *sent.lock().unwrap());
        assert_eq!(
            reply(r#"{"v":1,"op":"get"}"#, (Some(59.6), true)),
            json!({"v": 1, "volume": 60, "muted": true})
        );
        assert_eq!(
            reply(r#"{"v":1,"op":"get"}"#, (None, true)),
            json!({"v": 1, "error": "volume not known yet"})
        );
        // A level alone never unmutes.
        assert_eq!(
            reply(r#"{"v":1,"op":"set","volume":35}"#, (Some(60.0), true)),
            json!({"v": 1, "volume": 35, "muted": true})
        );
        assert_eq!(take(), [vol(Some(35.0), None)]);
        assert_eq!(
            reply(r#"{"v":1,"op":"set","muted":false}"#, (Some(60.0), true)),
            json!({"v": 1, "volume": 60, "muted": false})
        );
        assert_eq!(take(), [vol(None, Some(false))]);
        assert_eq!(
            reply(
                r#"{"v":1,"op":"set","volume":80,"muted":true}"#,
                (None, false)
            ),
            json!({"v": 1, "volume": 80, "muted": true})
        );
        // Both fields are one action: admitted or refused together.
        assert_eq!(take(), [vol(Some(80.0), Some(true))]);
        // Nothing is sent when the reply would be an error.
        assert_eq!(
            reply(r#"{"v":1,"op":"set","muted":true}"#, (None, false)),
            json!({"v": 1, "error": "volume not known yet"})
        );
        assert!(take().is_empty());
    }

    #[test]
    fn a_refused_or_gated_change_replies_a_fixed_error() {
        let refusing = OnceLock::new();
        let _ = refusing.set(Arc::new(|_| false) as ActionSink);
        let open = Mutex::new(true);
        for line in [
            &br#"{"v":1,"op":"set","muted":true}"#[..],
            br#"{"v":1,"op":"set","volume":20}"#,
            br#"{"v":1,"op":"set","volume":20,"muted":false}"#,
        ] {
            assert_eq!(
                serde_json::from_str::<Value>(&answer(line, (Some(60.0), false), &open, &refusing))
                    .unwrap(),
                json!({"v": 1, "error": "volume change not accepted"})
            );
        }
        // A closed gate sends nothing.
        let (sent, accepting) = recording();
        *open.lock().unwrap() = false;
        assert_eq!(
            serde_json::from_str::<Value>(&answer(
                br#"{"v":1,"op":"set","muted":true}"#,
                (Some(60.0), false),
                &open,
                &accepting
            ))
            .unwrap(),
            json!({"v": 1, "error": "volume control unavailable"})
        );
        assert!(sent.lock().unwrap().is_empty());
        // `get` needs neither the gate nor the app.
        assert_eq!(
            serde_json::from_str::<Value>(&answer(
                br#"{"v":1,"op":"get"}"#,
                (Some(60.0), false),
                &open,
                &OnceLock::new()
            ))
            .unwrap(),
            json!({"v": 1, "volume": 60, "muted": false})
        );
    }

    #[tokio::test]
    async fn close_stops_actions_and_drops_every_client_before_returning() {
        struct Guard(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let open = Mutex::new(true);
        let clients = Clients::default();
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let guard = Guard(dropped.clone());
        clients.lock().await.spawn(async move {
            let _guard = guard;
            std::future::pending::<()>().await
        });
        tokio::task::yield_now().await;
        close(&open, &clients).await;
        // The client (and the pipe handle it would own) is gone, not just asked to go.
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!*open.lock().unwrap());
        assert!(clients.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_client_stuck_outside_await_points_does_not_hold_close_past_the_drain() {
        let open = Mutex::new(true);
        let clients = Clients::default();
        // Blocks its worker thread: abort cannot reach it.
        clients
            .lock()
            .await
            .spawn_blocking(|| std::thread::sleep(Duration::from_secs(2)));
        let start = std::time::Instant::now();
        close(&open, &clients).await;
        assert!(start.elapsed() < Duration::from_millis(1500));
        assert!(!*open.lock().unwrap());
    }

    #[tokio::test]
    async fn off_during_the_failure_cleanup_drain_still_waits_for_its_clients() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let open = Mutex::new(true);
        let clients = Clients::default();
        let gone = Arc::new(AtomicBool::new(false));
        let flag = gone.clone();
        let (started, running) = std::sync::mpsc::channel();
        // Abort cannot reach a running blocked client, so draining waits until it ends.
        clients.lock().await.spawn_blocking(move || {
            started.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            flag.store(true, SeqCst);
        });
        running.recv().unwrap();
        // The session's failure cleanup is dropped mid-drain when the switch goes off ...
        assert!(
            timeout(Duration::from_millis(50), close(&open, &clients))
                .await
                .is_err()
        );
        // ... and the Off path's close (which then publishes Off) still waits for the client.
        close(&open, &clients).await;
        assert!(gone.load(SeqCst));
        assert!(clients.lock().await.is_empty());
    }

    fn vol(level: Option<f64>, muted: Option<bool>) -> MediaAction {
        MediaAction::Volume { level, muted }
    }

    fn snapshot(volume: Option<f64>, muted: bool) -> Snapshot {
        Snapshot {
            track: None,
            play: 0,
            status: crate::hub::Status::Stopped,
            position_s: 0.0,
            position_at: tokio::time::Instant::now(),
            duration_s: None,
            seeks: 0,
            positions: 0,
            volume,
            muted,
        }
    }

    fn test_name() -> String {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        format!(
            r"\\.\pipe\ytm-revamped-control-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    /// The parsed reply, or `Null` when the server closed without one.
    async fn request(name: &str, line: &[u8]) -> Value {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut client = loop {
            match ClientOptions::new().open(name) {
                Ok(client) => break client,
                Err(_) if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(error) => panic!("{error}"),
            }
        };
        let _ = client.write_all(line).await;
        let mut reply = Vec::new();
        let _ = timeout(
            Duration::from_secs(5),
            BufReader::new(&mut client).read_until(b'\n', &mut reply),
        )
        .await
        .unwrap();
        if reply.is_empty() {
            return Value::Null;
        }
        assert!(reply.ends_with(b"\n"));
        serde_json::from_slice(&reply).unwrap()
    }

    struct Harness {
        name: String,
        config: watch::Sender<IntegrationConfig>,
        status: watch::Receiver<IntegrationStatus>,
        snapshots: watch::Sender<Snapshot>,
        sent: Arc<Mutex<Vec<MediaAction>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Harness {
        fn start(volume: Option<f64>, create: Create) -> Self {
            let name = test_name();
            let (config, config_rx) = watch::channel(IntegrationConfig::default());
            let (stop, stop_rx) = watch::channel(false);
            let (status, status_rx) = watch::channel(IntegrationStatus::default());
            let (snapshots, snapshots_rx) = watch::channel(snapshot(volume, false));
            let (sent, actions) = recording();
            let task = tokio::spawn({
                let name = name.clone();
                async move {
                    let _stop = stop;
                    supervise_with(
                        config_rx,
                        stop_rx,
                        status,
                        snapshots_rx,
                        actions,
                        name,
                        create,
                    )
                    .await
                }
            });
            Self {
                name,
                config,
                status: status_rx,
                snapshots,
                sent,
                task,
            }
        }

        async fn switch(&mut self, on: bool) -> LocalApiStatus {
            self.config.send_replace(IntegrationConfig {
                control_pipe: on,
                ..Default::default()
            });
            self.status
                .wait_for(|s| (s.control_pipe == LocalApiStatus::Off) != on)
                .await
                .unwrap()
                .control_pipe
        }
    }

    #[tokio::test]
    async fn pipe_round_trip_real_mute_and_switch_off_leaves_it() {
        let mut h = Harness::start(None, create);
        assert_eq!(h.switch(true).await, LocalApiStatus::Listening);
        // A second server cannot take the name.
        assert_eq!(
            create(&h.name, true).unwrap_err().raw_os_error(),
            Some(ERROR_ACCESS_DENIED.0 as i32)
        );
        let get = br#"{"v":1,"op":"get"}"#.to_vec();
        assert_eq!(
            request(&h.name, &[&get[..], b"\n"].concat()).await,
            json!({"v": 1, "error": "volume not known yet"})
        );
        h.snapshots.send_replace(snapshot(Some(60.0), false));
        assert_eq!(
            request(&h.name, &[&get[..], b"\r\n"].concat()).await,
            json!({"v": 1, "volume": 60, "muted": false})
        );
        // The reply is the requested state at once; the player has not reported it yet.
        assert_eq!(
            request(&h.name, b"{\"v\":1,\"op\":\"set\",\"muted\":true}\n").await,
            json!({"v": 1, "volume": 60, "muted": true})
        );
        assert_eq!(*h.sent.lock().unwrap(), [vol(None, Some(true))]);
        h.snapshots.send_replace(snapshot(Some(60.0), true));
        assert_eq!(
            request(&h.name, b"{\"v\":1,\"op\":\"set\",\"volume\":35}\n").await,
            json!({"v": 1, "volume": 35, "muted": true})
        );
        // Turning the switch off closes the pipe and leaves the mute as it is.
        assert_eq!(h.switch(false).await, LocalApiStatus::Off);
        assert_eq!(
            *h.sent.lock().unwrap(),
            [vol(None, Some(true)), vol(Some(35.0), None)]
        );
        assert!(ClientOptions::new().open(&h.name).is_err());
        // Bad, oversize and slow requests.
        assert_eq!(h.switch(true).await, LocalApiStatus::Listening);
        assert_eq!(
            request(&h.name, b"{\"v\":1,\"op\":\"nope\"}\n").await,
            json!({"v": 1, "error": "unknown op"})
        );
        let mut long = br#"{"v":1,"op":"get","pad":""#.to_vec();
        long.resize(LINE_LIMIT as usize + 8, b' ');
        long.extend_from_slice(b"\"}\n");
        assert_eq!(request(&h.name, &long).await, Value::Null);
        let start = std::time::Instant::now();
        assert_eq!(
            request(&h.name, br#"{"v":1,"op":"get"}"#).await,
            Value::Null
        );
        assert!(start.elapsed() >= Duration::from_millis(900));
        h.task.abort();
    }

    #[tokio::test]
    async fn disable_mid_request_sends_nothing_after_off_and_re_enables_at_once() {
        let mut h = Harness::start(Some(60.0), create);
        assert_eq!(h.switch(true).await, LocalApiStatus::Listening);
        // A client is mid-request when the switch goes off.
        let mut client = ClientOptions::new().open(&h.name).unwrap();
        client
            .write_all(br#"{"v":1,"op":"set","volume":10"#)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(h.switch(false).await, LocalApiStatus::Off);
        // Re-enabled at once while the client still holds its end: the name is free.
        assert_eq!(h.switch(true).await, LocalApiStatus::Listening);
        let _ = client.write_all(b"}\n").await;
        let mut reply = Vec::new();
        let _ = timeout(
            Duration::from_secs(2),
            BufReader::new(&mut client).read_until(b'\n', &mut reply),
        )
        .await;
        assert!(reply.is_empty());
        assert!(h.sent.lock().unwrap().is_empty());
        drop(client);
        assert_eq!(
            request(&h.name, b"{\"v\":1,\"op\":\"get\"}\n").await,
            json!({"v": 1, "volume": 60, "muted": false})
        );
        h.task.abort();
    }

    #[tokio::test]
    async fn a_failed_replacement_instance_ends_the_session_before_reporting() {
        static REPLACEMENTS: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);
        // The second replacement instance fails.
        fn flaky(name: &str, first: bool) -> io::Result<NamedPipeServer> {
            if first || REPLACEMENTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                create(name, first)
            } else {
                Err(io::Error::other("no more instances"))
            }
        }
        let mut h = Harness::start(Some(60.0), flaky);
        assert_eq!(h.switch(true).await, LocalApiStatus::Listening);
        // A client being served, mid-request, when the next instance cannot be made.
        let mut served = ClientOptions::new().open(&h.name).unwrap();
        served
            .write_all(br#"{"v":1,"op":"set","volume":10"#)
            .await
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let _last = loop {
            match ClientOptions::new().open(&h.name) {
                Ok(client) => break client,
                Err(_) if std::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(error) => panic!("{error}"),
            }
        };
        let state = h
            .status
            .wait_for(|s| s.control_pipe != LocalApiStatus::Listening)
            .await
            .unwrap()
            .control_pipe;
        assert_eq!(state, LocalApiStatus::Failed(LocalApiProblem::Unavailable));
        // The session ended before the report: the served client gets no reply and sends nothing.
        let _ = served.write_all(b"}\n").await;
        let mut reply = Vec::new();
        let _ = timeout(
            Duration::from_secs(2),
            BufReader::new(&mut served).read_until(b'\n', &mut reply),
        )
        .await;
        assert!(reply.is_empty());
        assert!(h.sent.lock().unwrap().is_empty());
        assert!(ClientOptions::new().open(&h.name).is_err());
        h.task.abort();
    }
}
