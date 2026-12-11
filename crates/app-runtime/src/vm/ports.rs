//! What the AppModel needs from the rest of the app. Tests implement these with fakes.

use std::future::Future;
use std::sync::{Arc, Mutex};

use tokio::sync::{broadcast, watch};
use ytm_core::bridge::{BridgeError, BridgeStatus};
use ytm_core::browse::*;
use ytm_core::browse_service::{Browse, BrowseError, BrowseSource, PageRequest};
use ytm_core::session::CookieJar;
use ytm_player::{AudioDevice, Command, PlaybackEvent};

use crate::services::{AppServices, SignInError};
use crate::vm::model::UiUpdate;
use crate::vm::pages::PageData;

pub trait BrowsePort: Send + Sync + 'static {
    fn cached_page(&self, req: &PageRequest) -> Option<(PageData, i64)>;
    fn fetch_page(
        &self,
        req: &PageRequest,
    ) -> impl Future<Output = Result<PageData, BrowseError>> + Send;
    fn search_page(
        &self,
        query: &str,
        filter: Option<SearchFilter>,
    ) -> impl Future<Output = Result<PageData, BrowseError>> + Send;
    fn suggestions_for(
        &self,
        query: &str,
    ) -> impl Future<Output = Result<Suggestions, BrowseError>> + Send;
    fn more_page(&self, cursor: &str)
    -> impl Future<Output = Result<MorePage, BrowseError>> + Send;
    fn set_like(
        &self,
        video_id: &str,
        liked: bool,
    ) -> impl Future<Output = Result<(), BrowseError>> + Send;
    fn track_like_status(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<Option<LikeStatus>, BrowseError>> + Send;
    fn add_to_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        allow_duplicates: bool,
    ) -> impl Future<Output = Result<(), BrowseError>> + Send;
    fn remove_from_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        set_video_id: &str,
    ) -> impl Future<Output = Result<(), BrowseError>> + Send;
    fn create_playlist(
        &self,
        title: &str,
        video_id: &str,
    ) -> impl Future<Output = Result<String, BrowseError>> + Send;
}

pub trait PlayerPort: Send + Sync + 'static {
    fn send(&self, command: Command);
    fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent>;
    fn set_volume(&self, percent: f64);
    fn set_mute(&self, muted: bool);
    fn set_normalization(&self, on: bool);
    fn set_audio_studio(&self, settings: ytm_player::StudioSettings);
    fn audio_studio_failed(&self) -> bool;
    fn audio_devices(&self) -> Vec<AudioDevice>;
    fn set_audio_device(&self, name: &str) -> bool;
}

pub trait AccountPort: Send + Sync + 'static {
    fn signed_in(&self) -> impl Future<Output = bool> + Send;
    fn ensure_session(&self) -> impl Future<Output = Result<bool, BridgeError>> + Send;
    fn sign_in(&self, jar: CookieJar) -> impl Future<Output = Result<(), SignInError>> + Send;
    fn sign_out(&self) -> impl Future<Output = Result<(), String>> + Send;
    /// Opens the sign-in window and waits. `Ok(None)`: the user closed it.
    fn login_window(&self) -> impl Future<Output = Result<Option<CookieJar>, String>> + Send;
    fn cancel_login(&self);
    fn bridge_status(&self) -> watch::Receiver<BridgeStatus>;
}

pub trait IntegrationsPort: Send + Sync + 'static {
    fn configure(&self, config: ytm_integrations::IntegrationConfig);
    fn lastfm(&self, request: ytm_integrations::LastfmRequest);
    fn status(&self) -> watch::Receiver<ytm_integrations::IntegrationStatus>;
}

impl IntegrationsPort for ytm_integrations::Integrations {
    fn configure(&self, config: ytm_integrations::IntegrationConfig) {
        self.configure(config);
    }
    fn lastfm(&self, request: ytm_integrations::LastfmRequest) {
        self.lastfm(request);
    }
    fn status(&self) -> watch::Receiver<ytm_integrations::IntegrationStatus> {
        self.status()
    }
}

pub trait ListeningHistoryPort: Send + Sync + 'static {
    fn dj_read(
        &self,
        _session: Option<u64>,
        _account: String,
        _request: crate::smart_dj::Request,
    ) -> crate::smart_playlists::Job<'_, crate::smart_dj::ResultView> {
        Box::pin(async { Err("Smart DJ unavailable".into()) })
    }

    fn discovery_read(
        &self,
        _session: Option<u64>,
        _account: String,
    ) -> crate::smart_playlists::Job<'_, ytm_player::DiscoverySignals> {
        Box::pin(async { Ok(Default::default()) })
    }
    fn organisation_read(
        &self,
        _session: Option<u64>,
        _account: String,
    ) -> crate::smart_playlists::Job<'_, ytm_core::history::organisation::Snapshot> {
        Box::pin(async { Err("Playlist organisation unavailable".into()) })
    }
    fn organisation_write(
        &self,
        _session: Option<u64>,
        _account: String,
        _request: ytm_core::history::organisation::Write,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(async { Err("Playlist organisation unavailable".into()) })
    }
    fn snapshot_epoch(&self) -> u64 {
        0
    }
    fn snapshot_read(
        &self,
        _session: Option<u64>,
        _account: String,
        _playlist: String,
    ) -> crate::playlist_snapshots::ReadJob<'_> {
        Box::pin(async { Err(crate::playlist_snapshots::FAILURE.into()) })
    }
    fn snapshot_write(
        &self,
        _session: Option<u64>,
        _account: String,
        _request: crate::playlist_snapshots::Write,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(async { Err(crate::playlist_snapshots::FAILURE.into()) })
    }
    fn stats_read(
        &self,
        _session: Option<u64>,
        _account: String,
    ) -> crate::smart_playlists::Job<'_, ytm_core::history::stats::Stats> {
        Box::pin(async { Err("Listening stats unavailable".into()) })
    }
    fn stats_export(
        &self,
        _session: Option<u64>,
        _account: String,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(async { Err("CSV export unavailable".into()) })
    }
    fn changes(&self) -> watch::Receiver<u64> {
        watch::channel(0).1
    }
    fn smart_read(
        &self,
        _session: Option<u64>,
        _account: String,
        _request: crate::smart_playlists::Read,
        _enabled: bool,
        _seed: u64,
    ) -> crate::smart_playlists::Job<'_, crate::smart_playlists::ReadResult> {
        Box::pin(async { Err("Smart playlists unavailable".into()) })
    }
    fn smart_write(
        &self,
        _session: Option<u64>,
        _account: String,
        _request: crate::smart_playlists::Write,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(async { Err("Smart playlists unavailable".into()) })
    }

    fn configure_index(&self, enabled: bool);
    fn refresh_index(&self);
    fn library_status(&self) -> watch::Receiver<crate::library_index::Status>;

    fn status(&self) -> watch::Receiver<crate::listening_history::Status>;
    fn action(
        &self,
        session: Option<u64>,
        account: String,
        action: crate::listening_history::Action,
    ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}
impl ListeningHistoryPort for crate::listening_history::ListeningHistory {
    fn dj_read(
        &self,
        session: Option<u64>,
        account: String,
        request: crate::smart_dj::Request,
    ) -> crate::smart_playlists::Job<'_, crate::smart_dj::ResultView> {
        Box::pin(self.dj_read(session, account, request))
    }

    fn discovery_read(
        &self,
        session: Option<u64>,
        account: String,
    ) -> crate::smart_playlists::Job<'_, ytm_player::DiscoverySignals> {
        Box::pin(self.discovery_read(session, account))
    }
    fn organisation_read(
        &self,
        session: Option<u64>,
        account: String,
    ) -> crate::smart_playlists::Job<'_, ytm_core::history::organisation::Snapshot> {
        Box::pin(self.organisation_read(session, account))
    }
    fn organisation_write(
        &self,
        session: Option<u64>,
        account: String,
        request: ytm_core::history::organisation::Write,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(self.organisation_write(session, account, request))
    }
    fn snapshot_epoch(&self) -> u64 {
        self.index_epoch.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn snapshot_read(
        &self,
        session: Option<u64>,
        account: String,
        playlist: String,
    ) -> crate::playlist_snapshots::ReadJob<'_> {
        Box::pin(self.snapshot_read(session, account, playlist))
    }
    fn snapshot_write(
        &self,
        session: Option<u64>,
        account: String,
        request: crate::playlist_snapshots::Write,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(self.snapshot_write(session, account, request))
    }
    fn stats_read(
        &self,
        session: Option<u64>,
        account: String,
    ) -> crate::smart_playlists::Job<'_, ytm_core::history::stats::Stats> {
        Box::pin(self.stats_read(session, account))
    }
    fn stats_export(
        &self,
        session: Option<u64>,
        account: String,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(self.stats_export(session, account))
    }
    fn changes(&self) -> watch::Receiver<u64> {
        self.changes()
    }
    fn smart_read(
        &self,
        session: Option<u64>,
        account: String,
        request: crate::smart_playlists::Read,
        enabled: bool,
        seed: u64,
    ) -> crate::smart_playlists::Job<'_, crate::smart_playlists::ReadResult> {
        Box::pin(self.smart_read(session, account, request, enabled, seed))
    }
    fn smart_write(
        &self,
        session: Option<u64>,
        account: String,
        request: crate::smart_playlists::Write,
    ) -> crate::smart_playlists::Job<'_, String> {
        Box::pin(self.smart_write(session, account, request))
    }

    fn configure_index(&self, enabled: bool) {
        self.configure_index(enabled);
    }
    fn refresh_index(&self) {
        self.refresh_index();
    }
    fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
        self.library_status()
    }

    fn status(&self) -> watch::Receiver<crate::listening_history::Status> {
        self.status()
    }
    fn action(
        &self,
        session: Option<u64>,
        account: String,
        action: crate::listening_history::Action,
    ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.action(session, account, action))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Navigation {
    Push,
    Replace,
    Back,
    Forward,
}

pub trait UiSink: Send + Sync + 'static {
    /// Optional save observation; existing renderers retain their update and persistence contract.
    fn settings_saved(
        &self,
        _settings: &crate::settings::Settings,
        _device_index: usize,
        _error: Option<std::io::ErrorKind>,
    ) {
    }
    /// Opt-in identity observation; legacy renderers retain exactly their existing updates.
    fn observes_queue_identity(&self) -> bool {
        false
    }
    fn queue_identity(&self, _epoch: u64, _generation: u64, _entries: Vec<u64>) {}

    /// Optional effective LikeIndex knowledge, ordered with send; Slint inherits the no-op.
    fn like_known(&self, _epoch: u64, _video_id: &str, _liked: Option<bool>) {}
    /// Forget all mirrored knowledge; surviving owned values follow on passive overflow.
    fn likes_reset(&self, _epoch: u64) {}
    /// A click on an unknown song is waiting on its status lookup (true) or no longer is.
    fn like_pending(&self, _epoch: u64, _video_id: &str, _pending: bool) {}
    /// Optional observation only; Slint retains its existing update stream and behavior.
    fn mutations_pending(&self, _epoch: u64, _count: usize) {}
    /// Accepted navigation, ordered before the first Page of this visit.
    fn navigation(&self, _visit: u64, _movement: Navigation) {}
    /// Optional continuation progress for the current page generation.
    fn pagination(&self, _generation: u64, _loading: bool) {}
    fn send(&self, update: UiUpdate);
    /// Ordered invalidation before updates for a different account, including signed-in switches.
    fn account_changed(&self, _epoch: u64) {}
    /// Opt in to hiding retained player metadata across account changes. Slint keeps its sequence.
    fn fences_playback_metadata(&self) -> bool {
        false
    }
    /// FIFO controller acknowledgment after an explicit, validated player action in this epoch.
    fn playback_ready(&self, _epoch: u64) {}
}

impl<S: BrowseSource> BrowsePort for Browse<S> {
    fn cached_page(&self, req: &PageRequest) -> Option<(PageData, i64)> {
        fn read<T: serde::de::DeserializeOwned, S: BrowseSource>(
            b: &Browse<S>,
            req: &PageRequest,
            wrap: fn(T) -> PageData,
        ) -> Option<(PageData, i64)> {
            b.cached::<T>(req).map(|c| (wrap(c.value), c.fetched_at))
        }
        match req {
            PageRequest::Home => read(self, req, PageData::Home),
            PageRequest::Library(_) | PageRequest::Shelf { .. } => read(self, req, PageData::List),
            PageRequest::History => read(self, req, PageData::History),
            PageRequest::Playlist(_) => read(self, req, PageData::Playlist),
            PageRequest::Album(_) => read(self, req, PageData::Album),
            PageRequest::Artist(_) => read(self, req, PageData::Artist),
        }
    }

    async fn fetch_page(&self, req: &PageRequest) -> Result<PageData, BrowseError> {
        Ok(match req {
            PageRequest::Home => PageData::Home(self.fetch(req).await?),
            PageRequest::Library(_) | PageRequest::Shelf { .. } => {
                PageData::List(self.fetch(req).await?)
            }
            PageRequest::History => PageData::History(self.fetch(req).await?),
            PageRequest::Playlist(_) => PageData::Playlist(self.fetch(req).await?),
            PageRequest::Album(_) => PageData::Album(self.fetch(req).await?),
            PageRequest::Artist(_) => PageData::Artist(self.fetch(req).await?),
        })
    }

    async fn search_page(
        &self,
        query: &str,
        filter: Option<SearchFilter>,
    ) -> Result<PageData, BrowseError> {
        Ok(match filter {
            None => PageData::Search(self.search(query).await?),
            Some(f) => PageData::List(self.search_filtered(query, f).await?),
        })
    }

    async fn suggestions_for(&self, query: &str) -> Result<Suggestions, BrowseError> {
        self.suggestions(query).await
    }

    async fn more_page(&self, cursor: &str) -> Result<MorePage, BrowseError> {
        self.more(cursor).await
    }

    async fn set_like(&self, video_id: &str, liked: bool) -> Result<(), BrowseError> {
        if liked {
            self.like(video_id).await
        } else {
            self.unlike(video_id).await
        }
    }

    async fn track_like_status(&self, video_id: &str) -> Result<Option<LikeStatus>, BrowseError> {
        self.like_status(video_id).await
    }

    async fn add_to_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        allow_duplicates: bool,
    ) -> Result<(), BrowseError> {
        self.playlist_add(playlist_id, &[video_id.to_owned()], allow_duplicates)
            .await
    }

    async fn remove_from_playlist(
        &self,
        playlist_id: &str,
        video_id: &str,
        set_video_id: &str,
    ) -> Result<(), BrowseError> {
        self.playlist_remove(
            playlist_id,
            &[(video_id.to_owned(), set_video_id.to_owned())],
        )
        .await
    }

    async fn create_playlist(&self, title: &str, video_id: &str) -> Result<String, BrowseError> {
        self.playlist_create(title, &[video_id.to_owned()]).await
    }
}

impl PlayerPort for AppServices {
    fn send(&self, command: Command) {
        self.controller.send(command);
    }

    fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent> {
        self.controller.subscribe()
    }

    fn set_volume(&self, percent: f64) {
        if let Err(e) = self.player.set_volume(percent) {
            tracing::warn!(error = ?e, "could not set volume");
        }
    }

    fn set_mute(&self, muted: bool) {
        if let Err(e) = self.player.set_mute(muted) {
            tracing::warn!(error = ?e, "could not set mute");
        }
    }

    fn set_normalization(&self, on: bool) {
        self.player.set_normalization(on);
    }

    fn set_audio_studio(&self, settings: ytm_player::StudioSettings) {
        self.player.set_audio_studio(settings);
    }
    fn audio_studio_failed(&self) -> bool {
        self.player.audio_studio_failed()
    }

    fn audio_devices(&self) -> Vec<AudioDevice> {
        self.player.audio_devices().unwrap_or_default()
    }

    fn set_audio_device(&self, name: &str) -> bool {
        self.player.set_audio_device(name).is_ok()
    }
}

pub struct LiveAccount {
    pub services: Arc<AppServices>,
    pub login_cancel: Mutex<Option<crate::login_process::LoginCancel>>,
    pub profile: Option<std::path::PathBuf>,
    /// Frontend selects an executable that handles --sign-in before starting its GUI.
    pub login_program: Arc<dyn Fn() -> std::io::Result<std::path::PathBuf> + Send + Sync>,
}

impl AccountPort for LiveAccount {
    async fn signed_in(&self) -> bool {
        self.services.session.signed_in().await
    }

    async fn ensure_session(&self) -> Result<bool, BridgeError> {
        self.services.session.ensure_session().await
    }

    async fn sign_in(&self, jar: CookieJar) -> Result<(), SignInError> {
        self.services.session.sign_in(jar).await
    }

    async fn sign_out(&self) -> Result<(), String> {
        self.services
            .session
            .sign_out()
            .await
            .map_err(|e| ytm_core::redact::redact(&e.to_string()).into_owned())
    }

    async fn login_window(&self) -> Result<Option<CookieJar>, String> {
        let program =
            (self.login_program)().map_err(|_| "The sign-in window failed.".to_owned())?;
        let (cancel, request) = crate::login_process::LoginCancel::channel();
        *self.login_cancel.lock().expect("login cancel lock") = Some(cancel);
        let args = crate::profile::sign_in_args(self.profile.as_deref());
        let args: Vec<_> = args.iter().map(|arg| arg.as_os_str()).collect();
        let result = crate::login_process::run_process(program.as_os_str(), &args, request).await;
        self.login_cancel.lock().expect("login cancel lock").take();
        result
    }

    fn cancel_login(&self) {
        if let Some(cancel) = self
            .login_cancel
            .lock()
            .expect("login cancel lock")
            .as_ref()
        {
            cancel.cancel();
        }
    }

    fn bridge_status(&self) -> watch::Receiver<BridgeStatus> {
        self.services.bridge.status()
    }
}
