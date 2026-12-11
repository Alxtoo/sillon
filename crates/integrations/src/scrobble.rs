//! Pure scrobble timing: media positions never contribute to listening time.

use std::sync::Arc;
use tokio::time::Instant;

use crate::hub::{Status, TrackMeta};

pub const MIN_TRACK_S: f64 = 30.0;
pub const MAX_THRESHOLD_S: f64 = 240.0;

#[derive(Debug, Clone, PartialEq)]
pub enum ScrobbleEvent {
    NowPlaying(Arc<TrackMeta>),
    Scrobble {
        track: Arc<TrackMeta>,
        started_at: i64,
        duration_s: Option<f64>,
    },
}

#[derive(Default)]
pub struct ScrobbleClock {
    track: Option<Arc<TrackMeta>>,
    duration: Option<f64>,
    started_at: Option<i64>,
    playing_since: Option<Instant>,
    played_s: f64,
    scrobbled: bool,
}

impl ScrobbleClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn track(&mut self, track: Option<Arc<TrackMeta>>, now: Instant) -> Vec<ScrobbleEvent> {
        let events = self.tick(now);
        *self = Self::new();
        self.duration(track.as_ref().and_then(|t| t.duration_s));
        self.track = track;
        events
    }

    pub fn duration(&mut self, secs: Option<f64>) {
        self.duration = secs.filter(|s| s.is_finite() && *s > 0.0);
    }

    pub fn status(&mut self, status: Status, now: Instant, unix: i64) -> Vec<ScrobbleEvent> {
        let mut events = self.tick(now);
        self.playing_since = (status == Status::Playing).then_some(now);
        if status == Status::Playing && self.started_at.is_none() && self.valid_metadata() {
            self.started_at = Some(unix);
            if let Some(track) = &self.track {
                events.push(ScrobbleEvent::NowPlaying(track.clone()));
            }
        }
        events
    }

    pub fn tick(&mut self, now: Instant) -> Vec<ScrobbleEvent> {
        if let Some(since) = &mut self.playing_since {
            self.played_s += now.saturating_duration_since(*since).as_secs_f64();
            *since = now;
        }
        if !self.scrobbled
            && self.valid_metadata()
            && let (Some(track), Some(started_at), Some(duration)) =
                (&self.track, self.started_at, self.duration)
            && duration > MIN_TRACK_S
            && self.played_s >= (duration / 2.0).min(MAX_THRESHOLD_S)
        {
            self.scrobbled = true;
            return vec![ScrobbleEvent::Scrobble {
                track: track.clone(),
                started_at,
                duration_s: Some(duration),
            }];
        }
        Vec::new()
    }

    fn valid_metadata(&self) -> bool {
        self.track.as_ref().is_some_and(|track| {
            !track.title.trim().is_empty()
                && track
                    .primary_artist
                    .as_ref()
                    .is_some_and(|a| !a.trim().is_empty())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::time::{Duration, Instant};

    fn meta(duration: Option<f64>) -> Arc<TrackMeta> {
        Arc::new(TrackMeta {
            video_id: "fakevid0001".into(),
            title: "Fake song".into(),
            artist: "Fake artist".into(),
            primary_artist: Some("Fake artist".into()),
            album: None,
            duration_s: duration,
            thumbnail: None,
        })
    }

    #[test]
    fn unknown_duration_never_scrobbles_but_late_duration_counts_elapsed_play() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(None)), t);
        c.status(Status::Playing, t, 7);
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(1000))), 0);
        c.duration(Some(1200.0));
        assert!(matches!(
            c.tick(t + Duration::from_secs(1001)).as_slice(),
            [ScrobbleEvent::Scrobble {
                started_at: 7,
                duration_s: Some(1200.0),
                ..
            }]
        ));
    }

    #[test]
    fn unknown_duration_does_not_scrobble_when_closed() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(None)), t);
        c.status(Status::Playing, t, 1);
        assert_eq!(scrobbles(&c.track(None, t + Duration::from_secs(1000))), 0);
    }

    #[test]
    fn duration_corrected_to_short_before_threshold_never_scrobbles() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(200.0))), t);
        c.status(Status::Playing, t, 1);
        assert!(c.tick(t + Duration::from_secs(20)).is_empty());
        c.duration(Some(30.0));
        assert!(c.tick(t + Duration::from_secs(300)).is_empty());
        assert!(c.track(None, t + Duration::from_secs(400)).is_empty());
    }

    #[test]
    fn invalid_durations_and_blank_metadata_never_scrobble() {
        let t = Instant::now();
        for duration in [Some(f64::NAN), Some(f64::INFINITY), Some(-1.0), Some(0.0)] {
            let mut c = ScrobbleClock::new();
            c.track(Some(meta(duration)), t);
            c.status(Status::Playing, t, 1);
            assert!(c.tick(t + Duration::from_secs(1000)).is_empty());
        }
        for (title, artist) in [(" ", "Artist"), ("Title", " \t")] {
            let mut track = (*meta(Some(200.0))).clone();
            track.title = title.into();
            track.primary_artist = Some(artist.into());
            let mut c = ScrobbleClock::new();
            c.track(Some(Arc::new(track)), t);
            assert!(c.status(Status::Playing, t, 1).is_empty());
            assert!(c.tick(t + Duration::from_secs(1000)).is_empty());
        }
    }

    #[test]
    fn loading_stopped_and_repeated_playing_preserve_actual_play_time_and_start() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(200.0))), t);
        c.status(Status::Loading, t, 1);
        assert!(c.tick(t + Duration::from_secs(500)).is_empty());
        assert_eq!(
            c.status(Status::Playing, t + Duration::from_secs(500), 99)
                .len(),
            1
        );
        assert!(
            c.status(Status::Playing, t + Duration::from_secs(550), 100)
                .is_empty()
        );
        c.status(Status::Stopped, t + Duration::from_secs(560), 101);
        assert!(
            c.status(Status::Playing, t + Duration::from_secs(1000), 102)
                .is_empty()
        );
        assert!(c.tick(t + Duration::from_secs(1039)).is_empty());
        assert!(matches!(
            c.status(Status::Paused, t + Duration::from_secs(1040), 103)
                .as_slice(),
            [ScrobbleEvent::Scrobble { started_at: 99, .. }]
        ));
    }
    fn scrobbles(events: &[ScrobbleEvent]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, ScrobbleEvent::Scrobble { .. }))
            .count()
    }

    #[test]
    fn scrobbles_at_half_duration_of_play_time_once() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(200.0))), t);
        let started = c.status(Status::Playing, t, 1_767_225_600);
        assert!(matches!(started.as_slice(), [ScrobbleEvent::NowPlaying(_)]));
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(99))), 0);
        let at = c.tick(t + Duration::from_secs(100));
        assert_eq!(
            at,
            vec![ScrobbleEvent::Scrobble {
                track: meta(Some(200.0)),
                started_at: 1_767_225_600,
                duration_s: Some(200.0)
            }]
        );
        assert_eq!(
            scrobbles(&c.tick(t + Duration::from_secs(190))),
            0,
            "once per play"
        );
    }

    #[test]
    fn long_tracks_cap_at_240_seconds() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(1200.0))), t);
        c.status(Status::Playing, t, 1);
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(239))), 0);
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(240))), 1);
    }

    #[test]
    fn paused_and_buffering_time_does_not_count() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(200.0))), t);
        c.status(Status::Playing, t, 1);
        c.status(Status::Paused, t + Duration::from_secs(60), 1);
        c.status(Status::Buffering, t + Duration::from_secs(500), 1);
        c.status(Status::Playing, t + Duration::from_secs(600), 1);
        assert_eq!(
            scrobbles(&c.tick(t + Duration::from_secs(639))),
            0,
            "60 + 39 < 100"
        );
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(640))), 1);
    }

    #[test]
    fn short_tracks_and_missing_artist_never_scrobble() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(30.0))), t);
        assert_eq!(
            c.status(Status::Playing, t, 1).len(),
            1,
            "now playing still sent"
        );
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(30))), 0);
        let mut no_artist = (*meta(Some(200.0))).clone();
        no_artist.primary_artist = None;
        c.track(Some(Arc::new(no_artist)), t + Duration::from_secs(31));
        assert!(
            c.status(Status::Playing, t + Duration::from_secs(31), 1)
                .is_empty()
        );
        assert_eq!(scrobbles(&c.tick(t + Duration::from_secs(400))), 0);
    }

    #[test]
    fn skipping_before_threshold_does_not_scrobble_but_ending_at_it_does() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        c.track(Some(meta(Some(200.0))), t);
        c.status(Status::Playing, t, 1);
        assert_eq!(
            scrobbles(&c.track(Some(meta(Some(200.0))), t + Duration::from_secs(50))),
            0
        );
        c.status(Status::Playing, t + Duration::from_secs(50), 2);
        // The next track change arrives exactly at the threshold with no tick in between.
        assert_eq!(scrobbles(&c.track(None, t + Duration::from_secs(150))), 1);
    }

    #[test]
    fn repeat_one_scrobbles_each_full_play() {
        let t = Instant::now();
        let mut c = ScrobbleClock::new();
        let mut n = 0;
        for i in 0..3u64 {
            let start = t + Duration::from_secs(i * 200);
            n += scrobbles(&c.track(Some(meta(Some(200.0))), start));
            c.status(Status::Playing, start, 1);
            n += scrobbles(&c.tick(start + Duration::from_secs(199)));
        }
        assert_eq!(n, 3);
    }
}
