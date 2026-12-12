#[cfg(test)]
mod dj_queue_e2e_tests {
    include!("dj_queue_e2e_tests.rs");
}

mod dj_tests {
    include!("dj_prompt_tests.rs");
    pub fn dj_actor<P: PlayerPort>(player: Arc<P>) -> (
        impl std::future::Future<Output = ()> + Send,
        mpsc::UnboundedSender<UiCommand>,
        Arc<FakeUi>,
    ) {
        let ui = Arc::new(FakeUi::default());
        let (model, commands) = AppModel::new(
            Arc::new(FakeBrowse::default()), player,
            Arc::new(FakeAccount::new(true)), ui.clone(), Settings::default(), None,
        );
        (model.with_history(Local::new()).run(), commands, ui)
    }
    use super::*;
    use crate::{
        listening_history::Status,
        smart_dj::{Request, ResultView},
        smart_playlists::Job,
        vm::ports::ListeningHistoryPort,
    };
    struct Local {
        status: watch::Sender<Status>,
        changes: watch::Sender<u64>,
        requests: Mutex<Vec<Request>>,
        gate: Mutex<Option<oneshot::Receiver<()>>>,
        built: AtomicBool,
        fail: AtomicBool,
        skipped: Mutex<HashSet<String>>,
        organisation: Mutex<ytm_core::history::organisation::Snapshot>,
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
                requests: Mutex::default(),
                gate: Mutex::default(),
                built: AtomicBool::new(true),
                fail: AtomicBool::new(false),
                skipped: Mutex::default(),
                organisation: Mutex::default(),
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
        fn dj_read(&self, _: Option<u64>, _: String, request: Request) -> Job<'_, ResultView> {
            self.requests.lock().unwrap().push(request.clone());
            let gate = self.gate.lock().unwrap().take();
            Box::pin(async move {
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                if self.fail.load(Ordering::SeqCst) {
                    return Err("Synthetic failure".into());
                }
                let mut snapshot = synthetic();
                for id in self.skipped.lock().unwrap().iter() {
                    snapshot.stats.insert(
                        id.clone(),
                        ytm_core::smart::Stats {
                            skips: 2,
                            ..Default::default()
                        },
                    );
                }
                let mut r = crate::smart_dj::evaluate(snapshot, self.organisation.lock().unwrap().clone(), request, 100)?;
                r.built = self.built.load(Ordering::SeqCst);
                Ok(r)
            })
        }
    }
    fn synthetic() -> ytm_core::history::smart::Snapshot {
        use ytm_core::{
            history::library::{IndexedTrack, Metadata},
            models::ArtistRef,
        };
        ytm_core::history::smart::Snapshot {
            built: true,
            tracks: (0..100)
                .map(|i| IndexedTrack {
                    metadata: Metadata {
                        video_id: format!("{i:011}"),
                        title: format!("Synthetic {i}"),
                        artists: vec![ArtistRef {
                            name: format!("Artist {i}"),
                            id: None,
                        }],
                        album: None,
                        album_id: None,
                        duration_s: Some(180),
                        thumbnail: None,
                    },
                    liked: i % 2 == 0,
                    in_library_songs: true,
                    playlists: vec![],
                })
                .collect(),
            ..Default::default()
        }
    }
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;
    fn setup() -> (Model, mpsc::UnboundedSender<UiCommand>, Arc<Local>) {
        let (mut m, tx) = model_for_test();
        let p = Local::new();
        m.history = Some(p.clone());
        m.health.signed_in = true;
        (m, tx, p)
    }
    fn latest(m: &Model) -> dj_model::View {
        m.ui.all()
            .into_iter()
            .rev()
            .find_map(|u| {
                if let UiUpdate::Dj(v) = u {
                    Some(v)
                } else {
                    None
                }
            })
            .unwrap()
    }
    fn action(m: &mut Model, a: &str, v: usize) {
        let revision = latest(m).revision;
        m.command(UiCommand::Dj(a.into(), v, revision));
    }
    fn append_identity(m: &Model) -> (u64, u64) {
        let commands = m.player.commands.lock().unwrap();
        let append = commands
            .iter()
            .rev()
            .find(|c| c.starts_with("AppendDj"))
            .unwrap();
        let field = |name: &str| {
            append
                .split(&format!("{name}: "))
                .nth(1)
                .unwrap()
                .split(',')
                .next()
                .unwrap()
                .trim()
                .trim_end_matches('}')
                .trim()
                .parse()
                .unwrap()
        };
        (field("request_id"), field("generation"))
    }
    fn outcome(m: &mut Model, accepted: bool, queue: ytm_player::QueueView) {
        let (request_id, generation) = append_identity(m);
        m.playback(PlaybackEvent::DjAppended {
            request_id,
            generation,
            accepted,
            queue: queue.clone(),
        });
        assert_queue_view(m, &queue);
    }
    fn assert_queue_view(m: &Model, queue: &ytm_player::QueueView) {
        let rows = m.ui.all().into_iter().rev().find_map(|u| match u {
            UiUpdate::Queue { rows, .. } => Some(rows),
            _ => None,
        }).expect("authoritative DJ outcome must publish the panel queue");
        let from = queue.current.map_or(0, |i| i + 1);
        assert_eq!(rows.len(), queue.items.len() - from);
        for (index, (row, item)) in rows.iter().zip(&queue.items[from..]).enumerate() {
            assert_eq!(row.title, item.track.title);
            assert_eq!(row.subtitle, item.track.artist_line());
            assert!(!row.current);
            assert_eq!(row.suggested, item.suggested);
            assert_eq!(row.thumbnail, item.track.thumbnail);
            assert_eq!(m.playing.entry_at(index), Some(item.entry));
        }
        assert_eq!(m.playing.entry_at(rows.len()), None);
    }

    #[tokio::test]
    async fn dj_queue_view_uses_correlated_outcomes_and_ignores_stale_ones() {
        for accepted in [false, true] {
            let (mut m, _tx, _p) = setup();
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            let old = audit_queue(&[latest(&m).preview[0].track.clone()]);
            m.playback(PlaybackEvent::QueueChanged(old.clone()));
            step(&mut m).await;
            action(&mut m, "accept", 0);
            let (request_id, generation) = append_identity(&m);
            let queue = audit_queue(&latest(&m).preview.iter().map(|p| p.track.clone()).collect::<Vec<_>>());
            for (id, gen_id) in [(request_id + 1, generation), (request_id, generation + 1)] {
                m.playback(PlaybackEvent::DjAppended {
                    request_id: id, generation: gen_id, accepted, queue: queue.clone(),
                });
                assert_queue_view(&m, &old);
            }
            outcome(&mut m, accepted, queue.clone());
            // A late duplicate outcome cannot overwrite a newer manual queue edit.
            m.playback(PlaybackEvent::QueueChanged(old.clone()));
            m.playback(PlaybackEvent::DjAppended { request_id, generation, accepted, queue });
            assert_queue_view(&m, &old);
        }
    }
    async fn step(m: &mut Model) {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let event = m.internal_rx.recv().await.unwrap();
                let dj = matches!(event, Internal::Dj(_));
                m.internal(event);
                if dj {
                    break;
                }
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn states_error_retry_and_history_off() {
        let (mut m, _tx, p) = setup();
        m.health.signed_in = false;
        m.open(Route::SmartDj, Open::Push);
        assert!(latest(&m).status.contains("Sign in"));
        assert!(!latest(&m).ready);
        assert!(!latest(&m).needs_index);
        m.health.signed_in = true;
        p.status
            .send_modify(|s| s.account = Some("pending:1".into()));
        m.dj_changed();
        assert!(latest(&m).status.contains("Waiting"));
        assert!(!latest(&m).needs_index);
        p.status.send_modify(|s| s.account = Some("a".repeat(64)));
        p.built.store(false, Ordering::SeqCst);
        m.dj_changed();
        step(&mut m).await;
        assert!(latest(&m).status.contains("needs your library index"));
        assert!(!latest(&m).ready);
        p.built.store(true, Ordering::SeqCst);
        p.fail.store(true, Ordering::SeqCst);
        action(&mut m, "retry", 0);
        step(&mut m).await;
        assert!(latest(&m).error);
        p.fail.store(false, Ordering::SeqCst);
        action(&mut m, "retry", 0);
        step(&mut m).await;
        let v = latest(&m);
        assert!(v.ready);
        assert!(v.note.contains("history improves"));
        assert!(v.preview.iter().all(|p| p.reason == "From your library"));
    }
    #[tokio::test]
    async fn lock_reject_accept_knobs_and_no_remote_mutation() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let locked = latest(&m).preview[5].clone();
        action(&mut m, "lock", 5);
        step(&mut m).await;
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        assert_eq!(latest(&m).preview[5], locked);
        let rejected = latest(&m).preview[0].track.video_id.clone();
        action(&mut m, "reject", 0);
        step(&mut m).await;
        assert!(
            !latest(&m)
                .preview
                .iter()
                .any(|p| p.track.video_id == rejected)
        );
        assert_eq!(latest(&m).preview.len(), 20);
        assert_eq!(latest(&m).preview[5], locked);
        action(&mut m, "discovery", 4);
        step(&mut m).await;
        assert_eq!(m.settings.dj.discovery, 4);
        action(&mut m, "accept", 0);
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.starts_with("AppendDj"))
        );
        assert_eq!(latest(&m).preview.len(), 20);
        assert!(m.browse.calls.lock().unwrap().is_empty());
        assert!(
            p.requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .excluded
                .contains(&rejected)
        );
    }
    #[tokio::test]
    async fn scope_and_request_fences_cancel_and_do_not_commit_old_result() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        let old = m.internal_rx.recv().await.unwrap();
        p.status.send_modify(|s| {
            s.session = Some(2);
            s.account = Some("pending:2".into());
        });
        m.internal(old);
        assert!(!latest(&m).ready);
        assert!(latest(&m).preview.is_empty());
        assert!(p.requests.lock().unwrap()[0].cancel.load(Ordering::Relaxed));
        p.status.send_modify(|s| s.account = Some("b".repeat(64)));
        m.dj_sync();
        step(&mut m).await;
        let (tx, rx) = oneshot::channel();
        *p.gate.lock().unwrap() = Some(rx);
        action(&mut m, "refresh", 0);
        tokio::task::yield_now().await;
        action(&mut m, "discovery", 0);
        let _ = tx.send(());
        step(&mut m).await;
        assert!(
            p.requests
                .lock()
                .unwrap()
                .iter()
                .rev()
                .nth(1)
                .unwrap()
                .cancel
                .load(Ordering::Relaxed)
        );
        assert_eq!(latest(&m).knobs.discovery, 0);
    }
    #[tokio::test]
    async fn topup_queue_tail_failures_and_stop() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "toggle", 0);
        assert!(latest(&m).on);
        step(&mut m).await;
        assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 10);
        let t = synthetic().tracks[0].metadata.track();
        let q = ytm_player::QueueView {
            items: vec![ytm_player::QueueItem {
                entry: 1,
                track: t.clone(),
                suggested: false,
                dj: false,
            }],
            current: Some(0),
            repeat: ytm_player::Repeat::Off,
            shuffled: false,
        };
        outcome(&mut m, false, q);
        step(&mut m).await;
        assert!(
            p.requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .excluded
                .contains(&t.video_id)
        );
        m.playback(PlaybackEvent::Notice(ytm_player::Notice::Skipped {
            video_id: t.video_id.clone(),
            title: t.title,
            reason: "Synthetic".into(),
        }));
        action(&mut m, "toggle", 0);
        assert!(!latest(&m).on);
        assert!(
            !m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .any(|s| s == "Clear" || s.starts_with("Remove("))
        );
    }
    #[tokio::test]
    async fn lock_survives_source_refresh_and_releases_when_played() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let locked = latest(&m).preview[5].track.clone();
        action(&mut m, "lock", 5);
        step(&mut m).await;
        action(&mut m, "source", 0);
        step(&mut m).await;
        assert_eq!(latest(&m).preview[5].track, locked);
        assert!(latest(&m).locked[5]);
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: locked.clone(),
            suggested: false,
            dj: false,
        })));
        assert!(!latest(&m).locked[5]);
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        assert!(
            !p.requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .locked
                .iter()
                .any(|(_, p)| p.track.video_id == locked.video_id)
        );
    }
    #[tokio::test]
    async fn unavailable_outside_queue_excluded_from_preview_and_topup_until_scope_reset() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let failed = latest(&m).preview[0].track.clone();

        m.playback(PlaybackEvent::Notice(ytm_player::Notice::Skipped {
            video_id: failed.video_id.clone(),
            title: failed.title,
            reason: "Synthetic".into(),
        }));
        step(&mut m).await;
        for _ in 0..2 {
            let request = p.requests.lock().unwrap().last().unwrap().clone();
            assert!(request.excluded.contains(&failed.video_id));
            let result = crate::smart_dj::evaluate(synthetic(), Default::default(), request, 100).unwrap();
            assert!(
                !result
                    .plan
                    .iter()
                    .any(|p| p.track.video_id == failed.video_id)
            );
            assert!(
                !latest(&m)
                    .preview
                    .iter()
                    .any(|p| p.track.video_id == failed.video_id)
            );
            action(&mut m, "refresh", 0);
            step(&mut m).await;
        }
        action(&mut m, "toggle", 0);
        step(&mut m).await;
        let request = p.requests.lock().unwrap().last().unwrap().clone();
        assert_eq!(request.n, 10);
        assert!(request.excluded.contains(&failed.video_id));
        let result = crate::smart_dj::evaluate(synthetic(), Default::default(), request, 100).unwrap();
        assert!(
            !result
                .plan
                .iter()
                .any(|p| p.track.video_id == failed.video_id)
        );
        let append = m.player.commands.lock().unwrap().last().unwrap().clone();
        assert!(append.starts_with("AppendDj"));
        assert!(!append.contains(&failed.video_id));

        p.status.send_modify(|s| {
            s.session = Some(2);
            s.account = Some("b".repeat(64));
        });
        m.dj_sync();
        step(&mut m).await;
        assert!(
            !p.requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .excluded
                .contains(&failed.video_id)
        );
        assert!(
            latest(&m)
                .preview
                .iter()
                .any(|p| p.track.video_id == failed.video_id)
        );
        m.playback(PlaybackEvent::Notice(ytm_player::Notice::Skipped {
            video_id: failed.video_id.clone(),
            title: "Synthetic".into(),
            reason: "Synthetic".into(),
        }));
        step(&mut m).await;
        m.health.signed_in = false;
        m.dj_sync();

        m.health.signed_in = true;
        m.dj_sync();
        step(&mut m).await;
        assert!(
            !p.requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .excluded
                .contains(&failed.video_id)
        );
    }

    #[tokio::test]
    async fn exhausted_locks_move_up_with_notice_and_keep_relative_order() {
        for remaining in [1, 5] {
            let (mut m, _tx, _p) = setup();
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            let original = latest(&m).preview;
            action(&mut m, "lock", 5);
            step(&mut m).await;
            let locked = original[5].track.video_id.clone();
            let keep: HashSet<_> = original
                .iter()
                .take(remaining - 1)
                .map(|p| p.track.video_id.clone())
                .chain(std::iter::once(locked.clone()))
                .collect();
            for row in synthetic()
                .tracks
                .iter()
                .filter(|r| !keep.contains(&r.metadata.video_id))
            {
                m.playback(PlaybackEvent::Notice(ytm_player::Notice::Skipped {
                    video_id: row.metadata.video_id.clone(),
                    title: String::new(),
                    reason: String::new(),
                }));
            }
            action(&mut m, "refresh", 0);
            step(&mut m).await;
            let view = latest(&m);
            assert_eq!(view.preview.len(), remaining);
            assert_eq!(view.preview[remaining - 1].track.video_id, locked);
            assert!(view.locked[remaining - 1]);
            let noun = if remaining == 1 {
                "song fits"
            } else {
                "songs fit"
            };
            assert!(
                view.note.contains(&format!(
                    "Some locked songs moved up — only {remaining} {noun} these settings."
                )),
                "{}",
                view.note
            );
            action(&mut m, "refresh", 0);
            step(&mut m).await;
            assert!(latest(&m).locked[remaining - 1]);
            assert!(latest(&m).note.contains("Some locked songs moved up"));
        }
    }
    #[tokio::test(start_paused = true)]
    async fn dirty_watch_survives_inflight_read_and_refreshes_after_ten_seconds() {
        let (mut m, _tx, p) = setup();
        let (release, gate) = oneshot::channel();
        *p.gate.lock().unwrap() = Some(gate);
        m.open(Route::SmartDj, Open::Push);
        tokio::task::yield_now().await;
        m.dj_changed();
        release.send(()).unwrap();
        step(&mut m).await;
        tokio::time::advance(Duration::from_secs(10)).await;
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(p.requests.lock().unwrap().len(), 2);
    }
    #[tokio::test]
    async fn history_opt_out_fences_an_inflight_read() {
        let (mut m, _tx, p) = setup();
        m.settings.listening_history = true;
        m.open(Route::SmartDj, Open::Push);
        let old = m.internal_rx.recv().await.unwrap();
        m.command(UiCommand::ListeningHistory(false));
        m.internal(old);
        assert!(latest(&m).preview.is_empty());
        step(&mut m).await;
        assert!(
            latest(&m)
                .preview
                .iter()
                .all(|p| p.reason == "From your library")
        );
        let reads = p.requests.lock().unwrap();
        assert!(reads[0].cancel.load(Ordering::Relaxed));
        assert!(!reads.last().unwrap().history_enabled);
    }
    #[tokio::test]
    async fn accepted_preview_stays_queued_and_releases_lock() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let accepted = latest(&m).preview;
        let locked = accepted[5].track.clone();
        action(&mut m, "accept", 0);
        assert_eq!(latest(&m).preview, accepted);
        assert!(latest(&m).busy);
        let append = m.player.commands.lock().unwrap().last().unwrap().clone();
        assert!(append.starts_with("AppendDj"));
        for planned in &accepted {
            assert!(append.contains(&planned.track.video_id));
        }
        let mut q = ytm_player::QueueView {
            items: accepted
                .iter()
                .enumerate()
                .map(|(i, p)| ytm_player::QueueItem {
                    entry: i as u64 + 1,
                    track: p.track.clone(),
                    suggested: false,
                    dj: true,
                })
                .collect(),
            current: None,
            repeat: ytm_player::Repeat::Off,
            shuffled: false,
        };
        outcome(&mut m, true, q.clone());
        assert!(
            latest(&m).preview.is_empty(),
            "Success must not restore accepted rows"
        );
        step(&mut m).await;
        let view = latest(&m);
        assert!(!view.busy);
        assert!(!view.on, "Accepting while off must not start DJ");
        assert_eq!(view.preview.len(), 20);
        assert!(
            view.preview
                .iter()
                .all(|p| !accepted.iter().any(|old| old.track == p.track))
        );
        let request = p.requests.lock().unwrap().last().unwrap().clone();
        assert!(
            accepted
                .iter()
                .all(|p| request.excluded.contains(&p.track.video_id))
        );

        assert!(request.locked.is_empty(), "Success releases preview locks");
        assert!(view.locked.iter().all(|locked| !locked));

        // Removing an accepted song cannot resurrect its preview reservation.
        q.items.retain(|i| i.track.video_id != locked.video_id);
        m.playback(PlaybackEvent::QueueChanged(q));
        step(&mut m).await;
        assert!(p.requests.lock().unwrap().last().unwrap().locked.is_empty());
        assert!(latest(&m).locked.iter().all(|locked| !locked));
        action(&mut m, "accept", 0);
        assert!(
            latest(&m).busy,
            "The previous accept must no longer be pending"
        );
    }

    #[tokio::test]
    async fn rejected_accept_during_refresh_restores_preview_and_fences_stale_results() {
        for unchanged_queue in [false, true] {
            for completed_read in [false, true] {
                let (mut m, _tx, p) = setup();
                m.playback(PlaybackEvent::QueueChanged(audit_queue(&[])));
                m.open(Route::SmartDj, Open::Push);
                step(&mut m).await;
                action(&mut m, "lock", 5);
                step(&mut m).await;
                let before = latest(&m);
                action(&mut m, "accept", 0);
                let (request_id, generation) = append_identity(&m);
                let (release, gate) = oneshot::channel();
                if !completed_read {
                    *p.gate.lock().unwrap() = Some(gate);
                }
                action(&mut m, "refresh", 0);
                tokio::task::yield_now().await;
                let read = if completed_read {
                    Some(m.internal_rx.recv().await.unwrap())
                } else {
                    None
                };
                let queued = if unchanged_queue {
                    audit_queue(&[])
                } else {
                    audit_queue(&[before.preview[0].track.clone()])
                };
                m.playback(PlaybackEvent::QueueChanged(queued.clone()));
                let after_queue = latest(&m);
                m.playback(PlaybackEvent::DjAppended {
                    request_id,
                    generation,
                    accepted: false,
                    queue: queued,
                });
                assert_eq!(
                    latest(&m),
                    after_queue,
                    "Cancelled request outcome is ignored"
                );
                let _ = release.send(());
                if let Some(read) = read {
                    m.internal(read);
                }
                if !completed_read || !unchanged_queue {
                    step(&mut m).await;
                }
                assert_eq!(latest(&m).preview[5], before.preview[5]);
                assert!(latest(&m).locked[5]);
                if !unchanged_queue {
                    assert!(
                        !latest(&m)
                            .preview
                            .iter()
                            .any(|row| row == &before.preview[0])
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn missing_index_releases_locks_with_notice_and_cannot_resurrect_them() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        p.built.store(false, Ordering::SeqCst);
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        assert!(latest(&m).preview.is_empty());
        assert!(latest(&m).note.contains("A locked song was removed"));
        p.built.store(true, Ordering::SeqCst);
        action(&mut m, "retry", 0);
        step(&mut m).await;
        assert!(p.requests.lock().unwrap().last().unwrap().locked.is_empty());
        assert!(latest(&m).locked.iter().all(|flag| !flag));
    }

    #[tokio::test]
    async fn auditor_rejected_accept_retains_locked_preview_slot() {
        let (mut m, _tx, _p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let before = latest(&m);
        let locked = before.preview[5].track.clone();
        let manual = before.preview[0].track.clone();
        action(&mut m, "lock", 5);
        step(&mut m).await;
        action(&mut m, "accept", 0);
        assert_eq!(latest(&m).preview.len(), 20);
        // An earlier manual queue edit makes AppendDj's expected identity stale.
        // The controller rejects that append and emits this authoritative queue.
        outcome(
            &mut m,
            false,
            ytm_player::QueueView {
                items: vec![ytm_player::QueueItem {
                    entry: 1,
                    track: manual,
                    suggested: false,
                    dj: false,
                }],
                current: None,
                repeat: ytm_player::Repeat::Off,
                shuffled: false,
            },
        );
        step(&mut m).await;
        let after = latest(&m);
        let position = after
            .preview
            .iter()
            .position(|p| p.track.video_id == locked.video_id);
        println!(
            "locked slot before=5; after rejected accept={position:?}; count={}; note={}",
            after.preview.len(),
            after.note
        );
        assert_eq!(
            position,
            Some(5),
            "An append rejected before queueing/playing must retain the lock's reachable slot"
        );
        assert!(after.locked[5]);
    }
    #[tokio::test]
    async fn accepted_lock_releases_before_new_lock_reuses_slot() {
        for refreshes in 0..16 {
            let (mut m, _tx, p) = setup();
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            action(&mut m, "lock", 5);
            step(&mut m).await;
            let accepted = latest(&m).preview;
            let old_lock = accepted[5].track.clone();
            action(&mut m, "accept", 0);
            let mut q = ytm_player::QueueView {
                items: accepted
                    .iter()
                    .enumerate()
                    .map(|(i, row)| ytm_player::QueueItem {
                        entry: i as u64 + 1,
                        track: row.track.clone(),
                        suggested: false,
                        dj: true,
                    })
                    .collect(),
                current: None,
                repeat: ytm_player::Repeat::Off,
                shuffled: false,
            };
            outcome(&mut m, true, q.clone());
            step(&mut m).await;
            assert!(
                p.requests.lock().unwrap().last().unwrap().locked.is_empty(),
                "Successful accept releases the old reservation"
            );
            let new_lock = latest(&m).preview[5].track.clone();
            assert_ne!(old_lock.video_id, new_lock.video_id);
            action(&mut m, "lock", 5);
            step(&mut m).await;
            assert!(latest(&m).locked[5]);
            for _ in 0..refreshes {
                action(&mut m, "refresh", 0);
                step(&mut m).await;
            }
            q.items
                .retain(|item| item.track.video_id != old_lock.video_id);
            m.playback(PlaybackEvent::QueueChanged(q));
            step(&mut m).await;
            let view = latest(&m);
            let old_slot = view.preview.iter().position(|row| row.track == old_lock);
            let new_slot = view.preview.iter().position(|row| row.track == new_lock);
            let request = p.requests.lock().unwrap().last().unwrap().clone();
            println!(
                "refreshes={refreshes}; old_lock={} old_slot={old_slot:?}; new_lock={} new_slot={new_slot:?}; requested_slots={:?}; count={}; note={}",
                old_lock.video_id,
                new_lock.video_id,
                request
                    .locked
                    .iter()
                    .map(|(slot, row)| (*slot, row.track.video_id.clone()))
                    .collect::<Vec<_>>(),
                view.preview.len(),
                view.note
            );
            assert_eq!(
                new_slot,
                Some(5),
                "The visible lock must keep its reachable reserved slot when an older accepted lock becomes eligible again"
            );
            assert_eq!(request.locked.len(), 1);
            assert_eq!(
                request
                    .locked
                    .iter()
                    .next()
                    .map(|(slot, row)| (*slot, row.track.clone())),
                Some((5, new_lock))
            );
            assert_eq!(view.locked.iter().filter(|locked| **locked).count(), 1);
            assert!(view.locked[5]);
        }
    }

    #[tokio::test]
    async fn reservations_stay_unique_through_preview_actions_and_rejected_accept() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let mut expected = std::collections::BTreeMap::new();
        for (operation, slot) in [
            ("lock", 5),
            ("lock", 8),
            ("refresh", 0),
            ("lock", 5),
            ("lock", 5),
            ("reject", 8),
            ("lock", 8),
            ("accept", 0),
            ("refresh", 0),
        ] {
            let before = latest(&m);
            match operation {
                "lock" => {
                    if expected.remove(&slot).is_none() {
                        expected.insert(slot, before.preview[slot].clone());
                    }
                }
                "reject" => {
                    expected.remove(&slot);
                }
                _ => {}
            }
            action(&mut m, operation, slot);
            if operation == "accept" {
                outcome(
                    &mut m,
                    false,
                    ytm_player::QueueView {
                        items: vec![],
                        current: None,
                        repeat: ytm_player::Repeat::Off,
                        shuffled: false,
                    },
                );
            }
            step(&mut m).await;
            let request = p.requests.lock().unwrap().last().unwrap().clone();
            assert_eq!(request.locked, expected, "{operation}");
            let view = latest(&m);
            assert_eq!(
                view.locked.iter().filter(|flag| **flag).count(),
                expected.len()
            );
            for (slot, planned) in &expected {
                assert_eq!(&view.preview[*slot], planned, "{operation}");
                assert!(view.locked[*slot]);
            }
        }
    }
    #[tokio::test]
    async fn auditor_lock_release_boundaries() {
        for boundary in ["unlock", "reject", "playback", "account", "signout"] {
            let (mut m, _tx, p) = setup();
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            action(&mut m, "lock", 5);
            step(&mut m).await;
            let locked = latest(&m).preview[5].track.clone();
            assert!(
                p.requests
                    .lock()
                    .unwrap()
                    .last()
                    .unwrap()
                    .locked
                    .iter()
                    .any(|(_, row)| row.track == locked)
            );
            match boundary {
                "unlock" => action(&mut m, "lock", 5),
                "reject" => action(&mut m, "reject", 5),
                "playback" => {
                    m.dj_playback(&PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
                        entry: 6,
                        track: locked.clone(),
                        suggested: false,
                        dj: false,
                    })));
                    action(&mut m, "refresh", 0);
                }
                "account" => {
                    p.status.send_modify(|status| {
                        status.session = Some(2);
                        status.account = Some("b".repeat(64));
                    });
                    m.dj_sync();
                }
                "signout" => {
                    m.health.signed_in = false;
                    m.dj_sync();
                    assert!(latest(&m).preview.is_empty());
                    m.health.signed_in = true;
                    m.dj_sync();
                }
                _ => unreachable!(),
            }
            step(&mut m).await;
            let request = p.requests.lock().unwrap().last().unwrap().clone();
            assert!(
                !request.locked.iter().any(|(_, row)| row.track == locked),
                "{boundary}: reservation survived release"
            );
            if boundary == "reject" {
                assert!(request.excluded.contains(&locked.video_id));
                assert!(!latest(&m).preview.iter().any(|row| row.track == locked));
            }
            assert!(
                !latest(&m)
                    .preview
                    .iter()
                    .zip(latest(&m).locked)
                    .any(|(row, flag)| row.track == locked && flag),
                "{boundary}: stale lock flag"
            );
        }
    }

    #[tokio::test]
    async fn auditor_locked_playback_before_stale_refresh_cannot_relock() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let locked = latest(&m).preview[5].track.clone();
        action(&mut m, "refresh", 0);
        let stale = m.internal_rx.recv().await.unwrap();
        m.dj_playback(&PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 6,
            track: locked.clone(),
            suggested: false,
            dj: true,
        })));
        m.internal(stale);
        assert!(
            !latest(&m)
                .preview
                .iter()
                .zip(latest(&m).locked)
                .any(|(row, flag)| row.track == locked && flag)
        );
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        assert!(
            !p.requests
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .locked
                .iter()
                .any(|(_, row)| row.track == locked)
        );
    }

    fn audit_queue(tracks: &[ytm_core::models::Track]) -> ytm_player::QueueView {
        ytm_player::QueueView {
            items: tracks
                .iter()
                .enumerate()
                .map(|(i, track)| ytm_player::QueueItem {
                    entry: i as u64 + 1,
                    track: track.clone(),
                    suggested: false,
                    dj: false,
                })
                .collect(),
            current: None,
            repeat: ytm_player::Repeat::Off,
            shuffled: false,
        }
    }

    #[tokio::test]
    async fn auditor_round3_lock_replacement_when_old_lock_is_manually_queued() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let old = latest(&m).preview[5].track.clone();
        // Manual queueing releases the preview-only lock under the round-4 contract.
        m.playback(PlaybackEvent::QueueChanged(audit_queue(
            std::slice::from_ref(&old),
        )));
        step(&mut m).await;
        let before = latest(&m);
        assert_eq!(before.preview.len(), 20);
        assert!(!before.preview.iter().any(|row| row.track == old));
        let new = before.preview[5].track.clone();
        assert!(!before.locked[5]);
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let after = latest(&m);
        let request = p.requests.lock().unwrap().last().unwrap().clone();
        println!(
            "old={} replacement={} requested={:?} flags={:?}",
            old.video_id,
            new.video_id,
            request
                .locked
                .iter()
                .map(|(slot, row)| (*slot, row.track.video_id.clone()))
                .collect::<Vec<_>>(),
            after.locked
        );
        assert!(
            request.locked.iter().any(|(_, row)| row.track == new),
            "Clicking Lock on a visible unlocked replacement row must reserve that song"
        );
        assert!(
            after
                .preview
                .iter()
                .zip(after.locked)
                .any(|(row, flag)| row.track == new && flag)
        );
    }

    #[tokio::test]
    async fn auditor_round3_rejected_accept_with_all_preview_tracks_manually_queued() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let accepted = latest(&m).preview;
        action(&mut m, "accept", 0);
        let queue = audit_queue(
            &accepted
                .iter()
                .map(|row| row.track.clone())
                .collect::<Vec<_>>(),
        );
        assert!(queue.items.iter().all(|item| !item.dj));
        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
        assert!(latest(&m).busy, "Queue membership must not complete Accept");
        assert_eq!(
            latest(&m).preview,
            accepted,
            "No inferred successful Accept"
        );
        outcome(&mut m, false, queue);
        step(&mut m).await;
        // The rejected operation does not release locks; manual queueing independently does.
        assert!(p.requests.lock().unwrap().last().unwrap().locked.is_empty());
        assert!(latest(&m).locked.iter().all(|flag| !flag));
        m.playback(PlaybackEvent::QueueChanged(audit_queue(&[])));
        step(&mut m).await;
        assert!(
            latest(&m).locked.iter().all(|flag| !flag),
            "Manual removal cannot resurrect a lock"
        );
        action(&mut m, "accept", 0);
        assert!(
            latest(&m).busy,
            "The explicit rejection cleared the pending request"
        );
    }

    #[tokio::test]
    async fn append_outcomes_are_correlated_and_rejection_keeps_eligible_locks() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let locked = latest(&m).preview[5].clone();
        action(&mut m, "accept", 0);
        let (request_id, generation) = append_identity(&m);
        let pending = latest(&m);
        for (id, gen_id) in [(request_id + 1, generation), (request_id, generation + 1)] {
            m.playback(PlaybackEvent::DjAppended {
                request_id: id,
                generation: gen_id,
                accepted: true,
                queue: audit_queue(std::slice::from_ref(&locked.track)),
            });
            assert_eq!(latest(&m), pending);
        }
        // An unrelated queue snapshot is not an append acknowledgement.
        m.playback(PlaybackEvent::QueueChanged(audit_queue(&[])));
        assert!(latest(&m).busy);
        outcome(&mut m, false, audit_queue(&[]));
        step(&mut m).await;
        assert_eq!(latest(&m).preview[5], locked);
        assert!(latest(&m).locked[5]);
        action(&mut m, "accept", 0);
        let (new_id, _) = append_identity(&m);
        assert_ne!(new_id, request_id);
        let pending = latest(&m);
        m.playback(PlaybackEvent::DjAppended {
            request_id,
            generation,
            accepted: true,
            queue: audit_queue(&[]),
        });
        assert_eq!(latest(&m), pending);
        // Acceptance alone releases locks, even without membership evidence.
        outcome(&mut m, true, audit_queue(&[]));
        step(&mut m).await;
        assert!(p.requests.lock().unwrap().last().unwrap().locked.is_empty());
        assert!(latest(&m).locked.iter().all(|flag| !flag));
    }

    #[tokio::test]
    async fn append_outcome_cannot_cross_account_or_signout_boundary() {
        for signout in [false, true] {
            let (mut m, _tx, p) = setup();
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            action(&mut m, "accept", 0);
            let (request_id, generation) = append_identity(&m);
            if signout {
                m.health.signed_in = false;
            } else {
                p.status.send_modify(|s| {
                    s.session = Some(2);
                    s.account = Some("b".repeat(64));
                });
            }
            m.dj_sync();
            if signout {
                m.health.signed_in = true;
                m.dj_sync();
            }
            step(&mut m).await;
            action(&mut m, "lock", 5);
            step(&mut m).await;
            action(&mut m, "accept", 0);
            assert_ne!(append_identity(&m).0, request_id);
            let pending = latest(&m);
            let queue_updates = m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Queue { .. })).count();
            m.playback(PlaybackEvent::DjAppended {
                request_id,
                generation,
                accepted: true,
                queue: audit_queue(&[]),
            });
            assert_eq!(latest(&m), pending);
            assert_eq!(m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Queue { .. })).count(), queue_updates);
            outcome(&mut m, false, audit_queue(&[]));
            step(&mut m).await;
            assert!(latest(&m).locked[5]);
        }
    }

    #[tokio::test]
    async fn knob_and_stream_exclusions_release_locks_with_singular_plural_notices() {
        for failure in [false, true] {
            for count in [1, 2] {
                let (mut m, _tx, p) = setup();
                m.open(Route::SmartDj, Open::Push);
                step(&mut m).await;
                let mut removed = vec![];
                for slot in 5..5 + count {
                    action(&mut m, "lock", slot);
                    step(&mut m).await;
                    removed.push(latest(&m).preview[slot].track.video_id.clone());
                }
                if failure {
                    for video_id in &removed {
                        m.playback(PlaybackEvent::Notice(ytm_player::Notice::Skipped {
                            video_id: video_id.clone(),
                            title: String::new(),
                            reason: "Synthetic".into(),
                        }));
                        step(&mut m).await;
                    }
                } else {
                    p.skipped.lock().unwrap().extend(removed.iter().cloned());
                    action(&mut m, "skipped", 2);
                    step(&mut m).await;
                }
                let view = latest(&m);
                let prefix = if count == 1 {
                    "A locked song was removed: it"
                } else {
                    "2 locked songs were removed: they"
                };
                let reason = if failure {
                    "couldn't be played"
                } else if count == 1 {
                    "no longer fits these settings"
                } else {
                    "no longer fit these settings"
                };
                assert!(
                    view.note.contains(&format!("{prefix} {reason}")),
                    "{}",
                    view.note
                );
                assert!(view.locked.iter().all(|flag| !flag));
                assert!(
                    !view
                        .preview
                        .iter()
                        .any(|row| removed.contains(&row.track.video_id))
                );
                action(&mut m, "refresh", 0);
                step(&mut m).await;
                assert!(p.requests.lock().unwrap().last().unwrap().locked.is_empty());
                assert!(latest(&m).note.contains(prefix));
            }
        }
    }

    #[tokio::test]
    async fn lock_is_disabled_during_refresh_then_locks_the_visible_row() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "refresh", 0);
        let before = latest(&m);
        action(&mut m, "lock", 5);
        assert_eq!(latest(&m), before);
        step(&mut m).await;
        assert!(p.requests.lock().unwrap().last().unwrap().locked.is_empty());
        let visible = latest(&m).preview[5].clone();
        action(&mut m, "lock", 5);
        step(&mut m).await;
        assert_eq!(latest(&m).preview[5], visible);
        assert!(latest(&m).locked[5]);
    }

    #[tokio::test]
    async fn randomized_operation_sequences_preserve_preview_reservation_contract() {
        use std::collections::BTreeMap;
        for seed in 1..=24u64 {
            let (mut m, _tx, p) = setup();
            let skipped: HashSet<_> = (0..100)
                .filter(|i| i % 3 == 0)
                .map(|i| format!("{i:011}"))
                .collect();
            *p.skipped.lock().unwrap() = skipped.clone();
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            let mut expected: BTreeMap<usize, ytm_core::dj::Planned> = BTreeMap::new();
            let mut queue = audit_queue(&[]);
            let mut rng = seed;
            let mut exclude_skips = false;
            for turn in 0..100 {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                let op = (rng >> 32) % 11;
                let before = latest(&m);
                let slot = rng as usize % before.preview.len().max(1);
                match op {
                    0 | 1 if !before.preview.is_empty() => {
                        let slot = if op == 1 {
                            expected.keys().next().copied().unwrap_or(slot)
                        } else {
                            slot
                        };
                        if expected.remove(&slot).is_none() {
                            expected.insert(slot, before.preview[slot].clone());
                        }
                        action(&mut m, "lock", slot);
                    }
                    2 if !before.preview.is_empty() => {
                        expected.remove(&slot);
                        action(&mut m, "reject", slot);
                    }
                    3 => action(&mut m, "refresh", 0),
                    4 | 5 => {
                        action(&mut m, "accept", 0);
                        if op == 5 {
                            let next = queue.items.iter().map(|i| i.entry).max().unwrap_or(0) + 1;
                            queue.items.extend(before.preview.iter().enumerate().map(
                                |(i, row)| ytm_player::QueueItem {
                                    entry: next + i as u64,
                                    track: row.track.clone(),
                                    suggested: false,
                                    dj: true,
                                },
                            ));
                            expected.clear();
                        }
                        outcome(&mut m, op == 5, queue.clone());
                    }
                    6 if !before.preview.is_empty() => {
                        let row = before.preview[slot].clone();
                        expected.retain(|_, p| p.track != row.track);
                        let entry = queue.items.iter().map(|i| i.entry).max().unwrap_or(0) + 1;
                        queue.items.push(ytm_player::QueueItem {
                            entry,
                            track: row.track,
                            suggested: false,
                            dj: false,
                        });
                        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
                    }
                    7 if !queue.items.is_empty() => {
                        queue.items.remove(rng as usize % queue.items.len());
                        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
                    }
                    8 => {
                        exclude_skips = !exclude_skips;
                        let old_count = expected.len();
                        if exclude_skips {
                            expected.retain(|_, row| !skipped.contains(&row.track.video_id));
                        }
                        action(&mut m, "skipped", if exclude_skips { 2 } else { 0 });
                        step(&mut m).await;
                        if old_count != expected.len() {
                            assert!(latest(&m).note.contains("no longer fit"));
                        }
                        action(&mut m, "refresh", 0);
                    }
                    9 | 10 if !before.preview.is_empty() => {
                        let row = &before.preview[slot];
                        let removed = expected.remove(&slot).is_some();
                        if op == 9 {
                            m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
                                entry: 10000 + turn,
                                track: row.track.clone(),
                                suggested: false,
                                dj: false,
                            })));
                            action(&mut m, "refresh", 0);
                        } else {
                            m.playback(PlaybackEvent::Notice(ytm_player::Notice::Skipped {
                                video_id: row.track.video_id.clone(),
                                title: String::new(),
                                reason: "Synthetic".into(),
                            }));
                            if removed {
                                assert!(latest(&m).note.contains("couldn't be played"));
                            }
                        }
                    }
                    _ => action(&mut m, "refresh", 0),
                }
                step(&mut m).await;
                let after = latest(&m);
                // The only positional exception is minimal, ordered exhaustion compaction.
                let count = expected.len();
                expected = expected
                    .into_iter()
                    .enumerate()
                    .map(|(i, (slot, row))| (slot.min(after.preview.len() - (count - i)), row))
                    .collect();
                assert_eq!(
                    after.locked.iter().filter(|flag| **flag).count(),
                    expected.len(),
                    "seed={seed} turn={turn} op={op}"
                );
                for (slot, row) in &expected {
                    assert_eq!(
                        &after.preview[*slot], row,
                        "seed={seed} turn={turn} op={op}"
                    );
                    assert!(after.locked[*slot]);
                }
                // Inspect the actual next planner input, detecting hidden or resurrected locks.
                action(&mut m, "refresh", 0);
                step(&mut m).await;
                assert_eq!(
                    p.requests.lock().unwrap().last().unwrap().locked,
                    expected,
                    "seed={seed} turn={turn} op={op}"
                );
            }
        }
    }

    #[tokio::test]
    async fn accepted_topup_preserves_preview_locks() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let locked = latest(&m).preview[5].clone();
        action(&mut m, "toggle", 0);
        step(&mut m).await;
        let request = p.requests.lock().unwrap().last().unwrap().clone();
        assert_eq!(request.n, 10);
        assert!(request.excluded.contains(&locked.track.video_id));
        let plan = crate::smart_dj::evaluate(synthetic(), Default::default(), request, 100)
            .unwrap()
            .plan;
        let queue = audit_queue(&plan.into_iter().map(|p| p.track).collect::<Vec<_>>());
        outcome(&mut m, true, queue);
        step(&mut m).await;
        assert_eq!(latest(&m).preview[5], locked);
        assert!(latest(&m).locked[5]);
    }
#[tokio::test]
async fn auditor_round4_rejected_topup_retries_after_manual_edit() {
    let (mut m, _tx, p) = setup();
    m.open(Route::SmartDj, Open::Push);
    step(&mut m).await;
    let manual = latest(&m).preview[0].track.clone();
    action(&mut m, "toggle", 0);
    step(&mut m).await;
    assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 10);
    let first = append_identity(&m);
    let queue = audit_queue(&[manual]);
    // Add reached the controller before AppendDj, so its queue event precedes rejection.
    m.playback(PlaybackEvent::QueueChanged(queue.clone()));
    assert!(latest(&m).busy);
    outcome(&mut m, false, queue);
    step(&mut m).await;
    let request = p.requests.lock().unwrap().last().unwrap().clone();
    println!("after rejected topup: next request n={}, on={}, busy={}, append={:?}",
        request.n, latest(&m).on, latest(&m).busy, append_identity(&m));
    assert!(latest(&m).on);
    assert_eq!(request.n, 10, "A rejected top-up must replan a top-up against the authoritative queue while DJ items remain below threshold");
    assert_ne!(append_identity(&m), first, "The replacement top-up must be submitted");
}

    #[tokio::test]
    async fn rejected_topups_wait_after_three_until_queue_changes() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let manual = latest(&m).preview[0].track.clone();
        action(&mut m, "toggle", 0);
        step(&mut m).await;
        let queue = audit_queue(&[]);
        for _ in 0..3 {
            outcome(&mut m, false, queue.clone());
            step(&mut m).await;
        }
        assert!(!latest(&m).busy);
        assert_eq!(m.player.commands.lock().unwrap().iter().filter(|c| c.starts_with("AppendDj")).count(), 3);
        // Refresh and a duplicate queue notification cannot bypass the retry bound.
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 20);
        m.playback(PlaybackEvent::QueueChanged(queue));
        assert!(!latest(&m).busy);
        m.playback(PlaybackEvent::QueueChanged(audit_queue(&[manual])));
        step(&mut m).await;
        assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 10);
        assert_eq!(m.player.commands.lock().unwrap().iter().filter(|c| c.starts_with("AppendDj")).count(), 4);
    }
    #[tokio::test]
    async fn tag_knobs_persist_prune_deleted_keys_and_fence_pending_scope() {
        let (mut m, _tx, p) = setup();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.toml");
        m.settings_path = Some(path.clone());
        p.organisation.lock().unwrap().tags.insert("p1".into(),
            vec!["Calm".into(), "Other".into(), "Unused".into(), "Workout".into()]);
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        assert_eq!(latest(&m).tags.len(), 4);
        action(&mut m, "source", 1);
        step(&mut m).await;
        assert!(latest(&m).knobs.tag_pool);
        assert_eq!(latest(&m).knobs.pool_tags, ["calm"]);
        assert!(latest(&m).preview.is_empty());
        assert!(latest(&m).note.contains("Only 0 songs fit these settings"));
        for index in 0..3 {
            action(&mut m, "prefer-tag", index);
            step(&mut m).await;
        }
        action(&mut m, "prefer-tag", 3);
        assert!(!latest(&m).busy);
        assert_eq!(latest(&m).knobs.preferred_tags, ["calm", "other", "unused"]);
        for index in 1..3 {
            action(&mut m, "pool-tag", index);
            step(&mut m).await;
        }
        action(&mut m, "pool-tag", 3);
        assert_eq!(latest(&m).knobs.pool_tags.len(), 3);
        let saved = Settings::load(&path);
        assert_eq!(saved.dj, latest(&m).knobs);
        p.organisation.lock().unwrap().tags.insert("p1".into(), vec!["Workout".into()]);
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        let pruned = Settings::load(&path);
        assert!(pruned.dj.pool_tags.is_empty() && pruned.dj.preferred_tags.is_empty());
        assert!(pruned.dj.tag_pool && !latest(&m).error);
        assert!(latest(&m).preview.is_empty());
        // Reloaded settings keep the empty tagged pool instead of falling back to the library.
        m.settings = pruned;
        action(&mut m, "refresh", 0);
        step(&mut m).await;
        assert!(latest(&m).note.contains("Only 0 songs fit these settings"));
        let requests = p.requests.lock().unwrap().len();
        m.busy_account = true;
        m.dj_sync();
        action(&mut m, "prefer-tag", 0);
        assert!(!latest(&m).ready && latest(&m).tags.is_empty());
        assert_eq!(p.requests.lock().unwrap().len(), requests);
        m.busy_account = false;
        m.health.signed_in = false;
        m.dj_sync();
        action(&mut m, "pool-tag", 0);
        assert!(latest(&m).knobs.pool_tags.is_empty());
        assert_eq!(p.requests.lock().unwrap().len(), requests);
        assert!(m.browse.calls.lock().unwrap().is_empty());
    }

    fn dj_renders(m: &Model) -> usize {
        m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Dj(_))).count()
    }

    #[tokio::test]
    async fn no_index_settings_action_reveals_listening_history() {
        let (mut m, _tx, p) = setup();
        p.built.store(false, Ordering::SeqCst);
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        assert!(latest(&m).needs_index);
        assert!(!latest(&m).play_now);
        action(&mut m, "settings", 0);
        assert_eq!(m.page.route, Route::Settings);
        assert!(matches!(m.ui.all().last(), Some(UiUpdate::RevealHistorySettings)));
        assert!(m.browse.calls.lock().unwrap().is_empty());
    }

    async fn dj_with_manual_queue(count: usize) -> (Model, Arc<Local>, ytm_player::QueueView) {
        let (mut m, p) = background_dj(false).await;
        let mut tracks = Vec::new();
        for i in 0..count + 6 {
            let mut track = synthetic().tracks[0].metadata.track();
            track.video_id = format!("queue{i:06}");
            tracks.push(track);
        }
        let mut queue = audit_queue(&tracks);
        queue.current = Some(0);
        for item in queue.items.iter_mut().skip(count + 1) { item.dj = true; }
        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        (m, p, queue)
    }

    #[tokio::test]
    async fn queued_song_status_counts_only_upcoming_non_dj_and_only_when_on() {
        let (mut m, _p, mut queue) = dj_with_manual_queue(1350).await;
        assert_eq!(latest(&m).status, "DJ songs start after 1,350 queued songs");
        assert!(latest(&m).play_now);
        queue.items.drain(2..1351);
        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
        assert_eq!(latest(&m).status, "DJ songs start after 1 queued song");
        step(&mut m).await;
        action(&mut m, "toggle", 0);
        assert!(!latest(&m).play_now);
        assert!(!latest(&m).status.contains("start after"));
        let appends = dj_appends(&m);
        action(&mut m, "play-now", 0);
        assert_eq!(dj_appends(&m), appends);
        assert!(m.browse.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn play_now_replans_concurrent_edits_bounds_retries_and_toasts_only_on_success() {
        let (mut m, p, mut queue) = dj_with_manual_queue(2).await;
        action(&mut m, "lock", 5);
        step(&mut m).await;
        let locked = latest(&m).preview[5].track.video_id.clone();
        let before = dj_appends(&m);
        action(&mut m, "play-now", 0);
        step(&mut m).await;
        let request = p.requests.lock().unwrap().last().unwrap().clone();
        assert_eq!(request.n, 20);
        assert!(request.excluded.contains(&queue.items[0].track.video_id));
        assert!(!request.excluded.contains(&queue.items[1].track.video_id));
        assert!(request.excluded.contains(&queue.items[3].track.video_id));
        assert_eq!(request.locked[&5].track.video_id, locked);
        assert!(m.player.commands.lock().unwrap().last().unwrap().contains("play_now: true"));
        // Match controller event order: the earlier manual edit, then rejection.
        queue.items[1].entry = 900;
        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
        for rejection in 0..3 {
            outcome(&mut m, false, queue.clone());
            assert!(!m.ui.all().iter().any(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "Queue replaced")));
            step(&mut m).await;
            if rejection < 2 {
                assert!(m.player.commands.lock().unwrap().last().unwrap().contains("play_now: true"));
            }
        }
        assert_eq!(dj_appends(&m) - before, 3);
        assert!(!latest(&m).busy);
        assert_eq!(latest(&m).preview[5].track.video_id, locked);
        assert!(latest(&m).locked[5]);
        // A duplicate queue event cannot restart the capped operation.
        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
        assert!(!latest(&m).busy);
        queue.items[1].entry = 901;
        m.playback(PlaybackEvent::QueueChanged(queue.clone()));
        step(&mut m).await;
        assert_eq!(dj_appends(&m) - before, 4);
        let request = p.requests.lock().unwrap().last().unwrap().clone();
        let planned = crate::smart_dj::evaluate(synthetic(), Default::default(), request, 100).unwrap().plan;
        let current = queue.items[0].clone();
        queue.items.retain(|i| i.entry == current.entry || i.dj);
        queue.items.extend(planned.into_iter().enumerate().map(|(i, p)| ytm_player::QueueItem {
            entry: 1000 + i as u64, track: p.track, dj: true, suggested: false,
        }));
        outcome(&mut m, true, queue.clone());
        step(&mut m).await;
        assert!(!latest(&m).play_now);
        assert!(latest(&m).locked.iter().all(|locked| !locked));
        assert_eq!(m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "Queue replaced")).count(), 1);
        let appends = dj_appends(&m);
        action(&mut m, "play-now", 0);
        assert_eq!(dj_appends(&m), appends);
        assert!(m.browse.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn timed_mix_budgets_current_and_future_dj_tracks_and_preserves_manual_queue() {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let mut q = audit_queue(&[
            track("past"),
            track("playing"),
            track("manual"),
            track("next"),
        ]);
        q.current = Some(1);
        for i in [0, 1, 3] {
            q.items[i].dj = true;
            q.items[i].track.duration_s = Some(180);
        }
        q.items[3].track.duration_s = None;
        m.playback(PlaybackEvent::QueueChanged(q.clone()));
        step(&mut m).await;
        action(&mut m, "lock", 19);
        step(&mut m).await;
        let lock = latest(&m).preview[19].track.clone();
        for minutes in [60, 45, 30, 15] {
            action(&mut m, "duration", minutes);
            assert!(!latest(&m).can_start);
            step(&mut m).await;
            let view = latest(&m);
            assert_eq!(view.preview.len(), minutes / 3 - 2);
            assert_eq!(view.preview.last().unwrap().track, lock);
            assert!(view.estimate.contains("unknown"));
            assert!(
                view.estimate
                    .contains(&format!("Estimated {minutes} min 0 sec"))
            );
        }
        action(&mut m, "duration", 7);
        assert_eq!(latest(&m).minutes, 15);
        action(&mut m, "toggle", 0);
        assert_eq!(dj_appends(&m), 1);
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("play_now: false")
        );
        outcome(&mut m, false, q.clone());
        step(&mut m).await;
        assert!(latest(&m).locked.contains(&true));
        action(&mut m, "play-now", 0);
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .contains("play_now: true")
        );
        q.items.remove(2);
        outcome(&mut m, true, q);
        assert!(!latest(&m).busy);
        assert!(latest(&m).preview.is_empty());
        assert_eq!(dj_appends(&m), 2);
        action(&mut m, "duration", 0);
        step(&mut m).await;
        assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 10);
        assert_eq!(dj_appends(&m), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn timed_switch_stops_active_refills_and_resets_on_new_session() {
        let (mut m, p) = background_dj(false).await;
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let appends = dj_appends(&m);
        action(&mut m, "duration", 15);
        step(&mut m).await;
        assert!(latest(&m).on && latest(&m).preview.is_empty());
        assert!(latest(&m).estimate.contains("Estimated 30 min"));
        let mut q = audit_queue(&[track("playing"), track("upcoming")]);
        q.current = Some(0);
        for item in &mut q.items {
            item.dj = true;
            item.track.duration_s = Some(180);
        }
        m.playback(PlaybackEvent::QueueChanged(q.clone()));
        m.playback(PlaybackEvent::TrackChanged(Some(q.items[0].clone())));
        step(&mut m).await;
        assert_eq!(latest(&m).preview.len(), 3);
        assert_eq!(dj_appends(&m), appends);
        m.open(Route::Settings, Open::Push);
        m.playback(PlaybackEvent::QueueChanged(audit_queue(&[])));
        idle_watch(&mut m, &p).await;
        assert_eq!(dj_appends(&m), appends);
        p.status.send_modify(|s| s.session = Some(2));
        m.dj_changed();
        let reset = latest(&m);
        assert!(!reset.on && reset.preview.is_empty() && reset.estimate.is_empty());
        assert_eq!(reset.minutes, 0);
    }

    fn dj_appends(m: &Model) -> usize {
        m.player.commands.lock().unwrap().iter().filter(|c| c.starts_with("AppendDj")).count()
    }

    async fn background_dj(capped: bool) -> (Model, Arc<Local>) {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let tracks = latest(&m).preview.iter().take(10).map(|p| p.track.clone()).collect::<Vec<_>>();
        action(&mut m, "toggle", 0);
        step(&mut m).await;
        m.open(Route::Settings, Open::Push);
        if capped {
            for rejection in 0..3 {
                outcome(&mut m, false, audit_queue(&[]));
                if rejection < 2 {
                    step(&mut m).await;
                }
            }
        } else {
            let mut queue = audit_queue(&tracks);
            queue.current = Some(0);
            for item in &mut queue.items {
                item.dj = true;
            }
            outcome(&mut m, true, queue);
        }
        assert!(latest(&m).on && !latest(&m).busy);
        (m, p)
    }

    async fn idle_watch(m: &mut Model, p: &Local) {
        let reads = p.requests.lock().unwrap().len();
        let appends = dj_appends(m);
        let renders = dj_renders(m);
        let view = latest(m);
        m.dj_changed();
        tokio::time::advance(Duration::from_secs(10)).await;
        step(m).await;
        let now = tokio::time::Instant::now();
        let mut repeated_due = 0;
        for _ in 0..8 {
            tokio::task::yield_now().await;
            while let Ok(event) = m.internal_rx.try_recv() {
                if matches!(event, Internal::Dj(dj_model::Event::Due { .. })) {
                    repeated_due += 1;
                }
                m.internal(event);
            }
        }
        assert_eq!(tokio::time::Instant::now(), now);
        assert_eq!(p.requests.lock().unwrap().len(), reads);
        assert_eq!(dj_appends(m), appends);
        assert_eq!(repeated_due, 0, "An idle DJ must not re-arm an expired deadline");
        assert_eq!(dj_renders(m), renders, "An unchanged view must not render");
        assert_eq!(latest(m), view, "Idle notifications must not invalidate UI revisions");
    }

    // R59-10: port both round-5 reviewer reproductions through production VM events.
    #[tokio::test(start_paused = true)]
    async fn healthy_background_queue_does_not_spin_on_library_change() {
        let (mut m, p) = background_dj(false).await;
        assert_eq!(dj_appends(&m), 1);
        idle_watch(&mut m, &p).await;
    }

    #[tokio::test(start_paused = true)]
    async fn retry_cap_waits_without_an_immediate_due_loop() {
        let (mut m, p) = background_dj(true).await;
        assert_eq!(dj_appends(&m), 3);
        idle_watch(&mut m, &p).await;
    }

    #[tokio::test(start_paused = true)]
    async fn idle_background_dj_resumes_topup_on_queue_change() {
        for capped in [false, true] {
            let (mut m, p) = background_dj(capped).await;
            idle_watch(&mut m, &p).await;
            let appends = dj_appends(&m);
            let reads = p.requests.lock().unwrap().len();
            let manual = synthetic().tracks[0].metadata.track();
            m.playback(PlaybackEvent::QueueChanged(audit_queue(std::slice::from_ref(&manual))));
            step(&mut m).await;
            let requests = p.requests.lock().unwrap();
            assert_eq!(requests.len(), reads + 1);
            assert_eq!(requests.last().unwrap().n, 10);
            assert!(requests.last().unwrap().excluded.contains(&manual.video_id));
            assert_eq!(dj_appends(&m), appends + 1);
        }
    }

    // P115C-TOPUP-001: the player emits QueueChanged then TrackChanged on advance; the
    // TrackChanged cancel must not drop the top-up QueueChanged just started.
    #[tokio::test(start_paused = true)]
    async fn low_dj_queue_tops_up_after_advance_in_either_event_order() {
        for track_first in [false, true] {
            let (mut m, p) = background_dj(false).await;
            let tracks = synthetic().tracks.iter().take(4).map(|t| t.metadata.track()).collect::<Vec<_>>();
            let mut queue = audit_queue(&tracks);
            queue.current = Some(0);
            for item in &mut queue.items {
                item.dj = true;
            }
            let appends = dj_appends(&m);
            let track = PlaybackEvent::TrackChanged(Some(queue.items[0].clone()));
            let changed = PlaybackEvent::QueueChanged(queue);
            if track_first {
                m.playback(track);
                m.playback(changed);
            } else {
                m.playback(changed);
                m.playback(track);
            }
            assert!(latest(&m).busy, "top-up must be running after advance (track_first={track_first})");
            step(&mut m).await;
            assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 10);
            assert_eq!(dj_appends(&m), appends + 1, "track_first={track_first}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_background_dj_resumes_preview_on_open_knob_and_refresh() {
        for capped in [false, true] {
            let (mut m, p) = background_dj(capped).await;
            idle_watch(&mut m, &p).await;
            let appends = dj_appends(&m);
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 20);
            assert!(!latest(&m).busy);
            for (command, value) in [("discovery", 4), ("refresh", 0)] {
                let reads = p.requests.lock().unwrap().len();
                action(&mut m, command, value);
                assert!(latest(&m).busy);
                step(&mut m).await;
                assert_eq!(p.requests.lock().unwrap().len(), reads + 1);
                assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 20);
                assert!(!latest(&m).busy);
            }
            assert_eq!(latest(&m).knobs.discovery, 4);
            assert_eq!(dj_appends(&m), appends, "Preview triggers must preserve the retry cap");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn watch_on_reopened_page_debounces_and_renders_only_visible_changes() {
        for capped in [false, true] {
            let (mut m, p) = background_dj(capped).await;
            idle_watch(&mut m, &p).await;
            m.open(Route::SmartDj, Open::Push);
            step(&mut m).await;
            let reads = p.requests.lock().unwrap().len();
            let renders = dj_renders(&m);
            let revision = latest(&m).revision;
            m.dj_changed();
            m.dj_changed();
            tokio::time::advance(Duration::from_secs(9)).await;
            tokio::task::yield_now().await;
            assert!(m.internal_rx.try_recv().is_err());
            assert_eq!(dj_renders(&m), renders);
            assert_eq!(latest(&m).revision, revision);
            assert_eq!(p.requests.lock().unwrap().len(), reads);
            tokio::time::advance(Duration::from_secs(1)).await;
            step(&mut m).await;
            assert!(latest(&m).busy);
            assert_eq!(dj_renders(&m), renders + 1);
            step(&mut m).await;
            assert_eq!(p.requests.lock().unwrap().len(), reads + 1);
            assert_eq!(p.requests.lock().unwrap().last().unwrap().n, 20);
            assert!(!latest(&m).busy);
            assert_eq!(dj_renders(&m), renders + 2);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn watch_notification_does_not_render_an_unchanged_preview() {
        let (mut m, _tx, _p) = setup();
        m.open(Route::SmartDj, Open::Push);
        step(&mut m).await;
        let renders = dj_renders(&m);
        let view = latest(&m);
        m.dj_changed();
        assert_eq!(dj_renders(&m), renders);
        assert_eq!(latest(&m), view);
    }

}
