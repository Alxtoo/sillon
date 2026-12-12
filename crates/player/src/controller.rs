//! The playback controller (spec §5): owns the queue, drives the player,
//! prefetches the next track for gapless playback and recovers from failures.

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinSet;
use ytm_core::models::{HistoryReport, ResolvedStream, Track};
use ytm_core::redact::redact;
use ytm_stream::ResolveError;

use crate::play_log::{PlayLog, PlayTracker};
use ytm_core::history::Outcome;

use crate::events::{EndReason, PlaybackState, PlayerEvent};
use crate::queue::{Advance, Queue, QueueItem, QueueSnapshot, Repeat, ShuffleMode};

mod session;
mod transitions;
use session::SessionActions;
pub use transitions::SleepTimer;
use transitions::Transitions;

/// Spec §8: after this many unplayable tracks in a row, pause instead of burning the queue.
pub const MAX_CONSECUTIVE_FAILURES: u32 = 3;
/// "Previous" restarts the track when more than this much has played.
pub const RESTART_THRESHOLD_SECS: f64 = 3.0;
/// Queue saves are coalesced to at most one per this interval.
const SAVE_DEBOUNCE: Duration = Duration::from_secs(2);
/// While playing, the position is saved this often.
const POSITION_SAVE_INTERVAL: Duration = Duration::from_secs(15);
const MIN_WATCH_SECS: f64 = 1.0;
const RETIRED_PLAYER_IDS: usize = 32;
/// Bound controller work; the CLI separately waits for detached yt-dlp cleanup.
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(5);

pub trait Engine: Send + Sync + 'static {
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent>;
    /// Replaces what is playing. Returns the player's entry id.
    fn load(&self, stream: &ResolvedStream, start_secs: f64, paused: bool) -> Result<i64, String>;
    /// Makes `stream` the only entry after the current one. Returns its entry id.
    fn set_next(&self, stream: &ResolvedStream) -> Result<i64, String>;
    fn clear_next(&self) -> Result<(), String>;
    fn set_paused(&self, paused: bool) -> Result<(), String>;
    fn seek(&self, secs: f64) -> Result<(), String>;
    /// Seek only if this native entry is still playing at the write. Fail closed
    /// on engines without an atomic guard. False means no seek was issued.
    fn seek_entry(&self, _entry: i64, _secs: f64) -> Result<bool, String> {
        Ok(false)
    }
    fn stop(&self) -> Result<(), String>;
    /// Temporary linear attenuation, scoped to this native playlist entry.
    fn set_fade(&self, _entry: i64, _amplitude: f64) -> Result<(), String> {
        Ok(())
    }
    fn fade_position(&self) -> Option<f64> {
        None
    }
    /// The engine's current volume and mute, read now; `None` where the read fails.
    fn audio(&self) -> (Option<f64>, Option<bool>) {
        (None, None)
    }
}

pub trait Streams: Send + Sync + 'static {
    fn resolve(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, ResolveError>> + Send;
    /// For playback failures: refresh the session first, then resolve or fall back.
    fn recover(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, ResolveError>> + Send;
}

pub trait Radio: Send + Sync + 'static {
    fn up_next(&self, video_id: &str) -> impl Future<Output = Result<Vec<Track>, String>> + Send;
}

/// Watch time is final media position, not accumulated listening time (seeks/offsets affect it).
pub trait History: Send + Sync + 'static {
    /// Best effort: implementations log failures and never fail playback.
    fn report(&self, video_id: &str, report: HistoryReport) -> impl Future<Output = ()> + Send;
}

pub trait QueueStore: Send + Sync + 'static {
    fn load(&self) -> Option<QueueSnapshot>;
    fn save(&self, snapshot: &QueueSnapshot);
}

pub struct Deps<E, S, R, H, Q> {
    pub engine: Arc<E>,
    pub streams: Arc<S>,
    pub radio: Arc<R>,
    pub history: Arc<H>,
    pub store: Arc<Q>,
    pub play_log: Arc<dyn PlayLog>,
    /// Shuffle seed.
    pub seed: u64,
    pub shuffle_mode: ShuffleMode,
    /// Append radio suggestions when the queue runs low (spec §5.3).
    pub autoplay: bool,
}

#[derive(Debug)]
pub enum Command {
    PlayNow {
        tracks: Vec<Track>,
        start: usize,
        start_secs: f64,
    },
    StartRadio(Track),
    SetDj {
        on: bool,
        generation: u64,
    },
    AppendDj {
        request_id: u64,
        /// Explicit user action; discard upcoming non-DJ items after the identity check.
        play_now: bool,
        tracks: Vec<Track>,
        generation: u64,
        expected: Vec<u64>,
        current: Option<usize>,
    },
    /// Restores the saved queue paused at its saved position.
    Restore,
    PlayNext(Vec<Track>),
    Add(Vec<Track>),
    Next,
    Previous,
    Jump(u64),
    Remove(u64),
    Move {
        from: usize,
        to: usize,
    },
    Clear,
    ToggleShuffle,
    SetShuffle(bool),
    SetShuffleMode(ShuffleMode),
    SetDiscoverySignals(Arc<crate::DiscoverySignals>),
    CycleRepeat,
    SetRepeat(Repeat),
    SetSleepTimer(SleepTimer),
    SetTrackFade(bool),
    ResetPlaybackOptions,
    UndoQueueEdit(u64),
    ResumeSession(u64),
    SetListeningHistory(bool),
    SetHistoryScope(Option<u64>),
    TogglePause,
    SetPaused(bool),
    Seek(f64),
    SeekEntry {
        entry: u64,
        seconds: f64,
    },
    /// Stops playback, waits for in-flight work, then acknowledges.
    Shutdown(oneshot::Sender<()>),
    /// Drain already queued player events and internal results before acknowledging.
    Sync(oneshot::Sender<()>),
    /// Atomically read current state and subscribe to subsequent changes.
    Snapshot(oneshot::Sender<PlaybackSnapshot>),
    /// Mark the old stream before atomically subscribing and reading state.
    SnapshotWithBoundary {
        token: u64,
        reply: oneshot::Sender<PlaybackSnapshot>,
    },
    /// Report the current volume and mute again, for subscribers that lagged past them.
    ReportAudio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Loading,
    Playing,
    Paused,
    Buffering,
    Stopped,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueView {
    pub items: Vec<QueueItem>,
    pub current: Option<usize>,
    pub repeat: Repeat,
    pub shuffled: bool,
}

impl QueueView {
    fn of(q: &Queue) -> Self {
        Self {
            items: q.items().to_vec(),
            current: q.current_index(),
            repeat: q.repeat(),
            shuffled: q.is_shuffled(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    NothingToRestore,
    RestoreFailed {
        reason: String,
    },
    Skipped {
        video_id: String,
        title: String,
        reason: String,
    },
    PausedAfterFailures,
    SignedOut,
    RadioUnavailable,
    Error {
        context: &'static str,
        message: String,
    },
}

/// Authoritative event stream for UI and integrations.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackEvent {
    PlaybackOptions {
        sleep: SleepTimer,
        fade: bool,
        undo: Option<u64>,
        resume: Option<(u64, f64)>,
    },
    AudioStudioFailed(bool),
    TrackChanged(Option<QueueItem>),
    State(PlaybackStatus),
    Position {
        secs: f64,
    },
    Duration {
        secs: f64,
    },
    Seeked,
    Volume(f64),
    Mute(bool),
    QueueChanged(QueueView),
    DjAppended {
        request_id: u64,
        generation: u64,
        accepted: bool,
        queue: QueueView,
    },
    Notice(Notice),
    SnapshotBoundary(u64),
}

#[derive(Clone)]
pub struct ControllerHandle {
    commands: mpsc::UnboundedSender<Command>,
    events: broadcast::Sender<PlaybackEvent>,
}

#[derive(Debug)]
pub struct PlaybackSnapshot {
    pub queue: QueueView,
    pub track: Option<QueueItem>,
    pub events: broadcast::Receiver<PlaybackEvent>,
}

impl ControllerHandle {
    pub fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent> {
        self.events.subscribe()
    }

    pub async fn snapshot(&self) -> Option<PlaybackSnapshot> {
        let (reply, result) = oneshot::channel();
        if !self.send(Command::Snapshot(reply)) {
            return None;
        }
        result.await.ok()
    }

    pub async fn sync(&self) {
        let (ack, done) = oneshot::channel();
        if self.send(Command::Sync(ack)) {
            let _ = done.await;
        }
    }

    pub async fn shutdown(&self) {
        let (ack, done) = oneshot::channel();
        if self.send(Command::Shutdown(ack)) {
            let _ = done.await;
        }
    }
}

pub fn spawn<E: Engine, S: Streams, R: Radio, H: History, Q: QueueStore>(
    deps: Deps<E, S, R, H, Q>,
) -> ControllerHandle {
    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, _) = broadcast::channel(256);
    let (internal, internal_rx) = mpsc::unbounded_channel();
    let player_events = deps.engine.subscribe();
    let (history_tx, mut history_rx) = mpsc::unbounded_channel::<(String, HistoryReport)>();
    let history = deps.history.clone();
    let mut tasks = JoinSet::new();
    tasks.spawn(async move {
        while let Some((id, report)) = history_rx.recv().await {
            history.report(&id, report).await;
        }
    });
    let mut queue = Queue::new(deps.seed);
    queue.set_shuffle_mode(deps.shuffle_mode);
    let play_tracker = PlayTracker::new(deps.play_log.clone());
    let actor = Actor {
        session: SessionActions::default(),
        transitions: Transitions::default(),
        play_tracker,
        queue,
        deps,
        events: events.clone(),
        internal,
        tasks,
        history_tx: Some(history_tx),
        recovering_play: None,
        dj_on: false,
        dj_generation: 0,
        radio_inflight: false,
        queue_generation: 0,
        forced_radio: None,
        dead_seeds: HashSet::new(),
        dirty: false,
        last_save: tokio::time::Instant::now(),
        is_playing: false,
        load_ticket: 0,
        prefetch_ticket: 0,
        playing: None,
        prepared: None,
        position: 0.0,
        volume: None,
        muted: None,
        want_paused: false,
        loading: false,
        failures: 0,
        needs_recover: HashSet::new(),
        retired: VecDeque::new(),
    };
    tokio::spawn(actor.run(command_rx, internal_rx, player_events));
    ControllerHandle { commands, events }
}

enum Internal {
    Radio {
        generation: u64,
        seed: String,
        result: Result<Vec<Track>, String>,
    },
    Loaded {
        ticket: u64,
        entry: u64,
        start_secs: f64,
        recovered: bool,
        result: Result<ResolvedStream, ResolveError>,
    },
    PreparedTimeout {
        player_id: i64,
    },
    Prefetched {
        ticket: u64,
        entry: u64,
        recovered: bool,
        result: Result<ResolvedStream, ResolveError>,
    },
}

/// The queue entry the player is playing right now.
struct Playing {
    video_id: String,
    reported: bool,
    entry: u64,
    player_id: i64,
    /// This play already went through `recover` once.
    recovered: bool,
    started: bool,
}

/// The next queue entry, already appended to the player for gapless playback.
struct Prepared {
    entry: u64,
    player_id: i64,
    recovered: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RetiredKind {
    Load,
    /// Only this native predecessor can need gapless repair. End cancels it outright.
    Prepared(Option<i64>),
}

struct Actor<E, S, R, H, Q> {
    session: SessionActions,
    transitions: Transitions,
    play_tracker: PlayTracker,
    deps: Deps<E, S, R, H, Q>,
    queue: Queue,
    events: broadcast::Sender<PlaybackEvent>,
    internal: mpsc::UnboundedSender<Internal>,
    tasks: JoinSet<()>,
    history_tx: Option<mpsc::UnboundedSender<(String, HistoryReport)>>,
    recovering_play: Option<Playing>,
    dj_on: bool,
    dj_generation: u64,
    radio_inflight: bool,
    queue_generation: u64,
    forced_radio: Option<String>,
    dead_seeds: HashSet<String>,
    dirty: bool,
    last_save: tokio::time::Instant,
    is_playing: bool,
    load_ticket: u64,
    prefetch_ticket: u64,
    playing: Option<Playing>,
    prepared: Option<Prepared>,
    position: f64,
    /// The engine's last known volume and mute: the resync fallback when reading them fails.
    volume: Option<f64>,
    muted: Option<bool>,
    want_paused: bool,
    loading: bool,
    failures: u32,
    /// Entries whose cached URL failed in the player: resolve them through `recover`.
    needs_recover: HashSet<u64>,
    retired: VecDeque<(i64, RetiredKind)>,
}

impl<E: Engine, S: Streams, R: Radio, H: History, Q: QueueStore> Actor<E, S, R, H, Q> {
    async fn run(
        mut self,
        mut commands: mpsc::UnboundedReceiver<Command>,
        mut internal: mpsc::UnboundedReceiver<Internal>,
        mut player: broadcast::Receiver<PlayerEvent>,
    ) {
        let mut tick = tokio::time::interval(SAVE_DEBOUNCE);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Set when engine events were dropped; audio state is re-read once the retained
        // (older) events are consumed, so they can't overwrite the fresh read.
        let mut audio_stale = false;
        loop {
            let fade_tick = self.update_fade();
            let history_checkpoint = self.play_tracker.deadline();
            tokio::select! {
                _ = async { tokio::time::sleep_until(fade_tick.unwrap()).await }, if fade_tick.is_some() => {},
                command = commands.recv() => match command {
                    Some(Command::Shutdown(ack)) => {
                        self.shutdown().await;
                        let _ = ack.send(());
                        return;
                    }
                    // A queued gapless start takes precedence over a seek for the old entry.
                    Some(command @ (Command::Sync(_) | Command::SeekEntry { .. })) => {
                        loop {
                            match player.try_recv() {
                                Ok(event) => self.on_player(event),
                                Err(broadcast::error::TryRecvError::Lagged(_)) => audio_stale = true,
                                Err(_) => break,
                            }
                        }
                        if std::mem::take(&mut audio_stale) {
                            self.on_command(Command::ReportAudio);
                        }
                        if let Command::Sync(ack) = command {
                            while let Ok(message) = internal.try_recv() { self.on_internal(message); }
                            let _ = ack.send(());
                        } else {
                            self.on_command(command);
                        }
                    }
                    Some(command) => self.on_command(command),
                    None => {
                        self.shutdown().await;
                        return;
                    }
                },
                Some(message) = internal.recv() => self.on_internal(message),
                event = player.recv() => {
                    match event {
                        Ok(event) => self.on_player(event),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            tracing::warn!(n, "player events lagged");
                            audio_stale = true;
                        }
                        Err(broadcast::error::RecvError::Closed) => { self.shutdown().await; return; },
                    }
                    if audio_stale && player.is_empty() {
                        audio_stale = false;
                        self.on_command(Command::ReportAudio);
                    }
                },
                _ = tick.tick() => self.on_tick(),
                _ = async { tokio::time::sleep_until(history_checkpoint.unwrap()).await }, if history_checkpoint.is_some() => self.play_tracker.tick(),
                Some(_) = self.tasks.join_next(), if !self.tasks.is_empty() => {}
            }
        }
    }

    fn emit(&self, event: PlaybackEvent) {
        let _ = self.events.send(event);
    }

    fn emit_queue(&self) {
        self.emit(PlaybackEvent::QueueChanged(QueueView::of(&self.queue)));
    }

    fn on_command(&mut self, command: Command) {
        match command {
            Command::SnapshotWithBoundary { token, reply } => {
                self.emit(PlaybackEvent::SnapshotBoundary(token));
                self.on_command(Command::Snapshot(reply));
            }
            Command::Snapshot(reply) => {
                let _ = reply.send(PlaybackSnapshot {
                    queue: QueueView::of(&self.queue),
                    track: self.queue.current().cloned(),
                    events: self.events.subscribe(),
                });
                // The snapshot carries no audio state: its stream starts with it instead.
                self.on_command(Command::ReportAudio);
                if self.transitions.touched {
                    self.report_options();
                }
            }
            Command::ReportAudio => {
                // Read from the engine: this controller may itself have lagged past an event.
                let (volume, muted) = self.deps.engine.audio();
                self.volume = volume.or(self.volume);
                self.muted = muted.or(self.muted);
                if let Some(volume) = self.volume {
                    self.emit(PlaybackEvent::Volume(volume));
                }
                if let Some(muted) = self.muted {
                    self.emit(PlaybackEvent::Mute(muted));
                }
            }
            Command::SetDj { on, generation } => {
                self.dj_generation = generation;
                if self.dj_on != on {
                    self.discard_undo();
                    self.dj_on = on;
                    self.queue_generation = self.queue_generation.wrapping_add(1);
                    if !on {
                        self.queue.stop_dj();
                    } else if self.queue.current().is_none()
                        && let Some(first) = self.queue.items().first()
                    {
                        self.queue.jump_to(first.entry);
                        self.start_current(0., false);
                    }
                    self.after_edit();
                }
            }
            Command::AppendDj {
                request_id,
                play_now,
                tracks,
                generation,
                expected,
                current,
            } => {
                if generation != self.dj_generation
                    || current != self.queue.current_index()
                    || !self.queue.items().iter().map(|i| i.entry).eq(expected)
                {
                    self.emit(PlaybackEvent::DjAppended {
                        request_id,
                        generation,
                        accepted: false,
                        queue: QueueView::of(&self.queue),
                    });
                    self.emit_queue();
                    return;
                }
                self.discard_undo();
                if play_now {
                    self.queue.remove_upcoming_non_dj();
                }
                self.queue.append_dj(tracks);
                if self.dj_on && self.queue.current().is_none() && !self.queue.items().is_empty() {
                    let entry = self.queue.items()[0].entry;
                    self.queue.jump_to(entry);
                    self.start_current(0., false);
                }
                self.emit(PlaybackEvent::DjAppended {
                    request_id,
                    generation,
                    accepted: true,
                    queue: QueueView::of(&self.queue),
                });
                self.after_edit();
            }
            Command::SetListeningHistory(on) => self.play_tracker.enable(on),
            Command::SetHistoryScope(session) => self.play_tracker.scope(session),
            Command::PlayNow {
                tracks,
                start,
                start_secs,
            } => self.replace_queue(tracks, start, start_secs, false),
            Command::Restore => self.restore(),
            Command::StartRadio(track) => {
                self.queue.set_repeat(Repeat::Off);
                self.replace_queue(vec![track], 0, 0.0, true);
            }
            Command::PlayNext(tracks) => self.manual_edit(|q| q.play_next(tracks)),
            Command::Add(tracks) => self.manual_edit(|q| q.add(tracks)),
            Command::Next => {
                if self.queue.advance(Advance::Skip).is_some() {
                    self.switch_track();
                }
            }
            Command::Previous => {
                if self.playing.is_some() && self.position > RESTART_THRESHOLD_SECS {
                    self.seek(0.0, None);
                } else if self.queue.previous().is_some() {
                    self.switch_track();
                } else {
                    self.seek(0.0, None);
                }
            }
            Command::Jump(entry) => {
                if self.queue.jump_to(entry).is_some() {
                    self.switch_track();
                }
            }
            Command::Remove(entry) => {
                if self.queue.current().is_some_and(|i| i.entry == entry) {
                    self.queue.remove(entry);
                    self.leave_current(Outcome::Skipped);
                    self.failures = 0;
                    self.after_edit();
                    if self.queue.current().is_some() {
                        self.start_current(0.0, self.want_paused);
                    } else {
                        self.stop_playback();
                    }
                } else if self.queue.position_of(entry).is_some() {
                    self.manual_edit(|q| {
                        q.remove(entry);
                    });
                }
            }
            Command::Move { from, to } => {
                if from < self.queue.items().len() && to < self.queue.items().len() {
                    self.manual_edit(|q| {
                        q.move_item(from, to);
                    });
                }
            }
            Command::Clear => self.manual_edit(Queue::clear),
            Command::UndoQueueEdit(token) => self.undo_queue_edit(token),
            Command::ResumeSession(token) => {
                if self.session.resume.is_some_and(|(id, _)| id == token)
                    && self.want_paused
                    && !self.is_playing
                {
                    self.set_paused(false);
                }
            }
            Command::ToggleShuffle => {
                self.on_command(Command::SetShuffle(!self.queue.is_shuffled()));
            }
            Command::CycleRepeat => {
                let repeat = match self.queue.repeat() {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                };
                self.on_command(Command::SetRepeat(repeat));
            }
            Command::SetShuffle(on) => {
                if on != self.queue.is_shuffled() {
                    self.discard_undo();
                }
                if on {
                    self.queue.shuffle();
                } else {
                    self.queue.unshuffle();
                }
                self.after_edit();
            }
            Command::SetDiscoverySignals(signals) => self.queue.set_discovery_signals(signals),
            Command::SetShuffleMode(mode) => {
                if self.queue.shuffle_mode() != mode {
                    self.discard_undo();
                    self.deps.shuffle_mode = mode;
                    self.queue.set_shuffle_mode(mode);
                    if self.queue.is_shuffled() {
                        self.queue.unshuffle();
                        self.queue.shuffle();
                    }
                    self.after_edit();
                }
            }
            Command::SetRepeat(repeat) => {
                if self.queue.repeat() != repeat {
                    self.discard_undo();
                }
                self.queue.set_repeat(repeat);
                self.after_edit();
            }
            Command::SetSleepTimer(timer) => self.set_sleep_timer(timer),
            Command::SetTrackFade(on) => {
                self.transitions.fade = on;
                self.transitions.fade_in &= on;
                self.report_options();
            }
            Command::ResetPlaybackOptions => {
                self.session.undo = None;
                self.session.resume = None;
                self.session.restoring = None;
                self.transitions.fade = false;
                self.transitions.fade_in = false;
                self.set_sleep_timer(SleepTimer::Off);
            }
            Command::TogglePause => self.set_paused(!self.want_paused),
            Command::SetPaused(paused) => self.set_paused(paused),
            Command::Seek(secs) => self.seek(secs, None),
            Command::SeekEntry { entry, seconds } => self.seek(seconds, Some(entry)),
            Command::Shutdown(_) | Command::Sync(_) => unreachable!("handled in run"),
        }
    }

    fn replace_queue(
        &mut self,
        tracks: Vec<Track>,
        start: usize,
        start_secs: f64,
        force_radio: bool,
    ) {
        self.leave_current(Outcome::Skipped);
        self.failures = 0;
        self.queue_generation += 1;
        self.queue.play_now(tracks, start);
        self.forced_radio = if force_radio {
            self.queue.radio_seed().map(str::to_owned)
        } else {
            None
        };
        self.after_edit();
        self.start_current(start_secs, false);
    }

    /// The queue's current entry changed by user action: load it from the start.
    fn switch_track(&mut self) {
        self.leave_current(Outcome::Skipped);
        self.failures = 0;
        self.after_edit();
        self.start_current(0.0, false);
    }

    fn after_edit(&mut self) {
        self.emit_queue();
        self.dirty = true;
        self.prefetch();
        self.maybe_fetch_radio();
    }

    fn on_tick(&mut self) {
        if self.last_save.elapsed() >= SAVE_DEBOUNCE
            && (self.dirty
                || (self.is_playing && self.last_save.elapsed() >= POSITION_SAVE_INTERVAL))
        {
            self.save();
        }
    }

    fn save(&mut self) {
        self.deps.store.save(&self.queue.snapshot(self.position));
        self.dirty = false;
        self.last_save = tokio::time::Instant::now();
    }

    fn restore(&mut self) {
        let Some(snapshot) = self.deps.store.load() else {
            self.emit(PlaybackEvent::Notice(Notice::NothingToRestore));
            return;
        };
        let position = snapshot.position_s;
        match Queue::restore(snapshot, self.deps.seed) {
            Ok(queue) => {
                self.reset_playback();
                self.queue_generation += 1;
                self.forced_radio = None;
                self.failures = 0;
                let signals = self.queue.discovery_signals();
                self.queue = queue;
                self.queue.set_discovery_signals(signals);
                self.queue.set_shuffle_mode(self.deps.shuffle_mode);
                self.position = position;
                self.after_edit();
                if self.queue.current().is_some() {
                    self.start_current(position, true);
                    self.session.restoring = Some(position);
                } else {
                    self.emit(PlaybackEvent::Notice(Notice::NothingToRestore));
                }
            }
            Err(e) => self.emit(PlaybackEvent::Notice(Notice::RestoreFailed {
                reason: redact(&e.to_string()).into_owned(),
            })),
        }
    }

    fn maybe_fetch_radio(&mut self) {
        if self.dj_on || self.radio_inflight {
            return;
        }
        let seed = if let Some(seed) = self.forced_radio.take() {
            self.dead_seeds.remove(&seed);
            seed
        } else {
            if !self.deps.autoplay || !self.queue.needs_radio() {
                return;
            }
            let Some(seed) = self.queue.radio_seed() else {
                return;
            };
            if self.dead_seeds.contains(seed) {
                return;
            }
            seed.to_owned()
        };
        self.radio_inflight = true;
        let generation = self.queue_generation;
        let radio = self.deps.radio.clone();
        let tx = self.internal.clone();
        self.tasks.spawn(async move {
            let result = radio.up_next(&seed).await;
            let _ = tx.send(Internal::Radio {
                generation,
                seed,
                result,
            });
        });
    }

    fn set_paused(&mut self, paused: bool) {
        if !paused {
            self.discard_resume();
        }
        self.want_paused = paused;
        if self.playing.is_some() {
            match self.deps.engine.set_paused(paused) {
                Ok(()) => {}
                Err(e) => self.engine_error("pause", &e),
            }
        } else if !paused && !self.loading && self.queue.current().is_some() {
            self.failures = 0;
            self.start_current(self.position, false);
        }
    }

    fn seek(&mut self, secs: f64, entry: Option<u64>) {
        let Some(playing) = &self.playing else { return };
        if !secs.is_finite() || secs < 0.0 {
            return;
        }
        let result = if let Some(entry) = entry {
            if !playing.started
                || playing.entry != entry
                || self.queue.current().map(|item| item.entry) != Some(entry)
            {
                return;
            }
            self.deps.engine.seek_entry(playing.player_id, secs)
        } else {
            self.deps.engine.seek(secs).map(|()| true)
        };
        match result {
            Ok(true) => {
                self.discard_resume();
                self.transitions.fade_in = false;
                self.transitions.seeking = true;
            }
            Ok(false) => {}
            Err(e) => self.engine_error("seek", &e),
        }
    }

    fn start_current(&mut self, start_secs: f64, paused: bool) {
        self.want_paused = paused;
        self.request_load(start_secs, false);
    }

    /// Resolves the queue's current track and loads it. `recovering` reloads the
    /// same play after a playback error (no `TrackChanged`, uses `recover`).
    fn request_load(&mut self, start_secs: f64, recovering: bool) {
        self.drop_prepared();
        self.prefetch_ticket += 1;
        self.load_ticket += 1;
        let Some(item) = self.queue.current().cloned() else {
            self.stop_playback();
            return;
        };
        self.loading = true;
        self.play_tracker.state(PlaybackState::Loading);
        self.is_playing = false;
        if recovering {
            self.discard_resume();
            self.reset_track_fade();
            if let Some(p) = self.playing.take() {
                self.retire(p.player_id, RetiredKind::Load);
                self.recovering_play = Some(p);
            }
        } else {
            self.leave_current(Outcome::Stopped);
        }
        if !recovering {
            self.position = start_secs;
            self.dirty = true;
            self.emit(PlaybackEvent::TrackChanged(Some(item.clone())));
        }
        self.emit(PlaybackEvent::State(PlaybackStatus::Loading));
        let use_recover = self.needs_recover.contains(&item.entry) || recovering;
        let ticket = self.load_ticket;
        let streams = self.deps.streams.clone();
        let tx = self.internal.clone();
        self.tasks.spawn(async move {
            let video_id = item.track.video_id;
            let result = if use_recover {
                streams.recover(&video_id).await
            } else {
                streams.resolve(&video_id).await
            };
            let _ = tx.send(Internal::Loaded {
                ticket,
                entry: item.entry,
                start_secs,
                recovered: use_recover,
                result,
            });
        });
    }

    fn recover_current(&mut self) {
        if let Some(p) = &self.playing {
            self.needs_recover.insert(p.entry);
            self.request_load(self.position, true);
        }
    }

    /// Prepares the next entry in the player (gapless), replacing a stale one.
    fn prefetch(&mut self) {
        self.prefetch_ticket += 1;
        if self.transitions.at_end() {
            self.drop_prepared();
            return;
        }
        if self.playing.is_none() {
            return;
        }
        let Some(next) = self.queue.peek_next().cloned() else {
            self.drop_prepared();
            return;
        };
        if self
            .prepared
            .as_ref()
            .is_some_and(|p| p.entry == next.entry)
        {
            return;
        }
        self.drop_prepared();
        if self.prepared.is_some() {
            return;
        }
        let use_recover = self.needs_recover.contains(&next.entry);
        let ticket = self.prefetch_ticket;
        let streams = self.deps.streams.clone();
        let tx = self.internal.clone();
        self.tasks.spawn(async move {
            let id = next.track.video_id;
            let result = if use_recover {
                streams.recover(&id).await
            } else {
                streams.resolve(&id).await
            };
            let _ = tx.send(Internal::Prefetched {
                ticket,
                entry: next.entry,
                recovered: use_recover,
                result,
            });
        });
    }

    fn engine_error(&self, context: &'static str, message: &str) {
        self.emit(PlaybackEvent::Notice(Notice::Error {
            context,
            message: redact(message).into_owned(),
        }));
    }

    fn drop_prepared(&mut self) {
        if self.prepared.is_some() {
            match self.deps.engine.clear_next() {
                Ok(()) => self.retire_prepared(),
                Err(e) => self.engine_error("clear_next", &e),
            }
        }
    }

    fn on_internal(&mut self, message: Internal) {
        match message {
            Internal::Radio {
                generation,
                seed,
                result,
            } => {
                self.radio_inflight = false;
                if self.dj_on || generation != self.queue_generation {
                    self.maybe_fetch_radio();
                    return;
                }
                match result {
                    Ok(tracks) => {
                        if self.queue.append_suggestions(tracks) == 0 {
                            self.dead_seeds.insert(seed);
                        } else {
                            self.after_edit();
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %redact(&e), "radio unavailable");
                        self.dead_seeds.insert(seed);
                        self.emit(PlaybackEvent::Notice(Notice::RadioUnavailable));
                    }
                }
            }
            Internal::PreparedTimeout { player_id } => {
                if self
                    .playing
                    .as_ref()
                    .is_some_and(|p| p.player_id == player_id)
                {
                    self.drop_prepared();
                    self.advance_natural();
                }
            }
            Internal::Loaded {
                ticket,
                entry,
                start_secs,
                recovered,
                result,
            } => {
                if ticket != self.load_ticket {
                    return;
                }
                self.loading = false;
                match result {
                    Ok(stream) => {
                        match self.deps.engine.load(&stream, start_secs, self.want_paused) {
                            Ok(player_id) => {
                                self.transitions.duration = stream.duration_s;
                                if recovered {
                                    self.needs_recover.remove(&entry);
                                }
                                let reported =
                                    self.recovering_play.take().is_some_and(|p| p.reported);
                                self.retire_prepared(); // load replaces the entire player playlist.
                                self.playing = Some(Playing {
                                    video_id: self
                                        .queue
                                        .current()
                                        .expect("current load")
                                        .track
                                        .video_id
                                        .clone(),
                                    reported,
                                    entry,
                                    player_id,
                                    recovered,
                                    started: false,
                                });
                                self.position = start_secs;
                                if self.want_paused {
                                    self.emit(PlaybackEvent::State(PlaybackStatus::Paused));
                                }
                                self.prefetch();
                            }
                            Err(e) => {
                                self.engine_error("load", &e);
                                self.fail_current(entry, format!("player: {}", redact(&e)));
                            }
                        }
                    }
                    Err(ResolveError::AuthExpired(_)) => {
                        self.emit(PlaybackEvent::Notice(Notice::SignedOut));
                        self.stop_playback();
                    }
                    Err(e) => self.fail_current(entry, redact(&e.to_string()).into_owned()),
                }
            }
            Internal::Prefetched {
                ticket,
                entry,
                recovered,
                result,
            } => {
                if ticket != self.prefetch_ticket
                    || self.playing.is_none()
                    || self.queue.peek_next().map(|i| i.entry) != Some(entry)
                {
                    return;
                }
                match result {
                    Ok(stream) => match self.deps.engine.set_next(&stream) {
                        Ok(player_id) => {
                            if recovered {
                                self.needs_recover.remove(&entry);
                            }
                            self.prepared = Some(Prepared {
                                entry,
                                player_id,
                                recovered,
                            });
                        }
                        Err(e) => self.engine_error("set_next", &e),
                    },
                    Err(ResolveError::AuthExpired(_)) => {
                        self.emit(PlaybackEvent::Notice(Notice::SignedOut));
                        self.stop_playback();
                    }
                    Err(e) => {
                        tracing::debug!(error = %redact(&e.to_string()), "prefetch failed; resolving when reached");
                    }
                }
            }
        }
    }

    fn on_player(&mut self, event: PlayerEvent) {
        match event {
            PlayerEvent::TrackStarted { entry_id } => self.on_track_started(entry_id),
            PlayerEvent::Ended { reason, entry_id } => self.on_ended(reason, entry_id),
            PlayerEvent::State(state) => self.on_state(state),
            PlayerEvent::Position { secs } => {
                if self.playing.as_ref().is_some_and(|p| p.started)
                    && secs.is_finite()
                    && secs >= 0.0
                {
                    self.play_tracker.position(secs);
                    self.transitions.seeking = false;
                    self.position = secs;
                    self.emit(PlaybackEvent::Position { secs });
                }
            }
            PlayerEvent::Duration { secs } => {
                if self.playing.as_ref().is_some_and(|p| p.started) && secs.is_finite() && secs > 0.
                {
                    self.transitions.duration = Some(secs);
                }
                self.emit(PlaybackEvent::Duration { secs });
            }
            PlayerEvent::Seeked => self.emit(PlaybackEvent::Seeked),
            PlayerEvent::Volume(v) => {
                self.volume = Some(v);
                self.emit(PlaybackEvent::Volume(v));
            }
            PlayerEvent::Mute(m) => {
                self.muted = Some(m);
                self.emit(PlaybackEvent::Mute(m));
            }
            PlayerEvent::AudioStudioFailed(failed) => {
                self.emit(PlaybackEvent::AudioStudioFailed(failed))
            }
        }
    }

    /// The player moved on to the prefetched entry by itself (gapless).
    fn on_track_started(&mut self, player_id: i64) {
        if let Some(p) = self.playing.as_mut().filter(|p| p.player_id == player_id) {
            p.started = true;
            return;
        }
        if self.prepared.as_ref().is_some_and(|p| {
            p.player_id == player_id
                && (self.playing.is_none()
                    || self.transitions.at_end()
                    || self.queue.peek_next().map(|i| i.entry) != Some(p.entry))
        }) {
            self.retire_prepared();
        }
        let Some(prepared) = self.prepared.take_if(|p| p.player_id == player_id) else {
            if let Some((_, RetiredKind::Prepared(owner))) =
                self.retired.iter().find(|(id, _)| *id == player_id)
            {
                self.on_stale_prepared_start(*owner);
            }
            return; // Retired loads and unknown ids cannot change the current play.
        };
        self.leave_current(Outcome::Completed);
        let landed = self.queue.advance(Advance::Natural).is_some();
        let Some(item) = self.queue.current().filter(|_| landed).cloned() else {
            self.stop_playback();
            return;
        };
        self.playing = Some(Playing {
            video_id: item.track.video_id.clone(),
            reported: false,
            entry: item.entry,
            player_id,
            recovered: prepared.recovered,
            started: true,
        });
        self.position = 0.0;
        self.transitions.fade_in = self.transitions.fade;
        self.emit(PlaybackEvent::TrackChanged(Some(item)));
        self.after_edit();
    }

    fn on_stale_prepared_start(&mut self, owner: Option<i64>) {
        let Some(play) = &self.playing else {
            // Stop the orphaned native start without invalidating a pending recovery.
            if let Err(e) = self.deps.engine.stop() {
                self.engine_error("stop", &e);
            }
            return;
        };
        if owner == Some(play.player_id) && !self.transitions.at_end() {
            self.reset_playback();
            self.advance_natural();
        }
    }

    fn on_ended(&mut self, reason: EndReason, player_id: i64) {
        if self.playing.as_ref().map(|p| p.player_id) != Some(player_id) {
            // The prefetched entry failed before it started: never reuse its URL.
            if matches!(reason, EndReason::Error(_))
                && let Some(p) = self.prepared.as_ref().filter(|p| p.player_id == player_id)
            {
                self.needs_recover.insert(p.entry);
                self.retire_prepared();
            }
            return;
        }
        match reason {
            EndReason::Eof => {
                if self.transitions.at_end() {
                    self.pause_at_end();
                    return;
                }
                self.play_tracker.finish(Outcome::Completed);
                if self.prepared.is_some() {
                    let tx = self.internal.clone();
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
                    self.tasks.spawn(async move {
                        tokio::time::sleep_until(deadline).await;
                        let _ = tx.send(Internal::PreparedTimeout { player_id });
                    });
                    return;
                }
                self.advance_natural();
            }
            EndReason::Error(message) => {
                let (entry, recovered) = self
                    .playing
                    .as_ref()
                    .map(|p| (p.entry, p.recovered))
                    .expect("checked above");
                if recovered {
                    self.fail_current(entry, redact(&message).into_owned());
                } else {
                    self.recover_current();
                }
            }
            EndReason::Stopped => {
                self.discard_resume();
                self.play_tracker.finish(Outcome::Stopped);
            }
        }
    }

    fn advance_natural(&mut self) {
        if self.transitions.at_end() {
            self.pause_at_end();
            return;
        }
        self.leave_current(Outcome::Completed);
        if self.queue.advance(Advance::Natural).is_some() {
            self.after_edit();
            self.start_current(0.0, self.want_paused);
            self.transitions.fade_in = self.transitions.fade;
        } else {
            self.stop_playback();
        }
    }

    fn on_state(&mut self, state: PlaybackState) {
        if !self.playing.as_ref().is_some_and(|p| p.started) {
            return;
        }
        self.play_tracker.state(state);
        self.is_playing = state == PlaybackState::Playing;
        let status = match state {
            PlaybackState::Idle => return, // the controller reports Stopped itself
            PlaybackState::Loading => PlaybackStatus::Loading,
            PlaybackState::Playing => {
                self.discard_resume();
                self.failures = 0;
                if let Some(p) = self.playing.as_mut().filter(|p| !p.reported) {
                    p.reported = true;
                    if let Some(item) = self.queue.current() {
                        self.play_tracker.start(item, self.position);
                    }
                    if let Some(tx) = &self.history_tx {
                        let _ = tx.send((p.video_id.clone(), HistoryReport::Playback));
                    }
                }
                PlaybackStatus::Playing
            }
            PlaybackState::Paused => {
                if self.want_paused
                    && let Some(position) = self.session.restoring.take()
                {
                    self.session.resume = Some((self.load_ticket, position));
                    self.report_options();
                }
                PlaybackStatus::Paused
            }
            PlaybackState::Buffering => PlaybackStatus::Buffering,
        };
        self.emit(PlaybackEvent::State(status));
    }

    /// Skips a track that can't be played; stops after too many in a row (spec §8).
    fn fail_current(&mut self, entry: u64, reason: String) {
        self.leave_current(Outcome::Error);
        self.loading = false;
        let video_id = self
            .queue
            .position_of(entry)
            .map(|i| self.queue.items()[i].track.video_id.clone())
            .unwrap_or_default();
        let title = self
            .queue
            .position_of(entry)
            .map(|i| self.queue.items()[i].track.title.clone())
            .unwrap_or_default();
        tracing::warn!(reason = %reason, "skipping a track that can't be played");
        self.emit(PlaybackEvent::Notice(Notice::Skipped {
            video_id,
            title,
            reason,
        }));
        self.failures += 1;
        if self.failures >= MAX_CONSECUTIVE_FAILURES {
            self.failures = 0;
            self.load_ticket += 1;
            self.prefetch_ticket += 1;
            self.loading = false;
            self.drop_prepared();
            self.queue.advance(Advance::Skip);
            self.position = 0.0;
            self.want_paused = true;
            self.emit_queue();
            self.dirty = true;
            if let Err(e) = self.deps.engine.set_paused(true) {
                self.engine_error("pause", &e);
            }
            self.emit(PlaybackEvent::Notice(Notice::PausedAfterFailures));
            self.emit(PlaybackEvent::State(PlaybackStatus::Paused));
            return;
        }
        if self.queue.current().map(|i| i.entry) != Some(entry) {
            return; // the user already moved on
        }
        if self.queue.advance(Advance::Skip).is_some() {
            self.after_edit();
            self.start_current(0.0, self.want_paused);
        } else {
            self.stop_playback();
        }
    }

    /// Finalize a logical play, including one whose recovery is still pending.
    fn leave_current(&mut self, outcome: Outcome) {
        self.discard_undo();
        self.discard_resume();
        self.reset_track_fade();
        if self.transitions.at_end() {
            self.transitions.sleep = SleepTimer::Off;
            self.report_options();
        }
        self.play_tracker.finish(outcome);
        self.is_playing = false;
        if let Some(p) = self.playing.take().or_else(|| self.recovering_play.take()) {
            self.retire(p.player_id, RetiredKind::Load);
            if p.reported
                && self.position >= MIN_WATCH_SECS
                && let Some(tx) = &self.history_tx
            {
                let _ = tx.send((
                    p.video_id,
                    HistoryReport::WatchTime {
                        position_s: self.position,
                    },
                ));
            }
        }
    }

    fn retire_prepared(&mut self) {
        if let Some(p) = self.prepared.take() {
            let owner = self
                .playing
                .as_ref()
                .filter(|_| !self.transitions.at_end())
                .map(|p| p.player_id);
            self.retire(p.player_id, RetiredKind::Prepared(owner));
        }
    }

    fn retire(&mut self, player_id: i64, kind: RetiredKind) {
        if self.retired.len() == RETIRED_PLAYER_IDS {
            self.retired.pop_front();
        }
        self.retired.push_back((player_id, kind));
    }

    fn stop_playback(&mut self) {
        self.reset_playback();
        self.emit(PlaybackEvent::State(PlaybackStatus::Stopped));
    }

    fn reset_playback(&mut self) {
        self.load_ticket += 1;
        self.prefetch_ticket += 1;
        self.leave_current(Outcome::Stopped);
        self.loading = false;
        self.retire_prepared();
        if let Err(e) = self.deps.engine.stop() {
            self.engine_error("stop", &e);
        }
    }

    async fn shutdown(&mut self) {
        self.stop_playback();
        self.save();
        self.history_tx.take();
        let drained = tokio::time::timeout(SHUTDOWN_DRAIN, async {
            while self.tasks.join_next().await.is_some() {}
        })
        .await;
        if drained.is_err() {
            tracing::warn!("in-flight playback work did not finish before shutdown");
            self.tasks.abort_all();
            // Finish cancellation before callers wait for detached source workers.
            while self.tasks.join_next().await.is_some() {}
        }
    }
}

#[cfg(test)]
mod tests;
