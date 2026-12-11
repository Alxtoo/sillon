use crate::{controller::tests::*, queue::Queue, *};

#[tokio::test]
async fn dj_mutations_and_rejections_publish_the_authoritative_queue() {
    let mut h = harness(false);
    h.ctl.send(Command::SetDj {
        on: false,
        generation: 8,
    });
    h.ctl.send(Command::Add(vec![t("manual")]));
    let PlaybackEvent::QueueChanged(mut queue) = h
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(_)))
        .await
    else {
        panic!()
    };
    for (request_id, play_now, stale) in [
        (1, false, false),
        (2, false, false),
        (3, true, false),
        (4, false, true),
        (5, true, true),
    ] {
        h.ctl.send(Command::AppendDj {
            request_id,
            play_now,
            tracks: vec![t(&format!("dj{request_id}"))],
            generation: 8,
            expected: if stale {
                vec![]
            } else {
                queue.items.iter().map(|i| i.entry).collect()
            },
            current: queue.current,
        });
        let PlaybackEvent::DjAppended { accepted, queue: authoritative, .. } = h.event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: id, .. } if *id == request_id)).await else { panic!() };
        assert_eq!(accepted, !stale);
        if stale {
            assert_eq!(authoritative, queue);
        }
        let PlaybackEvent::QueueChanged(published) = h
            .event(|e| matches!(e, PlaybackEvent::QueueChanged(_)))
            .await
        else {
            panic!()
        };
        assert_eq!(published, authoritative);
        queue = authoritative;
        let expected = match request_id {
            1 => vec!["manual", "dj1"],
            2 => vec!["manual", "dj1", "dj2"],
            _ => vec!["dj1", "dj2", "dj3"],
        };
        assert_eq!(
            queue
                .items
                .iter()
                .map(|i| i.track.video_id.as_str())
                .collect::<Vec<_>>(),
            expected,
        );
    }
    h.ctl.shutdown().await;
    let saved = h.store.saved.lock().unwrap().clone().unwrap();
    assert_eq!(saved.items, queue.items);
    assert_eq!(saved.current, queue.current);
}

#[tokio::test(start_paused = true)]
async fn play_dj_now_persists_removal_and_restores_the_same_queue() {
    let mut h = harness(false);
    h.ctl.send(Command::SetDj {
        on: true,
        generation: 8,
    });
    h.play(&["current", "removed1", "removed2"]);
    let PlaybackEvent::QueueChanged(before) = h
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.len() == 3))
        .await
    else {
        panic!()
    };
    h.ctl.sync().await;
    tokio::time::advance(std::time::Duration::from_secs(3)).await;
    h.ctl.sync().await;
    assert_eq!(
        h.store.saved.lock().unwrap().as_ref().unwrap().items,
        before.items
    );
    h.ctl.send(Command::AppendDj {
        request_id: 8,
        play_now: true,
        tracks: vec![t("dj")],
        generation: 8,
        expected: before.items.iter().map(|i| i.entry).collect(),
        current: before.current,
    });
    let PlaybackEvent::DjAppended {
        accepted: true,
        queue,
        ..
    } = h
        .event(|e| matches!(e, PlaybackEvent::DjAppended { .. }))
        .await
    else {
        panic!()
    };
    assert_eq!(
        queue
            .items
            .iter()
            .map(|i| i.track.video_id.as_str())
            .collect::<Vec<_>>(),
        ["current", "dj"]
    );
    let published = h
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(_)))
        .await;
    assert_eq!(published, PlaybackEvent::QueueChanged(queue.clone()));
    h.ctl.sync().await;
    tokio::time::advance(std::time::Duration::from_secs(3)).await;
    h.ctl.sync().await;
    // Inspect the debounced save before shutdown can mask a missing dirty flag.
    let saved = h.store.saved.lock().unwrap().clone().unwrap();
    assert_eq!(saved.items, queue.items);
    assert_eq!(saved.current, queue.current);
    let store = crate::DbQueueStore::new(std::sync::Arc::new(
        ytm_core::db::Db::open_in_memory().unwrap(),
    ));
    store.save(&saved);
    let restored_store = std::sync::Arc::new(FakeStore::default());
    *restored_store.saved.lock().unwrap() = store.load();
    h.ctl.shutdown().await;
    let mut restored = harness_with_store(false, restored_store);
    restored.ctl.send(Command::Restore);
    let published = restored
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(_)))
        .await;
    assert_eq!(published, PlaybackEvent::QueueChanged(queue));
    restored.ctl.shutdown().await;
}

#[test]
fn play_dj_now_preserves_current_prefix_dj_and_unshuffled_snapshot() {
    let mut q = Queue::new(1);
    q.play_now(vec![t("past"), t("current"), t("manual")], 1);
    q.append_dj(vec![t("dj")]);
    q.append_suggestions(vec![t("radio")]);
    let prefix = q.items()[..2].to_vec();
    q.remove_upcoming_non_dj();
    assert_eq!(&q.items()[..2], prefix.as_slice());
    assert_eq!(q.items().len(), 3);
    assert_eq!(q.current_index(), Some(1));
    q.shuffle();
    q.add(vec![t("added")]);
    q.remove_upcoming_non_dj();
    q.append_dj(vec![t("new")]);
    q.unshuffle();
    assert_eq!(q.current().unwrap().track.video_id, "current");
    assert!(
        q.items()
            .iter()
            .all(|i| i.dj || i.track.video_id == "current")
    );
    let snap = q.snapshot(37.);
    assert_eq!(Queue::restore(snap.clone(), 1).unwrap().snapshot(37.), snap);
    let mut empty = Queue::new(1);
    empty.add(vec![t("manual")]);
    empty.remove_upcoming_non_dj();
    assert!(empty.items().is_empty());
    empty.append_dj(vec![t("first")]);
    assert!(empty.items()[0].dj);
}

#[tokio::test]
async fn play_dj_now_is_atomic_after_identity_guard_and_keeps_current_entry() {
    let mut h = harness(false);
    h.ctl.send(Command::SetDj {
        on: true,
        generation: 7,
    });
    h.play(&["current", "manual"]);
    h.event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.len() == 2))
        .await;
    eventually("current starts once", || h.load_count("current") == 1).await;
    h.ctl.send(Command::Add(vec![t("concurrent")]));
    h.ctl.send(Command::AppendDj {
        request_id: 70,
        play_now: true,
        tracks: vec![t("dj")],
        generation: 7,
        expected: vec![1, 2],
        current: Some(0),
    });
    let PlaybackEvent::DjAppended {
        accepted, queue, ..
    } = h
        .event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: 70, .. }))
        .await
    else {
        panic!()
    };
    assert!(!accepted);
    assert_eq!(
        queue
            .items
            .iter()
            .map(|i| i.track.video_id.as_str())
            .collect::<Vec<_>>(),
        ["current", "manual", "concurrent"]
    );
    let current = queue.items[0].clone();
    // Current-index and generation changes must also reject before removing anything.
    for (request_id, generation, expected_current) in [(71, 7, Some(1)), (72, 6, Some(0))] {
        h.ctl.send(Command::AppendDj {
            request_id,
            play_now: true,
            tracks: vec![t("dj")],
            generation,
            expected: queue.items.iter().map(|i| i.entry).collect(),
            current: expected_current,
        });
        assert!(
            matches!(h.event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: id, .. } if *id == request_id)).await,
            PlaybackEvent::DjAppended { accepted: false, queue: unchanged, .. } if unchanged == queue)
        );
    }
    h.ctl.send(Command::AppendDj {
        request_id: 73,
        play_now: true,
        tracks: vec![t("dj")],
        generation: 7,
        expected: queue.items.iter().map(|i| i.entry).collect(),
        current: queue.current,
    });
    let PlaybackEvent::DjAppended {
        accepted, queue, ..
    } = h
        .event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: 73, .. }))
        .await
    else {
        panic!()
    };
    assert!(accepted);
    assert_eq!(queue.current, Some(0));
    assert_eq!(queue.items[0], current);
    assert_eq!(queue.items.len(), 2);
    assert!(queue.items[1].dj);
    assert_eq!(queue.items[1].track.video_id, "dj");
    h.ctl.sync().await;
    assert_eq!(
        h.load_count("current"),
        1,
        "takeover must not restart playback"
    );
    h.ctl.shutdown().await;
}

#[test]
fn dj_origin_roundtrip_old_snapshots_and_manual_priority() {
    let mut q = Queue::new(1);
    q.play_now(vec![t("current"), t("manual")], 0);
    let before = q.items().to_vec();
    assert_eq!(q.append_dj(vec![t("manual"), t("dj1"), t("dj2")]), 2);
    assert_eq!(&q.items()[..2], before.as_slice());
    q.add(vec![t("added")]);
    assert_eq!(q.items()[2].track.video_id, "added");
    q.play_next(vec![t("next")]);
    assert_eq!(q.items()[1].track.video_id, "next");
    let snap = q.snapshot(0.);
    let encoded = serde_json::to_value(&snap).unwrap();
    let restored = Queue::restore(serde_json::from_value(encoded.clone()).unwrap(), 1).unwrap();
    assert_eq!(restored.snapshot(0.), snap);
    let mut old = encoded;
    for i in old["items"].as_array_mut().unwrap() {
        i.as_object_mut().unwrap().remove("dj");
    }
    let old = Queue::restore(serde_json::from_value(old).unwrap(), 1).unwrap();
    assert!(old.items().iter().all(|i| !i.dj));
    let legacy_radio: QueueItem = serde_json::from_value(serde_json::json!({
        "entry": 99, "track": t("radio"), "suggested": true
    }))
    .unwrap();
    assert!(legacy_radio.suggested && !legacy_radio.dj);
    q.set_shuffle_mode(ShuffleMode::Balanced);
    q.shuffle();
    assert!(q.items()[..4].iter().all(|i| !i.dj));
    assert!(q.items()[4..].iter().all(|i| i.dj));
    q.unshuffle();
    let ids: Vec<_> = q.items().iter().map(|i| i.entry).collect();
    q.stop_dj();
    assert!(q.items().iter().all(|i| !i.dj));
    assert_eq!(q.items().iter().map(|i| i.entry).collect::<Vec<_>>(), ids);
}
#[tokio::test]
async fn dj_pauses_radio_resumes_and_fences_append() {
    let mut h = harness(true);
    h.ctl.send(Command::SetDj {
        on: true,
        generation: 1,
    });
    h.play(&["current", "manual"]);
    h.event(|e| matches!(e,PlaybackEvent::QueueChanged(q) if q.items.len()==2))
        .await;
    h.ctl.send(Command::AppendDj {
        play_now: false,
        request_id: 59,
        tracks: vec![t("dj")],
        expected: vec![1, 2],
        current: Some(0),
        generation: 1,
    });
    let outcome = h
        .event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: 59, .. }))
        .await;
    assert!(
        matches!(outcome, PlaybackEvent::DjAppended { generation: 1, accepted: true, ref queue, .. } if queue.items.len() == 3)
    );
    let e = h
        .event(|e| matches!(e,PlaybackEvent::QueueChanged(q) if q.items.len()==3))
        .await;
    let PlaybackEvent::QueueChanged(q) = e else {
        panic!()
    };
    assert_eq!(q.items[1].track.video_id, "manual");
    assert!(q.items[2].dj);
    assert!(h.radio.calls.lock().unwrap().is_empty());
    h.ctl.send(Command::SetDj {
        on: false,
        generation: 2,
    });
    h.ctl.send(Command::AppendDj {
        play_now: false,
        request_id: 59,
        tracks: vec![t("stale")],
        expected: vec![1, 2, 3],
        current: Some(0),
        generation: 1,
    });
    let e = h
        .event(|e| matches!(e,PlaybackEvent::QueueChanged(q) if q.items.len()==3 && !q.items[2].dj))
        .await;
    let PlaybackEvent::QueueChanged(q) = e else {
        panic!()
    };
    assert_eq!(q.items[2].track.video_id, "dj");
    let outcome = h
        .event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: 59, .. }))
        .await;
    assert!(matches!(
        outcome,
        PlaybackEvent::DjAppended {
            generation: 1,
            accepted: false,
            ..
        }
    ));
    eventually("radio resumes", || {
        !h.radio.calls.lock().unwrap().is_empty()
    })
    .await;
    h.ctl.shutdown().await;
}
#[tokio::test]
async fn unavailable_notice_identifies_video_for_session_exclusion() {
    let mut h = harness(false);
    h.streams.fail(
        "bad",
        vec![ytm_stream::ResolveError::Unplayable("synthetic".into())],
    );
    h.play(&["bad", "ok"]);
    h.event(
        |e| matches!(e,PlaybackEvent::Notice(Notice::Skipped {video_id,..}) if video_id=="bad"),
    )
    .await;
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn manual_edit_between_planning_and_append_is_rejected() {
    let mut h = harness(false);
    h.ctl.send(Command::SetDj {
        on: true,
        generation: 1,
    });
    h.play(&["current", "manual"]);
    h.event(|e| matches!(e,PlaybackEvent::QueueChanged(q) if q.items.len()==2))
        .await;
    h.ctl.send(Command::PlayNext(vec![t("priority")]));
    h.ctl.send(Command::AppendDj {
        play_now: false,
        request_id: 59,
        tracks: vec![t("stale")],
        generation: 1,
        expected: vec![1, 2],
        current: Some(0),
    });
    let event = h
        .event(|e| matches!(e, PlaybackEvent::DjAppended { request_id: 59, .. }))
        .await;
    let PlaybackEvent::DjAppended {
        accepted,
        generation,
        queue,
        ..
    } = event
    else {
        panic!()
    };
    assert!(!accepted);
    assert_eq!(generation, 1);
    assert_eq!(queue.items.len(), 3);
    assert_eq!(queue.items[1].track.video_id, "priority");
    assert!(queue.items.iter().all(|i| !i.dj));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn radio_result_started_before_dj_cannot_append_while_on() {
    let mut h = harness(true);
    let release = h.radio.gate("current");
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("current".into(), Ok(vec![t("radio")]));
    h.play(&["current"]);
    eventually("initial radio request", || {
        h.radio.calls.lock().unwrap().len() == 1
    })
    .await;
    h.ctl.send(Command::SetDj {
        on: true,
        generation: 1,
    });
    h.event(|e| matches!(e,PlaybackEvent::QueueChanged(q) if q.items.len()==1))
        .await;
    let (tx, rx) = tokio::sync::oneshot::channel();
    h.ctl.send(Command::Sync(tx));
    rx.await.unwrap();
    release.send(true).unwrap();
    // A queue edit ensures an observable event after the radio completion is drained.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    h.ctl.send(Command::Sync(tx));
    rx.await.unwrap();
    h.ctl.send(Command::Add(vec![t("manual")]));
    let e=h.event(|e|matches!(e,PlaybackEvent::QueueChanged(q) if q.items.iter().any(|i|i.track.video_id=="manual"))).await;
    let PlaybackEvent::QueueChanged(q) = e else {
        panic!()
    };
    assert_eq!(q.items.len(), 2);
    assert!(q.items.iter().all(|i| !i.suggested));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn accepting_while_off_only_appends_and_start_plays_the_first_entry() {
    let mut h = harness(false);
    h.ctl.send(Command::SetDj {
        on: false,
        generation: 1,
    });
    h.ctl.send(Command::AppendDj {
        play_now: false,
        request_id: 59,
        tracks: vec![t("accepted")],
        generation: 1,
        expected: vec![],
        current: None,
    });
    let e = h
        .event(|e| matches!(e,PlaybackEvent::QueueChanged(q) if q.items.len()==1))
        .await;
    let PlaybackEvent::QueueChanged(q) = e else {
        panic!()
    };
    assert_eq!(q.current, None);
    assert!(h.engine.calls().is_empty());
    h.ctl.send(Command::SetDj {
        on: true,
        generation: 2,
    });
    eventually("start accepted queue", || h.load_count("accepted") == 1).await;
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn all_preview_tracks_manually_queued_still_report_rejected_append() {
    let mut h = harness(false);
    h.ctl.send(Command::SetDj {
        on: false,
        generation: 7,
    });
    h.ctl.send(Command::Add(vec![t("locked"), t("other")]));
    h.ctl.send(Command::AppendDj {
        play_now: false,
        request_id: 123,
        generation: 7,
        expected: vec![],
        current: None,
        tracks: vec![t("locked"), t("other")],
    });
    let event = h
        .event(|e| {
            matches!(
                e,
                PlaybackEvent::DjAppended {
                    request_id: 123,
                    ..
                }
            )
        })
        .await;
    let PlaybackEvent::DjAppended {
        accepted,
        generation,
        queue,
        ..
    } = event
    else {
        panic!()
    };
    assert!(!accepted);
    assert_eq!(generation, 7);
    assert_eq!(queue.items.len(), 2);
    assert!(queue.items.iter().all(|i| !i.dj));
    assert!(h.engine.calls().is_empty());
    h.ctl.shutdown().await;
}
