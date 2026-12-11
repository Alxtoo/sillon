use super::*;
use tokio::sync::oneshot;
use ytm_core::history::snapshots::{CAPTURE_ROWS, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    Fetch,
    Staging,
    QueuedPublish,
}
#[derive(Clone, Copy, Debug)]
enum Cause {
    Account,
    Disable,
    Complete,
}
struct DelayedPlaylist {
    fake: Fake,
    release: Mutex<Option<oneshot::Receiver<()>>>,
}
impl Pages for DelayedPlaylist {
    async fn page(&self, request: Request) -> Result<Page, BridgeError> {
        let gate = if request == Request::Playlist("PLtest".into()) {
            self.release.lock().unwrap().take()
        } else {
            None
        };
        let result = self.fake.page(request).await;
        if let Some(gate) = gate {
            gate.await.unwrap();
        }
        result
    }
}
async fn versions(h: &ListeningHistory) -> Vec<Snapshot> {
    h.index_db(None, |db| db.snapshots(&key(), "PLtest"))
        .await
        .unwrap()
}
async fn wait_until(mut predicate: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            std::time::Instant::now() < deadline,
            "barrier was never reached"
        );
        tokio::task::yield_now().await;
    }
}
async fn capture_case(boundary: Boundary, cause: Cause) {
    let (_dir, h) = history().await;
    // Both protected endpoints must survive the cancelled third automatic version.
    for id in [7, 8] {
        let (fake, _) = Fake::new(vec![
            (Request::Playlists, playlists(&["PLtest"], None)),
            (Request::Playlist("LM".into()), page(&[], None)),
            (Request::Songs, page(&[], None)),
            (Request::Playlist("PLtest".into()), page(&[id], None)),
        ]);
        execute(&h, &fake, Caps::default()).await;
    }
    let before = versions(&h).await;
    assert_eq!(before.len(), 2);
    let before_ids: Vec<_> = before.iter().map(|s| (s.id, s.ids())).collect();
    let clock = manual_clock();
    h.configure_index(true);
    let (fake, mut requests) = Fake::new(vec![
        (Request::Playlists, playlists(&["PLtest"], None)),
        (Request::Playlist("LM".into()), page(&[], None)),
        (Request::Songs, page(&[], None)),
        (
            Request::Playlist("PLtest".into()),
            page(&(100..5100).collect::<Vec<_>>(), None),
        ),
    ]);
    let (release_fetch, gate) = oneshot::channel();
    let (reached, wait) = oneshot::channel();
    let (resume, paused) = oneshot::channel();
    if boundary != Boundary::Fetch {
        *h.snapshot_capture_pause.lock().unwrap() = Some(crate::playlist_snapshots::CapturePause {
            staged: if boundary == Boundary::Staging {
                CAPTURE_ROWS
            } else {
                5000
            },
            reached,
            resume: paused,
        });
    }
    let task = tokio::spawn(run(
        h.clone(),
        DelayedPlaylist {
            fake: fake.clone(),
            release: Mutex::new(Some(gate)),
        },
        Caps::default(),
    ));
    wait_idle(&h).await;
    h.refresh_index();
    assert_eq!(requests.recv().await.unwrap(), Request::Playlists);
    for expected in [
        Request::Playlist("LM".into()),
        Request::Songs,
        Request::Playlist("PLtest".into()),
    ] {
        tokio::time::advance(Duration::from_millis(500)).await;
        assert_eq!(requests.recv().await.unwrap(), expected);
    }
    let mut release_fetch = Some(release_fetch);
    let mut resume = Some(resume);
    if boundary != Boundary::Fetch {
        release_fetch.take().unwrap().send(()).unwrap();
        wait.await.unwrap();
    }
    // The barrier follows a successfully acknowledged real staging turn; reads still
    // expose only the old versions, even after promotion of the complete index source.
    let visible = versions(&h).await;
    assert_eq!(
        visible.iter().map(|s| (s.id, s.ids())).collect::<Vec<_>>(),
        before_ids
    );
    // Promotion really happened before capture staging; the pre-fetch case retains the old source.
    assert_eq!(
        h.index_db(None, |db| Ok(db
            .indexed_tracks(&key(), None, 100)?
            .tracks
            .into_iter()
            .find(|t| t.playlists.iter().any(|p| p == "PLtest"))
            .unwrap()
            .metadata
            .video_id
            .parse::<usize>()
            .unwrap()))
            .await
            .unwrap(),
        if boundary == Boundary::Fetch { 8 } else { 100 }
    );
    let mut writer_release = None;
    let mut writer_task = None;
    if boundary == Boundary::QueuedPublish {
        let (entered, entered_rx) = oneshot::channel();
        let (release, blocking_rx) = std::sync::mpsc::channel();
        let port = h.clone();
        writer_task = Some(tokio::spawn(async move {
            port.index_db(None, move |_| {
                entered.send(()).unwrap();
                blocking_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                Ok(())
            })
            .await
            .unwrap();
        }));
        entered_rx.await.unwrap();
        assert_eq!(h.queued_controls(), 0);
        resume.take().unwrap().send(()).unwrap();
        // The final stage has completed: this is the real publication operation queued
        // behind our blocked writer, before its execution-time epoch check.
        wait_until(|| h.queued_controls() == 1).await;
        writer_release = Some(release);
    }
    let mut scope_task = None;
    match cause {
        Cause::Account => {
            let epoch = h.index_epoch.load(std::sync::atomic::Ordering::SeqCst);
            let port = h.clone();
            scope_task = Some(tokio::spawn(async move {
                port.scope(Some(2)).await;
            }));
            wait_until(|| h.index_epoch.load(std::sync::atomic::Ordering::SeqCst) != epoch).await;
        }
        Cause::Disable => h.configure_index(false),
        Cause::Complete => {}
    }
    if let Some(release) = writer_release {
        release.send(()).unwrap();
    }
    if let Some(release) = release_fetch {
        release.send(()).unwrap();
    }
    if let Some(resume) = resume {
        let _ = resume.send(());
    }
    if let Some(task) = writer_task {
        task.await.unwrap();
    }
    if let Some(task) = scope_task {
        task.await.unwrap();
    }
    h.library_status()
        .wait_for(|s| !s.refreshing)
        .await
        .unwrap();
    h.stop_index();
    task.await.unwrap();
    let after = versions(&h).await;
    if matches!(cause, Cause::Complete) {
        assert_eq!(after.len(), 3);
        assert_eq!(after[0].tracks.len(), 5000);
        assert_eq!(after[0].source, ytm_core::history::snapshots::Source::Auto);
        assert_eq!(
            after[1..]
                .iter()
                .map(|s| (s.id, s.ids()))
                .collect::<Vec<_>>(),
            before_ids
        );
    } else {
        assert_eq!(
            after.iter().map(|s| (s.id, s.ids())).collect::<Vec<_>>(),
            before_ids,
            "{boundary:?} / {cause:?}"
        );
    }
    assert_eq!(
        h.index_db(None, |db| db.snapshot_discard_staging(&key()))
            .await,
        Some(0)
    );
    assert_eq!(fake.calls.lock().unwrap().len(), 4);
    finish(&h).await;
    clock.abort();
}
#[tokio::test(start_paused = true)]
async fn automatic_capture_cancelled_before_commit_preserves_old_versions() {
    for cause in [Cause::Account, Cause::Disable] {
        capture_case(Boundary::Fetch, cause).await;
    }
}
#[tokio::test(start_paused = true)]
async fn automatic_capture_cancelled_during_staging_preserves_old_versions() {
    for cause in [Cause::Account, Cause::Disable] {
        capture_case(Boundary::Staging, cause).await;
    }
}
#[tokio::test(start_paused = true)]
async fn automatic_capture_cancelled_with_publication_queued_preserves_old_versions() {
    for cause in [Cause::Account, Cause::Disable] {
        capture_case(Boundary::QueuedPublish, cause).await;
    }
}
#[tokio::test(start_paused = true)]
async fn automatic_capture_queued_publication_control() {
    capture_case(Boundary::QueuedPublish, Cause::Complete).await;
}
