//! Optional playback integrations. Services communicate through channels only.

mod config;
pub mod discord;
pub mod hub;
pub mod lastfm;
pub mod local_api;
pub mod scrobble;
pub mod smtc;

pub use config::*;

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use tokio::{
    sync::{Mutex, broadcast, mpsc, oneshot, watch},
    task::{AbortHandle, JoinHandle},
    time::{Duration, timeout},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaAction {
    Play,
    Pause,
    TogglePause,
    Next,
    Previous,
    Seek(f64),
    /// App volume 0..=100 and/or the player's real mute (control pipe), admitted as one
    /// change. A level alone never unmutes.
    Volume {
        level: Option<f64>,
        muted: Option<bool>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastfmRequest {
    Connect,
    Cancel,
    Disconnect,
}

pub type ArtworkUrl = Arc<dyn Fn(&str, u32) -> Option<String> + Send + Sync>;
pub type OpenUrl = Arc<dyn Fn(&str) + Send + Sync>;
/// Delivers actions from local APIs to the app; must not block. Returns whether the app
/// accepted the action.
pub type ActionSink = Arc<dyn Fn(MediaAction) -> bool + Send + Sync>;
/// Asks the player to report its volume and mute again; must not block.
pub type ReportAudio = Arc<dyn Fn() + Send + Sync>;

pub struct IntegrationDeps {
    pub events: broadcast::Receiver<ytm_player::PlaybackEvent>,
    pub config: IntegrationConfig,
    /// The volume the app applies at startup (its player reports it before we subscribe).
    pub volume: f64,
    /// Called when the hub lagged past player events, so the mute and volume it reports
    /// come back.
    pub report_audio: ReportAudio,
    pub db: Arc<ytm_core::db::Db>,
    pub lastfm_session_file: PathBuf,
    pub artwork: ArtworkUrl,
    pub open_url: OpenUrl,
}

struct HubTask {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

pub struct Integrations {
    config: watch::Sender<IntegrationConfig>,
    status: watch::Sender<IntegrationStatus>,
    snapshots: watch::Receiver<hub::Snapshot>,
    lastfm: mpsc::UnboundedSender<LastfmRequest>,
    artwork: ArtworkUrl,
    hub: Mutex<Option<HubTask>>,
    hub_abort: AbortHandle,
    discord: discord::worker::Service,
    lastfm_task: Mutex<Option<JoinHandle<()>>>,
    lastfm_abort: Option<AbortHandle>,
    actions: Arc<OnceLock<ActionSink>>,
    local: local_api::Services,
}

impl Integrations {
    /// Keep playback integrations running when Last.fm storage cannot be opened.
    pub fn start_without_lastfm(deps: IntegrationDeps) -> Self {
        let integrations = Self::start_hub(deps).0;
        integrations.status.send_modify(|status| {
            status.lastfm.state = LastfmState::SignedOut;
            status.lastfm.problem = Some(LastfmProblem::Offline);
        });
        integrations
    }

    /// Called inside a Tokio runtime, with an already-subscribed event receiver.
    pub fn start(deps: IntegrationDeps) -> Self {
        match lastfm::HttpTransport::new() {
            Ok(transport) => Self::start_with_transport(deps, transport),
            Err(_) => {
                tracing::error!("Last.fm HTTP client initialization failed");
                Self::start_hub(deps).0
            }
        }
    }

    fn start_with_transport(deps: IntegrationDeps, transport: impl lastfm::Transport) -> Self {
        let db = deps.db.clone();
        let session = lastfm::session::SessionFile::new(deps.lastfm_session_file.clone());
        let open_url = deps.open_url.clone();
        let (mut integrations, scrobbles, requests) = Self::start_hub(deps);
        let task = tokio::spawn(lastfm::run(lastfm::ServiceDeps {
            transport,
            db,
            session,
            open_url,
            config: integrations.config.subscribe(),
            scrobbles,
            requests,
            status: integrations.status.clone(),
            timing: lastfm::Timing::default(),
            clock: lastfm::SystemClock,
        }));
        integrations.lastfm_abort = Some(task.abort_handle());
        integrations.lastfm_task = Mutex::new(Some(task));
        integrations
    }

    fn start_hub(
        deps: IntegrationDeps,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<scrobble::ScrobbleEvent>,
        mpsc::UnboundedReceiver<LastfmRequest>,
    ) {
        let initial = IntegrationStatus {
            discord: discord::config_status(&deps.config.discord),
            lastfm: LastfmStatus {
                state: if deps.config.lastfm.enabled {
                    LastfmState::NotConfigured
                } else {
                    LastfmState::Off
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let (config, _) = watch::channel(deps.config);
        let (status, _) = watch::channel(initial);
        let (stop, finish) = oneshot::channel();
        let (snapshots, scrobbles, task) =
            hub::spawn_hub_with_finish(deps.events, finish, Some(deps.volume), deps.report_audio);
        let hub_abort = task.abort_handle();
        let discord = discord::worker::Service::start(
            config.subscribe(),
            snapshots.clone(),
            status.clone(),
            deps.artwork.clone(),
        );
        let (lastfm, requests) = mpsc::unbounded_channel();
        let actions = Arc::new(OnceLock::new());
        let local = local_api::Services::start(local_api::Deps {
            config: config.subscribe(),
            snapshots: snapshots.clone(),
            status: status.clone(),
            artwork: deps.artwork.clone(),
            actions: actions.clone(),
            widget_addr: ([127, 0, 0, 1], local_api::widget::PORT).into(),
            pipe_name: local_api::pipe::pipe_name(),
        });
        (
            Self {
                config,
                status,
                snapshots,
                lastfm,
                artwork: deps.artwork,
                hub: Mutex::new(Some(HubTask {
                    stop: Some(stop),
                    task,
                })),
                hub_abort,
                discord,
                lastfm_task: Mutex::new(None),
                lastfm_abort: None,
                actions,
                local,
            },
            scrobbles,
            requests,
        )
    }

    pub fn configure(&self, config: IntegrationConfig) {
        self.config.send_replace(config);
    }

    pub fn config(&self) -> watch::Receiver<IntegrationConfig> {
        self.config.subscribe()
    }

    pub fn snapshots(&self) -> watch::Receiver<hub::Snapshot> {
        self.snapshots.clone()
    }

    pub fn status(&self) -> watch::Receiver<IntegrationStatus> {
        self.status.subscribe()
    }

    pub fn lastfm(&self, request: LastfmRequest) {
        if self.lastfm.send(request).is_err() {
            tracing::debug!("Last.fm request dropped: service not running");
        }
    }

    pub fn artwork(&self) -> ArtworkUrl {
        self.artwork.clone()
    }

    /// Where local APIs (the control pipe) send actions; set once by the app.
    pub fn connect_actions(&self, sink: ActionSink) {
        if self.actions.set(sink).is_err() {
            tracing::warn!("integration actions already connected");
        }
    }

    /// Close local APIs, drain the hub and Last.fm queue, then stop Discord, within
    /// three seconds.
    pub async fn finish(&self) {
        self.local.request_stop();
        let result = timeout(Duration::from_secs(3), async {
            let mut hub = self.hub.lock().await;
            if let Some(hub) = hub.as_mut() {
                if let Some(stop) = hub.stop.take() {
                    let _ = stop.send(());
                }
                if let Err(error) = (&mut hub.task).await {
                    tracing::error!(panicked = error.is_panic(), "integration hub task failed");
                }
            }
            *hub = None;
            let mut lastfm = self.lastfm_task.lock().await;
            if let Some(task) = lastfm.as_mut()
                && let Err(error) = task.await
            {
                tracing::error!(panicked = error.is_panic(), "Last.fm service task failed");
            }
            *lastfm = None;
            self.discord.finish().await;
            self.local.finish().await;
        })
        .await;
        if result.is_err() {
            self.hub_abort.abort();
            if let Some(abort) = &self.lastfm_abort {
                abort.abort();
            }
            self.discord.request_stop();
            self.local.abort();
            tracing::error!("integration finish timed out; hub aborted");
        }
    }
}

impl Drop for Integrations {
    fn drop(&mut self) {
        self.hub_abort.abort();
        if let Some(abort) = &self.lastfm_abort {
            abort.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobble::ScrobbleEvent;
    use tokio::time::{Duration, Instant};
    use ytm_core::models::{ArtistRef, Track};
    use ytm_player::{PlaybackEvent, PlaybackStatus, QueueItem};

    fn deps(events: broadcast::Receiver<PlaybackEvent>) -> IntegrationDeps {
        IntegrationDeps {
            events,
            config: IntegrationConfig::default(),
            volume: 100.0,
            report_audio: Arc::new(|| {}),
            db: Arc::new(ytm_core::db::Db::open_in_memory().unwrap()),
            lastfm_session_file: PathBuf::new(),
            artwork: Arc::new(|_, _| None),
            open_url: Arc::new(|_| panic!("must not open a URL")),
        }
    }

    fn track_event() -> PlaybackEvent {
        PlaybackEvent::TrackChanged(Some(QueueItem {
            dj: false,
            entry: 1,
            suggested: false,
            track: Track {
                video_id: "fake-a".into(),
                title: "Fake song".into(),
                artists: vec![ArtistRef {
                    name: "Fake artist".into(),
                    id: None,
                }],
                album: None,
                duration_s: Some(200),
                thumbnail: None,
            },
        }))
    }

    #[tokio::test(start_paused = true)]
    async fn finish_durably_records_threshold_play_while_http_is_gated() {
        struct Gated(mpsc::UnboundedSender<()>);
        impl lastfm::Transport for Gated {
            async fn post(&self, _: String) -> Option<(u16, String)> {
                self.0.send(()).unwrap();
                std::future::pending().await
            }
        }
        for buffered_position in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("fake.db");
            let file = dir.path().join("fake.bin");
            lastfm::session::SessionFile::new(file.clone())
                .save(&lastfm::session::LastfmSession {
                    name: "fake-user".into(),
                    key: "fake-session-key".into(),
                    api_key: "fake-api-key".into(),
                })
                .unwrap();
            let (tx, rx) = broadcast::channel(16);
            let mut deps = deps(rx);
            deps.db = Arc::new(ytm_core::db::Db::open(&db_path).unwrap());
            deps.lastfm_session_file = file;
            deps.config.lastfm = LastfmConfig {
                enabled: true,
                credentials: Some(LastfmCredentials {
                    api_key: "fake-api-key".into(),
                    api_secret: "fake-api-secret".into(),
                }),
            };
            let (posted, mut posts) = mpsc::unbounded_channel();
            let integrations = Integrations::start_with_transport(deps, Gated(posted));
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while integrations.status().borrow().lastfm.state != LastfmState::Connected {
                assert!(std::time::Instant::now() < deadline);
                tokio::task::yield_now().await;
            }
            tx.send(track_event()).unwrap();
            tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
                .unwrap();
            posts.recv().await.unwrap();
            tokio::time::advance(Duration::from_secs(100)).await;
            if buffered_position {
                tx.send(PlaybackEvent::Position { secs: 100.0 }).unwrap();
            }
            let start = Instant::now();
            integrations.finish().await;
            assert!(start.elapsed() <= Duration::from_secs(3));
            drop(integrations);
            let db = ytm_core::db::Db::open(&db_path).unwrap();
            let rows = db.scrobble_batch("fake-user", 50).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].video_id, "fake-a");
            assert_eq!(rows[0].duration_s, Some(200));
        }
    }

    fn abandoned_save_after_finish(action: u8, phase: u8) {
        struct Auth(mpsc::UnboundedSender<oneshot::Sender<String>>);
        impl lastfm::Transport for Auth {
            async fn post(&self, _: String) -> Option<(u16, String)> {
                let (tx, rx) = oneshot::channel();
                self.0.send(tx).ok()?;
                Some((200, rx.await.ok()?))
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("lastfm.bin");
            let (_events, rx) = broadcast::channel(16);
            let mut deps = deps(rx);
            deps.lastfm_session_file = path.clone();
            deps.open_url = Arc::new(|_| {});
            deps.config.lastfm = LastfmConfig {
                enabled: true,
                credentials: Some(LastfmCredentials {
                    api_key: "fake-api-key".into(),
                    api_secret: "fake-api-secret".into(),
                }),
            };
            let original_config = deps.config.clone();
            let (tx, mut calls) = mpsc::unbounded_channel();
            let integrations = Integrations::start_with_transport(deps, Auth(tx));
            let mut status = integrations.status();
            status
                .wait_for(|s| s.lastfm.state == LastfmState::SignedOut)
                .await
                .unwrap();
            integrations.lastfm(LastfmRequest::Connect);
            calls
                .recv()
                .await
                .unwrap()
                .send(r#"{"token":"fake-token"}"#.into())
                .unwrap();
            let session_reply = calls.recv().await.unwrap();
            let (release, gate) = std::sync::mpsc::channel();
            let (entered, ready) = oneshot::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(20)).unwrap();
            });
            ready.await.unwrap();
            status.borrow_and_update();
            session_reply
                .send(r#"{"session":{"name":"fake-user","key":"fake-session-key"}}"#.into())
                .unwrap();
            // This publication follows submission of the save behind the blocking gate.
            status.changed().await.unwrap();
            assert_eq!(status.borrow().lastfm.state, LastfmState::Authorizing);
            let (release, blocker) = if phase > 0 {
                let (release_next, gate_next) = std::sync::mpsc::channel();
                let (entered_next, ready_next) = oneshot::channel();
                let next = tokio::task::spawn_blocking(move || {
                    entered_next.send(()).unwrap();
                    gate_next.recv_timeout(Duration::from_secs(20)).unwrap();
                });
                status.borrow_and_update();
                release.send(()).unwrap();
                blocker.await.unwrap();
                ready_next.await.unwrap();
                // The write finished; promotion is submitted behind the second gate.
                status.changed().await.unwrap();
                assert!(dir.path().join("lastfm.bin.pending").exists());
                assert!(!path.exists());
                (release_next, next)
            } else {
                (release, blocker)
            };
            let (release, blocker) = if phase == 2 {
                let (release_next, gate_next) = std::sync::mpsc::channel();
                let (entered_next, ready_next) = std::sync::mpsc::channel();
                let next = tokio::task::spawn_blocking(move || {
                    entered_next.send(()).unwrap();
                    gate_next.recv_timeout(Duration::from_secs(20)).unwrap();
                });
                release.send(()).unwrap();
                // Hold the current-thread executor until rename finishes, so its result
                // cannot be consumed before the cancellation request below is queued.
                ready_next.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(path.exists());
                drop(blocker);
                (release_next, next)
            } else {
                (release, blocker)
            };
            match action {
                0 => integrations.lastfm(LastfmRequest::Cancel),
                1 => {
                    let mut config = original_config.clone();
                    config.lastfm.enabled = false;
                    integrations.configure(config);
                }
                2 => integrations.lastfm(LastfmRequest::Disconnect),
                3 => {
                    let mut config = original_config.clone();
                    config.lastfm.credentials.as_mut().unwrap().api_key = "fake-new-api-key".into();
                    integrations.configure(config);
                }
                _ => {}
            }
            let expected = if action == 1 {
                LastfmState::Off
            } else if action == 4 {
                LastfmState::Authorizing
            } else {
                LastfmState::SignedOut
            };
            timeout(
                Duration::from_secs(5),
                status.wait_for(|s| s.lastfm.state == expected),
            )
            .await
            .unwrap()
            .unwrap();
            let start = Instant::now();
            timeout(Duration::from_secs(5), integrations.finish())
                .await
                .unwrap();
            assert!(start.elapsed() >= Duration::from_secs(3));
            let task = integrations.lastfm_task.lock().await.take().unwrap();
            assert!(task.await.unwrap_err().is_cancelled());
            release.send(()).unwrap();
            blocker.await.unwrap();
            // The sole blocking worker completes the submitted save before this barrier.
            tokio::task::spawn_blocking(|| {}).await.unwrap();
            assert!(
                !path.exists(),
                "an abandoned save must never become a session"
            );
            drop(integrations);

            let (_events, rx) = broadcast::channel(16);
            let mut restart = self::deps(rx);
            restart.lastfm_session_file = path.clone();
            restart.config = original_config;
            let (tx, mut calls) = mpsc::unbounded_channel();
            let integrations = Integrations::start_with_transport(restart, Auth(tx));
            let mut status = integrations.status();
            status
                .wait_for(|s| {
                    matches!(
                        s.lastfm.state,
                        LastfmState::SignedOut | LastfmState::Connected
                    )
                })
                .await
                .unwrap();
            assert_eq!(status.borrow().lastfm.state, LastfmState::SignedOut);
            assert!(!path.exists());
            assert!(!dir.path().join("lastfm.bin.pending").exists());
            assert!(calls.try_recv().is_err());
            integrations.finish().await;
        });
    }

    #[test]
    fn cancelled_save_cannot_reconnect_after_finish_timeout() {
        for phase in 0..3 {
            abandoned_save_after_finish(0, phase);
        }
    }

    #[test]
    fn disabled_save_cannot_reconnect_after_finish_timeout() {
        for phase in 0..3 {
            abandoned_save_after_finish(1, phase);
        }
    }

    #[test]
    fn disconnected_save_cannot_reconnect_after_finish_timeout() {
        for phase in 0..3 {
            abandoned_save_after_finish(2, phase);
        }
    }

    #[test]
    fn changed_key_save_cannot_reconnect_after_finish_timeout() {
        for phase in 0..3 {
            abandoned_save_after_finish(3, phase);
        }
    }

    #[test]
    fn aborted_unpromoted_save_cannot_reconnect_after_finish_timeout() {
        for phase in 0..2 {
            abandoned_save_after_finish(4, phase);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn finish_closes_play_at_threshold_without_a_final_position_event() {
        let (tx, rx) = broadcast::channel(16);
        let (integrations, mut scrobbles, _requests) = Integrations::start_hub(deps(rx));
        tx.send(track_event()).unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        scrobbles.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(100)).await;
        integrations.finish().await;
        assert!(matches!(
            scrobbles.recv().await,
            Some(ScrobbleEvent::Scrobble {
                duration_s: Some(200.0),
                ..
            })
        ));
        assert!(scrobbles.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn finish_drains_buffered_duration_then_closes_play_before_receiver() {
        let (tx, rx) = broadcast::channel(16);
        let (integrations, mut scrobbles, _requests) = Integrations::start_hub(deps(rx));
        tx.send(track_event()).unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        assert!(matches!(
            scrobbles.recv().await,
            Some(ScrobbleEvent::NowPlaying(_))
        ));
        tokio::time::advance(Duration::from_secs(100)).await;
        // No position tick: the final duration must be folded before closing the play.
        tx.send(PlaybackEvent::Duration { secs: 180.0 }).unwrap();
        integrations.finish().await;
        assert!(matches!(
            scrobbles.recv().await,
            Some(ScrobbleEvent::Scrobble {
                duration_s: Some(180.0),
                ..
            })
        ));
        assert!(scrobbles.recv().await.is_none());
        assert_eq!(tx.receiver_count(), 0);
        integrations.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn finish_stops_drain_at_lag_without_scrobbling_untrusted_play() {
        let (tx, rx) = broadcast::channel(4);
        let (integrations, mut scrobbles, _requests) = Integrations::start_hub(deps(rx));
        tx.send(track_event()).unwrap();
        tx.send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        scrobbles.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(100)).await;
        for _ in 0..8 {
            tx.send(PlaybackEvent::Position { secs: 190.0 }).unwrap();
        }
        integrations.finish().await;
        assert!(scrobbles.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn start_uses_subscribed_receiver_and_config_can_be_replaced() {
        let (tx, rx) = broadcast::channel(16);
        tx.send(track_event()).unwrap();
        let integrations = Integrations::start(deps(rx));
        let mut snapshots = integrations.snapshots();
        snapshots.wait_for(|s| s.play == 1).await.unwrap();
        assert_eq!(integrations.status().borrow().discord, DiscordStatus::Off);
        let mut config = integrations.config();
        integrations.configure(IntegrationConfig {
            media_controls: true,
            ..Default::default()
        });
        config.changed().await.unwrap();
        assert!(config.borrow().media_controls);
        integrations.lastfm(LastfmRequest::Connect);
        assert!((integrations.artwork())("fake-thumbnail", 256).is_none());
        integrations.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn enabled_services_have_placeholder_not_configured_status() {
        let (_tx, rx) = broadcast::channel(16);
        let mut deps = deps(rx);
        deps.config.discord.enabled = true;
        deps.config.lastfm.enabled = true;
        let integrations = Integrations::start(deps);
        assert_eq!(
            integrations.status().borrow().discord,
            DiscordStatus::NotConfigured
        );
        assert_eq!(
            integrations.status().borrow().lastfm.state,
            LastfmState::NotConfigured
        );
        integrations.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn finish_aborts_a_stuck_hub_within_three_seconds() {
        let (_tx, rx) = broadcast::channel(4);
        let mut integrations = Integrations::start(deps(rx));
        integrations.finish().await;
        let task = tokio::spawn(std::future::pending::<()>());
        let abort = task.abort_handle();
        integrations.hub_abort = abort.clone();
        *integrations.hub.lock().await = Some(HubTask { stop: None, task });
        let start = Instant::now();
        integrations.finish().await;
        assert_eq!(start.elapsed(), Duration::from_secs(3));
        tokio::task::yield_now().await;
        assert!(abort.is_finished());
    }
}
