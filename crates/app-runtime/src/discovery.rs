//! Familiarity reads share the bounded off-thread read-only history worker.
use crate::listening_history::ListeningHistory;
use ytm_player::{DiscoveryPlay, DiscoverySignals, discovery::MAX_DISCOVERY_SIGNALS};

impl ListeningHistory {
    pub async fn discovery_read(
        &self,
        session: Option<u64>,
        account: String,
    ) -> Result<DiscoverySignals, String> {
        self.read_snapshot(session, account, |db, account| {
            let rows = db
                .discovery_signals(account, MAX_DISCOVERY_SIGNALS)
                .map_err(|_| "Discovery history is unavailable.".to_owned())?;
            let as_of = ytm_core::now_unix();
            Ok(DiscoverySignals::new(
                rows.into_iter()
                    .map(|s| {
                        (
                            s.video_id,
                            DiscoveryPlay {
                                plays: s.plays,
                                last_played: s.last_played,
                            },
                        )
                    })
                    .collect(),
                as_of,
            ))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::{
        history::{HistoryDb, Outcome, Play},
        models::Track,
    };

    #[tokio::test]
    async fn discovery_shared_reader_and_waiting_scope_fence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.db");
        let account = "a".repeat(64);
        {
            let mut db = HistoryDb::open(&path).unwrap();
            db.resolve(1, &account).unwrap();
            let track = Track {
                video_id: "synthetic-video".into(),
                title: "Synthetic".into(),
                artists: vec![],
                album: None,
                duration_s: None,
                thumbnail: None,
            };
            let mut play = Play::start(&track, false, 100);
            play.outcome = Outcome::Completed;
            db.insert(Some(1), &play).unwrap();
        }
        let service = ListeningHistory::start(path);
        service.scope(Some(1)).await;
        service.resolve(1, account.clone()).await;
        let read = service
            .discovery_read(Some(1), account.clone())
            .await
            .unwrap();
        assert_eq!(
            read.get("synthetic-video"),
            Some(DiscoveryPlay {
                plays: 1,
                last_played: 100
            })
        );
        assert!(read.as_of >= 100);
        let permit = service.smart_reads.clone().acquire_owned().await.unwrap();
        let mut read = Box::pin(service.discovery_read(Some(1), account));
        // Poll once to enter the shared semaphore wait, without a sleep or real I/O race.
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(read.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        service.scope(Some(2)).await;
        service.resolve(2, "b".repeat(64)).await;
        drop(permit);
        assert!(read.await.is_err());
        assert!(
            service
                .discovery_read(Some(2), "b".repeat(64))
                .await
                .unwrap()
                .is_empty()
        );
        service.scope(None).await;
        assert!(service.discovery_read(None, "b".repeat(64)).await.is_err());
        assert!(service.finish().await);
    }
}
