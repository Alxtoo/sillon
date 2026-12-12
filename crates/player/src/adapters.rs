//! Connects the controller's traits to the real player, resolver, bridge and database.

use std::future::Future;
use std::sync::Arc;

use ytm_core::bridge::BridgeHandle;
use ytm_core::db::Db;
use ytm_core::models::{HistoryReport, ResolvedStream, Track};
use ytm_stream::{FallbackSource, PrimarySource, ResolveError, StreamResolver};

use crate::controller::{Engine, History, QueueStore, Radio, Streams};
use crate::events::PlayerEvent;
use crate::player::Player;
use crate::queue::QueueSnapshot;

impl Engine for Player {
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<PlayerEvent> {
        Player::subscribe(self)
    }
    fn load(&self, stream: &ResolvedStream, start_secs: f64, paused: bool) -> Result<i64, String> {
        Player::set_paused(self, paused).map_err(|e| e.to_string())?;
        Player::load(self, stream, start_secs).map_err(|e| e.to_string())
    }
    fn set_next(&self, stream: &ResolvedStream) -> Result<i64, String> {
        Player::set_next(self, stream).map_err(|e| e.to_string())
    }
    fn clear_next(&self) -> Result<(), String> {
        Player::clear_next(self).map_err(|e| e.to_string())
    }
    fn set_paused(&self, paused: bool) -> Result<(), String> {
        Player::set_paused(self, paused).map_err(|e| e.to_string())
    }
    fn seek(&self, secs: f64) -> Result<(), String> {
        Player::seek(self, secs).map_err(|e| e.to_string())
    }
    fn seek_entry(&self, entry: i64, secs: f64) -> Result<bool, String> {
        Player::seek_entry(self, entry, secs).map_err(|e| e.to_string())
    }
    fn stop(&self) -> Result<(), String> {
        Player::stop(self).map_err(|e| e.to_string())
    }
    fn audio(&self) -> (Option<f64>, Option<bool>) {
        Player::audio(self)
    }
    fn set_fade(&self, entry: i64, amplitude: f64) -> Result<(), String> {
        Player::set_fade(self, entry, amplitude).map_err(|e| e.to_string())
    }
    fn fade_position(&self) -> Option<f64> {
        self.position()
    }
}

impl<P: PrimarySource + 'static, F: FallbackSource + 'static> Streams for StreamResolver<P, F> {
    fn resolve(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, ResolveError>> + Send {
        StreamResolver::resolve(self, video_id)
    }
    fn recover(
        &self,
        video_id: &str,
    ) -> impl Future<Output = Result<ResolvedStream, ResolveError>> + Send {
        StreamResolver::recover(self, video_id)
    }
}

impl Radio for BridgeHandle {
    async fn up_next(&self, video_id: &str) -> Result<Vec<Track>, String> {
        BridgeHandle::up_next(self, video_id)
            .await
            .map(|up| up.tracks)
            .map_err(|e| e.to_string())
    }
}

impl History for BridgeHandle {
    async fn report(&self, video_id: &str, report: HistoryReport) {
        if let Err(e) = self.report_history(video_id, &report).await {
            tracing::warn!(kind = ?e.kind(), "history report failed");
        }
    }
}

pub struct DbQueueStore {
    db: Arc<Db>,
}

impl DbQueueStore {
    pub fn new(db: Arc<Db>) -> Self {
        Self { db }
    }
}

impl QueueStore for DbQueueStore {
    fn load(&self) -> Option<QueueSnapshot> {
        match self.db.load_queue() {
            Ok(Some(json)) => serde_json::from_str(&json)
                .inspect_err(|e| tracing::warn!(error = %e, "saved queue is unreadable"))
                .ok(),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the saved queue");
                None
            }
        }
    }

    fn save(&self, snapshot: &QueueSnapshot) {
        let result = serde_json::to_string(snapshot)
            .map_err(|e| e.to_string())
            .and_then(|json| {
                self.db
                    .save_queue(&json, ytm_core::now_unix())
                    .map_err(|e| e.to_string())
            });
        if let Err(e) = result {
            tracing::warn!(error = %e, "could not save the queue");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Queue;
    use ytm_core::models::Track;

    fn t(id: &str) -> Track {
        Track {
            video_id: id.into(),
            title: id.into(),
            artists: vec![],
            album: None,
            duration_s: None,
            thumbnail: None,
        }
    }

    #[test]
    fn db_queue_store_round_trip() {
        let store = DbQueueStore::new(Arc::new(Db::open_in_memory().unwrap()));
        assert!(store.load().is_none());
        let mut q = Queue::new(1);
        q.play_now(vec![t("a"), t("b")], 1);
        store.save(&q.snapshot(12.0));
        let back = store.load().unwrap();
        assert_eq!(back, q.snapshot(12.0));
    }

    #[test]
    fn db_queue_store_ignores_garbage() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        db.save_queue("not json at all", 1).unwrap();
        assert!(DbQueueStore::new(db).load().is_none());
    }
}
