//! Real session/controller/writer wiring with an offline NDJSON bridge and inert engine.
use super::*;
use crate::listening_history::{ListeningHistory, WAITING, account_key};
use ytm_core::models::{ResolvedStream, Track};
use ytm_player::{Engine, PlayerEvent, Streams};

struct Inert(broadcast::Sender<PlayerEvent>);
impl Engine for Inert {
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.0.subscribe()
    }
    fn load(&self, _: &ResolvedStream, _: f64, _: bool) -> Result<i64, String> {
        unreachable!()
    }
    fn set_next(&self, _: &ResolvedStream) -> Result<i64, String> {
        unreachable!()
    }
    fn clear_next(&self) -> Result<(), String> {
        Ok(())
    }
    fn set_paused(&self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn seek(&self, _: f64) -> Result<(), String> {
        unreachable!()
    }
    fn stop(&self) -> Result<(), String> {
        Ok(())
    }
}
impl Streams for Inert {
    async fn resolve(&self, _: &str) -> Result<ResolvedStream, ytm_stream::ResolveError> {
        unreachable!()
    }
    async fn recover(&self, _: &str) -> Result<ResolvedStream, ytm_stream::ResolveError> {
        unreachable!()
    }
}
fn controller(bridge: &BridgeHandle, history: Arc<ListeningHistory>) -> ControllerHandle {
    let inert = Arc::new(Inert(broadcast::channel(16).0));
    spawn_controller(Deps {
        engine: inert.clone(),
        streams: inert,
        radio: Arc::new(bridge.clone()),
        history: Arc::new(bridge.clone()),
        store: Arc::new(DbQueueStore::new(Arc::new(Db::open_in_memory().unwrap()))),
        play_log: history,
        seed: 1,
        shuffle_mode: Default::default(),
        autoplay: false,
    })
}
fn jar(count: usize) -> CookieJar {
    CookieJar::new(
        (0..count)
            .map(|i| ytm_core::session::Cookie {
                name: if i == 0 {
                    "SAPISID".into()
                } else {
                    format!("C{i}")
                },
                value: "fake-sapisid".into(),
                domain: "youtube.com".into(),
                include_subdomains: true,
                path: "/".into(),
                expires: None,
                secure: true,
                http_only: false,
            })
            .collect(),
    )
}
async fn setup(
    path: &std::path::Path,
) -> (SessionManager, Arc<ListeningHistory>, ControllerHandle) {
    let bridge = BridgeHandle::start(BridgeConfig::new(
        "node".into(),
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../core/tests/fixtures/fake-bridge-replacement.mjs"),
    ));
    let mut status = bridge.status();
    tokio::time::timeout(
        Duration::from_secs(30),
        status.wait_for(|s| matches!(s, ytm_core::bridge::BridgeStatus::Ready)),
    )
    .await
    .unwrap()
    .unwrap();
    let cache = PageCache::new(Arc::new(Db::open_in_memory().unwrap()), "none");
    let session = SessionManager::start(
        bridge.clone(),
        SessionStore::new(path.join("session.bin")),
        cache,
    );
    let history = ListeningHistory::start(path.join("history.db"));
    let ctl = controller(&bridge, history.clone());
    session.attach_history(history.clone(), ctl.clone()).await;
    (session, history, ctl)
}
#[tokio::test]
async fn history_saved_session_signin_offline_switch_signout_and_cached_restart() {
    use ytm_core::history::{HistoryDb, Play};
    let dir = tempfile::tempdir().unwrap();
    let id = SessionStore::new(dir.path().join("session.bin"))
        .save(&jar(2))
        .unwrap();
    let track = Track {
        video_id: "fake-video".into(),
        title: "Synthetic".into(),
        artists: vec![],
        album: None,
        duration_s: Some(200),
        thumbnail: None,
    };
    {
        let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        db.insert(Some(id), &Play::start(&track, false, 100))
            .unwrap();
    }
    let (s, h, c) = setup(dir.path()).await;
    s.ensure_session().await.unwrap();
    let session = h.status().borrow().session;
    resolve_history_once(s.state.clone(), session).await;
    let a = account_key(&format!("{}||", "a".repeat(22)));
    assert_eq!(h.status().borrow().account.as_deref(), Some(a.as_str()));
    tokio::time::timeout(
        Duration::from_secs(5),
        h.status().wait_for(|s| s.text.starts_with("1 play since ")),
    )
    .await
    .unwrap()
    .unwrap();
    c.shutdown().await;
    assert!(h.finish().await);
    s.finish().await;
    let (s, h, c) = setup(dir.path()).await;
    s.ensure_session().await.unwrap();
    let session = h.status().borrow().session;
    resolve_history_once(s.state.clone(), session).await;
    assert_eq!(h.status().borrow().account.as_deref(), Some(a.as_str()));
    let calls: u64 = s
        .state
        .bridge
        .call(
            "account.calls",
            serde_json::json!({}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(calls, 0, "cached startup must not resolve identity");
    s.sign_in(jar(3)).await.unwrap();
    let session = h.status().borrow().session;
    resolve_history_once(s.state.clone(), session).await;
    let b = account_key(&format!("{}||", "b".repeat(22)));
    assert_eq!(h.status().borrow().account.as_deref(), Some(b.as_str()));
    tokio::time::timeout(
        Duration::from_secs(5),
        h.status().wait_for(|s| s.text == "No plays recorded yet"),
    )
    .await
    .unwrap()
    .unwrap();
    s.sign_in(jar(5)).await.unwrap();
    let session = h.status().borrow().session;
    resolve_history_once(s.state.clone(), session).await;
    assert_eq!(h.status().borrow().text, WAITING);
    let pending = h.status().borrow().session.unwrap();
    s.sign_out().await.unwrap();
    assert!(s.state.slot.lock().await.history_stop.is_none());
    assert_eq!(h.status().borrow().account.as_deref(), Some("signed-out"));
    c.shutdown().await;
    assert!(h.finish().await);
    s.finish().await;
    let db = HistoryDb::open_read_only(&dir.path().join("history.db")).unwrap();
    assert_eq!(db.summary(Some(id)).unwrap().plays, 1);
    assert_eq!(
        db.account(Some(pending)).unwrap(),
        format!("pending:{pending}")
    );
}

#[tokio::test]
async fn history_identity_request_does_not_lock_session_or_accept_late_old_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (s, h, c) = setup(dir.path()).await;
    let bridge = s.state.bridge.clone();
    bridge
        .call::<serde_json::Value>(
            "account.hold",
            serde_json::json!({}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    let mut events = bridge.subscribe();
    s.sign_in(jar(2)).await.unwrap();
    let old = h.status().borrow().session.unwrap();
    let resolving = tokio::spawn(resolve_history_once(s.state.clone(), Some(old)));
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut pending = 0;
        while pending < 2 {
            if let Ok(BridgeEvent::Log { message, .. }) = events.recv().await
                && message == "identity pending"
            {
                pending += 1;
            }
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), s.signed_in())
            .await
            .unwrap()
    );
    tokio::time::timeout(Duration::from_secs(2), s.sign_in(jar(3)))
        .await
        .unwrap()
        .unwrap();
    bridge
        .call::<serde_json::Value>(
            "account.release",
            serde_json::json!({}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    resolving.await.unwrap();
    let session = h.status().borrow().session;
    resolve_history_once(s.state.clone(), session).await;
    let b = account_key(&format!("{}||", "b".repeat(22)));
    assert_eq!(h.status().borrow().account.as_deref(), Some(b.as_str()));
    c.shutdown().await;
    assert!(h.finish().await);
    s.finish().await;
    let db = ytm_core::history::HistoryDb::open_read_only(&dir.path().join("history.db")).unwrap();
    assert_eq!(db.account(Some(old)).unwrap(), format!("pending:{old}"));
}

#[tokio::test]
async fn history_attached_before_session_application_resolves_without_manual_retry() {
    let dir = tempfile::tempdir().unwrap();
    SessionStore::new(dir.path().join("session.bin"))
        .save(&jar(2))
        .unwrap();
    let (s, h, c) = setup(dir.path()).await;
    assert!(s.state.bridge.current_session().is_none());
    assert_eq!(h.status().borrow().text, WAITING);
    s.ensure_session().await.unwrap();
    let mut status = h.status();
    tokio::time::timeout(
        Duration::from_secs(5),
        status.wait_for(|v| {
            v.account
                .as_deref()
                .is_some_and(|a| !a.starts_with("pending:"))
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        status.borrow().account.as_deref(),
        Some(account_key(&format!("{}||", "a".repeat(22))).as_str())
    );
    s.finish().await;
    c.shutdown().await;
    assert!(h.finish().await);
}

#[tokio::test(start_paused = true)]
async fn history_retry_deadlines_are_bounded_and_cancelled_by_scope_changes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (ready, rx) = tokio::sync::watch::channel(None);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(retry_identity(rx, Some(1), stopped, move || {
        let n = observed.fetch_add(1, Ordering::SeqCst);
        std::future::ready(if n == 0 {
            IdentityAttempt::NotReady
        } else {
            IdentityAttempt::Retry
        })
    }));
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::advance(Duration::from_secs(1000)).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "no request before session applied"
    );
    ready.send_replace(Some(1));
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for (delay, expected) in [(30, 3), (120, 4), (600, 5)] {
        tokio::time::advance(Duration::from_secs(delay - 1)).await;
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), expected - 1);
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), expected);
    }
    task.await.unwrap();
    drop(stop);
    tokio::time::advance(Duration::from_secs(3600)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    for scope in [None, Some(2)] {
        let observed = calls.clone();
        let (stop, stopped) = oneshot::channel();
        let mut slot = Persistence {
            history_stop: Some(stop),
            ..Default::default()
        };
        let task = tokio::spawn(retry_identity(
            ready.subscribe(),
            Some(1),
            stopped,
            move || {
                observed.fetch_add(1, Ordering::SeqCst);
                std::future::ready(IdentityAttempt::Retry)
            },
        ));
        tokio::task::yield_now().await;
        let before = calls.load(Ordering::SeqCst);
        slot.id = scope;
        cancel_history(&mut slot);
        task.await.unwrap();
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert_eq!(calls.load(Ordering::SeqCst), before);
    }
}

#[derive(Clone, Default)]
struct IdentityLogs(Arc<std::sync::Mutex<Vec<String>>>);
impl tracing::Subscriber for IdentityLogs {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(String);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push_str(&format!(" {}={value:?}", field.name()));
            }
        }
        if event.metadata().target() == "ytm_app::listening_history" {
            assert_eq!(*event.metadata().level(), tracing::Level::INFO);
            let mut fields = Fields(String::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0);
        }
    }
}

#[tokio::test]
async fn history_identity_outcome_logs_are_complete_and_private() {
    use tracing::instrument::WithSubscriber;
    let logs = IdentityLogs::default();
    let dir = tempfile::tempdir().unwrap();
    let id = SessionStore::new(dir.path().join("session.bin"))
        .save(&jar(2))
        .unwrap();
    let (s, h, c) = setup(dir.path()).await;
    cancel_history(&mut *s.state.slot.lock().await);
    resolve_history_once(s.state.clone(), None)
        .with_subscriber(logs.clone())
        .await;
    resolve_history_once(s.state.clone(), Some(id.wrapping_add(1)))
        .with_subscriber(logs.clone())
        .await;
    resolve_history_once(s.state.clone(), Some(id))
        .with_subscriber(logs.clone())
        .await;
    s.ensure_session().await.unwrap();
    for outcome in [
        "request_failed",
        "no_identity",
        "ambiguous",
        "session_changed",
    ] {
        s.state
            .bridge
            .call::<serde_json::Value>(
                "account.outcome",
                serde_json::json!({"outcome":outcome}),
                Duration::from_secs(2),
            )
            .await
            .unwrap();
        resolve_history_once(s.state.clone(), Some(id))
            .with_subscriber(logs.clone())
            .await;
        assert_eq!(h.status().borrow().text, WAITING);
    }
    s.state
        .bridge
        .call::<serde_json::Value>(
            "account.outcome",
            serde_json::json!({"outcome":null}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    resolve_history_once(s.state.clone(), Some(id))
        .with_subscriber(logs.clone())
        .await;
    resolve_history_once(s.state.clone(), Some(id))
        .with_subscriber(logs.clone())
        .await;
    let lines = logs.0.lock().unwrap().clone();
    for outcome in [
        "not_signed_in",
        "session_changed",
        "session_not_ready",
        "request_failed",
        "no_identity",
        "ambiguous{2}",
        "resolved",
        "cached",
    ] {
        assert!(
            lines
                .iter()
                .any(|l| l.contains(&format!("outcome={outcome:?}"))),
            "missing {outcome}: {lines:?}"
        );
    }
    let raw = format!("{}||", "a".repeat(22));
    assert!(!lines.join("\n").contains(&raw));
    assert!(!lines.join("\n").contains(&account_key(&raw)));
    s.finish().await;
    c.shutdown().await;
    assert!(h.finish().await);
}
