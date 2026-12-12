//! Session-only envelopes. Timing and playlist changes share the controller's single writer.
use super::*;
use tokio::time::Instant;

const TRACK_FADE: f64 = 3.;
const SLEEP_FADE: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(40);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SleepTimer {
    #[default]
    Off,
    Minutes(u8),
    /// Queue entry, so a delayed click cannot arm the next song.
    EndOfTrack(u64),
}

#[derive(Default)]
pub(super) struct Transitions {
    pub(super) sleep: SleepTimer,
    deadline: Option<Instant>,
    pub(super) fade: bool,
    pub(super) fade_in: bool,
    pub(super) duration: Option<f64>,
    pub(super) seeking: bool,
    pub(super) touched: bool,
    applied: Option<(i64, f64)>,
    failed: bool,
}

impl Transitions {
    pub(super) fn at_end(&self) -> bool {
        matches!(self.sleep, SleepTimer::EndOfTrack(_))
    }
}

impl<E: Engine, S: Streams, R: Radio, H: History, Q: QueueStore> Actor<E, S, R, H, Q> {
    pub(super) fn report_options(&mut self) {
        self.transitions.touched = true;
        self.emit(PlaybackEvent::PlaybackOptions {
            sleep: self.transitions.sleep,
            fade: self.transitions.fade,
            undo: self.session.undo.as_ref().map(|(token, _)| *token),
            resume: self.session.resume,
        });
    }

    pub(super) fn set_sleep_timer(&mut self, sleep: SleepTimer) {
        let was_end = self.transitions.at_end();
        self.transitions.deadline = match sleep {
            SleepTimer::Minutes(m @ (15 | 30 | 45 | 60)) => {
                Some(Instant::now() + Duration::from_secs(u64::from(m) * 60))
            }
            SleepTimer::EndOfTrack(entry)
                if self.queue.current().map(|q| q.entry) == Some(entry)
                    && (self.playing.is_some() || self.loading) =>
            {
                None
            }
            SleepTimer::Off => None,
            _ => return,
        };
        self.transitions.sleep = sleep;
        self.report_options();
        if was_end != self.transitions.at_end() {
            // Invalidate even an in-flight prefetch before it can reach mpv.
            self.prefetch();
        }
    }

    pub(super) fn pause_at_end(&mut self) {
        self.want_paused = true;
        self.leave_current(Outcome::Completed);
        self.reset_playback();
        self.position = 0.;
        self.dirty = true;
        if self.queue.advance(Advance::Natural).is_some() {
            self.after_edit();
            self.start_current(0., true);
        } else {
            self.emit(PlaybackEvent::Position { secs: 0. });
            self.emit(PlaybackEvent::State(PlaybackStatus::Paused));
        }
    }

    pub(super) fn reset_track_fade(&mut self) {
        self.apply_fade(1.);
        self.transitions.failed = false;
        self.transitions.duration = None;
        self.transitions.fade_in = false;
        self.transitions.seeking = false;
    }

    fn apply_fade(&mut self, amplitude: f64) {
        if self.transitions.failed {
            return;
        }
        let desired = self
            .playing
            .as_ref()
            .filter(|_| amplitude < 1.)
            .map(|p| (p.player_id, amplitude));
        if desired == self.transitions.applied {
            return;
        }
        let (id, _) = desired.or(self.transitions.applied).unwrap();
        match self.deps.engine.set_fade(id, amplitude) {
            Ok(()) => self.transitions.applied = desired,
            Err(e) => {
                self.engine_error("fade", &e);
                self.transitions.failed = true;
                if self.transitions.applied.take().is_some()
                    && let Err(e) = self.deps.engine.set_fade(id, 1.)
                {
                    self.engine_error("restore gain", &e);
                }
            }
        }
    }

    pub(super) fn update_fade(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let mut amplitude: f64 = 1.;
        let mut wake = None;
        if let Some(deadline) = self.transitions.deadline {
            if now >= deadline {
                self.set_sleep_timer(SleepTimer::Off);
                self.want_paused = true;
                if self.playing.is_some()
                    && let Err(e) = self.deps.engine.set_paused(true)
                {
                    self.engine_error("pause", &e);
                    self.stop_playback();
                }
            } else if deadline - now > SLEEP_FADE {
                wake = Some(deadline - SLEEP_FADE);
            } else {
                amplitude = (deadline - now).as_secs_f64() / SLEEP_FADE.as_secs_f64();
                wake = Some(deadline.min(now + STEP));
            }
        }
        if !self.playing.as_ref().is_some_and(|p| p.started) || !self.is_playing {
            amplitude = 1.;
        } else if !self.transitions.seeking && !self.transitions.failed {
            let end = self.transitions.at_end();
            let outgoing = end || (self.transitions.fade && self.queue.peek_next().is_some());
            let duration = self
                .transitions
                .duration
                .filter(|s| s.is_finite() && *s > 0.)
                .or_else(|| self.queue.current()?.track.duration_s.map(f64::from))
                .filter(|s| *s > 0.);
            let window = if end {
                SLEEP_FADE.as_secs_f64()
            } else {
                TRACK_FADE
            };
            if self.transitions.fade_in
                || (outgoing && duration.is_some_and(|s| s - self.position <= window + 0.3))
            {
                let position = self
                    .deps
                    .engine
                    .fade_position()
                    .filter(|s| s.is_finite() && *s >= 0.)
                    .unwrap_or(self.position);
                if self.transitions.fade_in {
                    let length = duration.map_or(TRACK_FADE, |s| TRACK_FADE.min(s / 2.));
                    amplitude = amplitude.min(position / length);
                    self.transitions.fade_in = position < length;
                }
                if outgoing && let Some(s) = duration {
                    amplitude = amplitude.min(((s - position) / window.min(s / 2.)).max(0.));
                }
                wake = Some(wake.map_or(now + STEP, |w| w.min(now + STEP)));
            }
        }
        self.apply_fade(amplitude);
        wake
    }
}
