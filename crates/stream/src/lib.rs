//! Stream URL resolution with caching and a fallback chain.

mod bridge_source;
mod cache;
mod resolver;
mod ytdlp;

pub use bridge_source::BridgeSource;
pub use cache::{EXPIRY_MARGIN_SECS, UrlCache};
pub use resolver::{FallbackSource, PrimarySource, ResolveError, SourceError, StreamResolver};
pub use ytdlp::{YtDlp, expire_from_url, parse_ytdlp_json, sweep_stale_cookie_dirs};

#[cfg(test)]
pub(crate) mod tests_support {
    use ytm_core::models::{ResolvedStream, StreamSourceKind};

    pub fn stream(expires_at: Option<i64>) -> ResolvedStream {
        ResolvedStream {
            url: "https://x.googlevideo.com/videoplayback?itag=774".into(),
            itag: 774,
            mime: "audio/webm".into(),
            codec: Some("opus".into()),
            bitrate: Some(268_000),
            expires_at,
            loudness_db: None,
            duration_s: Some(200.0),
            headers: Default::default(),
            source: StreamSourceKind::Bridge,
        }
    }
}
