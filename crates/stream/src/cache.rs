use std::collections::HashMap;

use ytm_core::models::ResolvedStream;

/// Treat URLs as expired this long before YouTube's `expire` time.
pub const EXPIRY_MARGIN_SECS: i64 = 300;

#[derive(Default)]
pub struct UrlCache {
    entries: HashMap<String, ResolvedStream>,
}

impl UrlCache {
    pub fn get(&self, video_id: &str, now: i64) -> Option<&ResolvedStream> {
        self.entries.get(video_id).filter(|s| is_fresh(s, now))
    }

    pub fn insert(&mut self, video_id: impl Into<String>, stream: ResolvedStream) {
        self.entries.insert(video_id.into(), stream);
    }

    pub fn invalidate(&mut self, video_id: &str) {
        self.entries.remove(video_id);
    }

    pub fn prune(&mut self, now: i64) {
        self.entries.retain(|_, s| is_fresh(s, now));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn is_fresh(stream: &ResolvedStream, now: i64) -> bool {
    stream.expires_at.is_some_and(|t| {
        t.checked_sub(EXPIRY_MARGIN_SECS)
            .is_some_and(|expiry| expiry > now)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::stream;

    #[test]
    fn hit_until_margin_before_expiry() {
        let mut c = UrlCache::default();
        c.insert("a", stream(Some(10_000)));
        assert!(c.get("a", 10_000 - EXPIRY_MARGIN_SECS - 1).is_some());
        assert!(c.get("a", 10_000 - EXPIRY_MARGIN_SECS).is_none());
    }

    #[test]
    fn entries_without_expiry_are_not_cached() {
        let mut c = UrlCache::default();
        c.insert("a", stream(None));
        assert!(c.get("a", 0).is_none());
    }

    #[test]
    fn invalidate_and_prune() {
        let mut c = UrlCache::default();
        c.insert("a", stream(Some(10_000)));
        c.insert("b", stream(Some(100)));
        c.invalidate("a");
        assert!(c.get("a", 0).is_none());
        c.prune(1_000);
        assert_eq!(c.len(), 0);
    }
    #[test]
    fn extreme_expiry_does_not_overflow() {
        let mut c = UrlCache::default();
        c.insert("a", stream(Some(i64::MIN)));
        assert!(c.get("a", i64::MIN).is_none());
        c.prune(i64::MIN);
        assert!(c.is_empty());
    }
}
