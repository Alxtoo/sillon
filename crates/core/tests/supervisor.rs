use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use ytm_core::bridge::{
    Backoff, BridgeConfig, BridgeError, BridgeEvent, BridgeHandle, BridgeStatus, DEFAULT_TIMEOUT,
};
use ytm_core::session::{Cookie, CookieJar};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn config(script: &str) -> BridgeConfig {
    let mut c = BridgeConfig::new(PathBuf::from("node"), fixture(script));
    c.healthy_after = Duration::from_secs(60);
    c
}

async fn start_ready(config: BridgeConfig) -> BridgeHandle {
    let bridge = BridgeHandle::start(config);
    let mut status = bridge.status();
    tokio::time::timeout(
        Duration::from_secs(60),
        status.wait_for(|s| matches!(s, BridgeStatus::Ready)),
    )
    .await
    .expect("fake bridge did not become ready within 60 seconds")
    .expect("fake bridge supervisor closed before readiness");
    bridge
}

fn jar(n: usize) -> CookieJar {
    CookieJar::new(
        (0..n)
            .map(|i| Cookie {
                name: if i == 0 {
                    "SAPISID".into()
                } else {
                    format!("C{i}")
                },
                value: "fake-sapisid".into(),
                domain: ".youtube.com".into(),
                include_subdomains: true,
                path: "/".into(),
                expires: None,
                secure: true,
                http_only: false,
            })
            .collect(),
    )
}

async fn next_log(rx: &mut tokio::sync::broadcast::Receiver<BridgeEvent>) -> String {
    loop {
        if let BridgeEvent::Log { message, .. } =
            tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap()
        {
            return message;
        }
    }
}

#[tokio::test]
async fn calls_work_once_started() {
    let bridge = start_ready(config("fake-bridge.mjs")).await;
    let v: Value = bridge
        .call("echo", json!({"a": 1}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(v, json!({"a": 1}));
}

#[tokio::test]
async fn replacement_rejects_old_rotations_and_restart_keeps_new_session() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    let mut events = bridge.subscribe();
    bridge.set_session(jar(5)).await.unwrap();
    let expected = jar(5);
    assert_eq!(bridge.current_session(), Some(expected.clone()));
    while let Ok(event) = events.try_recv() {
        if let BridgeEvent::CookiesUpdated(jar) = event {
            assert_eq!(
                jar.cookies().len(),
                5,
                "old rotation must not reach persistence"
            );
        }
    }
    let _: Value = bridge
        .call("rotate", json!({"cookies": jar(7)}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    let expected = jar(7);
    assert_eq!(bridge.current_session(), Some(expected.clone()));
    let event = tokio::time::timeout(DEFAULT_TIMEOUT, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, BridgeEvent::CookiesUpdated(jar) if jar == expected));
    let _ = bridge
        .call::<Value>("crash", json!({}), DEFAULT_TIMEOUT)
        .await;
    let resent: CookieJar = bridge
        .call("session.current", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(resent, expected);
    assert_eq!(bridge.current_session(), Some(expected));
}

#[tokio::test]
async fn failed_replacement_restores_old_session_and_accepts_its_rotations() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    assert!(bridge.set_session(jar(6)).await.is_err());
    assert_eq!(bridge.current_session(), Some(jar(2)));
    assert!(bridge.set_session(jar(4)).await.is_err());
    let _: Value = bridge
        .call("echo", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    let current = bridge.current_session().unwrap();
    assert_eq!(current.cookies().len(), 2);
    assert_eq!(current.cookies()[0].value, "fake-after-failure");
    let _: Value = bridge
        .call("rotate", json!({"cookies": jar(1)}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(bridge.current_session(), Some(jar(1)));
}

#[tokio::test]
async fn replacement_preserves_new_rotation_before_acknowledgement() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    bridge.set_session(jar(3)).await.unwrap();
    let current = bridge.current_session().unwrap();
    assert_eq!(current.cookies().len(), 3);
    assert_eq!(current.cookies()[0].value, "fake-new-rotation");
}

fn rotated_jar(n: usize, value: &str) -> CookieJar {
    CookieJar::new(
        jar(n)
            .cookies()
            .iter()
            .cloned()
            .map(|mut cookie| {
                cookie.value = value.into();
                cookie
            })
            .collect(),
    )
}

fn slow_config() -> BridgeConfig {
    let mut c = config("fake-bridge-replacement.mjs");
    c.session_timeout = Duration::from_millis(500);
    c
}

async fn installed(bridge: &BridgeHandle) -> usize {
    let v: Value = bridge
        .call("session.current", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    v.as_array().map_or(0, Vec::len)
}

async fn eventually_installed(bridge: &BridgeHandle, n: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while installed(bridge).await != n {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bridge never held {n} cookies"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn cancelled_replacement_waiter_rolls_back_and_keeps_serialization() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    let mut events = bridge.subscribe();
    let pending = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.set_session(jar(8)).await }
    });
    assert_eq!(next_log(&mut events).await, "replacement pending");
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    assert_eq!(
        bridge.current_session(),
        Some(rotated_jar(2, "fake-old-rotation")),
        "a cancelled replacement is rolled back"
    );
    let next = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.set_session(jar(9)).await }
    });
    tokio::time::timeout(DEFAULT_TIMEOUT, next)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(bridge.current_session(), Some(jar(9)));
    eventually_installed(&bridge, 9).await;
}

#[tokio::test]
async fn timed_out_replacement_rolls_back_to_previous_session() {
    let bridge = start_ready(slow_config()).await;
    assert_eq!(installed(&bridge).await, 0);
    bridge.set_session(jar(2)).await.unwrap();
    let error = bridge.set_session(jar(7)).await.unwrap_err();
    assert!(matches!(error, BridgeError::Timeout), "{error:?}");
    assert_eq!(bridge.current_session(), Some(jar(2)));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    eventually_installed(&bridge, 2).await;
    bridge.set_session(jar(3)).await.unwrap();
    assert_eq!(bridge.current_session().unwrap().cookies().len(), 3);
}

#[tokio::test]
async fn timed_out_first_session_leaves_the_bridge_signed_out() {
    let bridge = start_ready(slow_config()).await;
    assert!(bridge.set_session(jar(7)).await.is_err());
    assert_eq!(bridge.current_session(), None);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    eventually_installed(&bridge, 0).await;
}

#[tokio::test]
async fn clear_session_signs_out_and_survives_restart() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    bridge.clear_session().await.unwrap();
    assert_eq!(bridge.current_session(), None);
    assert_eq!(installed(&bridge).await, 0);
    let _ = bridge
        .call::<Value>("crash", json!({}), DEFAULT_TIMEOUT)
        .await;
    eventually_installed(&bridge, 0).await;
    bridge.set_session(jar(5)).await.unwrap();
    eventually_installed(&bridge, 5).await;
}

#[tokio::test]
async fn restarts_after_crash_and_resends_latest_session() {
    let bridge = start_ready(config("fake-bridge.mjs")).await;
    let mut events = bridge.subscribe();
    bridge.set_session(jar(2)).await.unwrap();
    assert_eq!(next_log(&mut events).await, "session with 2 cookies");

    // The bridge rotates cookies; the supervisor must resend the rotated jar after a restart.
    let rotated = serde_json::to_value(jar(3)).unwrap();
    let _: Value = bridge
        .call("rotate", json!({ "cookies": rotated }), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    let count: u32 = bridge
        .call("session.count", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let pid1: u32 = bridge
        .call("pid", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    let _ = bridge
        .call::<Value>("crash", json!({}), DEFAULT_TIMEOUT)
        .await;

    assert_eq!(next_log(&mut events).await, "session with 3 cookies");
    let pid2: u32 = bridge
        .call("pid", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_ne!(pid1, pid2);
    let count: u32 = bridge
        .call("session.count", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let resent: CookieJar = bridge
        .call("session.current", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(resent, jar(3));
    assert_eq!(bridge.current_session().unwrap(), jar(3));
}

#[tokio::test]
async fn protocol_mismatch_is_reported_as_failed() {
    let bridge = BridgeHandle::start(config("fake-bridge-v2.mjs"));
    let mut status = bridge.status();
    let failed = tokio::time::timeout(
        Duration::from_secs(10),
        status.wait_for(|s| matches!(s, BridgeStatus::Failed(_))),
    )
    .await;
    assert_eq!(
        *failed.unwrap().unwrap(),
        BridgeStatus::Failed("bridge protocol 2 != expected 1".into())
    );
    assert!(
        bridge
            .call::<Value>("echo", json!({}), DEFAULT_TIMEOUT)
            .await
            .is_err()
    );
}

#[test]
fn backoff_doubles_to_a_cap_and_resets() {
    let mut b = Backoff::new();
    let delays: Vec<u64> = (0..8).map(|_| b.next_delay().as_millis() as u64).collect();
    assert_eq!(delays, [500, 1000, 2000, 4000, 8000, 16000, 30000, 30000]);
    b.reset();
    assert_eq!(b.next_delay(), Duration::from_millis(500));
}

#[tokio::test]
async fn readiness_uses_call_timeout() {
    let mut c = config("fake-bridge.mjs");
    c.node = PathBuf::from("missing-node-task10.exe");
    let bridge = BridgeHandle::start(c);
    let start = std::time::Instant::now();
    assert!(matches!(
        bridge
            .call::<Value>("echo", json!({}), Duration::from_millis(50))
            .await,
        Err(ytm_core::bridge::BridgeError::Timeout)
    ));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn raw_session_clear_cannot_bypass_desired_state() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    let result = bridge
        .call::<Value>("session.clear", json!({}), DEFAULT_TIMEOUT)
        .await;
    assert!(
        matches!(result, Err(BridgeError::Protocol(message)) if message.contains("clear_session"))
    );
    assert_eq!(bridge.current_session(), Some(jar(2)));
    assert_eq!(installed(&bridge).await, 2);
}

#[tokio::test]
async fn session_after_readiness_and_typed_calls() {
    let bridge = start_ready(config("fake-bridge.mjs")).await;
    let _: Value = bridge
        .call("echo", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    bridge.set_session(jar(2)).await.unwrap();
    bridge.set_session(jar(3)).await.unwrap();
    let count: u32 = bridge
        .call("session.count", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(bridge.current_session().unwrap(), jar(3));
    bridge.refresh_session().await.unwrap();
    assert_eq!(
        bridge.resolve_stream("fakevideo01").await.unwrap().itag,
        774
    );
    assert!(matches!(
        bridge
            .call::<Value>("session.set", json!({}), DEFAULT_TIMEOUT)
            .await,
        Err(ytm_core::bridge::BridgeError::Protocol(_))
    ));
}

#[tokio::test]
async fn failed_handshake_wakes_pending_call() {
    let bridge = BridgeHandle::start(config("fake-bridge-v2.mjs"));
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        bridge.call::<Value>("echo", json!({}), Duration::from_secs(30)),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(ytm_core::bridge::BridgeError::Down)));
}

#[tokio::test]
async fn dropping_last_handle_closes_supervisor() {
    let bridge = start_ready(config("fake-bridge.mjs")).await;
    let _: u32 = bridge
        .call("pid", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    let clone = bridge.clone();
    let mut status = bridge.status();
    drop(bridge);
    let _: Value = clone
        .call("echo", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    drop(clone);
    tokio::time::timeout(Duration::from_secs(2), async {
        while status.changed().await.is_ok() {}
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn readiness_is_not_cut_off_after_five_seconds() {
    let bridge = BridgeHandle::start(config("fake-bridge-slow-start.mjs"));
    let timeout = Duration::from_millis(5100);
    let start = std::time::Instant::now();
    assert!(matches!(
        bridge.call::<Value>("echo", json!({}), timeout).await,
        Err(ytm_core::bridge::BridgeError::Timeout)
    ));
    assert!(start.elapsed() >= timeout);
    let mut status = bridge.status();
    drop(bridge);
    tokio::time::timeout(Duration::from_secs(1), async {
        while status.changed().await.is_ok() {}
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rotation_survives_event_burst_and_restart() {
    let bridge = start_ready(config("fake-bridge.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    let pid1: u32 = bridge
        .call("pid", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    let _: Value = bridge
        .call("rotate.burst", json!({"cookies": jar(3)}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(bridge.current_session().unwrap(), jar(3));
    let mut events = bridge.subscribe();
    let _ = bridge
        .call::<Value>("crash", json!({}), DEFAULT_TIMEOUT)
        .await;
    assert_eq!(next_log(&mut events).await, "session with 3 cookies");
    let resent: CookieJar = bridge
        .call("session.current", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(resent, jar(3));
    let pid2: u32 = bridge
        .call("pid", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_ne!(pid1, pid2);
    let count: u32 = bridge
        .call("session.count", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn calls_fail_fast_while_crash_looping() {
    let handle = BridgeHandle::start(config("fake-bridge-crash.mjs"));
    let mut status = handle.status();
    // Wait until the supervisor has crashed at least twice.
    tokio::time::timeout(
        Duration::from_secs(60),
        status.wait_for(|s| matches!(s, BridgeStatus::Restarting { attempt } if *attempt >= 2)),
    )
    .await
    .expect("bridge should be crash-looping")
    .unwrap();
    let started = std::time::Instant::now();
    let err = handle
        .call::<serde_json::Value>("hello", serde_json::json!({}), Duration::from_secs(10))
        .await
        .unwrap_err();
    assert!(matches!(err, BridgeError::Down), "got {err:?}");
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "took {:?}",
        started.elapsed()
    );
}

// Review Focus 2
#[tokio::test]
async fn cursor_expired_maps_to_its_own_error() {
    let handle = start_ready(config("fake-bridge.mjs")).await;
    let err = handle.more("0123456789abcdef").await.unwrap_err();
    assert_eq!(err.kind(), ytm_core::bridge::ErrorKind::CursorExpired);
    assert!(!err.is_retryable());
}

#[tokio::test]
async fn browse_typed_calls_use_expected_wire_payloads() {
    use ytm_core::browse::{LibrarySection, LikeStatus, SearchFilter};
    let handle = start_ready(config("fake-bridge.mjs")).await;
    async fn expect(handle: &BridgeHandle, method: &str, params: Value, result: Value) {
        handle
            .call::<Value>(
                "expect.call",
                json!({"method": method, "params": params, "result": result}),
                DEFAULT_TIMEOUT,
            )
            .await
            .unwrap();
    }
    fn page(name: &str) -> Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../bridge/fixtures/expected")
            .join(format!("{name}.json"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }
    expect(&handle, "home", json!({}), page("home")).await;
    handle.home().await.unwrap();
    expect(
        &handle,
        "search",
        json!({"query": "synthetic & query"}),
        page("search"),
    )
    .await;
    handle.search("synthetic & query").await.unwrap();
    for filter in [
        SearchFilter::Songs,
        SearchFilter::Videos,
        SearchFilter::Albums,
        SearchFilter::Artists,
        SearchFilter::Playlists,
    ] {
        assert_eq!(
            serde_json::to_value(filter).unwrap(),
            json!(filter.as_str())
        );
        expect(
            &handle,
            "search",
            json!({"query": "synthetic", "filter": filter.as_str()}),
            page("library_songs"),
        )
        .await;
        handle.search_filtered("synthetic", filter).await.unwrap();
    }
    expect(
        &handle,
        "search.suggestions",
        json!({"query": "synthetic"}),
        page("suggestions"),
    )
    .await;
    handle.suggestions("synthetic").await.unwrap();
    expect(
        &handle,
        "playlist",
        json!({"id": "PLfake"}),
        page("playlist"),
    )
    .await;
    handle.playlist("PLfake").await.unwrap();
    expect(&handle, "album", json!({"id": "MPREfake"}), page("album")).await;
    handle.album("MPREfake").await.unwrap();
    expect(&handle, "artist", json!({"id": "UCfake"}), page("artist")).await;
    handle.artist("UCfake").await.unwrap();
    for section in [
        LibrarySection::Playlists,
        LibrarySection::Albums,
        LibrarySection::Artists,
        LibrarySection::Songs,
    ] {
        assert_eq!(
            serde_json::to_value(section).unwrap(),
            json!(section.as_str())
        );
        expect(
            &handle,
            "library",
            json!({"section": section.as_str()}),
            page(&format!("library_{}", section.as_str())),
        )
        .await;
        handle.library(section).await.unwrap();
    }
    expect(&handle, "library.history", json!({}), page("history")).await;
    handle.history().await.unwrap();
    for (params, payload) in [
        (None, json!({"id": "fake"})),
        (
            Some("fake-params"),
            json!({"id": "fake", "params": "fake-params"}),
        ),
    ] {
        expect(&handle, "shelf", payload, page("library_songs")).await;
        handle.shelf("fake", params).await.unwrap();
    }
    expect(
        &handle,
        "track.like_status",
        json!({ "video_id": "aaaaaaaaaaa" }),
        json!({ "status": "LIKE" }),
    )
    .await;
    assert_eq!(
        handle.like_status("aaaaaaaaaaa").await.unwrap(),
        Some(LikeStatus::Like)
    );
    expect(
        &handle,
        "like",
        json!({"video_id": "aaaaaaaaaaa"}),
        json!({}),
    )
    .await;
    handle.like("aaaaaaaaaaa").await.unwrap();
    expect(
        &handle,
        "unlike",
        json!({"video_id": "aaaaaaaaaaa"}),
        json!({}),
    )
    .await;
    handle.unlike("aaaaaaaaaaa").await.unwrap();
    let videos = vec!["aaaaaaaaaaa".to_owned()];
    expect(
        &handle,
        "playlist.create",
        json!({"title": "Synthetic", "video_ids": videos}),
        json!({"playlist_id": "PLfake"}),
    )
    .await;
    assert_eq!(
        handle.playlist_create("Synthetic", &videos).await.unwrap(),
        "PLfake"
    );
    for malformed in [json!({}), json!({"playlist_id": 42})] {
        expect(
            &handle,
            "playlist.create",
            json!({"title": "Synthetic", "video_ids": []}),
            malformed,
        )
        .await;
        assert!(matches!(
            handle.playlist_create("Synthetic", &[]).await,
            Err(BridgeError::Protocol(_))
        ));
    }
    expect(
        &handle,
        "playlist.add",
        json!({"playlist_id": "PLfake", "video_ids": videos}),
        json!({}),
    )
    .await;
    handle.playlist_add("PLfake", &videos, false).await.unwrap();
    expect(
        &handle,
        "playlist.add",
        json!({"playlist_id": "PLfake", "video_ids": videos, "allow_duplicates": true}),
        json!({}),
    )
    .await;
    handle.playlist_add("PLfake", &videos, true).await.unwrap();
    expect(&handle, "playlist.remove", json!({"playlist_id": "PLfake", "entries": [{"video_id": "aaaaaaaaaaa", "set_video_id": "chosen-duplicate"}]}), json!({})).await;
    handle
        .playlist_remove(
            "PLfake",
            &[("aaaaaaaaaaa".into(), "chosen-duplicate".into())],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn rejected_first_session_is_not_retained() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    assert!(bridge.set_session(jar(6)).await.is_err());
    assert_eq!(bridge.current_session(), None);
    let _ = bridge
        .call::<Value>("crash", json!({}), DEFAULT_TIMEOUT)
        .await;
    eventually_installed(&bridge, 0).await;
}

#[tokio::test]
async fn failed_clear_still_signs_out() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    bridge
        .call::<Value>("fail-next-clear", json!({}), DEFAULT_TIMEOUT)
        .await
        .unwrap();
    assert!(bridge.clear_session().await.is_err());
    assert_eq!(bridge.current_session(), None);
    eventually_installed(&bridge, 0).await;
}

#[tokio::test]
async fn clear_supersedes_a_pending_replacement() {
    let bridge = start_ready(config("fake-bridge-replacement.mjs")).await;
    bridge.set_session(jar(2)).await.unwrap();
    let pending = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.set_session(jar(7)).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(bridge.current_session(), Some(jar(7)));
    bridge.clear_session().await.unwrap();
    assert!(pending.await.unwrap().is_err());
    assert_eq!(bridge.current_session(), None);
    eventually_installed(&bridge, 0).await;
    bridge.set_session(jar(3)).await.unwrap();
    eventually_installed(&bridge, 3).await;
}
