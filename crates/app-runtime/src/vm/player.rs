//! The player bar and queue panel, reduced from the controller's events.

use ytm_core::models::Track;
use ytm_player::{PlaybackEvent, PlaybackStatus, QueueView, Repeat};

use crate::vm::likes::LikeIndex;
use crate::vm::rows::duration_text;

#[derive(Debug, Clone, PartialEq)]
pub struct NowPlayingView {
    pub entry: Option<u64>,
    pub sleep: ytm_player::SleepTimer,
    pub track_fade: bool,
    pub queue_undo: Option<u64>,
    pub resume: Option<(u64, f64)>,
    pub has_track: bool,
    pub video_id: String,
    pub title: String,
    pub subtitle: String,
    pub album: String,
    pub source: &'static str,
    pub thumbnail: Option<String>,
    pub playing: bool,
    pub loading: bool,
    pub liked: bool,
    pub position: f64,
    pub duration: f64,
    pub elapsed: String,
    pub total: String,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub volume: f64,
    /// The player's own mute; never saved, so every start is unmuted.
    pub muted: bool,
}

impl Default for NowPlayingView {
    fn default() -> Self {
        Self {
            entry: None,
            sleep: Default::default(),
            track_fade: false,
            queue_undo: None,
            resume: None,
            has_track: false,
            video_id: String::new(),
            title: String::new(),
            subtitle: String::new(),
            album: String::new(),
            source: "",
            thumbnail: None,
            playing: false,
            loading: false,
            liked: false,
            position: 0.0,
            duration: 0.0,
            elapsed: String::new(),
            total: String::new(),
            shuffle: false,
            repeat: Repeat::Off,
            volume: 100.0,
            muted: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRowView {
    pub title: String,
    pub subtitle: String,
    pub duration_s: Option<u32>,
    pub thumbnail: Option<String>,
    pub current: bool,
    pub suggested: bool,
    pub dj: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    None,
    Now,
    Position,
    Queue,
}

#[derive(Debug, Default)]
pub struct PlayerState {
    now: NowPlayingView,
    queue: Option<QueueView>,
    track: Option<Track>,
}

fn secs(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 { v } else { 0.0 }
}

fn clock(v: f64) -> String {
    duration_text(Some(v as u32))
}

impl PlayerState {
    pub fn now(&self) -> &NowPlayingView {
        &self.now
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.track.as_ref()
    }

    /// The playing or queued track with this id, if the player knows it.
    pub fn track(&self, video_id: &str) -> Option<&Track> {
        self.track
            .iter()
            .chain(
                self.queue
                    .iter()
                    .flat_map(|q| q.items.iter().map(|i| &i.track)),
            )
            .find(|t| t.video_id == video_id)
    }

    pub fn apply(&mut self, event: &PlaybackEvent, likes: &LikeIndex) -> Change {
        match event {
            PlaybackEvent::PlaybackOptions {
                sleep,
                fade,
                undo,
                resume,
            } => {
                self.now.sleep = *sleep;
                self.now.track_fade = *fade;
                self.now.queue_undo = *undo;
                self.now.resume = *resume;
                Change::Now
            }
            PlaybackEvent::TrackChanged(Some(item)) => {
                self.now.entry = Some(item.entry);
                let t = &item.track;
                self.now.has_track = true;
                self.now.source = if item.dj {
                    "Smart DJ"
                } else if item.suggested {
                    "Radio"
                } else {
                    "Queue"
                };
                self.now.video_id = t.video_id.clone();
                self.now.title = t.title.clone();
                self.now.subtitle = t.artist_line();
                self.now.album = t.album.as_ref().map(|a| a.name.clone()).unwrap_or_default();
                self.now.thumbnail = t.thumbnail.clone();
                self.now.liked = likes.get(&t.video_id).unwrap_or(false);
                self.now.position = 0.0;
                self.now.duration = t.duration_s.map_or(0.0, f64::from);
                self.now.elapsed = clock(0.0);
                self.now.total = if self.now.duration > 0.0 {
                    clock(self.now.duration)
                } else {
                    String::new()
                };
                self.track = Some(t.clone());
                Change::Now
            }
            PlaybackEvent::TrackChanged(None) => {
                let keep = (
                    self.now.shuffle,
                    self.now.repeat,
                    self.now.volume,
                    self.now.muted,
                );
                self.now = NowPlayingView {
                    sleep: self.now.sleep,
                    track_fade: self.now.track_fade,
                    shuffle: keep.0,
                    repeat: keep.1,
                    volume: keep.2,
                    muted: keep.3,
                    ..NowPlayingView::default()
                };
                self.track = None;
                Change::Now
            }
            PlaybackEvent::State(status) => {
                if *status == PlaybackStatus::Stopped {
                    self.now.entry = None;
                }
                self.now.playing = *status == PlaybackStatus::Playing;
                self.now.loading =
                    matches!(status, PlaybackStatus::Loading | PlaybackStatus::Buffering);
                Change::Now
            }
            PlaybackEvent::Position { secs: s } => {
                self.now.position = secs(*s);
                self.now.elapsed = clock(self.now.position);
                Change::Position
            }
            PlaybackEvent::Duration { secs: s } => {
                self.now.duration = secs(*s);
                self.now.total = if self.now.duration > 0.0 {
                    clock(self.now.duration)
                } else {
                    String::new()
                };
                Change::Now
            }
            PlaybackEvent::Volume(v) => {
                self.now.volume = if v.is_finite() {
                    v.clamp(0.0, 100.0)
                } else {
                    100.0
                };
                Change::Now
            }
            PlaybackEvent::Mute(muted) => {
                self.now.muted = *muted;
                Change::Now
            }
            PlaybackEvent::QueueChanged(view) => {
                self.now.shuffle = view.shuffled;
                self.now.repeat = view.repeat;
                self.queue = Some(view.clone());
                Change::Queue
            }
            PlaybackEvent::Seeked
            | PlaybackEvent::SnapshotBoundary(_)
            | PlaybackEvent::Notice(_)
            | PlaybackEvent::DjAppended { .. }
            | PlaybackEvent::AudioStudioFailed(_) => Change::None,
        }
    }

    pub fn queue_rows(&self) -> Vec<QueueRowView> {
        let Some(q) = &self.queue else {
            return Vec::new();
        };
        q.items
            .iter()
            .enumerate()
            .skip(q.current.map_or(0, |i| i + 1))
            .map(|(i, item)| QueueRowView {
                title: item.track.title.clone(),
                subtitle: item.track.artist_line(),
                duration_s: item.track.duration_s,
                thumbnail: item.track.thumbnail.clone(),
                current: q.current == Some(i),
                suggested: item.suggested,
                dj: item.dj,
            })
            .collect()
    }

    /// Entry identities in the same upcoming-only order as queue_rows.
    pub fn queue_entries(&self) -> Vec<u64> {
        self.queue.as_ref().map_or_else(Vec::new, |q| {
            q.items
                .iter()
                .skip(q.current.map_or(0, |i| i + 1))
                .map(|i| i.entry)
                .collect()
        })
    }

    pub fn entry_at(&self, index: usize) -> Option<u64> {
        let index = self.queue_index(index)?;
        self.queue.as_ref()?.items.get(index).map(|i| i.entry)
    }

    /// Panel rows omit the played prefix and current track; controller edits use full indexes.
    pub fn queue_index(&self, row: usize) -> Option<usize> {
        let queue = self.queue.as_ref()?;
        let index = queue.current.map_or(0, |i| i + 1).checked_add(row)?;
        (index < queue.items.len()).then_some(index)
    }

    /// Returns true when the playing track's heart must change.
    pub fn set_liked(&mut self, video_id: &str, liked: bool) -> bool {
        if self.now.has_track && self.now.video_id == video_id && self.now.liked != liked {
            self.now.liked = liked;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::likes::LikeIndex;
    use ytm_core::models::{ArtistRef, Track};
    use ytm_player::{PlaybackEvent, PlaybackStatus, QueueItem, QueueView, Repeat};

    fn item(entry: u64, id: &str, suggested: bool) -> QueueItem {
        QueueItem {
            dj: false,
            entry,
            suggested,
            track: Track {
                video_id: id.into(),
                title: format!("T{entry}"),
                artists: vec![ArtistRef {
                    name: "A".into(),
                    id: None,
                }],
                album: None,
                duration_s: Some(200),
                thumbnail: None,
            },
        }
    }

    #[test]
    fn queue_identity_is_entry_based_and_matches_upcoming_projection() {
        let mut state = PlayerState::default();
        let likes = LikeIndex::default();
        let mut queue = QueueView {
            items: vec![
                item(10, "same", false),
                item(20, "same", false),
                item(30, "same", true),
            ],
            current: Some(0),
            repeat: Repeat::Off,
            shuffled: false,
        };
        state.apply(&PlaybackEvent::QueueChanged(queue.clone()), &likes);
        assert_eq!(state.queue_entries(), [20, 30]);
        assert_eq!(state.queue_rows().len(), state.queue_entries().len());
        queue.items.swap(1, 2);
        state.apply(&PlaybackEvent::QueueChanged(queue.clone()), &likes);
        assert_eq!(state.queue_entries(), [30, 20]);
        queue.items.remove(1);
        state.apply(&PlaybackEvent::QueueChanged(queue), &likes);
        assert_eq!(state.queue_entries(), [20]);
        assert_eq!(state.entry_at(0), Some(20));
    }

    #[test]
    fn playing_source_follows_the_queue_entry_and_clears_with_the_track() {
        let mut state = PlayerState::default();
        for (dj, suggested, source) in [
            (false, false, "Queue"),
            (false, true, "Radio"),
            (true, true, "Smart DJ"),
        ] {
            let mut entry = item(1, "aaaaaaaaaaa", suggested);
            entry.dj = dj;
            state.apply(
                &PlaybackEvent::TrackChanged(Some(entry)),
                &LikeIndex::default(),
            );
            assert_eq!(state.now().source, source);
        }
        state.apply(&PlaybackEvent::TrackChanged(None), &LikeIndex::default());
        assert!(state.now().source.is_empty());
    }
    #[test]
    fn album_metadata_follows_track_and_clears_when_missing() {
        let mut state = PlayerState::default();
        let likes = LikeIndex::default();
        let mut song = item(1, "aaaaaaaaaaa", false);
        song.track.album = Some(ytm_core::models::AlbumRef {
            name: "Synthetic album".into(),
            id: None,
        });
        state.apply(&PlaybackEvent::TrackChanged(Some(song)), &likes);
        assert_eq!(state.now().album, "Synthetic album");
        state.apply(
            &PlaybackEvent::TrackChanged(Some(item(2, "bbbbbbbbbbb", false))),
            &likes,
        );
        assert!(state.now().album.is_empty());
        state.apply(&PlaybackEvent::TrackChanged(None), &likes);
        assert!(state.now().album.is_empty());
    }

    #[test]
    fn track_state_position_and_queue() {
        let mut likes = LikeIndex::default();
        likes.set("bbbbbbbbbbb", true);
        let mut p = PlayerState::default();
        assert_eq!(
            p.apply(
                &PlaybackEvent::TrackChanged(Some(item(2, "bbbbbbbbbbb", false))),
                &likes
            ),
            Change::Now
        );
        assert!(p.now().has_track && p.now().liked);
        assert_eq!(p.now().subtitle, "A");
        assert_eq!(
            p.apply(&PlaybackEvent::State(PlaybackStatus::Loading), &likes),
            Change::Now
        );
        assert!(p.now().loading && !p.now().playing);
        p.apply(&PlaybackEvent::State(PlaybackStatus::Playing), &likes);
        assert!(p.now().playing && !p.now().loading);
        assert_eq!(
            p.apply(&PlaybackEvent::Duration { secs: 200.0 }, &likes),
            Change::Now
        );
        assert_eq!(
            p.apply(&PlaybackEvent::Position { secs: 65.4 }, &likes),
            Change::Position
        );
        assert_eq!(
            (p.now().elapsed.as_str(), p.now().total.as_str()),
            ("1:05", "3:20")
        );
        let view = QueueView {
            items: vec![
                item(1, "aaaaaaaaaaa", false),
                item(2, "bbbbbbbbbbb", false),
                item(3, "ccccccccccc", true),
            ],
            current: Some(1),
            repeat: Repeat::All,
            shuffled: true,
        };
        assert_eq!(
            p.apply(&PlaybackEvent::QueueChanged(view), &likes),
            Change::Queue
        );
        assert!(p.now().shuffle && p.now().repeat == Repeat::All);
        let rows = p.queue_rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].current && rows[0].suggested);
        assert_eq!(duration_text(rows[0].duration_s), "3:20");
        assert_eq!(p.entry_at(0), Some(3));
        assert_eq!(p.queue_index(0), Some(2));
        assert_eq!(p.entry_at(9), None);
        assert!(p.set_liked("bbbbbbbbbbb", false));
        assert!(!p.set_liked("zzzzzzzzzzz", true));
        assert_eq!(
            p.apply(&PlaybackEvent::TrackChanged(None), &likes),
            Change::Now
        );
        assert!(!p.now().has_track && p.now().title.is_empty());
    }

    #[test]
    fn bad_numbers_never_reach_the_view() {
        let likes = LikeIndex::default();
        let mut p = PlayerState::default();
        p.apply(&PlaybackEvent::Position { secs: f64::NAN }, &likes);
        p.apply(&PlaybackEvent::Duration { secs: -5.0 }, &likes);
        p.apply(&PlaybackEvent::Volume(140.0), &likes);
        assert_eq!(
            (p.now().position, p.now().duration, p.now().volume),
            (0.0, 0.0, 100.0)
        );
    }

    #[test]
    fn ticks_and_notices_leave_queue_unchanged() {
        let likes = LikeIndex::default();
        let mut p = PlayerState::default();
        assert!(p.queue_rows().is_empty());
        assert_eq!(p.entry_at(0), None);
        p.apply(
            &PlaybackEvent::QueueChanged(QueueView {
                items: vec![item(7, "aaaaaaaaaaa", true)],
                current: Some(0),
                repeat: Repeat::One,
                shuffled: false,
            }),
            &likes,
        );
        let rows = p.queue_rows();
        assert_eq!(
            p.apply(&PlaybackEvent::Position { secs: 1.25 }, &likes),
            Change::Position
        );
        assert_eq!(p.queue_rows(), rows);
        assert_eq!(p.entry_at(0), None);
        assert!(rows.is_empty());
        let now = p.now().clone();
        assert_eq!(p.apply(&PlaybackEvent::Seeked, &likes), Change::None);
        assert_eq!(
            p.apply(
                &PlaybackEvent::Notice(ytm_player::Notice::SignedOut),
                &likes
            ),
            Change::None
        );
        assert_eq!(p.now(), &now);
        assert_eq!(p.queue_rows(), rows);
    }

    #[test]
    fn unknown_track_and_clear_preserve_controls() {
        let likes = LikeIndex::default();
        let mut p = PlayerState::default();
        let mut song = item(1, "aaaaaaaaaaa", false);
        song.track.duration_s = None;
        p.apply(&PlaybackEvent::TrackChanged(Some(song.clone())), &likes);
        assert_eq!(p.current_track(), Some(&song.track));
        assert!(!p.now().liked);
        assert!(p.now().total.is_empty());
        assert!(p.set_liked("aaaaaaaaaaa", true));
        assert!(!p.set_liked("aaaaaaaaaaa", true));
        for (status, loading) in [
            (PlaybackStatus::Buffering, true),
            (PlaybackStatus::Paused, false),
            (PlaybackStatus::Stopped, false),
        ] {
            p.apply(&PlaybackEvent::State(status), &likes);
            assert_eq!(p.now().loading, loading);
            assert!(!p.now().playing);
        }
        p.apply(
            &PlaybackEvent::QueueChanged(QueueView {
                items: vec![song],
                current: Some(0),
                repeat: Repeat::One,
                shuffled: true,
            }),
            &likes,
        );
        p.apply(&PlaybackEvent::Volume(35.0), &likes);
        p.apply(&PlaybackEvent::Mute(true), &likes);
        p.apply(&PlaybackEvent::TrackChanged(None), &likes);
        assert!(p.current_track().is_none());
        assert!(!p.set_liked("aaaaaaaaaaa", true));
        assert_eq!(
            p.now(),
            &NowPlayingView {
                shuffle: true,
                repeat: Repeat::One,
                volume: 35.0,
                muted: true,
                ..NowPlayingView::default()
            }
        );
    }

    #[test]
    fn nonfinite_times_and_volume_are_sanitized() {
        let likes = LikeIndex::default();
        let mut p = PlayerState::default();
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            p.apply(&PlaybackEvent::Position { secs: invalid }, &likes);
            p.apply(&PlaybackEvent::Duration { secs: invalid }, &likes);
            assert_eq!((p.now().position, p.now().duration), (0.0, 0.0));
            assert_eq!(p.now().elapsed, "0:00");
            assert!(p.now().total.is_empty());
        }
        for (input, expected) in [
            (f64::NAN, 100.0),
            (f64::INFINITY, 100.0),
            (f64::NEG_INFINITY, 100.0),
            (-1.0, 0.0),
            (42.0, 42.0),
        ] {
            p.apply(&PlaybackEvent::Volume(input), &likes);
            assert_eq!(p.now().volume, expected);
        }
    }
}
