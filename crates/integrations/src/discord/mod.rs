//! Discord presence policy. IPC is isolated on a dedicated worker thread.

pub mod worker;

use crate::{ArtworkUrl, DiscordConfig, DiscordStatus, PausedPresence, hub::Snapshot};
use tokio::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    pub details: String,
    pub state: String,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub start: Option<i64>,
    pub end: Option<i64>,
    pub button: Option<(String, String)>,
}

pub(crate) fn config_status(config: &DiscordConfig) -> DiscordStatus {
    if !config.enabled {
        DiscordStatus::Off
    } else if config
        .app_id
        .as_deref()
        .is_some_and(|id| (17..=20).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_digit()))
    {
        DiscordStatus::WaitingForDiscord
    } else {
        DiscordStatus::NotConfigured
    }
}

pub fn sanitize(text: &str) -> String {
    let text = text.trim();
    match text.chars().count() {
        0 => "\u{2800}\u{2800}".into(),
        1 => format!("{text}\u{2800}"),
        2..=128 => text.into(),
        _ => text.chars().take(125).chain("...".chars()).collect(),
    }
}

pub fn valid_video_id(id: &str) -> bool {
    (6..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

pub fn presence(
    s: &Snapshot,
    when_paused: PausedPresence,
    now: Instant,
    unix: i64,
    artwork: &ArtworkUrl,
) -> Option<Presence> {
    use crate::hub::Status;
    let track = s.track.as_ref()?;
    if s.status == Status::Stopped
        || (s.status == Status::Paused && when_paused == PausedPresence::Clear)
    {
        return None;
    }
    let paused = s.status == Status::Paused;
    let start =
        (s.status == Status::Playing).then(|| unix.saturating_sub(s.position_now(now) as i64));
    let end = start
        .zip(s.duration_s.filter(|d| d.is_finite() && *d > 0.0))
        .map(|(start, duration)| start.saturating_add(duration as i64));
    Some(Presence {
        details: sanitize(&track.title),
        state: sanitize(&if paused {
            format!("⏸ {}", track.artist.trim())
        } else {
            track.artist.clone()
        }),
        large_image: track
            .thumbnail
            .as_deref()
            .filter(|url| url.starts_with("https://"))
            .and_then(|t| artwork(t, 512))
            .filter(|url| {
                url.chars().count() <= 256
                    && url::Url::parse(url)
                        .is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some())
            }),
        large_text: if paused {
            Some("Paused".into())
        } else {
            track.album.as_deref().map(sanitize)
        },
        start,
        end,
        button: valid_video_id(&track.video_id).then(|| {
            (
                "Listen on YouTube Music".into(),
                format!("https://music.youtube.com/watch?v={}", track.video_id),
            )
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{Status, TrackMeta};
    use std::sync::Arc;
    use std::time::Duration;

    pub(super) fn snapshot() -> Snapshot {
        Snapshot {
            track: Some(Arc::new(TrackMeta {
                video_id: "fake-id".into(),
                title: " Song ".into(),
                artist: " Artist ".into(),
                primary_artist: Some("Artist".into()),
                album: Some("Album".into()),
                duration_s: Some(200.0),
                thumbnail: Some("https://example.invalid/source".into()),
            })),
            play: 1,
            status: Status::Playing,
            position_s: 20.0,
            position_at: Instant::now(),
            duration_s: Some(200.0),
            seeks: 0,
            positions: 0,
            volume: None,
            muted: false,
        }
    }

    fn art() -> ArtworkUrl {
        Arc::new(|key, size| {
            assert_eq!((key, size), ("https://example.invalid/source", 512));
            Some("https://example.invalid/art.jpg".into())
        })
    }

    #[test]
    fn playing_uses_extrapolated_position_artwork_and_valid_button() {
        let s = snapshot();
        let p = presence(
            &s,
            PausedPresence::Clear,
            s.position_at + Duration::from_secs(5),
            1000,
            &art(),
        )
        .unwrap();
        assert_eq!(p.details, "Song");
        assert_eq!(p.state, "Artist");
        assert_eq!(p.large_text.as_deref(), Some("Album"));
        assert_eq!(
            p.large_image.as_deref(),
            Some("https://example.invalid/art.jpg")
        );
        assert_eq!((p.start, p.end), (Some(975), Some(1175)));
        assert_eq!(
            p.button,
            Some((
                "Listen on YouTube Music".into(),
                "https://music.youtube.com/watch?v=fake-id".into()
            ))
        );
    }

    #[test]
    fn paused_marker_is_visible_with_and_without_artwork() {
        let mut s = snapshot();
        s.status = Status::Paused;
        for artwork in [art(), Arc::new(|_: &str, _: u32| None) as ArtworkUrl] {
            let p = presence(
                &s,
                PausedPresence::ShowPaused,
                s.position_at,
                1000,
                &artwork,
            )
            .unwrap();
            assert_eq!(p.state, "⏸ Artist");
            assert_eq!(p.large_text.as_deref(), Some("Paused"));
            assert_eq!((p.start, p.end), (None, None));
        }
        assert!(presence(&s, PausedPresence::Clear, s.position_at, 1000, &art()).is_none());
    }

    #[test]
    fn stopped_or_missing_track_clears_loading_and_buffering_keep_metadata() {
        let mut s = snapshot();
        for status in [Status::Loading, Status::Buffering] {
            s.status = status;
            let p = presence(&s, PausedPresence::Clear, s.position_at, 1000, &art()).unwrap();
            assert_eq!((p.start, p.end), (None, None));
        }
        s.status = Status::Stopped;
        assert!(presence(&s, PausedPresence::ShowPaused, s.position_at, 1000, &art()).is_none());
        s.status = Status::Playing;
        s.track = None;
        assert!(presence(&s, PausedPresence::Clear, s.position_at, 1000, &art()).is_none());
    }

    #[test]
    fn unknown_duration_omits_end_and_invalid_links_are_dropped() {
        let mut s = snapshot();
        s.duration_s = None;
        Arc::make_mut(s.track.as_mut().unwrap()).video_id = "bad&id".into();
        for url in [
            "http://example.invalid/a".to_owned(),
            format!("https://example.invalid/{}", "a".repeat(256)),
            "https://".into(),
        ] {
            let artwork: ArtworkUrl = Arc::new(move |_, _| Some(url.clone()));
            let p = presence(&s, PausedPresence::Clear, s.position_at, 1000, &artwork).unwrap();
            assert_eq!((p.start, p.end), (Some(980), None));
            assert!(p.large_image.is_none());
            assert!(p.button.is_none());
        }
    }

    #[test]
    fn insecure_source_thumbnail_is_rejected_before_artwork_resolution() {
        let mut s = snapshot();
        Arc::make_mut(s.track.as_mut().unwrap()).thumbnail =
            Some("http://example.invalid/art".into());
        let artwork: ArtworkUrl =
            Arc::new(|_, _| panic!("insecure source reached artwork resolver"));
        assert!(
            presence(&s, PausedPresence::Clear, s.position_at, 1000, &artwork)
                .unwrap()
                .large_image
                .is_none()
        );
    }

    #[test]
    fn sanitize_counts_unicode_characters_and_pads_short_fields() {
        assert_eq!(sanitize("  x \n"), "x\u{2800}");
        assert_eq!(sanitize(" \n"), "\u{2800}\u{2800}");
        assert_eq!(sanitize(&"é".repeat(128)), "é".repeat(128));
        assert_eq!(
            sanitize(&"é".repeat(129)),
            format!("{}...", "é".repeat(125))
        );
    }

    #[test]
    fn button_ids_are_bounded_ascii_only() {
        for id in ["abc_-0", &"x".repeat(64)] {
            assert!(valid_video_id(id));
        }
        for id in ["abcde", &"x".repeat(65), "abc&de", "éabcde", "abc/de"] {
            assert!(!valid_video_id(id));
        }
    }
}
