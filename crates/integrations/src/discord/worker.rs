//! Blocking IPC transport and bounded latest-value mailbox.

use super::Presence;
use crate::{ArtworkUrl, DiscordStatus, IntegrationConfig, IntegrationStatus, hub::Snapshot};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient, activity};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::watch;

pub trait PresenceIpc: Send + 'static {
    fn connect(&mut self) -> Result<(), String>;
    fn set(&mut self, presence: &Presence) -> Result<(), String>;
    fn clear(&mut self) -> Result<(), String>;
    fn close(&mut self);
}

type Factory = Arc<dyn Fn(&str) -> Box<dyn PresenceIpc> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Timing {
    backoff: [Duration; 5],
    throttle: Duration,
    refresh: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            backoff: [5, 10, 20, 40, 60].map(Duration::from_secs),
            throttle: Duration::from_secs(4),
            refresh: Duration::from_secs(30),
        }
    }
}

pub struct Throttle {
    interval: Duration,
    last: Arc<Mutex<Option<Instant>>>,
    pending: Option<Option<Presence>>,
}
impl Throttle {
    fn new(interval: Duration, last: Arc<Mutex<Option<Instant>>>) -> Self {
        Self {
            interval,
            last,
            pending: None,
        }
    }
    fn push(&mut self, presence: Option<Presence>) {
        self.pending = Some(presence);
    }
    fn due(&self, now: Instant) -> Instant {
        self.last
            .lock()
            .unwrap()
            .map_or(now, |last| last + self.interval)
    }
    fn take(&mut self, now: Instant) -> Option<Option<Presence>> {
        if now < self.due(now) {
            return None;
        }
        let next = self.pending.take()?;
        *self.last.lock().unwrap() = Some(now);
        Some(next)
    }
}

pub enum WorkerMsg {
    Presence(Option<Presence>),
    Stop,
}

#[derive(Default)]
struct Mailbox {
    slot: Mutex<Option<WorkerMsg>>,
    wake: Condvar,
}
impl Mailbox {
    fn send(&self, msg: WorkerMsg) {
        let mut slot = self.slot.lock().unwrap();
        // Stop is sticky: a late snapshot cannot revive a retiring worker.
        if !matches!(*slot, Some(WorkerMsg::Stop)) {
            *slot = Some(msg);
        }
        self.wake.notify_one();
    }
    fn take(&self) -> Option<WorkerMsg> {
        self.slot.lock().unwrap().take()
    }
    fn wait(&self, deadline: Instant) {
        let slot = self.slot.lock().unwrap();
        if slot.is_none() {
            let _ = self
                .wake
                .wait_timeout(slot, deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    }
}

struct Worker {
    id: String,
    mailbox: Arc<Mailbox>,
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    status: watch::Receiver<DiscordStatus>,
    retiring: Option<Instant>,
}
impl Worker {
    fn spawn(
        id: String,
        wanted: Option<Presence>,
        factory: Factory,
        timing: Timing,
        last_send: Arc<Mutex<Option<Instant>>>,
    ) -> std::io::Result<Self> {
        let mailbox = Arc::new(Mailbox::default());
        let alive = Arc::new(AtomicBool::new(true));
        let (status, status_rx) = watch::channel(DiscordStatus::WaitingForDiscord);
        let worker_mailbox = mailbox.clone();
        let worker_alive = alive.clone();
        let worker_id = id.clone();
        let thread = thread::Builder::new()
            .name("discord-presence".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let mut ipc = factory(&worker_id);
                    run_worker(
                        ipc.as_mut(),
                        &worker_mailbox,
                        &status,
                        wanted,
                        timing,
                        last_send,
                    );
                }));
                if result.is_err() {
                    tracing::error!("Discord worker panicked; presence stopped");
                    status.send_replace(DiscordStatus::WaitingForDiscord);
                }
                // The IPC object has been dropped before a replacement is permitted.
                worker_alive.store(false, Ordering::Release);
            })?;
        Ok(Self {
            id,
            mailbox,
            alive,
            thread: Some(thread),
            status: status_rx,
            retiring: None,
        })
    }
    fn stop(&mut self) {
        if self.retiring.is_none() {
            self.retiring = Some(Instant::now());
            self.mailbox.send(WorkerMsg::Stop);
        }
    }
    fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    fn reap(&mut self) {
        if self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
            let _ = self.thread.take().unwrap().join();
        } else if self
            .retiring
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(1))
        {
            // shortcut: IPC cannot be cancelled; replace detachment if the crate gains deadlines.
            self.thread.take();
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
        self.reap();
    }
}

fn run_worker(
    ipc: &mut dyn PresenceIpc,
    mailbox: &Mailbox,
    status: &watch::Sender<DiscordStatus>,
    mut wanted: Option<Presence>,
    timing: Timing,
    last_send: Arc<Mutex<Option<Instant>>>,
) {
    let mut connected = false;
    let mut retry_at = Instant::now();
    let mut failures = 0usize;
    let mut refresh_at = Instant::now();
    let mut throttle = Throttle::new(timing.throttle, last_send);
    loop {
        match mailbox.take() {
            Some(WorkerMsg::Stop) => {
                if connected {
                    let _ = ipc.clear();
                }
                ipc.close();
                return;
            }
            Some(WorkerMsg::Presence(p)) => {
                wanted = p.clone();
                throttle.push(p);
            }
            None => {}
        }
        let now = Instant::now();
        if !connected && now >= retry_at {
            if ipc.connect().is_ok() {
                connected = true;
                failures = 0;
                status.send_replace(DiscordStatus::Connected);
                throttle.push(wanted.clone());
            } else {
                tracing::debug!("Discord connection unavailable; retrying with backoff");
                status.send_replace(DiscordStatus::WaitingForDiscord);
                ipc.close();
                retry_at = Instant::now() + timing.backoff[failures.min(4)];
                failures = failures.saturating_add(1);
            }
            // Re-read the slot after a potentially blocked connect, especially Stop.
            continue;
        }
        if connected {
            if now >= refresh_at {
                throttle.push(wanted.clone());
            }
            if let Some(presence) = throttle.take(now) {
                let result = match presence {
                    Some(p) => ipc.set(&p),
                    None => ipc.clear(),
                };
                // Budget from completion too, so a blocked send cannot compress later sends.
                *throttle.last.lock().unwrap() = Some(Instant::now());
                refresh_at = Instant::now() + timing.refresh;
                if result.is_err() {
                    tracing::debug!("Discord presence update failed; reconnecting");
                    connected = false;
                    status.send_replace(DiscordStatus::WaitingForDiscord);
                    ipc.close();
                    retry_at = Instant::now() + timing.backoff[0];
                    failures = 1;
                }
                continue;
            }
        }
        let deadline = if !connected {
            retry_at
        } else if throttle.pending.is_some() {
            throttle.due(now)
        } else {
            refresh_at
        };
        mailbox.wait(deadline);
    }
}

pub(crate) struct Service {
    stop: watch::Sender<bool>,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    abort: tokio::task::AbortHandle,
}
impl Service {
    pub(crate) fn start(
        config: watch::Receiver<IntegrationConfig>,
        snapshots: watch::Receiver<Snapshot>,
        status: watch::Sender<IntegrationStatus>,
        artwork: ArtworkUrl,
    ) -> Self {
        Self::spawn(
            config,
            snapshots,
            status,
            artwork,
            Arc::new(|id| Box::new(RealIpc(DiscordIpcClient::new(id)))),
            Timing::default(),
        )
    }
    fn spawn(
        config: watch::Receiver<IntegrationConfig>,
        snapshots: watch::Receiver<Snapshot>,
        status: watch::Sender<IntegrationStatus>,
        artwork: ArtworkUrl,
        factory: Factory,
        timing: Timing,
    ) -> Self {
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(supervise(
            config, snapshots, status, artwork, factory, timing, stop_rx,
        ));
        let abort = task.abort_handle();
        Self {
            stop,
            task: tokio::sync::Mutex::new(Some(task)),
            abort,
        }
    }
    pub(crate) fn request_stop(&self) {
        self.stop.send_replace(true);
    }
    pub(crate) async fn finish(&self) {
        self.request_stop();
        let result = tokio::time::timeout(Duration::from_secs(1), async {
            if let Some(task) = self.task.lock().await.take()
                && let Err(error) = task.await
            {
                tracing::error!(panicked = error.is_panic(), "Discord supervisor failed");
            }
        })
        .await;
        if result.is_err() {
            self.abort.abort();
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.request_stop();
        self.abort.abort();
    }
}

fn publish(status: &watch::Sender<IntegrationStatus>, discord: DiscordStatus) {
    status.send_if_modified(|s| {
        if s.discord == discord {
            false
        } else {
            s.discord = discord;
            true
        }
    });
}

#[derive(Default)]
struct Changes {
    previous: Option<(Snapshot, crate::PausedPresence)>,
    seek_position: Option<(u64, tokio::time::Instant)>,
}

impl Changes {
    fn update(
        &mut self,
        snapshot: &Snapshot,
        paused: crate::PausedPresence,
        now: tokio::time::Instant,
    ) -> bool {
        let mut corrected_seek = false;
        if let Some((previous, _)) = &self.previous {
            if previous.play != snapshot.play {
                self.seek_position = None;
            } else if previous.seeks != snapshot.seeks {
                // State changes can coalesce; only a fresh media position settles the seek.
                self.seek_position = Some((snapshot.positions, now + Duration::from_secs(2)));
            } else if self.seek_position.is_some_and(|(positions, deadline)| {
                snapshot.positions != positions || now >= deadline
            }) {
                // A paused player may supply no Position; fall back once at the deadline.
                self.seek_position = None;
                corrected_seek = true;
            }
        }
        let changed = corrected_seek
            || self.previous.as_ref().is_none_or(|(previous, policy)| {
                previous.play != snapshot.play
                    || previous.status != snapshot.status
                    || previous.seeks != snapshot.seeks
                    || previous.track != snapshot.track
                    || previous.duration_s != snapshot.duration_s
                    || *policy != paused
            });
        self.previous = Some((snapshot.clone(), paused));
        changed
    }
}

async fn supervise(
    mut config: watch::Receiver<IntegrationConfig>,
    mut snapshots: watch::Receiver<Snapshot>,
    status: watch::Sender<IntegrationStatus>,
    artwork: ArtworkUrl,
    factory: Factory,
    timing: Timing,
    mut stop: watch::Receiver<bool>,
) {
    let mut worker: Option<Worker> = None;
    let mut changes = Changes::default();
    // All worker generations share one budget, including disable/re-enable and ID changes.
    let last_send = Arc::new(Mutex::new(None));
    loop {
        if *stop.borrow() {
            break;
        }
        let cfg = config.borrow_and_update().discord.clone();
        let snapshot = snapshots.borrow_and_update().clone();
        let desired_status = super::config_status(&cfg);
        let id = cfg
            .app_id
            .as_deref()
            .filter(|_| desired_status == DiscordStatus::WaitingForDiscord);
        if let Some(w) = worker.as_mut() {
            if id != Some(w.id.as_str()) {
                w.stop();
            }
            w.reap();
            if w.retiring.is_some() && !w.alive() {
                worker = None;
                changes = Changes::default();
            }
        }
        if let Some(id) = id {
            if worker.is_none() {
                let wanted = super::presence(
                    &snapshot,
                    cfg.when_paused,
                    tokio::time::Instant::now(),
                    ytm_core::now_unix(),
                    &artwork,
                );
                match Worker::spawn(
                    id.into(),
                    wanted,
                    factory.clone(),
                    timing.clone(),
                    last_send.clone(),
                ) {
                    Ok(w) => {
                        worker = Some(w);
                        changes.update(&snapshot, cfg.when_paused, tokio::time::Instant::now());
                    }
                    Err(_) => tracing::error!("Discord worker could not start"),
                }
            }
            if let Some(w) = worker.as_ref().filter(|w| w.retiring.is_none()) {
                if changes.update(&snapshot, cfg.when_paused, tokio::time::Instant::now()) {
                    w.mailbox.send(WorkerMsg::Presence(super::presence(
                        &snapshot,
                        cfg.when_paused,
                        tokio::time::Instant::now(),
                        ytm_core::now_unix(),
                        &artwork,
                    )));
                }
                publish(&status, *w.status.borrow());
            } else {
                publish(&status, desired_status);
            }
        } else {
            publish(&status, desired_status);
        }
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            result = config.changed() => { if result.is_err() { break; } },
            result = snapshots.changed() => { if result.is_err() { break; } },
            _ = tokio::time::sleep(Duration::from_millis(25)), if worker.is_some() => {},
        }
    }
    publish(&status, DiscordStatus::Off);
    if let Some(mut w) = worker {
        w.stop();
        let _ = tokio::time::timeout(Duration::from_secs(1), async {
            while w.alive() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        w.reap();
    }
}

struct RealIpc(DiscordIpcClient);
impl PresenceIpc for RealIpc {
    fn connect(&mut self) -> Result<(), String> {
        self.0
            .connect()
            .map_err(|_| "Discord connect failed".into())
    }
    fn set(&mut self, p: &Presence) -> Result<(), String> {
        self.0
            .set_activity(activity_for(p))
            .map_err(|_| "Discord update failed".into())
    }
    fn clear(&mut self) -> Result<(), String> {
        self.0
            .clear_activity()
            .map_err(|_| "Discord clear failed".into())
    }
    fn close(&mut self) {
        let _ = self.0.close();
        // The crate's Windows close only flushes; replacing it also drops the pipe.
        self.0 = DiscordIpcClient::new(self.0.client_id.clone());
    }
}

fn activity_for(p: &Presence) -> activity::Activity<'_> {
    let mut a = activity::Activity::new()
        .activity_type(activity::ActivityType::Listening)
        .details(p.details.as_str())
        .state(p.state.as_str());
    if p.large_image.is_some() || p.large_text.is_some() {
        let mut assets = activity::Assets::new();
        if let Some(image) = &p.large_image {
            assets = assets.large_image(image.as_str());
        }
        if let Some(text) = &p.large_text {
            assets = assets.large_text(text.as_str());
        }
        a = a.assets(assets);
    }
    if p.start.is_some() || p.end.is_some() {
        let mut timestamps = activity::Timestamps::new();
        // Presence uses Unix seconds; discord-rich-presence 1.1 documents milliseconds.
        if let Some(start) = p.start {
            timestamps = timestamps.start(start.saturating_mul(1000));
        }
        if let Some(end) = p.end {
            timestamps = timestamps.end(end.saturating_mul(1000));
        }
        a = a.timestamps(timestamps);
    }
    if let Some((label, url)) = &p.button {
        a = a.buttons(vec![activity::Button::new(label.as_str(), url.as_str())]);
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DiscordConfig, DiscordStatus, PausedPresence, discord::tests::snapshot};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };
    use tokio::sync::mpsc as async_mpsc;

    #[derive(Debug, PartialEq)]
    enum Call {
        Spawn(String),
        Connect,
        Set(String),
        Applied(String),
        Clear,
        Close,
    }

    struct FakeState {
        calls: async_mpsc::UnboundedSender<Call>,
        online: AtomicBool,
        connect_failures: AtomicUsize,
        set_failure: AtomicBool,
        panic_set: AtomicBool,
        gate: Mutex<Option<(bool, mpsc::Receiver<()>)>>,
        created: AtomicUsize,
        sent: Mutex<Vec<(Instant, Presence)>>,
    }
    struct Fake(Arc<FakeState>);
    impl Fake {
        fn block(&self, connect: bool) {
            let mut gate = self.0.gate.lock().unwrap();
            if gate
                .as_ref()
                .is_some_and(|(at_connect, _)| *at_connect == connect)
            {
                let (_, release) = gate.take().unwrap();
                drop(gate);
                release.recv().unwrap();
            }
        }
    }
    impl PresenceIpc for Fake {
        fn connect(&mut self) -> Result<(), String> {
            self.0.calls.send(Call::Connect).unwrap();
            self.block(true);
            if self
                .0
                .connect_failures
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
                || !self.0.online.load(Ordering::SeqCst)
            {
                Err("fake offline".into())
            } else {
                Ok(())
            }
        }
        fn set(&mut self, p: &Presence) -> Result<(), String> {
            self.0
                .sent
                .lock()
                .unwrap()
                .push((Instant::now(), p.clone()));
            self.0.calls.send(Call::Set(p.details.clone())).unwrap();
            self.block(false);
            assert!(!self.0.panic_set.load(Ordering::SeqCst), "fake IPC panic");
            if self.0.set_failure.swap(false, Ordering::SeqCst)
                || !self.0.online.load(Ordering::SeqCst)
            {
                Err("fake disconnected".into())
            } else {
                self.0.calls.send(Call::Applied(p.details.clone())).unwrap();
                Ok(())
            }
        }
        fn clear(&mut self) -> Result<(), String> {
            self.0.calls.send(Call::Clear).unwrap();
            if self.0.online.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("fake disconnected".into())
            }
        }
        fn close(&mut self) {
            self.0.calls.send(Call::Close).unwrap();
        }
    }

    struct Harness {
        config: watch::Sender<IntegrationConfig>,
        snapshots: watch::Sender<Snapshot>,
        status: watch::Receiver<IntegrationStatus>,
        calls: async_mpsc::UnboundedReceiver<Call>,
        state: Arc<FakeState>,
        service: Service,
    }
    impl Harness {
        fn new(
            connect_failures: usize,
            block: Option<bool>,
            enabled: bool,
        ) -> (Self, mpsc::Sender<()>) {
            Self::with_timing(
                connect_failures,
                block,
                enabled,
                Timing {
                    backoff: [Duration::from_millis(30); 5],
                    throttle: Duration::from_millis(20),
                    refresh: Duration::from_millis(120),
                },
            )
        }
        fn with_timing(
            connect_failures: usize,
            block: Option<bool>,
            enabled: bool,
            timing: Timing,
        ) -> (Self, mpsc::Sender<()>) {
            let (calls, rx) = async_mpsc::unbounded_channel();
            let (release, gate) = mpsc::channel();
            let state = Arc::new(FakeState {
                calls,
                online: AtomicBool::new(true),
                connect_failures: AtomicUsize::new(connect_failures),
                set_failure: AtomicBool::new(false),
                panic_set: AtomicBool::new(false),
                gate: Mutex::new(block.map(|c| (c, gate))),
                created: AtomicUsize::new(0),
                sent: Mutex::new(Vec::new()),
            });
            let factory: Factory = {
                let state = state.clone();
                Arc::new(move |id| {
                    state.created.fetch_add(1, Ordering::SeqCst);
                    state.calls.send(Call::Spawn(id.into())).unwrap();
                    Box::new(Fake(state.clone()))
                })
            };
            let (config, crx) = watch::channel(IntegrationConfig {
                discord: DiscordConfig {
                    enabled,
                    app_id: Some("123456789012345678".into()),
                    when_paused: PausedPresence::Clear,
                },
                ..Default::default()
            });
            let (snapshots, srx) = watch::channel(snapshot());
            let (status, status_rx) = watch::channel(IntegrationStatus::default());
            let service = Service::spawn(
                crx,
                srx,
                status,
                Arc::new(|url, _| Some(url.into())),
                factory,
                timing,
            );
            (
                Self {
                    config,
                    snapshots,
                    status: status_rx,
                    calls: rx,
                    state,
                    service,
                },
                release,
            )
        }
        async fn until(&mut self, expected: Call) {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if self.calls.recv().await.unwrap() == expected {
                        break;
                    }
                }
            })
            .await
            .unwrap_or_else(|error| panic!("expected {expected:?}: {error}"));
        }
        async fn status(&mut self, expected: DiscordStatus) {
            tokio::time::timeout(
                Duration::from_secs(3),
                self.status.wait_for(|s| s.discord == expected),
            )
            .await
            .unwrap()
            .unwrap();
        }
        async fn presence_matching(&mut self, matches: impl Fn(&Presence) -> bool) -> Presence {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if let Call::Applied(_) = self.calls.recv().await.unwrap() {
                        let p = self.state.sent.lock().unwrap().last().unwrap().1.clone();
                        if matches(&p) {
                            return p;
                        }
                    }
                }
            })
            .await
            .expect("expected presence was not sent")
        }
        fn song(&self, title: &str) {
            self.snapshots.send_modify(|s| {
                s.play += 1;
                Arc::make_mut(s.track.as_mut().unwrap()).title = title.into();
            });
        }
    }

    #[test]
    fn coalesced_states_do_not_consume_seek_correction() {
        use ytm_player::{PlaybackEvent, PlaybackStatus};
        let t = tokio::time::Instant::now();
        let mut tracker = crate::hub::Tracker::new(t);
        tracker.apply(&PlaybackEvent::State(PlaybackStatus::Playing), t, 1000);
        tracker.apply(&PlaybackEvent::Position { secs: 20.0 }, t, 1000);
        let mut changes = Changes::default();
        let paused = PausedPresence::Clear;
        assert!(changes.update(tracker.snapshot(), paused, tracker.snapshot().position_at));
        tracker.apply(&PlaybackEvent::Seeked, t, 1000);
        assert!(changes.update(tracker.snapshot(), paused, tracker.snapshot().position_at));
        for state in [PlaybackStatus::Buffering, PlaybackStatus::Playing] {
            tracker.apply(
                &PlaybackEvent::State(state),
                t + Duration::from_millis(500),
                1000,
            );
        }
        assert!(!changes.update(tracker.snapshot(), paused, tracker.snapshot().position_at));
        tracker.apply(
            &PlaybackEvent::Position { secs: 150.0 },
            t + Duration::from_secs(1),
            1001,
        );
        assert!(changes.update(tracker.snapshot(), paused, tracker.snapshot().position_at));
        assert!(!changes.update(tracker.snapshot(), paused, tracker.snapshot().position_at));
    }

    #[test]
    fn paused_seek_falls_back_once_after_two_seconds_without_position() {
        let mut s = snapshot();
        s.status = crate::hub::Status::Paused;
        let mut changes = Changes::default();
        let t = s.position_at;
        let paused = PausedPresence::ShowPaused;
        assert!(changes.update(&s, paused, t));
        s.seeks += 1;
        assert!(changes.update(&s, paused, t));
        let deadline = t + Duration::from_secs(2);
        s.position_at = deadline - Duration::from_nanos(1);
        assert!(!changes.update(&s, paused, s.position_at));
        assert!(changes.seek_position.is_some());
        assert!(changes.update(&s, paused, deadline));
        assert!(changes.seek_position.is_none());
        let next = deadline + Duration::from_secs(30);
        assert!(!changes.update(&s, paused, next));

        // Another seek replaces the old deadline, even without a new media position.
        s.seeks += 1;
        assert!(changes.update(&s, paused, next));
        s.seeks += 1;
        assert!(changes.update(&s, paused, next + Duration::from_secs(1)));
        assert!(!changes.update(&s, paused, next + Duration::from_secs(2)));
        assert!(changes.update(&s, paused, next + Duration::from_secs(3)));
    }

    #[test]
    fn only_one_position_update_resolves_each_seek() {
        let mut changes = Changes::default();
        let mut s = snapshot();
        let paused = PausedPresence::Clear;
        assert!(changes.update(&s, paused, s.position_at));
        for _ in 0..10 {
            s.position_s += 1.0;
            s.positions += 1;
            s.position_at += Duration::from_millis(250);
            assert!(!changes.update(&s, paused, s.position_at));
        }
        s.seeks += 1;
        assert!(changes.update(&s, paused, s.position_at));
        assert!(!changes.update(&s, paused, s.position_at));
        s.status = crate::hub::Status::Paused;
        s.position_at += Duration::from_millis(250);
        assert!(changes.update(&s, paused, s.position_at));
        assert!(changes.seek_position.is_some());
        s.position_s = 150.0;
        s.positions += 1;
        s.position_at += Duration::from_millis(250);
        assert!(changes.update(&s, paused, s.position_at));
        s.positions += 1;
        s.position_at += Duration::from_millis(250);
        assert!(!changes.update(&s, paused, s.position_at));

        // Coalesced Seeked + Position still permits just one subsequent correction.
        s.seeks += 1;
        s.position_s = 10.0;
        s.positions += 1;
        s.position_at += Duration::from_millis(250);
        assert!(changes.update(&s, paused, s.position_at));
        s.positions += 1;
        s.position_at += Duration::from_millis(250);
        assert!(changes.update(&s, paused, s.position_at));
        s.positions += 1;
        s.position_at += Duration::from_millis(250);
        assert!(!changes.update(&s, paused, s.position_at));

        s.seeks += 1;
        assert!(changes.update(&s, paused, s.position_at));
        s.play += 1;
        assert!(changes.update(&s, paused, s.position_at));
        s.positions += 1;
        s.position_at += Duration::from_millis(250);
        assert!(!changes.update(&s, paused, s.position_at));
    }

    #[test]
    fn metadata_and_duration_are_significant_but_positions_are_not() {
        let edits: [fn(&mut crate::hub::TrackMeta); 5] = [
            |t| t.title = "Recovered title".into(),
            |t| t.artist = "Recovered artist".into(),
            |t| t.album = Some("Recovered album".into()),
            |t| t.thumbnail = Some("https://example.invalid/recovered".into()),
            |t| t.video_id = "fake-recovered".into(),
        ];
        for edit in edits {
            let mut s = snapshot();
            let mut changes = Changes::default();
            let paused = PausedPresence::Clear;
            assert!(changes.update(&s, paused, s.position_at));
            edit(Arc::make_mut(s.track.as_mut().unwrap()));
            assert!(changes.update(&s, paused, s.position_at));
            assert!(!changes.update(&s, paused, s.position_at));
        }
        let mut s = snapshot();
        s.duration_s = None;
        let mut changes = Changes::default();
        let paused = PausedPresence::Clear;
        assert!(changes.update(&s, paused, s.position_at));
        for duration in [200., 240.] {
            s.duration_s = Some(duration);
            assert!(changes.update(&s, paused, s.position_at));
            let artwork: ArtworkUrl = Arc::new(|_, _| None);
            let p = super::super::presence(&s, paused, s.position_at, 1000, &artwork).unwrap();
            assert_eq!(p.end, Some(980 + duration as i64));
            s.positions += 1;
            s.position_s += 1.;
            assert!(!changes.update(&s, paused, s.position_at));
            s.position_s -= 1.;
        }
    }

    #[test]
    fn replacement_throttles_share_the_four_second_budget_including_clears() {
        let last_send = Arc::new(Mutex::new(None));
        let start = Instant::now();
        for n in 0..6 {
            let mut throttle = Throttle::new(Timing::default().throttle, last_send.clone());
            throttle.push(None);
            let due = start + Duration::from_secs(n * 4);
            if n > 0 {
                assert!(throttle.take(due - Duration::from_nanos(1)).is_none());
            }
            assert_eq!(throttle.take(due), Some(None));
        }
    }

    #[test]
    fn throttle_sends_immediately_then_only_latest_at_four_seconds() {
        let now = Instant::now();
        let mut throttle = Throttle::new(Duration::from_secs(4), Arc::new(Mutex::new(None)));
        let mut p = super::super::presence(
            &snapshot(),
            PausedPresence::Clear,
            tokio::time::Instant::now(),
            1000,
            &(Arc::new(|_: &str, _: u32| None) as ArtworkUrl),
        )
        .unwrap();
        throttle.push(Some(p.clone()));
        assert_eq!(throttle.take(now), Some(Some(p.clone())));
        p.details = "Second".into();
        throttle.push(Some(p.clone()));
        assert!(throttle.take(now + Duration::from_secs(1)).is_none());
        p.details = "Latest".into();
        throttle.push(Some(p.clone()));
        assert!(throttle.take(now + Duration::from_secs(3)).is_none());
        assert_eq!(throttle.take(now + Duration::from_secs(4)), Some(Some(p)));
        throttle.push(None);
        assert!(throttle.take(now + Duration::from_secs(7)).is_none());
        assert_eq!(throttle.take(now + Duration::from_secs(8)), Some(None));
    }

    #[tokio::test]
    async fn retries_connect_keeps_latest_and_clears_before_close() {
        let (mut h, _release) = Harness::new(2, None, true);
        h.until(Call::Connect).await;
        h.status(DiscordStatus::WaitingForDiscord).await;
        h.song("Newest");
        h.until(Call::Connect).await;
        h.until(Call::Connect).await;
        h.until(Call::Applied("Newest".into())).await;
        h.status(DiscordStatus::Connected).await;
        h.service.finish().await;
        assert_eq!(h.calls.recv().await, Some(Call::Clear));
        assert_eq!(h.calls.recv().await, Some(Call::Close));
    }

    #[tokio::test]
    async fn set_failure_reconnects_and_refresh_recovers_unchanged_play() {
        let (mut h, _release) = Harness::new(0, None, true);
        h.until(Call::Applied("Song".into())).await;
        h.state.set_failure.store(true, Ordering::SeqCst);
        h.song("Next");
        h.until(Call::Set("Next".into())).await;
        h.until(Call::Connect).await;
        h.until(Call::Applied("Next".into())).await;
        h.status(DiscordStatus::Connected).await;
        h.state.online.store(false, Ordering::SeqCst);
        h.status(DiscordStatus::WaitingForDiscord).await;
        h.state.online.store(true, Ordering::SeqCst);
        h.until(Call::Connect).await;
        h.until(Call::Set("Next".into())).await;
        h.status(DiscordStatus::Connected).await;
        h.service.finish().await;
    }

    #[tokio::test]
    async fn blocked_connect_and_set_never_spawn_replacement_until_exit() {
        for block_connect in [true, false] {
            let (mut h, release) = Harness::new(0, Some(block_connect), true);
            h.until(if block_connect {
                Call::Connect
            } else {
                Call::Set("Song".into())
            })
            .await;
            h.config
                .send_modify(|c| c.discord.app_id = Some("234567890123456789".into()));
            h.status(DiscordStatus::WaitingForDiscord).await;
            tokio::time::sleep(Duration::from_millis(1100)).await;
            assert_eq!(h.state.created.load(Ordering::SeqCst), 1);
            release.send(()).unwrap();
            h.until(Call::Spawn("234567890123456789".into())).await;
            h.until(Call::Set("Song".into())).await;
            h.service.finish().await;
        }
    }

    #[tokio::test]
    async fn finish_detaches_blocked_connect_and_set_within_one_second() {
        for block_connect in [true, false] {
            let (mut h, release) = Harness::new(0, Some(block_connect), true);
            h.until(if block_connect {
                Call::Connect
            } else {
                Call::Set("Song".into())
            })
            .await;
            let start = Instant::now();
            h.service.finish().await;
            assert!(start.elapsed() >= Duration::from_millis(900));
            assert!(start.elapsed() < Duration::from_millis(1400));
            release.send(()).unwrap();
            h.until(Call::Clear).await;
            h.until(Call::Close).await;
            assert_eq!(h.state.created.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn disabled_and_unconfigured_never_construct_ipc() {
        let (mut h, _release) = Harness::new(0, None, false);
        h.status(DiscordStatus::Off).await;
        h.config.send_modify(|c| {
            c.discord.enabled = true;
            c.discord.app_id = None;
        });
        h.status(DiscordStatus::NotConfigured).await;
        h.config
            .send_modify(|c| c.discord.app_id = Some("invalid".into()));
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(h.state.created.load(Ordering::SeqCst), 0);
        h.service.finish().await;
    }

    #[tokio::test]
    async fn lag_recovery_updates_presence_and_subsequent_health_sends() {
        use ytm_core::models::{ArtistRef, Track};
        use ytm_player::{PlaybackEvent, PlaybackStatus, QueueItem, QueueView, Repeat};
        let item = |id: &str| QueueItem {
            dj: false,
            entry: 1,
            suggested: false,
            track: Track {
                video_id: id.into(),
                title: id.into(),
                artists: vec![ArtistRef {
                    name: format!("Artist {id}"),
                    id: None,
                }],
                album: None,
                duration_s: Some(200),
                thumbnail: Some(format!("https://example.invalid/{id}")),
            },
        };
        let (events, rx) = tokio::sync::broadcast::channel(4);
        let (mut snapshots, _scrobbles, hub) = crate::hub::spawn_hub(rx);
        events
            .send(PlaybackEvent::TrackChanged(Some(item("fake-track-a"))))
            .unwrap();
        events
            .send(PlaybackEvent::State(PlaybackStatus::Playing))
            .unwrap();
        let initial = tokio::time::timeout(
            Duration::from_secs(3),
            snapshots.wait_for(|s| s.status == crate::hub::Status::Playing),
        )
        .await
        .unwrap()
        .unwrap()
        .clone();
        let (mut h, _release) = Harness::new(0, None, true);
        h.snapshots.send_replace(initial.clone());
        h.until(Call::Applied("fake-track-a".into())).await;

        // Current-thread runtime: the first three events are overwritten before the hub runs.
        for event in [
            PlaybackEvent::TrackChanged(Some(item("fake-track-b"))),
            PlaybackEvent::State(PlaybackStatus::Loading),
            PlaybackEvent::State(PlaybackStatus::Playing),
            PlaybackEvent::Position { secs: 1. },
            PlaybackEvent::Duration { secs: 200. },
            PlaybackEvent::QueueChanged(QueueView {
                items: vec![item("fake-track-b")],
                current: Some(0),
                repeat: Repeat::Off,
                shuffled: false,
            }),
            PlaybackEvent::Position { secs: 2. },
        ] {
            events.send(event).unwrap();
        }
        let recovered = tokio::time::timeout(
            Duration::from_secs(3),
            snapshots.wait_for(|s| s.position_s == 2.),
        )
        .await
        .unwrap()
        .unwrap()
        .clone();
        assert_eq!(
            (recovered.play, recovered.status, recovered.seeks),
            (initial.play, initial.status, initial.seeks)
        );
        assert_eq!(recovered.duration_s, initial.duration_s);
        assert_eq!(recovered.track.as_ref().unwrap().video_id, "fake-track-b");
        h.snapshots.send_replace(recovered);
        let sent = h.presence_matching(|p| p.details == "fake-track-b").await;
        assert_eq!(sent.state, "Artist fake-track-b");
        assert_eq!(
            sent.large_image.as_deref(),
            Some("https://example.invalid/fake-track-b")
        );
        assert!(sent.button.as_ref().unwrap().1.ends_with("v=fake-track-b"));
        for _ in 0..3 {
            h.until(Call::Applied("fake-track-b".into())).await;
            assert_eq!(h.state.sent.lock().unwrap().last().unwrap().1, sent);
        }
        h.service.finish().await;
        drop(events);
        hub.await.unwrap();
    }

    #[tokio::test]
    async fn late_and_corrected_duration_update_end_and_health_refresh() {
        let (mut h, _release) = Harness::new(0, None, true);
        h.snapshots.send_modify(|s| s.duration_s = None);
        let initial = h.presence_matching(|p| p.end.is_none()).await;
        assert!(initial.start.is_some());
        for duration in [200., 240.] {
            h.snapshots.send_modify(|s| s.duration_s = Some(duration));
            let sent = h
                .presence_matching(|p| {
                    p.end
                        .zip(p.start)
                        .is_some_and(|(end, start)| end - start == duration as i64)
                })
                .await;
            h.until(Call::Applied("Song".into())).await;
            assert_eq!(h.state.sent.lock().unwrap().last().unwrap().1, sent);
        }
        h.service.finish().await;
    }

    #[tokio::test]
    async fn positions_are_ignored_but_seek_pause_policy_and_play_are_pushed() {
        let (mut h, _release) = Harness::new(0, None, true);
        h.until(Call::Applied("Song".into())).await;
        let initial = h.state.sent.lock().unwrap().last().unwrap().1.clone();
        h.snapshots.send_modify(|s| {
            s.position_s = 50.0;
            s.positions += 1;
            s.position_at = tokio::time::Instant::now();
        });
        // A health refresh is legal, but must still contain the old projection.
        loop {
            match tokio::time::timeout(Duration::from_secs(3), h.calls.recv())
                .await
                .unwrap()
                .unwrap()
            {
                Call::Set(title) => assert_eq!(title, "Song"),
                Call::Applied(title) => {
                    assert_eq!(title, "Song");
                    assert_eq!(h.state.sent.lock().unwrap().last().unwrap().1, initial);
                    break;
                }
                call => panic!("unexpected call: {call:?}"),
            }
        }
        h.snapshots.send_modify(|s| s.seeks += 1);
        h.until(Call::Applied("Song".into())).await;
        h.snapshots
            .send_modify(|s| s.status = crate::hub::Status::Paused);
        h.until(Call::Clear).await;
        h.config
            .send_modify(|c| c.discord.when_paused = PausedPresence::ShowPaused);
        h.until(Call::Applied("Song".into())).await;
        h.song("Another play");
        h.until(Call::Applied("Another play".into())).await;
        h.config.send_modify(|c| c.discord.enabled = false);
        h.status(DiscordStatus::Off).await;
        h.until(Call::Clear).await;
        h.until(Call::Close).await;
        h.config.send_modify(|c| c.discord.enabled = true);
        h.until(Call::Spawn("123456789012345678".into())).await;
        h.until(Call::Applied("Another play".into())).await;
        h.service.finish().await;
    }

    #[tokio::test]
    async fn coalesced_states_reanchor_from_position_and_refresh_retains_timestamps() {
        use ytm_player::{PlaybackEvent, PlaybackStatus};
        let (mut h, _release) = Harness::new(0, None, true);
        h.until(Call::Applied("Song".into())).await;
        let t = tokio::time::Instant::now();
        let mut tracker = crate::hub::Tracker::new(t);
        tracker.apply(&PlaybackEvent::State(PlaybackStatus::Playing), t, 1000);
        tracker.apply(&PlaybackEvent::Position { secs: 20.0 }, t, 1000);
        let publish = |h: &Harness, tracker: &crate::hub::Tracker, title: &str| {
            h.snapshots.send_modify(|s| {
                let track = s.track.clone();
                *s = tracker.snapshot().clone();
                s.track = track;
                s.duration_s = Some(200.0);
                Arc::make_mut(s.track.as_mut().unwrap()).title = title.into();
            });
        };
        publish(&h, &tracker, "Before seek");
        h.until(Call::Applied("Before seek".into())).await;
        tracker.apply(&PlaybackEvent::Seeked, t, 1000);
        publish(&h, &tracker, "Seek notification");
        h.until(Call::Applied("Seek notification".into())).await;
        let coalesced_at = tokio::time::Instant::now();
        for state in [PlaybackStatus::Buffering, PlaybackStatus::Playing] {
            tracker.apply(&PlaybackEvent::State(state), coalesced_at, 1000);
        }
        // Force a projection as a handshake that the coalesced snapshot was processed.
        h.config
            .send_modify(|c| c.discord.when_paused = PausedPresence::ShowPaused);
        publish(&h, &tracker, "Coalesced states");
        h.until(Call::Applied("Coalesced states".into())).await;
        let before = ytm_core::now_unix();
        tracker.apply(
            &PlaybackEvent::Position { secs: 150.0 },
            tokio::time::Instant::now(),
            before,
        );
        publish(&h, &tracker, "Coalesced states");
        let corrected = h
            .presence_matching(|p| {
                p.start.is_some_and(|start| {
                    (before - 150..=ytm_core::now_unix() - 150).contains(&start)
                })
            })
            .await;
        assert!((before - 150..=ytm_core::now_unix() - 150).contains(&corrected.start.unwrap()));
        assert_eq!(corrected.end, corrected.start.map(|start| start + 200));
        tracker.apply(
            &PlaybackEvent::Position { secs: 151.0 },
            tokio::time::Instant::now(),
            before,
        );
        publish(&h, &tracker, "Coalesced states");
        h.until(Call::Applied("Coalesced states".into())).await;
        assert_eq!(h.state.sent.lock().unwrap().last().unwrap().1, corrected);
        h.service.finish().await;
    }

    #[tokio::test]
    async fn seek_before_position_reanchors_and_refresh_retains_timestamps() {
        let (mut h, _release) = Harness::new(0, None, true);
        h.until(Call::Applied("Song".into())).await;
        for (position, title) in [(150.0, "Forward seek"), (10.0, "Backward seek")] {
            h.snapshots.send_modify(|s| {
                s.seeks += 1;
                Arc::make_mut(s.track.as_mut().unwrap()).title = title.into();
            });
            h.until(Call::Applied(title.into())).await;
            let before = ytm_core::now_unix();
            h.snapshots.send_modify(|s| {
                s.position_s = position;
                s.positions += 1;
                s.position_at = tokio::time::Instant::now();
            });
            let corrected = h
                .presence_matching(|p| {
                    p.start.is_some_and(|start| {
                        (before - position as i64..=ytm_core::now_unix() - position as i64)
                            .contains(&start)
                    })
                })
                .await;
            assert!(
                (before - position as i64..=ytm_core::now_unix() - position as i64)
                    .contains(&corrected.start.unwrap())
            );
            assert_eq!(corrected.end, corrected.start.map(|start| start + 200));
            h.snapshots.send_modify(|s| {
                s.position_s += 1.0;
                s.positions += 1;
                s.position_at = tokio::time::Instant::now();
            });
            h.until(Call::Applied(title.into())).await;
            assert_eq!(h.state.sent.lock().unwrap().last().unwrap().1, corrected);
        }
        h.service.finish().await;
    }

    #[tokio::test]
    async fn rapid_reenable_preserves_send_spacing_and_window_budget() {
        let interval = Duration::from_millis(100);
        let (mut h, _release) = Harness::with_timing(
            0,
            None,
            true,
            Timing {
                throttle: interval,
                refresh: Duration::from_secs(60),
                ..Timing::default()
            },
        );
        h.until(Call::Applied("Song".into())).await;
        for _ in 0..5 {
            h.config.send_modify(|c| c.discord.enabled = false);
            h.status(DiscordStatus::Off).await;
            h.until(Call::Close).await;
            h.config.send_modify(|c| c.discord.enabled = true);
            h.until(Call::Applied("Song".into())).await;
        }
        h.service.finish().await;
        let sent = h.state.sent.lock().unwrap();
        assert_eq!(sent.len(), 6);
        for pair in sent.windows(2) {
            assert!(
                pair[1].0.duration_since(pair[0].0) >= interval,
                "replacement reset send spacing: {:?}",
                pair[1].0.duration_since(pair[0].0)
            );
        }
        for (start, _) in sent.iter() {
            assert!(
                sent.iter()
                    .filter(|(at, _)| *at >= *start && at.duration_since(*start) < interval * 5)
                    .count()
                    <= 5
            );
        }
    }

    #[tokio::test]
    async fn refresh_also_detects_dead_connections_while_presence_is_clear() {
        let (mut h, _release) = Harness::new(0, None, true);
        h.until(Call::Applied("Song".into())).await;
        h.snapshots
            .send_modify(|s| s.status = crate::hub::Status::Stopped);
        h.until(Call::Clear).await;
        h.status(DiscordStatus::Connected).await;
        h.state.online.store(false, Ordering::SeqCst);
        h.status(DiscordStatus::WaitingForDiscord).await;
        h.state.online.store(true, Ordering::SeqCst);
        h.until(Call::Connect).await;
        h.until(Call::Clear).await;
        h.status(DiscordStatus::Connected).await;
        h.service.finish().await;
    }

    #[tokio::test]
    async fn blocked_connect_coalesces_updates_to_latest_and_stop_is_sticky() {
        let mailbox = Mailbox::default();
        mailbox.send(WorkerMsg::Stop);
        mailbox.send(WorkerMsg::Presence(None));
        assert!(matches!(mailbox.take(), Some(WorkerMsg::Stop)));
        let (mut h, release) = Harness::new(0, Some(true), true);
        h.until(Call::Connect).await;
        for n in 0..1000 {
            h.song(&format!("Update {n}"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), h.calls.recv())
                .await
                .unwrap(),
            Some(Call::Set("Update 999".into()))
        );
        h.service.finish().await;
    }

    #[tokio::test]
    async fn ipc_panic_exits_and_reports_waiting_without_spawning_again() {
        let (mut h, release) = Harness::new(0, Some(false), true);
        h.until(Call::Set("Song".into())).await;
        h.status(DiscordStatus::Connected).await;
        h.state.panic_set.store(true, Ordering::SeqCst);
        release.send(()).unwrap();
        h.status(DiscordStatus::WaitingForDiscord).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(h.state.created.load(Ordering::SeqCst), 1);
        h.service.finish().await;
    }

    #[tokio::test]
    async fn integrations_finish_bounds_blocked_ipc_and_remains_idempotent() {
        let (mut h, release) = Harness::new(0, Some(false), true);
        h.until(Call::Set("Song".into())).await;
        let (_events, rx) = tokio::sync::broadcast::channel(4);
        let mut integrations = crate::Integrations::start(crate::IntegrationDeps {
            events: rx,
            config: IntegrationConfig::default(),
            volume: 100.0,
            report_audio: Arc::new(|| {}),
            db: Arc::new(ytm_core::db::Db::open_in_memory().unwrap()),
            lastfm_session_file: std::path::PathBuf::new(),
            artwork: Arc::new(|_, _| None),
            open_url: Arc::new(|_| panic!("unexpected URL")),
        });
        std::mem::swap(&mut integrations.discord, &mut h.service);
        let start = Instant::now();
        integrations.finish().await;
        assert!(start.elapsed() < Duration::from_millis(1400));
        integrations.finish().await;
        release.send(()).unwrap();
        h.until(Call::Clear).await;
        h.until(Call::Close).await;
        h.service.finish().await;
    }

    #[test]
    fn adapter_serializes_listening_assets_milliseconds_and_button_without_ipc() {
        let s = snapshot();
        let p = super::super::presence(
            &s,
            PausedPresence::Clear,
            s.position_at,
            1000,
            &(Arc::new(|_: &str, _: u32| Some("https://example.invalid/art".into())) as ArtworkUrl),
        )
        .unwrap();
        let json = serde_json::to_value(activity_for(&p)).unwrap();
        assert_eq!(json["type"], 2);
        assert_eq!(json["details"], "Song");
        assert_eq!(json["state"], "Artist");
        assert_eq!(
            json["timestamps"],
            serde_json::json!({"start": 980000, "end": 1180000})
        );
        assert_eq!(
            json["assets"],
            serde_json::json!({"large_image": "https://example.invalid/art", "large_text": "Album"})
        );
        assert_eq!(
            json["buttons"],
            serde_json::json!([{"label": "Listen on YouTube Music", "url": "https://music.youtube.com/watch?v=fake-id"}])
        );
    }
}
