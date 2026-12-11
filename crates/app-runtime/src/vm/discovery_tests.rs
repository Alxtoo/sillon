mod discovery_tests {
    use super::*;
    use crate::{listening_history::Status, smart_playlists::Job, vm::ports::ListeningHistoryPort};
    use ytm_player::{DiscoveryPlay, DiscoverySignals, ShuffleMode};

    struct Local {
        status: watch::Sender<Status>,
        changes: watch::Sender<u64>,
        reads: Mutex<usize>,
        fail: AtomicBool,
        empty: AtomicBool,
        read_gate: Mutex<Option<oneshot::Receiver<()>>>,
        write_gate: Mutex<Option<oneshot::Receiver<Result<String, String>>>>,
    }
    impl Local {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                status: watch::channel(Status {
                    session: Some(1),
                    account: Some("a".repeat(64)),
                    available: true,
                    text: "Synthetic".into(),
                })
                .0,
                changes: watch::channel(0).0,
                reads: Mutex::new(0),
                fail: AtomicBool::new(false),
                empty: AtomicBool::new(false),
                read_gate: Mutex::new(None),
                write_gate: Mutex::new(None),
            })
        }
    }
    impl ListeningHistoryPort for Local {
        fn configure_index(&self, _: bool) {}
        fn refresh_index(&self) {}
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            watch::channel(Default::default()).1
        }
        fn status(&self) -> watch::Receiver<Status> {
            self.status.subscribe()
        }
        fn changes(&self) -> watch::Receiver<u64> {
            self.changes.subscribe()
        }
        fn action(
            &self,
            _: Option<u64>,
            _: String,
            _: crate::listening_history::Action,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async {})
        }
        fn discovery_read(&self, _: Option<u64>, account: String) -> Job<'_, DiscoverySignals> {
            *self.reads.lock().unwrap() += 1;
            let revision = *self.changes.borrow();
            let gate = self.read_gate.lock().unwrap().take();
            Box::pin(async move {
                if let Some(gate) = gate {
                    gate.await.unwrap();
                }
                if self.fail.load(Ordering::SeqCst) {
                    return Err("Synthetic failure".into());
                }
                Ok(if self.empty.load(Ordering::SeqCst) {
                    DiscoverySignals::default()
                } else {
                    DiscoverySignals::new(
                        vec![(
                            format!("synthetic-{}", &account[..1]),
                            DiscoveryPlay {
                                plays: revision as u32 + 1,
                                last_played: 0,
                            },
                        )],
                        0,
                    )
                })
            })
        }
        fn stats_export(&self, _: Option<u64>, _: String) -> Job<'_, String> {
            let gate = self.write_gate.lock().unwrap().take().unwrap();
            Box::pin(async move { gate.await.unwrap() })
        }
    }
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;
    fn setup_model() -> (Model, mpsc::UnboundedSender<UiCommand>, Arc<Local>) {
        let (mut m, tx) = model_for_test();
        let p = Local::new();
        m.history = Some(p.clone());
        m.settings.shuffle_mode = ShuffleMode::Discovery;
        m.settings.listening_history = true;
        m.health.signed_in = true;
        (m, tx, p)
    }
    async fn settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }
    async fn step(m: &mut Model) {
        let msg = m.internal_rx.recv().await.unwrap();
        assert!(matches!(msg, Internal::Discovery(_)));
        m.internal(msg);
    }
    fn latest(ui: &FakeUi) -> SettingsView {
        ui.all()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Settings(v) => Some(v),
                _ => None,
            })
            .unwrap()
    }

    #[tokio::test]
    async fn committed_account_transition_invalidates_before_scoped_updates() {
        let (mut m, _tx, history) = setup_model();
        m.discovery_sync();
        m.dj_sync();
        step(&mut m).await;
        assert!(latest(&m.ui).discovery_has_signals);
        m.page.route = Route::SmartDj;
        let old_epoch = m.epoch;
        history.status.send_modify(|s| {
            s.session = Some(2);
            s.account = Some("b".repeat(64));
        });
        m.ui.1.lock().unwrap().clear();
        m.internal(Internal::SignedIn(Ok(())));
        assert_eq!(m.epoch, old_epoch + 1);
        assert_eq!(m.dj.scope, Some((Some(2), "b".repeat(64))));
        let stream = m.ui.1.lock().unwrap().clone();
        assert_eq!(stream.first(), Some(&Recorded::Account(m.epoch)));
        let updates = stream.iter().filter_map(|e| match e {
            Recorded::Update(u) => Some(u.as_ref()), _ => None,
        }).collect::<Vec<_>>();
        // These are precisely the scope-dependent outputs that used to precede the hook.
        assert!(updates.iter().any(|u| matches!(u, UiUpdate::Settings(_))));
        assert!(updates.iter().any(|u| matches!(u, UiUpdate::Dj(_))));
        assert!(updates.iter().any(|u| matches!(u, UiUpdate::DjPrompt(_))));
        assert!(matches!(updates[0], UiUpdate::Shortcuts(..)));
        assert!(matches!(updates[1], UiUpdate::Toast(Some(t)) if t == "Signed in."));
        // Discovery/DJ tasks use generation + scope, whereas page/like tasks capture epoch.
        // All new-scope work must still complete; a previous epoch must not render.
        m.ui.1.lock().unwrap().clear();
        m.internal(Internal::Page { epoch: old_epoch, seq: m.seq, route: Route::Home, result: Ok(home("old")) });
        assert!(m.ui.1.lock().unwrap().is_empty());
        let mut new_page = false;
        while !new_page || !latest(&m.ui).discovery_has_signals {
            let msg = tokio::time::timeout(Duration::from_secs(5), m.internal_rx.recv()).await.unwrap().unwrap();
            if let Internal::Page { epoch, .. } = &msg {
                assert_eq!(*epoch, m.epoch);
                new_page = true;
            }
            m.internal(msg);
        }
        assert!(m.ui.pages().iter().all(|p| !titles(p).contains(&"old".into())));
        m.ui.1.lock().unwrap().clear();
        m.internal(Internal::SignedOut(Ok(())));
        assert_eq!(m.ui.1.lock().unwrap().first(), Some(&Recorded::Account(old_epoch + 2)));
        assert!(m.dj.scope.is_none());
    }

    #[tokio::test]
    async fn scope_is_cleared_before_shuffle_even_before_watch_and_stale_results_are_fenced() {
        let (mut m, _tx, p) = setup_model();
        m.discovery_sync();
        let old = m.internal_rx.recv().await.unwrap();
        p.status.send_modify(|s| {
            s.session = Some(2);
            s.account = Some("pending:2".into());
        });
        m.player.commands.lock().unwrap().clear();
        m.command(UiCommand::ToggleShuffle);
        let cmds = m.player.commands.lock().unwrap().clone();
        assert!(cmds[0].starts_with("SetDiscoverySignals(DiscoverySignals { plays: {}"));
        assert_eq!(cmds[1], "ToggleShuffle");
        p.status.send_modify(|s| s.account = Some("a".repeat(64)));
        m.discovery_sync();
        let count = m.player.commands.lock().unwrap().len();
        m.internal(old); // Same account again, different generation/session.
        assert_eq!(m.player.commands.lock().unwrap().len(), count);
        step(&mut m).await;
        assert!(latest(&m.ui).discovery_has_signals);
        p.status.send_modify(|s| s.account = Some("b".repeat(64)));
        m.command(UiCommand::ToggleShuffle);
        assert!(!latest(&m.ui).discovery_has_signals);
        step(&mut m).await;
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("synthetic-b")
        );
        let published = m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Settings(_))).count();
        m.command(UiCommand::SignOut);
        // Controller signals clear immediately; account-derived Settings wait for the result.
        assert_eq!(
            m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Settings(_))).count(),
            published
        );
        assert!(!m.discovery.has_signals);
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("plays: {}")
        );
        let result = m.account_task.take().unwrap().await.unwrap();
        m.internal(result);
        assert!(!latest(&m.ui).discovery_has_signals);
    }

    #[tokio::test]
    async fn old_generation_is_rejected_even_when_session_and_account_match_again() {
        let (mut m, _tx, p) = setup_model();
        m.discovery_sync();
        let old = m.internal_rx.recv().await.unwrap();
        m.command(UiCommand::ListeningHistory(false));
        p.empty.store(true, Ordering::SeqCst);
        m.command(UiCommand::ListeningHistory(true));
        step(&mut m).await;
        assert!(!latest(&m.ui).discovery_has_signals);
        let count = m.player.commands.lock().unwrap().len();
        m.internal(old);
        assert_eq!(m.player.commands.lock().unwrap().len(), count);
        assert!(!latest(&m.ui).discovery_has_signals);
    }

    #[tokio::test]
    async fn settings_states_and_disabled_modes_skip_reads() {
        let (mut m, _tx, p) = setup_model();
        for mode in [ShuffleMode::Random, ShuffleMode::Balanced] {
            m.command(UiCommand::ShuffleMode(mode));
            assert_eq!(*p.reads.lock().unwrap(), 0);
        }
        m.settings.shuffle_mode = ShuffleMode::Discovery;
        for unavailable in 0..4 {
            m.health.signed_in = unavailable != 0;
            m.settings.listening_history = unavailable != 1;
            p.status.send_modify(|s| {
                s.available = unavailable != 2;
                s.account = Some(if unavailable == 3 {
                    "pending:1".into()
                } else {
                    "a".repeat(64)
                });
            });
            m.discovery_sync();
            assert_eq!(*p.reads.lock().unwrap(), 0);
            m.push_settings();
            assert!(!latest(&m.ui).discovery_has_signals);
        }
        p.status.send_modify(|s| s.account = Some("a".repeat(64)));
        p.empty.store(true, Ordering::SeqCst);
        m.discovery_sync();
        step(&mut m).await;
        assert!(!latest(&m.ui).discovery_has_signals);
        m.command(UiCommand::ListeningHistory(false));
        p.empty.store(false, Ordering::SeqCst);
        m.command(UiCommand::ListeningHistory(true));
        step(&mut m).await;
        assert!(latest(&m.ui).discovery_has_signals);
        m.command(UiCommand::ListeningHistory(false));
        assert!(!latest(&m.ui).discovery_has_signals);
        p.fail.store(true, Ordering::SeqCst);
        m.command(UiCommand::ListeningHistory(true));
        step(&mut m).await;
        assert!(!latest(&m.ui).discovery_has_signals);
    }

    #[tokio::test(start_paused = true)]
    async fn real_watch_debounce_survives_concurrent_successful_and_failed_writes_and_reads() {
        for fail in [false, true] {
            let (m, tx, p) = setup_model();
            let player = m.player.clone();
            let ui = m.ui.clone();
            let job = tokio::spawn(m.run());
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 1);
            assert!(latest(&ui).discovery_has_signals);
            p.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(1)).await;
            let (release_write, gate) = oneshot::channel();
            *p.write_gate.lock().unwrap() = Some(gate);
            tx.send(UiCommand::StatsExport).unwrap();
            settle().await;
            p.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(8)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 1);
            let (release_read, gate) = oneshot::channel();
            *p.read_gate.lock().unwrap() = Some(gate);
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 2);
            p.changes.send_modify(|v| *v += 1); // After read snapshot; must remain dirty.
            settle().await;
            release_read.send(()).unwrap();
            release_write
                .send(if fail {
                    Err("Synthetic write failure".into())
                } else {
                    Ok("Synthetic write complete".into())
                })
                .unwrap();
            settle().await;
            assert!(
                player
                    .commands
                    .lock()
                    .unwrap()
                    .last()
                    .unwrap()
                    .contains("plays: 3")
            );
            tokio::time::advance(Duration::from_secs(9)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 2);
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 3);
            assert!(
                player
                    .commands
                    .lock()
                    .unwrap()
                    .last()
                    .unwrap()
                    .contains("plays: 4")
            );
            p.status
                .send_modify(|s| s.account = Some("pending:3".into()));
            settle().await;
            assert!(!latest(&ui).discovery_has_signals);
            job.abort();
            let _ = job.await;
        }
    }
}
