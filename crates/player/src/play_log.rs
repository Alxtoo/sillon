//! Logical-play accounting; the controller is the sole producer and never awaits this port.
use crate::{PlaybackState, QueueItem};
use std::sync::Arc;
use tokio::time::{Duration, Instant};
use ytm_core::history::{Outcome, Play};

#[derive(Debug, Clone, PartialEq)]
pub enum PlayFact {
    Start {
        id: u64,
        session: Option<u64>,
        play: Play,
    },
    Checkpoint {
        id: u64,
        played_s: f64,
        max_position_s: f64,
    },
    Finish {
        id: u64,
        played_s: f64,
        max_position_s: f64,
        ended_at: i64,
        outcome: Outcome,
    },
}
pub trait PlayLog: Send + Sync + 'static {
    fn emit(&self, fact: PlayFact);
}
impl PlayLog for () {
    fn emit(&self, _: PlayFact) {}
}

struct Active {
    id: u64,
    played_s: f64,
    max_position_s: f64,
    since: Option<Instant>,
    checkpoint: Instant,
}
pub(crate) struct PlayTracker {
    port: Arc<dyn PlayLog>,
    active: Option<Active>,
    next: u64,
    enabled: bool,
    session: Option<u64>,
}
impl PlayTracker {
    pub fn new(port: Arc<dyn PlayLog>) -> Self {
        Self {
            port,
            active: None,
            next: 0,
            enabled: false,
            session: None,
        }
    }
    pub fn enable(&mut self, enabled: bool) {
        if !enabled {
            self.finish(Outcome::Stopped);
        }
        self.enabled = enabled;
    }
    pub fn scope(&mut self, session: Option<u64>) {
        if self.session != session {
            self.finish(Outcome::Stopped);
            self.session = session;
        }
    }
    pub fn start(&mut self, item: &QueueItem, position: f64) {
        if !self.enabled || self.active.is_some() {
            return;
        }
        self.next += 1;
        let now = Instant::now();
        let mut play = Play::start(&item.track, item.suggested, ytm_core::now_unix());
        if position.is_finite() {
            play.max_position_s = position.max(0.);
        }
        self.active = Some(Active {
            id: self.next,
            played_s: 0.,
            max_position_s: play.max_position_s,
            since: Some(now),
            checkpoint: now,
        });
        self.port.emit(PlayFact::Start {
            id: self.next,
            session: self.session,
            play,
        });
    }
    pub fn position(&mut self, position: f64) {
        if let Some(a) = &mut self.active
            && position.is_finite()
        {
            a.max_position_s = a.max_position_s.max(position.max(0.));
        }
    }
    pub fn state(&mut self, state: PlaybackState) {
        let now = Instant::now();
        if let Some(a) = &mut self.active {
            a.accrue(now);
            a.since = (state == PlaybackState::Playing).then_some(now);
            if state == PlaybackState::Paused {
                self.checkpoint();
            }
        }
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.active
            .as_ref()
            .filter(|a| a.since.is_some())
            .map(|a| a.checkpoint + Duration::from_secs(15))
    }
    pub fn tick(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.since.is_some() && a.checkpoint.elapsed() >= Duration::from_secs(15))
        {
            self.checkpoint();
        }
    }
    fn checkpoint(&mut self) {
        if let Some(a) = &mut self.active {
            let now = Instant::now();
            a.accrue(now);
            a.checkpoint = now;
            self.port.emit(PlayFact::Checkpoint {
                id: a.id,
                played_s: a.played_s,
                max_position_s: a.max_position_s,
            });
        }
    }
    pub fn finish(&mut self, outcome: Outcome) {
        if let Some(mut a) = self.active.take() {
            a.accrue(Instant::now());
            self.port.emit(PlayFact::Finish {
                id: a.id,
                played_s: a.played_s,
                max_position_s: a.max_position_s,
                ended_at: ytm_core::now_unix(),
                outcome,
            });
        }
    }
}
impl Active {
    fn accrue(&mut self, now: Instant) {
        if let Some(since) = &mut self.since {
            self.played_s = (self.played_s + now.duration_since(*since).as_secs_f64()).min(86400.);
            *since = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    #[derive(Default)]
    struct Log(Mutex<Vec<PlayFact>>);
    impl PlayLog for Log {
        fn emit(&self, f: PlayFact) {
            self.0.lock().unwrap().push(f);
        }
    }
    fn setup() -> (PlayTracker, Arc<Log>, QueueItem) {
        let log = Arc::new(Log::default());
        let mut t = PlayTracker::new(log.clone());
        t.enable(true);
        let item = QueueItem {
            entry: 1,
            track: ytm_core::models::Track {
                video_id: "synthetic".into(),
                title: "Synthetic".into(),
                artists: vec![],
                album: None,
                duration_s: Some(200),
                thumbnail: None,
            },
            suggested: false,
            dj: false,
        };
        (t, log, item)
    }
    #[tokio::test(start_paused = true)]
    async fn time_counts_only_playing_seeks_do_not_create_plays() {
        let (mut t, log, item) = setup();
        t.start(&item, 0.);
        tokio::time::advance(Duration::from_secs(5)).await;
        t.position(120.);
        t.position(2.);
        t.state(PlaybackState::Paused);
        tokio::time::advance(Duration::from_secs(50)).await;
        t.state(PlaybackState::Playing);
        tokio::time::advance(Duration::from_secs(3)).await;
        t.state(PlaybackState::Buffering);
        tokio::time::advance(Duration::from_secs(50)).await;
        t.state(PlaybackState::Loading);
        tokio::time::advance(Duration::from_secs(50)).await;
        t.state(PlaybackState::Playing);
        tokio::time::advance(Duration::from_secs(2)).await;
        t.finish(Outcome::Completed);
        let facts = log.0.lock().unwrap();
        assert_eq!(facts.len(), 3);
        assert!(matches!(
            facts[2],
            PlayFact::Finish {
                played_s: 10.,
                max_position_s: 120.,
                outcome: Outcome::Completed,
                ..
            }
        ));
    }
    #[tokio::test(start_paused = true)]
    async fn checkpoint_cadence_and_disable_scope_finalization() {
        let (mut t, log, item) = setup();
        t.scope(Some(1));
        t.start(&item, 0.);
        for _ in 0..14 {
            tokio::time::advance(Duration::from_secs(1)).await;
            t.tick();
        }
        assert_eq!(log.0.lock().unwrap().len(), 1);
        tokio::time::advance(Duration::from_secs(1)).await;
        t.tick();
        t.tick();
        assert_eq!(log.0.lock().unwrap().len(), 2);
        t.scope(Some(2));
        t.start(&item, 0.);
        t.enable(false);
        t.start(&item, 0.);
        let facts = log.0.lock().unwrap();
        assert_eq!(facts.len(), 5);
        assert!(matches!(
            facts[0],
            PlayFact::Start {
                session: Some(1),
                ..
            }
        ));
        assert!(matches!(
            facts[2],
            PlayFact::Finish {
                outcome: Outcome::Stopped,
                played_s: 15.,
                ..
            }
        ));
        assert!(matches!(
            facts[3],
            PlayFact::Start {
                session: Some(2),
                ..
            }
        ));
        assert!(matches!(
            facts[4],
            PlayFact::Finish {
                outcome: Outcome::Stopped,
                ..
            }
        ));
    }
}
