use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use ytm_extensions::manifest::{Capability, Consent, Preferences};
use ytm_extensions::protocol::{Backend, Command, Event, Job};
use ytm_extensions::{Action, Host, State};

struct Fake {
    hang: bool,
}
impl Backend for Fake {
    fn command(&self, _: Command) -> Job<'_, Result<(), ()>> {
        Box::pin(async move {
            if self.hang {
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }
}
struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/extension-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        let root = dir.path().join("extensions");
        std::fs::create_dir(&root).unwrap();
        Self { dir, root }
    }
    fn extension(&self, id: &str, mode: &str, caps: &[&str]) -> PathBuf {
        let path = self.root.join(id);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_fake-extension"), path.join("fake.exe")).unwrap();
        std::fs::write(path.join("extension.toml"), format!(
            "id='{id}'\nname='Fake'\nversion='1'\napi_version=1\ncommand='fake.exe'\nargs=['{mode}']\ncapabilities={}",
            serde_json::to_string(caps).unwrap()
        )).unwrap();
        path
    }
    fn host(&self, prefs: Preferences, ready: bool, hang: bool) -> Host {
        Host::start(
            self.root.clone(),
            self.dir.path().join("unused-node.exe"),
            prefs,
            Arc::new(Fake { hang }),
            ready,
        )
    }
}
async fn state(host: &Host, predicate: impl Fn(&State) -> bool) -> State {
    let mut rx = host.state();
    tokio::time::timeout(Duration::from_secs(25), rx.wait_for(predicate))
        .await
        .unwrap()
        .unwrap()
        .clone()
}
fn consent(id: &str, capabilities: &[Capability]) -> Preferences {
    [(
        id.into(),
        Consent {
            enabled: true,
            capabilities: capabilities.iter().copied().collect(),
        },
    )]
    .into()
}
async fn until_file(path: &std::path::Path, check: impl Fn(&str) -> bool) {
    // Yield to real child I/O; timeout is only a deadlock guard, never proof of ordering.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if std::fs::read_to_string(path).is_ok_and(|s| check(&s)) {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn lazy_start_confirmation_shutdown_and_cleared_environment() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "", &["events.track"]);
    let host = fixture.host(Preferences::new(), false, false);
    state(&host, |s| s.rows.len() == 1).await;
    assert!(!path.join("process.pid").exists());
    host.action(Action::Toggle("fake-ext".into(), true));
    let confirmation = state(&host, |s| s.confirmation.is_some()).await;
    let shown = pending(&confirmation).serial;
    assert!(
        confirmation
            .confirmation
            .unwrap()
            .text
            .contains("see what's playing")
    );
    assert!(!path.join("process.pid").exists());
    host.action(Action::Confirm(shown));
    state(&host, |s| {
        s.preferences.get("fake-ext").is_some_and(|p| p.enabled)
    })
    .await;
    assert!(!path.join("process.pid").exists());
    host.set_ready(true);
    state(&host, |s| s.rows[0].status == "Running").await;
    assert_eq!(
        std::fs::read_to_string(path.join("environment-ok")).unwrap(),
        "true"
    );
    assert_eq!(
        std::fs::read_to_string(path.join("job-limits")).unwrap(),
        "268435456 4"
    );
    host.action(Action::Toggle("fake-ext".into(), false));
    state(&host, |s| !s.rows[0].enabled).await;
    assert_eq!(
        std::fs::read_to_string(path.join("shutdown-seen")).unwrap(),
        "yes"
    );
    host.finish().await;
}
#[tokio::test]
async fn crash_backoff_disables_after_three_failures() {
    let fixture = Fixture::new();
    fixture.extension("fake-ext", "crash", &[]);
    let before = tokio::time::Instant::now();
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    state(&host, |s| {
        s.rows
            .first()
            .is_some_and(|r| r.status.starts_with("Failed:") && !r.enabled)
    })
    .await;
    assert!(before.elapsed() >= Duration::from_secs(6)); // 1 s, then 5 s; third failure disables.
    host.finish().await;
}
#[tokio::test]
async fn malformed_and_oversized_output_are_isolated_failures() {
    for mode in ["malformed", "oversize"] {
        let fixture = Fixture::new();
        fixture.extension("fake-ext", mode, &[]);
        let host = fixture.host(consent("fake-ext", &[]), true, false);
        state(&host, |s| {
            s.rows
                .first()
                .is_some_and(|r| r.status.starts_with("Failed:"))
        })
        .await;
        host.finish().await;
    }
}
#[tokio::test]
async fn handshake_and_three_request_timeouts_fail() {
    for (mode, caps, names, reason) in [
        ("hang", vec![], vec![], "handshake_timeout"),
        (
            "timeouts",
            vec![Capability::ControlPlayback],
            vec!["commands.playback"],
            "request_timeout",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.extension("fake-ext", mode, &names);
        let host = fixture.host(consent("fake-ext", &caps), true, true);
        state(&host, |s| {
            s.rows
                .first()
                .is_some_and(|r| r.status == format!("Failed: {reason}"))
        })
        .await;
        host.finish().await;
    }
}
#[tokio::test]
async fn rate_limit_is_returned_on_wire() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "requests", &["read.queue"]);
    let host = fixture.host(consent("fake-ext", &[Capability::ReadQueue]), true, false);
    until_file(&path.join("wire.jsonl"), |s| s.contains("-32029")).await;
    host.finish().await;
}
#[tokio::test]
async fn fanout_permissions_position_throttle_and_slow_peer_isolation() {
    let fixture = Fixture::new();
    let fast = fixture.extension("fast-ext", "", &["events.track", "events.position"]);
    fixture.extension("slow-ext", "slow", &["events.track"]);
    let mut prefs = consent("fast-ext", &[Capability::Track, Capability::Position]);
    prefs.extend(consent("slow-ext", &[Capability::Track]));
    let host = fixture.host(prefs, true, false);
    state(&host, |s| {
        s.rows.len() == 2 && s.rows.iter().all(|r| r.status == "Running")
    })
    .await;
    for n in 0..40 {
        host.event(Event {
            capability: Capability::Position,
            method: "playback.position",
            params: serde_json::json!({"position_s":n,"duration_s":100}),
        });
    }
    host.event(Event {
        capability: Capability::Playback,
        method: "playback.state",
        params: serde_json::json!({"state":"playing"}),
    });
    until_file(&fast.join("wire.jsonl"), |s| {
        s.contains("playback.position")
    })
    .await;
    // Fill substantially more than a Windows pipe buffer while the slow peer
    // has stopped reading. The fast peer must still reach the final marker.
    for n in 0..128 {
        host.event(Event {
            capability: Capability::Track,
            method: "track.changed",
            params: serde_json::json!({"title":"x".repeat(8192),"sequence":n}),
        });
    }
    host.event(Event {
        capability: Capability::Track,
        method: "track.changed",
        params: serde_json::json!({"title":"synthetic-finish"}),
    });
    until_file(&fast.join("wire.jsonl"), |s| s.contains("synthetic-finish")).await;
    let wire = std::fs::read_to_string(fast.join("wire.jsonl")).unwrap();
    assert_eq!(wire.matches("\"method\":\"playback.position\"").count(), 1);
    assert!(!wire.contains("\"method\":\"playback.state\""));
    assert!(!wire.contains("fake-session-key"));
    host.finish().await;
}
#[tokio::test]
async fn dropping_host_kills_job_and_descendant() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "tree", &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    state(&host, |s| {
        s.rows.first().is_some_and(|r| r.status == "Running")
    })
    .await;
    until_file(&path.join("descendant.pid"), |s| s.parse::<u32>().is_ok()).await;
    let handles: Vec<_> = ["process.pid", "descendant.pid"]
        .iter()
        .map(|file| {
            let pid = std::fs::read_to_string(path.join(file))
                .unwrap()
                .parse()
                .unwrap();
            // SAFETY: handles are opened only for synthetic children and closed below.
            unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap().0 as usize }
        })
        .collect();
    drop(host);
    tokio::task::spawn_blocking(move || {
        for handle in handles {
            let handle = windows::Win32::Foundation::HANDLE(handle as *mut _);
            // SAFETY: owned wait handle from OpenProcess.
            unsafe {
                assert_eq!(WaitForSingleObject(handle, 10000), WAIT_OBJECT_0);
                CloseHandle(handle).unwrap();
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn lifecycle_logs_contain_only_outcomes_not_ids_payloads_or_stderr() {
    #[derive(Clone)]
    struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let output = Capture(Arc::default());
    let writer = output.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_target(false)
        .with_writer(move || writer.clone())
        .finish();
    // Call sites can first register on another test thread. Keep them enabled
    // process-wide; a thread-local capture alone can miss those registrations.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let fixture = Fixture::new();
    fixture.extension("private-ext", "", &[]);
    let host = fixture.host(consent("private-ext", &[]), true, false);
    state(&host, |s| {
        s.rows.first().is_some_and(|r| r.status == "Running")
    })
    .await;
    host.action(Action::Toggle("private-ext".into(), false));
    state(&host, |s| s.rows.first().is_some_and(|r| !r.enabled)).await;
    host.finish().await;
    let failure = Fixture::new();
    failure.extension("private-failure", "malformed", &[]);
    let host = failure.host(consent("private-failure", &[]), true, false);
    state(&host, |s| {
        s.rows
            .first()
            .is_some_and(|r| r.status.starts_with("Failed:"))
    })
    .await;
    host.finish().await;
    assert_eq!(
        std::fs::read_to_string(
            failure
                .dir
                .path()
                .join("extensions-data/private-failure/last-error.txt")
        )
        .unwrap(),
        "fake-session-key must never be logged\n"
    );
    let log = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("outcome=\"started\"") && log.contains("outcome=\"disabled\""),
        "{log}"
    );
    for forbidden in [
        "private-ext",
        "private-failure",
        "fake-session-key",
        "initialize",
        "jsonrpc",
        "extensions-data",
    ] {
        assert!(!log.contains(forbidden));
    }
}

#[tokio::test]
async fn changed_capabilities_between_prompt_and_confirm_never_start() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "", &["events.track"]);
    let host = fixture.host(Preferences::new(), true, false);
    state(&host, |s| s.rows.len() == 1).await;
    host.action(Action::Toggle("fake-ext".into(), true));
    let shown = pending(&state(&host, |s| s.confirmation.is_some()).await).serial;
    let file = path.join("extension.toml");
    let manifest = std::fs::read_to_string(&file)
        .unwrap()
        .replace("events.track", "commands.playback");
    std::fs::write(file, manifest).unwrap();
    host.action(Action::Confirm(shown));
    state(&host, |s| s.confirmation.is_none()).await;
    assert!(
        !host
            .state()
            .borrow()
            .preferences
            .get("fake-ext")
            .is_some_and(|c| c.enabled)
    );
    assert!(!path.join("process.pid").exists());
    host.finish().await;
}

// R57-1: port of the independent review's inheritable event-handle probe.
#[tokio::test]
async fn only_standard_handles_reach_the_extension() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Security::SECURITY_ATTRIBUTES;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        bInheritHandle: true.into(),
        ..Default::default()
    };
    // SAFETY: unnamed synthetic event, kept open until the child finishes.
    let event = unsafe { CreateEventW(Some(&attrs), true, false, None) }.unwrap();
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", &format!("handle:{}", event.0 as usize), &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    state(&host, |s| {
        s.rows.first().is_some_and(|r| r.status == "Running")
    })
    .await;
    // SAFETY: the parent still owns the event.
    let signaled = unsafe { WaitForSingleObject(event, 0) } == WAIT_OBJECT_0;
    let child_result = std::fs::read_to_string(path.join("inherited-handle.txt")).unwrap();
    host.finish().await;
    // SAFETY: close our event exactly once, after its last use.
    unsafe { CloseHandle(event) }.unwrap();
    assert!(
        !signaled,
        "extension signaled an unrelated inheritable parent event"
    );
    assert_eq!(child_result, "false");
}

async fn crashed(host: &Host, path: &std::path::Path, previous: &str) -> String {
    until_file(&path.join("process.pid"), |pid| {
        pid != previous && pid.parse::<u32>().is_ok()
    })
    .await;
    // Process exit precedes the host's failure notification; use both observations.
    let pid = std::fs::read_to_string(path.join("process.pid")).unwrap();
    let number = pid.parse::<u32>().unwrap();
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: wait access only to the synthetic child.
    if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, number) } {
        let raw = handle.0 as usize;
        tokio::task::spawn_blocking(move || unsafe {
            let handle = windows::Win32::Foundation::HANDLE(raw as *mut _);
            let result = WaitForSingleObject(handle, 10000);
            CloseHandle(handle).unwrap();
            assert_eq!(result, WAIT_OBJECT_0);
        })
        .await
        .unwrap();
    }
    state(host, |s| {
        s.rows
            .first()
            .is_some_and(|r| r.status.starts_with("Failed:"))
    })
    .await;
    // Allow the exit update to pass the prior failure state retained during backoff.
    tokio::time::sleep(Duration::from_millis(50)).await;
    pid
}

#[tokio::test]
async fn rescan_during_backoff_does_not_restart_early() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "crash", &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    let first = crashed(&host, &path, "").await;
    host.action(Action::Rescan);
    tokio::time::sleep(Duration::from_millis(250)).await;
    let after = std::fs::read_to_string(path.join("process.pid")).unwrap();
    host.finish().await;
    assert_eq!(after, first, "Rescan bypassed the one-second backoff");
}

// R57-2: review reproduction, observing exactly three crashes rather than
// requiring a fourth child that a repaired host must never start.
async fn failure_budget_across_restart(readiness_cycle: bool) {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "crash", &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    let mut pid = crashed(&host, &path, "").await;
    for _ in 0..2 {
        if readiness_cycle {
            host.set_ready(false);
            tokio::time::sleep(Duration::from_millis(100)).await;
            host.set_ready(true);
        } else {
            host.action(Action::Rescan);
        }
        pid = crashed(&host, &path, &pid).await;
    }
    let disabled = !host.state().borrow().rows[0].enabled;
    host.finish().await;
    assert!(
        disabled,
        "three failures inside ten minutes must disable across restart cycles"
    );
}
#[tokio::test]
async fn rescan_preserves_the_ten_minute_failure_budget() {
    failure_budget_across_restart(false).await;
}
#[tokio::test]
async fn readiness_cycle_preserves_the_ten_minute_failure_budget() {
    failure_budget_across_restart(true).await;
}

#[tokio::test]
async fn coalesced_readiness_cycle_replaces_the_old_worker() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "transition", &["events.track"]);
    let host = fixture.host(consent("fake-ext", &[Capability::Track]), true, false);
    state(&host, |s| {
        s.rows.first().is_some_and(|r| r.status == "Running")
    })
    .await;
    let first = std::fs::read_to_string(path.join("process.pid")).unwrap();
    host.set_ready(false);
    host.event(Event {
        capability: Capability::Track,
        method: "track.changed",
        params: "suspended-canary".into(),
    });
    host.set_ready(true);
    until_file(&path.join("process.pid"), |p| !p.is_empty() && p != first).await;
    let second = std::fs::read_to_string(path.join("process.pid")).unwrap();
    host.event(Event {
        capability: Capability::Track,
        method: "track.changed",
        params: "current-event".into(),
    });
    let wire_path = path.join(format!("wire-{second}.jsonl"));
    until_file(&wire_path, |s| s.contains("current-event")).await;
    let wire = std::fs::read_to_string(wire_path).unwrap();
    host.finish().await;
    assert!(!wire.contains("suspended-canary"));
}

#[tokio::test]
async fn native_spawn_preserves_windows_argument_boundaries() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "arguments", &[]);
    std::fs::rename(path.join("fake.exe"), path.join("peer with spaces.exe")).unwrap();
    let expected = [
        "",
        "two words",
        "quote\"here",
        "trailing\\",
        "slashes\\\\\"quote",
        "é漢字",
        "literal%PATH%",
    ];
    let mut args = vec!["arguments"];
    args.extend(expected);
    let manifest = format!(
        "id='fake-ext'\nname='Fake'\nversion='1'\napi_version=1\ncommand='peer with spaces.exe'\ncapabilities=[]\nargs={}\n",
        serde_json::to_string(&args).unwrap()
    );
    std::fs::write(path.join("extension.toml"), manifest).unwrap();
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    state(&host, |s| {
        s.rows.first().is_some_and(|r| r.status == "Running")
    })
    .await;
    let actual: Vec<String> =
        serde_json::from_slice(&std::fs::read(path.join("arguments.json")).unwrap()).unwrap();
    host.finish().await;
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn explicit_disable_and_reenable_resets_failure_budget() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "crash", &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    let first = crashed(&host, &path, "").await;
    host.action(Action::Toggle("fake-ext".into(), false));
    state(&host, |s| !s.rows[0].enabled).await;
    host.action(Action::Toggle("fake-ext".into(), true));
    let shown = pending(&state(&host, |s| s.confirmation.is_some()).await).serial;
    host.action(Action::Confirm(shown));
    let second = crashed(&host, &path, &first).await;
    crashed(&host, &path, &second).await;
    let enabled = host.state().borrow().rows[0].enabled;
    host.finish().await;
    assert!(enabled, "explicit recovery must reset the old failure");
}

#[tokio::test]
async fn reconfirming_enabled_extension_does_not_reset_failure_budget() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "crash", &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    let mut pid = crashed(&host, &path, "").await;
    for _ in 0..2 {
        host.action(Action::Toggle("fake-ext".into(), true));
        let shown = pending(&state(&host, |s| s.confirmation.is_some()).await).serial;
        host.action(Action::Confirm(shown));
        pid = crashed(&host, &path, &pid).await;
    }
    let disabled = !host.state().borrow().rows[0].enabled;
    host.finish().await;
    assert!(disabled);
}

#[tokio::test]
async fn changed_manifest_requires_reconfirmation_and_resets_budget() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "crash", &[]);
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    let first = crashed(&host, &path, "").await;
    let file = path.join("extension.toml");
    let changed = std::fs::read_to_string(&file)
        .unwrap()
        .replace("version='1'", "version='2'");
    std::fs::write(file, changed).unwrap();
    host.action(Action::Rescan);
    state(&host, |s| s.rows[0].version == "2" && !s.rows[0].enabled).await;
    host.action(Action::Toggle("fake-ext".into(), true));
    let shown = pending(&state(&host, |s| s.confirmation.is_some()).await).serial;
    host.action(Action::Confirm(shown));
    let second = crashed(&host, &path, &first).await;
    crashed(&host, &path, &second).await;
    let enabled = host.state().borrow().rows[0].enabled;
    host.finish().await;
    assert!(enabled, "reconfirmed new manifest starts a fresh budget");
}

#[tokio::test]
async fn real_node_sample_logs_track_and_shuts_down() {
    // Same vendored development layout used by Resources::locate and CI.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let node = root.join("vendor/node/node.exe");
    if !node.is_file() {
        use std::io::Write;
        writeln!(
            std::io::stderr(),
            "SKIPPED real_node_sample_logs_track_and_shuts_down: vendor/node/node.exe is absent"
        )
        .unwrap();
        return;
    }
    let mut fixture = Fixture::new();
    let spaced = fixture.dir.path().join("extensions with spaces é");
    std::fs::rename(&fixture.root, &spaced).unwrap();
    fixture.root = spaced;
    let sample = fixture.root.join("track-logger");
    std::fs::create_dir(&sample).unwrap();
    for file in ["extension.toml", "main.mjs"] {
        std::fs::copy(
            root.join("examples/extensions/track-logger").join(file),
            sample.join(file),
        )
        .unwrap();
    }
    let host = Host::start(
        fixture.root.clone(),
        node,
        consent("track-logger", &[Capability::Track]),
        Arc::new(Fake { hang: false }),
        true,
    );
    let status = state(&host, |s| {
        s.rows
            .first()
            .is_some_and(|r| r.status == "Running" || r.status.starts_with("Failed:"))
    })
    .await;
    if status.rows[0].status != "Running" {
        let error = std::fs::read_to_string(
            fixture
                .dir
                .path()
                .join("extensions-data/track-logger/last-error.txt"),
        )
        .unwrap_or_default();
        host.finish().await;
        panic!("real sample {}: {error}", status.rows[0].status);
    }
    host.event(Event { capability: Capability::Track, method: "track.changed", params: serde_json::json!({"video_id":"fake_ID-001","title":"Synthetic song","artists":["Synthetic artist"],"album":null,"duration_s":180}) });
    until_file(&sample.join("track-log.txt"), |s| {
        s.contains("\tSynthetic artist — Synthetic song\n")
    })
    .await;
    host.finish().await;
    assert!(
        !fixture
            .dir
            .path()
            .join("extensions-data/track-logger/last-error.txt")
            .exists()
    );
    eprintln!("real node sample: initialized, track-log.txt line verified, host shut down");
}

#[tokio::test]
async fn child_stderr_tail_is_bounded_and_replaced_each_start_only_on_failure() {
    let fixture = Fixture::new();
    let path = fixture.extension("fake-ext", "stderr", &[]);
    let error = fixture
        .dir
        .path()
        .join("extensions-data/fake-ext/last-error.txt");
    let host = fixture.host(consent("fake-ext", &[]), true, false);
    state(&host, |s| {
        s.rows
            .first()
            .is_some_and(|r| r.status.starts_with("Failed:"))
    })
    .await;
    host.action(Action::Toggle("fake-ext".into(), false));
    state(&host, |s| !s.rows[0].enabled).await;
    let tail = std::fs::read(&error).unwrap();
    assert_eq!(tail, vec![b'x'; 4096]);
    // A new start must discard the first start's tail, even when much shorter.
    std::fs::write(path.join("stderr-next"), b"second-child-error").unwrap();
    host.action(Action::Toggle("fake-ext".into(), true));
    let shown = pending(&state(&host, |s| s.confirmation.is_some()).await).serial;
    host.action(Action::Confirm(shown));
    until_file(&error, |s| s == "second-child-error").await;
    host.action(Action::Toggle("fake-ext".into(), false));
    state(&host, |s| !s.rows[0].enabled).await;
    // Healthy stderr is drained but must not leave an error file or stale failure.
    std::fs::write(path.join("stderr-next"), b"healthy").unwrap();
    host.action(Action::Toggle("fake-ext".into(), true));
    let shown = pending(&state(&host, |s| s.confirmation.is_some()).await).serial;
    host.action(Action::Confirm(shown));
    state(&host, |s| s.rows[0].status == "Running").await;
    host.finish().await;
    assert!(!error.exists());
}

// P115D-R3-001: `Confirm` carries the identity of the consent the frontend displayed; the host
// grants only the consent pending under that identity.

/// Sends one action and returns the state the host publishes after processing it. On the
/// current-thread test runtime the manager applies an action and publishes it without yielding.
async fn after(host: &Host, action: Action) -> State {
    let mut rx = host.state();
    rx.borrow_and_update();
    assert!(host.action(action));
    tokio::time::timeout(Duration::from_secs(25), rx.changed())
        .await
        .unwrap()
        .unwrap();
    rx.borrow().clone()
}
fn pending(state: &State) -> ytm_extensions::Confirmation {
    state.confirmation.clone().expect("a consent is pending")
}
fn granted(state: &State, id: &str) -> Option<std::collections::BTreeSet<Capability>> {
    state
        .preferences
        .get(id)
        .filter(|c| c.enabled)
        .map(|c| c.capabilities.clone())
}

#[tokio::test]
async fn consent_identity_confirm_after_toggle_of_another_extension_grants_nothing() {
    let fixture = Fixture::new();
    fixture.extension("ext-a", "", &["read.queue"]);
    fixture.extension("ext-b", "", &[]);
    let host = fixture.host(Preferences::new(), false, false);
    state(&host, |s| s.rows.len() == 2).await;
    let a = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    let b = pending(&after(&host, Action::Toggle("ext-b".into(), true)).await);
    assert_eq!((a.id.as_str(), b.id.as_str()), ("ext-a", "ext-b"));
    assert!(b.serial > a.serial, "identities are fresh: {a:?} {b:?}");
    let stale = after(&host, Action::Confirm(a.serial)).await;
    assert_eq!(stale.confirmation, Some(b.clone()), "newer consent stays");
    assert_eq!(granted(&stale, "ext-a"), None);
    assert_eq!(granted(&stale, "ext-b"), None);
    let current = after(&host, Action::Confirm(b.serial)).await;
    assert_eq!(current.confirmation, None);
    assert_eq!(granted(&current, "ext-b"), Some(Default::default()));
    assert_eq!(granted(&current, "ext-a"), None);
    // The identity is spent with its consent.
    let again = after(&host, Action::Confirm(b.serial)).await;
    assert_eq!(again.preferences, current.preferences);
    host.finish().await;
}

#[tokio::test]
async fn consent_identity_confirm_after_rescan_changed_capabilities_grants_nothing() {
    let fixture = Fixture::new();
    let path = fixture.extension("ext-a", "", &[]);
    let host = fixture.host(Preferences::new(), false, false);
    state(&host, |s| s.rows.len() == 1).await;
    let old = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    assert!(old.text.contains("run without app permissions"));
    let file = path.join("extension.toml");
    let manifest = std::fs::read_to_string(&file)
        .unwrap()
        .replace("capabilities=[]", "capabilities=[\"read.queue\"]");
    std::fs::write(&file, manifest).unwrap();
    assert_eq!(after(&host, Action::Rescan).await.confirmation, None);
    let new = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    assert!(new.text.contains("read the queue") && new.serial > old.serial);
    let stale = after(&host, Action::Confirm(old.serial)).await;
    assert_eq!(stale.confirmation, Some(new.clone()));
    assert_eq!(granted(&stale, "ext-a"), None);
    let current = after(&host, Action::Confirm(new.serial)).await;
    assert_eq!(
        granted(&current, "ext-a"),
        Some([Capability::ReadQueue].into())
    );
    host.finish().await;
}

/// The auditor's R3-001 schedule at host level: invalid→valid manifest churn between the
/// displayed no-permission consent and the pending `read.queue` one.
#[tokio::test]
async fn consent_identity_confirm_after_invalid_valid_churn_grants_nothing() {
    let fixture = Fixture::new();
    let path = fixture.extension("ext-a", "", &[]);
    let file = path.join("extension.toml");
    let valid = std::fs::read_to_string(&file).unwrap();
    let host = fixture.host(Preferences::new(), false, false);
    state(&host, |s| s.rows.len() == 1).await;
    let old = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    std::fs::write(&file, "not a manifest").unwrap();
    let invalid = after(&host, Action::Rescan).await;
    assert!(!invalid.rows[0].valid && invalid.confirmation.is_none());
    // An invalid extension cannot be requested.
    let ignored = after(&host, Action::Toggle("ext-a".into(), true)).await;
    assert_eq!(ignored.confirmation, None);
    assert_eq!(
        after(&host, Action::Confirm(old.serial)).await.preferences,
        invalid.preferences
    );
    std::fs::write(
        &file,
        valid.replace("capabilities=[]", "capabilities=[\"read.queue\"]"),
    )
    .unwrap();
    assert!(after(&host, Action::Rescan).await.rows[0].valid);
    let new = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    let stale = after(&host, Action::Confirm(old.serial)).await;
    assert_eq!(stale.confirmation, Some(new.clone()));
    assert_eq!(granted(&stale, "ext-a"), None, "ReadQueue was never shown");
    host.finish().await;
}

#[tokio::test]
async fn consent_identity_confirm_after_cancel_and_rerequest_grants_nothing() {
    let fixture = Fixture::new();
    fixture.extension("ext-a", "", &["events.track"]);
    let host = fixture.host(Preferences::new(), false, false);
    state(&host, |s| s.rows.len() == 1).await;
    let mut serials = vec![];
    let old = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    serials.push(old.serial);
    assert_eq!(after(&host, Action::Cancel).await.confirmation, None);
    let new = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    serials.push(new.serial);
    assert_eq!((&new.id, &new.text), (&old.id, &old.text));
    let stale = after(&host, Action::Confirm(old.serial)).await;
    assert_eq!(stale.confirmation, Some(new.clone()));
    assert_eq!(granted(&stale, "ext-a"), None);
    // Re-requesting the consent already shown also issues a fresh identity.
    let again = pending(&after(&host, Action::Toggle("ext-a".into(), true)).await);
    serials.push(again.serial);
    assert_eq!(
        after(&host, Action::Confirm(new.serial)).await.confirmation,
        Some(again.clone())
    );
    let current = after(&host, Action::Confirm(again.serial)).await;
    assert_eq!(granted(&current, "ext-a"), Some([Capability::Track].into()));
    assert!(serials.windows(2).all(|w| w[0] < w[1]), "{serials:?}");
    host.finish().await;
}
