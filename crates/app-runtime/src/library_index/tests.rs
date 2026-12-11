use super::*;
use std::{collections::VecDeque, sync::Mutex};
use ytm_core::history::HistoryDb;
type Reply = (Request, Result<Page, BridgeError>);
#[tokio::test]
async fn snapshot_writer_services_plays_through_5000_rich_tracks() {
    use ytm_core::history::snapshots::{Begin, CAPTURE_ROWS, Prepared, Source as SnapshotSource};
    let (_dir, h) = history().await;
    let rows: Vec<_> = (0..5000)
        .map(|i| {
            let mut t = track(i);
            t.title = "𝄞".repeat(512);
            t.album = Some("𝄞".repeat(512));
            t.artists = (0..8)
                .map(|j| ytm_core::models::ArtistRef {
                    name: format!("{i}-{j}{}", "é".repeat(500)),
                    id: None,
                })
                .collect();
            t.track()
        })
        .collect();
    let data = Arc::new(Prepared::new("PLlarge", "Large", SnapshotSource::Auto, 1, &rows).unwrap());
    let prepared = data.clone();
    let id = h
        .index_db(None, move |db| db.snapshot_begin(&key(), &prepared))
        .await
        .unwrap();
    let Begin::Staging(id) = id else { panic!() };
    let mut worst = Duration::ZERO;
    let mut plays = 0;
    for offset in (0..5000).step_by(CAPTURE_ROWS) {
        plays += 1;
        let data = data.clone();
        worst = worst.max(
            writer_turn(&h, plays, move |db| {
                db.snapshot_stage(&key(), id, &data, offset)
            })
            .await,
        );
    }
    eprintln!(
        "snapshot staging worst_ms={:.3}",
        worst.as_secs_f64() * 1000.
    );
    plays += 1;
    worst = worst.max(
        writer_turn(&h, plays, move |db| {
            assert!(db.snapshot_publish(&key(), id)?);
            Ok(())
        })
        .await,
    );
    assert_eq!(
        h.snapshot_read(Some(1), key(), "PLlarge".into())
            .await
            .unwrap()[0]
            .tracks
            .len(),
        5000
    );
    eprintln!(
        "snapshot publication cumulative_worst_ms={:.3}",
        worst.as_secs_f64() * 1000.
    );
    h.index_db(None, move |db| db.snapshot_delete(&key(), id))
        .await
        .unwrap();
    loop {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let result = count.clone();
        plays += 1;
        worst = worst.max(
            writer_turn(&h, plays, move |db| {
                let n = db.snapshot_cleanup(&key())?;
                assert!(n <= 250);
                result.store(n, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .await,
        );
        if count.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            break;
        }
    }
    eprintln!(
        "snapshot writer 5k rich tracks worst_play_ms={:.3} dropped={}",
        worst.as_secs_f64() * 1000.,
        h.dropped()
    );
    assert_eq!(h.dropped(), 0);
    if !cfg!(debug_assertions) {
        assert!(worst < Duration::from_millis(250));
    }
    finish(&h).await;
}
#[tokio::test(start_paused = true)]
async fn automatic_snapshots_only_complete_commits_and_deduplicate() {
    let (_dir, h) = history().await;
    for (ids, cap, expected) in [
        (vec![1, 1, 2], 5000, 1),
        (vec![1, 1, 2], 5000, 1),
        (vec![3, 4], 1, 1),
        (vec![2, 1, 1], 5000, 2),
    ] {
        let (fake, _) = Fake::new(vec![
            (Request::Playlists, playlists(&["PLtest"], None)),
            (Request::Playlist("LM".into()), page(&[], None)),
            (Request::Songs, page(&[], None)),
            (Request::Playlist("PLtest".into()), page(&ids, None)),
        ]);
        execute(
            &h,
            &fake,
            Caps {
                source_tracks: cap,
                ..Caps::default()
            },
        )
        .await;
        let snapshots = h
            .snapshot_read(Some(1), key(), "PLtest".into())
            .await
            .unwrap();
        assert_eq!(snapshots.len(), expected);
        assert_eq!(
            snapshots[0].source,
            ytm_core::history::snapshots::Source::Auto
        );
        assert!(
            h.snapshot_read(Some(1), key(), "LM".into())
                .await
                .unwrap()
                .is_empty()
        );
    }
    finish(&h).await;
}
#[derive(Clone)]
struct Fake {
    replies: Arc<Mutex<VecDeque<Reply>>>,
    calls: Arc<Mutex<Vec<(Request, Instant)>>>,
    events: tokio::sync::mpsc::UnboundedSender<Request>,
}
impl Fake {
    fn new(
        replies: Vec<(Request, Result<Page, BridgeError>)>,
    ) -> (Self, tokio::sync::mpsc::UnboundedReceiver<Request>) {
        let (events, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Self {
                replies: Arc::new(Mutex::new(replies.into())),
                calls: Arc::default(),
                events,
            },
            rx,
        )
    }
}
impl Pages for Fake {
    async fn page(&self, request: Request) -> Result<Page, BridgeError> {
        self.calls
            .lock()
            .unwrap()
            .push((request.clone(), Instant::now()));
        let _ = self.events.send(request.clone());
        let (expected, result) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        assert_eq!(request, expected);
        result
    }
}
fn track(n: usize) -> Metadata {
    Metadata {
        video_id: format!("{n:011}"),
        title: "Synthetic title".into(),
        artists: vec![],
        album: None,
        album_id: None,
        duration_s: Some(100),
        thumbnail: None,
    }
}
fn page(ids: &[usize], cursor: Option<&str>) -> Result<Page, BridgeError> {
    Ok(Page {
        tracks: ids.iter().copied().map(track).collect(),
        playlists: vec![],
        cursor: cursor.map(str::to_owned),
        invalid: false,
    })
}
fn playlists(ids: &[&str], cursor: Option<&str>) -> Result<Page, BridgeError> {
    Ok(Page {
        tracks: vec![],
        playlists: ids
            .iter()
            .map(|id| Source {
                id: (*id).into(),
                title: "Synthetic playlist".into(),
                kind: Kind::Playlist,
            })
            .collect(),
        cursor: cursor.map(str::to_owned),
        invalid: false,
    })
}
fn error(retryable: bool) -> Result<Page, BridgeError> {
    Err(BridgeError::Remote {
        kind: ErrorKind::Network,
        message: "fake-private-error".into(),
        retryable,
    })
}
fn key() -> String {
    "a".repeat(64)
}
async fn finish(h: &ListeningHistory) {
    let clock = manual_clock();
    assert!(h.finish().await);
    clock.abort();
}
async fn history() -> (tempfile::TempDir, Arc<ListeningHistory>) {
    let dir = tempfile::tempdir().unwrap();
    let h = ListeningHistory::start(dir.path().join("history.db"));
    h.scope(Some(1)).await;
    h.resolve(1, key()).await;
    (dir, h)
}
async fn execute(h: &ListeningHistory, fake: &Fake, caps: Caps) {
    cleanup(h, &key()).await;
    let k = key();
    let g = h
        .index_db(None, move |db| db.library_begin(&k))
        .await
        .unwrap();
    let epoch = h.index_control.borrow().epoch;
    assert!(
        refresh(
            h,
            fake,
            RefreshScope {
                epoch,
                account: &key(),
                generation: g,
                session: 1
            },
            caps,
            &mut None
        )
        .await
        .is_some()
    );
}
async fn summary(h: &ListeningHistory) -> Summary {
    h.index_db(None, |db| db.library_summary(&key()))
        .await
        .unwrap()
}
async fn ids(h: &ListeningHistory) -> Vec<usize> {
    h.index_db(None, |db| {
        Ok(db
            .indexed_tracks(&key(), None, 100)?
            .tracks
            .into_iter()
            .map(|t| t.metadata.video_id.parse().unwrap())
            .collect())
    })
    .await
    .unwrap()
}
#[tokio::test(start_paused = true)]
async fn complete_pagination_direct_pages_rate_limit_and_cache_unchanged() {
    let (dir, h) = history().await;
    let cache = ytm_core::page_cache::PageCache::new(
        Arc::new(ytm_core::db::Db::open(&dir.path().join("ytm.db")).unwrap()),
        "synthetic",
    );
    cache.put("sentinel", &vec![123]);
    let (fake, _) = Fake::new(vec![
        (Request::Playlists, playlists(&[], Some("fake-list-cursor"))),
        (
            Request::More("fake-list-cursor".into()),
            playlists(&["PLtest"], None),
        ),
        (
            Request::Playlist("LM".into()),
            page(&[1], Some("fake-track-cursor")),
        ),
        (Request::More("fake-track-cursor".into()), page(&[2], None)),
        (Request::Songs, page(&[2], None)),
        (Request::Playlist("PLtest".into()), page(&[3], None)),
    ]);
    execute(&h, &fake, Caps::default()).await;
    assert_eq!(ids(&h).await, [1, 2, 3]);
    let s = summary(&h).await;
    assert!(s.coverage.complete);
    assert_eq!(s.coverage.complete_sources, 3);
    assert!(
        fake.calls
            .lock()
            .unwrap()
            .windows(2)
            .all(|w| w[1].1 - w[0].1 >= Duration::from_millis(500))
    );
    assert_eq!(cache.get::<Vec<i32>>("sentinel").unwrap().value, [123]);
    assert!(cache.get::<Vec<i32>>("playlist:LM").is_none());
    finish(&h).await;
}
#[tokio::test(start_paused = true)]
async fn each_cap_is_partial_and_never_replaces_old_memberships() {
    for cap in 0..4 {
        let (_dir, h) = history().await;
        let (seed, _) = Fake::new(vec![
            (Request::Playlists, playlists(&[], None)),
            (Request::Playlist("LM".into()), page(&[9], None)),
            (Request::Songs, page(&[], None)),
        ]);
        execute(&h, &seed, Caps::default()).await;
        let caps = Caps {
            playlists: if cap == 0 { 0 } else { 200 },
            source_tracks: if cap == 1 { 1 } else { 5000 },
            account_tracks: if cap == 2 { 1 } else { 25000 },
            requests: if cap == 3 { 1 } else { 600 },
        };
        let mut replies = vec![(
            Request::Playlists,
            playlists(if cap == 0 { &["PLskip"] } else { &[] }, None),
        )];
        if cap != 3 {
            replies.extend([
                (Request::Playlist("LM".into()), page(&[1, 2], None)),
                (Request::Songs, page(&[9], None)),
            ]);
        }
        let (fake, _) = Fake::new(replies);
        execute(&h, &fake, caps).await;
        let s = summary(&h).await;
        assert!(!s.coverage.complete);
        if cap == 0 {
            assert_eq!(s.coverage.source_list_reason.as_deref(), Some("capped"));
        } else {
            assert!(s.coverage.partial > 0);
            assert!(ids(&h).await.contains(&9));
            assert!(!ids(&h).await.contains(&1));
        }
        finish(&h).await;
    }
}
#[tokio::test(start_paused = true)]
async fn bounded_retry_success_failure_retains_old_and_continues() {
    let (_dir, h) = history().await;
    let (seed, _) = Fake::new(vec![
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[9], None)),
        (Request::Songs, page(&[], None)),
    ]);
    execute(&h, &seed, Caps::default()).await;
    let (fake, _) = Fake::new(vec![
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), error(true)),
        (Request::Playlist("LM".into()), error(true)),
        (Request::Playlist("LM".into()), error(true)),
        (Request::Songs, error(true)),
        (Request::Songs, page(&[2], None)),
    ]);
    execute(&h, &fake, Caps::default()).await;
    let s = summary(&h).await;
    assert_eq!(s.coverage.failed, 1);
    assert!(!s.coverage.complete);
    assert_eq!(ids(&h).await, [2, 9]);
    {
        let calls = fake.calls.lock().unwrap();
        assert!(calls[2].1 - calls[1].1 >= Duration::from_secs(2));
        assert!(calls[3].1 - calls[2].1 >= Duration::from_secs(8));
    }
    finish(&h).await;
}
#[tokio::test(start_paused = true)]
async fn bridge_down_stops_and_marks_remaining_pending() {
    let (_dir, h) = history().await;
    let (fake, _) = Fake::new(vec![
        (Request::Playlists, playlists(&["PLtest"], None)),
        (Request::Playlist("LM".into()), Err(BridgeError::Down)),
    ]);
    execute(&h, &fake, Caps::default()).await;
    assert_eq!(summary(&h).await.coverage.pending, 3);
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
    finish(&h).await;
}
// Keep the paused clock under explicit test control while the real writer answers.
fn manual_clock() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async {
        loop {
            tokio::task::yield_now().await;
        }
    })
}
async fn wait_idle(h: &ListeningHistory) {
    h.library_status()
        .wait_for(|s| !s.refreshing && s.account.as_deref() == Some(&key()))
        .await
        .unwrap();
}
#[tokio::test(start_paused = true)]
async fn cancel_between_pages_for_every_lifecycle_boundary_preserves_previous_data() {
    let clock = manual_clock();
    for cause in 0..5 {
        let (_dir, h) = history().await;
        // Seed without clock sleeps, through the same transactional store API.
        h.index_db(None, |db| {
            let k = key();
            let g = db.library_begin(&k)?;
            db.library_register(&k, g, &[Source::liked(), Source::songs()])?;
            db.library_commit(&k, g, &Source::liked(), &[track(9)], State::Complete, None)?;
            db.library_commit(&k, g, &Source::songs(), &[], State::Complete, None)?;
            db.library_finish(&k, g, true, None, ytm_core::now_unix())
        })
        .await
        .unwrap();
        let before = summary(&h).await;
        let before_text = summary_text(&before);
        h.configure_index(true);
        let (fake, mut requests) = Fake::new(vec![
            (Request::Playlists, playlists(&[], None)),
            (
                Request::Playlist("LM".into()),
                page(&[1], Some("fake-cursor")),
            ),
        ]);
        let task = tokio::spawn(run(h.clone(), fake.clone(), Caps::default()));
        h.library_status()
            .wait_for(|s| s.account.as_deref() == Some(&key()) && !s.refreshing)
            .await
            .unwrap();
        h.refresh_index();
        assert_eq!(requests.recv().await.unwrap(), Request::Playlists);
        tokio::time::advance(Duration::from_millis(500)).await;
        assert_eq!(
            requests.recv().await.unwrap(),
            Request::Playlist("LM".into())
        );
        match cause {
            0 => h.scope(None).await,
            1 => h.scope(Some(2)).await,
            2 => h.configure_index(false),
            3 => h.stop_index(),
            _ => h.cancel_index(),
        }
        if cause == 2 || cause == 4 {
            wait_idle(&h).await;
        } else {
            h.index_db(None, |_| Ok(())).await;
        }
        h.stop_index();
        task.await.unwrap();
        assert_eq!(ids(&h).await, [9]);
        let after = summary(&h).await;
        assert_eq!(after.coverage, before.coverage);
        assert_eq!(summary_text(&after), before_text);
        assert_eq!(fake.calls.lock().unwrap().len(), 2);
        finish(&h).await;
    }
    clock.abort();
}
#[tokio::test(start_paused = true)]
async fn scheduling_delay_staleness_once_per_session_manual_and_disabled_pending() {
    let clock = manual_clock();
    let (_dir, h) = history().await;
    h.configure_index(true);
    let (fake, mut requests) = Fake::new(vec![
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
    ]);
    let task = tokio::spawn(run(h.clone(), fake.clone(), Caps::default()));
    h.library_status()
        .wait_for(|s| s.account.as_deref() == Some(&key()))
        .await
        .unwrap();
    tokio::time::advance(Duration::from_secs(29)).await;
    assert!(requests.try_recv().is_err());
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(requests.recv().await.unwrap(), Request::Playlists);
    tokio::time::advance(Duration::from_millis(500)).await;
    assert_eq!(
        requests.recv().await.unwrap(),
        Request::Playlist("LM".into())
    );
    h.refresh_index();
    h.refresh_index();
    tokio::time::advance(Duration::from_millis(500)).await;
    assert_eq!(requests.recv().await.unwrap(), Request::Songs);
    h.library_status()
        .wait_for(|s| !s.refreshing && s.text.contains("updated"))
        .await
        .unwrap();
    tokio::time::advance(Duration::from_secs(172800)).await;
    assert!(requests.try_recv().is_err());
    h.refresh_index();
    assert_eq!(requests.recv().await.unwrap(), Request::Playlists);
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    h.library_status()
        .wait_for(|s| !s.refreshing && s.text.contains("updated"))
        .await
        .unwrap();
    h.configure_index(false);
    h.refresh_index();
    tokio::time::advance(Duration::from_secs(100)).await;
    assert!(requests.try_recv().is_err());
    h.scope(Some(2)).await;
    h.configure_index(true);
    h.refresh_index();
    h.library_status()
        .wait_for(|s| s.text.contains("waiting to identify"))
        .await
        .unwrap();
    assert!(requests.try_recv().is_err());
    h.stop_index();
    task.await.unwrap();
    finish(&h).await;
    clock.abort();
    assert!(!stale(Some(100), 86499));
    assert!(stale(Some(100), 86500));
    assert!(stale(None, 1));
    assert!(!stale(Some(200), 100));
}
#[tokio::test(start_paused = true)]
async fn fresh_account_does_not_auto_refresh_and_manual_ignores_startup_delay() {
    let clock = manual_clock();
    let (_dir, h) = history().await;
    h.index_db(None, |db| {
        let k = key();
        let g = db.library_begin(&k)?;
        db.library_register(&k, g, &[Source::liked(), Source::songs()])?;
        for s in [Source::liked(), Source::songs()] {
            db.library_commit(&k, g, &s, &[], State::Complete, None)?;
        }
        db.library_finish(&k, g, true, None, ytm_core::now_unix())
    })
    .await
    .unwrap();
    h.configure_index(true);
    let (fake, mut requests) = Fake::new(vec![
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
    ]);
    let task = tokio::spawn(run(h.clone(), fake, Caps::default()));
    h.library_status()
        .wait_for(|s| s.account.is_some())
        .await
        .unwrap();
    h.refresh_index();
    assert_eq!(requests.recv().await.unwrap(), Request::Playlists);
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    h.library_status()
        .wait_for(|s| !s.refreshing && s.text.contains("updated"))
        .await
        .unwrap();
    tokio::time::advance(Duration::from_secs(30)).await;
    h.index_db(None, |_| Ok(())).await;
    assert!(requests.try_recv().is_err());
    h.stop_index();
    task.await.unwrap();
    finish(&h).await;
    clock.abort();
}
#[tokio::test]
async fn obsolete_queued_commit_cannot_repopulate_deleted_index() {
    let (_dir, h) = history().await;
    let epoch = h.index_control.borrow().epoch;
    h.action(Some(1), key(), crate::listening_history::Action::Delete)
        .await;
    assert!(
        h.index_db(Some(epoch), |db| db.library_begin(&key()))
            .await
            .is_none()
    );
    assert_eq!(summary(&h).await.tracks, 0);
    finish(&h).await;
}
#[test]
fn metadata_projection_excludes_transport_and_generated_playlists() {
    let p: MorePage=serde_json::from_value(serde_json::json!({"entries":[{"track":{"video_id":"abcdefghijk","title":"Synthetic","artists":[],"album":null,"duration_s":1,"thumbnail":"fake-cookie-url"},"set_video_id":"fake-mutation-handle"}],"items":[{"kind":"playlist","id":"VLLM","title":"Liked","author":null,"item_count":null,"thumbnail":null},{"kind":"playlist","id":"RDfake","title":"Mix","author":null,"item_count":null,"thumbnail":null},{"kind":"playlist","id":"VLPLsaved","title":"Saved","author":null,"item_count":null,"thumbnail":null}],"cursor":"fake-cursor"})).unwrap();
    let normalized = normalize(p);
    assert_eq!(normalized.playlists.len(), 1);
    assert_eq!(normalized.playlists[0].id, "PLsaved");
    assert_eq!(normalized.tracks.len(), 1);
    assert!(!format!("{:?}", normalized.tracks).contains("fake-cookie"));
}
#[tokio::test]
async fn privacy_cli_read_only_and_no_transport_values_in_database_bytes() {
    let (dir, h) = history().await;
    let page: MorePage = serde_json::from_value(serde_json::json!({
        "entries":[{"track":{"video_id":"00000000001","title":"Synthetic title","artists":[],"album":null,"duration_s":1,"thumbnail":"fake-cookie"},"set_video_id":"fake-mutation-handle"}],
        "cursor":"fake-cursor","token":"fake-token"
    })).unwrap();
    let tracks = normalize(page).tracks;
    h.index_db(None, move |db| {
        let k = key();
        let g = db.library_begin(&k)?;
        db.library_register(&k, g, &[Source::liked(), Source::songs()])?;
        for s in [Source::liked(), Source::songs()] {
            db.library_commit(&k, g, &s, &tracks, State::Complete, None)?;
        }
        db.library_finish(&k, g, true, None, 100)
    })
    .await
    .unwrap();
    finish(&h).await;
    let path = dir.path().join("history.db");
    let bytes = std::fs::read(&path).unwrap();
    let output = cli_summary(&path).unwrap();
    assert!(output.contains("Scope aaaaaaaa: 1 tracks"));
    assert!(!output.contains("Synthetic"));
    assert!(!output.contains("00000000001"));
    assert_eq!(bytes, std::fs::read(&path).unwrap());
    for secret in [
        "fake-cursor",
        "fake-mutation-handle",
        "fake-cookie",
        "fake-token",
        "raw-account",
    ] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    let db = HistoryDb::open_read_only(&path).unwrap();
    assert!(db.library_summary(&key()).unwrap().coverage.complete);
}
#[test]
fn status_line_states_and_incomplete_list() {
    assert_eq!(
        summary_text(&Summary::default()),
        "Library index: not built yet"
    );
    let mut s = Summary {
        tracks: 3,
        last_refresh: Some(100),
        ..Default::default()
    };
    s.coverage.sources_total = 2;
    s.coverage.partial = 1;
    let text = summary_text(&s);
    assert!(text.contains("3 songs from 2 sources"));
    assert!(text.contains("1 incomplete"));
    assert!(text.contains("source list incomplete"));
}

#[tokio::test(start_paused = true)]
async fn cancelled_inflight_response_is_drained_and_never_committed() {
    struct Delayed {
        fake: Fake,
        release: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }
    impl Pages for Delayed {
        async fn page(&self, request: Request) -> Result<Page, BridgeError> {
            let gate = if matches!(request, Request::Playlist(_)) {
                self.release.lock().unwrap().take()
            } else {
                None
            };
            let page = self.fake.page(request).await;
            if let Some(gate) = gate {
                gate.await.unwrap();
            }
            page
        }
    }
    let clock = manual_clock();
    let (_dir, h) = history().await;
    h.configure_index(true);
    let (fake, mut requests) = Fake::new(vec![
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[99], None)),
    ]);
    let (release, gate) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(run(
        h.clone(),
        Delayed {
            fake: fake.clone(),
            release: Mutex::new(Some(gate)),
        },
        Caps::default(),
    ));
    h.library_status()
        .wait_for(|s| s.account.as_deref() == Some(&key()))
        .await
        .unwrap();
    h.refresh_index();
    requests.recv().await.unwrap();
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    h.scope(Some(2)).await;
    assert!(h.library_status().borrow().refreshing);
    release.send(()).unwrap();
    h.library_status()
        .wait_for(|s| s.session == Some(2) && !s.refreshing)
        .await
        .unwrap();
    assert!(ids(&h).await.is_empty());
    assert_eq!(summary(&h).await.coverage.pending, 2);
    assert_eq!(fake.calls.lock().unwrap().len(), 2);
    h.stop_index();
    task.await.unwrap();
    finish(&h).await;
    clock.abort();
}

#[tokio::test(start_paused = true)]
async fn request_spacing_is_shared_by_successive_refreshes() {
    let (_dir, h) = history().await;
    let (fake, _) = Fake::new(vec![
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
        (Request::Playlists, playlists(&[], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
    ]);
    let epoch = h.index_control.borrow().epoch;
    let mut last = None;
    for _ in 0..2 {
        let g = h
            .index_db(None, |db| db.library_begin(&key()))
            .await
            .unwrap();
        assert!(
            refresh(
                &h,
                &fake,
                RefreshScope {
                    epoch,
                    account: &key(),
                    generation: g,
                    session: 1
                },
                Caps::default(),
                &mut last
            )
            .await
            .is_some()
        );
    }
    assert!(
        fake.calls
            .lock()
            .unwrap()
            .windows(2)
            .all(|w| w[1].1 - w[0].1 >= Duration::from_millis(500))
    );
    finish(&h).await;
}
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<String>>>);
impl tracing::Subscriber for Logs {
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
        if event.metadata().target() == "ytm_app::library_index" {
            let mut fields = Fields(String::new());
            event.record(&mut fields);
            self.0.lock().unwrap().push(fields.0);
        }
    }
}
#[tokio::test(start_paused = true)]
async fn refresh_logs_outcome_kinds_without_payloads_or_identifiers() {
    use tracing::instrument::WithSubscriber;
    let clock = manual_clock();
    let logs = Logs::default();
    // tracing-core's single-dispatch fast path can register on an unsubscribed parallel test thread.
    let _registry = tracing::Dispatch::new(Logs::default());
    let capture = tracing::Dispatch::new(logs.clone());
    let (_dir, h) = history().await;
    h.configure_index(true);
    let (fake, mut requests) = Fake::new(vec![
        (Request::Playlists, error(false)),
        (Request::Playlist("LM".into()), error(false)),
        (Request::Songs, error(false)),
    ]);
    let task = tokio::spawn(run(h.clone(), fake, Caps::default()).with_subscriber(capture));
    h.library_status()
        .wait_for(|s| s.account.is_some())
        .await
        .unwrap();
    h.refresh_index();
    requests.recv().await.unwrap();
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    tokio::time::advance(Duration::from_millis(500)).await;
    requests.recv().await.unwrap();
    wait_idle(&h).await;
    h.stop_index();
    task.await.unwrap();
    finish(&h).await;
    clock.abort();
    let lines = logs.0.lock().unwrap().join("\n");
    assert!(
        lines.contains("outcome=\"finished\""),
        "captured: {lines:?}"
    );
    for private in [
        "fake-private-error",
        "Synthetic title",
        "LM",
        "00000000001",
        &key(),
    ] {
        assert!(!lines.contains(private));
    }
}
#[tokio::test]
async fn cli_leaves_live_wal_and_main_unchanged() {
    let (dir, h) = history().await;
    h.index_db(None, |db| {
        let g = db.library_begin(&key())?;
        db.library_register(&key(), g, &[Source::liked(), Source::songs()])
    })
    .await
    .unwrap();
    let path = dir.path().join("history.db");
    let wal = dir.path().join("history.db-wal");
    let before = std::fs::read(&path).unwrap();
    let frames = std::fs::read(&wal).unwrap();
    assert!(cli_summary(&path).unwrap().contains("pending"));
    assert_eq!(before, std::fs::read(&path).unwrap());
    assert_eq!(frames, std::fs::read(&wal).unwrap());
    finish(&h).await;
}

// Repeatable offline latency probe: run this test in debug and with --release --nocapture.
#[tokio::test]
async fn bounded_writer_turns_service_plays_through_5000_rich_tracks() {
    let (_dir, h) = history().await;
    let mut plays = 0;
    let mut worst = Duration::ZERO;
    for round in 0..2 {
        let g = h
            .index_db(None, |db| {
                let g = db.library_begin(&key())?;
                db.library_register(&key(), g, &[Source::liked(), Source::songs()])?;
                Ok(g)
            })
            .await
            .unwrap();
        let rows = (0..5000)
            .map(|n| {
                let mut t = track(n);
                t.title = "𝄞".repeat(256);
                t.album = Some("𝄞".repeat(256));
                t.artists = (0..8)
                    .map(|i| ytm_core::models::ArtistRef {
                        name: if i == 0 {
                            "é".repeat(256)
                        } else if i == 1 {
                            "é".repeat(239) + &"a".repeat(17)
                        } else {
                            "é".repeat(200) + &"a".repeat(56)
                        },
                        id: Some(format!("UC{i:022}")),
                    })
                    .collect();
                assert_eq!(serde_json::to_string(&t.artists).unwrap().len(), 4096);
                library::Prepared::new(&t).unwrap()
            })
            .collect::<Vec<_>>();
        let mut stage_worst = Duration::ZERO;
        let mut turns = 0;
        for (i, chunk) in rows.chunks(library::CHUNK_ROWS).enumerate() {
            assert!(chunk.len() <= 250);
            let chunk = chunk.to_vec();
            plays += 1;
            turns += 1;
            stage_worst = stage_worst.max(
                writer_turn(&h, plays, move |db| {
                    db.library_stage(&key(), g, &Source::liked(), i * library::CHUNK_ROWS, &chunk)
                })
                .await,
            );
        }
        assert_eq!(turns, 20);
        plays += 1;
        let promote = writer_turn(&h, plays, move |db| {
            assert_eq!(
                db.library_promote(&key(), g, &Source::liked(), State::Complete, None)?,
                State::Complete
            );
            Ok(())
        })
        .await;
        plays += 1;
        let finish = writer_turn(&h, plays, move |db| {
            db.library_promote(&key(), g, &Source::songs(), State::Complete, None)?;
            db.library_finish(&key(), g, true, None, ytm_core::now_unix())
        })
        .await;
        let mut cleanup_worst = Duration::ZERO;
        loop {
            let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let result = count.clone();
            plays += 1;
            cleanup_worst = cleanup_worst.max(
                writer_turn(&h, plays, move |db| {
                    let n = db.library_cleanup(&key())?;
                    assert!(n <= 250);
                    result.store(n, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .await,
            );
            if count.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                break;
            }
        }
        eprintln!(
            "R46-2 cleanup_play_ms={:.3}",
            cleanup_worst.as_secs_f64() * 1000.
        );
        worst = worst.max(cleanup_worst);
        worst = worst.max(stage_worst).max(promote).max(finish);
        eprintln!(
            "R46-2 round={round} rows=5000 stage_turns={turns} stage_play_ms={:.3} promotion_play_ms={:.3} finish_play_ms={:.3}",
            stage_worst.as_secs_f64() * 1000.,
            promote.as_secs_f64() * 1000.,
            finish.as_secs_f64() * 1000.
        );
        assert_eq!(summary(&h).await.tracks, 5000);
    }
    eprintln!(
        "R46-2 worst_play_ms={:.3} dropped={}",
        worst.as_secs_f64() * 1000.,
        h.dropped()
    );
    assert_eq!(h.dropped(), 0);
    finish(&h).await;
}

#[tokio::test(start_paused = true)]
async fn real_bridge_timeout_never_overlaps_retry_next_source_or_next_refresh() {
    async fn event(
        events: &mut tokio::sync::broadcast::Receiver<ytm_core::bridge::BridgeEvent>,
        expected: &str,
    ) {
        loop {
            if let ytm_core::bridge::BridgeEvent::Log { message, .. } = events.recv().await.unwrap()
                && message == expected
            {
                return;
            }
        }
    }
    struct Observed {
        bridge: BridgeHandle,
        returned: tokio::sync::mpsc::UnboundedSender<()>,
    }
    impl Pages for Observed {
        async fn page(&self, request: Request) -> Result<Page, BridgeError> {
            let result = self.bridge.page(request).await;
            let _ = self.returned.send(());
            result
        }
    }
    for ack in [true, false] {
        let clock = manual_clock();
        let bridge = BridgeHandle::start(ytm_core::bridge::BridgeConfig::new(
            "node".into(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/index-cancellation.mjs"),
        ));
        bridge
            .status()
            .wait_for(|s| matches!(s, ytm_core::bridge::BridgeStatus::Ready))
            .await
            .unwrap();
        let mut events = bridge.subscribe();
        let (control, receiver) = watch::channel(Control::default());
        let (returned, mut returns) = tokio::sync::mpsc::unbounded_channel();
        let b = Observed {
            bridge: bridge.clone(),
            returned,
        };
        let task = tokio::spawn(async move {
            Fetch {
                pages: &b,
                caps: Caps::default(),
                requests: 0,
                last: &mut None,
                control: receiver,
                epoch: 0,
            }
            .get(Request::Songs)
            .await
        });
        // The completed error was consumed before advancing the retry clock.
        returns.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(3)).await;
        event(&mut events, "held").await;
        tokio::time::advance(Duration::from_secs(10)).await;
        event(&mut events, "aborted").await;
        assert!(!task.is_finished());
        let v: serde_json::Value = bridge
            .call("fake.state", serde_json::json!({}), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(v["active"], 1);
        assert_eq!(v["calls"], 2);
        if ack {
            let _: serde_json::Value = bridge
                .call(
                    "fake.release",
                    serde_json::json!({}),
                    Duration::from_secs(5),
                )
                .await
                .unwrap();
        } else {
            tokio::time::advance(Duration::from_secs(5)).await;
        }
        assert!(matches!(task.await.unwrap(), Err(Failure::Timeout)));
        // Both paths use the same process-wide gate, even with a fresh Fetch/refresh.
        for request in [Request::Playlist("LM".into()), Request::Songs] {
            tokio::time::advance(Duration::from_secs(1)).await;
            let result = Fetch {
                pages: &bridge,
                caps: Caps::default(),
                requests: 0,
                last: &mut None,
                control: control.subscribe(),
                epoch: 0,
            }
            .get(request)
            .await;
            assert_eq!(result.is_ok(), ack);
        }
        let v: serde_json::Value = bridge
            .call("fake.state", serde_json::json!({}), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(v["maximum"], 1);
        assert_eq!(v["calls"], if ack { 4 } else { 2 });
        let _: serde_json::Value = bridge
            .call(
                "fake.release",
                serde_json::json!({}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        drop(bridge);
        clock.abort();
    }
}

// Measures actual queued PlayFact::Start service, including a following read barrier.
// CI checks row bounds and ordering; the manual release probe checks the 250 ms budget.
#[tokio::test]
async fn bounded_finalisation_services_plays_at_membership_cap() {
    let (_dir, h) = history().await;
    let sources = (0..20)
        .map(|n| Source {
            id: format!("PL{n}"),
            kind: Kind::Playlist,
            title: "Synthetic".into(),
        })
        .collect::<Vec<_>>();
    let seed = sources.clone();
    h.index_db(None, move |db| {
        let g = db.library_begin(&key())?;
        db.library_register(&key(), g, &seed)?;
        db.library_register(&key(), g, &[Source::liked(), Source::songs()])?;
        for (i, source) in seed.iter().enumerate() {
            let tracks = (0..5000)
                .map(|n| {
                    let mut t = track((i % 5) * 5000 + n);
                    t.title = "𝄞".repeat(256);
                    t.album = Some("𝄞".repeat(256));
                    t.artists = (0..8)
                        .map(|j| ytm_core::models::ArtistRef {
                            name: if j == 0 {
                                "é".repeat(256)
                            } else if j == 1 {
                                "é".repeat(239) + &"a".repeat(17)
                            } else {
                                "é".repeat(200) + &"a".repeat(56)
                            },
                            id: Some(format!("UC{j:022}")),
                        })
                        .collect();
                    assert_eq!(serde_json::to_string(&t.artists).unwrap().len(), 4096);
                    t
                })
                .collect::<Vec<_>>();
            assert_eq!(
                db.library_commit(&key(), g, source, &tracks, State::Complete, None)?,
                State::Complete
            );
            while db.library_cleanup(&key())? != 0 {}
        }
        for source in [Source::liked(), Source::songs()] {
            db.library_promote(&key(), g, &source, State::Complete, None)?;
        }
        db.library_finish(&key(), g, true, None, 100)?;
        while db.library_cleanup(&key())? != 0 {}
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(summary(&h).await.tracks, library::MAX_TRACKS);
    let g = h
        .index_db(None, |db| {
            let g = db.library_begin(&key())?;
            db.library_register(&key(), g, &[Source::liked(), Source::songs()])?;
            for s in [Source::liked(), Source::songs()] {
                db.library_promote(&key(), g, &s, State::Complete, None)?;
            }
            Ok(g)
        })
        .await
        .unwrap();
    let mut plays = 1;
    let finish_latency = writer_turn(&h, plays, move |db| {
        db.library_finish(&key(), g, true, None, 200)
    })
    .await;
    let mut cleanup_worst = Duration::ZERO;
    let mut turns = 0;
    loop {
        let progress = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let result = progress.clone();
        plays += 1;
        cleanup_worst = cleanup_worst.max(
            writer_turn(&h, plays, move |db| {
                let n = db.library_cleanup(&key())?;
                assert!(n <= library::CLEANUP_MEMBERSHIPS.max(library::CLEANUP_TRACKS));
                result.store(n, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .await,
        );
        if progress.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            break;
        }
        turns += 1;
    }
    assert!(turns >= library::MAX_MEMBERSHIPS / library::CLEANUP_MEMBERSHIPS);
    assert_eq!(summary(&h).await.tracks, 0);
    assert_eq!(summary(&h).await.coverage.sources_total, 2);
    assert_eq!(h.dropped(), 0);
    eprintln!(
        "R46-3 memberships={} unique_tracks={} cleanup_turns={turns} finish_play_ms={:.3} cleanup_play_ms={:.3} worst_play_ms={:.3} dropped={}",
        library::MAX_MEMBERSHIPS,
        library::MAX_TRACKS,
        finish_latency.as_secs_f64() * 1000.,
        cleanup_worst.as_secs_f64() * 1000.,
        finish_latency.max(cleanup_worst).as_secs_f64() * 1000.,
        h.dropped()
    );
    finish(&h).await;
}

async fn writer_turn(
    h: &Arc<ListeningHistory>,
    id: u64,
    op: impl FnOnce(&mut HistoryDb) -> Result<(), ytm_core::history::HistoryError> + Send + 'static,
) -> Duration {
    use ytm_player::play_log::PlayLog;
    let (entered, wait) = tokio::sync::oneshot::channel();
    let (go, ready) = std::sync::mpsc::channel();
    let port = h.clone();
    let task = tokio::spawn(async move {
        port.index_db(None, move |db| {
            entered.send(()).unwrap();
            ready.recv().unwrap();
            op(db)
        })
        .await
        .unwrap();
    });
    wait.await.unwrap();
    let start = std::time::Instant::now();
    h.emit(ytm_player::play_log::PlayFact::Start {
        id,
        session: Some(1),
        play: ytm_core::history::Play {
            video_id: "99999999999".into(),
            title: "Synthetic pending play".into(),
            artist: None,
            artist_id: None,
            album: None,
            duration_s: Some(100.),
            source: ytm_core::history::Source::Queue,
            started_at: 1,
            ended_at: None,
            played_s: 0.,
            max_position_s: 0.,
            outcome: ytm_core::history::Outcome::InProgress,
        },
    });
    go.send(()).unwrap();
    let ack = h
        .index_db(None, move |db| {
            assert_eq!(db.summary(Some(1))?.plays, id as i64);
            Ok(std::time::Instant::now())
        })
        .await
        .unwrap();
    task.await.unwrap();
    ack.duration_since(start)
}

#[tokio::test]
async fn refresh_resumes_tombstones_before_fetching_returning_playlist() {
    let (_dir, h) = history().await;
    h.index_db(None, |db| {
        let source = Source {
            id: "PLreturn".into(),
            kind: Kind::Playlist,
            title: "Synthetic".into(),
        };
        let g = db.library_begin(&key())?;
        db.library_register(
            &key(),
            g,
            &[source.clone(), Source::liked(), Source::songs()],
        )?;
        db.library_commit(&key(), g, &source, &[track(1)], State::Complete, None)?;
        for s in [Source::liked(), Source::songs()] {
            db.library_promote(&key(), g, &s, State::Complete, None)?;
        }
        db.library_finish(&key(), g, true, None, 100)?;
        let g = db.library_begin(&key())?;
        db.library_register(&key(), g, &[Source::liked(), Source::songs()])?;
        for s in [Source::liked(), Source::songs()] {
            db.library_promote(&key(), g, &s, State::Complete, None)?;
        }
        db.library_finish(&key(), g, true, None, 200)
    })
    .await
    .unwrap();
    let (fake, _) = Fake::new(vec![
        (Request::Playlists, playlists(&["PLreturn"], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
        (Request::Playlist("PLreturn".into()), page(&[2], None)),
    ]);
    execute(&h, &fake, Caps::default()).await;
    assert_eq!(ids(&h).await, [2]);
    assert!(summary(&h).await.coverage.complete);
    h.index_db(None, |db| {
        assert_eq!(
            db.indexed_tracks(&key(), None, 10)?.tracks[0].playlists,
            ["PLreturn"]
        );
        Ok(())
    })
    .await
    .unwrap();
    finish(&h).await;
}

mod snapshot_cancellation;
