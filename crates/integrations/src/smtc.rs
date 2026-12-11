//! Windows media controls, with pure snapshot projection and push scheduling.

use crate::MediaAction;
use crate::{
    ArtworkUrl,
    hub::{Snapshot, Status, TrackMeta},
};
use std::{marker::PhantomData, rc::Rc, sync::Arc};
use tokio::time::Instant;
use windows::{
    Foundation::{TimeSpan, TypedEventHandler, Uri},
    Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsDisplayUpdater, SystemMediaTransportControlsTimelineProperties,
    },
    Storage::Streams::RandomAccessStreamReference,
    Win32::{Foundation::HWND, System::WinRT::ISystemMediaTransportControlsInterop},
    core::{HSTRING, Result},
};

#[derive(Debug, Clone, PartialEq)]
pub struct SmtcView {
    pub status: SmtcStatus,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub thumbnail: Option<String>,
    pub timeline: Option<Timeline>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timeline {
    pub duration_s: f64,
    pub position_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcStatus {
    Closed,
    Changing,
    Playing,
    Paused,
    Stopped,
}

/// The sized `https://` artwork Windows media controls (and the stream widget) show.
pub fn cover(track: &TrackMeta, artwork: &ArtworkUrl) -> Option<String> {
    track
        .thumbnail
        .as_deref()
        .filter(|url| url.starts_with("https://"))
        .and_then(|url| artwork(url, 300))
        .filter(|url| url.starts_with("https://"))
}

impl SmtcView {
    pub fn from_snapshot(s: &Snapshot, now: Instant, artwork: &ArtworkUrl) -> Self {
        let track = s.track.as_deref();
        Self {
            status: if track.is_none() {
                SmtcStatus::Closed
            } else {
                match s.status {
                    Status::Loading | Status::Buffering => SmtcStatus::Changing,
                    Status::Playing => SmtcStatus::Playing,
                    Status::Paused => SmtcStatus::Paused,
                    Status::Stopped => SmtcStatus::Stopped,
                }
            },
            title: track.map_or_else(String::new, |t| t.title.clone()),
            artist: track.map_or_else(String::new, |t| t.artist.clone()),
            album: track.and_then(|t| t.album.clone()).unwrap_or_default(),
            thumbnail: track.and_then(|t| cover(t, artwork)),
            timeline: track
                .and(s.duration_s)
                .filter(|d| d.is_finite() && *d > 0.)
                .map(|duration_s| Timeline {
                    duration_s,
                    position_s: s.position_now(now).min(duration_s),
                }),
        }
    }
}

#[derive(Debug, Default)]
pub struct SmtcPolicy {
    last: Option<Snapshot>,
    timeline_at: Option<Instant>,
    seek_position: Option<(u64, Instant)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SmtcPush {
    pub metadata: bool,
    pub status: bool,
    pub timeline: bool,
}

impl SmtcPolicy {
    pub fn seek_deadline(&self) -> Option<Instant> {
        self.seek_position.map(|(_, deadline)| deadline)
    }

    pub fn plan(&mut self, s: &Snapshot, now: Instant) -> SmtcPush {
        let mut corrected_seek = false;
        if let Some(previous) = &self.last {
            if previous.play != s.play {
                self.seek_position = None;
            } else if previous.seeks != s.seeks {
                self.seek_position = Some((s.positions, now + std::time::Duration::from_secs(2)));
            } else if self
                .seek_position
                .is_some_and(|(positions, deadline)| s.positions != positions || now >= deadline)
            {
                // State-derived anchors cannot settle a seek before a fresh Position.
                self.seek_position = None;
                corrected_seek = true;
            }
        }
        let track = self
            .last
            .as_ref()
            .is_none_or(|p| p.play != s.play || p.track != s.track);
        let status = track || self.last.as_ref().is_none_or(|p| p.status != s.status);
        let timeline = status
            || corrected_seek
            || self
                .last
                .as_ref()
                .is_none_or(|p| p.seeks != s.seeks || p.duration_s != s.duration_s)
            || (s.status == Status::Playing
                && self
                    .timeline_at
                    .is_none_or(|at| now.saturating_duration_since(at).as_secs_f64() >= 1.));
        if timeline {
            self.timeline_at = Some(now);
        }
        self.last = Some(s.clone());
        SmtcPush {
            metadata: track || status,
            status,
            timeline,
        }
    }
}

trait DisplayUpdater {
    fn clear(&self) -> windows::core::Result<()>;
    fn metadata(&self, view: &SmtcView) -> windows::core::Result<()>;
    fn thumbnail(&self, url: &str) -> windows::core::Result<()>;
    fn update(&self) -> windows::core::Result<()>;
}

fn update_display(updater: &impl DisplayUpdater, view: &SmtcView) -> Result<()> {
    // Clear first: an absent or failed thumbnail must never retain the previous play's art.
    updater.clear()?;
    if view.status != SmtcStatus::Closed {
        updater.metadata(view)?;
        if let Some(url) = &view.thumbnail
            && updater.thumbnail(url).is_err()
        {
            tracing::debug!("could not set media controls artwork");
        }
    }
    updater.update()
}

impl DisplayUpdater for SystemMediaTransportControlsDisplayUpdater {
    fn clear(&self) -> Result<()> {
        self.ClearAll()
    }
    fn metadata(&self, view: &SmtcView) -> Result<()> {
        self.SetType(MediaPlaybackType::Music)?;
        let music = self.MusicProperties()?;
        music.SetTitle(&HSTRING::from(&view.title))?;
        music.SetArtist(&HSTRING::from(&view.artist))?;
        music.SetAlbumTitle(&HSTRING::from(&view.album))
    }
    fn thumbnail(&self, url: &str) -> Result<()> {
        let uri = Uri::CreateUri(&HSTRING::from(url))?;
        self.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)
    }
    fn update(&self) -> Result<()> {
        self.Update()
    }
}

/// UI-thread owned, including teardown; callbacks only enqueue media actions.
pub struct Smtc {
    controls: SystemMediaTransportControls,
    button: Option<i64>,
    seek: Option<i64>,
    _ui_thread: PhantomData<Rc<()>>,
}

impl Smtc {
    /// Call on the STA UI thread with the live application window's HWND.
    pub fn new(
        hwnd: isize,
        on_action: impl Fn(MediaAction) + Send + Sync + 'static,
    ) -> Result<Self> {
        let interop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()?;
        // SAFETY: the caller supplies its live HWND on the owning STA UI thread.
        let controls: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(HWND(hwnd as _))? };
        let mut smtc = Self {
            controls,
            button: None,
            seek: None,
            _ui_thread: PhantomData,
        };
        // Creation is inert until the UI applies the latest configuration.
        smtc.set_enabled(false)?;
        smtc.controls.SetIsPlayEnabled(true)?;
        smtc.controls.SetIsPauseEnabled(true)?;
        smtc.controls.SetIsNextEnabled(true)?;
        smtc.controls.SetIsPreviousEnabled(true)?;
        smtc.controls
            .DisplayUpdater()?
            .SetType(MediaPlaybackType::Music)?;
        let action = Arc::new(on_action);
        let buttons = action.clone();
        smtc.button = Some(smtc.controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, args| {
            let button = args.ok()?.Button()?;
            let action = match button {
                SystemMediaTransportControlsButton::Play => Some(MediaAction::Play),
                SystemMediaTransportControlsButton::Pause => Some(MediaAction::Pause),
                SystemMediaTransportControlsButton::Next => Some(MediaAction::Next),
                SystemMediaTransportControlsButton::Previous => Some(MediaAction::Previous),
                _ => None,
            };
            if let Some(action) = action {
                buttons(action);
            }
            Ok(())
        }))?);
        smtc.seek = Some(
            smtc.controls
                .PlaybackPositionChangeRequested(&TypedEventHandler::<
                    SystemMediaTransportControls,
                    PlaybackPositionChangeRequestedEventArgs,
                >::new(move |_, args| {
                    action(MediaAction::Seek(
                        args.ok()?.RequestedPlaybackPosition()?.Duration as f64 / 10_000_000.,
                    ));
                    Ok(())
                }))?,
        );
        Ok(smtc)
    }

    pub fn set_enabled(&self, on: bool) -> Result<()> {
        self.controls.SetIsEnabled(on)
    }

    pub fn apply(&self, view: &SmtcView, push: SmtcPush) -> Result<()> {
        if push.metadata {
            update_display(&self.controls.DisplayUpdater()?, view)?;
        }
        if push.status {
            self.controls.SetPlaybackStatus(match view.status {
                SmtcStatus::Closed => MediaPlaybackStatus::Closed,
                SmtcStatus::Changing => MediaPlaybackStatus::Changing,
                SmtcStatus::Playing => MediaPlaybackStatus::Playing,
                SmtcStatus::Paused => MediaPlaybackStatus::Paused,
                SmtcStatus::Stopped => MediaPlaybackStatus::Stopped,
            })?;
        }
        if push.timeline {
            let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
            let duration = view.timeline.map_or(0., |t| t.duration_s);
            let position = view.timeline.map_or(0., |t| t.position_s);
            let ticks = |s: f64| TimeSpan {
                Duration: (s.max(0.) * 10_000_000.) as i64,
            };
            timeline.SetStartTime(ticks(0.))?;
            timeline.SetEndTime(ticks(duration))?;
            timeline.SetMinSeekTime(ticks(0.))?;
            timeline.SetMaxSeekTime(ticks(duration))?;
            timeline.SetPosition(ticks(position))?;
            self.controls.UpdateTimelineProperties(&timeline)?;
        }
        Ok(())
    }
}

impl Drop for Smtc {
    fn drop(&mut self) {
        if let Some(token) = self.button.take() {
            let _ = self.controls.RemoveButtonPressed(token);
        }
        if let Some(token) = self.seek.take() {
            let _ = self.controls.RemovePlaybackPositionChangeRequested(token);
        }
        if let Ok(updater) = self.controls.DisplayUpdater() {
            let _ = updater.ClearAll();
            let _ = updater.Update();
        }
        let _ = self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        let _ = self.set_enabled(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::Tracker;
    use std::{sync::Arc, time::Duration};

    fn snapshot() -> Snapshot {
        Snapshot {
            track: Some(Arc::new(TrackMeta {
                video_id: "fake-video".into(),
                title: "Title".into(),
                artist: "Artist".into(),
                primary_artist: None,
                album: Some("Album".into()),
                duration_s: Some(120.),
                thumbnail: Some("https://example.invalid/art".into()),
            })),
            play: 1,
            status: Status::Playing,
            position_s: 10.,
            position_at: Instant::now(),
            duration_s: Some(120.),
            seeks: 0,
            positions: 0,
            volume: None,
            muted: false,
        }
    }

    fn artwork() -> ArtworkUrl {
        Arc::new(|url, size| {
            assert_eq!(size, 300);
            Some(url.into())
        })
    }

    #[test]
    fn view_projects_metadata_status_and_closed() {
        let mut s = snapshot();
        let view = SmtcView::from_snapshot(&s, s.position_at, &artwork());
        assert_eq!(
            (&*view.title, &*view.artist, &*view.album),
            ("Title", "Artist", "Album")
        );
        assert_eq!(view.status, SmtcStatus::Playing);
        for (status, expected) in [
            (Status::Loading, SmtcStatus::Changing),
            (Status::Buffering, SmtcStatus::Changing),
            (Status::Paused, SmtcStatus::Paused),
            (Status::Stopped, SmtcStatus::Stopped),
        ] {
            s.status = status;
            assert_eq!(
                SmtcView::from_snapshot(&s, s.position_at, &artwork()).status,
                expected
            );
        }
        let empty = Tracker::new(s.position_at).snapshot().clone();
        let closed = SmtcView::from_snapshot(&empty, s.position_at, &artwork());
        assert_eq!(closed.status, SmtcStatus::Closed);
        assert!(closed.title.is_empty() && closed.thumbnail.is_none() && closed.timeline.is_none());
    }

    #[test]
    fn view_rejects_insecure_artwork_before_and_after_sizing() {
        let mut s = snapshot();
        assert!(
            SmtcView::from_snapshot(&s, s.position_at, &artwork())
                .thumbnail
                .is_some()
        );
        Arc::make_mut(s.track.as_mut().unwrap()).thumbnail =
            Some("http://example.invalid/art".into());
        let never: ArtworkUrl = Arc::new(|_, _| panic!("insecure input must be dropped"));
        assert!(
            SmtcView::from_snapshot(&s, s.position_at, &never)
                .thumbnail
                .is_none()
        );
        Arc::make_mut(s.track.as_mut().unwrap()).thumbnail =
            Some("https://example.invalid/art".into());
        let insecure: ArtworkUrl = Arc::new(|_, _| Some("file:///fake".into()));
        assert!(
            SmtcView::from_snapshot(&s, s.position_at, &insecure)
                .thumbnail
                .is_none()
        );
    }

    #[test]
    fn timeline_requires_valid_duration_and_extrapolates_only_playing() {
        let mut s = snapshot();
        let now = s.position_at + Duration::from_secs(2);
        assert_eq!(
            SmtcView::from_snapshot(&s, now, &artwork())
                .timeline
                .unwrap()
                .position_s,
            12.
        );
        s.status = Status::Paused;
        assert_eq!(
            SmtcView::from_snapshot(&s, now, &artwork())
                .timeline
                .unwrap()
                .position_s,
            10.
        );
        s.position_s = 500.;
        assert_eq!(
            SmtcView::from_snapshot(&s, now, &artwork())
                .timeline
                .unwrap()
                .position_s,
            120.
        );
        s.position_s = -5.;
        assert_eq!(
            SmtcView::from_snapshot(&s, now, &artwork())
                .timeline
                .unwrap()
                .position_s,
            0.
        );
        for duration in [
            None,
            Some(0.),
            Some(-1.),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            s.duration_s = duration;
            assert!(
                SmtcView::from_snapshot(&s, now, &artwork())
                    .timeline
                    .is_none()
            );
        }
    }

    #[test]
    fn policy_initial_track_pause_seek_and_idle() {
        let mut s = snapshot();
        let now = s.position_at;
        let all = SmtcPush {
            metadata: true,
            status: true,
            timeline: true,
        };
        let mut p = SmtcPolicy::default();
        assert_eq!(p.plan(&s, now), all);
        assert_eq!(
            p.plan(&s, now + Duration::from_millis(999)),
            SmtcPush::default()
        );
        assert_eq!(
            p.plan(&s, now + Duration::from_secs(1)),
            SmtcPush {
                timeline: true,
                ..Default::default()
            }
        );
        s.seeks += 1;
        assert!(p.plan(&s, now + Duration::from_millis(1001)).timeline);
        s.status = Status::Paused;
        let paused = p.plan(&s, now + Duration::from_millis(1002));
        assert!(paused.status && paused.timeline);
        s.positions += 1;
        assert!(p.plan(&s, now + Duration::from_millis(1003)).timeline);
        assert_eq!(
            p.plan(&s, now + Duration::from_secs(10)),
            SmtcPush::default()
        );
        s.play += 1;
        assert_eq!(p.plan(&s, now + Duration::from_secs(11)), all);
        s.duration_s = Some(150.);
        assert!(p.plan(&s, now + Duration::from_secs(11)).timeline);
        s.track = None;
        assert_eq!(p.plan(&s, now + Duration::from_secs(11)), all);
    }

    #[test]
    fn seek_before_position_corrects_paused_and_playing_timelines() {
        use ytm_player::{PlaybackEvent, PlaybackStatus};
        for status in [PlaybackStatus::Paused, PlaybackStatus::Playing] {
            for position in [150., 5.] {
                for coalesced in [false, true] {
                    let t = Instant::now();
                    let mut tracker = Tracker::new(t);
                    tracker.apply(&PlaybackEvent::State(status), t, 1000);
                    tracker.apply(&PlaybackEvent::Position { secs: 20. }, t, 1000);
                    let project = |tracker: &Tracker| {
                        let mut s = tracker.snapshot().clone();
                        s.track = snapshot().track;
                        s.duration_s = Some(200.);
                        s
                    };
                    let mut policy = SmtcPolicy::default();
                    policy.plan(&project(&tracker), t);
                    tracker.apply(&PlaybackEvent::Seeked, t, 1000);
                    if !coalesced {
                        assert!(policy.plan(&project(&tracker), t).timeline);
                    }
                    let at = t + Duration::from_millis(100);
                    tracker.apply(&PlaybackEvent::Position { secs: position }, at, 1000);
                    let s = project(&tracker);
                    assert!(
                        policy.plan(&s, at).timeline,
                        "{status:?}, {position}, {coalesced}"
                    );
                    assert_eq!(
                        SmtcView::from_snapshot(&s, at, &artwork())
                            .timeline
                            .unwrap()
                            .position_s,
                        position
                    );
                    assert!(!policy.plan(&s, at).timeline);
                }
            }
        }
    }

    #[test]
    fn paused_seek_falls_back_once_and_state_changes_do_not_settle_it() {
        let mut s = snapshot();
        s.status = Status::Paused;
        let t = s.position_at;
        let mut policy = SmtcPolicy::default();
        policy.plan(&s, t);
        s.seeks += 1;
        assert!(policy.plan(&s, t).timeline);
        s.status = Status::Buffering;
        assert!(policy.plan(&s, t).timeline);
        s.status = Status::Paused;
        assert!(policy.plan(&s, t).timeline);
        s.position_at = t + Duration::from_secs(1);
        assert!(!policy.plan(&s, t + Duration::from_millis(1999)).timeline);
        assert!(policy.plan(&s, t + Duration::from_secs(2)).timeline);
        assert!(!policy.plan(&s, t + Duration::from_secs(30)).timeline);

        s.seeks += 1;
        policy.plan(&s, t + Duration::from_secs(30));
        s.seeks += 1;
        policy.plan(&s, t + Duration::from_secs(31));
        assert!(!policy.plan(&s, t + Duration::from_secs(32)).timeline);
        assert!(policy.plan(&s, t + Duration::from_secs(33)).timeline);
        s.seeks += 1;
        policy.plan(&s, t + Duration::from_secs(34));
        s.play += 1;
        assert!(policy.plan(&s, t + Duration::from_secs(35)).timeline);
        assert!(policy.seek_deadline().is_none());
        assert!(!policy.plan(&s, t + Duration::from_secs(36)).timeline);
    }

    #[test]
    fn new_play_clears_old_art_even_when_new_art_is_absent_or_fails() {
        use std::cell::RefCell;
        #[derive(Default)]
        struct Fake {
            art: RefCell<Option<String>>,
            calls: RefCell<Vec<&'static str>>,
        }
        impl DisplayUpdater for Fake {
            fn clear(&self) -> windows::core::Result<()> {
                self.calls.borrow_mut().push("clear");
                self.art.take();
                Ok(())
            }
            fn metadata(&self, _: &SmtcView) -> windows::core::Result<()> {
                self.calls.borrow_mut().push("metadata");
                Ok(())
            }
            fn thumbnail(&self, url: &str) -> windows::core::Result<()> {
                self.calls.borrow_mut().push("thumbnail");
                if url.ends_with("fail") {
                    return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                        -1,
                    )));
                }
                *self.art.borrow_mut() = Some(url.into());
                Ok(())
            }
            fn update(&self) -> windows::core::Result<()> {
                self.calls.borrow_mut().push("update");
                Ok(())
            }
        }
        let s = snapshot();
        let mut view = SmtcView::from_snapshot(&s, s.position_at, &artwork());
        let fake = Fake::default();
        update_display(&fake, &view).unwrap();
        assert!(fake.art.borrow().is_some());
        fake.calls.borrow_mut().clear();
        view.title = "B".into();
        view.thumbnail = None;
        update_display(&fake, &view).unwrap();
        assert!(fake.art.borrow().is_none());
        assert_eq!(*fake.calls.borrow(), ["clear", "metadata", "update"]);
        view.thumbnail = Some("https://example.invalid/art".into());
        update_display(&fake, &view).unwrap();
        view.thumbnail = Some("https://example.invalid/fail".into());
        update_display(&fake, &view).unwrap();
        assert!(fake.art.borrow().is_none());
        view.status = SmtcStatus::Closed;
        fake.calls.borrow_mut().clear();
        update_display(&fake, &view).unwrap();
        assert_eq!(*fake.calls.borrow(), ["clear", "update"]);
    }

    #[test]
    #[ignore = "creates real Windows SMTC; parent-run smoke test only"]
    fn smtc_attaches_to_a_hidden_test_window() {
        use windows::Win32::{
            System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPED,
            },
        };
        use windows::core::w;
        // SAFETY: this test owns its STA initialization and hidden window on this thread.
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED).unwrap();
            struct Apartment;
            impl Drop for Apartment {
                fn drop(&mut self) {
                    unsafe {
                        RoUninitialize();
                    }
                }
            }
            let _apartment = Apartment;
            struct Window(HWND);
            impl Drop for Window {
                fn drop(&mut self) {
                    unsafe {
                        let _ = DestroyWindow(self.0);
                    }
                }
            }
            let window = Window(
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("SMTC synthetic test"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    100,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap(),
            );
            let smtc = Smtc::new(window.0.0 as isize, |_| {}).unwrap();
            let mut s = snapshot();
            Arc::make_mut(s.track.as_mut().unwrap()).thumbnail = None;
            let view = SmtcView::from_snapshot(&s, s.position_at, &artwork());
            smtc.set_enabled(true).unwrap();
            smtc.apply(&view, SmtcPolicy::default().plan(&s, s.position_at))
                .unwrap();
            drop(smtc);
        }
    }
}
