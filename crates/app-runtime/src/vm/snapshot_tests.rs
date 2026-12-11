mod snapshot_tests {
    use super::*;
    use crate::{
        listening_history::Status,
        playlist_snapshots::{self as service, Write},
        smart_playlists::Job,
        vm::ports::ListeningHistoryPort,
    };
    use ytm_core::history::snapshots::{Snapshot, Source};
    struct Local {
        status: watch::Sender<Status>,
        changes: watch::Sender<u64>,
        snapshots: Mutex<Vec<Snapshot>>,
        writes: Mutex<Vec<Write>>,
        fail: Mutex<bool>,
        reads: std::sync::atomic::AtomicUsize,
        read_gate: Mutex<Option<oneshot::Receiver<()>>>,
        gate: Mutex<Option<oneshot::Receiver<()>>>,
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
                snapshots: Mutex::new(vec![]),
                writes: Mutex::new(vec![]),
                fail: Mutex::new(false),
                reads: std::sync::atomic::AtomicUsize::new(0),
                read_gate: Mutex::new(None),
                gate: Mutex::new(None),
            })
        }
    }
    impl ListeningHistoryPort for Local {
        fn status(&self) -> watch::Receiver<Status> {
            self.status.subscribe()
        }
        fn changes(&self) -> watch::Receiver<u64> {
            self.changes.subscribe()
        }
        fn configure_index(&self, _: bool) {}
        fn refresh_index(&self) {}
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            watch::channel(Default::default()).1
        }
        fn action(
            &self,
            _: Option<u64>,
            _: String,
            _: crate::listening_history::Action,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async {})
        }
        fn snapshot_read(&self, _: Option<u64>, _: String, _: String) -> service::ReadJob<'_> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let gate = self.read_gate.lock().unwrap().take();
            let result = if *self.fail.lock().unwrap() {
                Err("Synthetic failure".into())
            } else {
                Ok(self.snapshots.lock().unwrap().clone())
            };
            Box::pin(async move {
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                result
            })
        }
        fn snapshot_write(&self, _: Option<u64>, _: String, request: Write) -> Job<'_, String> {
            self.writes.lock().unwrap().push(request.clone());
            let gate = self.gate.lock().unwrap().take();
            Box::pin(async move {
                if let Some(g) = gate {
                    g.await.unwrap();
                }
                if *self.fail.lock().unwrap() {
                    return Err("Synthetic write failure".into());
                }
                if let Write::Delete(id) = request {
                    self.snapshots.lock().unwrap().retain(|s| s.id != id);
                }
                Ok(service::UNCHANGED.into())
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
    fn snapshot(id: i64, ids: &[&str]) -> Snapshot {
        Snapshot {
            id,
            playlist_id: "PLtest".into(),
            title: "Test playlist".into(),
            taken_at: id,
            source: Source::Manual,
            tracks: ids.iter().map(|id| track(id)).collect(),
        }
    }
    fn setup() -> (Model, Arc<Local>) {
        let (mut m, _) = model_for_test();
        let local = Local::new();
        m.history = Some(local.clone());
        m.health.signed_in = true;
        (m, local)
    }
    #[tokio::test]
    async fn snapshot_mutation_observations_balance_overlap_and_failure() {
        for snapshot_first in [false, true] {
            for fail in [false, true] {
                let (mut m, l) = setup();
                let (release, gate) = oneshot::channel();
                *l.gate.lock().unwrap() = Some(gate);
                m.page = PageState::loading(Route::Playlist("PLtest".into()));
                m.browse.reply("page:playlist:PLtest", move || {
                    if fail {
                        Err(network())
                    } else {
                        Ok(playlist("PLtest", &["aaaaaaaaaaa"]))
                    }
                });
                m.snapshot_header(HeaderAction::SnapshotSave);
                assert_eq!(m.mutations, 1);
                assert_eq!(
                    m.ui.1.lock().unwrap().iter().rev().find_map(|r| {
                        if let Recorded::Mutations(_, n) = r {
                            Some(*n)
                        } else {
                            None
                        }
                    }),
                    Some(1),
                    "snapshot begin must be observed"
                );
                m.toggle_like("aaaaaaaaaaa");
                // Hold both actual actor replies, then deliver in either order.
                let _ = release.send(());
                let mut snapshot_done = None;
                let mut like_done = None;
                while snapshot_done.is_none() || like_done.is_none() {
                    let event = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    match event {
                        Internal::Snapshot(snapshot_model::Event::Wrote { .. }) => {
                            snapshot_done = Some(event)
                        }
                        Internal::LikeDone { .. } => like_done = Some(event),
                        other => m.internal(other),
                    }
                }
                let (first, second) = if snapshot_first {
                    (snapshot_done, like_done)
                } else {
                    (like_done, snapshot_done)
                };
                m.internal(first.unwrap());
                assert_eq!(m.mutations, 1);
                m.internal(second.unwrap());
                assert_eq!(m.mutations, 0);
                let counts: Vec<_> =
                    m.ui.1
                        .lock()
                        .unwrap()
                        .iter()
                        .filter_map(|r| {
                            if let Recorded::Mutations(_, n) = r {
                                Some(*n)
                            } else {
                                None
                            }
                        })
                        .collect();
                assert_eq!(
                    counts,
                    [1, 2, 1, 0],
                    "snapshot_first={snapshot_first}, fail={fail}"
                );
            }
        }
    }
    #[tokio::test]
    async fn snapshot_export_delete_observe_success_error_and_fenced_completion() {
        for delete in [false, true] {
            for outcome in 0..4 {
                let (mut m, l) = setup();
                *l.snapshots.lock().unwrap() = vec![snapshot(1, &[])];
                m.open(
                    Route::PlaylistSnapshot {
                        playlist_id: "PLtest".into(),
                        snapshot_id: 1,
                    },
                    Open::Push,
                );
                step(&mut m).await;
                m.ui.1.lock().unwrap().clear();
                if delete {
                    m.snapshot_header(HeaderAction::SnapshotDelete);
                    m.snapshot_header(HeaderAction::SnapshotCancelDelete);
                    assert_eq!(m.mutations, 0);
                    assert!(l.writes.lock().unwrap().is_empty());
                    m.snapshot_header(HeaderAction::SnapshotDelete);
                }
                *l.fail.lock().unwrap() = outcome == 1;
                m.snapshot_header(if delete {
                    HeaderAction::SnapshotConfirmDelete
                } else {
                    HeaderAction::SnapshotExport
                });
                assert_eq!(m.mutations, 1);
                let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
                if outcome == 2 {
                    m.epoch += 1;
                }
                if outcome == 3 {
                    m.page.route = Route::Home;
                    m.seq += 1;
                }
                m.internal(done);
                assert_eq!(m.mutations, 0);
                let counts: Vec<_> =
                    m.ui.1
                        .lock()
                        .unwrap()
                        .iter()
                        .filter_map(|r| {
                            if let Recorded::Mutations(_, n) = r {
                                Some(*n)
                            } else {
                                None
                            }
                        })
                        .collect();
                assert_eq!(counts, [1, 0]);
                if outcome >= 2 {
                    assert!(!m.ui.1.lock().unwrap().iter().any(|r| matches!(r, Recorded::Update(u) if matches!(u.as_ref(), UiUpdate::Toast(Some(_))))));
                }
            }
        }
    }
    #[tokio::test]
    async fn first_snapshot_has_artist_only_until_a_real_base_is_selected() {
        let (mut m, l) = setup();
        let mut first = snapshot(1, &["aaaaaaaaaaa"]);
        first.tracks[0].artists = vec![ytm_core::models::ArtistRef {
            id: None,
            name: "Synthetic artist".into(),
        }];
        first.tracks[0].album = Some(ytm_core::models::AlbumRef {
            id: None,
            name: "Synthetic album".into(),
        });
        *l.snapshots.lock().unwrap() = vec![first];
        m.open(
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 1,
            },
            Open::Push,
        );
        step(&mut m).await;
        assert!(m.page.sections.iter().any(|s| matches!(s, Section::SnapshotCompare { labels, selected: 0 } if labels[0] == "No earlier snapshot")));
        let subtitles = || {
            m.flat()
                .into_iter()
                .filter_map(|r| match r {
                    FlatRow::Row { row, .. } => Some(row.subtitle),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(subtitles(), ["Synthetic artist"]);
        assert!(
            !m.page
                .sections
                .iter()
                .any(|s| matches!(s, Section::Title { text, .. } if text == "Removed"))
        );
        // A stored empty base is a real comparison, unlike an absent base.
        l.snapshots.lock().unwrap().push(snapshot(0, &[]));
        m.open(m.page.route.clone(), Open::Reload);
        step(&mut m).await;
        assert!(m.flat().iter().any(|r| matches!(r, FlatRow::Row { row, .. } if row.subtitle.starts_with("Added · Synthetic artist"))));
    }
    #[tokio::test]
    async fn snapshot_export_request_uses_local_timestamp_and_preserves_existing_file() {
        let (mut m, l) = setup();
        let mut selected = snapshot(1, &["aaaaaaaaaaa"]);
        selected.title = "dingue".into();
        selected.taken_at = 1_792_624_758;
        *l.snapshots.lock().unwrap() = vec![selected.clone()];
        m.open(
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 1,
            },
            Open::Push,
        );
        step(&mut m).await;
        m.snapshot_header(HeaderAction::SnapshotExport);
        step(&mut m).await;
        let requests = l.writes.lock().unwrap();
        let Write::Export(exported) = &requests[0] else {
            panic!("expected snapshot export")
        };
        let dir = tempfile::tempdir().unwrap();
        let stamp = crate::listening_history::local_date(selected.taken_at, true);
        assert_eq!(stamp.len(), 15);
        assert_eq!(&stamp[8..9], "-");
        let base = format!("ytm-revamped-snapshot-dingue-{stamp}");
        let name = service::export(dir.path(), exported).unwrap();
        assert_eq!(name, format!("{base}.json"));
        let bytes = std::fs::read(dir.path().join(&name)).unwrap();
        assert_eq!(
            service::export(dir.path(), exported).unwrap(),
            format!("{base}-1.json")
        );
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
    #[tokio::test]
    async fn snapshot_headers_prefer_playlist_art_then_selected_first_track_then_placeholder() {
        const PLAYLIST: &str = "https://i.ytimg.com/vi/playlist/hqdefault.jpg";
        const TRACK: &str = "https://i.ytimg.com/vi/aaaaaaaaaaa/hqdefault.jpg";
        const OLDER: &str = "https://i.ytimg.com/vi/bbbbbbbbbbb/hqdefault.jpg";
        for (stored, pinned, track_art, expected) in [
            (Some(PLAYLIST), None, Some(TRACK), Some(PLAYLIST)),
            (None, Some(PLAYLIST), Some(TRACK), Some(PLAYLIST)),
            (None, None, Some(TRACK), Some(TRACK)),
            (
                Some("https://example.test/invalid"),
                None,
                Some(TRACK),
                Some(TRACK),
            ),
            (None, None, Some("https://example.test/invalid"), None),
            (None, None, None, None),
        ] {
            let (mut m, l) = setup();
            let mut newest = snapshot(2, &["aaaaaaaaaaa"]);
            newest.tracks[0].thumbnail = track_art.map(str::to_owned);
            let mut older = snapshot(1, &["bbbbbbbbbbb"]);
            older.tracks[0].thumbnail = Some(OLDER.into());
            *l.snapshots.lock().unwrap() = vec![newest, older];
            let PageData::Playlist(mut p) = playlist("PLtest", &[]) else {
                panic!()
            };
            p.thumbnail = stored.map(str::to_owned);
            let mut page = PageState::loading(Route::Playlist("PLtest".into()));
            m.fill(&mut page, &PageData::Playlist(p));
            page.freshness = Freshness::Fresh;
            m.page = page;
            if let Some(url) = pinned {
                m.settings
                    .toggle_pin("PLtest", "Test playlist", Some(url.into()));
            }
            for route in [
                Route::PlaylistHistory("PLtest".into()),
                Route::PlaylistSnapshot {
                    playlist_id: "PLtest".into(),
                    snapshot_id: 2,
                },
            ] {
                m.open(route, Open::Push);
                step(&mut m).await;
                let Section::Header(h) = &m.page.sections[0] else {
                    panic!("missing header")
                };
                assert_eq!(h.thumbnail.as_deref(), expected);
            }
            m.open(
                Route::PlaylistSnapshot {
                    playlist_id: "PLtest".into(),
                    snapshot_id: 1,
                },
                Open::Push,
            );
            step(&mut m).await;
            let Section::Header(h) = &m.page.sections[0] else {
                panic!("missing header")
            };
            assert_eq!(
                h.thumbnail.as_deref(),
                if expected == Some(PLAYLIST) {
                    expected
                } else {
                    Some(OLDER)
                }
            );
            // Neither playlist art nor track fallback may leak to another playlist.
            l.snapshots.lock().unwrap().clear();
            m.open(Route::PlaylistHistory("PLother".into()), Open::Push);
            step(&mut m).await;
            let Section::Header(h) = &m.page.sections[0] else {
                panic!("missing header")
            };
            assert_eq!(h.thumbnail, None);
        }
    }
    #[tokio::test]
    async fn empty_signed_out_pending_error_retry_and_local_routes() {
        let (mut m, l) = setup();
        m.page = PageState::loading(Route::Playlist("PLtest".into()));
        m.page.title = "Named playlist".into();
        let route = Route::PlaylistHistory("PLtest".into());
        assert!(route.request().is_none());
        m.open(route.clone(), Open::Push);
        step(&mut m).await;
        assert_eq!(m.page.title, "Named playlist");
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Status(t) if t.contains("No snapshots yet")))
        );
        m.health.signed_in = false;
        m.open(route.clone(), Open::Reload);
        assert!(matches!(&m.page.sections[0],Section::Status(s) if s.starts_with("Sign in")));
        m.health.signed_in = true;
        l.status
            .send_modify(|s| s.account = Some("pending:1".into()));
        m.open(route.clone(), Open::Reload);
        assert!(matches!(&m.page.sections[0],Section::Status(s) if s.starts_with("Waiting")));
        l.status.send_modify(|s| s.account = Some("a".repeat(64)));
        *l.fail.lock().unwrap() = true;
        m.open(route.clone(), Open::Reload);
        step(&mut m).await;
        assert!(matches!(m.page.freshness, Freshness::Failed(_)));
        *l.fail.lock().unwrap() = false;
        m.open(route, Open::Reload);
        step(&mut m).await;
        assert_eq!(m.page.freshness, Freshness::Fresh);
    }
    #[tokio::test]
    async fn timeline_markers_bases_queue_export_delete_and_no_remote_mutations() {
        let (mut m, l) = setup();
        *l.snapshots.lock().unwrap() = vec![
            snapshot(3, &["bbbbbbbbbbb", "aaaaaaaaaaa", "ddddddddddd"]),
            snapshot(2, &["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"]),
            snapshot(1, &["aaaaaaaaaaa"]),
        ];
        m.open(Route::PlaylistHistory("PLtest".into()), Open::Push);
        step(&mut m).await;
        let rows = m.flat();
        assert!(rows.iter().any(
            |r| matches!(r,FlatRow::Row{row,..} if row.subtitle.contains("+1 · −1 · 1 moved"))
        ));
        m.activate(1, None);
        step(&mut m).await;
        assert_eq!(
            m.page.route,
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 3
            }
        );
        assert!(
            m.flat()
                .iter()
                .any(|r| matches!(r,FlatRow::Row{row,..} if row.subtitle.starts_with("Added")))
        );
        assert!(
            m.flat()
                .iter()
                .any(|r| matches!(r,FlatRow::Row{row,..} if row.subtitle.starts_with("Moved")))
        );
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Title{text,..} if text=="Removed"))
        );
        m.snapshot_compare(1);
        assert!(
            !m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Title{text,..} if text=="Removed"))
        );
        m.snapshot_header(HeaderAction::SnapshotPlay);
        m.snapshot_header(HeaderAction::SnapshotAdd);
        let commands = m.player.commands.lock().unwrap().clone();
        assert!(commands.iter().any(|c| c.starts_with("PlayNow")));
        assert!(commands.iter().any(|c| c.starts_with("Add(")));
        assert!(commands.iter().all(|c| !c.contains("ccccccccccc")));
        m.snapshot_header(HeaderAction::SnapshotExport);
        step(&mut m).await;
        assert!(matches!(&l.writes.lock().unwrap()[0],Write::Export(s) if s.id==3));
        // A read is queued by the successful local write.
        step(&mut m).await;
        for action in [
            MenuAction::Like,
            MenuAction::AddToPlaylist,
            MenuAction::RemoveFromPlaylist,
        ] {
            m.menu(action, Row::from_track(&track("aaaaaaaaaaa")), None);
        }
        assert!(m.browse.calls.lock().unwrap().is_empty());
        m.snapshot_header(HeaderAction::SnapshotConfirmDelete);
        assert_eq!(l.writes.lock().unwrap().len(), 1);
        m.snapshot_header(HeaderAction::SnapshotDelete);
        m.snapshot_header(HeaderAction::SnapshotConfirmDelete);
        step(&mut m).await;
        assert_eq!(m.page.route, Route::PlaylistHistory("PLtest".into()));
        assert!(matches!(&l.writes.lock().unwrap()[1], Write::Delete(3)));
    }
    #[tokio::test]
    async fn manual_full_load_refuses_partial_and_reports_unchanged_with_recording_off() {
        for partial in [false, true] {
            let (mut m, l) = setup();
            m.settings.listening_history = false;
            let PageData::Playlist(mut p) = playlist("PLtest", &["aaaaaaaaaaa"]) else {
                panic!()
            };
            p.cursor = Some("next".into());
            m.browse
                .reply("page:playlist:PLtest", move || Ok(PageData::Playlist(p)));
            m.browse.reply("more:next", move || {
                if partial {
                    Err(network())
                } else {
                    Ok(PageData::More(MorePage {
                        entries: vec![PlaylistEntry {
                            track: track("bbbbbbbbbbb"),
                            set_video_id: None,
                        }],
                        ..Default::default()
                    }))
                }
            });
            m.page = PageState::loading(Route::Playlist("PLtest".into()));
            m.snapshot_header(HeaderAction::SnapshotSave);
            step(&mut m).await;
            assert_eq!(l.writes.lock().unwrap().len(), usize::from(!partial));
            let expected = if partial {
                service::PARTIAL
            } else {
                service::UNCHANGED
            };
            assert!(
                m.ui.all()
                    .iter()
                    .any(|u| matches!(u,UiUpdate::Toast(Some(t)) if t==expected))
            );
        }
    }
    #[tokio::test]
    async fn current_partial_and_stale_completions_are_fenced() {
        let (mut m, l) = setup();
        *l.snapshots.lock().unwrap() = vec![
            snapshot(2, &["aaaaaaaaaaa", "bbbbbbbbbbb"]),
            snapshot(1, &["aaaaaaaaaaa"]),
        ];
        m.open(
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 2,
            },
            Open::Push,
        );
        step(&mut m).await;
        let PageData::Playlist(mut p) = playlist("PLtest", &["aaaaaaaaaaa"]) else {
            panic!()
        };
        p.cursor = Some("bad".into());
        m.browse
            .reply("page:playlist:PLtest", move || Ok(PageData::Playlist(p)));
        m.browse.reply("more:bad", || Err(network()));
        m.snapshot_compare(1);
        step(&mut m).await;
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Warning(t) if t.contains("partial")))
        );
        assert!(m.flat().iter().any(|r|matches!(r,FlatRow::Row{row,..} if row.subtitle.starts_with("Not in loaded current tracks"))));
        // A result from an earlier route generation cannot overwrite the current page.
        let token = m.snapshots.token;
        let scope = m.snapshots.scope.clone().unwrap();
        m.open(Route::PlaylistHistory("PLother".into()), Open::Push);
        m.snapshot_event(snapshot_model::Event::Read {
            token,
            scope: scope.clone(),
            result: Err("stale".into()),
        });
        assert!(!matches!(m.page.freshness, Freshness::Failed(_)));
        l.status.send_modify(|s| s.account = Some("b".repeat(64)));
        m.snapshot_event(snapshot_model::Event::Read {
            token: m.snapshots.token,
            scope,
            result: Err("wrong account".into()),
        });
        assert!(!matches!(m.page.freshness, Freshness::Failed(_)));
    }
    #[tokio::test(start_paused = true)]
    async fn watch_refresh_survives_a_concurrent_write_and_throttles() {
        let (mut m, l) = setup();
        *l.snapshots.lock().unwrap() = vec![snapshot(2, &["aaaaaaaaaaa"]), snapshot(1, &[])];
        m.open(
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 2,
            },
            Open::Push,
        );
        step(&mut m).await;
        let (release, gate) = oneshot::channel();
        *l.gate.lock().unwrap() = Some(gate);
        m.snapshot_header(HeaderAction::SnapshotExport);
        tokio::task::yield_now().await;
        m.snapshots_changed();
        m.snapshots_changed();
        tokio::time::advance(Duration::from_secs(9)).await;
        assert!(m.internal_rx.try_recv().is_err());
        l.snapshots.lock().unwrap()[0].title = "Updated during export".into();
        tokio::time::advance(Duration::from_secs(1)).await;
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(m.page.title, "Updated during export");
        release.send(()).unwrap();
        step(&mut m).await;
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u,UiUpdate::Toast(Some(t)) if t==service::UNCHANGED))
        );
    }
    #[tokio::test]
    async fn full_loader_caps_tracks_pages_and_repeated_cursors() {
        for mode in 0..3 {
            let (m, _) = setup();
            let PageData::Playlist(mut p) = playlist("PLtest", &["aaaaaaaaaaa"]) else {
                panic!()
            };
            if mode == 0 {
                p.entries = (0..5001)
                    .map(|_| PlaylistEntry {
                        track: track("aaaaaaaaaaa"),
                        set_video_id: None,
                    })
                    .collect();
            } else {
                p.cursor = Some("page1".into());
            }
            m.browse
                .reply("page:playlist:PLtest", move || Ok(PageData::Playlist(p)));
            let pages = if mode == 1 {
                49
            } else if mode == 2 {
                1
            } else {
                0
            };
            for i in 1..=pages {
                m.browse.reply(&format!("more:page{i}"), move || {
                    Ok(PageData::More(MorePage {
                        cursor: Some(format!("page{}", if mode == 2 { i } else { i + 1 })),
                        ..Default::default()
                    }))
                });
            }
            let loaded = service::load(m.browse.as_ref(), "PLtest").await.unwrap();
            assert!(loaded.partial);
            assert!(loaded.tracks.len() <= 5000);
            assert!(m.browse.calls.lock().unwrap().len() <= 50);
        }
    }
    #[tokio::test(start_paused = true)]
    async fn watch_does_not_abort_a_slow_current_comparison() {
        let (mut m, l) = setup();
        *l.snapshots.lock().unwrap() = vec![
            snapshot(2, &["aaaaaaaaaaa", "bbbbbbbbbbb"]),
            snapshot(1, &[]),
        ];
        m.open(
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 2,
            },
            Open::Push,
        );
        step(&mut m).await;
        let release = m.browse.gated("page:playlist:PLtest", || {
            Ok(playlist("PLtest", &["aaaaaaaaaaa"]))
        });
        m.snapshot_compare(1);
        tokio::task::yield_now().await;
        m.snapshots_changed();
        tokio::time::advance(Duration::from_secs(11)).await;
        // Database refreshes meet their deadline without aborting the current fetch.
        step(&mut m).await;
        step(&mut m).await;
        release.send(()).unwrap();
        step(&mut m).await;
        assert!(m.flat().iter().any(
            |r| matches!(r,FlatRow::Row{row,..} if row.subtitle.starts_with("Removed since"))
        ));
    }

    async fn settle() {
        for _ in 0..250 {
            tokio::task::yield_now().await;
        }
    }
    fn latest(ui: &FakeUi) -> PageView {
        ui.pages().last().expect("VM emitted no page").clone()
    }
    fn header_action(tx: &mpsc::UnboundedSender<UiCommand>, ui: &FakeUi, action: HeaderAction) {
        let p = latest(ui);
        let (row, at) = p
            .rows
            .iter()
            .enumerate()
            .find_map(|(i, r)| {
                if let FlatRow::Header(h) = r {
                    h.actions.iter().position(|a| *a == action).map(|j| (i, j))
                } else {
                    None
                }
            })
            .expect("missing header action");
        tx.send(UiCommand::HeaderAction(at, p.generation)).unwrap();
        assert_eq!(row, 0);
    }
    async fn start_snapshot() -> (
        mpsc::UnboundedSender<UiCommand>,
        Arc<FakeUi>,
        Arc<Local>,
        Arc<FakeBrowse>,
        tokio::task::JoinHandle<()>,
    ) {
        let browse = Arc::new(FakeBrowse::default());
        browse.reply("page:home", || {
            Ok(PageData::Home(HomePage {
                shelves: vec![],
                cursor: None,
            }))
        });
        browse.reply("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        let player = Arc::new(FakePlayer {
            commands: Mutex::new(vec![]),
            acknowledgments: Mutex::default(),
            snapshots: Mutex::default(),
            events: broadcast::channel(16).0,
        });
        let ui = Arc::new(FakeUi::default());
        let local = Local::new();
        *local.snapshots.lock().unwrap() = vec![
            snapshot(3, &["bbbbbbbbbbb", "aaaaaaaaaaa", "ddddddddddd"]),
            snapshot(2, &["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"]),
            snapshot(1, &["aaaaaaaaaaa"]),
        ];
        let settings = Settings {
            pinned: vec![crate::settings::Pinned {
                id: "PLtest".into(),
                title: "Synthetic playlist".into(),
                thumbnail: None,
            }],
            ..Settings::default()
        };
        let (model, tx) = AppModel::new(
            browse.clone(),
            player,
            Arc::new(FakeAccount::new(true)),
            ui.clone(),
            settings,
            None,
        );
        let task = tokio::spawn(model.with_history(local.clone()).run());
        settle().await;
        tx.send(UiCommand::OpenPinned(0)).unwrap();
        settle().await;
        header_action(&tx, &ui, HeaderAction::SnapshotHistory);
        settle().await;
        let p = latest(&ui);
        assert_eq!(p.rows.len(), 4, "populated timeline");
        tx.send(UiCommand::Activate {
            generation: p.generation,
            row: 1,
            card: None,
        })
        .unwrap();
        settle().await;
        assert!(
            latest(&ui)
                .rows
                .iter()
                .any(|r| matches!(r, FlatRow::SnapshotCompare { .. }))
        );
        (tx, ui, local, browse, task)
    }
    #[tokio::test(start_paused = true)]
    async fn real_watch_subscription_refresh_control() {
        let (tx, ui, local, _, task) = start_snapshot().await;
        local.snapshots.lock().unwrap()[0].title = "Updated through real watch".into();
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(11)).await;
        settle().await;
        assert_eq!(latest(&ui).title, "Updated through real watch");
        drop(tx);
        task.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn changing_base_must_preserve_pending_real_watch_refresh() {
        let (tx, ui, local, _, task) = start_snapshot().await;
        let before = local.reads.load(Ordering::SeqCst);
        local.snapshots.lock().unwrap()[0].title = "Updated through real watch".into();
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(9)).await;
        tx.send(UiCommand::SnapshotCompare(1, latest(&ui).generation))
            .unwrap();
        settle().await;
        assert_eq!(local.reads.load(Ordering::SeqCst), before);
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        let after = local.reads.load(Ordering::SeqCst);
        let title = latest(&ui).title;
        drop(tx);
        task.await.unwrap();
        assert_eq!(
            title, "Updated through real watch",
            "comparison selection consumed pending refresh; reads before={before}, after={after}"
        );
    }
    fn removed_since_count(page: &PageView) -> usize {
        page.rows
            .iter()
            .filter(
                |r| matches!(r,FlatRow::Row{row,..} if row.subtitle.starts_with("Removed since")),
            )
            .count()
    }
    #[tokio::test(start_paused = true)]
    async fn pending_current_load_must_not_claim_snapshot_tracks_were_removed() {
        let (tx, ui, _, browse, task) = start_snapshot().await;
        let release = browse.gated("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
            .unwrap();
        settle().await;
        let pending = latest(&ui);
        assert!(
            pending
                .rows
                .iter()
                .any(|r| matches!(r,FlatRow::Warning(t) if t.contains("Loading current")))
        );
        let pending_removed = removed_since_count(&pending);
        release.send(()).unwrap();
        settle().await;
        assert_eq!(
            removed_since_count(&latest(&ui)),
            3,
            "a successfully loaded empty current playlist really does remove all three"
        );
        drop(tx);
        task.await.unwrap();
        assert_eq!(
            pending_removed, 0,
            "no current playlist was loaded yet, so removal is unknown"
        );
    }
    #[tokio::test(start_paused = true)]
    async fn failed_current_load_must_not_claim_snapshot_tracks_were_removed() {
        let (tx, ui, local, browse, task) = start_snapshot().await;
        browse.reply("page:playlist:PLtest", || {
            Err(BrowseError::Bridge(BridgeError::Down))
        });
        tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
            .unwrap();
        settle().await;
        let failed = latest(&ui);
        assert_eq!(failed.status_kind, "failed");
        let removed = removed_since_count(&failed);
        assert_eq!(
            removed, 0,
            "a failed fetch is not evidence that any track was removed"
        );
        assert!(failed.status.contains("Couldn't load the current playlist"));
        assert!(
            !failed
                .rows
                .iter()
                .any(|r| matches!(r,FlatRow::Warning(t) if t.contains("Loading current")))
        );
        // A database refresh must preserve the error and Retry must fetch Current again.
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(10)).await;
        settle().await;
        assert_eq!(latest(&ui).status_kind, "failed");
        assert_eq!(removed_since_count(&latest(&ui)), 0);
        browse.reply("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        header_action(&tx, &ui, HeaderAction::SnapshotRetry);
        settle().await;
        assert_eq!(removed_since_count(&latest(&ui)), 3);
        assert_ne!(latest(&ui).status_kind, "failed");
        drop(tx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn real_watch_refresh_survives_cancelled_current_load_before_and_after_deadline() {
        for cancel_at in [9, 11] {
            let (tx, ui, local, browse, task) = start_snapshot().await;
            let before = local.reads.load(Ordering::SeqCst);
            let release = browse.gated("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
            tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
                .unwrap();
            settle().await;
            local.snapshots.lock().unwrap()[0].title = "Changed during current load".into();
            local.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(cancel_at)).await;
            settle().await;
            tx.send(UiCommand::SnapshotCompare(0, latest(&ui).generation))
                .unwrap();
            settle().await;
            if cancel_at < 10 {
                tokio::time::advance(Duration::from_secs(10 - cancel_at)).await;
                settle().await;
            }
            assert_eq!(latest(&ui).title, "Changed during current load");
            assert_eq!(local.reads.load(Ordering::SeqCst), before + 1);
            // A cancelled fetch cannot reintroduce Current markers.
            let _ = release.send(());
            settle().await;
            assert!(
                latest(&ui)
                    .rows
                    .iter()
                    .any(|r| matches!(r, FlatRow::SnapshotCompare { selected: 0, .. }))
            );
            drop(tx);
            task.await.unwrap();
        }
    }
    #[tokio::test(start_paused = true)]
    async fn already_scheduled_watch_refresh_does_not_cancel_current_load() {
        let (tx, ui, local, browse, task) = start_snapshot().await;
        local.snapshots.lock().unwrap()[0].title = "Changed before current load".into();
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(9)).await;
        let release = browse.gated("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
            .unwrap();
        settle().await;
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(latest(&ui).title, "Changed before current load");
        assert_eq!(removed_since_count(&latest(&ui)), 0);
        release.send(()).unwrap();
        settle().await;
        assert_eq!(removed_since_count(&latest(&ui)), 3);
        drop(tx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn real_watch_changes_during_reads_survive_history_and_snapshot_invalidation_paths() {
        for history_page in [false, true] {
            let (tx, ui, local, _, task) = start_snapshot().await;
            if history_page {
                tx.send(UiCommand::Back).unwrap();
                settle().await;
            }
            let before = local.reads.load(Ordering::SeqCst);
            let (release, gate) = oneshot::channel();
            *local.read_gate.lock().unwrap() = Some(gate);
            local.snapshots.lock().unwrap()[0].title = "First change".into();
            local.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(10)).await;
            settle().await;
            assert_eq!(local.reads.load(Ordering::SeqCst), before + 1);
            if !history_page {
                tx.send(UiCommand::SnapshotCompare(1, latest(&ui).generation))
                    .unwrap();
                settle().await;
            }
            local.snapshots.lock().unwrap()[0].title = "Change during read".into();
            local.changes.send_modify(|v| *v += 1);
            settle().await;
            release.send(()).unwrap();
            settle().await;
            assert_eq!(latest(&ui).title, "First change");
            tokio::time::advance(Duration::from_secs(9)).await;
            settle().await;
            assert_eq!(local.reads.load(Ordering::SeqCst), before + 1);
            tokio::time::advance(Duration::from_secs(1)).await;
            settle().await;
            assert_eq!(latest(&ui).title, "Change during read");
            assert_eq!(local.reads.load(Ordering::SeqCst), before + 2);
            drop(tx);
            task.await.unwrap();
        }
    }
    #[tokio::test(start_paused = true)]
    async fn genuinely_empty_current_playlist_marks_all_snapshot_tracks_removed() {
        let (tx, ui, _, browse, task) = start_snapshot().await;
        browse.reply("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
            .unwrap();
        settle().await;
        assert_eq!(removed_since_count(&latest(&ui)), 3);
        assert_ne!(latest(&ui).status_kind, "failed");
        drop(tx);
        task.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn audit_database_refresh_failure_survives_successful_current_completion() {
        let (tx, ui, local, browse, task) = start_snapshot().await;
        let release = browse.gated("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
            .unwrap();
        settle().await;
        local.snapshots.lock().unwrap()[0].title = "Database has a newer title".into();
        *local.fail.lock().unwrap() = true;
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(10)).await;
        settle().await;
        let failed = latest(&ui);
        assert_eq!(
            failed.status_kind, "failed",
            "the database refresh must actually fail before Current completes"
        );
        assert!(failed.status.contains("Synthetic failure"));
        assert_eq!(removed_since_count(&failed), 0);
        release.send(()).unwrap();
        settle().await;
        let completed = latest(&ui);
        let reads = local.reads.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(11)).await;
        settle().await;
        assert_eq!(
            local.reads.load(Ordering::SeqCst),
            reads,
            "no new notification should have retried the failed database read"
        );
        assert_ne!(
            latest(&ui).title,
            "Database has a newer title",
            "a successful Current fetch cannot refresh stored versions"
        );
        eprintln!(
            "before Current completion: kind={:?}, status={:?}; after: kind={:?}, status={:?}; cached_title={:?}; database_reads={}",
            failed.status_kind,
            failed.status,
            completed.status_kind,
            completed.status,
            completed.title,
            reads
        );
        drop(tx);
        task.await.unwrap();
        assert_eq!(
            completed.status_kind, "failed",
            "successful Current loading must not erase the outstanding database-read error: {:?}",
            completed.status
        );
        assert!(completed.status.contains("Synthetic failure"));
    }

    #[tokio::test(start_paused = true)]
    async fn audit_successful_database_refresh_and_current_completion_control() {
        let (tx, ui, local, browse, task) = start_snapshot().await;
        let release = browse.gated("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
        tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
            .unwrap();
        settle().await;
        local.snapshots.lock().unwrap()[0].title = "Successfully refreshed database".into();
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(10)).await;
        settle().await;
        assert_eq!(latest(&ui).title, "Successfully refreshed database");
        release.send(()).unwrap();
        settle().await;
        assert_ne!(latest(&ui).status_kind, "failed");
        assert_eq!(latest(&ui).title, "Successfully refreshed database");
        drop(tx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn database_failure_survives_comparison_renders_and_failed_retry() {
        let (tx, ui, local, browse, task) = start_snapshot().await;
        *local.fail.lock().unwrap() = true;
        local.snapshots.lock().unwrap()[0].title = "Recovered history".into();
        local.changes.send_modify(|v| *v += 1);
        settle().await;
        tokio::time::advance(Duration::from_secs(10)).await;
        settle().await;
        let reads = local.reads.load(Ordering::SeqCst);
        for index in [1, 2, 0] {
            if index == 2 {
                browse.reply("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
            }
            tx.send(UiCommand::SnapshotCompare(index, latest(&ui).generation))
                .unwrap();
            settle().await;
            assert!(latest(&ui).status.contains("Synthetic failure"));
        }
        for action in [
            HeaderAction::SnapshotDelete,
            HeaderAction::SnapshotCancelDelete,
        ] {
            header_action(&tx, &ui, action);
            settle().await;
            assert!(latest(&ui).status.contains("Synthetic failure"));
        }
        assert_eq!(local.reads.load(Ordering::SeqCst), reads);
        header_action(&tx, &ui, HeaderAction::SnapshotReadRetry);
        settle().await;
        assert_eq!(local.reads.load(Ordering::SeqCst), reads + 1);
        assert!(latest(&ui).status.contains("Synthetic failure"));
        *local.fail.lock().unwrap() = false;
        let (release, gate) = oneshot::channel();
        *local.read_gate.lock().unwrap() = Some(gate);
        tx.send(UiCommand::Retry).unwrap();
        settle().await;
        assert!(
            latest(&ui).status.contains("Synthetic failure"),
            "starting a read cannot clear its error"
        );
        release.send(()).unwrap();
        settle().await;
        let recovered = latest(&ui);
        assert_eq!(local.reads.load(Ordering::SeqCst), reads + 2);
        assert_eq!(recovered.title, "Recovered history");
        assert_ne!(recovered.status_kind, "failed");
        assert!(
            recovered
                .rows
                .iter()
                .any(|r| matches!(r, FlatRow::SnapshotCompare { selected: 0, .. }))
        );
        assert!(!recovered.rows.iter().any(|r| matches!(r, FlatRow::Header(h) if h.actions.contains(&HeaderAction::SnapshotReadRetry))));
        drop(tx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn overlapping_failures_have_independent_retries_in_both_orders() {
        for current_fails_first in [false, true] {
            for current_recovers_first in [false, true] {
                let (tx, ui, local, browse, task) = start_snapshot().await;
                let release = browse.gated("page:playlist:PLtest", || {
                    Err(BrowseError::Bridge(BridgeError::Down))
                });
                tx.send(UiCommand::SnapshotCompare(2, latest(&ui).generation))
                    .unwrap();
                settle().await;
                let mut release = Some(release);
                if current_fails_first {
                    release.take().unwrap().send(()).unwrap();
                    settle().await;
                }
                *local.fail.lock().unwrap() = true;
                local.snapshots.lock().unwrap()[0].title = "Recovered history".into();
                local.changes.send_modify(|v| *v += 1);
                settle().await;
                tokio::time::advance(Duration::from_secs(10)).await;
                settle().await;
                if let Some(release) = release {
                    release.send(()).unwrap();
                    settle().await;
                }
                let failed = latest(&ui);
                assert_eq!(failed.status_kind, "failed");
                assert!(failed.status.contains("Synthetic failure"));
                assert!(failed.rows.iter().any(|r| matches!(r, FlatRow::Warning(t) if t.contains("Couldn't load the current playlist"))));
                assert!(failed.rows.iter().any(|r| matches!(r, FlatRow::Header(h) if h.actions.contains(&HeaderAction::SnapshotRetry) && h.actions.contains(&HeaderAction::SnapshotReadRetry))));
                assert_eq!(removed_since_count(&failed), 0);
                let reads = local.reads.load(Ordering::SeqCst);
                let calls = browse.calls.lock().unwrap().len();
                browse.reply("page:playlist:PLtest", || Ok(playlist("PLtest", &[])));
                if current_recovers_first {
                    header_action(&tx, &ui, HeaderAction::SnapshotRetry);
                    settle().await;
                    assert_eq!(local.reads.load(Ordering::SeqCst), reads);
                    assert_eq!(browse.calls.lock().unwrap().len(), calls + 1);
                    assert!(latest(&ui).status.contains("Synthetic failure"));
                    assert_eq!(removed_since_count(&latest(&ui)), 3);
                    *local.fail.lock().unwrap() = false;
                    header_action(&tx, &ui, HeaderAction::SnapshotReadRetry);
                    settle().await;
                } else {
                    *local.fail.lock().unwrap() = false;
                    // General Retry follows the displayed database failure, leaving Current alone.
                    tx.send(UiCommand::Retry).unwrap();
                    settle().await;
                    assert_eq!(local.reads.load(Ordering::SeqCst), reads + 1);
                    assert_eq!(browse.calls.lock().unwrap().len(), calls);
                    assert!(
                        latest(&ui)
                            .status
                            .contains("Couldn't load the current playlist")
                    );
                    assert_eq!(removed_since_count(&latest(&ui)), 0);
                    header_action(&tx, &ui, HeaderAction::SnapshotRetry);
                    settle().await;
                }
                assert_eq!(local.reads.load(Ordering::SeqCst), reads + 1);
                assert_eq!(browse.calls.lock().unwrap().len(), calls + 1);
                assert_eq!(latest(&ui).title, "Recovered history");
                assert_ne!(latest(&ui).status_kind, "failed");
                assert_eq!(removed_since_count(&latest(&ui)), 3);
                drop(tx);
                task.await.unwrap();
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn initial_database_failure_has_working_history_retry() {
        for history in [false, true] {
            let (tx, ui, local, _, task) = start_snapshot().await;
            *local.fail.lock().unwrap() = true;
            if history {
                tx.send(UiCommand::Back).unwrap();
            } else {
                // Reload clears the cached versions before the failed read.
                tx.send(UiCommand::Retry).unwrap();
            }
            settle().await;
            assert!(latest(&ui).status.contains("Synthetic failure"));
            assert!(
                !latest(&ui)
                    .rows
                    .iter()
                    .any(|r| matches!(r, FlatRow::Status(_))),
                "a failed initial read cannot establish an empty or missing snapshot"
            );
            let reads = local.reads.load(Ordering::SeqCst);
            *local.fail.lock().unwrap() = false;
            header_action(&tx, &ui, HeaderAction::SnapshotReadRetry);
            settle().await;
            assert_eq!(local.reads.load(Ordering::SeqCst), reads + 1);
            assert_ne!(latest(&ui).status_kind, "failed");
            assert_eq!(latest(&ui).title, "Test playlist");
            drop(tx);
            task.await.unwrap();
        }
    }
    #[tokio::test(start_paused = true)]
    async fn snapshot_refreshes_and_header_actions_keep_the_visit() {
        let (mut m, l) = setup();
        *l.snapshots.lock().unwrap() = vec![
            snapshot(2, &["aaaaaaaaaaa", "bbbbbbbbbbb"]),
            snapshot(1, &["aaaaaaaaaaa"]),
        ];
        m.open(Route::PlaylistHistory("PLtest".into()), Open::Push);
        step(&mut m).await;
        let visit = latest(&m.ui).visit;
        let from = m.ui.pages().len();
        m.snapshots_changed();
        let msg = tokio::time::timeout(Duration::from_secs(60), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        m.internal(msg); // due
        step(&mut m).await; // read
        let refreshed = m.ui.pages().len();
        assert!(refreshed > from, "no derived refresh");
        m.open(
            Route::PlaylistSnapshot {
                playlist_id: "PLtest".into(),
                snapshot_id: 2,
            },
            Open::Push,
        );
        step(&mut m).await;
        let snapshot_visit = latest(&m.ui).visit;
        assert!(snapshot_visit > visit);
        let from_snapshot = m.ui.pages().len();
        for action in [
            HeaderAction::SnapshotDelete,
            HeaderAction::SnapshotCancelDelete,
        ] {
            let Some(Section::Header(h)) = m.page.sections.first() else {
                panic!("header")
            };
            let index = h.actions.iter().position(|a| *a == action).unwrap();
            m.command(UiCommand::HeaderAction(index, m.generation));
        }
        let pages = m.ui.pages();
        assert!(pages[from..refreshed].iter().all(|p| p.visit == visit));
        assert_eq!(pages.len(), from_snapshot + 2);
        assert!(
            pages[from_snapshot..]
                .iter()
                .all(|p| p.visit == snapshot_visit)
        );
    }
}
