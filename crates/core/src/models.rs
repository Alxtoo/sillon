//! Types shared across crates.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StreamSourceKind {
    #[default]
    Bridge,
    YtDlp,
}

/// A playable audio URL and what's needed to play it. `Debug` never prints the full URL.
#[derive(Clone, PartialEq, Deserialize)]
pub struct ResolvedStream {
    pub url: String,
    pub itag: u32,
    pub mime: String,
    pub codec: Option<String>,
    pub bitrate: Option<u64>,
    pub expires_at: Option<i64>,
    pub loudness_db: Option<f64>,
    pub duration_s: Option<f64>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(skip)]
    pub source: StreamSourceKind,
}

impl fmt::Debug for ResolvedStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parsed = url::Url::parse(&self.url).ok();
        let host = parsed
            .as_ref()
            .and_then(|url| url.host_str())
            .unwrap_or("[url]");
        f.debug_struct("ResolvedStream")
            .field("url", &format_args!("{host} itag={}", self.itag))
            .field("itag", &self.itag)
            .field("codec", &self.codec)
            .field("bitrate", &self.bitrate)
            .field("expires_at", &self.expires_at)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    pub name: String,
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    pub name: String,
    pub id: Option<String>,
}

/// A song as the queue and the UI see it. Never carries a stream URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_s: Option<u32>,
    pub thumbnail: Option<String>,
}

impl Track {
    pub fn artist_line(&self) -> String {
        self.artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpNext {
    pub tracks: Vec<Track>,
    pub playlist_id: Option<String>,
}

/// What `history.report` tells YouTube Music about one play.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HistoryReport {
    /// The track started playing (adds it to history).
    Playback,
    /// Final media position, not accumulated listening time across seeks or offset starts.
    WatchTime { position_s: f64 },
}

impl HistoryReport {
    pub fn params(&self, video_id: &str) -> serde_json::Value {
        match self {
            Self::Playback => serde_json::json!({ "video_id": video_id, "kind": "playback" }),
            Self::WatchTime { position_s } => serde_json::json!({
                "video_id": video_id, "kind": "watchtime", "position_s": position_s
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HistoryReport, ResolvedStream};

    #[test]
    fn history_report_params() {
        use serde_json::json;
        assert_eq!(
            HistoryReport::Playback.params("aaaaaaaaaaa"),
            json!({ "video_id": "aaaaaaaaaaa", "kind": "playback" })
        );
        assert_eq!(
            HistoryReport::WatchTime { position_s: 61.5 }.params("aaaaaaaaaaa"),
            json!({ "video_id": "aaaaaaaaaaa", "kind": "watchtime", "position_s": 61.5 })
        );
    }

    fn stream(url: &str) -> ResolvedStream {
        serde_json::from_value(serde_json::json!({"url": url, "itag": 774, "mime": "audio/webm"}))
            .unwrap()
    }

    #[test]
    fn debug_hides_queryless_cdn_path() {
        let debug = format!(
            "{:?}",
            stream("https://fake-cdn.example.invalid/fake-private-path/audio")
        );
        assert!(debug.contains("fake-cdn.example.invalid itag=774"));
        assert!(!debug.contains("fake-private-path"));
        assert!(!debug.contains("/audio"));
    }

    #[test]
    fn debug_hides_unparsable_url() {
        let debug = format!("{:?}", stream("fake-invalid-url/fake-private-path"));
        assert!(debug.contains("[url] itag=774"));
        assert!(!debug.contains("fake-invalid-url"));
        assert!(!debug.contains("fake-private-path"));
    }
}
