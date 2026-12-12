//! Fold playback events into a latest-value snapshot and scrobble events.

use std::sync::Arc;

use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};
use ytm_core::models::Track;
use ytm_player::{PlaybackEvent, PlaybackStatus};

use crate::scrobble::{ScrobbleClock, ScrobbleEvent};

#[derive(Debug, Clone, PartialEq)]
pub struct TrackMeta {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub primary_artist: Option<String>,
    pub album: Option<String>,
    pub duration_s: Option<f64>,
    pub thumbnail: Option<String>,
}

impl TrackMeta {
    pub fn from_track(track: &Track) -> Self {
        Self {
            video_id: track.video_id.clone(),
            title: track.title.clone(),
            artist: track.artist_line(),
            primary_artist: track
                .artists
                .iter()
                .find(|a| !a.name.trim().is_empty())
                .map(|a| a.name.clone()),
            album: track.album.as_ref().map(|a| a.name.clone()),
            duration_s: track.duration_s.filter(|s| *s > 0).map(f64::from),
            thumbnail: track.thumbnail.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Stopped,
    Loading,
    Playing,
    Paused,
    Buffering,
}

impl From<PlaybackStatus> for Status {
    fn from(status: PlaybackStatus) -> Self {
        match status {
            PlaybackStatus::Stopped => Self::Stopped,
            PlaybackStatus::Loading => Self::Loading,
            PlaybackStatus::Playing => Self::Playing,
            PlaybackStatus::Paused => Self::Paused,
            PlaybackStatus::Buffering => Self::Buffering,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub track: Option<Arc<TrackMeta>>,
    pub play: u64,
    pub status: Status,
    pub position_s: f64,
    pub position_at: Instant,
    pub duration_s: Option<f64>,
    pub seeks: u64,
    /// Generation of accepted media positions, excluding extrapolated state changes.
    pub positions: u64,
    /// App volume 0..=100, once the player has reported one.
    pub volume: Option<f64>,
    /// The player's own mute; false until it reports one.
    pub muted: bool,
}

impl Snapshot {
    pub fn position_now(&self, now: Instant) -> f64 {
        let mut position = self.position_s;
        if self.status == Status::Playing {
            position += now
                .saturating_duration_since(self.position_at)
                .as_secs_f64();
        }
        if let Some(duration) = self.duration_s {
            position = position.min(duration);
        }
        position.max(0.0)
    }
}

pub struct Tracker {
    snapshot: Snapshot,
    clock: ScrobbleClock,
}

impl Tracker {
    pub fn new(now: Instant) -> Self {
        Self {
            snapshot: Snapshot {
                track: None,
                play: 0,
                status: Status::Stopped,
                position_s: 0.0,
                position_at: now,
                duration_s: None,
                seeks: 0,
                positions: 0,
                volume: None,
                muted: false,
            },
            clock: ScrobbleClock::new(),
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn apply(&mut self, event: &PlaybackEvent, now: Instant, unix: i64) -> Vec<ScrobbleEvent> {
        match event {
            PlaybackEvent::TrackChanged(item) => {
                let track = item
                    .as_ref()
                    .map(|i| Arc::new(TrackMeta::from_track(&i.track)));
                let emitted = self.clock.track(track.clone(), now);
                self.snapshot.play = self.snapshot.play.wrapping_add(1);
                self.snapshot.status = if track.is_some() {
                    Status::Loading
                } else {
                    Status::Stopped
                };
                self.snapshot.duration_s = track.as_ref().and_then(|t| t.duration_s);
                self.snapshot.track = track;
                self.snapshot.position_s = 0.0;
                self.snapshot.position_at = now;
                emitted
            }
            PlaybackEvent::State(status) => {
                self.snapshot.position_s = self.snapshot.position_now(now);
                self.snapshot.position_at = now;
                self.snapshot.status = (*status).into();
                self.clock.status(self.snapshot.status, now, unix)
            }
            PlaybackEvent::Position { secs } => {
                if secs.is_finite() && *secs >= 0.0 {
                    self.snapshot.positions = self.snapshot.positions.wrapping_add(1);
                    self.snapshot.position_s = *secs;
                    self.snapshot.position_at = now;
                }
                self.clock.tick(now)
            }
            PlaybackEvent::Duration { secs } => {
                self.snapshot.duration_s = if secs.is_finite() && *secs > 0.0 {
                    Some(*secs)
                } else {
                    self.snapshot.track.as_ref().and_then(|t| t.duration_s)
                };
                self.clock.duration(self.snapshot.duration_s);
                self.clock.tick(now)
            }
            PlaybackEvent::Seeked => {
                self.snapshot.seeks = self.snapshot.seeks.wrapping_add(1);
                Vec::new()
            }
            PlaybackEvent::QueueChanged(queue) => {
                let current = queue.current.and_then(|i| queue.items.get(i));
                if current.map(|i| i.track.video_id.as_str())
                    != self.snapshot.track.as_ref().map(|t| t.video_id.as_str())
                {
                    // Queue notifications precede track/stop events that close the old play.
                    self.snapshot.track =
                        current.map(|i| Arc::new(TrackMeta::from_track(&i.track)));
                    self.snapshot.duration_s =
                        self.snapshot.track.as_ref().and_then(|t| t.duration_s);
                }
                Vec::new()
            }
            PlaybackEvent::Volume(volume) => {
                if volume.is_finite() {
                    self.snapshot.volume = Some(volume.clamp(0.0, 100.0));
                }
                Vec::new()
            }
            PlaybackEvent::Mute(muted) => {
                self.snapshot.muted = *muted;
                Vec::new()
            }
            PlaybackEvent::SnapshotBoundary(_)
            | PlaybackEvent::PlaybackOptions { .. }
            | PlaybackEvent::Notice(_)
            | PlaybackEvent::DjAppended { .. }
            | PlaybackEvent::AudioStudioFailed(_) => Vec::new(),
        }
    }

    fn lagged(&mut self) {
        // Only TrackChanged may install a trusted play; resync metadata cannot.
        self.clock = ScrobbleClock::new();
    }
}

pub fn spawn_hub(
    events: broadcast::Receiver<PlaybackEvent>,
) -> (
    watch::Receiver<Snapshot>,
    mpsc::UnboundedReceiver<ScrobbleEvent>,
    JoinHandle<()>,
) {
    run_hub(events, std::future::pending(), None, None)
}

pub(crate) fn spawn_hub_with_finish(
    events: broadcast::Receiver<PlaybackEvent>,
    finish: oneshot::Receiver<()>,
    volume: Option<f64>,
    report_audio: crate::ReportAudio,
) -> (
    watch::Receiver<Snapshot>,
    mpsc::UnboundedReceiver<ScrobbleEvent>,
    JoinHandle<()>,
) {
    run_hub(
        events,
        async {
            let _ = finish.await;
        },
        volume,
        Some(report_audio),
    )
}

fn run_hub(
    mut events: broadcast::Receiver<PlaybackEvent>,
    finish: impl Future<Output = ()> + Send + 'static,
    volume: Option<f64>,
    report_audio: Option<crate::ReportAudio>,
) -> (
    watch::Receiver<Snapshot>,
    mpsc::UnboundedReceiver<ScrobbleEvent>,
    JoinHandle<()>,
) {
    let mut tracker = Tracker::new(Instant::now());
    // The player reported its startup volume before we subscribed; later events override it.
    if let Some(volume) = volume {
        tracker.apply(&PlaybackEvent::Volume(volume), Instant::now(), 0);
    }
    let (snap_tx, snap_rx) = watch::channel(tracker.snapshot().clone());
    let (scrobble_tx, scrobble_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        tokio::pin!(finish);
        loop {
            tokio::select! {
                biased;
                () = &mut finish => {
                    loop {
                        match events.try_recv() {
                            Ok(event) => {
                                publish(&mut tracker, &event, &snap_tx, &scrobble_tx);
                                // Keep the overall finish timeout effective even with a busy producer.
                                tokio::task::yield_now().await;
                            }
                            Err(broadcast::error::TryRecvError::Lagged(n)) => {
                                tracker.lagged();
                                tracing::warn!(missed = n, "integration hub lagged during finish");
                                break;
                            }
                            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed) => break,
                        }
                    }
                    break;
                }
                event = events.recv() => match event {
                    Ok(event) => publish(&mut tracker, &event, &snap_tx, &scrobble_tx),
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracker.lagged();
                        tracing::warn!(missed = n, "integration hub lagged");
                        // The missed range may hold a mute or volume change.
                        if let Some(report) = &report_audio {
                            report();
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
        for event in tracker.clock.track(None, Instant::now()) {
            let _ = scrobble_tx.send(event);
        }
        // scrobble_tx drops only after the final play has been closed.
    });
    (snap_rx, scrobble_rx, task)
}

fn publish(
    tracker: &mut Tracker,
    event: &PlaybackEvent,
    snapshots: &watch::Sender<Snapshot>,
    scrobbles: &mpsc::UnboundedSender<ScrobbleEvent>,
) {
    for event in tracker.apply(event, Instant::now(), ytm_core::now_unix()) {
        let _ = scrobbles.send(event);
    }
    snapshots.send_replace(tracker.snapshot().clone());
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Duration;
    use ytm_core::models::{AlbumRef, ArtistRef, Track};
    use ytm_player::{QueueItem, QueueView, Repeat};

    fn item(id: &str) -> QueueItem {
        QueueItem {
            dj: false,
            entry: 1,
            suggested: false,
            track: Track {
                video_id: id.into(),
                title: "Fake song".into(),
                artists: vec![ArtistRef {
                    name: "Fake artist".into(),
                    id: None,
                }],
                album: None,
                duration_s: Some(200),
                thumbnail: None,
            },
        }
    }

    fn queue(id: &str) -> PlaybackEvent {
        PlaybackEvent::QueueChanged(QueueView {
            items: vec![item(id)],
            current: Some(0),
            repeat: Repeat::Off,
            shuffled: false,
        })
    }

    fn playing(t: Instant) -> Tracker {
        let mut tracker = Tracker::new(t);
        tracker.apply(&PlaybackEvent::TrackChanged(Some(item("fake-a"))), t, 1);
        assert!(matches!(
            tracker
                .apply(&PlaybackEvent::State(PlaybackStatus::Playing), t, 2)
                .as_slice(),
            [ScrobbleEvent::NowPlaying(_)]
        ));
        tracker
    }

    #[test]
    fn track_metadata_joins_artists_and_uses_first_nonblank_and_album_name() {
        let mut track = item("fake-a").track;
        track.artists = [" ", "First", "Second"]
            .into_iter()
            .map(|name| ArtistRef {
                name: name.into(),
                id: None,
            })
            .collect();
        track.album = Some(AlbumRef {
            name: "Fake album".into(),
            id: Some("album-id".into()),
        });
        let meta = TrackMeta::from_track(&track);
        assert_eq!(meta.artist, " , First, Second");
        assert_eq!(meta.primary_artist.as_deref(), Some("First"));
        assert_eq!(meta.album.as_deref(), Some("Fake album"));
    }

    #[test]
    fn only_accepted_positions_advance_the_generation() {
        let t = Instant::now();
        let mut tracker = playing(t);
        assert_eq!(tracker.snapshot().positions, 0);
        for secs in [20.0, 20.0, 150.0] {
            let previous = tracker.snapshot().positions;
            tracker.apply(&PlaybackEvent::Position { secs }, t, 1);
            assert_eq!(tracker.snapshot().positions, previous + 1);
        }
        for event in [
            PlaybackEvent::Seeked,
            PlaybackEvent::State(PlaybackStatus::Buffering),
            PlaybackEvent::State(PlaybackStatus::Playing),
            PlaybackEvent::Duration { secs: 200.0 },
            PlaybackEvent::Position { secs: f64::NAN },
            PlaybackEvent::Position {
                secs: f64::INFINITY,
            },
            PlaybackEvent::Position { secs: -1.0 },
            PlaybackEvent::TrackChanged(Some(item("fake-b"))),
        ] {
            tracker.apply(&event, t + Duration::from_secs(1), 1);
            assert_eq!(tracker.snapshot().positions, 3);
        }
        tracker.apply(
            &PlaybackEvent::Position { secs: 0.0 },
            t + Duration::from_secs(2),
            1,
        );
        assert_eq!(tracker.snapshot().positions, 4);
    }

    #[test]
    fn track_state_duration_seek_and_position_are_folded() {
        let t = Instant::now();
        let mut tracker = playing(t);
        assert_eq!(tracker.snapshot().play, 1);
        for secs in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            tracker.apply(&PlaybackEvent::Duration { secs }, t, 1);
            assert_eq!(tracker.snapshot().duration_s, Some(200.0));
        }
        tracker.apply(&PlaybackEvent::Duration { secs: 150.0 }, t, 1);
        tracker.apply(&PlaybackEvent::Position { secs: 140.0 }, t, 1);
        assert_eq!(
            tracker.snapshot().position_now(t + Duration::from_secs(5)),
            145.0
        );
        assert_eq!(
            tracker.snapshot().position_now(t + Duration::from_secs(50)),
            150.0
        );
        tracker.apply(
            &PlaybackEvent::State(PlaybackStatus::Paused),
            t + Duration::from_secs(5),
            1,
        );
        assert_eq!(
            tracker.snapshot().position_now(t + Duration::from_secs(60)),
            145.0
        );
        tracker.apply(&PlaybackEvent::Seeked, t + Duration::from_secs(6), 1);
        assert_eq!(tracker.snapshot().seeks, 1);
        tracker.apply(
            &PlaybackEvent::State(PlaybackStatus::Stopped),
            t + Duration::from_secs(7),
            1,
        );
        assert_eq!(tracker.snapshot().status, Status::Stopped);
        tracker.apply(
            &PlaybackEvent::TrackChanged(Some(item("fake-a"))),
            t + Duration::from_secs(8),
            1,
        );
        assert_eq!(tracker.snapshot().play, 2);
        assert_eq!(tracker.snapshot().position_s, 0.0);
        assert_eq!(tracker.snapshot().duration_s, Some(200.0));
        tracker.apply(
            &PlaybackEvent::TrackChanged(None),
            t + Duration::from_secs(9),
            1,
        );
        assert_eq!(tracker.snapshot().play, 3);
        assert!(tracker.snapshot().track.is_none());
    }

    #[test]
    fn forward_seek_past_threshold_within_ten_seconds_does_not_scrobble() {
        let t = Instant::now();
        let mut tracker = playing(t);
        assert!(
            tracker
                .apply(&PlaybackEvent::Seeked, t + Duration::from_secs(5), 1)
                .is_empty()
        );
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 180.0 },
                    t + Duration::from_secs(5),
                    1
                )
                .is_empty()
        );
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::TrackChanged(None),
                    t + Duration::from_secs(10),
                    1
                )
                .is_empty()
        );
    }

    #[test]
    fn backward_seek_still_counts_wall_clock_play_time() {
        let t = Instant::now();
        let mut tracker = playing(t);
        tracker.apply(
            &PlaybackEvent::Position { secs: 60.0 },
            t + Duration::from_secs(60),
            1,
        );
        tracker.apply(&PlaybackEvent::Seeked, t + Duration::from_secs(60), 1);
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 0.0 },
                    t + Duration::from_secs(60),
                    1
                )
                .is_empty()
        );
        assert!(matches!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 40.0 },
                    t + Duration::from_secs(100),
                    1
                )
                .as_slice(),
            [ScrobbleEvent::Scrobble { started_at: 2, .. }]
        ));
    }

    #[test]
    fn metadata_resync_preserves_play_until_next_track_change() {
        let t = Instant::now();
        let mut tracker = playing(t);
        assert!(
            tracker
                .apply(&queue("fake-b"), t + Duration::from_secs(150), 1)
                .is_empty()
        );
        assert_eq!(
            tracker.snapshot().track.as_ref().unwrap().video_id,
            "fake-b"
        );
        assert_eq!(tracker.snapshot().status, Status::Playing);
        assert_eq!(tracker.snapshot().play, 1);
        assert!(matches!(
            tracker
                .apply(
                    &PlaybackEvent::State(PlaybackStatus::Playing),
                    t + Duration::from_secs(160),
                    1
                )
                .as_slice(),
            [ScrobbleEvent::Scrobble { track, started_at: 2, .. }]
                if track.video_id == "fake-a"
        ));
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 190.0 },
                    t + Duration::from_secs(400),
                    1
                )
                .is_empty()
        );
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::TrackChanged(Some(item("fake-b"))),
                    t + Duration::from_secs(500),
                    1
                )
                .is_empty()
        );
        assert_eq!(
            tracker
                .apply(
                    &PlaybackEvent::State(PlaybackStatus::Playing),
                    t + Duration::from_secs(500),
                    3
                )
                .len(),
            1
        );
        assert!(matches!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 100.0 },
                    t + Duration::from_secs(600),
                    1
                )
                .as_slice(),
            [ScrobbleEvent::Scrobble { started_at: 3, .. }]
        ));
    }

    #[test]
    fn queue_then_track_change_scrobbles_old_play_once_at_threshold() {
        let t = Instant::now();
        let mut tracker = playing(t);
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 99.75 },
                    t + Duration::from_millis(99_750),
                    1
                )
                .is_empty()
        );
        let end = t + Duration::from_secs(100);
        assert!(tracker.apply(&queue("fake-b"), end, 1).is_empty());
        assert_eq!(
            tracker.snapshot().track.as_ref().unwrap().video_id,
            "fake-b"
        );
        assert!(matches!(
            tracker
                .apply(&PlaybackEvent::TrackChanged(Some(item("fake-b"))), end, 1)
                .as_slice(),
            [ScrobbleEvent::Scrobble { track, started_at: 2, duration_s: Some(200.0) }]
                if track.video_id == "fake-a"
        ));
        assert!(
            tracker
                .apply(&PlaybackEvent::State(PlaybackStatus::Loading), end, 1)
                .is_empty()
        );
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::TrackChanged(None),
                    end + Duration::from_secs(1),
                    1
                )
                .is_empty()
        );
    }

    #[test]
    fn empty_queue_then_stop_scrobbles_old_play_once_at_threshold() {
        let t = Instant::now();
        let mut tracker = playing(t);
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 99.75 },
                    t + Duration::from_millis(99_750),
                    1
                )
                .is_empty()
        );
        let end = t + Duration::from_secs(100);
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::QueueChanged(QueueView {
                        items: Vec::new(),
                        current: None,
                        repeat: Repeat::Off,
                        shuffled: false,
                    }),
                    end,
                    1
                )
                .is_empty()
        );
        assert!(tracker.snapshot().track.is_none());
        assert!(matches!(
            tracker
                .apply(&PlaybackEvent::State(PlaybackStatus::Stopped), end, 1)
                .as_slice(),
            [ScrobbleEvent::Scrobble { track, started_at: 2, duration_s: Some(200.0) }]
                if track.video_id == "fake-a"
        ));
        assert!(
            tracker
                .apply(
                    &PlaybackEvent::TrackChanged(None),
                    end + Duration::from_secs(1),
                    1
                )
                .is_empty()
        );
    }

    #[test]
    fn ordinary_queue_volume_and_notice_do_not_reset_clock() {
        let t = Instant::now();
        let mut tracker = playing(t);
        for event in [
            queue("fake-a"),
            PlaybackEvent::Volume(50.0),
            PlaybackEvent::Notice(ytm_player::Notice::NothingToRestore),
        ] {
            assert!(
                tracker
                    .apply(&event, t + Duration::from_secs(60), 1)
                    .is_empty()
            );
        }
        assert!(matches!(
            tracker
                .apply(
                    &PlaybackEvent::Position { secs: 100.0 },
                    t + Duration::from_secs(100),
                    1
                )
                .as_slice(),
            [ScrobbleEvent::Scrobble { .. }]
        ));
    }

    #[test]
    fn volume_is_tracked_clamped_and_ignores_non_finite_values() {
        let t = Instant::now();
        let mut tracker = Tracker::new(t);
        assert_eq!(tracker.snapshot().volume, None);
        for (volume, expected) in [
            (f64::NAN, None),
            (42.5, Some(42.5)),
            (f64::INFINITY, Some(42.5)),
            (130.0, Some(100.0)),
            (-3.0, Some(0.0)),
            (60.0, Some(60.0)),
        ] {
            assert!(
                tracker
                    .apply(&PlaybackEvent::Volume(volume), t, 1)
                    .is_empty()
            );
            assert_eq!(tracker.snapshot().volume, expected, "{volume}");
        }
        tracker.apply(&PlaybackEvent::TrackChanged(None), t, 1);
        assert_eq!(tracker.snapshot().volume, Some(60.0));
    }

    #[tokio::test(start_paused = true)]
    async fn hub_receives_events_buffered_before_spawn_and_closes_on_sender_drop() {
        let (tx, rx) = broadcast::channel(16);
        tx.send(PlaybackEvent::TrackChanged(Some(item("fake-a"))))
            .unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        tx.send(PlaybackEvent::Position { secs: 12.0 }).unwrap();
        let (mut snapshots, mut scrobbles, hub) = spawn_hub(rx);
        assert!(matches!(
            scrobbles.recv().await,
            Some(ScrobbleEvent::NowPlaying(_))
        ));
        snapshots.wait_for(|s| s.position_s == 12.0).await.unwrap();
        assert_eq!(snapshots.borrow().play, 1);
        drop(tx);
        hub.await.unwrap();
        assert!(scrobbles.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn lag_before_hub_runs_suppresses_scrobbling_until_track_changed() {
        let (tx, rx) = broadcast::channel(4);
        tx.send(PlaybackEvent::TrackChanged(Some(item("fake-a"))))
            .unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        for _ in 0..4 {
            tx.send(PlaybackEvent::Position { secs: 180.0 }).unwrap();
        }
        let (mut snapshots, mut scrobbles, hub) = spawn_hub(rx);
        snapshots.wait_for(|s| s.position_s == 180.0).await.unwrap();
        tx.send(queue("fake-b")).unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        snapshots
            .wait_for(|s| s.status == Status::Playing)
            .await
            .unwrap();
        tokio::time::advance(Duration::from_secs(300)).await;
        tx.send(PlaybackEvent::Position { secs: 190.0 }).unwrap();
        snapshots.wait_for(|s| s.position_s == 190.0).await.unwrap();
        assert!(scrobbles.try_recv().is_err());
        tx.send(PlaybackEvent::TrackChanged(Some(item("fake-b"))))
            .unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        assert!(matches!(
            scrobbles.recv().await,
            Some(ScrobbleEvent::NowPlaying(_))
        ));
        tokio::time::advance(Duration::from_secs(100)).await;
        tx.send(PlaybackEvent::Position { secs: 100.0 }).unwrap();
        assert!(matches!(
            scrobbles.recv().await,
            Some(ScrobbleEvent::Scrobble { .. })
        ));
        drop(tx);
        hub.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn startup_volume_is_seeded_overridden_by_events_and_kept_across_lag() {
        let (tx, rx) = broadcast::channel(2);
        let (_finish, finish) = oneshot::channel();
        let (mut snapshots, _scrobbles, hub) =
            spawn_hub_with_finish(rx, finish, Some(35.0), std::sync::Arc::new(|| {}));
        assert_eq!(snapshots.borrow().volume, Some(35.0));
        tx.send(PlaybackEvent::Volume(70.0)).unwrap();
        tx.send(PlaybackEvent::Mute(true)).unwrap();
        snapshots
            .wait_for(|s| s.volume == Some(70.0) && s.muted)
            .await
            .unwrap();
        for secs in 1..=6 {
            tx.send(PlaybackEvent::Position {
                secs: f64::from(secs),
            })
            .unwrap();
        }
        snapshots.wait_for(|s| s.position_s == 6.0).await.unwrap();
        assert_eq!(snapshots.borrow().volume, Some(70.0));
        assert!(snapshots.borrow().muted);
        drop(tx);
        hub.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_lagged_hub_gets_the_mute_and_volume_reported_again() {
        let (tx, rx) = broadcast::channel(4);
        let (finish_tx, finish) = oneshot::channel();
        let reporter = tx.clone();
        // Stands in for the player re-reporting its state from its own task.
        let report: crate::ReportAudio = std::sync::Arc::new(move || {
            let reporter = reporter.clone();
            tokio::spawn(async move {
                reporter.send(PlaybackEvent::Volume(20.0)).unwrap();
                reporter.send(PlaybackEvent::Mute(true)).unwrap();
            });
        });
        let (mut snapshots, _scrobbles, hub) =
            spawn_hub_with_finish(rx, finish, Some(35.0), report);
        // The changes are overwritten before the hub reads them.
        tx.send(PlaybackEvent::Mute(true)).unwrap();
        tx.send(PlaybackEvent::Volume(20.0)).unwrap();
        for secs in 1..=4 {
            tx.send(PlaybackEvent::Position {
                secs: f64::from(secs),
            })
            .unwrap();
        }
        tokio::time::timeout(
            Duration::from_secs(5),
            snapshots.wait_for(|s| s.volume == Some(20.0) && s.muted),
        )
        .await
        .expect("the lagged hub never got the mute back")
        .unwrap();
        finish_tx.send(()).unwrap();
        hub.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn lag_resets_active_clock_and_preserves_snapshot_status() {
        let (tx, rx) = broadcast::channel(4);
        let (mut snapshots, mut scrobbles, hub) = spawn_hub(rx);
        tx.send(PlaybackEvent::TrackChanged(Some(item("fake-a"))))
            .unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        scrobbles.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(150)).await;
        for _ in 0..8 {
            tx.send(PlaybackEvent::Position { secs: 180.0 }).unwrap();
        }
        snapshots.wait_for(|s| s.position_s == 180.0).await.unwrap();
        assert_eq!(snapshots.borrow().status, Status::Playing);
        assert!(scrobbles.try_recv().is_err());
        drop(tx);
        hub.await.unwrap();
        assert!(scrobbles.recv().await.is_none());
    }
}
