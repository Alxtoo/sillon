//! Typed page cache over `ytm.db` (spec §6). Holds page data only: no secrets, stream URLs or cursors.

use std::sync::{Arc, RwLock};

use serde::{Serialize, de::DeserializeOwned};

use crate::db::Db;

pub const MAX_PAGES: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct Cached<T> {
    pub value: T,
    pub fetched_at: i64,
}

#[derive(Clone)]
pub struct PageCache {
    db: Arc<Db>,
    generation: Arc<RwLock<Option<i64>>>,
}

impl PageCache {
    pub fn new(db: Arc<Db>, owner: &str) -> Self {
        let generation = db.cache_set_owner(owner, false).ok();
        Self {
            db,
            generation: Arc::new(RwLock::new(generation)),
        }
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<Cached<T>> {
        let generation = self.generation(key)?;
        let (body, fetched_at) = match self.db.cache_get(key, crate::now_unix()) {
            Ok(Some(row)) => row,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!(error = %e, "page cache read failed");
                return None;
            }
        };
        let decoded = serde_json::from_str(&body);
        // A wipe can overlap decoding, including in another process.
        let global = self.generation.read().unwrap();
        if *global != Some(generation.1) || self.db.cache_generation(key).ok() != Some(generation) {
            return None;
        }
        match decoded {
            Ok(value) => Some(Cached { value, fetched_at }),
            Err(_) => {
                tracing::info!(key, "dropping an undecodable cached page");
                if let Err(e) = self.db.cache_delete_at(key, generation.1) {
                    tracing::warn!(error = %e, "page cache invalidate failed");
                }
                None
            }
        }
    }

    pub fn put<T: Serialize>(&self, key: &str, value: &T) {
        if let Some(generation) = self.generation(key) {
            self.put_if_generation(key, value, generation);
        }
    }

    pub(crate) fn generation(&self, key: &str) -> Option<(i64, i64)> {
        let state = self.generation.read().unwrap();
        let global = (*state)?;
        match self.db.cache_generation(key) {
            Ok(generation) => (generation.1 == global).then_some(generation),
            Err(e) => {
                tracing::warn!(error = %e, "page cache generation read failed");
                None
            }
        }
    }

    pub(crate) fn put_if_generation<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        generation: (i64, i64),
    ) {
        if self.generation(key) != Some(generation) {
            return;
        }
        let result = serde_json::to_string(value)
            .map_err(|e| e.to_string())
            .and_then(|body| {
                // Keep disablement exclusive with the commit, including cache trimming.
                let global = self.generation.read().unwrap();
                if *global != Some(generation.1) {
                    return Ok(());
                }
                self.db
                    .cache_put_if_generation(key, &body, crate::now_unix(), generation)
                    .map_err(|e| e.to_string())?;
                self.db
                    .cache_trim_at(MAX_PAGES, generation.1)
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            tracing::warn!(error = %e, "page cache write failed");
        }
    }

    /// Reconcile a saved session sampled at startup without discarding its own pages.
    pub fn check_owner(&self, owner: &str) -> bool {
        let mut generation = self.generation.write().unwrap();
        *generation = self.db.cache_set_owner(owner, false).ok();
        generation.is_some()
    }

    /// A failed wipe disables all clones; opening with the new owner retries after restart.
    pub fn set_owner(&self, owner: &str) -> bool {
        let mut generation = self.generation.write().unwrap();
        *generation = self.db.cache_set_owner(owner, true).ok();
        if generation.is_none() {
            tracing::warn!("page cache clear failed; disabling cache");
        }
        generation.is_some()
    }

    pub fn invalidate(&self, key: &str) {
        let state = self.generation.read().unwrap();
        let Some(global) = *state else {
            return;
        };
        if let Err(e) = self.db.cache_delete_at(key, global) {
            tracing::warn!(error = %e, "page cache invalidate failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, sync::mpsc, thread, time::Duration};

    thread_local! {
        static CODEC_PAUSE: Cell<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>> = const { Cell::new(None) };
    }

    fn pause_codec() {
        let (entered, resume) = CODEC_PAUSE.take().unwrap();
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    struct PausedValue(u8);

    impl Serialize for PausedValue {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            pause_codec();
            self.0.serialize(serializer)
        }
    }

    impl<'de> serde::Deserialize<'de> for PausedValue {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let value = u8::deserialize(deserializer)?;
            pause_codec();
            Ok(Self(value))
        }
    }

    fn during_paused_codec<T: Send>(
        operation: impl FnOnce() -> T + Send,
        concurrent: impl FnOnce(),
    ) -> T {
        let (entered, started) = mpsc::sync_channel(0);
        let (resume, released) = mpsc::sync_channel(0);
        thread::scope(|scope| {
            let worker = scope.spawn(move || {
                CODEC_PAUSE.set(Some((entered, released)));
                operation()
            });
            started.recv_timeout(Duration::from_secs(10)).unwrap();
            concurrent();
            resume.send(()).unwrap();
            worker.join().unwrap()
        })
    }

    fn cache_with_failed_clear() -> (Arc<Db>, PageCache) {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let cache = PageCache::new(db.clone(), "none");
        cache.put("home", &1u8);
        db.execute_for_test(
            "CREATE TRIGGER reject_delete BEFORE DELETE ON page_cache
            BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
        );
        (db, cache)
    }

    #[test]
    fn failed_clear_blocks_write_paused_in_serialization() {
        let (db, cache) = cache_with_failed_clear();
        let clone = cache.clone();
        let generation = cache.generation("home").unwrap();
        during_paused_codec(
            || cache.put_if_generation("home", &PausedValue(2), generation),
            || assert!(!clone.set_owner("session:next")),
        );
        assert_eq!(db.cache_get("home", 1).unwrap().unwrap().0, "1");
        assert!(cache.get::<u8>("home").is_none());
    }

    #[test]
    fn failed_clear_discards_read_paused_in_decoding() {
        let (_db, cache) = cache_with_failed_clear();
        let clone = cache.clone();
        let result = during_paused_codec(
            || cache.get::<PausedValue>("home"),
            || assert!(!clone.set_owner("session:next")),
        );
        assert!(
            result.is_none(),
            "old account page escaped after disablement"
        );
    }

    #[test]
    fn writes_trim_to_limit_and_preserve_timestamp() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let cache = PageCache::new(db.clone(), "none");
        for i in 0..MAX_PAGES {
            db.cache_put(&format!("old:{i}"), "[]", 1).unwrap();
        }
        cache.put("fresh", &vec![1]);
        let fresh = cache.get::<Vec<u8>>("fresh").unwrap();
        assert_eq!(fresh.value, vec![1]);
        assert!(fresh.fetched_at > 1);
        let remaining = (0..MAX_PAGES)
            .filter(|i| db.cache_get(&format!("old:{i}"), 2).unwrap().is_some())
            .count();
        assert_eq!(remaining, MAX_PAGES - 1);
        cache.invalidate("fresh");
        assert!(cache.get::<Vec<u8>>("fresh").is_none());
    }

    #[test]
    fn failed_clear_disables_cache_for_every_clone() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let cache = PageCache::new(db.clone(), "none");
        let clone = cache.clone();
        cache.put("home", &vec![1]);
        let generation = cache.generation("home").unwrap();
        db.execute_for_test(
            "CREATE TRIGGER reject_delete BEFORE DELETE ON page_cache
            BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
        );
        assert!(!cache.set_owner("session:next"));
        db.execute_for_test("DROP TRIGGER reject_delete;");
        assert!(cache.get::<Vec<u8>>("home").is_none());
        assert!(clone.get::<Vec<u8>>("home").is_none());
        assert!(clone.generation("home").is_none());
        clone.put("home", &vec![2]);
        clone.put_if_generation("home", &vec![3], generation);
        clone.invalidate("home");
        assert!(clone.get::<Vec<u8>>("home").is_none());
        assert_eq!(db.cache_get("home", 1).unwrap().unwrap().0, "[1]");
        assert_eq!(db.cache_generation("home").unwrap(), generation);
    }
}
