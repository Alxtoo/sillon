use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use ytm_app::extensions::{Extensions, ExtensionsPort};
use ytm_core::bridge::{BridgeConfig, BridgeHandle};
use ytm_core::models::{HistoryReport, ResolvedStream, Track};
use ytm_extensions::Action;
use ytm_extensions::manifest::{Capability, Consent, Preferences};
use ytm_player::{
    Command, Deps, Engine, History, PlayerEvent, QueueSnapshot, QueueStore, Radio, ShuffleMode,
    Streams, spawn_controller,
};
use ytm_stream::ResolveError;

const SCRATCH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../target/extension-fixtures"
);
struct Fake(broadcast::Sender<PlayerEvent>);
impl Engine for Fake {
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.0.subscribe()
    }
    fn load(&self, _: &ResolvedStream, _: f64, _: bool) -> Result<i64, String> {
        panic!("no audio")
    }
    fn set_next(&self, _: &ResolvedStream) -> Result<i64, String> {
        panic!("no audio")
    }
    fn clear_next(&self) -> Result<(), String> {
        Ok(())
    }
    fn set_paused(&self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn seek(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn stop(&self) -> Result<(), String> {
        Ok(())
    }
}
impl Streams for Fake {
    async fn resolve(&self, _: &str) -> Result<ResolvedStream, ResolveError> {
        std::future::pending().await
    }
    async fn recover(&self, _: &str) -> Result<ResolvedStream, ResolveError> {
        std::future::pending().await
    }
}
impl Radio for Fake {
    async fn up_next(&self, _: &str) -> Result<Vec<Track>, String> {
        Ok(vec![])
    }
}
impl History for Fake {
    async fn report(&self, _: &str, _: HistoryReport) {}
}
impl QueueStore for Fake {
    fn load(&self) -> Option<QueueSnapshot> {
        None
    }
    fn save(&self, _: &QueueSnapshot) {}
}

async fn queue_reply_after_readiness(
    initial_session: Option<u64>,
    preload: bool,
) -> serde_json::Value {
    std::fs::create_dir_all(SCRATCH).unwrap();
    let tmp = tempfile::tempdir_in(SCRATCH).unwrap();
    let root = tmp.path().join("extensions");
    let folder = root.join("fake-ext");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(
        env!("CARGO_BIN_EXE_fake-extension"),
        folder.join("fake.exe"),
    )
    .unwrap();
    std::fs::write(folder.join("extension.toml"), "id='fake-ext'\nname='Fake'\nversion='1'\napi_version=1\ncommand='fake.exe'\nargs=['snapshot']\ncapabilities=['read.queue','events.track']\n").unwrap();
    let fake = Arc::new(Fake(broadcast::channel(32).0));
    let controller = spawn_controller(Deps {
        engine: fake.clone(),
        streams: fake.clone(),
        radio: fake.clone(),
        history: fake.clone(),
        store: fake,
        play_log: Arc::new(()),
        seed: 1,
        shuffle_mode: ShuffleMode::Random,
        autoplay: false,
    });
    let bridge = BridgeHandle::start(BridgeConfig::new(
        tmp.path().join("does-not-exist.exe"),
        tmp.path().join("unused.mjs"),
    ));
    let (session, scope) = watch::channel(initial_session);
    let prefs: Preferences = [(
        "fake-ext".into(),
        Consent {
            enabled: true,
            capabilities: [Capability::ReadQueue, Capability::Track].into(),
        },
    )]
    .into();
    let play = || Command::PlayNow {
        tracks: vec![Track {
            video_id: "fake_ID-001".into(),
            title: "Synthetic restored queue".into(),
            artists: vec![],
            album: None,
            duration_s: Some(10),
            thumbnail: None,
        }],
        start: 0,
        start_secs: 0.,
    };
    let mut observed = controller.subscribe();
    if preload {
        controller.send(play());
        controller.sync().await;
    }
    let extension = Extensions::start(
        root,
        tmp.path().join("unused-node.exe"),
        prefs,
        controller.clone(),
        bridge,
        scope,
    );
    if !preload {
        controller.send(play());
        controller.sync().await;
    }
    let queued = tokio::time::timeout(Duration::from_secs(1), observed.recv())
        .await
        .unwrap()
        .unwrap();
    println!("controller_before_readiness={queued:?}");
    if initial_session.is_none() {
        extension.window_shown();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !folder.join("process.pid").exists(),
        "signed-out or hidden app must not start extensions"
    );
    session.send_replace(Some(1));
    extension.window_shown();
    let mut rx = extension.state();
    tokio::time::timeout(
        Duration::from_secs(8),
        rx.wait_for(|s| s.rows.first().is_some_and(|r| r.status == "Running")),
    )
    .await
    .unwrap()
    .unwrap();
    let values = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let wire = std::fs::read_to_string(folder.join("wire.jsonl")).unwrap_or_default();
            let values: Vec<serde_json::Value> = wire
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .filter(|v: &serde_json::Value| v.get("result").is_some())
                .collect();
            if values.len() == 2 {
                break values;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    extension.finish().await;
    controller.shutdown().await;
    println!("extension_queue_reply={}", values[0]);
    serde_json::json!(values)
}

#[tokio::test]
async fn queue_populated_before_window_readiness_is_available_after_start() {
    let reply = queue_reply_after_readiness(Some(1), false).await;
    assert_eq!(reply[1]["result"]["video_id"], "fake_ID-001");
    assert_eq!(reply[0]["result"][0]["video_id"], "fake_ID-001");
}

#[tokio::test]
async fn queue_populated_before_session_readiness_is_available_after_start() {
    let reply = queue_reply_after_readiness(None, false).await;
    assert_eq!(reply[1]["result"]["video_id"], "fake_ID-001");
    assert_eq!(
        reply[0]["result"][0]["video_id"], "fake_ID-001",
        "existing queue was discarded before session became ready"
    );
}

#[tokio::test]
async fn state_existing_before_adapter_subscription_is_refreshed() {
    let reply = queue_reply_after_readiness(Some(1), true).await;
    assert_eq!(reply[0]["result"][0]["video_id"], "fake_ID-001");
    assert_eq!(reply[1]["result"]["video_id"], "fake_ID-001");
}

async fn until(check: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

// R57-4: port of the reviewer's delayed-shutdown/account-change reproduction.
async fn queued_events_across_session_change(rescan: bool) {
    std::fs::create_dir_all(SCRATCH).unwrap();
    let tmp = tempfile::tempdir_in(SCRATCH).unwrap();
    let root = tmp.path().join("extensions");
    let folder = root.join("fake-ext");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(
        env!("CARGO_BIN_EXE_fake-extension"),
        folder.join("fake.exe"),
    )
    .unwrap();
    std::fs::write(folder.join("extension.toml"), "id='fake-ext'\nname='Fake'\nversion='1'\napi_version=1\ncommand='fake.exe'\nargs=['transition']\ncapabilities=['read.queue','events.track']\n").unwrap();
    let fake = Arc::new(Fake(broadcast::channel(32).0));
    let controller = spawn_controller(Deps {
        engine: fake.clone(),
        streams: fake.clone(),
        radio: fake.clone(),
        history: fake.clone(),
        store: fake,
        play_log: Arc::new(()),
        seed: 1,
        shuffle_mode: ShuffleMode::Random,
        autoplay: false,
    });
    let bridge = BridgeHandle::start(BridgeConfig::new(
        tmp.path().join("does-not-exist.exe"),
        tmp.path().join("unused.mjs"),
    ));
    let (session, scope) = watch::channel(Some(1));
    let extension = Extensions::start(
        root,
        tmp.path().join("unused-node.exe"),
        [(
            "fake-ext".into(),
            Consent {
                enabled: true,
                capabilities: [Capability::ReadQueue, Capability::Track].into(),
            },
        )]
        .into(),
        controller.clone(),
        bridge,
        scope,
    );
    let play = |id: &str, title: &str| Command::PlayNow {
        tracks: vec![Track {
            video_id: id.into(),
            title: title.into(),
            artists: vec![],
            album: None,
            duration_s: Some(10),
            thumbnail: None,
        }],
        start: 0,
        start_secs: 0.,
    };
    extension.window_shown();
    until(|| std::fs::read_to_string(folder.join("process.pid")).is_ok_and(|p| !p.is_empty()))
        .await;
    let first = std::fs::read_to_string(folder.join("process.pid")).unwrap();
    let wire = |pid: &str| {
        std::fs::read_to_string(folder.join(format!("wire-{pid}.jsonl"))).unwrap_or_default()
    };
    until(|| wire(&first).matches("\"result\"").count() >= 2).await;
    if rescan {
        extension.action(Action::Rescan);
        until(|| folder.join(format!("shutdown-{first}")).exists()).await;
    }
    controller.send(play("fake_ID-001", "old-session-canary"));
    controller.sync().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    session.send_replace(None);
    if rescan {
        tokio::time::sleep(Duration::from_millis(50)).await;
    } else {
        until(|| folder.join(format!("shutdown-{first}")).exists()).await;
    }
    controller.send(play("fake_ID-002", "new-session-current"));
    controller.sync().await;
    session.send_replace(Some(2));
    until(|| {
        std::fs::read_to_string(folder.join("process.pid"))
            .is_ok_and(|p| !p.is_empty() && p != first)
    })
    .await;
    let second = std::fs::read_to_string(folder.join("process.pid")).unwrap();
    until(|| wire(&second).matches("\"result\"").count() >= 2).await;
    // A fresh notification is a delivery barrier and a positive control for event fan-out.
    controller.send(play("fake_ID-003", "new-session-event"));
    controller.sync().await;
    until(|| wire(&second).contains("new-session-event")).await;
    let received = wire(&second);
    extension.finish().await;
    controller.shutdown().await;
    println!("old_pid={first}; new_pid={second}; new_child_wire={received}");
    let values: Vec<serde_json::Value> = received
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        values
            .iter()
            .any(|v| v["id"] == 0 && v["result"][0]["title"] == "new-session-current")
    );
    assert!(
        values
            .iter()
            .any(|v| v["id"] == 1 && v["result"]["title"] == "new-session-current")
    );
    assert!(
        values
            .iter()
            .any(|v| v["method"] == "track.changed" && v["params"]["title"] == "new-session-event")
    );
    assert!(
        !received.contains("old-session-canary"),
        "old session event reached the new session worker"
    );
}

#[tokio::test]
async fn old_session_queued_events_cannot_reach_a_new_session_worker() {
    queued_events_across_session_change(true).await;
}

#[tokio::test]
async fn plain_suspend_resume_does_not_deliver_old_session_events() {
    queued_events_across_session_change(false).await;
}
