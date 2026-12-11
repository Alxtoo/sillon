#[cfg(test)]
mod tests {
    use crate::{
        services::SignInError,
        settings::Settings,
        vm::{
            model::{AppModel, UiCommand, UiUpdate},
            pages::PageData,
            ports::{AccountPort, BrowsePort, PlayerPort, UiSink},
        },
    };
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::Duration;
    use tokio::sync::{broadcast, watch};
    use ytm_core::{
        bridge::{BridgeError, BridgeStatus},
        browse::*,
        browse_service::{BrowseError, PageRequest},
        models::Track,
        session::CookieJar,
    };
    use ytm_player::{AudioDevice, Command, PlaybackEvent, PlaybackStatus, QueueItem, QueueView};

    struct Browse;
    impl BrowsePort for Browse {
        fn cached_page(&self, _: &PageRequest) -> Option<(PageData, i64)> {
            None
        }
        async fn fetch_page(&self, _: &PageRequest) -> Result<PageData, BrowseError> {
            Err(BrowseError::SignedOut)
        }
        async fn search_page(
            &self,
            _: &str,
            _: Option<SearchFilter>,
        ) -> Result<PageData, BrowseError> {
            Err(BrowseError::SignedOut)
        }
        async fn suggestions_for(&self, _: &str) -> Result<Suggestions, BrowseError> {
            Err(BrowseError::SignedOut)
        }
        async fn more_page(&self, _: &str) -> Result<MorePage, BrowseError> {
            Err(BrowseError::SignedOut)
        }
        async fn set_like(&self, _: &str, _: bool) -> Result<(), BrowseError> {
            Ok(())
        }
        async fn track_like_status(&self, _: &str) -> Result<Option<LikeStatus>, BrowseError> {
            Ok(None)
        }
        async fn add_to_playlist(&self, _: &str, _: &str, _: bool) -> Result<(), BrowseError> {
            Ok(())
        }
        async fn remove_from_playlist(&self, _: &str, _: &str, _: &str) -> Result<(), BrowseError> {
            Ok(())
        }
        async fn create_playlist(&self, _: &str, _: &str) -> Result<String, BrowseError> {
            Ok("synthetic".into())
        }
    }
    struct Account(watch::Sender<BridgeStatus>);
    impl AccountPort for Account {
        async fn signed_in(&self) -> bool {
            true
        }
        async fn ensure_session(&self) -> Result<bool, BridgeError> {
            Ok(true)
        }
        async fn sign_in(&self, _: CookieJar) -> Result<(), SignInError> {
            Ok(())
        }
        async fn sign_out(&self) -> Result<(), String> {
            Ok(())
        }
        async fn login_window(&self) -> Result<Option<CookieJar>, String> {
            Ok(None)
        }
        fn cancel_login(&self) {}
        fn bridge_status(&self) -> watch::Receiver<BridgeStatus> {
            self.0.subscribe()
        }
    }
    #[derive(Debug, Clone)]
    enum Record {
        Account(u64),
        Ready(u64),
        Now(String),
        Queue(Vec<String>),
        Settings(String),
        Toast(String),
    }
    struct Sink {
        records: Mutex<Vec<Record>>,
        fence: bool,
    }
    impl UiSink for Sink {
        fn send(&self, u: UiUpdate) {
            let r = match u {
                UiUpdate::Now(n) => Some(Record::Now(n.title)),
                UiUpdate::Toast(Some(t)) => Some(Record::Toast(t)),
                UiUpdate::Settings(s) => Some(Record::Settings(s.history_text)),
                UiUpdate::Queue { rows, .. } => {
                    Some(Record::Queue(rows.into_iter().map(|r| r.title).collect()))
                }
                _ => None,
            };
            if let Some(r) = r {
                self.records.lock().unwrap().push(r);
            }
        }
        fn account_changed(&self, e: u64) {
            self.records.lock().unwrap().push(Record::Account(e));
        }
        fn fences_playback_metadata(&self) -> bool {
            self.fence
        }
        fn playback_ready(&self, e: u64) {
            self.records.lock().unwrap().push(Record::Ready(e));
        }
    }
    fn item(id: u64, title: &str) -> QueueItem {
        QueueItem {
            entry: id,
            suggested: false,
            dj: false,
            track: Track {
                video_id: format!("p11{id:08}"),
                title: title.into(),
                artists: vec![],
                album: None,
                duration_s: Some(60),
                thumbnail: None,
            },
        }
    }
    #[derive(Clone, Copy)]
    enum BoundaryCase {
        Overlap,
        PreNotice,
        LagBefore,
        LostMarker,
        PerpetualOverload,
        DelayedReply,
    }

    struct Player {
        events: broadcast::Sender<PlaybackEvent>,
        flood: usize,
        drop_first_sync: AtomicBool,
        syncs: AtomicUsize,
        title: Mutex<String>,
        hang: AtomicBool,
        held: Mutex<Vec<tokio::sync::oneshot::Sender<()>>>,
        boundary: Mutex<Option<BoundaryCase>>,
        delayed: Mutex<
            Option<(
                tokio::sync::oneshot::Sender<ytm_player::controller::PlaybackSnapshot>,
                ytm_player::controller::PlaybackSnapshot,
            )>,
        >,
    }
    impl Player {
        fn emit(&self, e: PlaybackEvent) {
            let _ = self.events.send(e);
        }
        fn notice(&self, context: &'static str) {
            self.emit(PlaybackEvent::Notice(ytm_player::Notice::Error {
                context,
                message: "synthetic boundary probe".into(),
            }));
        }
        fn snapshot(
            &self,
            token: Option<u64>,
            reply: tokio::sync::oneshot::Sender<ytm_player::controller::PlaybackSnapshot>,
        ) {
            let case = {
                let mut boundary = self.boundary.lock().unwrap();
                let case = *boundary;
                if !matches!(case, Some(BoundaryCase::PerpetualOverload)) {
                    *boundary = None;
                }
                case
            };
            if matches!(case, Some(BoundaryCase::LagBefore)) {
                self.notice("overwritten");
                for i in 0..300 {
                    self.emit(PlaybackEvent::Position { secs: i as f64 });
                }
            }
            if matches!(
                case,
                Some(BoundaryCase::PreNotice | BoundaryCase::LagBefore)
            ) {
                self.notice("before boundary");
            }
            let title = self.title.lock().unwrap().clone();
            let song = item(if title == "After snapshot" { 3 } else { 1 }, &title);
            if let Some(token) = token {
                self.emit(PlaybackEvent::SnapshotBoundary(token));
            }
            let snapshot = ytm_player::controller::PlaybackSnapshot {
                queue: QueueView {
                    items: vec![song.clone(), item(2, &format!("{title} upcoming"))],
                    current: Some(0),
                    repeat: Default::default(),
                    shuffled: false,
                },
                track: Some(song),
                events: self.events.subscribe(),
            };
            if matches!(case, Some(BoundaryCase::DelayedReply)) {
                *self.delayed.lock().unwrap() = Some((reply, snapshot));
            } else {
                let _ = reply.send(snapshot);
            }

            // Match the real controller: send A's reply before emitting B and its Notice.
            if let Some(case) = case {
                if matches!(
                    case,
                    BoundaryCase::LostMarker | BoundaryCase::PerpetualOverload
                ) {
                    for i in 0..300 {
                        self.emit(PlaybackEvent::Position { secs: i as f64 });
                    }
                }
                *self.title.lock().unwrap() = "After snapshot".into();
                let song = item(3, "After snapshot");
                self.emit(PlaybackEvent::QueueChanged(QueueView {
                    items: vec![song.clone(), item(4, "After snapshot upcoming")],
                    current: Some(0),
                    repeat: Default::default(),
                    shuffled: false,
                }));
                self.emit(PlaybackEvent::TrackChanged(Some(song)));
                self.notice("after boundary");
            }
        }
        fn state(&self, title: &str) {
            *self.title.lock().unwrap() = title.into();
            let song = item(1, title);
            self.emit(PlaybackEvent::QueueChanged(QueueView {
                items: vec![song.clone(), item(2, &format!("{title} upcoming"))],
                current: Some(0),
                repeat: Default::default(),
                shuffled: false,
            }));
            self.emit(PlaybackEvent::TrackChanged(Some(song)));
            self.emit(PlaybackEvent::State(PlaybackStatus::Paused));
        }
    }
    impl PlayerPort for Player {
        fn send(&self, c: Command) {
            match c {
                Command::Restore => self.state("Old account"),
                Command::Next => {
                    self.state("New action");
                    for i in 0..self.flood {
                        self.emit(PlaybackEvent::Position { secs: i as f64 });
                    }
                }
                Command::Sync(ack) => {
                    self.syncs.fetch_add(1, Ordering::SeqCst);
                    if self.hang.swap(false, Ordering::SeqCst) {
                        self.held.lock().unwrap().push(ack);
                    } else if !self.drop_first_sync.swap(false, Ordering::SeqCst) {
                        let _ = ack.send(());
                    }
                }
                Command::Snapshot(reply) => self.snapshot(None, reply),
                Command::SnapshotWithBoundary { token, reply } => self.snapshot(Some(token), reply),
                _ => {}
            }
        }
        fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent> {
            self.events.subscribe()
        }
        fn set_volume(&self, v: f64) {
            self.emit(PlaybackEvent::Volume(v));
        }
        fn set_mute(&self, m: bool) {
            self.emit(PlaybackEvent::Mute(m));
        }
        fn set_normalization(&self, _: bool) {}
        fn set_audio_studio(&self, _: ytm_player::StudioSettings) {}
        fn audio_studio_failed(&self) -> bool {
            false
        }
        fn audio_devices(&self) -> Vec<AudioDevice> {
            vec![]
        }
        fn set_audio_device(&self, _: &str) -> bool {
            true
        }
    }
    async fn wait(s: &Sink, p: impl Fn(&[Record]) -> bool) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if p(&s.records.lock().unwrap()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
    async fn probe(flood: usize, drop_sync: bool, fence: bool, hang: bool) -> (Vec<Record>, usize) {
        let player = Arc::new(Player {
            events: broadcast::channel(256).0,
            flood,
            drop_first_sync: AtomicBool::new(drop_sync),
            syncs: AtomicUsize::new(0),
            title: Mutex::default(),
            hang: AtomicBool::new(false),
            held: Mutex::default(),
            boundary: Mutex::default(),
            delayed: Mutex::default(),
        });
        player.hang.store(hang, Ordering::SeqCst);
        let sink = Arc::new(Sink {
            records: Mutex::default(),
            fence,
        });
        let (model, tx) = AppModel::new(
            Arc::new(Browse),
            player.clone(),
            Arc::new(Account(watch::channel(BridgeStatus::Ready).0)),
            sink.clone(),
            Settings::default(),
            None,
        );
        let task = tokio::spawn(model.run());
        wait(&sink, |r| {
            r.iter()
                .any(|e| matches!(e,Record::Now(t) if t=="Old account"))
        })
        .await;
        tx.send(UiCommand::SignOut).unwrap();
        wait(&sink, |r| r.iter().any(|e| matches!(e, Record::Account(1)))).await;
        tx.send(UiCommand::Next).unwrap();
        if drop_sync || hang {
            tokio::time::sleep(Duration::from_secs(6)).await;
            assert!(
                !sink
                    .records
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| matches!(e, Record::Ready(_)))
            );
            tx.send(UiCommand::Next).unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        } else if fence {
            wait(&sink, |r| r.iter().any(|e| matches!(e, Record::Ready(1)))).await;
        } else {
            wait(&sink, |r| {
                r.iter()
                    .any(|e| matches!(e,Record::Now(t) if t=="New action"))
            })
            .await;
        }
        drop(tx);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        let records = sink.records.lock().unwrap().clone();
        println!(
            "flood={flood}, drop_sync={drop_sync}, fence={fence}, syncs={}, records={records:?}",
            player.syncs.load(Ordering::SeqCst)
        );
        (records, player.syncs.load(Ordering::SeqCst))
    }
    #[tokio::test(start_paused = true)]
    async fn normal_acknowledgment_shows_new_action() {
        let (r, n) = probe(0, false, true, false).await;
        let ready = r
            .iter()
            .position(|e| matches!(e, Record::Ready(1)))
            .unwrap();
        assert!(
            r[ready + 1..]
                .iter()
                .any(|e| matches!(e,Record::Now(t) if t=="New action"))
        );
        assert!(
            r[ready + 1..]
                .iter()
                .any(|e| matches!(e,Record::Queue(q) if q==&["New action upcoming"]))
        );
        assert_eq!(n, 1);
    }
    #[tokio::test(start_paused = true)]
    async fn lagged_acknowledgment_must_not_reveal_old_metadata() {
        let (r, _) = probe(300, false, true, false).await;
        let ready = r
            .iter()
            .position(|e| matches!(e, Record::Ready(1)))
            .unwrap();
        assert!(
            !r[ready + 1..].iter().any(
                |e| matches!(e,Record::Queue(q) if q.iter().any(|t|t.contains("Old account")))
            )
        );
        assert!(
            !r[ready + 1..]
                .iter()
                .any(|e| matches!(e,Record::Now(t) if t=="Old account")),
            "ack revealed retained old metadata after new-action events were lost"
        );
    }
    #[tokio::test(start_paused = true)]
    async fn cancelled_sync_must_allow_acknowledgment_after_recovery() {
        let (r, n) = probe(0, true, true, false).await;
        assert!(
            r.iter().any(|e| matches!(e, Record::Ready(1))),
            "player accepted later action but fence never retried; syncs={n}"
        );
    }
    #[tokio::test(start_paused = true)]
    async fn default_sink_gets_no_sync_or_ready() {
        let (r, n) = probe(0, false, false, false).await;
        assert_eq!(n, 0);
        assert!(!r.iter().any(|e| matches!(e, Record::Ready(_))));
    }

    #[tokio::test(start_paused = true)]
    async fn timed_out_sync_must_allow_acknowledgment_after_recovery() {
        let (r, n) = probe(0, false, true, true).await;
        assert!(
            r.iter().any(|e| matches!(e, Record::Ready(1))),
            "never-resolved reply prevented retry; syncs={n}"
        );
        assert_eq!(n, 2);
    }
    #[tokio::test(start_paused = true)]
    async fn lag_without_account_fence_resynchronizes() {
        let (r, _) = probe(300, false, false, false).await;
        assert!(
            r.iter()
                .any(|e| matches!(e,Record::Now(t) if t=="New action"))
        );
    }

    async fn snapshot_boundary(fence: bool, case: BoundaryCase) -> Vec<Record> {
        let player = Arc::new(Player {
            events: broadcast::channel(256).0,
            flood: if fence { 0 } else { 300 },
            drop_first_sync: AtomicBool::new(false),
            syncs: AtomicUsize::new(0),
            title: Mutex::default(),
            hang: AtomicBool::new(false),
            held: Mutex::default(),
            boundary: Mutex::new(Some(case)),
            delayed: Mutex::default(),
        });
        let sink = Arc::new(Sink {
            records: Mutex::default(),
            fence,
        });
        let (model, tx) = AppModel::new(
            Arc::new(Browse),
            player.clone(),
            Arc::new(Account(watch::channel(BridgeStatus::Ready).0)),
            sink.clone(),
            Settings::default(),
            None,
        );
        let task = tokio::spawn(model.run());
        wait(&sink, |r| {
            r.iter()
                .any(|e| matches!(e, Record::Now(t) if t == "Old account"))
        })
        .await;
        if fence {
            tx.send(UiCommand::SignOut).unwrap();
            wait(&sink, |r| r.iter().any(|e| matches!(e, Record::Account(1)))).await;
        }
        sink.records.lock().unwrap().clear();
        tx.send(UiCommand::Next).unwrap();
        let mut early_b = false;
        if matches!(case, BoundaryCase::DelayedReply) {
            tokio::time::timeout(Duration::from_secs(3), async {
                while player.delayed.lock().unwrap().is_none() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            early_b = sink
                .records
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Record::Now(t) if t == "After snapshot"));
            let (reply, snapshot) = player.delayed.lock().unwrap().take().unwrap();
            reply.send(snapshot).unwrap();
        }
        wait(&sink, |r| {
            r.iter()
                .any(|e| matches!(e, Record::Toast(t) if t == "Playback problem (after boundary)."))
                && (!fence || r.iter().any(|e| matches!(e, Record::Ready(1))))
        })
        .await;
        // The fake sends the whole burst synchronously; let all ready work settle before joining.
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(tx);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        let records = sink.records.lock().unwrap().clone();
        println!("boundary fence={fence}: {records:?}");
        assert!(!early_b, "regular receiver crossed marker before reply");
        records
    }
    fn assert_boundary(r: &[Record]) {
        let b = r
            .iter()
            .position(|e| matches!(e, Record::Now(t) if t == "After snapshot"))
            .unwrap();
        assert!(
            r[..b]
                .iter()
                .any(|e| matches!(e, Record::Now(t) if t == "New action")),
            "snapshot A must precede B"
        );
        assert!(
            !r[b + 1..]
                .iter()
                .any(|e| matches!(e, Record::Now(t) if t == "New action")),
            "snapshot rolled B back to A"
        );
        assert_eq!(
            r.iter()
                .filter(|e| matches!(e, Record::Now(t) if t == "After snapshot"))
                .count(),
            1,
            "B must be applied once"
        );
        assert_eq!(
            r.iter()
                .filter(|e| matches!(e, Record::Queue(q) if q == &["After snapshot upcoming"]))
                .count(),
            1
        );
        assert_eq!(
            r.iter()
                .filter(
                    |e| matches!(e, Record::Toast(t) if t == "Playback problem (after boundary).")
                )
                .count(),
            1
        );
    }
    #[tokio::test(start_paused = true)]
    async fn gpui_reply_first_snapshot_boundary() {
        assert_boundary(&snapshot_boundary(true, BoundaryCase::Overlap).await);
    }
    #[tokio::test(start_paused = true)]
    async fn default_sink_reply_first_snapshot_boundary() {
        assert_boundary(&snapshot_boundary(false, BoundaryCase::Overlap).await);
    }
    #[tokio::test(start_paused = true)]
    async fn regular_receiver_stops_at_boundary_while_reply_is_pending() {
        assert_boundary(&snapshot_boundary(true, BoundaryCase::DelayedReply).await);
    }
    #[tokio::test(start_paused = true)]
    async fn pre_boundary_notice_is_consumed_once() {
        let r = snapshot_boundary(true, BoundaryCase::PreNotice).await;
        assert_boundary(&r);
        assert_eq!(
            r.iter()
                .filter(
                    |e| matches!(e, Record::Toast(t) if t == "Playback problem (before boundary).")
                )
                .count(),
            1
        );
    }
    #[tokio::test(start_paused = true)]
    async fn lag_while_draining_preserves_surviving_pre_boundary_notice() {
        let r = snapshot_boundary(true, BoundaryCase::LagBefore).await;
        assert_boundary(&r);
        assert_eq!(
            r.iter()
                .filter(
                    |e| matches!(e, Record::Toast(t) if t == "Playback problem (before boundary).")
                )
                .count(),
            1
        );
        assert!(
            !r.iter()
                .any(|e| matches!(e, Record::Toast(t) if t == "Playback problem (overwritten)."))
        );
    }
    #[tokio::test(start_paused = true)]
    async fn overwritten_boundary_retries_without_replaying_surviving_notice() {
        let r = snapshot_boundary(true, BoundaryCase::LostMarker).await;
        let b = r
            .iter()
            .position(|e| matches!(e, Record::Now(t) if t == "After snapshot"))
            .unwrap();
        assert!(
            !r[b + 1..]
                .iter()
                .any(|e| matches!(e, Record::Now(t) if t == "New action"))
        );
        assert_eq!(
            r.iter()
                .filter(
                    |e| matches!(e, Record::Toast(t) if t == "Playback problem (after boundary).")
                )
                .count(),
            1
        );
    }

    #[tokio::test(start_paused = true)]
    async fn perpetual_overload_is_rate_limited_and_never_ready() {
        let player = Arc::new(Player {
            events: broadcast::channel(256).0,
            flood: 0,
            drop_first_sync: AtomicBool::new(false),
            syncs: AtomicUsize::new(0),
            title: Mutex::default(),
            hang: AtomicBool::new(false),
            held: Mutex::default(),
            boundary: Mutex::new(Some(BoundaryCase::PerpetualOverload)),
            delayed: Mutex::default(),
        });
        let sink = Arc::new(Sink {
            records: Mutex::default(),
            fence: true,
        });
        let (model, tx) = AppModel::new(
            Arc::new(Browse),
            player.clone(),
            Arc::new(Account(watch::channel(BridgeStatus::Ready).0)),
            sink.clone(),
            Settings::default(),
            None,
        );
        let task = tokio::spawn(model.run());
        wait(&sink, |r| {
            r.iter()
                .any(|e| matches!(e, Record::Now(t) if t == "Old account"))
        })
        .await;
        tx.send(UiCommand::SignOut).unwrap();
        wait(&sink, |r| r.iter().any(|e| matches!(e, Record::Account(1)))).await;
        tx.send(UiCommand::Next).unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let attempts = player.syncs.load(Ordering::SeqCst);
        assert!(
            (2..=9).contains(&attempts),
            "unbounded attempts: {attempts}"
        );
        assert!(
            !sink
                .records
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Record::Ready(_)))
        );
        drop(tx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
    }

    struct History(
        watch::Sender<crate::listening_history::Status>,
        watch::Sender<u64>,
    );
    impl crate::vm::ports::ListeningHistoryPort for History {
        fn configure_index(&self, _: bool) {}
        fn refresh_index(&self) {}
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            watch::channel(Default::default()).1
        }
        fn changes(&self) -> watch::Receiver<u64> {
            self.1.subscribe()
        }
        fn status(&self) -> watch::Receiver<crate::listening_history::Status> {
            self.0.subscribe()
        }
        fn action(
            &self,
            _: Option<u64>,
            _: String,
            _: crate::listening_history::Action,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async {})
        }
    }
    struct SwitchingAccount {
        history: Arc<History>,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        status: watch::Sender<BridgeStatus>,
        fail: bool,
    }
    impl AccountPort for SwitchingAccount {
        async fn signed_in(&self) -> bool {
            true
        }
        async fn ensure_session(&self) -> Result<bool, BridgeError> {
            Ok(true)
        }
        async fn sign_in(&self, _: CookieJar) -> Result<(), SignInError> {
            // Live SessionManager likewise publishes history.scope before returning SignedIn.
            self.history
                .0
                .send_replace(crate::listening_history::Status {
                    session: Some(2),
                    account: Some("b".repeat(64)),
                    text: "NEW ACCOUNT HISTORY".into(),
                    available: true,
                });
            self.entered.notify_one();
            self.release.notified().await;
            if self.fail {
                self.history
                    .0
                    .send_replace(crate::listening_history::Status {
                        session: Some(1),
                        account: Some("a".repeat(64)),
                        text: "RESTORED ACCOUNT HISTORY".into(),
                        available: true,
                    });
                Err(SignInError::NotSignedIn)
            } else {
                Ok(())
            }
        }
        async fn sign_out(&self) -> Result<(), String> {
            Ok(())
        }
        async fn login_window(&self) -> Result<Option<CookieJar>, String> {
            Ok(Some(CookieJar::new(vec![])))
        }
        fn cancel_login(&self) {}
        fn bridge_status(&self) -> watch::Receiver<BridgeStatus> {
            self.status.subscribe()
        }
    }
    #[tokio::test(start_paused = true)]
    async fn pending_account_watch_must_not_publish_new_scope_before_invalidation() {
        watch_probe(false).await;
    }
    #[tokio::test(start_paused = true)]
    async fn failed_sign_in_replays_current_watch_state() {
        watch_probe(true).await;
    }
    async fn watch_probe(fail: bool) {
        let history = Arc::new(History(
            watch::channel(crate::listening_history::Status {
                session: Some(1),
                account: Some("a".repeat(64)),
                text: "OLD ACCOUNT HISTORY".into(),
                available: true,
            })
            .0,
            watch::channel(0).0,
        ));
        let account = Arc::new(SwitchingAccount {
            history: history.clone(),
            entered: Default::default(),
            release: Default::default(),
            status: watch::channel(BridgeStatus::Ready).0,
            fail,
        });
        let sink = Arc::new(Sink {
            records: Mutex::default(),
            fence: true,
        });
        let player = Arc::new(Player {
            events: broadcast::channel(256).0,
            flood: 0,
            drop_first_sync: AtomicBool::new(false),
            syncs: AtomicUsize::new(0),
            title: Mutex::default(),
            hang: AtomicBool::new(false),
            held: Mutex::default(),
            boundary: Mutex::default(),
            delayed: Mutex::default(),
        });
        let (model, tx) = AppModel::new(
            Arc::new(Browse),
            player,
            account.clone(),
            sink.clone(),
            Settings::default(),
            None,
        );
        let task = tokio::spawn(model.with_history(history).run());
        wait(&sink, |r| {
            r.iter()
                .any(|e| matches!(e,Record::Settings(t) if t=="OLD ACCOUNT HISTORY"))
        })
        .await;
        sink.records.lock().unwrap().clear();
        tx.send(UiCommand::SignIn).unwrap();
        tokio::time::timeout(Duration::from_secs(3), account.entered.notified())
            .await
            .unwrap();
        account.release.notify_one();
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(tx);
        tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        let r = sink.records.lock().unwrap().clone();
        println!("account watch stream: {r:?}");
        if fail {
            assert!(!r.iter().any(|e| matches!(e, Record::Account(_))));
            assert!(
                !r.iter()
                    .any(|e| matches!(e,Record::Settings(t) if t=="NEW ACCOUNT HISTORY"))
            );
            assert_eq!(
                r.iter()
                    .filter(|e| matches!(e,Record::Settings(t) if t=="RESTORED ACCOUNT HISTORY"))
                    .count(),
                1
            );
            return;
        }
        let new = r
            .iter()
            .position(|e| matches!(e,Record::Settings(t) if t=="NEW ACCOUNT HISTORY"))
            .unwrap();
        let hook = r
            .iter()
            .position(|e| matches!(e, Record::Account(1)))
            .unwrap();
        assert!(
            hook < new,
            "new-account history Settings was emitted before the account hook"
        );
    }
}
