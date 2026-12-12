mod stats_tests {
    use super::*;
    use crate::{listening_history::Status, smart_playlists::Job, vm::ports::ListeningHistoryPort};
    use ytm_core::history::stats::{CivilDate, LocalCalendar, Record, Stats, aggregate};
    struct Local {
        status: watch::Sender<Status>,
        changes: watch::Sender<u64>,
        reads: Mutex<usize>,
        fail: Mutex<bool>,
        empty: Mutex<bool>,
        old: Mutex<bool>,
        blank_artist: Mutex<bool>,
        export_gate: Mutex<Option<oneshot::Receiver<Result<String, String>>>>,
    }
    impl Local {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                status: watch::channel(Status {
                    session: Some(1),
                    account: Some("a".repeat(64)),
                    available: true,
                    text: "Ready".into(),
                })
                .0,
                changes: watch::channel(0).0,
                reads: Mutex::new(0),
                fail: Mutex::new(false),
                empty: Mutex::new(false),
                old: Mutex::new(false),
                blank_artist: Mutex::new(false),
                export_gate: Mutex::new(None),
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
        fn stats_read(&self, _: Option<u64>, _: String) -> Job<'_, Stats> {
            *self.reads.lock().unwrap() += 1;
            Box::pin(async move {
                if *self.fail.lock().unwrap() {
                    return Err("Synthetic aggregation error".into());
                }
                struct Cal;
                impl LocalCalendar for Cal {
                    fn date(&self, t: i64) -> CivilDate {
                        CivilDate::from_ordinal(t / 86400)
                    }
                }
                let title = format!("Revision {}", *self.changes.borrow());
                let row = Record {
                    video_id: "00000000001",
                    title: &title,
                    artist: "Synthetic artist",
                    artist_id: Some(if *self.blank_artist.lock().unwrap() {
                        " \t "
                    } else {
                        "UCsynthetic"
                    }),
                    album: None,
                    duration_s: Some(90.),
                    started_at: 100,
                    played_s: 60.,
                    outcome: "completed",
                };
                Ok(aggregate(
                    if *self.empty.lock().unwrap() {
                        None
                    } else {
                        Some(row)
                    },
                    &Cal,
                    if *self.old.lock().unwrap() {
                        40 * 86400
                    } else {
                        100
                    },
                ))
            })
        }
        fn stats_export(&self, _: Option<u64>, _: String) -> Job<'_, String> {
            let gate = self.export_gate.lock().unwrap().take();
            Box::pin(async move {
                match gate {
                    Some(g) => g.await.unwrap(),
                    None => Ok("Exported 1 plays to Downloads".into()),
                }
            })
        }
    }
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;
    async fn step(m: &mut Model) {
        let msg = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        m.internal(msg);
    }
    fn page(ui: &FakeUi) -> PageView {
        ui.all()
            .into_iter()
            .rev()
            .find_map(|u| {
                if let UiUpdate::Page(p) = u {
                    Some(p)
                } else {
                    None
                }
            })
            .unwrap()
    }
    async fn settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }
    #[tokio::test]
    async fn monthly_replay_uses_the_ranked_list_and_fences_old_periods_and_accounts() {
        let (mut m, _tx) = model_for_test();
        let p = Local::new();
        m.history = Some(p.clone());
        m.health.signed_in = true;
        m.open_stats(&Route::Stats);
        step(&mut m).await;
        m.command(UiCommand::StatsPeriod(4, m.generation));
        let replay = |m: &Model| UiCommand::Activate {
            generation: m.generation,
            row: m
                .flat()
                .iter()
                .position(|r| matches!(r, FlatRow::Row { row, .. } if row.is_playable()))
                .unwrap(),
            card: None,
        };
        let first = replay(&m);
        m.command(first.clone());
        let plays = |m: &Model| {
            m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with("PlayNow") && c.contains("00000000001"))
                .count()
        };
        assert_eq!(plays(&m), 1);
        m.command(UiCommand::StatsPeriod(5, m.generation));
        m.command(first);
        assert!(!m.flat().iter().any(|r| matches!(r, FlatRow::Row { .. })));
        m.command(UiCommand::StatsPeriod(4, m.generation));
        let stale = replay(&m);
        p.status.send_modify(|s| s.account = Some("b".repeat(64)));
        m.command(stale);
        assert_eq!(plays(&m), 1);
        assert_eq!(*p.reads.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn route_states_period_switch_and_player_actions() {
        let (mut m, _tx) = model_for_test();
        let p = Local::new();
        m.history = Some(p.clone());
        assert_eq!(Route::Stats.request(), None);
        assert_eq!(Route::Stats.nav_key(), "stats");
        m.health.signed_in = false;
        m.command(UiCommand::NavKey("stats".into()));
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Status(t)if t=="Sign in to see your stats"))
        );
        m.health.signed_in = true;
        p.status
            .send_modify(|s| s.account = Some("pending:1".into()));
        m.stats_changed();
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Status(t)if t.contains("Waiting to identify")))
        );
        p.status.send_modify(|s| s.account = Some("a".repeat(64)));
        *p.empty.lock().unwrap() = true;
        m.open_stats(&Route::Stats);
        step(&mut m).await;
        assert!(m.ui.all().iter().any(|u| matches!(u, UiUpdate::Stats(v) if v.empty && !v.ready && v.tiles.is_empty() && v.bars.is_empty())));
        assert_eq!(m.page.sections.len(), 1);
        *p.fail.lock().unwrap() = true;
        m.open_stats(&Route::Stats);
        step(&mut m).await;
        assert!(matches!(m.page.freshness, Freshness::Failed(_)));
        *p.fail.lock().unwrap() = false;
        *p.empty.lock().unwrap() = false;
        m.open_stats(&Route::Stats);
        step(&mut m).await;
        let reads = *p.reads.lock().unwrap();
        m.command(UiCommand::StatsPeriod(3, m.generation));
        assert_eq!(*p.reads.lock().unwrap(), reads);
        assert!(m.ui.all().iter().any(|u|matches!(u,UiUpdate::Stats(v)if v.period==3&&v.tiles.iter().any(|(k,_)|k=="Streak"))));
        let rows = m.flat();
        let index = rows
            .iter()
            .position(|r| matches!(r,FlatRow::Row{row,..}if row.track.is_some()))
            .unwrap();
        m.activate(index, None);
        let (row, place) = m.row_at(index, None).unwrap();
        m.menu(MenuAction::PlayNext, row.clone(), place);
        m.menu(MenuAction::AddToQueue, row.clone(), place);
        let commands = m.player.commands.lock().unwrap().clone();
        assert!(
            commands
                .iter()
                .any(|c| c.starts_with("PlayNow") && c.contains("00000000001"))
        );
        assert!(commands.iter().any(|c| c.starts_with("PlayNext")));
        assert!(commands.iter().any(|c| c.starts_with("Add(")));
        for action in [
            MenuAction::Like,
            MenuAction::AddToPlaylist,
            MenuAction::RemoveFromPlaylist,
        ] {
            m.menu(action, row.clone(), place);
        }
        assert_eq!(*m.player.commands.lock().unwrap(), commands);
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Stats(v) if v.ready && v.notes.len() == 2))
        );
        // Account identity changes fence row actions even before its watch is handled.
        p.status
            .send_modify(|s| s.account = Some("pending:2".into()));
        m.activate(index, None);
        m.menu(MenuAction::PlayNext, row.clone(), place);
        assert_eq!(*m.player.commands.lock().unwrap(), commands);
        p.status.send_modify(|s| s.account = Some("a".repeat(64)));
        // A read completed before a later navigation cannot repaint that page.
        m.open_stats(&Route::Stats);
        let old = m.internal_rx.recv().await.unwrap();
        m.command(UiCommand::Open(Route::Settings));
        let before = m.ui.all();
        m.internal(old);
        assert_eq!(m.ui.all(), before);
    }
    #[tokio::test(start_paused = true)]
    async fn empty_account_off_banner_and_history_settings_destination() {
        let (mut m, _tx) = model_for_test();
        let p = Local::new();
        m.history = Some(p.clone());
        m.health.signed_in = true;
        for empty in [true, false] {
            for enabled in [false, true] {
                *p.empty.lock().unwrap() = empty;
                m.settings.listening_history = enabled;
                m.open_stats(&Route::Stats);
                step(&mut m).await;
                let view =
                    m.ui.all()
                        .into_iter()
                        .rev()
                        .find_map(|u| match u {
                            UiUpdate::Stats(v) => Some(v),
                            _ => None,
                        })
                        .unwrap();
                assert_eq!(view.empty, empty);
                assert_eq!(view.ready, !empty);
                assert_eq!(
                    view.notes
                        .iter()
                        .filter(|n| n.starts_with("Listening history is off"))
                        .count(),
                    usize::from(!enabled)
                );
                assert_eq!(
                    view.notes
                        .iter()
                        .filter(|n| n.starts_with("Stats since"))
                        .count(),
                    usize::from(!empty)
                );
                if empty {
                    assert!(view.tiles.is_empty() && view.bars.is_empty());
                    assert_eq!(m.page.sections.len(), 1);
                } else {
                    assert!(m.flat().iter().any(|r| matches!(r, FlatRow::Row { row, .. } if row.subtitle.contains("1 play") && !row.subtitle.contains("1 plays"))));
                }
            }
        }
        // Old records outside the chosen period still show the dashboard.
        *p.old.lock().unwrap() = true;
        m.open_stats(&Route::Stats);
        step(&mut m).await;
        m.stats_period(0);
        assert!(
            m.ui.all()
                .iter()
                .rev()
                .find_map(|u| match u {
                    UiUpdate::Stats(v) => Some(!v.empty && v.ready),
                    _ => None,
                })
                .unwrap()
        );
        // Blank artist ids follow the noninteractive path through aggregation and rendering.
        *p.blank_artist.lock().unwrap() = true;
        m.open_stats(&Route::Stats);
        step(&mut m).await;
        m.stats_period(3);
        assert!(!m.flat().iter().any(|r| matches!(r, FlatRow::Row { row, .. } if row.kind == crate::vm::rows::RowKind::Artist)));
        m.command(UiCommand::StatsSettings);
        assert_eq!(m.page.route, Route::Settings);
        assert!(matches!(
            m.ui.all().last(),
            Some(UiUpdate::RevealHistorySettings)
        ));
    }
    #[tokio::test(start_paused = true)]
    async fn watch_refresh_survives_export_before_during_and_failed_write() {
        for fail in [false, true] {
            let (mut m, tx) = model_for_test();
            let p = Local::new();
            m.history = Some(p.clone());
            let ui = m.ui.clone();
            let job = tokio::spawn(m.run());
            settle().await;
            tx.send(UiCommand::Open(Route::Stats)).unwrap();
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 1);
            p.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(1)).await;
            let (release, gate) = oneshot::channel();
            *p.export_gate.lock().unwrap() = Some(gate);
            tx.send(UiCommand::StatsExport).unwrap();
            settle().await;
            p.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(8)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 1);
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 2);
            assert!(
                page(&ui)
                    .rows
                    .iter()
                    .any(|r| matches!(r,FlatRow::Row{row,..}if row.title=="Revision 2"))
            );
            release
                .send(if fail {
                    Err("Synthetic export failure".into())
                } else {
                    Ok("Exported 1 plays to Downloads".into())
                })
                .unwrap();
            settle().await;
            p.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(10)).await;
            settle().await;
            assert_eq!(*p.reads.lock().unwrap(), 3);
            *p.fail.lock().unwrap() = true;
            p.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(10)).await;
            settle().await;
            assert!(
                !page(&ui)
                    .rows
                    .iter()
                    .any(|r| matches!(r, FlatRow::Row { .. }))
            );
            assert_eq!(page(&ui).status_kind, "failed");
            assert!(
                !ui.1
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|r| matches!(r, Recorded::Mutations(_, _)))
            );
            job.abort();
            let _ = job.await;
        }
    }
    #[tokio::test(start_paused = true)]
    async fn derived_stats_refreshes_keep_the_visit_and_a_period_change_starts_one() {
        async fn wait(m: &mut Model) {
            let msg = tokio::time::timeout(Duration::from_secs(60), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            m.internal(msg);
        }
        let (mut m, _tx) = model_for_test();
        let p = Local::new();
        m.history = Some(p.clone());
        m.health.signed_in = true;
        m.command(UiCommand::NavKey("stats".into()));
        wait(&mut m).await;
        let visit = page(&m.ui).visit;
        let from = m.ui.pages().len();
        // History and library-index changes reach stats through `stats_changed`.
        m.stats_changed();
        wait(&mut m).await; // due
        wait(&mut m).await; // read
        let pages = m.ui.pages().split_off(from);
        assert!(!pages.is_empty());
        assert!(pages.iter().all(|p| p.visit == visit));

        // Choosing another period is an explicit filter change: a new visit.
        let from = m.ui.pages().len();
        m.command(UiCommand::StatsPeriod(2, m.generation));
        let pages = m.ui.pages().split_off(from);
        assert!(!pages.is_empty());
        assert!(
            pages.iter().all(|p| p.visit > visit),
            "period kept the visit"
        );
        let period_visit = page(&m.ui).visit;
        // Choosing the shown period again changes nothing.
        let from = m.ui.pages().len();
        m.command(UiCommand::StatsPeriod(2, m.generation));
        assert!(
            m.ui.pages()
                .split_off(from)
                .iter()
                .all(|p| p.visit == period_visit)
        );
    }
}
