use super::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use ytm_core::models::StreamSourceKind;

pub(super) fn t(id: &str) -> Track {
    Track {
        video_id: id.into(),
        title: format!("Title {id}"),
        artists: vec![],
        album: None,
        duration_s: Some(200),
        thumbnail: None,
    }
}

pub(super) fn url(id: &str) -> String {
    format!("https://fake.invalid/{id}")
}

pub(super) fn recovered_url(id: &str) -> String {
    format!("https://fake.invalid/{id}?recovered")
}

fn stream(url: String) -> ResolvedStream {
    ResolvedStream {
        url,
        itag: 774,
        mime: "audio/webm".into(),
        codec: None,
        bitrate: None,
        expires_at: None,
        loudness_db: None,
        duration_s: Some(200.0),
        headers: Default::default(),
        source: StreamSourceKind::Bridge,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Call {
    Load {
        url: String,
        start: f64,
        paused: bool,
        id: i64,
    },
    SetNext {
        url: String,
        id: i64,
    },
    ClearNext,
    Paused(bool),
    Fade(i64, f64),
    Seek(f64),
    Stop,
}

pub(super) struct FakeEngine {
    calls: Mutex<Vec<Call>>,
    ids: AtomicI64,
    playing: AtomicI64,
    errors: Mutex<HashMap<&'static str, VecDeque<String>>>,
    tx: broadcast::Sender<PlayerEvent>,
    /// What a property read returns now (`None` = the read fails).
    audio: Mutex<(Option<f64>, Option<bool>)>,
}

impl FakeEngine {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            ids: AtomicI64::new(0),
            playing: AtomicI64::new(0),
            errors: Mutex::default(),
            tx: broadcast::channel(64).0,
            audio: Mutex::default(),
        })
    }
    pub(super) fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
    pub(super) fn emit(&self, e: PlayerEvent) {
        if let PlayerEvent::TrackStarted { entry_id } = e {
            self.playing.store(entry_id, Ordering::SeqCst);
        }
        self.tx.send(e).unwrap();
    }
    fn fail(&self, context: &'static str) {
        self.errors
            .lock()
            .unwrap()
            .entry(context)
            .or_default()
            .push_back("synthetic engine failure".into());
    }
    fn result(&self, context: &'static str) -> Result<(), String> {
        match self
            .errors
            .lock()
            .unwrap()
            .get_mut(context)
            .and_then(VecDeque::pop_front)
        {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    fn push(&self, c: Call) {
        self.calls.lock().unwrap().push(c);
    }
    fn next_id(&self) -> i64 {
        self.ids.fetch_add(1, Ordering::SeqCst) + 1
    }
    /// Player entry id of the latest load/set_next of `url`.
    pub(super) fn id_of(&self, url: &str) -> Option<i64> {
        self.calls().iter().rev().find_map(|c| match c {
            Call::Load { url: u, id, .. } | Call::SetNext { url: u, id } if u == url => Some(*id),
            _ => None,
        })
    }
}

impl Engine for FakeEngine {
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.tx.subscribe()
    }
    fn load(&self, s: &ResolvedStream, start: f64, paused: bool) -> Result<i64, String> {
        self.result("load")?;
        let id = self.next_id();
        self.push(Call::Load {
            url: s.url.clone(),
            start,
            paused,
            id,
        });
        Ok(id)
    }
    fn set_next(&self, s: &ResolvedStream) -> Result<i64, String> {
        self.result("set_next")?;
        let id = self.next_id();
        self.push(Call::SetNext {
            url: s.url.clone(),
            id,
        });
        Ok(id)
    }
    fn clear_next(&self) -> Result<(), String> {
        self.push(Call::ClearNext);
        self.result("clear_next")
    }
    fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.push(Call::Paused(paused));
        self.result("pause")
    }
    fn set_fade(&self, entry: i64, amplitude: f64) -> Result<(), String> {
        self.push(Call::Fade(entry, amplitude));
        self.result("fade")
    }
    fn seek(&self, secs: f64) -> Result<(), String> {
        self.push(Call::Seek(secs));
        self.result("seek")
    }
    fn seek_entry(&self, entry: i64, secs: f64) -> Result<bool, String> {
        if self.playing.load(Ordering::SeqCst) != entry {
            return Ok(false);
        }
        self.seek(secs).map(|()| true)
    }
    fn stop(&self) -> Result<(), String> {
        self.push(Call::Stop);
        self.result("stop")
    }
    fn audio(&self) -> (Option<f64>, Option<bool>) {
        *self.audio.lock().unwrap()
    }
}

/// Default: every id resolves to `url(id)` and recovers to `recovered_url(id)`.
#[derive(Default)]
pub(super) struct FakeStreams {
    scripted: Mutex<HashMap<String, VecDeque<ResolveError>>>,
    gates: Mutex<HashMap<String, watch::Receiver<bool>>>,
    resolves: Mutex<Vec<String>>,
    recovers: Mutex<Vec<String>>,
    completed: AtomicI64,
}

impl FakeStreams {
    /// The next calls for `id` (resolve or recover) fail with these errors, in order.
    pub(super) fn fail(&self, id: &str, errors: Vec<ResolveError>) {
        self.scripted
            .lock()
            .unwrap()
            .insert(id.into(), errors.into());
    }
    /// Calls for `id` wait until the returned sender sends `true`.
    pub(super) fn gate(&self, id: &str) -> watch::Sender<bool> {
        let (tx, rx) = watch::channel(false);
        self.gates.lock().unwrap().insert(id.into(), rx);
        tx
    }
    pub(super) fn resolves(&self, id: &str) -> usize {
        self.resolves
            .lock()
            .unwrap()
            .iter()
            .filter(|x| *x == id)
            .count()
    }
    pub(super) fn recovers(&self, id: &str) -> usize {
        self.recovers
            .lock()
            .unwrap()
            .iter()
            .filter(|x| *x == id)
            .count()
    }
    async fn answer(&self, id: &str, url: String) -> Result<ResolvedStream, ResolveError> {
        let gate = self.gates.lock().unwrap().get(id).cloned();
        if let Some(mut gate) = gate {
            let _ = gate.wait_for(|open| *open).await;
        }
        let scripted = self
            .scripted
            .lock()
            .unwrap()
            .get_mut(id)
            .and_then(VecDeque::pop_front);
        self.completed.fetch_add(1, Ordering::SeqCst);
        match scripted {
            Some(e) => Err(e),
            None => Ok(stream(url)),
        }
    }
}

impl Streams for FakeStreams {
    fn resolve(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, ResolveError>> + Send {
        self.resolves.lock().unwrap().push(id.into());
        self.answer(id, url(id))
    }
    fn recover(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, ResolveError>> + Send {
        self.recovers.lock().unwrap().push(id.into());
        self.answer(id, recovered_url(id))
    }
}

#[derive(Default)]
pub(super) struct FakeRadio {
    pub(super) answers: Mutex<HashMap<String, Result<Vec<Track>, String>>>,
    pub(super) calls: Mutex<Vec<String>>,
    gates: Mutex<HashMap<String, watch::Receiver<bool>>>,
}

impl FakeRadio {
    fn gate(&self, id: &str) -> watch::Sender<bool> {
        let (tx, rx) = watch::channel(false);
        self.gates.lock().unwrap().insert(id.into(), rx);
        tx
    }
}

impl Radio for FakeRadio {
    fn up_next(&self, id: &str) -> impl Future<Output = Result<Vec<Track>, String>> + Send {
        self.calls.lock().unwrap().push(id.into());
        let answer = self
            .answers
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_else(|| Ok(vec![]));
        let gate = self.gates.lock().unwrap().get(id).cloned();
        async move {
            if let Some(mut gate) = gate {
                let _ = gate.wait_for(|open| *open).await;
            }
            answer
        }
    }
}

#[derive(Default)]
pub(super) struct FakeHistory {
    pub(super) log: Mutex<Vec<(String, HistoryReport)>>,
    gate: Mutex<Option<watch::Receiver<bool>>>,
    started: AtomicI64,
}

impl History for FakeHistory {
    fn report(&self, id: &str, report: HistoryReport) -> impl Future<Output = ()> + Send {
        self.started.fetch_add(1, Ordering::SeqCst);
        let gate = self.gate.lock().unwrap().clone();
        async move {
            if let Some(mut gate) = gate {
                let _ = gate.wait_for(|open| *open).await;
            }
            self.log.lock().unwrap().push((id.into(), report));
        }
    }
}

#[derive(Default)]
pub(super) struct FakeStore {
    pub(super) saved: Mutex<Option<QueueSnapshot>>,
    pub(super) saves: AtomicI64,
}

impl QueueStore for FakeStore {
    fn load(&self) -> Option<QueueSnapshot> {
        self.saved.lock().unwrap().clone()
    }
    fn save(&self, s: &QueueSnapshot) {
        self.saves.fetch_add(1, Ordering::SeqCst);
        *self.saved.lock().unwrap() = Some(s.clone());
    }
}

#[derive(Default)]
struct FakePlayLog(Mutex<Vec<crate::play_log::PlayFact>>);
impl crate::play_log::PlayLog for FakePlayLog {
    fn emit(&self, fact: crate::play_log::PlayFact) {
        self.0.lock().unwrap().push(fact);
    }
}

pub(super) struct Harness {
    play_log: Arc<FakePlayLog>,
    pub(super) ctl: ControllerHandle,
    pub(super) engine: Arc<FakeEngine>,
    pub(super) streams: Arc<FakeStreams>,
    pub(super) radio: Arc<FakeRadio>,
    pub(super) history: Arc<FakeHistory>,
    pub(super) store: Arc<FakeStore>,
    pub(super) events: broadcast::Receiver<PlaybackEvent>,
}

pub(super) fn harness(autoplay: bool) -> Harness {
    harness_with_store(autoplay, Arc::default())
}

pub(super) fn harness_with_store(autoplay: bool, store: Arc<FakeStore>) -> Harness {
    harness_with_mode(autoplay, store, ShuffleMode::Random)
}

fn harness_with_mode(autoplay: bool, store: Arc<FakeStore>, mode: ShuffleMode) -> Harness {
    let engine = FakeEngine::new();
    let streams = Arc::new(FakeStreams::default());
    let radio = Arc::new(FakeRadio::default());
    let history = Arc::new(FakeHistory::default());
    let play_log = Arc::new(FakePlayLog::default());
    let ctl = spawn(Deps {
        play_log: play_log.clone(),
        engine: engine.clone(),
        streams: streams.clone(),
        radio: radio.clone(),
        history: history.clone(),
        store: store.clone(),
        seed: 1,
        shuffle_mode: mode,
        autoplay,
    });
    let events = ctl.subscribe();
    Harness {
        play_log,
        ctl,
        engine,
        streams,
        radio,
        history,
        store,
        events,
    }
}

impl Harness {
    pub(super) fn play(&self, ids: &[&str]) {
        self.ctl.send(Command::PlayNow {
            tracks: ids.iter().map(|id| t(id)).collect(),
            start: 0,
            start_secs: 0.0,
        });
    }
    pub(super) fn load_count(&self, id: &str) -> usize {
        self.engine
            .calls()
            .iter()
            .filter(|c| matches!(c, Call::Load { url: u, .. } if *u == url(id) || *u == recovered_url(id)))
            .count()
    }
    /// Waits for an event matching `pred`, skipping others.
    pub(super) async fn event(
        &mut self,
        mut pred: impl FnMut(&PlaybackEvent) -> bool,
    ) -> PlaybackEvent {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let e = self.events.recv().await.unwrap();
                if pred(&e) {
                    return e;
                }
            }
        })
        .await
        .expect("expected event did not arrive")
    }
}

pub(super) async fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test]
async fn snapshot_boundary_separates_old_and_new_receivers() {
    let mut h = harness(false);
    h.ctl.send(Command::Add(vec![t("a")]));
    let (reply, result) = oneshot::channel();
    h.ctl
        .send(Command::SnapshotWithBoundary { token: 42, reply });
    let mut snapshot = result.await.unwrap();
    assert_eq!(snapshot.queue.items.len(), 1);
    let mut pre_queue = false;
    loop {
        match h.events.try_recv().unwrap() {
            PlaybackEvent::SnapshotBoundary(42) => break,
            PlaybackEvent::QueueChanged(q) => {
                assert_eq!(q.items.len(), 1);
                pre_queue = true;
            }
            _ => {}
        }
    }
    assert!(pre_queue);
    let options = snapshot.events.try_recv().unwrap();
    assert!(matches!(
        options,
        PlaybackEvent::PlaybackOptions { undo: Some(1), .. }
    ));
    assert_eq!(h.events.try_recv().unwrap(), options);
    assert!(snapshot.events.try_recv().is_err());
    h.ctl.send(Command::Add(vec![t("b")]));
    h.ctl.sync().await;
    let event = snapshot.events.try_recv().unwrap();
    assert!(matches!(&event, PlaybackEvent::QueueChanged(q) if q.items.len() == 2));
    assert_eq!(h.events.try_recv().unwrap(), event);
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn resync_reports_the_last_volume_and_mute_to_lagged_subscribers() {
    let h = harness(false);
    h.engine.emit(PlayerEvent::Volume(30.0));
    h.engine.emit(PlayerEvent::Mute(true));
    h.ctl.sync().await;
    // A subscriber that lagged past those reports gets them again on its resync snapshot ...
    let mut snapshot = h.ctl.snapshot().await.unwrap();
    let mut next = || snapshot.events.try_recv().unwrap();
    assert_eq!(next(), PlaybackEvent::Volume(30.0));
    assert_eq!(next(), PlaybackEvent::Mute(true));
    // ... or on request (the integrations hub).
    h.ctl.send(Command::ReportAudio);
    h.ctl.sync().await;
    assert_eq!(next(), PlaybackEvent::Volume(30.0));
    assert_eq!(next(), PlaybackEvent::Mute(true));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn resync_reads_audio_the_controller_itself_missed() {
    let h = harness(false);
    h.engine.emit(PlayerEvent::Volume(30.0));
    h.engine.emit(PlayerEvent::Mute(true));
    h.ctl.sync().await;
    // The engine moved on but its events were dropped (the controller lagged past them).
    *h.engine.audio.lock().unwrap() = (Some(55.0), Some(false));
    let mut snapshot = h.ctl.snapshot().await.unwrap();
    let mut next = || snapshot.events.try_recv().unwrap();
    assert_eq!(next(), PlaybackEvent::Volume(55.0));
    assert_eq!(next(), PlaybackEvent::Mute(false));
    // A failed read falls back to the last known values (now the fresh ones).
    *h.engine.audio.lock().unwrap() = (None, None);
    h.ctl.send(Command::ReportAudio);
    h.ctl.sync().await;
    assert_eq!(next(), PlaybackEvent::Volume(55.0));
    assert_eq!(next(), PlaybackEvent::Mute(false));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn engine_overflow_re_reads_audio_after_the_retained_events() {
    let h = harness(false);
    let mut events = h.ctl.subscribe();
    // The only mute report is overwritten in the engine channel (capacity 64).
    *h.engine.audio.lock().unwrap() = (Some(20.0), Some(true));
    h.engine.emit(PlayerEvent::Mute(true));
    for _ in 0..64 {
        h.engine.emit(PlayerEvent::Volume(20.0));
    }
    h.ctl.sync().await;
    let mut last_mute = None;
    while let Ok(event) = events.try_recv() {
        if let PlaybackEvent::Mute(m) = event {
            last_mute = Some(m);
        }
    }
    assert_eq!(last_mute, Some(true), "no snapshot was requested");
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn play_now_loads_first_then_prefetches_second() {
    let h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("load + prefetch", || h.engine.calls().len() >= 2).await;
    assert_eq!(
        h.engine.calls()[..2],
        [
            Call::Load {
                url: url("a"),
                start: 0.0,
                paused: false,
                id: 1
            },
            Call::SetNext {
                url: url("b"),
                id: 2
            },
        ]
    );
}

#[tokio::test]
async fn transitions_keep_gapless_ids_and_seek_cancels_the_incoming_ramp() {
    let h = harness(false);
    h.play(&["a", "b"]);
    let a = started(&h, "a", 198.5).await;
    eventually("prefetch", || h.engine.id_of(&url("b")).is_some()).await;
    let b = h.engine.id_of(&url("b")).unwrap();
    assert!(!h.engine.calls().iter().any(|c| matches!(c, Call::Fade(..))));
    h.ctl.send(Command::SetTrackFade(true));
    h.ctl.sync().await;
    assert!(h.engine.calls().contains(&Call::Fade(a, 0.5)));
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: a,
    });
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: b });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 0.75 });
    h.ctl.sync().await;
    assert!(h.engine.calls().contains(&Call::Fade(b, 0.25)));
    assert_eq!(h.load_count("b"), 0);
    h.ctl.send(Command::Seek(10.));
    h.ctl.sync().await;
    assert_eq!(h.engine.calls().last(), Some(&Call::Fade(b, 1.)));
    h.ctl.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn transitions_sleep_deadline_is_cancellable_rearmable_and_survives_track_changes() {
    let h = harness(false);
    h.play(&["a", "b"]);
    let a = started(&h, "a", 3.).await;
    h.ctl.send(Command::SetSleepTimer(SleepTimer::Minutes(15)));
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(895)).await;
    h.ctl.sync().await;
    assert!(h.engine.calls().contains(&Call::Fade(a, 0.5)));
    h.ctl.send(Command::SetSleepTimer(SleepTimer::Off));
    h.ctl.sync().await;
    assert_eq!(h.engine.calls().last(), Some(&Call::Fade(a, 1.)));
    tokio::time::advance(Duration::from_secs(6)).await;
    h.ctl.send(Command::SetSleepTimer(SleepTimer::Minutes(30)));
    h.ctl.send(Command::Next);
    started(&h, "b", 42.).await;
    assert!(!h.engine.calls().contains(&Call::Paused(true)));
    tokio::time::advance(Duration::from_secs(1800)).await;
    h.ctl.sync().await;
    assert!(h.engine.calls().contains(&Call::Paused(true)));
    let mut snapshot = h.ctl.snapshot().await.unwrap();
    assert_eq!(
        snapshot.events.try_recv().unwrap(),
        PlaybackEvent::PlaybackOptions {
            sleep: SleepTimer::Off,
            fade: false,
            undo: None,
            resume: None,
        }
    );
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn transitions_end_timer_retires_prefetch_and_preserves_history_on_eof() {
    let h = harness(false);
    h.play(&["a", "b"]);
    let a = started(&h, "a", 195.).await;
    eventually("prefetch", || h.engine.id_of(&url("b")).is_some()).await;
    let stale = h.engine.id_of(&url("b")).unwrap();
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    h.ctl.sync().await;
    assert!(h.engine.calls().contains(&Call::ClearNext));
    assert!(h.engine.calls().contains(&Call::Fade(a, 0.5)));
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: a,
    });
    eventually("paused load", || h.load_count("b") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: stale });
    h.ctl.sync().await;
    assert_eq!(h.ctl.snapshot().await.unwrap().track.unwrap().entry, 2);
    assert_eq!(h.load_count("b"), 1);
    assert!(
        h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Load { paused: true, .. }))
    );
    h.ctl.shutdown().await;
    assert_eq!(
        *h.history.log.lock().unwrap(),
        [
            ("a".into(), HistoryReport::Playback),
            ("a".into(), HistoryReport::WatchTime { position_s: 195. }),
        ]
    );
}

#[tokio::test]
async fn transitions_retired_start_cannot_complete_a_recovering_or_recovered_play() {
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.play(&["a", "b", "c"]);
    let first = started(&h, "a", 195.).await;
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    let stale = h.engine.id_of(&url("b")).unwrap();
    let recovery = h.streams.gate("a");
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    h.ctl.sync().await;
    assert!(h.engine.calls().contains(&Call::ClearNext));
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Error("transport loss".into()),
        entry_id: first,
    });
    eventually("recovery in flight", || h.streams.recovers("a") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: stale });
    h.ctl.sync().await;
    let mut snapshot = h.ctl.snapshot().await.unwrap();
    assert_eq!(snapshot.track.unwrap().entry, 1);
    assert!(matches!(
        snapshot.events.try_recv().unwrap(),
        PlaybackEvent::PlaybackOptions {
            sleep: SleepTimer::EndOfTrack(1),
            ..
        }
    ));
    assert_eq!(h.load_count("b"), 0);
    assert!(h.engine.calls().contains(&Call::Stop));
    assert!(finishes(&h).is_empty());

    recovery.send(true).unwrap();
    eventually("recovered a", || {
        h.engine.id_of(&recovered_url("a")).is_some()
    })
    .await;
    let recovered = h.engine.id_of(&recovered_url("a")).unwrap();
    log_start(&h, recovered).await;
    let calls = h.engine.calls();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: stale });
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: first,
    });
    h.ctl.sync().await;
    assert_eq!(h.engine.calls(), calls);
    assert_eq!(h.ctl.snapshot().await.unwrap().track.unwrap().entry, 1);
    assert!(finishes(&h).is_empty());
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: recovered,
    });
    eventually("paused b", || h.load_count("b") == 1).await;
    assert_eq!(finishes(&h), [Outcome::Completed]);
    assert!(h.engine.calls().iter().any(|c| matches!(c,
        Call::Load { url: u, paused: true, .. } if u == &url("b"))));
    let mut snapshot = h.ctl.snapshot().await.unwrap();
    assert_eq!(snapshot.track.unwrap().entry, 2);
    assert!(matches!(
        snapshot.events.try_recv().unwrap(),
        PlaybackEvent::PlaybackOptions {
            sleep: SleepTimer::Off,
            ..
        }
    ));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn transitions_cancel_end_does_not_reactivate_retired_prefetch() {
    let h = harness(false);
    h.play(&["a", "b", "c"]);
    started(&h, "a", 10.).await;
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    let stale = h.engine.id_of(&url("b")).unwrap();
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    h.ctl.send(Command::SetSleepTimer(SleepTimer::Off));
    eventually("new b", || h.engine.id_of(&url("b")) != Some(stale)).await;
    let fresh = h.engine.id_of(&url("b")).unwrap();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: stale });
    h.ctl.sync().await;
    assert_eq!(h.ctl.snapshot().await.unwrap().track.unwrap().entry, 1);
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: fresh });
    h.ctl.sync().await;
    assert_eq!(h.ctl.snapshot().await.unwrap().track.unwrap().entry, 2);
    assert_eq!(h.load_count("b"), 0);
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn transitions_error_does_not_skip_sleep_pause_or_leave_stale_gain() {
    let h = harness(false);
    h.play(&["a", "b"]);
    let a = started(&h, "a", 198.5).await;
    h.ctl.send(Command::SetTrackFade(true));
    h.ctl.sync().await;
    h.engine.fail("fade");
    h.engine.emit(PlayerEvent::Position { secs: 199. });
    h.ctl.sync().await;
    assert_eq!(h.engine.calls().last(), Some(&Call::Fade(a, 1.)));
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    h.ctl.sync().await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: a,
        reason: EndReason::Eof,
    });
    eventually("paused after gain error", || {
        h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Load { paused: true, .. }))
    })
    .await;
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn transitions_cancel_reprefetch_and_reject_stale_duplicate_track_timer() {
    let h = harness(false);
    h.play(&["a", "a", "c"]);
    started(&h, "a", 195.).await;
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    h.ctl.send(Command::SetSleepTimer(SleepTimer::Off));
    eventually("prefetch again", || {
        h.engine
            .calls()
            .iter()
            .filter(|c| matches!(c, Call::SetNext { .. }))
            .count()
            >= 2
    })
    .await;
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    h.ctl.send(Command::Next);
    h.ctl
        .send(Command::SetSleepTimer(SleepTimer::EndOfTrack(1)));
    eventually("new prefetch", || h.engine.id_of(&url("c")).is_some()).await;
    let mut snapshot = h.ctl.snapshot().await.unwrap();
    assert_eq!(
        snapshot.events.try_recv().unwrap(),
        PlaybackEvent::PlaybackOptions {
            sleep: SleepTimer::Off,
            fade: false,
            undo: None,
            resume: None,
        }
    );
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn stale_native_lyric_seek_does_not_cancel_fading_or_emit_an_error() {
    let h = harness(false);
    h.play(&["a", "b"]);
    let a = started(&h, "a", 198.5).await;
    eventually("prefetch", || h.engine.id_of(&url("b")).is_some()).await;
    h.ctl.send(Command::SetTrackFade(true));
    h.ctl.sync().await;
    assert_eq!(h.engine.calls().last(), Some(&Call::Fade(a, 0.5)));
    let mut events = h.ctl.subscribe();
    // The engine has advanced, but its TrackStarted notification is still in flight.
    let b = h.engine.id_of(&url("b")).unwrap();
    h.engine.playing.store(b, Ordering::SeqCst);
    h.ctl.send(Command::SeekEntry {
        entry: 1,
        seconds: 42.,
    });
    h.ctl.sync().await;
    assert_eq!(h.engine.calls().last(), Some(&Call::Fade(a, 0.5)));
    assert!(matches!(
        events.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn lyric_seek_delayed_until_after_gapless_start_cannot_seek_the_next_entry() {
    let h = harness(false);
    // Queue entries and native playlist IDs are independent sequences.
    h.engine.ids.store(100, Ordering::SeqCst);
    h.play(&["a", "a"]);
    let first = log_loaded(&h, "a").await;
    log_start(&h, first).await;
    eventually("same video prefetched", || {
        h.engine.id_of(&url("a")) != Some(first)
    })
    .await;
    let second = h.engine.id_of(&url("a")).unwrap();
    let delayed = Command::SeekEntry {
        entry: 1,
        seconds: 42.,
    };
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: first,
    });
    h.engine
        .emit(PlayerEvent::TrackStarted { entry_id: second });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.send(Command::SeekEntry {
        entry: 1,
        seconds: 41.,
    });
    h.ctl.sync().await;
    assert_eq!(h.ctl.snapshot().await.unwrap().track.unwrap().entry, 2);
    h.ctl.send(delayed);
    h.ctl.send(Command::SeekEntry {
        entry: 2,
        seconds: 43.,
    });
    h.ctl.send(Command::Seek(44.));
    h.ctl.sync().await;
    assert!(!h.engine.calls().contains(&Call::Seek(41.)));
    assert!(!h.engine.calls().contains(&Call::Seek(42.)));
    assert!(h.engine.calls().contains(&Call::Seek(43.)));
    assert!(h.engine.calls().contains(&Call::Seek(44.)));
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn gapless_transition_advances_and_prefetches_following() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: 1,
    });
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: 2 });
    h.event(|e| matches!(e, PlaybackEvent::TrackChanged(Some(i)) if i.track.video_id == "b"))
        .await;
    eventually("prefetch c", || h.engine.id_of(&url("c")).is_some()).await;
    h.ctl.sync().await;
    assert_eq!(h.load_count("b"), 0, "b played gaplessly, never loaded");
}

#[tokio::test]
async fn eof_without_prepared_next_loads_next() {
    let h = harness(false);
    h.streams
        .fail("b", vec![ResolveError::Failed("prefetch blip".into())]);
    h.play(&["a", "b"]);
    eventually("prefetch attempt", || h.streams.resolves("b") == 1).await;
    h.ctl.sync().await;
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: 1,
    });
    eventually("load b", || h.load_count("b") == 1).await;
}

#[tokio::test]
async fn end_of_queue_stops() {
    let mut h = harness(false);
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: 1,
    });
    h.event(|e| *e == PlaybackEvent::State(PlaybackStatus::Stopped))
        .await;
}

// Review Focus 1
#[tokio::test]
async fn queue_edit_replaces_prefetched_next() {
    let mut h = harness(false);
    h.play(&["a", "b"]);
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    h.ctl.send(Command::PlayNext(vec![t("x")]));
    eventually("prefetch x", || h.engine.id_of(&url("x")).is_some()).await;
    let calls = h.engine.calls();
    let clear = calls
        .iter()
        .position(|c| *c == Call::ClearNext)
        .expect("clear_next");
    let x = calls
        .iter()
        .position(|c| matches!(c, Call::SetNext { url: u, .. } if *u == url("x")))
        .unwrap();
    assert!(clear < x, "{calls:?}");
    let x_id = h.engine.id_of(&url("x")).unwrap();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: x_id });
    h.event(|e| matches!(e, PlaybackEvent::TrackChanged(Some(i)) if i.track.video_id == "x"))
        .await;
}

#[tokio::test]
async fn stale_prepared_entry_is_ignored() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    let b_id = h.engine.id_of(&url("b")).unwrap();
    let b_entry = 2; // entries are assigned 1, 2, 3 in play_now order
    h.ctl.send(Command::Remove(b_entry));
    eventually("prefetch c", || h.engine.id_of(&url("c")).is_some()).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: b_id });
    h.ctl.sync().await;
    h.event(|e| {
        assert_ne!(*e, PlaybackEvent::State(PlaybackStatus::Stopped));
        matches!(e, PlaybackEvent::TrackChanged(Some(i)) if i.track.video_id == "c")
    })
    .await;
    h.event(|e| {
        assert_ne!(*e, PlaybackEvent::State(PlaybackStatus::Stopped));
        *e == PlaybackEvent::State(PlaybackStatus::Loading)
    })
    .await;
    eventually("repair loaded c", || h.load_count("c") == 1).await;
    h.ctl.sync().await;
    while let Ok(e) = h.events.try_recv() {
        assert_ne!(e, PlaybackEvent::State(PlaybackStatus::Stopped));
        assert!(
            !matches!(e, PlaybackEvent::TrackChanged(Some(ref i)) if i.track.video_id == "b"),
            "{e:?}"
        );
    }
}

// Review Focus 2
#[tokio::test]
async fn rapid_skips_only_load_latest() {
    let h = harness(false);
    let release_b = h.streams.gate("b");
    h.play(&["a", "b", "c"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.send(Command::Next);
    eventually("b requested", || h.streams.resolves("b") >= 1).await;
    h.ctl.send(Command::Next);
    eventually("load c", || h.load_count("c") == 1).await;
    release_b.send(true).unwrap();
    eventually("all resolves complete", || {
        h.streams.completed.load(Ordering::SeqCst) as usize
            == h.streams.resolves.lock().unwrap().len()
    })
    .await;
    h.ctl.sync().await;
    assert_eq!(h.load_count("b"), 0, "{:?}", h.engine.calls());
    assert!(
        !h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::SetNext { url: u, .. } if *u == url("b"))),
        "{:?}",
        h.engine.calls()
    );
}

#[tokio::test]
async fn mid_track_error_recovers_at_last_position() {
    let h = harness(false);
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: 1 });
    h.engine.emit(PlayerEvent::Position { secs: 42.0 });
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Error("HTTP 403".into()),
        entry_id: 1,
    });
    eventually("recovered load", || {
        h.engine.id_of(&recovered_url("a")).is_some()
    })
    .await;
    assert_eq!(h.streams.recovers("a"), 1);
    assert!(h.engine.calls().contains(&Call::Load {
        url: recovered_url("a"),
        start: 42.0,
        paused: false,
        id: h.engine.id_of(&recovered_url("a")).unwrap(),
    }));
}

#[tokio::test]
async fn second_error_on_the_same_play_skips_the_track() {
    let mut h = harness(false);
    h.play(&["a", "b"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Error("403".into()),
        entry_id: 1,
    });
    eventually("recovered", || {
        h.engine.id_of(&recovered_url("a")).is_some()
    })
    .await;
    let again = h.engine.id_of(&recovered_url("a")).unwrap();
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Error("403".into()),
        entry_id: again,
    });
    h.event(
        |e| matches!(e, PlaybackEvent::Notice(Notice::Skipped { title, .. }) if title == "Title a"),
    )
    .await;
    eventually("load b", || h.load_count("b") == 1).await;
}

// Review Focus 3
#[tokio::test]
async fn pauses_after_three_consecutive_failures() {
    let mut h = harness(false);
    for id in ["a", "b", "c"] {
        h.streams
            .fail(id, vec![ResolveError::Unplayable("region".into())]);
    }
    h.play(&["a", "b", "c", "d"]);
    h.event(|e| *e == PlaybackEvent::Notice(Notice::PausedAfterFailures))
        .await;
    assert_eq!(h.streams.resolves("d"), 0);
    h.ctl.sync().await;
    assert!(!h.engine.calls().contains(&Call::Stop));
    assert_eq!(
        h.events.recv().await.unwrap(),
        PlaybackEvent::State(PlaybackStatus::Paused)
    );
    h.ctl.send(Command::TogglePause);
    eventually("resume fourth track", || h.load_count("d") == 1).await;
}

#[tokio::test]
async fn a_good_track_resets_the_failure_count() {
    let mut h = harness(false);
    let unplayable = || ResolveError::Unplayable("x".into());
    for id in ["a", "b"] {
        h.streams.fail(id, vec![unplayable()]);
    }
    // d fails twice: once as c's prefetch, once when loaded. e fails when loaded.
    h.streams.fail("d", vec![unplayable(), unplayable()]);
    h.streams.fail("e", vec![unplayable()]);
    h.play(&["a", "b", "c", "d", "e", "f"]);
    eventually("load c", || h.load_count("c") == 1).await;
    eventually("d prefetch tried", || h.streams.resolves("d") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("c")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.sync().await;
    let c_id = h.engine.id_of(&url("c")).unwrap();
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: c_id,
    });
    // Without the reset, a + b + d would be 3 in a row and stop before f.
    eventually("load f", || h.load_count("f") == 1).await;
    h.ctl.sync().await;
    while let Ok(e) = h.events.try_recv() {
        assert_ne!(e, PlaybackEvent::Notice(Notice::PausedAfterFailures));
    }
}

#[tokio::test]
async fn auth_expired_stops_with_signed_out_notice() {
    let mut h = harness(false);
    h.streams
        .fail("a", vec![ResolveError::AuthExpired("signed out".into())]);
    h.play(&["a", "b"]);
    h.event(|e| *e == PlaybackEvent::Notice(Notice::SignedOut))
        .await;
    h.ctl.sync().await;
    assert_eq!(h.streams.resolves("b"), 0);
    assert_eq!(
        h.events.recv().await.unwrap(),
        PlaybackEvent::State(PlaybackStatus::Stopped)
    );
}

// Review Focus 4
#[tokio::test]
async fn failed_prefetch_is_recovered_not_reused() {
    let h = harness(false);
    h.play(&["a", "b"]);
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    let b_id = h.engine.id_of(&url("b")).unwrap();
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: 1,
    });
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: b_id });
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Error("HTTP 403".into()),
        entry_id: b_id,
    });
    eventually("recover b", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    assert_eq!(h.streams.recovers("b"), 1);
    assert_eq!(
        h.streams.resolves("b"),
        1,
        "only the original prefetch resolve"
    );
}

#[tokio::test]
async fn prepared_entry_error_before_start_marks_it_for_recover() {
    let h = harness(false);
    h.play(&["a", "b"]);
    eventually("prefetch b", || h.engine.id_of(&url("b")).is_some()).await;
    let b_id = h.engine.id_of(&url("b")).unwrap();
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Error("open failed".into()),
        entry_id: b_id,
    });
    h.ctl.sync().await;
    h.engine.emit(PlayerEvent::Ended {
        reason: EndReason::Eof,
        entry_id: 1,
    });
    eventually("load recovered b", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    assert_eq!(h.streams.recovers("b"), 1);
}

#[tokio::test]
async fn previous_restarts_after_three_seconds_else_goes_back() {
    let h = harness(false);
    h.ctl.send(Command::PlayNow {
        tracks: vec![t("a"), t("b")],
        start: 1,
        start_secs: 0.0,
    });
    eventually("load b", || h.load_count("b") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: 1 });
    h.engine.emit(PlayerEvent::Position { secs: 10.0 });
    h.ctl.sync().await;
    h.ctl.send(Command::Previous);
    eventually("seek 0", || h.engine.calls().contains(&Call::Seek(0.0))).await;
    h.engine.emit(PlayerEvent::Position { secs: 1.0 });
    h.ctl.sync().await;
    h.ctl.send(Command::Previous);
    eventually("load a", || h.load_count("a") == 1).await;
}

#[tokio::test]
async fn pause_toggle_and_seek_reach_the_engine() {
    let h = harness(false);
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.send(Command::TogglePause);
    h.ctl.send(Command::Seek(12.5));
    eventually("pause + seek", || {
        let c = h.engine.calls();
        c.contains(&Call::Paused(true)) && c.contains(&Call::Seek(12.5))
    })
    .await;
}

#[tokio::test]
async fn shutdown_waits_for_in_flight_resolves() {
    let h = harness(false);
    let release = h.streams.gate("a");
    h.play(&["a"]);
    eventually("resolve started", || h.streams.resolves("a") == 1).await;
    let ctl = h.ctl.clone();
    let done = tokio::spawn(async move { ctl.shutdown().await });
    eventually("shutdown stops before draining", || {
        h.engine.calls().contains(&Call::Stop)
    })
    .await;
    assert!(
        !done.is_finished(),
        "shutdown must wait for the in-flight resolve"
    );
    release.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(2), done)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn pause_during_loading_applies_latest_intent() {
    let h = harness(false);
    let release = h.streams.gate("a");
    h.play(&["a"]);
    eventually("resolve", || h.streams.resolves("a") == 1).await;
    h.ctl.send(Command::TogglePause);
    h.ctl.sync().await;
    release.send(true).unwrap();
    eventually("paused load", || h.load_count("a") == 1).await;
    assert!(matches!(
        h.engine.calls()[0],
        Call::Load { paused: true, .. }
    ));
    assert_eq!(h.streams.resolves("a"), 1);
}

#[tokio::test]
async fn stale_position_and_state_before_track_started_are_ignored() {
    let mut h = harness(false);
    h.play(&["a", "b"]);
    eventually("a", || h.load_count("a") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: 1 });
    h.engine.emit(PlayerEvent::Position { secs: 80.0 });
    h.ctl.sync().await;
    let release = h.streams.gate("b");
    h.ctl.send(Command::Next);
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    h.engine.emit(PlayerEvent::Position { secs: 90.0 });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.sync().await;
    assert!(h.events.try_recv().is_err());
    release.send(true).unwrap();
    eventually("b", || h.load_count("b") == 1).await;
    h.engine.emit(PlayerEvent::Position { secs: 95.0 });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.sync().await;
    while let Ok(e) = h.events.try_recv() {
        assert!(!matches!(
            e,
            PlaybackEvent::Position { .. } | PlaybackEvent::State(PlaybackStatus::Playing)
        ));
    }
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
        reason: EndReason::Error("fake".into()),
    });
    eventually("recovered b", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    assert!(
        h.engine.calls().iter().any(
            |c| matches!(c, Call::Load { url: u, start: 0.0, .. } if *u == recovered_url("b"))
        )
    );
}

#[tokio::test]
async fn recovered_prefetch_second_error_skips() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    h.ctl.send(Command::Add(vec![t("d")]));
    eventually("b recovered prefetch", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    let id = h.engine.id_of(&recovered_url("b")).unwrap();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: id });
    h.engine.emit(PlayerEvent::Ended {
        entry_id: id,
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    h.event(
        |e| matches!(e, PlaybackEvent::Notice(Notice::Skipped { title, .. }) if title == "Title b"),
    )
    .await;
    eventually("c loaded", || h.load_count("c") == 1).await;
    assert_eq!(h.streams.recovers("b"), 1);
}

#[tokio::test(start_paused = true)]
async fn prepared_eof_falls_back_after_one_point_five_seconds() {
    let h = harness(false);
    h.play(&["a", "b"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: 1,
        reason: EndReason::Eof,
    });
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_millis(1499)).await;
    h.ctl.sync().await;
    assert_eq!(h.load_count("b"), 0);
    tokio::time::advance(Duration::from_millis(1)).await;
    eventually("fallback b", || h.load_count("b") == 1).await;
    assert!(h.engine.calls().contains(&Call::ClearNext));
}

#[tokio::test]
async fn clear_next_failure_keeps_ownership() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    let b = h.engine.id_of(&url("b")).unwrap();
    h.engine.fail("clear_next");
    h.ctl.send(Command::PlayNext(vec![t("x")]));
    h.ctl.sync().await;
    assert!(h.engine.id_of(&url("x")).is_none());
    h.event(|e| {
        matches!(
            e,
            PlaybackEvent::Notice(Notice::Error {
                context: "clear_next",
                ..
            })
        )
    })
    .await;
    // A failure from the retained entry must still mark B for recovery.
    h.engine.emit(PlayerEvent::Ended {
        entry_id: b,
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    h.ctl.send(Command::Jump(2));
    eventually("recover owned b", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    assert_eq!(h.streams.recovers("b"), 1);
}

#[tokio::test]
async fn unknown_track_started_is_ignored() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    let calls = h.engine.calls();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: 999 });
    h.ctl.sync().await;
    assert_eq!(h.engine.calls(), calls);
    assert!(h.events.try_recv().is_err());
}

#[tokio::test]
async fn recovered_load_second_error_skips() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    h.ctl.send(Command::Next);
    eventually("recovered load", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&recovered_url("b")).unwrap(),
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    h.event(
        |e| matches!(e, PlaybackEvent::Notice(Notice::Skipped { title, .. }) if title == "Title b"),
    )
    .await;
    eventually("c", || h.load_count("c") == 1).await;
    assert_eq!(h.streams.recovers("b"), 1);
}

#[tokio::test]
async fn engine_failures_publish_error_notices() {
    let mut h = harness(false);
    h.engine.fail("load");
    h.play(&["a", "b"]);
    h.event(|e| {
        matches!(
            e,
            PlaybackEvent::Notice(Notice::Error {
                context: "load",
                ..
            })
        )
    })
    .await;
    eventually("b", || h.load_count("b") == 1).await;
    for (context, command) in [
        ("pause", Command::SetPaused(true)),
        ("seek", Command::Seek(2.0)),
    ] {
        h.engine.fail(context);
        h.ctl.send(command);
        h.ctl.sync().await;
        h.event(|e| matches!(e, PlaybackEvent::Notice(Notice::Error { context: c, .. }) if *c == context)).await;
    }
    h.engine.fail("set_next");
    h.ctl.send(Command::Add(vec![t("c")]));
    h.event(|e| {
        matches!(
            e,
            PlaybackEvent::Notice(Notice::Error {
                context: "set_next",
                ..
            })
        )
    })
    .await;
    h.engine.fail("stop");
    h.ctl.shutdown().await;
    h.event(|e| {
        matches!(
            e,
            PlaybackEvent::Notice(Notice::Error {
                context: "stop",
                ..
            })
        )
    })
    .await;
}

#[tokio::test]
async fn retained_prepared_start_during_explicit_load_does_not_skip_target() {
    let h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    let b_id = h.engine.id_of(&url("b")).unwrap();
    let release = h.streams.gate("c");
    h.engine.fail("clear_next");
    h.ctl.send(Command::Jump(3));
    h.ctl.sync().await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: b_id });
    h.ctl.sync().await;
    release.send(true).unwrap();
    eventually("explicit c loaded", || h.load_count("c") == 1).await;
    assert_eq!(h.load_count("b"), 0);
}

#[tokio::test]
async fn prefetch_auth_expiry_notifies_before_stop() {
    let mut h = harness(false);
    h.streams
        .fail("b", vec![ResolveError::AuthExpired("fake expiry".into())]);
    h.play(&["a", "b"]);
    h.event(|e| *e == PlaybackEvent::Notice(Notice::SignedOut))
        .await;
    assert_eq!(
        h.events.recv().await.unwrap(),
        PlaybackEvent::State(PlaybackStatus::Stopped)
    );
    assert!(h.engine.calls().contains(&Call::Stop));
}

#[tokio::test]
async fn error_notices_redact_engine_messages() {
    let mut h = harness(false);
    h.engine.errors.lock().unwrap().insert(
        "load",
        vec!["failed https://fake.invalid/audio?debug=fake-query".into()].into(),
    );
    h.play(&["a"]);
    let event = h
        .event(|e| {
            matches!(
                e,
                PlaybackEvent::Notice(Notice::Error {
                    context: "load",
                    ..
                })
            )
        })
        .await;
    let PlaybackEvent::Notice(Notice::Error { message, .. }) = event else {
        unreachable!()
    };
    assert!(!message.contains("fake-query"));
    let event = h
        .event(|e| matches!(e, PlaybackEvent::Notice(Notice::Skipped { .. })))
        .await;
    let PlaybackEvent::Notice(Notice::Skipped { reason, .. }) = event else {
        unreachable!()
    };
    assert!(!reason.contains("fake-query"));
}

#[tokio::test]
async fn pause_intent_survives_resolution_failure() {
    let h = harness(false);
    let release = h.streams.gate("a");
    h.streams
        .fail("a", vec![ResolveError::Failed("fake failure".into())]);
    h.play(&["a", "b"]);
    eventually("a resolving", || h.streams.resolves("a") == 1).await;
    h.ctl.send(Command::SetPaused(true));
    h.ctl.sync().await;
    release.send(true).unwrap();
    eventually("b loaded", || h.load_count("b") == 1).await;
    assert!(
        h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Load { url: u, paused: true, .. } if *u == url("b")))
    );
}

#[tokio::test]
async fn r1_late_retired_load_cannot_undo_signed_out_stop() {
    let mut h = harness(false);
    h.streams
        .fail("b", vec![ResolveError::AuthExpired("fake expiry".into())]);
    h.play(&["a", "b"]);
    h.event(|e| *e == PlaybackEvent::State(PlaybackStatus::Stopped))
        .await;
    h.ctl.sync().await;
    let old = h.engine.id_of(&url("a")).unwrap();
    let calls = h.engine.calls();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: old });
    h.ctl.sync().await;
    assert!(
        h.events.try_recv().is_err(),
        "late load must not change stopped state"
    );
    assert_eq!(h.engine.calls(), calls);
    h.ctl.shutdown().await; // Drain any erroneously spawned resolve before checking counts.
    assert_eq!(h.streams.resolves("a"), 1);
    assert_eq!(h.streams.resolves("b"), 1);
    assert_eq!(h.load_count("a"), 1);
}

#[tokio::test]
async fn r1_retired_a_start_after_explicit_b_load_does_not_advance() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    let a = h.engine.id_of(&url("a")).unwrap();
    h.ctl.send(Command::Next);
    eventually("b loaded and c prepared", || {
        h.load_count("b") == 1 && h.engine.id_of(&url("c")).is_some()
    })
    .await;
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    let calls = h.engine.calls();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: a });
    h.ctl.sync().await;
    assert_eq!(h.engine.calls(), calls);
    assert!(h.events.try_recv().is_err());
    h.ctl.send(Command::Add(vec![]));
    let e = h
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(_)))
        .await;
    let PlaybackEvent::QueueChanged(q) = e else {
        unreachable!()
    };
    assert_eq!(q.items[q.current.unwrap()].track.video_id, "b");
    assert_eq!(h.load_count("c"), 0);
}

#[tokio::test]
async fn r1_dropped_prepared_start_recovers_only_while_active() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    let old_b = h.engine.id_of(&url("b")).unwrap();
    h.ctl.send(Command::Remove(2));
    eventually("c prepared", || h.engine.id_of(&url("c")).is_some()).await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: old_b });
    h.ctl.sync().await;
    eventually("correct c loaded", || h.load_count("c") == 1).await;
    assert!(h.engine.calls().contains(&Call::Stop));
    // The same retirement cannot trigger a second advance on C's native play.
    let calls = h.engine.calls();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: old_b });
    h.ctl.sync().await;
    assert_eq!(h.engine.calls(), calls);
    assert_eq!(h.ctl.snapshot().await.unwrap().track.unwrap().entry, 3);
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&url("c")).unwrap(),
        reason: EndReason::Eof,
    });
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    let calls = h.engine.calls().len();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: old_b });
    h.ctl.sync().await;
    assert_eq!(&h.engine.calls()[calls..], &[Call::Stop]);
    assert!(h.events.try_recv().is_err());
    h.ctl.shutdown().await;
    assert_eq!(h.load_count("c"), 1);
}

#[tokio::test]
async fn r2_cancelled_recovery_keeps_failed_url_marker_for_prefetch() {
    let h = harness(false);
    h.play(&["a", "b"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
        reason: EndReason::Error("fake failure".into()),
    });
    h.ctl.sync().await;
    let release = h.streams.gate("b");
    h.ctl.send(Command::Next);
    eventually("b recovery started", || h.streams.recovers("b") == 1).await;
    h.ctl.send(Command::Jump(1));
    eventually("a reloaded", || h.load_count("a") == 2).await;
    eventually("b prefetch invoked", || {
        h.streams.recovers("b") + h.streams.resolves("b") >= 3
    })
    .await;
    h.ctl.sync().await;
    assert_eq!(
        h.streams.resolves("b"),
        1,
        "only the original prefetch may resolve"
    );
    assert_eq!(h.streams.recovers("b"), 2);
    release.send(true).unwrap();
    eventually("recovered b prepared", || {
        h.engine.id_of(&recovered_url("b")).is_some()
    })
    .await;
    h.ctl.sync().await;
    assert_eq!(
        h.load_count("b"),
        0,
        "cancelled recovery load stays cancelled"
    );
}

#[tokio::test]
async fn r1_retirement_history_evicts_old_prepared_ids() {
    let mut h = harness(false);
    h.play(&["a", "b"]);
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    let old_b = h.engine.id_of(&url("b")).unwrap();
    for count in 2..=34 {
        let previous_b = h.engine.id_of(&url("b"));
        h.ctl.send(Command::Jump(1));
        eventually("a reloaded and b prepared", || {
            h.load_count("a") == count && h.engine.id_of(&url("b")) != previous_b
        })
        .await;
        h.ctl.sync().await;
    }
    while h.events.try_recv().is_ok() {}
    let calls = h.engine.calls();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: old_b });
    h.ctl.sync().await;
    assert_eq!(
        h.engine.calls(),
        calls,
        "evicted prepared ids are unknown, not stale-gapless triggers"
    );
    assert!(h.events.try_recv().is_err());
}

#[tokio::test]
async fn r1_dropped_prepared_cannot_resume_failure_pause() {
    let mut h = harness(false);
    h.play(&["old", "next"]);
    eventually("next prepared", || h.engine.id_of(&url("next")).is_some()).await;
    let old_next = h.engine.id_of(&url("next")).unwrap();
    for id in ["a", "b", "c"] {
        h.streams
            .fail(id, vec![ResolveError::Unplayable("fake failure".into())]);
    }
    h.play(&["a", "b", "c", "d"]);
    h.event(|e| *e == PlaybackEvent::Notice(Notice::PausedAfterFailures))
        .await;
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    let calls = h.engine.calls().len();
    h.engine
        .emit(PlayerEvent::TrackStarted { entry_id: old_next });
    h.ctl.sync().await;
    assert_eq!(&h.engine.calls()[calls..], &[Call::Stop]);
    assert!(h.events.try_recv().is_err());
    h.ctl.shutdown().await;
    assert_eq!(h.streams.resolves("d"), 0);
}

#[tokio::test]
async fn autoplay_appends_radio_when_two_or_fewer_remain() {
    let mut h = harness(true);
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("b".into(), Ok(vec![t("b"), t("c"), t("d")]));
    h.play(&["a", "b"]);
    let view = h
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(v) if v.items.len() == 4))
        .await;
    let PlaybackEvent::QueueChanged(view) = view else {
        unreachable!()
    };
    let ids: Vec<_> = view
        .items
        .iter()
        .map(|i| (i.track.video_id.as_str(), i.suggested))
        .collect();
    assert_eq!(ids, [("a", false), ("b", false), ("c", true), ("d", true)]);
    assert_eq!(*h.radio.calls.lock().unwrap(), ["b"]);
}

// Review Focus 5
#[tokio::test]
async fn radio_dedupes_and_does_not_refetch_same_seed() {
    let h = harness(true);
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("a".into(), Ok(vec![t("a")]));
    h.play(&["a"]);
    eventually("radio asked", || h.radio.calls.lock().unwrap().len() == 1).await;
    for _ in 0..5 {
        h.ctl.send(Command::SetRepeat(Repeat::Off));
    }
    h.ctl.sync().await;
    assert_eq!(
        h.radio.calls.lock().unwrap().len(),
        1,
        "no refetch loop for an exhausted seed"
    );
}

#[tokio::test]
async fn radio_failure_is_noticed_once_and_not_retried() {
    let mut h = harness(true);
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("a".into(), Err("bridge down".into()));
    h.play(&["a"]);
    h.event(|e| *e == PlaybackEvent::Notice(Notice::RadioUnavailable))
        .await;
    h.ctl.send(Command::SetRepeat(Repeat::Off));
    h.ctl.sync().await;
    assert_eq!(h.radio.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn no_radio_with_repeat_all_or_autoplay_off() {
    let h = harness(false);
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.sync().await;
    assert!(h.radio.calls.lock().unwrap().is_empty());
    let h = harness(true);
    h.ctl.send(Command::SetRepeat(Repeat::All));
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.sync().await;
    assert!(h.radio.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn start_radio_replaces_queue_and_fetches_for_the_seed() {
    let mut h = harness(true);
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("s".into(), Ok(vec![t("s"), t("r1"), t("r2"), t("r3")]));
    h.play(&["a", "b", "c", "d"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.send(Command::StartRadio(t("s")));
    h.event(|e| matches!(e, PlaybackEvent::QueueChanged(v)
        if v.items.iter().map(|i| i.track.video_id.as_str()).collect::<Vec<_>>() == ["s", "r1", "r2", "r3"]))
        .await;
    eventually("load s", || h.load_count("s") == 1).await;
}

#[tokio::test]
async fn history_reports_playback_once_then_watch_time_on_skip() {
    let h = harness(false);
    h.play(&["a", "b"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("a")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::State(PlaybackState::Paused));
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("a")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 30.0 });
    h.ctl.sync().await;
    h.ctl.send(Command::Next);
    eventually("watch time", || h.history.log.lock().unwrap().len() == 2).await;
    assert_eq!(
        *h.history.log.lock().unwrap(),
        [
            ("a".to_string(), HistoryReport::Playback),
            (
                "a".to_string(),
                HistoryReport::WatchTime { position_s: 30.0 }
            ),
        ]
    );
}

#[tokio::test]
async fn unreported_or_too_short_plays_send_no_watch_time() {
    let h = harness(false);
    h.play(&["a", "b", "c"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.send(Command::Next); // a never reached Playing
    eventually("load b", || h.load_count("b") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 0.4 });
    h.ctl.sync().await;
    h.ctl.send(Command::Next);
    eventually("load c", || h.load_count("c") == 1).await;
    h.ctl.sync().await;
    h.ctl.shutdown().await;
    assert_eq!(
        *h.history.log.lock().unwrap(),
        [("b".to_string(), HistoryReport::Playback)]
    );
}

#[tokio::test(start_paused = true)]
async fn queue_is_saved_after_changes_without_stream_urls() {
    let h = harness(false);
    h.play(&["a", "b"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(3)).await;
    h.ctl.sync().await;
    let saved = h
        .store
        .saved
        .lock()
        .unwrap()
        .clone()
        .expect("snapshot saved");
    assert_eq!(saved.items.len(), 2);
    assert_eq!(saved.current, Some(0));
    let json = serde_json::to_string(&saved).unwrap();
    assert!(
        !json.contains("fake.invalid"),
        "no stream URL in the snapshot: {json}"
    );
}

#[tokio::test(start_paused = true)]
async fn position_is_saved_periodically_while_playing() {
    let h = harness(false);
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(3)).await;
    h.ctl.sync().await;
    let first = h.store.saves.load(Ordering::SeqCst);
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("a")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 50.0 });
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(16)).await;
    h.ctl.sync().await;
    assert!(h.store.saves.load(Ordering::SeqCst) > first);
    assert_eq!(
        h.store.saved.lock().unwrap().as_ref().unwrap().position_s,
        50.0
    );
}

#[tokio::test]
async fn session_undo_preserves_duplicate_ids_shuffle_position_and_allocator() {
    let h = harness(false);
    h.play(&["a", "b", "b", "d"]);
    started(&h, "a", 78.).await;
    h.ctl.send(Command::SetShuffle(true));
    let before = h.ctl.snapshot().await.unwrap().queue;
    let current = before.current.unwrap();
    assert_eq!(current, 0);
    for (index, command) in [
        Command::Move { from: 1, to: 2 },
        Command::Remove(before.items[2].entry),
        Command::Clear,
        Command::PlayNext(vec![t("n")]),
        Command::Add(vec![t("p")]),
    ]
    .into_iter()
    .enumerate()
    {
        h.ctl.send(command);
        let token = index as u64 + 1;
        // Ordinary DJ replanning changes the generation without touching the queue.
        h.ctl.send(Command::SetDj {
            on: false,
            generation: token,
        });
        let mut changed = h.ctl.snapshot().await.unwrap();
        assert_ne!(changed.queue, before);
        assert!(matches!(changed.events.try_recv().unwrap(),
            PlaybackEvent::PlaybackOptions { undo: Some(id), .. } if id == token));
        h.ctl.send(Command::UndoQueueEdit(token - 1));
        assert_eq!(h.ctl.snapshot().await.unwrap().queue, changed.queue);
        h.ctl.send(Command::UndoQueueEdit(token));
        h.ctl.send(Command::UndoQueueEdit(token));
        assert_eq!(h.ctl.snapshot().await.unwrap().queue, before);
    }
    h.ctl.send(Command::SetShuffle(false));
    h.ctl.send(Command::Add(vec![t("after")]));
    let restored = h.ctl.snapshot().await.unwrap().queue;
    assert_eq!(
        restored.items.iter().map(|i| i.entry).collect::<Vec<_>>(),
        [1, 2, 3, 4, 7]
    );
    assert_eq!(h.load_count("a"), 1);
    assert!(
        !h.engine
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Seek(_) | Call::Paused(_)))
    );
    h.ctl.shutdown().await;
    assert_eq!(
        h.store.saved.lock().unwrap().as_ref().unwrap().position_s,
        78.
    );
}

#[tokio::test]
async fn session_undo_clear_merges_radio_topup_and_rejects_replaced_tokens() {
    let h = harness(true);
    h.play(&["a", "b", "c", "d"]);
    started(&h, "a", 11.).await;
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("a".into(), Ok(vec![t("b"), t("radio")]));
    h.ctl.send(Command::Clear);
    eventually("radio top-up", || !h.radio.calls.lock().unwrap().is_empty()).await;
    h.ctl.sync().await;
    let changed = h.ctl.snapshot().await.unwrap().queue;
    assert_eq!(changed.items.len(), 3);
    h.ctl.send(Command::UndoQueueEdit(1));
    let restored = h.ctl.snapshot().await.unwrap().queue;
    assert_eq!(
        restored.items.iter().map(|i| i.entry).collect::<Vec<_>>(),
        [1, 2, 3, 4, 6]
    );
    assert!(restored.items.last().unwrap().suggested);
    h.ctl.send(Command::Remove(2));
    h.ctl.send(Command::Remove(3));
    h.ctl.send(Command::UndoQueueEdit(2));
    let newer = h.ctl.snapshot().await.unwrap().queue;
    assert!(newer.items.iter().all(|i| ![2, 3].contains(&i.entry)));
    h.ctl.send(Command::ResetPlaybackOptions);
    h.ctl.send(Command::UndoQueueEdit(3));
    assert_eq!(h.ctl.snapshot().await.unwrap().queue, newer);
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn session_undo_is_retired_by_gapless_advance_dj_or_replacement() {
    for action in 0..4 {
        let h = harness(false);
        h.play(&["a", "b", "c"]);
        started(&h, "a", 11.).await;
        h.ctl.send(Command::Remove(3));
        h.ctl.sync().await;
        match action {
            0 => {
                eventually("prefetch", || h.engine.id_of(&url("b")).is_some()).await;
                h.engine.emit(PlayerEvent::TrackStarted {
                    entry_id: h.engine.id_of(&url("b")).unwrap(),
                });
            }
            1 => {
                h.ctl.send(Command::SetDj {
                    on: true,
                    generation: 1,
                });
            }
            2 => {
                h.ctl.send(Command::AppendDj {
                    request_id: 7,
                    generation: 0,
                    expected: vec![1, 2],
                    current: Some(0),
                    tracks: vec![t("dj")],
                    play_now: false,
                });
            }
            _ => h.play(&["z"]),
        }
        h.ctl.sync().await;
        let before = h.ctl.snapshot().await.unwrap().queue;
        h.ctl.send(Command::UndoQueueEdit(1));
        assert_eq!(h.ctl.snapshot().await.unwrap().queue, before);
        h.ctl.shutdown().await;
    }
}

#[tokio::test]
async fn session_resume_requires_confirmed_paused_restore_and_never_toggles() {
    for invalidate in [false, true] {
        let h = harness(false);
        let mut q = Queue::new(1);
        q.play_now(vec![t("a")], 0);
        *h.store.saved.lock().unwrap() = Some(q.snapshot(65.5));
        h.ctl.send(Command::Restore);
        eventually("paused load", || h.load_count("a") == 1).await;
        h.ctl.send(Command::ResumeSession(2));
        h.ctl.sync().await;
        assert!(!h.engine.calls().contains(&Call::Paused(false)));
        let entry_id = h.engine.id_of(&url("a")).unwrap();
        h.engine.emit(PlayerEvent::TrackStarted { entry_id });
        h.engine.emit(PlayerEvent::State(PlaybackState::Loading));
        h.engine.emit(PlayerEvent::State(PlaybackState::Paused));
        h.ctl.sync().await;
        let mut snapshot = h.ctl.snapshot().await.unwrap();
        let PlaybackEvent::PlaybackOptions {
            resume: Some((token, position)),
            ..
        } = snapshot.events.try_recv().unwrap()
        else {
            panic!("no resume point")
        };
        assert_eq!(position, 65.5);
        if invalidate {
            h.ctl.send(Command::ResetPlaybackOptions);
        }
        h.ctl.send(Command::ResumeSession(token));
        h.ctl.send(Command::ResumeSession(token));
        h.ctl.sync().await;
        assert_eq!(
            h.engine
                .calls()
                .iter()
                .filter(|c| matches!(c, Call::Paused(false)))
                .count(),
            usize::from(!invalidate)
        );
        assert!(!h.engine.calls().contains(&Call::Paused(true)));
        assert_eq!(h.load_count("a"), 1);
        h.ctl.shutdown().await;
    }
}

#[tokio::test]
async fn restore_loads_current_paused_at_saved_position() {
    let mut q = Queue::new(3);
    q.play_now(vec![t("a"), t("b")], 1);
    let store = Arc::new(FakeStore::default());
    *store.saved.lock().unwrap() = Some(q.snapshot(42.0));
    let mut h = harness_with_store(false, store);
    h.ctl.send(Command::Restore);
    let mut seen = Vec::new();
    h.event(|e| {
        assert_ne!(*e, PlaybackEvent::State(PlaybackStatus::Stopped));
        seen.push(e.clone());
        *e == PlaybackEvent::State(PlaybackStatus::Paused)
    })
    .await;
    assert!(
        matches!(&seen[..], [PlaybackEvent::QueueChanged(_), PlaybackEvent::TrackChanged(Some(i)), PlaybackEvent::State(PlaybackStatus::Loading), PlaybackEvent::State(PlaybackStatus::Paused)] if i.track.video_id == "b")
    );
    eventually("load b paused", || {
        h.engine.calls().iter().any(|c| matches!(c, Call::Load { url: u, start, paused: true, .. } if *u == url("b") && *start == 42.0))
    })
    .await;
}

#[tokio::test]
async fn invalid_snapshot_starts_empty() {
    let mut q = Queue::new(3);
    q.play_now(vec![t("a")], 0);
    let mut snap = q.snapshot(1.0);
    snap.current = Some(9);
    let store = Arc::new(FakeStore::default());
    *store.saved.lock().unwrap() = Some(snap);
    let h = harness_with_store(false, store);
    h.ctl.send(Command::Restore);
    h.ctl.sync().await;
    assert!(h.engine.calls().is_empty());
}

#[tokio::test]
async fn shutdown_reports_watch_time_and_saves() {
    let h = harness(false);
    h.play(&["a"]);
    eventually("load a", || h.load_count("a") == 1).await;
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("a")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 75.0 });
    h.ctl.sync().await;
    h.ctl.shutdown().await;
    assert!(h.history.log.lock().unwrap().contains(&(
        "a".to_string(),
        HistoryReport::WatchTime { position_s: 75.0 }
    )));
    assert_eq!(
        h.store.saved.lock().unwrap().as_ref().unwrap().position_s,
        75.0
    );
}

async fn started(h: &Harness, id: &str, position: f64) -> i64 {
    eventually("loaded", || h.load_count(id) > 0).await;
    let player_id = h.engine.id_of(&url(id)).unwrap();
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: player_id,
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: position });
    h.ctl.sync().await;
    player_id
}

#[tokio::test]
async fn recovered_play_reports_once_and_finalizes_on_terminal_error() {
    let h = harness(false);
    h.play(&["a", "b"]);
    let id = started(&h, "a", 30.0).await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: id,
        reason: EndReason::Error("fake".into()),
    });
    eventually("recovered", || h.load_count("a") == 2).await;
    let id = h.engine.id_of(&recovered_url("a")).unwrap();
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: id });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 35.0 });
    h.ctl.sync().await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: id,
        reason: EndReason::Error("fake terminal".into()),
    });
    h.ctl.sync().await;
    h.ctl.shutdown().await;
    assert_eq!(
        *h.history.log.lock().unwrap(),
        [
            ("a".into(), HistoryReport::Playback),
            ("a".into(), HistoryReport::WatchTime { position_s: 35.0 }),
        ]
    );
}

#[tokio::test]
async fn pending_recovery_is_finalized_on_skip_and_failure() {
    for skip in [false, true] {
        let h = harness(false);
        h.play(&["a", "b"]);
        let id = started(&h, "a", 30.0).await;
        let release = h.streams.gate("a");
        h.streams.fail(
            "a",
            vec![ResolveError::Failed("fake recovery failure".into())],
        );
        h.engine.emit(PlayerEvent::Ended {
            entry_id: id,
            reason: EndReason::Error("fake".into()),
        });
        eventually("recover invoked", || h.streams.recovers("a") == 1).await;
        if skip {
            h.ctl.send(Command::Next);
            h.ctl.sync().await;
        }
        release.send(true).unwrap();
        eventually("b loaded", || h.load_count("b") == 1).await;
        h.ctl.shutdown().await;
        assert_eq!(
            *h.history.log.lock().unwrap(),
            [
                ("a".into(), HistoryReport::Playback),
                ("a".into(), HistoryReport::WatchTime { position_s: 30.0 }),
            ]
        );
    }
}

#[tokio::test]
async fn history_worker_is_sequential_and_shutdown_drains_it() {
    let h = harness(false);
    let (release, gate) = watch::channel(false);
    *h.history.gate.lock().unwrap() = Some(gate);
    h.play(&["a", "b"]);
    started(&h, "a", 20.0).await;
    eventually("history started", || {
        h.history.started.load(Ordering::SeqCst) == 1
    })
    .await;
    h.ctl.send(Command::Next);
    started(&h, "b", 40.0).await;
    let ctl = h.ctl.clone();
    let done = tokio::spawn(async move { ctl.shutdown().await });
    eventually("shutdown stop", || h.engine.calls().contains(&Call::Stop)).await;
    assert!(!done.is_finished());
    assert_eq!(h.history.started.load(Ordering::SeqCst), 1);
    release.send(true).unwrap();
    done.await.unwrap();
    assert_eq!(
        *h.history.log.lock().unwrap(),
        [
            ("a".into(), HistoryReport::Playback),
            ("a".into(), HistoryReport::WatchTime { position_s: 20.0 }),
            ("b".into(), HistoryReport::Playback),
            ("b".into(), HistoryReport::WatchTime { position_s: 40.0 }),
        ]
    );
}

#[tokio::test]
async fn start_radio_forces_fetch_with_autoplay_off_and_repeat_all() {
    let mut h = harness(false);
    h.ctl.send(Command::SetRepeat(Repeat::All));
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("s".into(), Ok(vec![t("r")]));
    h.ctl.send(Command::StartRadio(t("s")));
    let e = h
        .event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.len() == 2))
        .await;
    let PlaybackEvent::QueueChanged(q) = e else {
        unreachable!()
    };
    assert_eq!(q.repeat, Repeat::Off);
    assert_eq!(*h.radio.calls.lock().unwrap(), ["s"]);
    assert_eq!(q.items[1].track.video_id, "r");
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn stale_radio_is_dropped_and_current_queue_fetches_sequentially() {
    for autoplay in [false, true] {
        let mut h = harness(autoplay);
        let release = h.radio.gate("old");
        h.radio
            .answers
            .lock()
            .unwrap()
            .insert("old".into(), Ok(vec![t("stale")]));
        h.radio
            .answers
            .lock()
            .unwrap()
            .insert("new".into(), Ok(vec![t("x"), t("y"), t("z")]));
        h.ctl.send(Command::StartRadio(t("old")));
        eventually("old requested", || h.radio.calls.lock().unwrap().len() == 1).await;
        h.ctl.send(Command::StartRadio(t("new")));
        h.ctl.sync().await;
        assert_eq!(*h.radio.calls.lock().unwrap(), ["old"]);
        release.send(true).unwrap();
        let e = h
            .event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.len() == 4))
            .await;
        let PlaybackEvent::QueueChanged(q) = e else {
            unreachable!()
        };
        assert_eq!(
            q.items
                .iter()
                .map(|i| i.track.video_id.as_str())
                .collect::<Vec<_>>(),
            ["new", "x", "y", "z"]
        );
        assert_eq!(*h.radio.calls.lock().unwrap(), ["old", "new"]);
        h.ctl.shutdown().await;
    }
}

#[tokio::test(start_paused = true)]
async fn gated_next_save_uses_new_track_position_and_debounces() {
    let h = harness(false);
    h.play(&["a", "b"]);
    started(&h, "a", 80.0).await;
    tokio::time::advance(SAVE_DEBOUNCE).await;
    h.ctl.sync().await;
    let first = h.store.saves.load(Ordering::SeqCst);
    assert_eq!(first, 1);
    let release = h.streams.gate("b");
    h.ctl.send(Command::Next);
    h.ctl.sync().await;
    h.ctl.send(Command::SetShuffle(true));
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_millis(1999)).await;
    h.ctl.sync().await;
    assert_eq!(h.store.saves.load(Ordering::SeqCst), first);
    tokio::time::advance(SAVE_DEBOUNCE).await;
    eventually("next snapshot saved", || {
        h.store.saves.load(Ordering::SeqCst) > first
    })
    .await;
    let saved = h.store.saved.lock().unwrap().clone().unwrap();
    assert_eq!(saved.items[saved.current.unwrap()].track.video_id, "b");
    assert_eq!(saved.position_s, 0.0);
    assert_eq!(h.store.saves.load(Ordering::SeqCst), first + 1);
    release.send(true).unwrap();
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn radio_result_cannot_resume_signed_out_or_failure_pause() {
    for signed_out in [false, true] {
        let mut h = harness(true);
        let release = h.radio.gate("d");
        h.radio
            .answers
            .lock()
            .unwrap()
            .insert("d".into(), Ok(vec![t("x"), t("y"), t("z")]));
        if signed_out {
            h.streams
                .fail("b", vec![ResolveError::AuthExpired("fake".into())]);
            h.play(&["b", "d"]);
        } else {
            for id in ["a", "b", "c"] {
                h.streams
                    .fail(id, vec![ResolveError::Failed("fake".into())]);
            }
            h.play(&["a", "b", "c", "d"]);
        }
        h.event(|e| {
            *e == PlaybackEvent::Notice(if signed_out {
                Notice::SignedOut
            } else {
                Notice::PausedAfterFailures
            })
        })
        .await;
        eventually("radio requested", || {
            h.radio.calls.lock().unwrap().len() == 1
        })
        .await;
        h.ctl.sync().await;
        let calls = h.engine.calls();
        release.send(true).unwrap();
        h.event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.iter().any(|i| i.track.video_id == "x"))).await;
        h.ctl.sync().await;
        assert_eq!(h.engine.calls(), calls);
        assert_eq!(h.load_count("d"), 0);
        h.ctl.shutdown().await;
    }
}

#[tokio::test]
async fn restore_invalidates_pending_load_and_radio_even_for_empty_snapshot() {
    let mut h = harness(true);
    let radio_release = h.radio.gate("a");
    let load_release = h.streams.gate("a");
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("a".into(), Ok(vec![t("stale")]));
    h.play(&["a"]);
    eventually("load and radio pending", || {
        h.streams.resolves("a") == 1 && h.radio.calls.lock().unwrap().len() == 1
    })
    .await;
    *h.store.saved.lock().unwrap() = Some(Queue::new(1).snapshot(0.0));
    h.ctl.send(Command::Restore);
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    radio_release.send(true).unwrap();
    load_release.send(true).unwrap();
    eventually("load returned", || {
        h.streams.completed.load(Ordering::SeqCst) == 1
    })
    .await;
    h.ctl.sync().await;
    h.ctl.shutdown().await;
    assert_eq!(h.load_count("a"), 0);
    assert!(
        h.store
            .saved
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .items
            .is_empty()
    );
    while let Ok(e) = h.events.try_recv() {
        assert!(!matches!(
            e,
            PlaybackEvent::QueueChanged(_) | PlaybackEvent::TrackChanged(_)
        ));
    }
}

#[tokio::test]
async fn natural_gapless_end_and_signed_out_finalize_history() {
    let h = harness(false);
    h.play(&["a", "b"]);
    started(&h, "a", 60.0).await;
    eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
    h.engine.emit(PlayerEvent::TrackStarted {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
    });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.engine.emit(PlayerEvent::Position { secs: 70.0 });
    h.ctl.sync().await;
    h.streams
        .fail("b", vec![ResolveError::AuthExpired("fake".into())]);
    h.engine.emit(PlayerEvent::Ended {
        entry_id: h.engine.id_of(&url("b")).unwrap(),
        reason: EndReason::Error("fake".into()),
    });
    eventually("signed out stop", || h.engine.calls().contains(&Call::Stop)).await;
    h.ctl.shutdown().await;
    assert_eq!(
        *h.history.log.lock().unwrap(),
        [
            ("a".into(), HistoryReport::Playback),
            ("a".into(), HistoryReport::WatchTime { position_s: 60.0 }),
            ("b".into(), HistoryReport::Playback),
            ("b".into(), HistoryReport::WatchTime { position_s: 70.0 }),
        ]
    );
}

async fn explicit_radio_retries_dead_seed(autoplay: bool, failed: bool) {
    let mut h = harness(autoplay);
    h.radio.answers.lock().unwrap().insert(
        "s".into(),
        if failed {
            Err("fake radio failure".into())
        } else {
            Ok(vec![t("s")])
        },
    );
    h.ctl.send(Command::StartRadio(t("s")));
    eventually("first radio request", || {
        h.radio.calls.lock().unwrap().len() == 1
    })
    .await;
    h.ctl.sync().await;
    h.ctl.send(Command::SetRepeat(Repeat::Off));
    h.ctl.sync().await;
    assert_eq!(
        *h.radio.calls.lock().unwrap(),
        ["s"],
        "automatic requests still suppress dead seeds"
    );
    h.radio
        .answers
        .lock()
        .unwrap()
        .insert("s".into(), Ok(vec![t("x"), t("y"), t("z")]));
    h.ctl.send(Command::StartRadio(t("s")));
    h.event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.len() == 4))
        .await;
    h.ctl.shutdown().await;
    assert_eq!(*h.radio.calls.lock().unwrap(), ["s", "s"]);
}

#[tokio::test]
async fn r1_start_radio_retries_failed_seed_autoplay_on() {
    explicit_radio_retries_dead_seed(true, true).await;
}

#[tokio::test]
async fn r1_start_radio_retries_failed_seed_autoplay_off() {
    explicit_radio_retries_dead_seed(false, true).await;
}

#[tokio::test]
async fn r1_start_radio_retries_duplicate_seed_autoplay_on() {
    explicit_radio_retries_dead_seed(true, false).await;
}

#[tokio::test]
async fn r1_start_radio_retries_duplicate_seed_autoplay_off() {
    explicit_radio_retries_dead_seed(false, false).await;
}

#[tokio::test]
async fn r1_forced_dead_seed_waits_for_stale_request_in_both_autoplay_modes() {
    for autoplay in [false, true] {
        let mut h = harness(autoplay);
        h.radio
            .answers
            .lock()
            .unwrap()
            .insert("s".into(), Ok(vec![t("s")]));
        h.ctl.send(Command::StartRadio(t("s")));
        eventually("seed exhausted", || {
            h.radio.calls.lock().unwrap().len() == 1
        })
        .await;
        h.ctl.sync().await;
        let release = h.radio.gate("old");
        h.radio
            .answers
            .lock()
            .unwrap()
            .insert("old".into(), Ok(vec![t("stale")]));
        h.ctl.send(Command::StartRadio(t("old")));
        eventually("older request pending", || {
            h.radio.calls.lock().unwrap().len() == 2
        })
        .await;
        h.radio
            .answers
            .lock()
            .unwrap()
            .insert("s".into(), Ok(vec![t("x"), t("y"), t("z")]));
        h.ctl.send(Command::StartRadio(t("s")));
        h.ctl.sync().await;
        assert_eq!(*h.radio.calls.lock().unwrap(), ["s", "old"]);
        release.send(true).unwrap();
        let e = h
            .event(|e| matches!(e, PlaybackEvent::QueueChanged(q) if q.items.len() == 4))
            .await;
        let PlaybackEvent::QueueChanged(q) = e else {
            unreachable!()
        };
        assert_eq!(
            q.items
                .iter()
                .map(|i| i.track.video_id.as_str())
                .collect::<Vec<_>>(),
            ["s", "x", "y", "z"]
        );
        h.ctl.shutdown().await;
        assert_eq!(*h.radio.calls.lock().unwrap(), ["s", "old", "s"]);
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_aborts_remaining_controller_work_after_five_seconds() {
    let h = harness(false);
    let _release = h.streams.gate("a");
    h.play(&["a"]);
    eventually("resolve started", || h.streams.resolves("a") == 1).await;
    let ctl = h.ctl.clone();
    let done = tokio::spawn(async move { ctl.shutdown().await });
    eventually("engine stopped first", || {
        h.engine.calls().contains(&Call::Stop)
    })
    .await;
    tokio::time::advance(Duration::from_secs(4)).await;
    assert!(!done.is_finished());
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::timeout(Duration::from_millis(1), done)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(h.load_count("a"), 0);
}

#[tokio::test]
async fn buffered_shuffle_toggles_use_controller_state() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    h.ctl.send(Command::ToggleShuffle);
    h.ctl.send(Command::ToggleShuffle);
    h.ctl.sync().await;
    let mut shuffled = Vec::new();
    while let Ok(event) = h.events.try_recv() {
        if let PlaybackEvent::QueueChanged(view) = event {
            shuffled.push(view.shuffled);
        }
    }
    assert_eq!(shuffled, [true, false]);
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn buffered_repeat_cycles_use_controller_state() {
    let mut h = harness(false);
    h.play(&["a", "b", "c"]);
    h.ctl.sync().await;
    while h.events.try_recv().is_ok() {}
    h.ctl.send(Command::CycleRepeat);
    h.ctl.send(Command::CycleRepeat);
    h.ctl.send(Command::CycleRepeat);
    h.ctl.sync().await;
    let mut repeats = Vec::new();
    while let Ok(event) = h.events.try_recv() {
        if let PlaybackEvent::QueueChanged(view) = event {
            repeats.push(view.repeat);
        }
    }
    assert_eq!(repeats, [Repeat::All, Repeat::One, Repeat::Off]);
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn unavailable_restore_notifies_and_preserves_active_queue() {
    for active in [false, true] {
        for invalid in [false, true] {
            let mut h = harness(false);
            if active {
                h.play(&["a", "b"]);
                started(&h, "a", 12.0).await;
                eventually("b prepared", || h.engine.id_of(&url("b")).is_some()).await;
            }
            h.ctl.sync().await;
            while h.events.try_recv().is_ok() {}
            let calls = h.engine.calls();
            let expected = if invalid {
                let mut q = Queue::new(1);
                q.play_now(vec![t("x")], 0);
                let mut snapshot = q.snapshot(0.0);
                snapshot.current = Some(9);
                *h.store.saved.lock().unwrap() = Some(snapshot);
                Notice::RestoreFailed {
                    reason: "invalid queue snapshot: current out of range".into(),
                }
            } else {
                *h.store.saved.lock().unwrap() = None;
                Notice::NothingToRestore
            };
            h.ctl.send(Command::Restore);
            h.ctl.sync().await;
            assert_eq!(
                h.events
                    .try_recv()
                    .expect("restore must report its outcome"),
                PlaybackEvent::Notice(expected)
            );
            assert!(h.events.try_recv().is_err());
            assert_eq!(h.engine.calls(), calls);
            h.ctl.shutdown().await;
            let saved = h.store.saved.lock().unwrap().clone().unwrap();
            if active {
                assert_eq!(
                    saved
                        .items
                        .iter()
                        .map(|i| i.track.video_id.as_str())
                        .collect::<Vec<_>>(),
                    ["a", "b"]
                );
                assert_eq!(saved.current, Some(0));
                assert_eq!(saved.position_s, 12.0);
            } else {
                assert!(saved.items.is_empty());
            }
        }
    }
}

async fn queue_view(h: &mut Harness) -> QueueView {
    h.ctl.sync().await;
    let mut latest = None;
    while let Ok(event) = h.events.try_recv() {
        if let PlaybackEvent::QueueChanged(view) = event {
            latest = Some(view);
        }
    }
    latest.expect("queue edit publishes a view")
}

#[tokio::test]
async fn changing_shuffle_mode_reshuffles_keeps_current_and_same_mode_is_noop() {
    let mut h = harness(false);
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
    h.play(&ids);
    queue_view(&mut h).await;
    h.ctl.send(Command::SetShuffle(true));
    let before = queue_view(&mut h).await;
    h.ctl.send(Command::SetShuffleMode(ShuffleMode::Balanced));
    let after = queue_view(&mut h).await;
    assert!(after.shuffled);
    assert_eq!(after.current, Some(0));
    assert_eq!(before.items[0], after.items[0]);
    assert_ne!(before.items, after.items);
    let mut a = before.items.clone();
    a.sort_by_key(|i| i.entry);
    let mut b = after.items.clone();
    b.sort_by_key(|i| i.entry);
    assert_eq!(a, b);
    h.ctl.send(Command::SetShuffleMode(ShuffleMode::Balanced));
    h.ctl.sync().await;
    while let Ok(event) = h.events.try_recv() {
        assert!(!matches!(event, PlaybackEvent::QueueChanged(_)));
    }
    h.ctl.shutdown().await;
    let saved = h.store.load().unwrap();
    assert_eq!(saved.items, after.items);
    assert_eq!(saved.current, after.current);
    let mut q = Queue::restore(saved, 1).unwrap();
    q.unshuffle();
    assert_eq!(
        q.items()
            .iter()
            .map(|i| i.track.video_id.as_str())
            .collect::<Vec<_>>(),
        ids
    );
}

#[tokio::test]
async fn unshuffled_mode_change_preserves_order_and_controls_next_shuffle() {
    let mut h = harness(false);
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
    h.play(&ids);
    let before = queue_view(&mut h).await;
    h.ctl.send(Command::SetShuffleMode(ShuffleMode::Balanced));
    assert_eq!(queue_view(&mut h).await, before);
    let mut expected = Queue::new(1);
    expected.play_now(ids.iter().map(|id| t(id)).collect(), 0);
    expected.shuffle();
    h.ctl.send(Command::SetShuffle(true));
    assert_eq!(queue_view(&mut h).await.items, expected.items());
    h.ctl.shutdown().await;
}

#[tokio::test]
async fn deps_shuffle_mode_applies_at_start_and_after_restore_without_reordering_snapshot() {
    for mode in [
        ShuffleMode::Random,
        ShuffleMode::Balanced,
        ShuffleMode::Discovery,
    ] {
        let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let store = Arc::new(FakeStore::default());
        let mut h = harness_with_mode(false, store.clone(), mode);
        h.play(&ids);
        queue_view(&mut h).await;
        let mut expected = Queue::new(1);
        expected.set_shuffle_mode(mode);
        expected.play_now(ids.iter().map(|id| t(id)).collect(), 0);
        expected.shuffle();
        h.ctl.send(Command::SetShuffle(true));
        assert_eq!(queue_view(&mut h).await.items, expected.items());
        let snapshot = expected.snapshot(0.);
        *store.saved.lock().unwrap() = Some(snapshot.clone());
        h.ctl.send(Command::Restore);
        assert_eq!(queue_view(&mut h).await.items, snapshot.items);
        // Restore starts the PRNG afresh, while preserving shuffled snapshot order.
        let mut expected = Queue::restore(snapshot, 1).unwrap();
        expected.set_shuffle_mode(mode);
        expected.unshuffle();
        expected.shuffle();
        h.ctl.send(Command::SetShuffle(false));
        h.ctl.send(Command::SetShuffle(true));
        assert_eq!(queue_view(&mut h).await.items, expected.items());
        // A subsequent Restore must retain a mode selected during this session too.
        let changed = if mode == ShuffleMode::Random {
            ShuffleMode::Balanced
        } else {
            ShuffleMode::Random
        };
        h.ctl.send(Command::SetShuffleMode(changed));
        queue_view(&mut h).await;
        let snapshot = store.load().unwrap();
        h.ctl.send(Command::Restore);
        queue_view(&mut h).await;
        let mut expected = Queue::restore(snapshot, 1).unwrap();
        expected.set_shuffle_mode(changed);
        expected.unshuffle();
        expected.shuffle();
        h.ctl.send(Command::SetShuffle(false));
        h.ctl.send(Command::SetShuffle(true));
        assert_eq!(queue_view(&mut h).await.items, expected.items());
        h.ctl.shutdown().await;
    }
}

async fn log_loaded(h: &Harness, id: &str) -> i64 {
    for _ in 0..100 {
        h.ctl.sync().await;
        if let Some(id) = h.engine.calls().iter().rev().find_map(|c| match c {
            Call::Load { url: u, id: n, .. } if *u == url(id) || *u == recovered_url(id) => {
                Some(*n)
            }
            _ => None,
        }) {
            return id;
        }
        tokio::task::yield_now().await;
    }
    panic!("load did not complete");
}
async fn log_start(h: &Harness, id: i64) {
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: id });
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.sync().await;
}
fn finishes(h: &Harness) -> Vec<Outcome> {
    h.play_log
        .0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|f| match f {
            crate::play_log::PlayFact::Finish { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect()
}
#[tokio::test(start_paused = true)]
async fn local_history_user_moves_and_shutdown_are_ordered() {
    use crate::play_log::PlayFact;
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.play(&["a", "b", "c"]);
    log_start(&h, log_loaded(&h, "a").await).await;
    h.ctl.send(Command::Next);
    log_start(&h, log_loaded(&h, "b").await).await;
    h.ctl.send(Command::Previous);
    h.ctl.sync().await;
    log_start(&h, log_loaded(&h, "a").await).await;
    h.ctl.send(Command::Jump(3));
    log_start(&h, log_loaded(&h, "c").await).await;
    h.ctl.shutdown().await;
    assert_eq!(
        finishes(&h),
        [
            Outcome::Skipped,
            Outcome::Skipped,
            Outcome::Skipped,
            Outcome::Stopped
        ]
    );
    let facts = h.play_log.0.lock().unwrap();
    assert_eq!(facts.len(), 8);
    for (i, pair) in facts.chunks(2).enumerate() {
        assert!(matches!(pair[0],PlayFact::Start{id,..} if id==i as u64+1));
        assert!(matches!(pair[1],PlayFact::Finish{id,..} if id==i as u64+1));
    }
}
#[tokio::test(start_paused = true)]
async fn local_history_restored_paused_and_never_played_create_nothing() {
    let store = Arc::new(FakeStore::default());
    let mut q = Queue::new(1);
    q.play_now(vec![t("a")], 0);
    store.save(&q.snapshot(42.));
    let h = harness_with_store(false, store);
    h.ctl.send(Command::SetListeningHistory(true));
    h.ctl.send(Command::Restore);
    let id = log_loaded(&h, "a").await;
    h.engine.emit(PlayerEvent::TrackStarted { entry_id: id });
    h.engine.emit(PlayerEvent::State(PlaybackState::Paused));
    h.ctl.sync().await;
    assert!(h.play_log.0.lock().unwrap().is_empty());
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.sync().await;
    assert_eq!(h.play_log.0.lock().unwrap().len(), 1);
    h.ctl.shutdown().await;
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.play(&["a"]);
    log_loaded(&h, "a").await;
    h.ctl.shutdown().await;
    assert!(h.play_log.0.lock().unwrap().is_empty());
}
#[tokio::test(start_paused = true)]
async fn local_history_recovery_is_one_play_and_failure_after_start_is_error() {
    use crate::play_log::PlayFact;
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.play(&["a"]);
    let id = log_loaded(&h, "a").await;
    log_start(&h, id).await;
    tokio::time::advance(Duration::from_secs(4)).await;
    let gate = h.streams.gate("a");
    h.engine.emit(PlayerEvent::Ended {
        entry_id: id,
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(60)).await;
    gate.send(true).unwrap();
    for _ in 0..100 {
        h.ctl.sync().await;
        if h.engine.id_of(&recovered_url("a")).is_some() {
            break;
        }
        tokio::task::yield_now().await;
    }
    let recovered = h.engine.id_of(&recovered_url("a")).unwrap();
    log_start(&h, recovered).await;
    tokio::time::advance(Duration::from_secs(3)).await;
    h.engine.emit(PlayerEvent::Ended {
        entry_id: recovered,
        reason: EndReason::Error("fake".into()),
    });
    h.ctl.sync().await;
    assert_eq!(finishes(&h), [Outcome::Error]);
    let facts = h.play_log.0.lock().unwrap();
    assert_eq!(
        facts
            .iter()
            .filter(|f| matches!(f, PlayFact::Start { .. }))
            .count(),
        1
    );
    assert!(matches!(
        facts.last().unwrap(),
        PlayFact::Finish {
            played_s: 7.,
            outcome: Outcome::Error,
            ..
        }
    ));
}
#[tokio::test(start_paused = true)]
async fn local_history_repeat_one_gapless_loops_and_eof_are_distinct_completed_plays() {
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.ctl.send(Command::SetRepeat(Repeat::One));
    h.play(&["a"]);
    let mut current = log_loaded(&h, "a").await;
    log_start(&h, current).await;
    for _ in 0..3 {
        for _ in 0..100 {
            h.ctl.sync().await;
            if h.engine.id_of(&url("a")).is_some_and(|n| n != current) {
                break;
            }
            tokio::task::yield_now().await;
        }
        let next = h.engine.id_of(&url("a")).unwrap();
        assert_ne!(current, next);
        h.engine.emit(PlayerEvent::Ended {
            entry_id: current,
            reason: EndReason::Eof,
        });
        log_start(&h, next).await;
        current = next;
    }
    h.ctl.shutdown().await;
    assert_eq!(
        finishes(&h),
        [
            Outcome::Completed,
            Outcome::Completed,
            Outcome::Completed,
            Outcome::Stopped
        ]
    );
}
#[tokio::test(start_paused = true)]
async fn local_history_scope_switch_and_disable_stop_without_restarting_same_play() {
    use crate::play_log::PlayFact;
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.ctl.send(Command::SetHistoryScope(Some(11)));
    h.play(&["a", "b"]);
    log_start(&h, log_loaded(&h, "a").await).await;
    h.ctl.send(Command::SetHistoryScope(Some(22)));
    h.ctl.sync().await;
    h.engine.emit(PlayerEvent::State(PlaybackState::Paused));
    h.engine.emit(PlayerEvent::State(PlaybackState::Playing));
    h.ctl.sync().await;
    assert_eq!(h.play_log.0.lock().unwrap().len(), 2);
    h.ctl.send(Command::Next);
    log_start(&h, log_loaded(&h, "b").await).await;
    h.ctl.send(Command::SetListeningHistory(false));
    h.ctl.sync().await;
    h.ctl.shutdown().await;
    let facts = h.play_log.0.lock().unwrap();
    assert_eq!(facts.len(), 4);
    assert!(matches!(
        facts[0],
        PlayFact::Start {
            session: Some(11),
            ..
        }
    ));
    assert!(matches!(
        facts[2],
        PlayFact::Start {
            session: Some(22),
            ..
        }
    ));
    assert_eq!(
        finishes_without_lock(&facts),
        [Outcome::Stopped, Outcome::Stopped]
    );
}
fn finishes_without_lock(facts: &[crate::play_log::PlayFact]) -> Vec<Outcome> {
    facts
        .iter()
        .filter_map(|f| match f {
            crate::play_log::PlayFact::Finish { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn local_history_real_event_mapping_excludes_seek_work_and_checkpoints_at_deadline() {
    use crate::events::{EventMapper, RawEvent};
    use crate::play_log::PlayFact;
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.play(&["a"]);
    let id = log_loaded(&h, "a").await;
    let mut mapper = EventMapper::default();
    let now = std::time::Instant::now();
    for raw in [RawEvent::StartFile { entry_id: id }, RawEvent::FileLoaded] {
        for event in mapper.map(raw, now) {
            h.engine.emit(event);
        }
    }
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(15)).await;
    // A sync acknowledges player events, then allow the ready checkpoint timer to run.
    for _ in 0..100 {
        h.ctl.sync().await;
        if h.play_log
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|f| matches!(f, PlayFact::Checkpoint { .. }))
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        h.play_log
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|f| matches!(f, PlayFact::Checkpoint { played_s: 15., .. }))
    );
    for event in mapper.map(RawEvent::Seek, now) {
        h.engine.emit(event);
    }
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(20)).await;
    for event in mapper.map(RawEvent::PlaybackRestart, now) {
        h.engine.emit(event);
    }
    h.ctl.sync().await;
    tokio::time::advance(Duration::from_secs(3)).await;
    h.ctl.shutdown().await;
    assert!(matches!(
        h.play_log.0.lock().unwrap().last(),
        Some(PlayFact::Finish { played_s: 18., .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn local_history_is_off_by_default_and_replacing_or_removing_current_skips() {
    let h = harness(false);
    h.play(&["a"]);
    log_start(&h, log_loaded(&h, "a").await).await;
    h.ctl.shutdown().await;
    assert!(h.play_log.0.lock().unwrap().is_empty());
    let h = harness(false);
    h.ctl.send(Command::SetListeningHistory(true));
    h.play(&["a"]);
    log_start(&h, log_loaded(&h, "a").await).await;
    h.play(&["b"]);
    log_start(&h, log_loaded(&h, "b").await).await;
    // Entry IDs remain monotonic across replacement (Queue::play_now).
    let mut q = h.ctl.subscribe();
    h.ctl.send(Command::SetRepeat(Repeat::Off));
    h.ctl.sync().await;
    let current = std::iter::from_fn(|| q.try_recv().ok())
        .find_map(|e| match e {
            PlaybackEvent::QueueChanged(q) => q.current.map(|i| q.items[i].entry),
            _ => None,
        })
        .unwrap();
    h.ctl.send(Command::Remove(current));
    h.ctl.sync().await;
    h.ctl.shutdown().await;
    assert_eq!(finishes(&h), [Outcome::Skipped, Outcome::Skipped]);
}

#[tokio::test]
async fn discovery_signals_only_affect_next_shuffle_and_survive_restore() {
    let store = Arc::new(FakeStore::default());
    let mut h = harness_with_mode(false, store.clone(), ShuffleMode::Balanced);
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
    h.play(&ids);
    queue_view(&mut h).await;
    h.ctl.send(Command::SetShuffle(true));
    let before = queue_view(&mut h).await;
    let before_saved = store.load();
    let signals = Arc::new(crate::DiscoverySignals::new(
        vec![(
            "a".into(),
            crate::DiscoveryPlay {
                plays: 1000,
                last_played: 0,
            },
        )],
        0,
    ));
    h.ctl.send(Command::SetDiscoverySignals(signals.clone()));
    h.ctl.sync().await;
    while let Ok(e) = h.events.try_recv() {
        assert!(!matches!(e, PlaybackEvent::QueueChanged(_)));
    }
    assert_eq!(store.load(), before_saved);
    h.ctl.send(Command::SetShuffleMode(ShuffleMode::Discovery));
    let after = queue_view(&mut h).await;
    assert_eq!(after.items[0], before.items[0]);
    assert_ne!(after.items, before.items);
    h.ctl.send(Command::SetShuffleMode(ShuffleMode::Discovery));
    h.ctl.sync().await;
    while let Ok(e) = h.events.try_recv() {
        assert!(!matches!(e, PlaybackEvent::QueueChanged(_)));
    }
    let mut expected = Queue::new(1);
    expected.play_now(ids.iter().map(|id| t(id)).collect(), 0);
    expected.shuffle();
    expected.set_shuffle_mode(ShuffleMode::Discovery);
    expected.set_discovery_signals(signals.clone());
    expected.unshuffle();
    expected.shuffle();
    assert_eq!(after.items, expected.items());
    let snapshot = expected.snapshot(0.);
    *store.saved.lock().unwrap() = Some(snapshot.clone());
    h.ctl.send(Command::Restore);
    assert_eq!(queue_view(&mut h).await.items, snapshot.items);
    let mut expected = Queue::restore(snapshot, 1).unwrap();
    expected.set_shuffle_mode(ShuffleMode::Discovery);
    expected.set_discovery_signals(signals);
    expected.unshuffle();
    expected.shuffle();
    h.ctl.send(Command::SetShuffle(false));
    h.ctl.send(Command::SetShuffle(true));
    assert_eq!(queue_view(&mut h).await.items, expected.items());
    h.ctl.shutdown().await;
}

#[path = "../dj_tests.rs"]
mod dj_tests;
