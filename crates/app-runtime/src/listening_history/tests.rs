use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CountEvent {
    Before,
    After,
    Published,
}
pub(super) type CountHook = Box<dyn FnMut(CountEvent, Option<u64>) + Send>;

async fn wait_text(history: &ListeningHistory, expected: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        history
            .status()
            .wait_for(|s| s.text == expected)
            .await
            .unwrap();
    })
    .await
    .unwrap();
}

fn completed_play(started_at: i64) -> ytm_core::history::Play {
    let PlayFact::Start { mut play, .. } = fact(1, None) else {
        unreachable!()
    };
    play.started_at = started_at;
    play.ended_at = Some(started_at + 1);
    play.outcome = ytm_core::history::Outcome::Completed;
    play
}

#[tokio::test]
async fn startup_and_scope_ack_precede_count_queries_then_exact_count_arrives() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let key = account_key("abc123XYZ||");
    {
        let mut db = HistoryDb::open(&path).unwrap();
        db.resolve(7, &key).unwrap();
        for _ in 0..1025 {
            db.insert(None, &completed_play(50)).unwrap();
            db.insert(Some(7), &completed_play(100)).unwrap();
        }
    }
    let queries = Arc::new(AtomicU64::new(0));
    let observed = queries.clone();
    let (release, gate) = std::sync::mpsc::channel();
    let hook: CountHook = Box::new(move |event, session| {
        assert_eq!(
            session,
            Some(7),
            "must not scan the initial signed-out scope"
        );
        if event == CountEvent::Before && observed.load(Ordering::SeqCst) == 0 {
            gate.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        if event == CountEvent::After {
            observed.fetch_add(1, Ordering::SeqCst);
        }
    });
    let h = ListeningHistory::start_with(path, 256, downloads, Some(hook));
    h.status().wait_for(|s| s.available).await.unwrap();
    assert_eq!(queries.load(Ordering::SeqCst), 0);
    h.scope(Some(7)).await;
    assert_eq!(queries.load(Ordering::SeqCst), 0);
    assert_eq!(h.status().borrow().text, COUNTING);
    assert_eq!(h.status().borrow().account.as_deref(), Some(key.as_str()));
    release.send(()).unwrap();
    wait_text(&h, &format!("1025 plays since {}", local_date(100, false))).await;
    assert_eq!(queries.load(Ordering::SeqCst), 4);
    assert!(h.finish().await);
}

#[tokio::test]
async fn late_count_is_discarded_and_queued_scopes_are_coalesced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let mut db = HistoryDb::open(&path).unwrap();
        db.resolve(1, &account_key("abc123XYZ||")).unwrap();
        db.resolve(2, &account_key("def456XYZ||")).unwrap();
        db.insert(Some(2), &completed_play(100)).unwrap();
    }
    let (entered, mut events) = mpsc::unbounded_channel();
    let (release, gate) = std::sync::mpsc::channel();
    let hook: CountHook = Box::new(move |event, session| {
        if event != CountEvent::Before {
            entered.send((event, session)).unwrap();
        }
        if event == CountEvent::After {
            gate.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    });
    let h = ListeningHistory::start_with(path, 256, downloads, Some(hook));
    h.scope(None).await;
    // Hold the completed empty signed-out count before it can publish.
    assert_eq!(events.recv().await.unwrap(), (CountEvent::After, None));
    let (ack1, done1) = oneshot::channel();
    let (ack2, done2) = oneshot::channel();
    h.tx.send(Message::Scope(Some(1), ack1)).await.unwrap();
    h.tx.send(Message::Scope(Some(2), ack2)).await.unwrap();
    release.send(()).unwrap();
    done1.await.unwrap();
    done2.await.unwrap();
    assert_eq!(events.recv().await.unwrap(), (CountEvent::After, Some(2)));
    let current = h.status().borrow().clone();
    assert_eq!(current.session, Some(2));
    assert_eq!(
        current.text, COUNTING,
        "late empty count must not be published"
    );
    release.send(()).unwrap();
    assert_eq!(events.recv().await.unwrap(), (CountEvent::After, Some(2)));
    release.send(()).unwrap();
    wait_text(&h, &format!("1 play since {}", local_date(100, false))).await;
    assert_eq!(
        events.recv().await.unwrap(),
        (CountEvent::Published, Some(2))
    );
    assert!(
        events.try_recv().is_err(),
        "only the latest queued scope is counted"
    );
    assert!(h.finish().await);
}

#[tokio::test]
async fn status_count_tracks_insert_rekey_delete_and_interrupted_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let key = account_key("abc123XYZ||");
    let h = ListeningHistory::start(path.clone());
    h.scope(Some(1)).await;
    assert_eq!(h.status().borrow().text, WAITING);
    h.resolve(1, key.clone()).await;
    wait_text(&h, "No plays recorded yet").await;
    h.emit(fact(1, Some(1)));
    wait_text(&h, &format!("1 play since {}", local_date(100, false))).await;
    h.emit(fact(2, Some(2)));
    h.resolve(2, key.clone()).await;
    wait_text(&h, &format!("2 plays since {}", local_date(100, false))).await;
    h.action(Some(1), key, Action::Delete).await;
    wait_text(&h, "No plays recorded yet").await;
    h.emit(fact(3, Some(1)));
    wait_text(&h, &format!("1 play since {}", local_date(100, false))).await;
    assert!(h.finish().await);
    let h = ListeningHistory::start(path.clone());
    h.scope(Some(1)).await;
    wait_text(&h, &format!("1 play since {}", local_date(100, false))).await;
    assert!(h.finish().await);
    let db = HistoryDb::open_read_only(&path).unwrap();
    assert_eq!(
        db.export(Some(1), 200).unwrap()["plays"][0]["outcome"],
        "interrupted"
    );
}
#[test]
fn hash_is_namespaced_golden_and_raw_id_is_never_persisted() {
    let raw = "abc123XYZ||";
    let key = account_key(raw);
    assert_eq!(key.len(), 64);
    assert_ne!(key, account_key("abc123XYZ||fakePage"));
    assert_ne!(
        account_key("abc123XYZ||fakePage"),
        account_key("abc123XYZ||otherPage")
    );
    assert_ne!(
        key,
        format!(
            "{:x}",
            Sha256::digest(format!("ytm-revamped/history-account/v1\0{raw}"))
        )
    );
    assert_ne!(key, format!("{:x}", Sha256::digest(raw)));
    assert_eq!(
        key,
        "3f66d590910d8a98a77055643064c9b3ca3375e3d989dca0f5de3d99627ffe6b"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let mut db = HistoryDb::open(&path).unwrap();
        db.resolve(1, &key).unwrap();
        assert!(!db.export(Some(1), 1).unwrap().to_string().contains(raw));
    }
    assert!(
        !std::fs::read(&path)
            .unwrap()
            .windows(raw.len())
            .any(|b| b == raw.as_bytes())
    );
}
#[test]
fn atomic_export_never_clobbers_and_omits_account() {
    let dir = tempfile::tempdir().unwrap();
    let value =
        serde_json::json!({"format":"ytm-revamped-history","version":1,"exported_at":1,"plays":[]});
    let a = export_file(dir.path(), &value, 1).unwrap();
    let b = export_file(dir.path(), &value, 1).unwrap();
    assert_ne!(a, b);
    assert!(b.ends_with("-1.json"));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(dir.path().join(a)).unwrap())
            .unwrap(),
        value
    );
}
#[tokio::test]
async fn full_queue_is_nonblocking_and_counts_every_drop() {
    let (tx, mut rx) = mpsc::channel(1);
    let (_, status) = watch::channel(Status::default());
    let history = ListeningHistory {
        export_directory: Arc::new(|| downloads().map(Destination::Default)),
        snapshot_writes: tokio::sync::Mutex::new(()),
        snapshot_capture_pause: std::sync::Mutex::new(None),
        path: PathBuf::new(),
        changes: watch::channel(0).1,
        smart_reads: Arc::new(tokio::sync::Semaphore::new(1)),
        tx,
        status,
        dropped: AtomicU64::new(0),
        index_control: watch::channel(crate::library_index::Control::default()).0,
        index_epoch: Arc::new(AtomicU64::new(0)),
        index_status: watch::channel(crate::library_index::Status::default()).0,
    };
    let fact = PlayFact::Checkpoint {
        id: 1,
        played_s: 1.,
        max_position_s: 1.,
    };
    history.emit(fact.clone());
    for _ in 0..100 {
        history.emit(fact.clone());
    }
    assert_eq!(history.dropped(), 100);
    assert!(matches!(rx.try_recv(), Ok(Message::Fact(_))));
}
#[tokio::test(start_paused = true)]
async fn shutdown_wait_has_a_two_second_bound() {
    let (tx, _rx) = mpsc::channel(1);
    let (_, status) = watch::channel(Status::default());
    let history = ListeningHistory {
        export_directory: Arc::new(|| downloads().map(Destination::Default)),
        snapshot_writes: tokio::sync::Mutex::new(()),
        snapshot_capture_pause: std::sync::Mutex::new(None),
        path: PathBuf::new(),
        changes: watch::channel(0).1,
        smart_reads: Arc::new(tokio::sync::Semaphore::new(1)),
        tx,
        status,
        dropped: AtomicU64::new(0),
        index_control: watch::channel(crate::library_index::Control::default()).0,
        index_epoch: Arc::new(AtomicU64::new(0)),
        index_status: watch::channel(crate::library_index::Status::default()).0,
    };
    let start = tokio::time::Instant::now();
    assert!(!history.finish().await);
    assert_eq!(start.elapsed(), Duration::from_secs(2));
}

fn fact(id: u64, session: Option<u64>) -> PlayFact {
    PlayFact::Start {
        id,
        session,
        play: ytm_core::history::Play::start(
            &ytm_core::models::Track {
                video_id: "fake-video".into(),
                title: "Private synthetic title".into(),
                artists: vec![],
                album: None,
                duration_s: Some(200),
                thumbnail: None,
            },
            false,
            100,
        ),
    }
}
#[tokio::test]
async fn writer_orders_facts_resolves_pending_and_flushes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let history = ListeningHistory::start(path.clone());
    history.scope(Some(1)).await;
    assert_eq!(history.status().borrow().text, WAITING);
    // A completion whose insert was dropped must neither create a row nor touch another play.
    history.emit(PlayFact::Finish {
        id: 99,
        played_s: 99.,
        max_position_s: 99.,
        ended_at: 200,
        outcome: ytm_core::history::Outcome::Completed,
    });
    history.emit(fact(1, Some(1)));
    history.emit(PlayFact::Checkpoint {
        id: 1,
        played_s: 15.,
        max_position_s: 120.,
    });
    history.resolve(1, account_key("abc123XYZ||")).await;
    history.emit(PlayFact::Finish {
        id: 1,
        played_s: 21.,
        max_position_s: 120.,
        ended_at: 200,
        outcome: ytm_core::history::Outcome::Stopped,
    });
    history.emit(fact(2, None));
    assert!(history.finish().await);
    let db = HistoryDb::open_read_only(&path).unwrap();
    let a = db.export(Some(1), 300).unwrap();
    assert_eq!(a["plays"].as_array().unwrap().len(), 1);
    assert_eq!(a["plays"][0]["played_s"], 21.);
    assert_eq!(a["plays"][0]["outcome"], "stopped");
    assert_eq!(db.summary(None).unwrap().plays, 1);
    let summary = cli_summary(&path).unwrap();
    assert!(summary.contains("Total: 2 plays, 21.0 played_s"));
    assert!(!summary.contains("fake-video") && !summary.contains("Private synthetic title"));
    assert!(!summary.contains(&account_key("abc123XYZ||")));
}
#[tokio::test]
async fn writer_delete_is_scoped_and_updates_do_not_resurrect_deleted_play() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let history = ListeningHistory::start(path.clone());
    history.emit(fact(1, Some(1)));
    history.emit(fact(2, Some(2)));
    history.scope(Some(2)).await;
    history
        .action(Some(1), "pending:1".into(), Action::Delete)
        .await; // delayed action from old scope
    history.scope(Some(2)).await;
    assert_eq!(history.status().borrow().text, WAITING);
    history
        .action(Some(2), "pending:2".into(), Action::Delete)
        .await;
    history.emit(PlayFact::Checkpoint {
        id: 2,
        played_s: 15.,
        max_position_s: 120.,
    });
    history.emit(PlayFact::Finish {
        id: 2,
        played_s: 21.,
        max_position_s: 120.,
        ended_at: 200,
        outcome: ytm_core::history::Outcome::Stopped,
    });
    assert!(history.finish().await);
    assert_eq!(
        HistoryDb::open_read_only(&path)
            .unwrap()
            .summaries()
            .unwrap()
            .len(),
        0
    );
}
#[tokio::test]
async fn restart_uses_cached_scope_and_failed_resolution_stays_pending() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let h = ListeningHistory::start(path.clone());
    h.scope(Some(u64::MAX)).await;
    h.emit(fact(1, Some(u64::MAX)));
    h.resolve(u64::MAX, account_key("abc123XYZ||")).await;
    assert!(h.finish().await);
    let h = ListeningHistory::start(path.clone());
    h.scope(Some(u64::MAX)).await;
    wait_text(&h, &format!("1 play since {}", local_date(100, false))).await;
    h.scope(Some(2)).await;
    h.emit(fact(1, Some(2)));
    h.resolve(2, "invalid".into()).await;
    h.scope(Some(2)).await;
    assert_eq!(h.status().borrow().text, WAITING);
    assert!(h.finish().await);
    let db = HistoryDb::open_read_only(&path).unwrap();
    assert_eq!(db.account(Some(2)).unwrap(), "pending:2");
}
#[tokio::test]
async fn newer_schema_pauses_recording_and_displays_status_without_modification() {
    // Build the synthetic future schema through the existing core test fixture helper file.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        HistoryDb::open(&path).unwrap();
    }
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[60..64].copy_from_slice(&99u32.to_be_bytes());
    std::fs::write(&path, &bytes).unwrap();
    let h = ListeningHistory::start(path.clone());
    h.scope(Some(1)).await;
    assert_eq!(h.status().borrow().text, TOO_NEW);
    assert!(!h.status().borrow().available);
    h.emit(fact(1, Some(1)));
    assert!(h.finish().await);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[tokio::test]
async fn delayed_delete_cannot_expand_from_pending_scope_after_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let h = ListeningHistory::start(path.clone());
    let key = account_key("abc123XYZ||");
    h.resolve(1, key.clone()).await;
    h.emit(fact(1, Some(1)));
    h.emit(fact(2, Some(2)));
    h.scope(Some(2)).await;
    let pending = h.status().borrow().account.clone().unwrap();
    h.resolve(2, key).await;
    h.action(Some(2), pending, Action::Delete).await;
    assert!(h.finish().await);
    assert_eq!(
        HistoryDb::open_read_only(&path)
            .unwrap()
            .summary(Some(2))
            .unwrap()
            .plays,
        2
    );
}

#[test]
fn json_exports_sort_nested_objects_but_preserve_array_order() {
    let dir = tempfile::tempdir().unwrap();
    let value = serde_json::from_str(r#"{"z":[{"z":1,"a":2},0],"a":{"z":3,"a":4}}"#).unwrap();
    let name = export_file(dir.path(), &value, 1).unwrap();
    let actual = std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(
        actual,
        "{\n  \"a\": {\n    \"a\": 4,\n    \"z\": 3\n  },\n  \"z\": [\n    {\n      \"a\": 2,\n      \"z\": 1\n    },\n    0\n  ]\n}\n"
    );
}

#[tokio::test]
async fn injected_directory_is_shared_by_json_csv_and_snapshot_exports() {
    use ytm_core::{
        history::{
            HistoryDb,
            snapshots::{Snapshot, Source},
        },
        models::Track,
    };
    let root = tempfile::tempdir().unwrap();
    let export = root.path().join("data/exports");
    std::fs::create_dir_all(&export).unwrap();
    let path = root.path().join("history.db");
    let account = "a".repeat(64);
    {
        let mut db = HistoryDb::open(&path).unwrap();
        db.resolve(1, &account).unwrap();
    }
    let directory = crate::profile::validate_export_directory(&export, root.path()).unwrap();
    let h = ListeningHistory::start_with_export_directory(path, Some(directory));
    h.scope(Some(1)).await;
    h.resolve(1, account.clone()).await;
    h.action(Some(1), account.clone(), Action::Export).await;
    h.stats_export(Some(1), account.clone()).await.unwrap();
    let snapshot = Snapshot {
        id: 1,
        playlist_id: "PLfixture".into(),
        title: "Synthetic".into(),
        taken_at: 1,
        source: Source::Manual,
        tracks: Vec::<Track>::new(),
    };
    h.snapshot_write(
        Some(1),
        account,
        crate::playlist_snapshots::Write::Export(snapshot),
    )
    .await
    .unwrap();
    assert!(h.finish().await);
    let paths: Vec<_> = std::fs::read_dir(&export)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(paths.len(), 3);
    assert_eq!(
        paths
            .iter()
            .filter(|p| p.extension().unwrap() == "csv")
            .count(),
        1
    );
    assert_eq!(
        paths
            .iter()
            .filter(|p| p.extension().unwrap() == "json")
            .count(),
        2
    );
}

// P115A-R1-001: port of the auditor's post-startup junction substitution.
#[tokio::test]
async fn export_override_rejects_directory_and_ancestor_substitution() {
    use ytm_core::history::snapshots::{Snapshot, Source};
    for ancestor in [false, true] {
        for writer in 0..3 {
            let root = tempfile::tempdir().unwrap();
            let export = root.path().join("data/parent/exports");
            std::fs::create_dir_all(&export).unwrap();
            let directory =
                crate::profile::validate_export_directory(&export, root.path()).unwrap();
            let path = root.path().join("history.db");
            let account = "a".repeat(64);
            {
                let mut db = HistoryDb::open(&path).unwrap();
                db.resolve(1, &account).unwrap();
            }
            let h = ListeningHistory::start_with_export_directory(path, Some(directory));
            h.scope(Some(1)).await;
            h.resolve(1, account.clone()).await;
            let outside = root.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            if ancestor {
                std::fs::create_dir(outside.join("exports")).unwrap();
            }
            let target = if ancestor {
                export.parent().unwrap()
            } else {
                &export
            };
            let moved = target.with_file_name("original");
            let swapped = match std::fs::rename(target, &moved) {
                Ok(()) => {
                    let output = std::process::Command::new("cmd")
                        .args(["/c", "mklink", "/J"])
                        .arg(target.to_string_lossy().replace('/', "\\"))
                        .arg(outside.to_string_lossy().replace('/', "\\"))
                        .output()
                        .unwrap();
                    assert!(output.status.success(), "junction setup failed");
                    true
                }
                Err(e) => {
                    assert_eq!(
                        e.raw_os_error(),
                        Some(32),
                        "expected sharing violation: {e}"
                    );
                    false
                }
            };
            let result = match writer {
                0 => {
                    h.action(Some(1), account.clone(), Action::Export).await;
                    // Scope acknowledgment is behind the export in the worker's queue.
                    h.scope(Some(1)).await;
                    Ok(String::new())
                }
                1 => h.stats_export(Some(1), account.clone()).await,
                _ => {
                    h.snapshot_write(
                        Some(1),
                        account,
                        crate::playlist_snapshots::Write::Export(Snapshot {
                            id: 1,
                            playlist_id: "PLfixture".into(),
                            title: "../escape\\C:bad?".into(),
                            taken_at: 1,
                            source: Source::Manual,
                            tracks: vec![],
                        }),
                    )
                    .await
                }
            };
            assert!(h.finish().await);
            let redirected = if ancestor {
                outside.join("exports")
            } else {
                outside.clone()
            };
            assert_eq!(
                std::fs::read_dir(&redirected).unwrap().count(),
                0,
                "writer {writer}, ancestor {ancestor}: escaped validated directory"
            );
            if swapped {
                if writer != 0 {
                    assert!(result.is_err());
                }
                std::fs::remove_dir(target).unwrap();
            } else {
                assert!(result.is_ok());
                assert_eq!(std::fs::read_dir(&export).unwrap().count(), 1);
            }
        }
    }
}
