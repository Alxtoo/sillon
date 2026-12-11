pub mod api;
pub mod session;

use crate::{
    IntegrationConfig, IntegrationStatus, LastfmConfig, LastfmProblem, LastfmRequest, LastfmState,
    LastfmStatus, OpenUrl, scrobble::ScrobbleEvent,
};
use api::Outcome;
use std::{
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};
use tokio::{
    sync::{mpsc, watch},
    time::{Duration, Instant},
};
use ytm_core::db::{Db, QueuedScrobble};

pub trait Transport: Send + Sync + 'static {
    fn post(&self, body: String) -> impl Future<Output = Option<(u16, String)>> + Send;
}

pub trait UnixClock: Send + Sync + 'static {
    fn unix(&self) -> i64;
}

pub struct SystemClock;
impl UnixClock for SystemClock {
    fn unix(&self) -> i64 {
        ytm_core::now_unix()
    }
}

pub struct ServiceDeps<T: Transport, C: UnixClock = SystemClock> {
    pub transport: T,
    pub db: Arc<Db>,
    pub session: session::SessionFile,
    pub open_url: OpenUrl,
    pub config: watch::Receiver<IntegrationConfig>,
    pub scrobbles: mpsc::UnboundedReceiver<ScrobbleEvent>,
    pub requests: mpsc::UnboundedReceiver<LastfmRequest>,
    pub status: watch::Sender<IntegrationStatus>,
    pub timing: Timing,
    pub clock: C,
}

pub struct Timing {
    pub poll: Duration,
    pub auth_timeout: Duration,
    pub backoff: Vec<Duration>,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(3),
            auth_timeout: Duration::from_secs(300),
            backoff: [30, 60, 120, 240, 480, 960, 1800]
                .map(Duration::from_secs)
                .to_vec(),
        }
    }
}

pub struct HttpTransport {
    client: reqwest::Client,
}

impl HttpTransport {
    pub fn new() -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!("ytm-revamped/", env!("CARGO_PKG_VERSION")))
                .build()?,
        })
    }

    async fn post_to(&self, url: &str, body: String) -> Option<(u16, String)> {
        let response = self
            .client
            .post(url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(body)
            .send()
            .await
            .ok()?;
        let status = response.status().as_u16();
        // Never interpret an error payload in a redirect as an authoritative API result.
        if (300..400).contains(&status) {
            return None;
        }
        Some((status, response.text().await.ok()?))
    }
}

impl Transport for HttpTransport {
    async fn post(&self, body: String) -> Option<(u16, String)> {
        self.post_to(api::API_ROOT, body).await
    }
}

enum Operation {
    Token,
    Session(api::Token),
    NowPlaying(Arc<crate::hub::TrackMeta>),
    Scrobble(Vec<QueuedScrobble>),
}

impl Operation {
    fn method(&self) -> &'static str {
        match self {
            Self::Token => "auth.getToken",
            Self::Session(_) => "auth.getSession",
            Self::NowPlaying(_) => "track.updateNowPlaying",
            Self::Scrobble(_) => "track.scrobble",
        }
    }
}

fn log_outcome(method: &str, outcome: &Outcome) {
    let outcome = match outcome {
        Outcome::Ok(_) => "Ok",
        Outcome::Retry => "Retry",
        Outcome::SessionInvalid => "SessionInvalid",
        Outcome::BadCredentials => "BadCredentials",
        Outcome::BadParameters => "BadParameters",
        Outcome::TokenNotAuthorized => "TokenNotAuthorized",
        Outcome::TokenExpired => "TokenExpired",
    };
    tracing::debug!(method, outcome, "Last.fm request completed");
}

struct Auth {
    generation: u64,
    token: Option<api::Token>,
    deadline: Instant,
    next: Instant,
}

struct PendingSave {
    generation: u64,
    session: session::LastfmSession,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    promotion: Option<Arc<AtomicU8>>,
}

const PROMOTION_WAITING: u8 = 0;
const PROMOTION_RUNNING: u8 = 1;
const PROMOTION_DONE: u8 = 2;
const PROMOTION_CANCELLED: u8 = 3;

impl Drop for PendingSave {
    fn drop(&mut self) {
        if let Some(promotion) = &self.promotion {
            let _ = promotion.try_update(Ordering::SeqCst, Ordering::SeqCst, |state| {
                (state != PROMOTION_DONE).then_some(PROMOTION_CANCELLED)
            });
        }
    }
}

struct State {
    db: Arc<Db>,
    file: Arc<session::SessionFile>,
    config: LastfmConfig,
    session: Option<session::LastfmSession>,
    status: LastfmStatus,
    statuses: watch::Sender<IntegrationStatus>,
    count: Option<PendingCount>,
    recount: bool,
    auth: Option<Auth>,
    completed_auth: Option<u64>,
    saving: Option<PendingSave>,
    disconnected: bool,
    generation: u64,
    flush: Option<Instant>,
    backoff: usize,
    suspended: bool,
    singles: VecDeque<QueuedScrobble>,
    now_playing: Option<Arc<crate::hub::TrackMeta>>,
    timing: Timing,
}

struct PendingCount {
    owner: String,
    task: tokio::task::JoinHandle<Result<u32, ytm_core::db::DbError>>,
}

impl State {
    fn connected(&self) -> bool {
        self.config.enabled
            && self.config.credentials.is_some()
            && self.session.is_some()
            && self.auth.is_none()
    }

    fn publish(&mut self) {
        self.status.state = if !self.config.enabled {
            LastfmState::Off
        } else if self.config.credentials.is_none() {
            LastfmState::NotConfigured
        } else if self.auth.is_some() {
            LastfmState::Authorizing
        } else if self.session.is_some() {
            LastfmState::Connected
        } else {
            LastfmState::SignedOut
        };
        let user = self.session.as_ref().map(|s| s.name.clone());
        if self.status.user != user || user.is_none() {
            self.status.pending = 0;
        }
        self.status.user = user;
        self.statuses
            .send_modify(|s| s.lastfm = self.status.clone());
        // Coalesce refreshes while a count is running; never delay state publication.
        if self.count.is_some() {
            self.recount = true;
        } else {
            self.start_count();
        }
    }

    fn start_count(&mut self) {
        self.recount = false;
        if let Some(owner) = self.status.user.clone() {
            let db = self.db.clone();
            let counted_owner = owner.clone();
            self.count = Some(PendingCount {
                owner,
                task: tokio::task::spawn_blocking(move || db.scrobble_count(&counted_owner)),
            });
        }
    }

    fn counted(
        &mut self,
        result: Result<Result<u32, ytm_core::db::DbError>, tokio::task::JoinError>,
    ) {
        let count = self.count.take().unwrap();
        match result {
            Ok(Ok(pending)) if !self.recount && self.status.user.as_ref() == Some(&count.owner) => {
                self.status.pending = pending;
                self.statuses
                    .send_modify(|s| s.lastfm = self.status.clone());
            }
            Ok(Ok(_)) => {}
            _ => tracing::error!("Last.fm queue count failed"),
        }
        if self.recount {
            self.start_count();
        }
    }

    fn invalidate(&mut self) {
        if let Some(save) = &mut self.saving
            && let Some(promotion) = &save.promotion
            && promotion.swap(PROMOTION_CANCELLED, Ordering::SeqCst) == PROMOTION_DONE
        {
            // Submit ordinary disconnect cleanup before cancellation can abort this task.
            let file = self.file.clone();
            save.task = tokio::task::spawn_blocking(move || file.clear());
        }
        self.generation = self.generation.wrapping_add(1);
        self.auth = None;
        self.completed_auth = None;
        self.now_playing = None;
        self.singles.clear();
    }

    async fn clear_session(&mut self) {
        self.session = None;
        self.disconnected = true;
        // Reconcile after the submitted save finishes, never race it with deletion.
        if self.saving.is_some() {
            return;
        }
        let file = self.file.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || file.clear()).await,
            Ok(Ok(()))
        ) {
            tracing::error!("Last.fm session clear failed");
            self.status.problem = Some(LastfmProblem::DisconnectFailed);
        }
    }

    async fn configure(&mut self, config: LastfmConfig) {
        let credentials_changed = self.config.credentials != config.credentials;
        let enabling = config.enabled && !self.config.enabled;
        self.invalidate();
        self.config = config;
        if credentials_changed {
            self.suspended = false;
            self.backoff = 0;
            self.flush = None;
            if self.status.problem != Some(LastfmProblem::DisconnectFailed) {
                self.status.problem = None;
            }
        }
        if enabling && !self.disconnected && self.saving.is_none() {
            let (session, problem) = load_session(self.file.clone()).await;
            self.session = session;
            if problem.is_some() {
                self.status.problem = problem;
            }
            self.disconnected = problem == Some(LastfmProblem::DisconnectFailed);
        }
        if self.session.as_ref().is_some_and(|s| {
            self.config
                .credentials
                .as_ref()
                .is_none_or(|c| s.api_key != c.api_key)
        }) {
            self.status.problem = Some(LastfmProblem::SessionExpired);
            self.clear_session().await;
        }
        if self.connected() && !self.suspended && self.flush.is_none() {
            self.flush = Some(Instant::now());
        }
        self.publish();
    }

    fn retry(&mut self) {
        let delay = self
            .timing
            .backoff
            .get(self.backoff)
            .or_else(|| self.timing.backoff.last())
            .copied()
            .unwrap_or(Duration::from_secs(30));
        self.backoff = self.backoff.saturating_add(1);
        self.flush = Some(Instant::now() + delay);
        self.status.problem = Some(LastfmProblem::Offline);
    }

    async fn request(&mut self, request: LastfmRequest) {
        let request = if matches!(request, LastfmRequest::Cancel)
            && self.session.is_some()
            && self.completed_auth == Some(self.generation)
        {
            LastfmRequest::Disconnect
        } else {
            request
        };
        self.completed_auth = None;
        match request {
            LastfmRequest::Connect
                if self.config.enabled
                    && self.config.credentials.is_some()
                    && self.session.is_none()
                    && !self.suspended =>
            {
                self.invalidate();
                self.auth = Some(Auth {
                    generation: self.generation,
                    token: None,
                    deadline: Instant::now() + self.timing.auth_timeout,
                    next: Instant::now(),
                });
                self.status.problem = None;
            }
            LastfmRequest::Cancel if self.auth.is_some() => {
                self.invalidate();
                self.status.problem = None;
            }
            LastfmRequest::Disconnect => {
                self.invalidate();
                self.status.problem = self.suspended.then_some(LastfmProblem::CheckCredentials);
                self.clear_session().await;
                self.flush = None;
            }
            _ => {}
        }
        self.publish();
    }

    async fn enqueue(&mut self, event: ScrobbleEvent) {
        if !self.connected() {
            return;
        }
        match event {
            ScrobbleEvent::NowPlaying(track) => self.now_playing = Some(track),
            ScrobbleEvent::Scrobble {
                track,
                started_at,
                duration_s,
            } => {
                let row = QueuedScrobble {
                    id: 0,
                    owner: self.session.as_ref().unwrap().name.clone(),
                    video_id: track.video_id.clone(),
                    artist: track.primary_artist.clone().unwrap_or_default(),
                    track: track.title.clone(),
                    album: track.album.clone(),
                    duration_s: duration_s
                        .filter(|d| d.is_finite() && *d > 0.0 && *d < i64::MAX as f64)
                        .map(|d| d as i64),
                    timestamp: started_at,
                };
                let db = self.db.clone();
                match tokio::task::spawn_blocking(move || db.scrobble_enqueue(&row)).await {
                    Ok(Ok(result)) => {
                        if result.evicted > 0 {
                            tracing::info!(evicted = result.evicted, "Last.fm queue capped");
                        }
                        if !self.suspended && self.flush.is_none() {
                            self.flush = Some(Instant::now());
                        }
                    }
                    _ => tracing::error!(plays_lost = 1, "Last.fm enqueue failed"),
                }
            }
        }
    }

    fn wake(&self, pending: bool) -> Option<Instant> {
        if let Some(auth) = &self.auth {
            return Some(if pending {
                auth.deadline
            } else {
                auth.next.min(auth.deadline)
            });
        }
        if !pending && self.connected() && !self.suspended {
            if self.now_playing.is_some() {
                return Some(Instant::now());
            }
            return self.flush;
        }
        None
    }

    async fn next(&mut self, unix: i64) -> Option<Operation> {
        if let Some(auth) = &self.auth {
            return Some(match &auth.token {
                Some(token) => Operation::Session(token.clone()),
                None => Operation::Token,
            });
        }
        if !self.connected() || self.suspended {
            return None;
        }
        if let Some(track) = self.now_playing.take() {
            return Some(Operation::NowPlaying(track));
        }
        self.flush = None;
        let db = self.db.clone();
        let owner = self.session.as_ref().unwrap().name.clone();
        let cutoff = unix.saturating_sub(api::MAX_AGE_S);
        let limit = if self.singles.is_empty() {
            api::MAX_BATCH
        } else {
            // Reconcile the split against the bounded queue after expiry or cap eviction.
            5000
        };
        let result = tokio::task::spawn_blocking(move || {
            let expired = db.scrobble_drop_older_than(cutoff)?;
            if expired > 0 {
                tracing::info!(expired, "Last.fm queue expired");
            }
            db.scrobble_batch(&owner, limit)
        })
        .await;
        self.publish();
        match result {
            Ok(Ok(mut rows)) if !rows.is_empty() => {
                self.singles.retain(|s| rows.iter().any(|r| r.id == s.id));
                if let Some(single) = self.singles.front() {
                    rows.retain(|r| r.id == single.id);
                } else {
                    rows.truncate(api::MAX_BATCH);
                }
                Some(Operation::Scrobble(rows))
            }
            Ok(Ok(_)) => {
                self.singles.clear();
                None
            }
            _ => {
                tracing::error!("Last.fm queue read failed");
                self.retry();
                None
            }
        }
    }

    fn form(&self, operation: &Operation) -> Option<api::SignedForm> {
        if !self.config.enabled || self.suspended {
            return None;
        }
        let creds = self.config.credentials.as_ref()?;
        let (params, key) = match operation {
            Operation::Token | Operation::Session(_) => {
                let auth = self.auth.as_ref()?;
                if auth.generation != self.generation || Instant::now() >= auth.deadline {
                    return None;
                }
                let params = match operation {
                    Operation::Session(token) => vec![("token".into(), token.as_str().into())],
                    _ => Vec::new(),
                };
                (params, None)
            }
            Operation::NowPlaying(track) => {
                if !self.connected() {
                    return None;
                }
                let session = self.session.as_ref()?;
                if session.api_key != creds.api_key {
                    return None;
                }
                (api::now_playing_params(track), Some(session.key.as_str()))
            }
            Operation::Scrobble(rows) => {
                if !self.connected() {
                    return None;
                }
                let session = self.session.as_ref()?;
                if session.api_key != creds.api_key || rows.iter().any(|r| r.owner != session.name)
                {
                    return None;
                }
                (api::scrobble_params(rows), Some(session.key.as_str()))
            }
        };
        Some(api::signed_form(operation.method(), params, creds, key))
    }

    async fn result(&mut self, operation: Operation, mut outcome: Outcome, open_url: &OpenUrl) {
        if let Operation::Scrobble(rows) = &operation
            && let Outcome::Ok(body) = &outcome
            && api::parse_scrobble_ack(body.as_str(), rows.len()).is_none()
        {
            outcome = Outcome::Retry;
        }
        log_outcome(operation.method(), &outcome);
        if matches!(operation, Operation::NowPlaying(_)) && outcome != Outcome::SessionInvalid {
            return;
        }
        match (&operation, outcome) {
            (_, Outcome::SessionInvalid) => {
                self.invalidate();
                self.status.problem = Some(LastfmProblem::SessionExpired);
                self.clear_session().await;
            }
            (_, Outcome::BadCredentials) => {
                self.invalidate();
                self.suspended = true;
                self.status.problem = Some(LastfmProblem::CheckCredentials);
            }
            (Operation::Token, Outcome::Ok(body)) => {
                if let Some(token) = api::parse_token(body.as_str()) {
                    if let Some(auth) = &mut self.auth {
                        (open_url)(&api::auth_url(
                            &self.config.credentials.as_ref().unwrap().api_key,
                            token.as_str(),
                        ));
                        auth.token = Some(token);
                        auth.next = Instant::now() + self.timing.poll;
                    }
                } else {
                    self.poll_later();
                }
            }
            (Operation::Session(_), Outcome::Ok(body)) => {
                if let Some(session) = api::parse_session(
                    body.as_str(),
                    &self.config.credentials.as_ref().unwrap().api_key,
                ) {
                    let file = self.file.clone();
                    let saved = session.clone();
                    self.saving = Some(PendingSave {
                        generation: self.generation,
                        session,
                        task: tokio::task::spawn_blocking(move || file.write_pending(&saved)),
                        promotion: None,
                    });
                } else {
                    self.poll_later();
                }
            }
            (
                Operation::Token | Operation::Session(_),
                Outcome::Retry | Outcome::TokenNotAuthorized,
            ) => self.poll_later(),
            (Operation::Token | Operation::Session(_), _) => {
                self.invalidate();
                self.status.problem = Some(LastfmProblem::AuthFailed);
            }
            (Operation::Scrobble(rows), Outcome::BadParameters) if rows.len() > 1 => {
                self.singles = rows.clone().into();
                self.flush = Some(Instant::now());
            }
            (Operation::Scrobble(rows), outcome @ (Outcome::Ok(_) | Outcome::BadParameters)) => {
                match &outcome {
                    Outcome::Ok(body) => {
                        if let Some(ack) = api::parse_scrobble_ack(body.as_str(), rows.len()) {
                            tracing::info!(
                                accepted = ack.accepted,
                                ignored = ack.ignored,
                                "Last.fm batch acknowledged"
                            );
                        }
                    }
                    _ => tracing::warn!(discarded = 1, "Last.fm rejected invalid play"),
                }
                let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
                let db = self.db.clone();
                if matches!(
                    tokio::task::spawn_blocking(move || db.scrobble_delete(&ids)).await,
                    Ok(Ok(()))
                ) {
                    self.singles.retain(|s| !rows.iter().any(|r| r.id == s.id));
                    self.backoff = 0;
                    self.status.problem = None;
                    self.flush = Some(Instant::now());
                } else {
                    tracing::error!("Last.fm acknowledged queue delete failed");
                    self.retry();
                }
            }
            (Operation::Scrobble(_), _) => self.retry(),
            (Operation::NowPlaying(_), _) => {}
        }
        self.publish();
    }

    async fn saved(
        &mut self,
        result: Result<std::io::Result<()>, tokio::task::JoinError>,
        config: &watch::Receiver<IntegrationConfig>,
    ) {
        let mut saved = self.saving.take().unwrap();
        let current = saved.generation == self.generation
            && self.auth.as_ref().is_some_and(|auth| {
                auth.generation == saved.generation && Instant::now() < auth.deadline
            })
            && self.config.enabled
            && config.borrow().lastfm == self.config
            && self
                .config
                .credentials
                .as_ref()
                .is_some_and(|c| c.api_key == saved.session.api_key);
        let file = self.file.clone();
        if current && matches!(result, Ok(Ok(()))) && saved.promotion.is_none() {
            let promotion = Arc::new(AtomicU8::new(PROMOTION_WAITING));
            let config = config.clone();
            let expected = self.config.clone();
            saved.promotion = Some(promotion.clone());
            saved.task = tokio::task::spawn_blocking(move || {
                if config.borrow().lastfm != expected
                    || promotion
                        .compare_exchange(
                            PROMOTION_WAITING,
                            PROMOTION_RUNNING,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        )
                        .is_err()
                {
                    file.discard_pending();
                    return Ok(());
                }
                let result = file.promote();
                // The blocking job owns cleanup if cancellation or abort overlaps the rename.
                if promotion
                    .compare_exchange(
                        PROMOTION_RUNNING,
                        PROMOTION_DONE,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_err()
                {
                    file.clear()?;
                }
                result
            });
            self.saving = Some(saved);
            self.publish();
            return;
        }
        if current
            && matches!(result, Ok(Ok(())))
            && saved
                .promotion
                .as_ref()
                .is_some_and(|p| p.load(Ordering::SeqCst) == PROMOTION_DONE)
        {
            self.session = Some(saved.session.clone());
            self.disconnected = false;
            self.auth = None;
            self.completed_auth = Some(saved.generation);
            self.status.problem = None;
            self.backoff = 0;
            self.flush = Some(Instant::now());
        } else {
            if current {
                tracing::error!("Last.fm session save failed");
                self.invalidate();
                self.status.problem = Some(LastfmProblem::AuthFailed);
            }
            self.clear_session().await;
        }
        self.publish();
    }

    fn poll_later(&mut self) {
        if let Some(auth) = &mut self.auth {
            auth.next = Instant::now() + self.timing.poll;
        }
    }
}

// On cancellation, count buffered and currently-awaited writes without logging their contents.
struct Drain {
    receiver: mpsc::UnboundedReceiver<ScrobbleEvent>,
    writing: usize,
    recording: bool,
}

impl Drop for Drain {
    fn drop(&mut self) {
        let mut lost = self.writing;
        while let Ok(event) = self.receiver.try_recv() {
            if self.recording && matches!(event, ScrobbleEvent::Scrobble { .. }) {
                lost += 1;
            }
        }
        if lost > 0 {
            tracing::error!(
                plays_lost = lost,
                "Last.fm drain interrupted; durability unconfirmed"
            );
        }
    }
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

type Pending = Pin<Box<dyn Future<Output = (u64, Operation, Outcome)> + Send>>;

async fn load_session(
    file: Arc<session::SessionFile>,
) -> (Option<session::LastfmSession>, Option<LastfmProblem>) {
    match tokio::task::spawn_blocking(move || {
        let loaded = file.load();
        if file.disconnect_pending().unwrap_or(true) {
            return (None, Some(LastfmProblem::DisconnectFailed));
        }
        match loaded {
            Ok(session) => (session, None),
            Err(_) => {
                tracing::error!("Last.fm session load failed");
                (None, Some(LastfmProblem::AuthFailed))
            }
        }
    })
    .await
    {
        Ok(result) => result,
        _ => {
            tracing::error!("Last.fm session load failed");
            (None, Some(LastfmProblem::AuthFailed))
        }
    }
}

pub async fn run<T: Transport, C: UnixClock>(deps: ServiceDeps<T, C>) {
    let ServiceDeps {
        transport,
        db,
        session,
        open_url,
        mut config,
        scrobbles,
        mut requests,
        status,
        timing,
        clock,
    } = deps;
    let file = Arc::new(session);
    let mut drain = Drain {
        receiver: scrobbles,
        writing: 0,
        recording: false,
    };
    let (session, problem) = load_session(file.clone()).await;
    let initial = config.borrow_and_update().lastfm.clone();
    let mut state = State {
        db,
        file,
        session,
        config: initial.clone(),
        status: LastfmStatus {
            problem,
            ..Default::default()
        },
        statuses: status,
        count: None,
        recount: false,
        auth: None,
        completed_auth: None,
        saving: None,
        disconnected: problem == Some(LastfmProblem::DisconnectFailed),
        generation: 0,
        flush: None,
        backoff: 0,
        suspended: false,
        singles: VecDeque::new(),
        now_playing: None,
        timing,
    };
    state.configure(initial).await;
    let transport = Arc::new(transport);
    let mut pending: Option<Pending> = None;
    let mut config_open = true;
    let mut requests_open = true;
    loop {
        drain.recording = state.connected();
        let wake = state.wake(pending.is_some() || state.saving.is_some());
        tokio::select! {
            biased;
            changed = config.changed(), if config_open => {
                config_open = changed.is_ok();
                let next = config.borrow_and_update().lastfm.clone();
                if next != state.config {
                    pending = None;
                    state.configure(next).await;
                }
            }
            request = requests.recv(), if requests_open => {
                if let Some(request) = request {
                    let generation = state.generation;
                    state.request(request).await;
                    if generation != state.generation { pending = None; }
                } else { requests_open = false; }
            }
            event = drain.receiver.recv() => {
                let Some(event) = event else { break; };
                drain.writing = usize::from(state.connected() && matches!(event, ScrobbleEvent::Scrobble { .. }));
                state.enqueue(event).await;
                drain.writing = 0;
                state.publish();
            }
            result = async { (&mut state.count.as_mut().unwrap().task).await }, if state.count.is_some() => {
                state.counted(result);
            }
            _ = wait_until(wake) => {
                if state.auth.as_ref().is_some_and(|a| Instant::now() >= a.deadline) {
                    pending = None; state.invalidate();
                    state.status.problem = Some(LastfmProblem::AuthTimedOut);
                    state.publish();
                } else if pending.is_none() && state.saving.is_none()
                    && let Some(operation) = state.next(clock.unix()).await {
                        if config.borrow().lastfm != state.config { continue; }
                        if let Some(form) = state.form(&operation) {
                            let transport = transport.clone();
                            let generation = state.generation;
                            pending = Some(Box::pin(async move {
                                let response = transport.post(form.encode()).await;
                                let outcome = match response {
                                    Some((status, body)) if !(300..400).contains(&status) => api::classify(Some(status), Some(&body)),
                                    _ => Outcome::Retry,
                                };
                                (generation, operation, outcome)
                            }));
                        }
                }
            }
            result = async { (&mut state.saving.as_mut().unwrap().task).await }, if state.saving.is_some() => {
                state.saved(result, &config).await;
            }
            result = async { pending.as_mut().unwrap().await }, if pending.is_some() => {
                pending = None;
                let (generation, operation, outcome) = result;
                if generation == state.generation && config.borrow().lastfm == state.config {
                    state.result(operation, outcome, &open_url).await;
                }
            }
        }
    }
    // Receiver closure is the hub's finish signal; every preceding play is durable now.
    drop(pending);
    while let Some(save) = &mut state.saving {
        let result = (&mut save.task).await;
        state.saved(result, &config).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LastfmConfig, LastfmCredentials, LastfmProblem, LastfmState, LastfmStatus};
    use std::sync::Mutex;
    use tokio::sync::oneshot;

    struct Call {
        fields: Vec<(String, String)>,
        reply: oneshot::Sender<Option<(u16, String)>>,
    }

    impl Call {
        fn field(&self, key: &str) -> Option<&str> {
            self.fields
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        }
        fn ok(self, body: &str) {
            let _ = self.reply.send(Some((200, body.into())));
        }
        fn error(self, code: u32) {
            self.ok(&format!(r#"{{"error":{code}}}"#));
        }
        fn ack(self, n: usize) {
            let row = serde_json::json!({"ignoredMessage":{"code":"0","#text":""}});
            let rows = if n == 1 {
                row
            } else {
                serde_json::Value::Array(vec![row; n])
            };
            self.ok(&serde_json::json!({"scrobbles":{"@attr":{"accepted":n,"ignored":0},"scrobble":rows}}).to_string());
        }
    }

    struct Fake(mpsc::UnboundedSender<Call>);
    impl Transport for Fake {
        async fn post(&self, body: String) -> Option<(u16, String)> {
            let fields = url::form_urlencoded::parse(body.as_bytes())
                .into_owned()
                .collect();
            let (reply, rx) = oneshot::channel();
            self.0.send(Call { fields, reply }).ok()?;
            rx.await.ok().flatten()
        }
    }

    struct Clock;
    impl UnixClock for Clock {
        fn unix(&self) -> i64 {
            2_000_000
        }
    }

    fn config() -> IntegrationConfig {
        IntegrationConfig {
            lastfm: LastfmConfig {
                enabled: true,
                credentials: Some(LastfmCredentials {
                    api_key: "fake-api-key".into(),
                    api_secret: "fake-api-secret".into(),
                }),
            },
            ..Default::default()
        }
    }

    fn session(user: &str) -> session::LastfmSession {
        session::LastfmSession {
            name: user.into(),
            key: "fake-session-key".into(),
            api_key: "fake-api-key".into(),
        }
    }

    fn row(owner: &str, timestamp: i64) -> QueuedScrobble {
        QueuedScrobble {
            id: 0,
            owner: owner.into(),
            video_id: format!("fake-{timestamp}"),
            artist: format!("Fake artist {timestamp}"),
            track: "Fake song & é".into(),
            album: Some("Fake album".into()),
            duration_s: Some(200),
            timestamp,
        }
    }

    fn event(timestamp: i64) -> ScrobbleEvent {
        ScrobbleEvent::Scrobble {
            track: Arc::new(crate::hub::TrackMeta {
                video_id: format!("fake-{timestamp}"),
                title: "Fake song & é".into(),
                artist: "Fake artist".into(),
                primary_artist: Some(format!("Fake artist {timestamp}")),
                album: Some("Fake album".into()),
                duration_s: Some(200.0),
                thumbnail: None,
            }),
            started_at: timestamp,
            duration_s: Some(200.0),
        }
    }

    // Keep paused time under test control while real spawn_blocking work completes.
    async fn until(mut ready: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(
                std::time::Instant::now() < deadline,
                "service did not reach expected state"
            );
            tokio::task::yield_now().await;
        }
    }

    struct Harness {
        dir: tempfile::TempDir,
        db: Arc<Db>,
        config: watch::Sender<IntegrationConfig>,
        events: mpsc::UnboundedSender<ScrobbleEvent>,
        requests: mpsc::UnboundedSender<LastfmRequest>,
        status: watch::Receiver<IntegrationStatus>,
        calls: mpsc::UnboundedReceiver<Call>,
        opened: Arc<Mutex<Vec<String>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Harness {
        fn new(user: Option<&str>, rows: &[QueuedScrobble], cfg: IntegrationConfig) -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self::in_dir(dir, user, rows, cfg)
        }
        fn in_dir(
            dir: tempfile::TempDir,
            user: Option<&str>,
            rows: &[QueuedScrobble],
            cfg: IntegrationConfig,
        ) -> Self {
            let db = Arc::new(Db::open(&dir.path().join("fake.db")).unwrap());
            for row in rows {
                db.scrobble_enqueue(row).unwrap();
            }
            let file = session::SessionFile::new(dir.path().join("fake.bin"));
            if let Some(user) = user {
                file.save(&session(user)).unwrap();
            }
            let (config, rx) = watch::channel(cfg);
            let (events, scrobbles) = mpsc::unbounded_channel();
            let (requests, request_rx) = mpsc::unbounded_channel();
            let (status_tx, status) = watch::channel(IntegrationStatus::default());
            let (tx, calls) = mpsc::unbounded_channel();
            let opened = Arc::new(Mutex::new(Vec::new()));
            let urls = opened.clone();
            let task = tokio::spawn(run(ServiceDeps {
                transport: Fake(tx),
                db: db.clone(),
                session: file,
                open_url: Arc::new(move |url| urls.lock().unwrap().push(url.into())),
                config: rx,
                scrobbles,
                requests: request_rx,
                status: status_tx,
                clock: Clock,
                timing: Timing {
                    poll: Duration::from_secs(3),
                    auth_timeout: Duration::from_secs(300),
                    backoff: vec![Duration::from_secs(30), Duration::from_secs(60)],
                },
            }));
            Self {
                dir,
                db,
                config,
                events,
                requests,
                status,
                calls,
                opened,
                task,
            }
        }
        async fn call(&mut self) -> Call {
            until(|| !self.calls.is_empty() || self.task.is_finished()).await;
            self.calls.try_recv().expect("missing POST")
        }
        async fn status(&self, f: impl Fn(&LastfmStatus) -> bool) {
            until(|| f(&self.status.borrow().lastfm)).await;
        }
        async fn stop(self) {
            drop(self.events);
            until(|| self.task.is_finished()).await;
            self.task.await.unwrap();
        }
        async fn restart(self) -> Self {
            drop(self.events);
            until(|| self.task.is_finished()).await;
            self.task.await.unwrap();
            Self::in_dir(self.dir, None, &[], config())
        }
        async fn connect(&mut self, user: &str) {
            self.requests.send(LastfmRequest::Connect).unwrap();
            let call = self.call().await;
            assert_eq!(call.field("method"), Some("auth.getToken"));
            call.ok(r#"{"token":"fake-token"}"#);
            until(|| !self.opened.lock().unwrap().is_empty()).await;
            tokio::time::advance(Duration::from_secs(3)).await;
            let call = self.call().await;
            assert_eq!(call.field("method"), Some("auth.getSession"));
            call.ok(&format!(
                r#"{{"session":{{"name":"{user}","key":"fake-session-key"}}}}"#
            ));
            self.status(|s| s.state == LastfmState::Connected && s.user.as_deref() == Some(user))
                .await;
            assert!(self.dir.path().join("fake.bin").exists());
            assert!(!self.dir.path().join("fake.bin.pending").exists());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn offline_enqueue_preserves_backoff_then_flushes_ordered_decoded_fields() {
        let mut h = Harness::new(Some("fake-a"), &[], config());
        h.status(|s| s.state == LastfmState::Connected).await;
        h.events.send(event(1_999_990)).unwrap();
        h.call().await.reply.send(None).unwrap();
        h.status(|s| s.problem == Some(LastfmProblem::Offline))
            .await;
        h.events.send(event(1_999_980)).unwrap();
        h.events.send(event(1_999_995)).unwrap();
        h.status(|s| s.pending == 3).await;
        tokio::time::advance(Duration::from_secs(29)).await;
        assert!(h.calls.is_empty());
        tokio::time::advance(Duration::from_secs(1)).await;
        let call = h.call().await;
        assert_eq!(call.field("artist[0]"), Some("Fake artist 1999980"));
        assert_eq!(call.field("timestamp[1]"), Some("1999990"));
        assert_eq!(call.field("timestamp[2]"), Some("1999995"));
        assert_eq!(call.field("track[0]"), Some("Fake song & é"));
        assert_eq!(
            &call.fields[..5],
            &[
                ("artist[0]".into(), "Fake artist 1999980".into()),
                ("track[0]".into(), "Fake song & é".into()),
                ("timestamp[0]".into(), "1999980".into()),
                ("album[0]".into(), "Fake album".into()),
                ("duration[0]".into(), "200".into()),
            ]
        );
        call.ack(3);
        h.status(|s| s.pending == 0 && s.problem.is_none()).await;
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn restart_expiry_and_malformed_ack_keep_unacknowledged_rows() {
        let mut h = Harness::new(
            Some("fake-a"),
            &[
                row("fake-a", 790_399),
                row("fake-a", 790_400),
                row("fake-a", 1_999_999),
            ],
            config(),
        );
        let call = h.call().await;
        assert_eq!(call.field("timestamp[0]"), Some("790400"));
        assert_eq!(call.field("timestamp[1]"), Some("1999999"));
        call.ok(r#"{"scrobbles":{"@attr":{"accepted":2,"ignored":0}}}"#);
        h.status(|s| s.problem == Some(LastfmProblem::Offline) && s.pending == 2)
            .await;
        tokio::time::advance(Duration::from_secs(30)).await;
        h.call().await.ack(2);
        h.status(|s| s.pending == 0).await;
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn bad_batch_retries_each_row_and_discards_only_invalid_single() {
        let mut h = Harness::new(
            Some("fake-a"),
            &[
                row("fake-a", 1_999_997),
                row("fake-a", 1_999_998),
                row("fake-a", 1_999_999),
            ],
            config(),
        );
        let call = h.call().await;
        h.status(|s| s.pending == 3).await;
        call.error(6);
        for (timestamp, bad) in [("1999997", false), ("1999998", true), ("1999999", false)] {
            let call = h.call().await;
            assert_eq!(call.field("timestamp[0]"), Some(timestamp));
            assert!(call.field("timestamp[1]").is_none());
            if bad {
                call.error(6);
            } else {
                call.ack(1);
            }
        }
        h.status(|s| s.pending == 0).await;
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn split_batch_finishes_original_rows_before_new_arrivals() {
        let mut h = Harness::new(
            Some("fake-a"),
            &[row("fake-a", 1_999_998), row("fake-a", 1_999_999)],
            config(),
        );
        h.call().await.error(6);
        let first = h.call().await;
        h.events.send(event(1_999_997)).unwrap();
        h.status(|s| s.pending == 3).await;
        first.ack(1);
        let second = h.call().await;
        assert_eq!(second.field("timestamp[0]"), Some("1999999"));
        second.ack(1);
        let new = h.call().await;
        assert_eq!(new.field("timestamp[0]"), Some("1999997"));
        new.ack(1);
        h.status(|s| s.pending == 0).await;
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn invalid_session_clears_file_and_keeps_queue() {
        let mut h = Harness::new(Some("fake-a"), &[row("fake-a", 1_999_999)], config());
        h.call().await.error(9);
        h.status(|s| {
            s.state == LastfmState::SignedOut && s.problem == Some(LastfmProblem::SessionExpired)
        })
        .await;
        assert_eq!(h.db.scrobble_count("fake-a").unwrap(), 1);
        assert!(!h.dir.path().join("fake.bin").exists());
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn credentials_suspension_survives_enqueue_and_enable_until_credentials_change() {
        let mut h = Harness::new(Some("fake-a"), &[row("fake-a", 1_999_999)], config());
        h.call().await.error(13);
        h.status(|s| s.problem == Some(LastfmProblem::CheckCredentials))
            .await;
        h.events.send(event(1_999_998)).unwrap();
        h.status(|s| s.pending == 2).await;
        h.config.send_modify(|c| c.lastfm.enabled = false);
        h.status(|s| s.state == LastfmState::Off).await;
        h.config.send_modify(|c| c.lastfm.enabled = true);
        h.status(|s| {
            s.state == LastfmState::Connected && s.problem == Some(LastfmProblem::CheckCredentials)
        })
        .await;
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert!(h.calls.is_empty());
        h.config.send_modify(|c| {
            c.lastfm.credentials.as_mut().unwrap().api_secret = "fake-corrected-secret".into()
        });
        h.call().await.ack(2);
        h.status(|s| s.pending == 0 && s.problem.is_none()).await;
        assert!(h.dir.path().join("fake.bin").exists());
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn auth_polls_and_persists_then_flushes_current_owner() {
        let mut h = Harness::new(None, &[row("fake-a", 1_999_999)], config());
        h.requests.send(LastfmRequest::Connect).unwrap();
        h.call().await.ok(r#"{"token":"fake-token"}"#);
        until(|| !h.opened.lock().unwrap().is_empty()).await;
        assert!(h.opened.lock().unwrap()[0].starts_with(api::AUTH_PAGE));
        for _ in 0..2 {
            tokio::time::advance(Duration::from_secs(3)).await;
            h.call().await.error(14);
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
        }
        tokio::time::advance(Duration::from_secs(3)).await;
        h.call()
            .await
            .ok(r#"{"session":{"name":"fake-a","key":"fake-session-key"}}"#);
        let call = h.call().await;
        h.status(|s| s.pending == 1).await;
        call.ack(1);
        h.status(|s| s.state == LastfmState::Connected && s.pending == 0)
            .await;
        assert_eq!(
            session::SessionFile::new(h.dir.path().join("fake.bin"))
                .load()
                .unwrap(),
            Some(session("fake-a"))
        );
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn gated_auth_cannot_survive_cancel_disable_disconnect_or_key_change() {
        for action in 0..4 {
            let mut h = Harness::new(None, &[], config());
            h.requests.send(LastfmRequest::Connect).unwrap();
            h.call().await.ok(r#"{"token":"fake-token"}"#);
            until(|| !h.opened.lock().unwrap().is_empty()).await;
            tokio::time::advance(Duration::from_secs(3)).await;
            let call = h.call().await;
            match action {
                0 => h.requests.send(LastfmRequest::Cancel).unwrap(),
                1 => h.config.send_modify(|c| c.lastfm.enabled = false),
                2 => h.requests.send(LastfmRequest::Disconnect).unwrap(),
                _ => h.config.send_modify(|c| {
                    c.lastfm.credentials.as_mut().unwrap().api_key = "fake-other-key".into()
                }),
            }
            h.status(|s| s.state != LastfmState::Authorizing && s.state != LastfmState::Connected)
                .await;
            call.ok(r#"{"session":{"name":"fake-late-user","key":"fake-late-session"}}"#);
            assert!(!h.dir.path().join("fake.bin").exists());
            assert!(h.calls.is_empty());
            h.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn auth_timeout_even_with_pending_http() {
        let mut h = Harness::new(None, &[], config());
        h.requests.send(LastfmRequest::Connect).unwrap();
        let _gated = h.call().await;
        tokio::time::advance(Duration::from_secs(300)).await;
        h.status(|s| {
            s.state == LastfmState::SignedOut && s.problem == Some(LastfmProblem::AuthTimedOut)
        })
        .await;
        h.stop().await;
    }

    #[test]
    fn pending_save_remains_cancellable() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            for disable in [false, true] {
                let mut h = Harness::new(None, &[], config());
                h.status(|s| s.state == LastfmState::SignedOut).await;
                h.requests.send(LastfmRequest::Connect).unwrap();
                h.call().await.ok(r#"{"token":"fake-token"}"#);
                until(|| !h.opened.lock().unwrap().is_empty()).await;
                let call = h.call().await;
                let (release, gate) = std::sync::mpsc::channel();
                let (entered, ready) = oneshot::channel();
                let blocker = tokio::task::spawn_blocking(move || {
                    entered.send(()).unwrap();
                    gate.recv_timeout(Duration::from_secs(15)).unwrap();
                });
                ready.await.unwrap();
                call.ok(r#"{"session":{"name":"fake-a","key":"fake-session-key"}}"#);
                // The current-thread service runs until its save is queued behind the gate.
                for _ in 0..20 {
                    tokio::task::yield_now().await;
                }
                assert_eq!(h.status.borrow().lastfm.state, LastfmState::Authorizing);
                if disable {
                    h.config.send_modify(|c| c.lastfm.enabled = false);
                } else {
                    h.requests.send(LastfmRequest::Cancel).unwrap();
                }
                for _ in 0..20 {
                    tokio::task::yield_now().await;
                }
                let before_release = h.status.borrow().lastfm.state;
                release.send(()).unwrap();
                blocker.await.unwrap();
                let path = h.dir.path().join("fake.bin");
                let status = h.status.clone();
                drop(h.events);
                until(|| h.task.is_finished()).await;
                h.task.await.unwrap();
                let expected = if disable {
                    LastfmState::Off
                } else {
                    LastfmState::SignedOut
                };
                assert_eq!(
                    before_release, expected,
                    "request must run while save is gated"
                );
                assert_eq!(status.borrow().lastfm.state, expected);
                assert!(!path.exists());
            }
        });
    }

    fn blocking_gate() -> (
        std::sync::mpsc::Sender<()>,
        oneshot::Receiver<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let (release, gate) = std::sync::mpsc::channel();
        let (entered, ready) = oneshot::channel();
        let task = tokio::task::spawn_blocking(move || {
            entered.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(20)).unwrap();
        });
        (release, ready, task)
    }

    async fn promoted_with_count_gated() -> (
        Harness,
        std::sync::mpsc::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let mut h = Harness::new(None, &[row("fake-a", 1_999_990)], config());
        h.status(|s| s.state == LastfmState::SignedOut).await;
        h.requests.send(LastfmRequest::Connect).unwrap();
        h.call().await.ok(r#"{"token":"fake-token"}"#);
        until(|| !h.opened.lock().unwrap().is_empty()).await;
        tokio::time::advance(Duration::from_secs(3)).await;
        let call = h.call().await;
        let (release_write, ready_write, write_gate) = blocking_gate();
        ready_write.await.unwrap();
        h.status.borrow_and_update();
        call.ok(r#"{"session":{"name":"fake-a","key":"fake-session-key"}}"#);
        // This notification follows submission of the encrypted write.
        h.status.changed().await.unwrap();
        let (release_promote, ready_promote, promote_gate) = blocking_gate();
        h.status.borrow_and_update();
        release_write.send(()).unwrap();
        write_gate.await.unwrap();
        ready_promote.await.unwrap();
        // This notification follows submission of promotion behind the second gate.
        h.status.changed().await.unwrap();
        assert!(h.dir.path().join("fake.bin.pending").exists());
        assert!(!h.dir.path().join("fake.bin").exists());
        let (release_count, ready_count, count_gate) = blocking_gate();
        release_promote.send(()).unwrap();
        promote_gate.await.unwrap();
        ready_count.await.unwrap();
        assert!(h.dir.path().join("fake.bin").exists());
        // Let the ready promotion result reach publication while the sole worker is gated.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        (h, release_count, count_gate)
    }

    #[test]
    fn connected_publication_does_not_wait_for_count_then_count_refreshes() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let (mut h, release, gate) = promoted_with_count_gated().await;
                let before = h.status.borrow().lastfm.clone();
                release.send(()).unwrap();
                gate.await.unwrap();
                h.status(|s| s.pending == 1).await;
                // Leave the fake POST unanswered so the queued row remains pending.
                let _post = h.call().await;
                h.stop().await;
                assert_eq!(before.state, LastfmState::Connected);
                assert_eq!(before.user.as_deref(), Some("fake-a"));
                assert_eq!(before.pending, 0);
            });
    }

    #[test]
    fn cancel_after_promotion_with_count_blocked_disconnects_and_stays_signed_out() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let (h, release, gate) = promoted_with_count_gated().await;
                h.requests.send(LastfmRequest::Cancel).unwrap();
                release.send(()).unwrap();
                gate.await.unwrap();
                let status = h.status.clone();
                let path = h.dir.path().join("fake.bin");
                let h = h.restart().await;
                assert_eq!(status.borrow().lastfm.state, LastfmState::SignedOut);
                assert_eq!(status.borrow().lastfm.pending, 0);
                assert!(!path.exists());
                h.status(|s| s.state == LastfmState::SignedOut).await;
                assert!(h.calls.is_empty());
                h.stop().await;
            });
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_without_recent_auth_is_a_noop() {
        for user in [None, Some("fake-a")] {
            let mut h = Harness::new(user, &[], config());
            let expected = if user.is_some() {
                LastfmState::Connected
            } else {
                LastfmState::SignedOut
            };
            h.status(|s| s.state == expected).await;
            h.status.borrow_and_update();
            h.requests.send(LastfmRequest::Cancel).unwrap();
            let status = h.status.clone();
            let path = h.dir.path().join("fake.bin");
            let h = h.restart().await;
            assert_eq!(status.borrow().lastfm.state, expected);
            assert_eq!(path.exists(), user.is_some());
            h.status(|s| s.state == expected).await;
            h.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn newer_user_action_makes_late_cancel_a_noop() {
        for configure in [false, true] {
            let mut h = Harness::new(None, &[], config());
            h.connect("fake-a").await;
            h.status.borrow_and_update();
            if configure {
                h.config.send_modify(|c| {
                    c.lastfm.credentials.as_mut().unwrap().api_secret = "fake-corrected".into();
                });
            } else {
                h.requests.send(LastfmRequest::Connect).unwrap();
            }
            // The biased loop handles this newer action before the following Cancel.
            h.requests.send(LastfmRequest::Cancel).unwrap();
            let status = h.status.clone();
            let path = h.dir.path().join("fake.bin");
            let h = h.restart().await;
            assert_eq!(status.borrow().lastfm.state, LastfmState::Connected);
            assert!(path.exists());
            h.status(|s| s.state == LastfmState::Connected).await;
            h.stop().await;
        }
    }

    #[cfg(windows)]
    #[tokio::test(start_paused = true)]
    async fn locked_disconnect_does_not_reconnect() {
        use std::os::windows::fs::OpenOptionsExt;
        let h = Harness::new(Some("fake-a"), &[], config());
        h.status(|s| s.state == LastfmState::Connected).await;
        let path = h.dir.path().join("fake.bin");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        h.requests.send(LastfmRequest::Disconnect).unwrap();
        h.status(|s| s.state == LastfmState::SignedOut).await;
        assert!(
            h.status.borrow().lastfm.problem.is_some(),
            "failed deletion must be visible"
        );
        assert_eq!(
            h.status.borrow().lastfm.problem,
            Some(LastfmProblem::DisconnectFailed)
        );
        let h = h.restart().await;
        h.status(|s| {
            s.state == LastfmState::SignedOut && s.problem == Some(LastfmProblem::DisconnectFailed)
        })
        .await;
        assert!(path.with_extension("bin.disconnect").exists());
        h.config.send_modify(|c| c.lastfm.enabled = false);
        h.status(|s| s.state == LastfmState::Off).await;
        h.config.send_modify(|c| c.lastfm.enabled = true);
        h.status(|s| s.state == LastfmState::SignedOut).await;
        drop(lock);
        let h = h.restart().await;
        h.status(|s| s.state == LastfmState::SignedOut && s.problem.is_none())
            .await;
        assert!(!path.exists());
        assert!(!path.with_extension("bin.disconnect").exists());
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn owners_remain_isolated_across_a_disconnect_b_a() {
        let mut h = Harness::new(Some("fake-a"), &[row("fake-a", 1_999_997)], config());
        let _gated = h.call().await;
        h.requests.send(LastfmRequest::Disconnect).unwrap();
        h.status(|s| s.state == LastfmState::SignedOut).await;
        h.events.send(event(1_999_998)).unwrap();
        h.connect("fake-b").await;
        h.events.send(event(1_999_999)).unwrap();
        let call = h.call().await;
        assert_eq!(call.field("timestamp[0]"), Some("1999999"));
        assert!(call.field("timestamp[1]").is_none());
        h.status(|s| s.pending == 1).await;
        call.ack(1);
        h.status(|s| s.pending == 0).await;
        h.requests.send(LastfmRequest::Disconnect).unwrap();
        h.status(|s| s.state == LastfmState::SignedOut).await;
        h.opened.lock().unwrap().clear();
        h.connect("fake-a").await;
        let call = h.call().await;
        assert_eq!(call.field("timestamp[0]"), Some("1999997"));
        assert!(call.field("timestamp[1]").is_none());
        h.status(|s| s.pending == 1).await;
        call.ack(1);
        h.status(|s| s.pending == 0).await;
        assert_eq!(h.db.scrobble_count("fake-b").unwrap(), 0);
        h.stop().await;
    }

    #[cfg(windows)]
    #[tokio::test(start_paused = true)]
    async fn connect_after_failed_disconnect_replaces_account_and_removes_marker() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut h = Harness::new(Some("fake-a"), &[], config());
        h.status(|s| s.state == LastfmState::Connected).await;
        let path = h.dir.path().join("fake.bin");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        h.requests.send(LastfmRequest::Disconnect).unwrap();
        h.status(|s| s.problem == Some(LastfmProblem::DisconnectFailed))
            .await;
        assert!(path.with_extension("bin.disconnect").exists());
        h.events.send(event(1_999_999)).unwrap();
        drop(lock);
        h.connect("fake-b").await;
        assert!(!path.with_extension("bin.disconnect").exists());
        assert_eq!(
            session::SessionFile::new(path).load().unwrap(),
            Some(session("fake-b"))
        );
        assert_eq!(h.db.scrobble_count("fake-a").unwrap(), 0);
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn key_mismatch_on_load_or_change_clears_session() {
        for startup in [true, false] {
            let mut cfg = config();
            if startup {
                cfg.lastfm.credentials.as_mut().unwrap().api_key = "fake-other-key".into();
            }
            let h = Harness::new(Some("fake-a"), &[], cfg);
            if !startup {
                h.status(|s| s.state == LastfmState::Connected).await;
                h.config.send_modify(|c| {
                    c.lastfm.credentials.as_mut().unwrap().api_key = "fake-other-key".into()
                });
            }
            h.status(|s| {
                s.state == LastfmState::SignedOut
                    && s.problem == Some(LastfmProblem::SessionExpired)
            })
            .await;
            assert!(!h.dir.path().join("fake.bin").exists());
            h.stop().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn disabled_or_signed_out_never_records_plays() {
        for cfg in [IntegrationConfig::default(), config()] {
            let h = Harness::new(None, &[], cfg);
            h.events.send(event(1_999_999)).unwrap();
            let db = h.db.clone();
            h.stop().await;
            assert_eq!(db.scrobble_count("fake-a").unwrap(), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn close_drains_durable_queue_despite_pending_http() {
        let mut h = Harness::new(Some("fake-a"), &[row("fake-a", 1_999_998)], config());
        let _gated = h.call().await;
        h.events.send(event(1_999_999)).unwrap();
        let path = h.dir.path().join("fake.db");
        drop(h.events);
        let start = Instant::now();
        until(|| h.task.is_finished()).await;
        h.task.await.unwrap();
        assert!(start.elapsed() < Duration::from_secs(3));
        drop(h.db);
        let reopened = Db::open(&path).unwrap();
        assert_eq!(reopened.scrobble_count("fake-a").unwrap(), 2);
    }

    #[tokio::test]
    async fn http_redirect_never_forwards_the_signed_body() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = second.local_addr().unwrap();
        let url = format!("http://{}/", first.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = first.accept().await.unwrap();
            let mut buffer = vec![0; 4096];
            let n = stream.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..n]).to_ascii_lowercase();
            assert!(request.contains("content-type: application/x-www-form-urlencoded"));
            assert!(request.contains("user-agent: ytm-revamped/"));
            stream.write_all(format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        });
        let response = HttpTransport::new()
            .unwrap()
            .post_to(&url, "fake-body".into())
            .await;
        assert!(response.is_none());
        server.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), second.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn now_playing_sends_once_without_retry_but_invalidates_expired_session() {
        let mut h = Harness::new(Some("fake-a"), &[], config());
        h.status(|s| s.state == LastfmState::Connected).await;
        let ScrobbleEvent::Scrobble { track, .. } = event(1_999_999) else {
            unreachable!()
        };
        h.events
            .send(ScrobbleEvent::NowPlaying(track.clone()))
            .unwrap();
        let call = h.call().await;
        assert_eq!(call.field("method"), Some("track.updateNowPlaying"));
        assert_eq!(call.field("track"), Some("Fake song & é"));
        call.reply.send(None).unwrap();
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert!(h.calls.is_empty());
        assert_eq!(h.db.scrobble_count("fake-a").unwrap(), 0);
        h.events.send(ScrobbleEvent::NowPlaying(track)).unwrap();
        h.call().await.error(9);
        h.status(|s| {
            s.state == LastfmState::SignedOut && s.problem == Some(LastfmProblem::SessionExpired)
        })
        .await;
        h.stop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn malformed_auth_retries_and_expired_token_fails() {
        let mut h = Harness::new(None, &[], config());
        h.requests.send(LastfmRequest::Connect).unwrap();
        h.call().await.ok(r#"{"token":42}"#);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(3)).await;
        h.call().await.ok(r#"{"token":"fake-token"}"#);
        until(|| !h.opened.lock().unwrap().is_empty()).await;
        tokio::time::advance(Duration::from_secs(3)).await;
        h.call().await.ok(r#"{"session":{"name":"fake-a"}}"#);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(!h.dir.path().join("fake.bin").exists());
        tokio::time::advance(Duration::from_secs(3)).await;
        h.call().await.error(15);
        h.status(|s| {
            s.state == LastfmState::SignedOut && s.problem == Some(LastfmProblem::AuthFailed)
        })
        .await;
        h.stop().await;
    }

    #[test]
    fn interrupted_drain_logs_count_without_track_contents() {
        let (tx, receiver) = mpsc::unbounded_channel();
        tx.send(event(1_999_999)).unwrap();
        let logged = super::test_logs::capture(|| {
            drop(Drain {
                receiver,
                writing: 1,
                recording: true,
            })
        });
        assert!(logged.contains("plays_lost=2"));
        assert!(!logged.contains("Fake artist"));
    }

    #[test]
    fn service_logs_have_positive_method_control_without_credentials() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .unwrap();
        let logged = super::test_logs::capture(|| {
            runtime.block_on(async {
                let mut h = Harness::new(None, &[row("fake-a", 1_999_999)], config());
                h.connect("fake-a").await;
                let call = h.call().await;
                h.status(|s| s.pending == 1).await;
                call.ack(1);
                h.status(|s| s.pending == 0).await;
                h.stop().await;
            })
        });
        for method in ["auth.getToken", "auth.getSession", "track.scrobble"] {
            assert!(logged.contains(method));
        }
        for secret in [
            "fake-api-key",
            "fake-api-secret",
            "fake-token",
            "fake-session-key",
            "api_sig",
            api::AUTH_PAGE,
        ] {
            assert!(!logged.contains(secret));
        }
    }
}

#[cfg(test)]
mod test_logs {
    use std::sync::{Arc, Mutex, Once};
    use tracing::{
        Event, Metadata, Subscriber,
        field::{Field, Visit},
        span::{Attributes, Id, Record},
    };

    #[derive(Clone, Default)]
    struct Capture(Option<Arc<Mutex<String>>>);

    impl Visit for Capture {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            use std::fmt::Write;
            if let Some(buffer) = &self.0 {
                write!(buffer.lock().unwrap(), "{}={value:?} ", field.name()).unwrap();
            }
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    pub(super) fn capture(f: impl FnOnce()) -> String {
        static INIT: Once = Once::new();
        // Keep callsites enabled even when first registered by a non-capturing thread.
        INIT.call_once(|| tracing::subscriber::set_global_default(Capture::default()).unwrap());
        let buffer = Arc::new(Mutex::new(String::new()));
        tracing::subscriber::with_default(Capture(Some(buffer.clone())), f);
        buffer.lock().unwrap().clone()
    }

    #[test]
    fn captures_callsite_first_registered_on_another_thread() {
        fn warn(marker: &str) {
            tracing::warn!(marker, "fake-capture-registration-warning");
        }

        let logged = capture(|| {
            std::thread::spawn(|| warn("fake-other-thread"))
                .join()
                .unwrap();
            warn("fake-capturing-thread");
        });
        assert!(logged.contains("fake-capture-registration-warning"));
        assert!(logged.contains("fake-capturing-thread"));
        assert!(!logged.contains("fake-other-thread"));
    }

    #[test]
    fn parallel_captures_keep_their_own_events() {
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let handles: Vec<_> = ["fake-capture-a", "fake-capture-b"]
                .into_iter()
                .map(|marker| {
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let logged = capture(|| {
                            barrier.wait();
                            tracing::warn!(marker);
                            barrier.wait();
                        });
                        assert!(logged.contains(marker));
                        assert_eq!(logged.matches("fake-capture-").count(), 1);
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
        });
    }
}
