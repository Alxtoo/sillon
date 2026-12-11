//! Long-lived services for the desktop app, and the session lifecycle (spec §4.5).

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, broadcast, oneshot};
use ytm_core::bridge::{BridgeConfig, BridgeError, BridgeEvent, BridgeHandle, ErrorKind};
use ytm_core::browse_service::Browse;
use ytm_core::db::Db;
use ytm_core::page_cache::PageCache;
use ytm_core::paths::{AppPaths, Resources};
use ytm_core::session::{CookieJar, SessionStore};
use ytm_player::{ControllerHandle, DbQueueStore, Deps, Player, PlayerConfig, spawn_controller};
use ytm_stream::{BridgeSource, StreamResolver, YtDlp};

use crate::settings::Settings;

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("Those cookies don't contain a signed-in YouTube session.")]
    NotSignedIn,
    #[error("Sign-in couldn't be applied ({0:?}). You're still signed in as before.")]
    Rejected(ErrorKind),
    #[error(
        "Signed in for this session, but it couldn't be saved ({0:?}). You'll need to sign in again next time."
    )]
    Save(std::io::ErrorKind),
}

#[derive(Debug, thiserror::Error)]
pub enum SignOutError {
    #[error(
        "Signed out, but the saved session couldn't be deleted ({0:?}). Delete %APPDATA%\\ytm-revamped\\session.bin, or it will sign you back in next time."
    )]
    FileNotDeleted(std::io::ErrorKind),
}

#[derive(Default)]
struct Persistence {
    applied: bool,
    id: Option<u64>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
    history_stop: Option<oneshot::Sender<()>>,
}

/// Owns which account is active. One operation at a time (the slot mutex).
pub struct SessionManager {
    state: Arc<SessionState>,
}

struct SessionState {
    bridge: BridgeHandle,
    store: Arc<SessionStore>,
    cache: PageCache,
    slot: Arc<Mutex<Persistence>>,
    history: std::sync::Mutex<Option<HistoryBinding>>,
    history_ready: tokio::sync::watch::Sender<Option<u64>>,
    extension_ready: tokio::sync::watch::Sender<Option<u64>>,
}

impl SessionManager {
    /// Loads a saved session and starts persisting its cookie rotations. Doesn't wait for the bridge.
    pub fn start(bridge: BridgeHandle, store: SessionStore, cache: PageCache) -> Self {
        let store = Arc::new(store);
        let mut slot = Persistence::default();
        let events = bridge.subscribe();
        match store.load_with_id() {
            Ok(Some((id, jar))) => {
                cache.check_owner(&format!("session:{id}"));
                slot.applied = true;
                start_persistence(&bridge, &store, &mut slot, id, jar, events);
            }
            Ok(None) => {
                cache.check_owner("none");
            }
            Err(e) => {
                cache.check_owner("none");
                tracing::warn!(kind = ?e.kind(), "saved session is unreadable; starting signed out")
            }
        }
        Self {
            state: Arc::new(SessionState {
                bridge,
                store,
                cache,
                slot: Arc::new(Mutex::new(slot)),
                history: std::sync::Mutex::new(None),
                history_ready: tokio::sync::watch::channel(None).0,
                extension_ready: tokio::sync::watch::channel(None).0,
            }),
        }
    }

    async fn attach_history(
        &self,
        history: Arc<crate::listening_history::ListeningHistory>,
        controller: ControllerHandle,
    ) {
        let mut slot = self.state.slot.lock().await;
        *self.state.history.lock().unwrap() = Some((history, controller));
        apply_history_scope(&self.state, slot.id).await;
        resolve_history(self.state.clone(), &mut slot);
    }

    pub async fn signed_in(&self) -> bool {
        self.state.slot.lock().await.applied
    }

    /// Applies the saved session if the bridge doesn't hold one (startup, after going offline).
    pub async fn ensure_session(&self) -> Result<bool, BridgeError> {
        let state = self.state.clone();
        let slot = state.slot.clone().lock_owned().await;
        tokio::spawn(async move {
            if !slot.applied {
                return Ok(false);
            }
            if state.bridge.current_session().is_some() {
                state.history_ready.send_replace(slot.id);
                state.extension_ready.send_replace(slot.id);
                return Ok(true);
            }
            let Some(id) = slot.id else { return Ok(false) };
            let jar = match state.store.load_with_id() {
                Ok(Some((saved, jar))) if saved == id => jar,
                _ => return Ok(false),
            };
            let applied = state.bridge.set_session(jar).await.map(|()| true);
            if applied.is_ok() {
                state.history_ready.send_replace(Some(id));
                state.extension_ready.send_replace(Some(id));
            }
            applied
        })
        .await
        .expect("session application task failed")
    }

    /// Once started, account operations complete even if their caller is dropped.
    pub async fn sign_in(&self, jar: CookieJar) -> Result<(), SignInError> {
        let state = self.state.clone();
        let mut slot = state.slot.clone().lock_owned().await;
        tokio::spawn(async move {
            if !jar.is_signed_in(ytm_core::now_unix()) {
                return Err(SignInError::NotSignedIn);
            }
            invalidate_index(&state);
            let previous_extension_ready = *state.extension_ready.borrow();
            state.extension_ready.send_replace(None);
            let previous_id = slot.id;
            // Freeze the old writer while the bridge still holds the old account.
            stop_persistence(&mut slot).await;
            if let Err(e) = state.bridge.set_session(jar.clone()).await {
                slot.id = previous_id;
                let events = state.bridge.subscribe();
                if let Ok(Some((id, previous))) = state.store.load_with_id()
                    && Some(id) == previous_id
                {
                    start_persistence(&state.bridge, &state.store, &mut slot, id, previous, events);
                }
                if let Some((history, _)) = state.history.lock().unwrap().as_ref() {
                    history.suspend_index(false);
                }
                state.extension_ready.send_replace(previous_extension_ready);
                return Err(SignInError::Rejected(e.kind()));
            }
            use std::hash::BuildHasher;
            let id = std::collections::hash_map::RandomState::new().hash_one(());
            state.cache.set_owner(&format!("unsaved:{id}"));
            slot.applied = true;
            slot.id = Some(id);
            // Queue rotations that arrive while the accepted snapshot is being saved.
            let events = state.bridge.subscribe();
            let jar = state.bridge.current_session().unwrap_or(jar);
            let saved = match state.store.save(&jar) {
                Ok(id) => {
                    state.cache.set_owner(&format!("session:{id}"));
                    start_persistence(&state.bridge, &state.store, &mut slot, id, jar, events);
                    Ok(())
                }
                Err(e) => Err(SignInError::Save(e.kind())),
            };
            apply_history_scope(&state, slot.id).await;
            state.history_ready.send_replace(slot.id);
            state.extension_ready.send_replace(slot.id);
            resolve_history(state.clone(), &mut slot);
            saved
        })
        .await
        .expect("sign-in task failed")
    }

    pub async fn sign_out(&self) -> Result<(), SignOutError> {
        let state = self.state.clone();
        let mut slot = state.slot.clone().lock_owned().await;
        tokio::spawn(async move {
            invalidate_index(&state);
            stop_persistence(&mut slot).await;
            slot.applied = false;
            cancel_history(&mut slot);
            state.history_ready.send_replace(None);
            state.extension_ready.send_replace(None);
            apply_history_scope(&state, None).await;
            let cleared = state.store.clear();
            if !state.cache.set_owner("none") {
                tracing::warn!("signed out; page cache disabled after failed clear");
            }
            if let Err(e) = state.bridge.clear_session().await {
                // Signed-out stays the desired state; the supervisor resends it after a restart.
                tracing::warn!(kind = ?e.kind(), "bridge sign-out is still pending");
            }
            cleared.map_err(|e| SignOutError::FileNotDeleted(e.kind()))
        })
        .await
        .expect("sign-out task failed")
    }

    pub async fn finish(&self) {
        let mut slot = self.state.slot.lock().await;
        cancel_history(&mut slot);
        stop_persistence(&mut slot).await;
    }
}

type HistoryBinding = (
    Arc<crate::listening_history::ListeningHistory>,
    ControllerHandle,
);

fn invalidate_index(state: &SessionState) {
    if let Some((history, _)) = state.history.lock().unwrap().as_ref() {
        history.suspend_index(true);
    }
}

async fn apply_history_scope(state: &SessionState, session: Option<u64>) {
    let binding = state.history.lock().unwrap().clone();
    if let Some((history, controller)) = binding {
        controller.send(ytm_player::Command::SetHistoryScope(session));
        controller.sync().await;
        history.scope(session).await;
    }
}
fn cancel_history(slot: &mut Persistence) {
    if let Some(stop) = slot.history_stop.take() {
        let _ = stop.send(());
    }
}

fn identity_log(outcome: &str) {
    tracing::info!(target: "ytm_app::listening_history", outcome, "account identity resolution");
}

fn resolve_history(state: Arc<SessionState>, slot: &mut Persistence) {
    cancel_history(slot);
    if state.history.lock().unwrap().is_none() {
        return;
    }
    let id = slot.id.filter(|_| slot.applied);
    let (stop, stopped) = oneshot::channel();
    slot.history_stop = Some(stop);
    let ready = state.history_ready.subscribe();
    tokio::spawn(retry_identity(ready, id, stopped, move || {
        resolve_history_once(state.clone(), id)
    }));
}

#[derive(PartialEq, Eq)]
enum IdentityAttempt {
    Done,
    Retry,
    NotReady,
}

async fn retry_identity<F: Future<Output = IdentityAttempt>>(
    mut ready: tokio::sync::watch::Receiver<Option<u64>>,
    id: Option<u64>,
    stopped: oneshot::Receiver<()>,
    mut attempt: impl FnMut() -> F,
) {
    let retry = async {
        // Delays after each failed request, bounded to four total attempts per session/startup.
        let mut delays = [30, 120, 600].into_iter();
        loop {
            match attempt().await {
                IdentityAttempt::Done => return,
                IdentityAttempt::NotReady => {
                    if ready.wait_for(|applied| *applied == id).await.is_err() {
                        return;
                    }
                }
                IdentityAttempt::Retry => {
                    let Some(delay) = delays.next() else { return };
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                }
            }
        }
    };
    tokio::select! {
        biased;
        _ = stopped => identity_log("session_changed"),
        _ = retry => {}
    }
}

async fn resolve_history_once(state: Arc<SessionState>, id: Option<u64>) -> IdentityAttempt {
    let Some(id) = id else {
        identity_log("not_signed_in");
        return IdentityAttempt::Done;
    };
    {
        let slot = state.slot.lock().await;
        if !slot.applied || slot.id != Some(id) {
            identity_log("session_changed");
            return IdentityAttempt::Done;
        }
    }
    let binding = state.history.lock().unwrap().clone();
    let Some((history, _)) = binding else {
        return IdentityAttempt::Done;
    };
    let status = history.status().borrow().clone();
    if status.session != Some(id) {
        identity_log("session_changed");
        return IdentityAttempt::Done;
    }
    if status
        .account
        .as_deref()
        .is_some_and(|a| !a.starts_with("pending:"))
    {
        identity_log("cached");
        return IdentityAttempt::Done;
    }
    if state.bridge.current_session().is_none() {
        identity_log("session_not_ready");
        return IdentityAttempt::NotReady;
    }
    let result = state.bridge.account_id().await;
    // Serialize acceptance with account switching, but never hold the slot during network I/O.
    let slot = state.slot.lock().await;
    if !slot.applied || slot.id != Some(id) {
        identity_log("session_changed");
        return IdentityAttempt::Done;
    }
    match result.id {
        Ok(raw) => {
            history
                .resolve(id, crate::listening_history::account_key(&raw))
                .await;
            if history
                .status()
                .borrow()
                .account
                .as_deref()
                .is_some_and(|a| !a.starts_with("pending:"))
            {
                identity_log("resolved");
                IdentityAttempt::Done
            } else {
                identity_log("request_failed");
                IdentityAttempt::Retry
            }
        }
        Err(reason) => {
            identity_log(&reason.outcome());
            if reason == ytm_core::bridge::IdentityFailure::RequestFailed {
                IdentityAttempt::Retry
            } else {
                IdentityAttempt::Done
            }
        }
    }
}

fn start_persistence(
    bridge: &BridgeHandle,
    store: &Arc<SessionStore>,
    slot: &mut Persistence,
    id: u64,
    jar: CookieJar,
    events: broadcast::Receiver<BridgeEvent>,
) {
    let (stop, stopped) = oneshot::channel();
    let current = bridge.clone();
    let writer = store.clone();
    slot.id = Some(id);
    slot.stop = Some(stop);
    slot.task = Some(tokio::spawn(crate::cli::persist_session(
        events,
        stopped,
        jar,
        move || current.current_session(),
        move |jar| writer.save_if_current(id, jar).map(|_| ()),
    )));
}

async fn stop_persistence(slot: &mut Persistence) {
    if let Some(stop) = slot.stop.take() {
        let _ = stop.send(());
    }
    if let Some(task) = slot.task.as_mut()
        && task.await.is_err()
    {
        tracing::warn!("session persistence task failed");
    }
    slot.task = None;
    slot.id = None;
}

pub struct AppServices {
    pub bridge: BridgeHandle,
    pub browse: Arc<Browse<BridgeHandle>>,
    pub player: Arc<Player>,
    pub controller: ControllerHandle,
    pub session: SessionManager,
    pub integrations: Arc<ytm_integrations::Integrations>,
    pub extensions: Arc<crate::extensions::Extensions>,
    pub listening_history: Arc<crate::listening_history::ListeningHistory>,
    fallback: YtDlp,
    library_index: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl AppServices {
    fn start_integrations(
        events: broadcast::Receiver<ytm_player::PlaybackEvent>,
        report_audio: ytm_integrations::ReportAudio,
        paths: &AppPaths,
        db: Arc<Db>,
        settings: &Settings,
        open_url: ytm_integrations::OpenUrl,
    ) -> ytm_integrations::Integrations {
        let mut deps = ytm_integrations::IntegrationDeps {
            events,
            config: settings.integrations.to_config(),
            // apply_audio sets this once services start.
            volume: settings.volume,
            report_audio,
            db,
            lastfm_session_file: paths.lastfm_session_file(),
            artwork: Arc::new(|url, size| crate::images::sized_url(url, size, size)),
            open_url,
        };
        match Db::open_existing(&paths.database_file()) {
            Ok(db) => {
                deps.db = Arc::new(db);
                ytm_integrations::Integrations::start(deps)
            }
            Err(_) => {
                tracing::warn!("Last.fm database connection failed");
                ytm_integrations::Integrations::start_without_lastfm(deps)
            }
        }
    }

    /// Starts the bridge, player and controller. Never fails because nobody is signed in.
    pub async fn start(
        paths: &AppPaths,
        resources: Resources,
        db: Arc<Db>,
        settings: &Settings,
        open_url: ytm_integrations::OpenUrl,
    ) -> anyhow::Result<Self> {
        Self::start_with_export_directory(paths, resources, db, settings, open_url, None).await
    }
    pub async fn start_with_export_directory(
        paths: &AppPaths,
        resources: Resources,
        db: Arc<Db>,
        settings: &Settings,
        open_url: ytm_integrations::OpenUrl,
        export_directory: Option<crate::export_directory::ExportDirectory>,
    ) -> anyhow::Result<Self> {
        let bridge = BridgeHandle::start(BridgeConfig::new(
            resources.node.clone(),
            resources.bridge_script.clone(),
        ));
        let store = SessionStore::new(paths.session_file());
        let owner = store
            .load_with_id()
            .ok()
            .flatten()
            .map_or_else(|| "none".into(), |(id, _)| format!("session:{id}"));
        let cache = PageCache::new(db.clone(), &owner);
        let session = SessionManager::start(bridge.clone(), store, cache.clone());
        let current = bridge.clone();
        let mut fallback = YtDlp::new(
            resources.ytdlp.clone(),
            resources.node.clone(),
            Arc::new(move || current.current_session()),
        );
        fallback.temp_root = crate::profile::cookie_temp_root(paths)?;
        let resolver = Arc::new(StreamResolver::new(
            BridgeSource::new(bridge.clone()),
            Some(fallback.clone()),
        ));
        let player = Arc::new(Player::start(PlayerConfig {
            libmpv: resources.libmpv.clone(),
            audio_output: None,
            normalization: settings.normalization,
        })?);
        let listening_history =
            crate::listening_history::ListeningHistory::start_with_export_directory(
                paths.history_file(),
                export_directory,
            );
        let controller = spawn_controller(Deps {
            play_log: listening_history.clone(),
            engine: player.clone(),
            streams: resolver,
            radio: Arc::new(bridge.clone()),
            history: Arc::new(bridge.clone()),
            store: Arc::new(DbQueueStore::new(db.clone())),
            seed: ytm_core::now_unix() as u64 ^ u64::from(std::process::id()),
            shuffle_mode: settings.shuffle_mode,
            autoplay: true,
        });
        session
            .attach_history(listening_history.clone(), controller.clone())
            .await;
        controller.send(ytm_player::Command::SetListeningHistory(
            settings.listening_history,
        ));
        // Subscribe synchronously before AppModel::run can send Restore.
        let report_audio = {
            let controller = controller.clone();
            Arc::new(move || {
                controller.send(ytm_player::Command::ReportAudio);
            })
        };
        let integrations = Self::start_integrations(
            controller.subscribe(),
            report_audio,
            paths,
            db,
            settings,
            open_url,
        );
        let extensions = crate::extensions::Extensions::start(
            paths.config_dir.join("extensions"),
            resources.node.clone(),
            settings.extensions.clone(),
            controller.clone(),
            bridge.clone(),
            session.state.extension_ready.subscribe(),
        );
        let library_index = crate::library_index::start(
            listening_history.clone(),
            bridge.clone(),
            settings.listening_history,
        );
        let services = Self {
            browse: Arc::new(Browse::new(bridge.clone(), cache)),
            bridge,
            player,
            controller,
            session,
            integrations: Arc::new(integrations),
            extensions,
            fallback,
            listening_history,
            library_index: Mutex::new(Some(library_index)),
        };
        services.apply_audio(settings);
        Ok(services)
    }

    pub fn apply_audio(&self, settings: &Settings) {
        if let Err(e) = self.player.set_volume(settings.volume) {
            tracing::warn!(error = %e, "could not set volume");
        }
        self.player.set_normalization(settings.normalization);
        self.player.set_audio_studio(settings.audio_studio.clone());
        let device = settings.audio_device.as_deref().unwrap_or("auto");
        if let Err(e) = self.player.set_audio_device(device) {
            tracing::warn!(error = %e, "saved audio device unavailable; using the default");
            let _ = self.player.set_audio_device("auto");
        }
    }

    /// Saves the queue, stops persistence, and waits for any yt-dlp cleanup.
    pub async fn finish(&self) {
        self.extensions.finish().await;
        self.listening_history.stop_index();
        if let Some(mut task) = self.library_index.lock().await.take()
            && tokio::time::timeout(Duration::from_secs(2), &mut task)
                .await
                .is_err()
        {
            task.abort();
        }
        self.controller.shutdown().await;
        self.listening_history.finish().await;
        self.integrations.finish().await;
        self.session.finish().await;
        if let Err(e) = self.fallback.wait_idle(Duration::from_secs(35)).await {
            tracing::warn!("{e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;
    use ytm_core::bridge::{BridgeConfig, BridgeHandle};
    use ytm_core::db::Db;
    use ytm_core::page_cache::PageCache;
    use ytm_core::session::{Cookie, CookieJar, SessionStore};

    #[tokio::test]
    async fn integration_start_subscribes_before_restore_like_event() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(dir.path());
        let db = Arc::new(Db::open(&paths.database_file()).unwrap());
        let (events, _) = broadcast::channel(16);
        let integrations = AppServices::start_integrations(
            events.subscribe(),
            Arc::new(|| {}),
            &paths,
            db,
            &Settings::default(),
            Arc::new(|_| {}),
        );
        // No yield between startup and the event, just as the model sends Restore immediately.
        events
            .send(ytm_player::PlaybackEvent::State(
                ytm_player::PlaybackStatus::Paused,
            ))
            .unwrap();
        let mut snapshots = integrations.snapshots();
        tokio::time::timeout(Duration::from_secs(1), async {
            while snapshots.borrow_and_update().status != ytm_integrations::hub::Status::Paused {
                snapshots.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        integrations.finish().await;
    }

    #[tokio::test]
    async fn integration_database_failure_is_visible_and_leaves_playback_database_usable() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(dir.path());
        let db = Arc::new(Db::open(&paths.database_file()).unwrap());
        db.save_queue("{}", 1).unwrap();
        // A different missing path forces integration startup failure without damaging playback.
        let missing = AppPaths::under(&dir.path().join("missing"));
        let (_events, receiver) = broadcast::channel(16);
        let integrations = AppServices::start_integrations(
            receiver,
            Arc::new(|| {}),
            &missing,
            db.clone(),
            &Settings::default(),
            Arc::new(|_| {}),
        );
        let status = integrations.status();
        assert_eq!(
            status.borrow().lastfm.state,
            ytm_integrations::LastfmState::SignedOut
        );
        assert_eq!(
            status.borrow().lastfm.problem,
            Some(ytm_integrations::LastfmProblem::Offline)
        );
        assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
        integrations.finish().await;
    }

    fn fake_bridge() -> BridgeHandle {
        BridgeHandle::start(BridgeConfig::new(
            PathBuf::from("node"),
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../core/tests/fixtures/fake-bridge-replacement.mjs"),
        ))
    }

    async fn ready_fake_bridge() -> BridgeHandle {
        let bridge = fake_bridge();
        let mut status = bridge.status();
        tokio::time::timeout(
            Duration::from_secs(60),
            status.wait_for(|s| matches!(s, ytm_core::bridge::BridgeStatus::Ready)),
        )
        .await
        .expect("fake bridge did not become ready within 60 seconds")
        .expect("fake bridge supervisor closed before readiness");
        bridge
    }

    fn jar(n: usize) -> CookieJar {
        CookieJar::new(
            (0..n)
                .map(|i| Cookie {
                    name: if i == 0 {
                        "SAPISID".into()
                    } else {
                        format!("C{i}")
                    },
                    value: "fake-sapisid".into(),
                    domain: "youtube.com".into(),
                    include_subdomains: true,
                    path: "/".into(),
                    expires: None,
                    secure: true,
                    http_only: false,
                })
                .collect(),
        )
    }

    struct Fixture {
        db: Arc<Db>,
        _dir: tempfile::TempDir,
        store_path: PathBuf,
        cache: PageCache,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("session.bin");
        let db = Arc::new(Db::open_in_memory().unwrap());
        let cache = PageCache::new(db.clone(), "none");
        Fixture {
            db,
            _dir: dir,
            store_path,
            cache,
        }
    }

    #[tokio::test]
    async fn saved_owner_reopens_offline_pages_and_sign_out_changes_owner() {
        let f = fixture();
        let store = SessionStore::new(f.store_path.clone());
        let id = store.save(&jar(2)).unwrap();
        let owner = format!("session:{id}");
        let cache = PageCache::new(f.db.clone(), &owner);
        cache.put("home", &vec![2u8]);
        let s = SessionManager::start(ready_fake_bridge().await, store, cache.clone());
        assert_eq!(cache.get::<Vec<u8>>("home").unwrap().value, [2]);
        s.sign_out().await.unwrap();
        let reopened = PageCache::new(f.db, "none");
        assert!(reopened.get::<Vec<u8>>("home").is_none());
        s.finish().await;
    }

    #[tokio::test]
    async fn sign_in_applies_saves_and_clears_cache() {
        let f = fixture();
        f.cache.put("home", &vec![1]);
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        assert!(!s.signed_in().await);
        assert!(!s.ensure_session().await.unwrap());
        s.sign_in(jar(2)).await.unwrap();
        assert!(s.signed_in().await);
        assert_eq!(bridge.current_session(), Some(jar(2)));
        assert_eq!(
            SessionStore::new(f.store_path.clone()).load().unwrap(),
            Some(jar(2))
        );
        assert!(f.cache.get::<Vec<u8>>("home").is_none());
        s.finish().await;
    }

    #[tokio::test]
    async fn failed_sign_in_keeps_previous_session_and_store() {
        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        let (id, _) = SessionStore::new(f.store_path.clone())
            .load_with_id()
            .unwrap()
            .unwrap();
        f.cache.put("home", &vec![1]);
        // The fake bridge rejects any 6-cookie session.
        assert!(matches!(
            s.sign_in(jar(6)).await,
            Err(SignInError::Rejected(_))
        ));
        assert_eq!(bridge.current_session(), Some(jar(2)));
        assert_eq!(
            SessionStore::new(f.store_path.clone())
                .load_with_id()
                .unwrap(),
            Some((id, jar(2)))
        );
        assert!(
            f.cache.get::<Vec<u8>>("home").is_some(),
            "a failed sign-in must not wipe the cache"
        );
        let rotated = rotated_jar(2, "fake-resumed-rotation");
        bridge
            .call::<serde_json::Value>(
                "rotate",
                serde_json::json!({ "cookies": rotated.cookies() }),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if SessionStore::new(f.store_path.clone())
                    .load_with_id()
                    .unwrap()
                    == Some((id, rotated.clone()))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("previous account's writer must resume");
        s.finish().await;
    }

    #[tokio::test]
    async fn cancelled_sign_in_keeps_account_identity_and_rotation_writer() {
        use std::future::{Future, poll_fn};
        use std::task::Poll;

        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let store = Arc::new(SessionStore::new(f.store_path.clone()));
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        let (id, original) = store.load_with_id().unwrap().unwrap();

        // Gate the real persistence helper before it handles shutdown's final snapshot.
        let (release, gate) = oneshot::channel();
        {
            let mut slot = s.state.slot.lock().await;
            stop_persistence(&mut slot).await;
            let (stop, stopped) = oneshot::channel();
            let events = bridge.subscribe();
            let current = bridge.clone();
            let writer = store.clone();
            slot.id = Some(id);
            slot.stop = Some(stop);
            slot.task = Some(tokio::spawn(async move {
                gate.await.unwrap();
                crate::cli::persist_session(
                    events,
                    stopped,
                    jar(2),
                    move || current.current_session(),
                    move |jar| writer.save_if_current(id, jar).map(|_| ()),
                )
                .await;
            }));
        }
        let mut cancelled = Box::pin(s.sign_in(jar(6)));
        assert!(poll_fn(|cx| Poll::Ready(cancelled.as_mut().poll(cx).is_pending())).await);
        tokio::task::yield_now().await;
        assert!(
            s.state.slot.try_lock().is_err(),
            "replacement must hold the slot"
        );
        drop(cancelled);
        let mut rejected = Box::pin(s.sign_in(jar(6)));
        assert!(poll_fn(|cx| Poll::Ready(rejected.as_mut().poll(cx).is_pending())).await);
        release.send(()).unwrap();
        tokio::task::yield_now().await;
        let during_replacement = store.load_with_id().unwrap();
        assert!(matches!(rejected.await, Err(SignInError::Rejected(_))));
        assert_eq!(bridge.current_session(), Some(original.clone()));
        assert_eq!(during_replacement, Some((id, original.clone())));
        assert_eq!(store.load_with_id().unwrap(), Some((id, original)));

        let rotated = rotated_jar(2, "fake-after-cancel");
        bridge
            .call::<serde_json::Value>(
                "rotate",
                serde_json::json!({ "cookies": rotated.cookies() }),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while store.load_with_id().unwrap() != Some((id, rotated.clone())) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("A's rotations must still be saved after cancellation and rejection");
        s.finish().await;
    }

    #[tokio::test]
    async fn cancelled_sign_out_still_clears_live_and_saved_session() {
        use std::future::{Future, poll_fn};
        use std::task::Poll;

        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        f.cache.put("home", &vec![1_u8]);
        let mut cancelled = Box::pin(s.sign_out());
        assert!(poll_fn(|cx| Poll::Ready(cancelled.as_mut().poll(cx).is_pending())).await);
        drop(cancelled);
        assert!(!s.signed_in().await);
        assert_eq!(bridge.current_session(), None);
        assert_eq!(SessionStore::new(f.store_path).load().unwrap(), None);
        assert!(f.cache.get::<Vec<u8>>("home").is_none());
        s.finish().await;
    }

    #[tokio::test]
    async fn cancelled_ensure_session_still_applies_saved_account() {
        use std::future::{Future, poll_fn};
        use std::task::Poll;

        let f = fixture();
        SessionStore::new(f.store_path.clone())
            .save(&jar(7))
            .unwrap();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(bridge.clone(), SessionStore::new(f.store_path), f.cache);
        let mut cancelled = Box::pin(s.ensure_session());
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                assert!(poll_fn(|cx| Poll::Ready(cancelled.as_mut().poll(cx).is_pending())).await);
                if bridge.current_session() == Some(jar(7)) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        drop(cancelled);
        assert!(s.signed_in().await);
        assert_eq!(bridge.current_session(), Some(jar(7)));
        let remote: Vec<Cookie> = bridge
            .call(
                "session.current",
                serde_json::json!({}),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(CookieJar::new(remote), jar(7));
        s.finish().await;
    }

    #[tokio::test]
    async fn cancelled_writer_shutdown_retains_join_handle() {
        use std::future::{Future, poll_fn};
        use std::task::Poll;

        let (release, gate) = oneshot::channel();
        let mut slot = Persistence {
            id: Some(1),
            task: Some(tokio::spawn(async move { gate.await.unwrap() })),
            ..Default::default()
        };
        let mut cancelled = Box::pin(stop_persistence(&mut slot));
        assert!(poll_fn(|cx| Poll::Ready(cancelled.as_mut().poll(cx).is_pending())).await);
        drop(cancelled);
        assert!(
            slot.task.is_some(),
            "shutdown must retain an unfinished writer"
        );
        assert_eq!(slot.id, Some(1));
        release.send(()).unwrap();
        stop_persistence(&mut slot).await;
        assert!(slot.task.is_none());
        assert_eq!(slot.id, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rotation_during_blocked_save_is_persisted_before_finish() {
        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        f.cache.put("home", &vec![1_u8]);
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(f.store_path.with_extension("bin.lock"))
            .unwrap();
        lock.lock().unwrap();
        let current = bridge.clone();
        let cache = f.cache.clone();
        let runtime = tokio::runtime::Handle::current();
        let rotated = rotated_jar(3, "fake-during-save");
        let expected = rotated.clone();
        let rotator = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while cache.get::<Vec<u8>>("home").is_some() {
                assert!(std::time::Instant::now() < deadline, "save must be reached");
                std::thread::sleep(Duration::from_millis(10));
            }
            // The store lock holds the save after the accepted snapshot is sampled.
            std::thread::sleep(Duration::from_millis(100));
            runtime.block_on(async {
                current
                    .call::<serde_json::Value>(
                        "rotate",
                        serde_json::json!({ "cookies": rotated.cookies() }),
                        Duration::from_secs(5),
                    )
                    .await
                    .unwrap();
            });
            assert_eq!(current.current_session(), Some(rotated));
            drop(lock);
        });
        s.sign_in(jar(3)).await.unwrap();
        rotator.join().unwrap();
        let store = SessionStore::new(f.store_path.clone());
        let persisted = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                // Reads must not obstruct the writer's atomic replacement on Windows.
                let lock = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(f.store_path.with_extension("bin.lock"))
                    .unwrap();
                lock.lock().unwrap();
                let saved = store.load().unwrap();
                drop(lock);
                if saved == Some(expected.clone()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        s.finish().await;
        assert!(
            persisted.is_ok(),
            "rotation during save was lost until finish"
        );
    }

    #[tokio::test]
    async fn anonymous_cookies_are_rejected_before_the_bridge() {
        let f = fixture();
        let bridge = fake_bridge();
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        let anonymous = CookieJar::new(vec![]);
        assert!(matches!(
            s.sign_in(anonymous).await,
            Err(SignInError::NotSignedIn)
        ));
        assert_eq!(bridge.current_session(), None);
        assert!(!f.store_path.exists());
        s.finish().await;
    }

    #[tokio::test]
    async fn sign_out_clears_store_bridge_and_cache() {
        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        f.cache.put("home", &vec![1]);
        s.sign_out().await.unwrap();
        assert!(!s.signed_in().await);
        assert_eq!(bridge.current_session(), None);
        assert_eq!(
            SessionStore::new(f.store_path.clone()).load().unwrap(),
            None
        );
        assert!(f.cache.get::<Vec<u8>>("home").is_none());
        s.finish().await;
        assert_eq!(
            SessionStore::new(f.store_path.clone()).load().unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn startup_with_a_saved_session_applies_it_on_ensure() {
        let f = fixture();
        SessionStore::new(f.store_path.clone())
            .save(&jar(2))
            .unwrap();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        assert!(s.signed_in().await);
        assert_eq!(bridge.current_session(), None);
        assert!(s.ensure_session().await.unwrap());
        assert_eq!(bridge.current_session(), Some(jar(2)));
        assert!(
            s.ensure_session().await.unwrap(),
            "already applied: no second set"
        );
        s.finish().await;
    }

    fn rotated_jar(n: usize, value: &str) -> CookieJar {
        CookieJar::new(
            jar(n)
                .cookies()
                .iter()
                .cloned()
                .map(|mut cookie| {
                    cookie.value = value.into();
                    cookie
                })
                .collect(),
        )
    }

    fn lock_file(path: &std::path::Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_in_saves_the_accepted_rotated_jar() {
        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        let store = SessionStore::new(f.store_path.clone());
        let (old_id, old_jar) = store.load_with_id().unwrap().unwrap();
        let watching = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let running = watching.clone();
        let path = f.store_path.clone();
        let (started, ready) = std::sync::mpsc::channel();
        let observer = std::thread::spawn(move || {
            let lock_path = path.with_extension("bin.lock");
            let store = SessionStore::new(path);
            let mut samples = vec![store.load_with_id().unwrap().unwrap()];
            started.send(()).unwrap();
            while running.load(std::sync::atomic::Ordering::Relaxed) {
                // Coordinate with the writer so observation doesn't block Windows file replacement.
                let lock = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lock_path)
                    .unwrap();
                lock.lock().unwrap();
                if let Ok(Some(saved)) = store.load_with_id()
                    && samples.last() != Some(&saved)
                {
                    samples.push(saved);
                }
                drop(lock);
                std::thread::yield_now();
            }
            samples
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let result = s.sign_in(jar(3)).await;
        watching.store(false, std::sync::atomic::Ordering::Relaxed);
        let samples = observer.join().unwrap();
        result.unwrap();
        let (new_id, saved) = store.load_with_id().unwrap().unwrap();
        let rotated = rotated_jar(3, "fake-new-rotation");
        assert_ne!(new_id, old_id);
        assert_eq!(saved, rotated);
        assert_eq!(bridge.current_session(), Some(rotated.clone()));
        for (id, cookies) in samples {
            assert!(
                id == old_id && cookies == old_jar || id == new_id && cookies == rotated,
                "a saved snapshot must pair its account with the right id"
            );
        }
        s.finish().await;
        assert_eq!(store.load_with_id().unwrap(), Some((new_id, rotated)));
    }

    #[tokio::test]
    async fn save_failure_keeps_the_new_account_active() {
        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        let store = SessionStore::new(f.store_path.clone());
        let previous = store.load_with_id().unwrap();
        f.cache.put("home", &vec![1]);
        let lock = lock_file(&f.store_path);
        assert!(matches!(s.sign_in(jar(3)).await, Err(SignInError::Save(_))));
        assert!(s.signed_in().await);
        assert_eq!(
            bridge.current_session(),
            Some(rotated_jar(3, "fake-new-rotation"))
        );
        assert!(f.cache.get::<Vec<u8>>("home").is_none());
        f.cache.put("home", &vec![3u8]);
        drop(lock);
        s.finish().await;
        assert_eq!(
            store.load_with_id().unwrap(),
            previous,
            "B must never be saved under A's id"
        );
        let (old_id, _) = previous.unwrap();
        let reopened = PageCache::new(f.db.clone(), &format!("session:{old_id}"));
        assert!(
            reopened.get::<Vec<u8>>("home").is_none(),
            "unsaved B pages must not be read as saved A"
        );
    }

    #[tokio::test]
    async fn sign_out_with_a_locked_file_still_signs_out_live() {
        let f = fixture();
        let bridge = ready_fake_bridge().await;
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        s.sign_in(jar(2)).await.unwrap();
        f.cache.put("home", &vec![1]);
        let lock = lock_file(&f.store_path);
        assert!(matches!(
            s.sign_out().await,
            Err(SignOutError::FileNotDeleted(_))
        ));
        assert!(!s.signed_in().await);
        assert_eq!(bridge.current_session(), None);
        assert!(f.cache.get::<Vec<u8>>("home").is_none());
        drop(lock);
        assert!(
            !s.ensure_session().await.unwrap(),
            "a failed deletion must not reapply the saved session"
        );
        s.finish().await;
    }

    #[tokio::test]
    async fn ensure_session_does_not_apply_a_replaced_store() {
        let f = fixture();
        let store = SessionStore::new(f.store_path.clone());
        store.save(&jar(2)).unwrap();
        let bridge = fake_bridge();
        let s = SessionManager::start(
            bridge.clone(),
            SessionStore::new(f.store_path.clone()),
            f.cache.clone(),
        );
        store.save(&jar(3)).unwrap();
        assert!(!s.ensure_session().await.unwrap());
        assert_eq!(bridge.current_session(), None);
        s.finish().await;
        assert_eq!(store.load().unwrap(), Some(jar(3)));
    }
}

#[cfg(test)]
mod history_tests;
