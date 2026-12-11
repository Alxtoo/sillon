use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum RawEvent {
    Shutdown,
    StartFile {
        entry_id: i64,
    },
    FileLoaded,
    Seek,
    PlaybackRestart,
    AudioFilterError,
    AudioReconfig,
    AudioUnderrun,
    EndFile {
        reason: i32,
        error: Option<String>,
        entry_id: i64,
    },
    PropertyDouble {
        name: String,
        value: f64,
    },
    PropertyFlag {
        name: String,
        value: bool,
    },
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Loading,
    Playing,
    Paused,
    Buffering,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EndReason {
    Eof,
    Stopped,
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    AudioStudioFailed(bool),
    State(PlaybackState),
    Position { secs: f64 },
    Duration { secs: f64 },
    Volume(f64),
    Mute(bool),
    Seeked,
    TrackStarted { entry_id: i64 },
    Ended { reason: EndReason, entry_id: i64 },
}

const POSITION_INTERVAL: Duration = Duration::from_millis(250);

/// Turns raw mpv events into `PlayerEvent`s: derived state, about 4 positions per second.
pub struct EventMapper {
    seeking: bool,
    loading: bool,
    loaded: bool,
    paused: bool,
    buffering: bool,
    idle: bool,
    last_state: Option<PlaybackState>,
    last_position: Option<Instant>,
}

impl Default for EventMapper {
    fn default() -> Self {
        Self {
            seeking: false,
            loading: false,
            loaded: false,
            paused: false,
            buffering: false,
            idle: true,
            last_state: None,
            last_position: None,
        }
    }
}

impl EventMapper {
    fn state(&self) -> PlaybackState {
        if self.loading {
            PlaybackState::Loading
        } else if self.idle || !self.loaded {
            PlaybackState::Idle
        } else if self.paused {
            PlaybackState::Paused
        } else if self.buffering || self.seeking {
            PlaybackState::Buffering
        } else {
            PlaybackState::Playing
        }
    }

    fn emit_state(&mut self, out: &mut Vec<PlayerEvent>) {
        let s = self.state();
        if self.last_state != Some(s) {
            self.last_state = Some(s);
            out.push(PlayerEvent::State(s));
        }
    }

    pub fn map(&mut self, raw: RawEvent, now: Instant) -> Vec<PlayerEvent> {
        let mut out = Vec::new();
        match raw {
            RawEvent::StartFile { entry_id } => {
                self.seeking = false;
                self.last_position = None;
                self.loaded = false;
                self.loading = true;
                self.idle = false;
                out.push(PlayerEvent::TrackStarted { entry_id });
                self.emit_state(&mut out);
            }
            RawEvent::FileLoaded => {
                self.loaded = true;
                self.idle = false;
                self.loading = false;
                self.emit_state(&mut out);
            }
            RawEvent::Seek => {
                self.seeking = true;
                self.last_position = None;
                if self.loaded {
                    self.emit_state(&mut out);
                }
            }
            RawEvent::PlaybackRestart => {
                self.loading = false;
                let seeking = std::mem::take(&mut self.seeking);
                self.emit_state(&mut out);
                if seeking {
                    self.last_position = None;
                    out.push(PlayerEvent::Seeked);
                }
            }
            RawEvent::EndFile {
                reason,
                error,
                entry_id,
            } => {
                self.loaded = false;
                self.seeking = false;
                self.loading = false;
                let reason = match reason {
                    0 => Some(EndReason::Eof),
                    2 | 3 => Some(EndReason::Stopped),
                    4 => Some(EndReason::Error(
                        error.unwrap_or_else(|| "playback error".into()),
                    )),
                    _ => None,
                };
                if let Some(reason) = reason {
                    out.push(PlayerEvent::Ended { reason, entry_id });
                }
            }
            RawEvent::PropertyDouble { name, value } => match name.as_str() {
                "time-pos" => {
                    if self
                        .last_position
                        .is_none_or(|t| now.duration_since(t) >= POSITION_INTERVAL)
                    {
                        self.last_position = Some(now);
                        out.push(PlayerEvent::Position { secs: value });
                    }
                }
                "duration" => out.push(PlayerEvent::Duration { secs: value }),
                "volume" => out.push(PlayerEvent::Volume(value)),
                _ => {}
            },
            RawEvent::PropertyFlag { name, value } => {
                match name.as_str() {
                    "pause" => self.paused = value,
                    "paused-for-cache" => self.buffering = value,
                    "idle-active" => self.idle = value,
                    "mute" => {
                        out.push(PlayerEvent::Mute(value));
                        return out;
                    }
                    _ => return out,
                }
                self.emit_state(&mut out);
            }
            RawEvent::Shutdown
            | RawEvent::Other
            | RawEvent::AudioFilterError
            | RawEvent::AudioReconfig
            | RawEvent::AudioUnderrun => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn pos(v: f64) -> RawEvent {
        RawEvent::PropertyDouble {
            name: "time-pos".into(),
            value: v,
        }
    }

    #[test]
    fn initial_properties_do_not_report_playing() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        assert_eq!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "pause".into(),
                    value: false
                },
                t
            ),
            vec![PlayerEvent::State(PlaybackState::Idle)]
        );
        assert!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "idle-active".into(),
                    value: false
                },
                t
            )
            .is_empty()
        );
        assert!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "pause".into(),
                    value: true
                },
                t
            )
            .is_empty()
        );
    }

    #[test]
    fn lifecycle_states() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        assert_eq!(
            m.map(RawEvent::StartFile { entry_id: 1 }, t),
            vec![
                PlayerEvent::TrackStarted { entry_id: 1 },
                PlayerEvent::State(PlaybackState::Loading)
            ]
        );
        assert_eq!(
            m.map(RawEvent::FileLoaded, t),
            vec![PlayerEvent::State(PlaybackState::Playing)]
        );
        assert_eq!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "pause".into(),
                    value: true
                },
                t
            ),
            vec![PlayerEvent::State(PlaybackState::Paused)]
        );
        assert_eq!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "pause".into(),
                    value: false
                },
                t
            ),
            vec![PlayerEvent::State(PlaybackState::Playing)]
        );
        assert_eq!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "paused-for-cache".into(),
                    value: true
                },
                t
            ),
            vec![PlayerEvent::State(PlaybackState::Buffering)]
        );
    }

    #[test]
    fn repeated_state_is_not_reemitted() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        m.map(RawEvent::FileLoaded, t);
        assert!(m.map(RawEvent::PlaybackRestart, t).is_empty());
    }

    #[test]
    fn position_is_throttled_but_seek_resets() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        assert_eq!(
            m.map(pos(1.0), t),
            vec![PlayerEvent::Position { secs: 1.0 }]
        );
        assert!(m.map(pos(1.1), t + Duration::from_millis(100)).is_empty());
        assert_eq!(
            m.map(pos(1.3), t + Duration::from_millis(260)),
            vec![PlayerEvent::Position { secs: 1.3 }]
        );
        assert!(
            m.map(RawEvent::Seek, t + Duration::from_millis(270))
                .is_empty()
        );
        assert!(
            m.map(RawEvent::PlaybackRestart, t + Duration::from_millis(275))
                .contains(&PlayerEvent::Seeked)
        );
        assert_eq!(
            m.map(pos(30.0), t + Duration::from_millis(280)),
            vec![PlayerEvent::Position { secs: 30.0 }]
        );
    }

    #[test]
    fn seek_completion_is_once_and_cleared_on_file_change() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        m.map(RawEvent::FileLoaded, t);
        assert_eq!(
            m.map(RawEvent::Seek, t),
            vec![PlayerEvent::State(PlaybackState::Buffering)]
        );
        assert_eq!(
            m.map(RawEvent::PlaybackRestart, t),
            vec![
                PlayerEvent::State(PlaybackState::Playing),
                PlayerEvent::Seeked
            ]
        );
        assert!(m.map(RawEvent::PlaybackRestart, t).is_empty());
        m.map(RawEvent::Seek, t);
        m.map(
            RawEvent::EndFile {
                entry_id: 1,
                reason: 2,
                error: None,
            },
            t,
        );
        assert!(
            !m.map(RawEvent::PlaybackRestart, t)
                .contains(&PlayerEvent::Seeked)
        );
        m.map(RawEvent::Seek, t);
        m.map(RawEvent::StartFile { entry_id: 1 }, t);
        m.map(RawEvent::FileLoaded, t);
        assert!(m.map(RawEvent::PlaybackRestart, t).is_empty());
    }

    #[test]
    fn end_reasons() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        assert_eq!(
            m.map(
                RawEvent::EndFile {
                    entry_id: 1,
                    reason: 0,
                    error: None
                },
                t
            ),
            vec![PlayerEvent::Ended {
                reason: EndReason::Eof,
                entry_id: 1
            }]
        );
        assert_eq!(
            m.map(
                RawEvent::EndFile {
                    entry_id: 1,
                    reason: 2,
                    error: None
                },
                t
            ),
            vec![PlayerEvent::Ended {
                reason: EndReason::Stopped,
                entry_id: 1
            }]
        );
        assert_eq!(
            m.map(
                RawEvent::EndFile {
                    entry_id: 1,
                    reason: 4,
                    error: Some("loading failed".into())
                },
                t
            ),
            vec![PlayerEvent::Ended {
                reason: EndReason::Error("loading failed".into()),
                entry_id: 1
            }]
        );
        assert!(
            m.map(
                RawEvent::EndFile {
                    entry_id: 1,
                    reason: 5,
                    error: None
                },
                t
            )
            .is_empty()
        );
    }

    #[test]
    fn duration_and_volume_pass_through() {
        let mut m = EventMapper::default();
        let t = Instant::now();
        assert_eq!(
            m.map(
                RawEvent::PropertyDouble {
                    name: "duration".into(),
                    value: 200.0
                },
                t
            ),
            vec![PlayerEvent::Duration { secs: 200.0 }]
        );
        assert_eq!(
            m.map(
                RawEvent::PropertyDouble {
                    name: "volume".into(),
                    value: 80.0
                },
                t
            ),
            vec![PlayerEvent::Volume(80.0)]
        );
        assert_eq!(
            m.map(
                RawEvent::PropertyFlag {
                    name: "mute".into(),
                    value: true
                },
                t
            ),
            vec![PlayerEvent::Mute(true)]
        );
    }
}
