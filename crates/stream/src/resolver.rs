use std::future::Future;
use std::sync::{Arc, Mutex};

use ytm_core::bridge::{BridgeError, ErrorKind};
use ytm_core::models::ResolvedStream;

use crate::cache::UrlCache;

#[derive(Debug, Clone, PartialEq)]
pub struct SourceError {
    pub kind: ErrorKind,
    pub message: String,
}

impl From<BridgeError> for SourceError {
    fn from(e: BridgeError) -> Self {
        Self {
            kind: e.kind(),
            message: e.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ResolveError {
    #[error("signed out: {0}")]
    AuthExpired(String),
    #[error("this track can't be played: {0}")]
    Unplayable(String),
    #[error("every stream source failed: {0}")]
    Failed(String),
}

pub trait PrimarySource: Send + Sync {
    fn resolve(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, SourceError>> + Send;
    fn refresh(&self) -> impl Future<Output = Result<(), SourceError>> + Send;
}

pub trait FallbackSource: Send + Sync {
    fn resolve(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, SourceError>> + Send;
}

pub struct StreamResolver<P, F> {
    primary: P,
    fallback: Option<F>,
    cache: Mutex<UrlCache>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl<P: PrimarySource, F: FallbackSource> StreamResolver<P, F> {
    pub fn new(primary: P, fallback: Option<F>) -> Self {
        Self {
            primary,
            fallback,
            cache: Mutex::default(),
            clock: Arc::new(ytm_core::now_unix),
        }
    }

    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    pub async fn resolve(&self, video_id: &str) -> Result<ResolvedStream, ResolveError> {
        let now = (self.clock)();
        if let Some(hit) = self.cache.lock().unwrap().get(video_id, now) {
            return Ok(hit.clone());
        }
        self.resolve_uncached(video_id).await
    }

    /// Ignore cached URLs; use `recover` when playback also requires session refresh.
    pub async fn resolve_fresh(&self, video_id: &str) -> Result<ResolvedStream, ResolveError> {
        self.cache.lock().unwrap().invalidate(video_id);
        self.resolve_uncached(video_id).await
    }

    async fn resolve_uncached(&self, video_id: &str) -> Result<ResolvedStream, ResolveError> {
        let first = match self.primary.resolve(video_id).await {
            Ok(s) => return Ok(self.cache_stream(video_id, s)),
            Err(e) => e,
        };
        short_circuit(&first)?;
        if first.kind == ErrorKind::BridgeDown {
            let stream = self.fallback_only(video_id, &first).await?;
            return Ok(self.cache_stream(video_id, stream));
        }
        self.recover(video_id).await
    }

    /// Refresh session and PO token before resolving a playback failure.
    pub async fn recover(&self, video_id: &str) -> Result<ResolvedStream, ResolveError> {
        self.cache.lock().unwrap().invalidate(video_id);
        if let Err(e) = self.primary.refresh().await {
            short_circuit(&e)?;
            tracing::warn!(kind = ?e.kind, "session refresh failed");
            if e.kind == ErrorKind::BridgeDown {
                let stream = self.fallback_only(video_id, &e).await?;
                return Ok(self.cache_stream(video_id, stream));
            }
        }
        let stream = self.resolve_after_refresh(video_id).await?;
        Ok(self.cache_stream(video_id, stream))
    }

    async fn fallback_only(
        &self,
        video_id: &str,
        cause: &SourceError,
    ) -> Result<ResolvedStream, ResolveError> {
        let Some(fallback) = &self.fallback else {
            return Err(ResolveError::Failed(format!("bridge: {}", cause.message)));
        };
        tracing::warn!(video_id, kind = ?cause.kind, "falling back to yt-dlp");
        fallback.resolve(video_id).await.map_err(|e| {
            if let Err(terminal) = short_circuit(&e) {
                return terminal;
            }
            ResolveError::Failed(format!("bridge: {}; yt-dlp: {}", cause.message, e.message))
        })
    }

    fn cache_stream(&self, video_id: &str, stream: ResolvedStream) -> ResolvedStream {
        let mut cache = self.cache.lock().unwrap();
        cache.prune((self.clock)());
        cache.insert(video_id, stream.clone());
        stream
    }

    async fn resolve_after_refresh(&self, video_id: &str) -> Result<ResolvedStream, ResolveError> {
        let second = match self.primary.resolve(video_id).await {
            Ok(s) => return Ok(s),
            Err(e) => e,
        };
        short_circuit(&second)?;
        self.fallback_only(video_id, &second).await
    }
}

/// Errors that a retry or another source can't fix.
fn short_circuit(e: &SourceError) -> Result<(), ResolveError> {
    match e.kind {
        ErrorKind::AuthExpired => Err(ResolveError::AuthExpired(e.message.clone())),
        ErrorKind::Unplayable | ErrorKind::BadRequest => {
            Err(ResolveError::Unplayable(e.message.clone()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::stream;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use ytm_core::bridge::ErrorKind;
    use ytm_core::models::StreamSourceKind;

    type Reply = Result<ResolvedStream, SourceError>;

    #[derive(Default)]
    struct Fake {
        replies: Mutex<VecDeque<Reply>>,
        resolves: AtomicUsize,
        refreshes: AtomicUsize,
        events: Mutex<Vec<&'static str>>,
        refresh_error: Mutex<Option<SourceError>>,
    }
    impl Fake {
        fn with(replies: Vec<Reply>) -> Arc<Self> {
            Arc::new(Self {
                replies: Mutex::new(replies.into()),
                ..Default::default()
            })
        }
        fn next(&self) -> Reply {
            self.events.lock().unwrap().push("resolve");
            self.resolves.fetch_add(1, Ordering::SeqCst);
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected resolve")
        }
    }
    impl PrimarySource for Arc<Fake> {
        async fn resolve(&self, _id: &str) -> Reply {
            self.next()
        }
        async fn refresh(&self) -> Result<(), SourceError> {
            self.events.lock().unwrap().push("refresh");
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            match self.refresh_error.lock().unwrap().take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
    }
    impl FallbackSource for Arc<Fake> {
        async fn resolve(&self, _id: &str) -> Reply {
            self.next()
        }
    }

    fn err(kind: ErrorKind, m: &str) -> Reply {
        Err(SourceError {
            kind,
            message: m.into(),
        })
    }
    fn fallback_stream() -> ResolvedStream {
        let mut s = stream(Some(10_000));
        s.source = StreamSourceKind::YtDlp;
        s
    }
    fn resolver(p: &Arc<Fake>, f: &Arc<Fake>) -> StreamResolver<Arc<Fake>, Arc<Fake>> {
        StreamResolver::new(p.clone(), Some(f.clone())).with_clock(Arc::new(|| 1_000))
    }

    #[tokio::test]
    async fn caches_until_expiry() {
        let (p, f) = (
            Fake::with(vec![Ok(stream(Some(10_000)))]),
            Fake::with(vec![]),
        );
        let r = resolver(&p, &f);
        r.resolve("id").await.unwrap();
        r.resolve("id").await.unwrap();
        assert_eq!(p.resolves.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn resolve_fresh_bypasses_cache() {
        let (p, f) = (
            Fake::with(vec![Ok(stream(Some(10_000))), Ok(stream(Some(10_000)))]),
            Fake::with(vec![]),
        );
        let r = resolver(&p, &f);
        r.resolve("id").await.unwrap();
        r.resolve_fresh("id").await.unwrap();
        assert_eq!(p.resolves.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn refreshes_once_then_retries() {
        let (p, f) = (
            Fake::with(vec![
                err(ErrorKind::Upstream, "403"),
                Ok(stream(Some(10_000))),
            ]),
            Fake::with(vec![]),
        );
        let s = resolver(&p, &f).resolve("id").await.unwrap();
        assert_eq!(s.source, StreamSourceKind::Bridge);
        assert_eq!(p.refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn falls_back_to_ytdlp_after_second_failure() {
        let p = Fake::with(vec![
            err(ErrorKind::Network, "a"),
            err(ErrorKind::Upstream, "b"),
        ]);
        let f = Fake::with(vec![Ok(fallback_stream())]);
        let s = resolver(&p, &f).resolve("id").await.unwrap();
        assert_eq!(s.source, StreamSourceKind::YtDlp);
    }

    #[tokio::test]
    async fn auth_expired_short_circuits() {
        let (p, f) = (
            Fake::with(vec![err(ErrorKind::AuthExpired, "signed out")]),
            Fake::with(vec![]),
        );
        assert!(matches!(
            resolver(&p, &f).resolve("id").await,
            Err(ResolveError::AuthExpired(_))
        ));
        assert_eq!(p.refreshes.load(Ordering::SeqCst), 0);
        assert_eq!(f.resolves.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn unplayable_short_circuits() {
        let (p, f) = (
            Fake::with(vec![err(ErrorKind::Unplayable, "region")]),
            Fake::with(vec![]),
        );
        assert!(matches!(
            resolver(&p, &f).resolve("id").await,
            Err(ResolveError::Unplayable(_))
        ));
        assert_eq!(f.resolves.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn all_sources_failing_reports_both() {
        let p = Fake::with(vec![
            err(ErrorKind::Network, "a"),
            err(ErrorKind::Network, "bridge-down"),
        ]);
        let f = Fake::with(vec![err(ErrorKind::Upstream, "ytdlp-broke")]);
        match resolver(&p, &f).resolve("id").await {
            Err(ResolveError::Failed(m)) => assert!(
                m.contains("bridge-down") && m.contains("ytdlp-broke"),
                "{m}"
            ),
            other => panic!("unexpected {other:?}"),
        }
    }
    #[tokio::test]
    async fn recover_refreshes_before_resolve_and_replaces_cache() {
        let p = Fake::with(vec![Ok(stream(Some(10_000))), Ok(fallback_stream())]);
        let f = Fake::with(vec![]);
        let r = resolver(&p, &f);
        r.resolve("id").await.unwrap();
        r.recover("id").await.unwrap();
        assert_eq!(*p.events.lock().unwrap(), ["resolve", "refresh", "resolve"]);
        assert_eq!(
            r.resolve("id").await.unwrap().source,
            StreamSourceKind::YtDlp
        );
        assert_eq!(p.resolves.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn recover_falls_back_without_another_refresh() {
        let p = Fake::with(vec![err(ErrorKind::Network, "bridge-down")]);
        let f = Fake::with(vec![Ok(fallback_stream())]);
        assert_eq!(
            resolver(&p, &f).recover("id").await.unwrap().source,
            StreamSourceKind::YtDlp
        );
        assert_eq!(*p.events.lock().unwrap(), ["refresh", "resolve"]);
        assert_eq!(f.resolves.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn terminal_errors_stop_recovery_at_refresh_or_primary() {
        for kind in [
            ErrorKind::AuthExpired,
            ErrorKind::BadRequest,
            ErrorKind::Unplayable,
        ] {
            for during_refresh in [true, false] {
                let p = Fake::with(if during_refresh {
                    vec![]
                } else {
                    vec![err(kind, "terminal")]
                });
                if during_refresh {
                    *p.refresh_error.lock().unwrap() = Some(SourceError {
                        kind,
                        message: "terminal".into(),
                    });
                }
                let f = Fake::with(vec![]);
                let result = resolver(&p, &f).recover("id").await;
                if kind == ErrorKind::AuthExpired {
                    assert!(matches!(result, Err(ResolveError::AuthExpired(_))));
                } else {
                    assert!(matches!(result, Err(ResolveError::Unplayable(_))));
                }
                assert_eq!(f.resolves.load(Ordering::SeqCst), 0);
            }
        }
    }

    #[tokio::test]
    async fn no_fallback_reports_primary_failure() {
        let p = Fake::with(vec![
            err(ErrorKind::Network, "first"),
            err(ErrorKind::Network, "second"),
        ]);
        let r = StreamResolver::<_, Arc<Fake>>::new(p, None);
        assert!(
            matches!(r.resolve("id").await, Err(ResolveError::Failed(m)) if m.contains("second"))
        );
    }
    #[tokio::test]
    async fn transient_refresh_failure_still_resolves() {
        let p = Fake::with(vec![Ok(stream(Some(10_000)))]);
        *p.refresh_error.lock().unwrap() = Some(SourceError {
            kind: ErrorKind::Network,
            message: "offline".into(),
        });
        let f = Fake::with(vec![]);
        resolver(&p, &f).recover("id").await.unwrap();
        assert_eq!(*p.events.lock().unwrap(), ["refresh", "resolve"]);
    }

    #[tokio::test]
    async fn fallback_auth_expiration_is_preserved() {
        let p = Fake::with(vec![err(ErrorKind::Network, "offline")]);
        let f = Fake::with(vec![err(ErrorKind::AuthExpired, "signed out")]);
        assert!(matches!(
            resolver(&p, &f).recover("id").await,
            Err(ResolveError::AuthExpired(_))
        ));
    }
    #[tokio::test]
    async fn bridge_down_goes_straight_to_fallback() {
        let p = Fake::with(vec![err(ErrorKind::BridgeDown, "down")]);
        let f = Fake::with(vec![Ok(fallback_stream())]);
        let s = resolver(&p, &f).resolve("aaaaaaaaaaa").await.unwrap();
        assert_eq!(s.source, StreamSourceKind::YtDlp);
        assert_eq!(
            p.refreshes.load(Ordering::SeqCst),
            0,
            "no refresh while the bridge is down"
        );
        assert_eq!(p.resolves.load(Ordering::SeqCst), 1);
        assert_eq!(f.resolves.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn recover_skips_second_primary_when_refresh_finds_bridge_down() {
        let p = Fake::with(vec![]);
        *p.refresh_error.lock().unwrap() = Some(SourceError {
            kind: ErrorKind::BridgeDown,
            message: "down".into(),
        });
        let f = Fake::with(vec![Ok(fallback_stream())]);
        resolver(&p, &f).recover("aaaaaaaaaaa").await.unwrap();
        assert_eq!(p.resolves.load(Ordering::SeqCst), 0);
        assert_eq!(f.resolves.load(Ordering::SeqCst), 1);
    }
}
