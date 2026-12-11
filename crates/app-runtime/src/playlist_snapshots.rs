//! Snapshot I/O uses the shared history reader and bounded writer turns.
use crate::{
    listening_history::ListeningHistory,
    smart_playlists::Job,
    vm::{pages::PageData, ports::BrowsePort},
};
use std::sync::{Arc, atomic::Ordering};
use ytm_core::{
    browse_service::PageRequest,
    history::{
        HistoryError,
        snapshots::{Begin, CAPTURE_ROWS, Prepared, Snapshot, Source},
    },
    models::Track,
};

pub const PARTIAL: &str = "Couldn't load the whole playlist, so no snapshot was saved.";
pub const UNCHANGED: &str = "No changes since the last snapshot.";
pub const FAILURE: &str = "Playlist snapshot operation failed. Please try again.";
#[derive(Clone, Debug)]
pub enum Write {
    Save {
        playlist: String,
        title: String,
        tracks: Vec<Track>,
        epoch: u64,
    },
    Delete(i64),
    Export(Snapshot),
}
#[derive(Clone, Debug)]
pub struct Loaded {
    pub title: String,
    pub tracks: Vec<Track>,
    pub partial: bool,
}

/// Never use a cached partial page as evidence of a complete capture.
pub async fn load<B: BrowsePort>(browse: &B, id: &str) -> Result<Loaded, String> {
    let PageData::Playlist(page) = browse
        .fetch_page(&PageRequest::Playlist(id.into()))
        .await
        .map_err(|_| PARTIAL.to_string())?
    else {
        return Err(PARTIAL.into());
    };
    let mut loaded = Loaded {
        title: page.title,
        tracks: page.entries.into_iter().map(|e| e.track).collect(),
        partial: false,
    };
    let mut cursor = page.cursor;
    let mut seen = std::collections::HashSet::new();
    for page in 1..=50 {
        if loaded.tracks.len() > 5000 {
            loaded.tracks.truncate(5000);
            loaded.partial = true;
        }
        let Some(next) = cursor.take() else {
            break;
        };
        if page == 50 || loaded.tracks.len() >= 5000 || !seen.insert(next.clone()) {
            loaded.partial = true;
            break;
        }
        match browse.more_page(&next).await {
            Ok(more) => {
                loaded
                    .tracks
                    .extend(more.entries.into_iter().map(|e| e.track));
                cursor = more.cursor;
            }
            Err(_) => {
                loaded.partial = true;
                break;
            }
        }
    }
    Ok(loaded)
}
// Deterministic test barrier after a real staging turn, including the last turn before publish.
#[cfg(test)]
pub(crate) struct CapturePause {
    pub staged: usize,
    pub reached: tokio::sync::oneshot::Sender<()>,
    pub resume: tokio::sync::oneshot::Receiver<()>,
}
impl ListeningHistory {
    fn snapshot_current(&self, session: Option<u64>, account: &str) -> bool {
        let s = self.status().borrow().clone();
        s.available
            && s.session == session
            && s.account.as_deref() == Some(account)
            && ytm_core::history::library::valid_account(account)
    }
    pub async fn snapshot_read(
        &self,
        session: Option<u64>,
        account: String,
        playlist: String,
    ) -> Result<Vec<Snapshot>, String> {
        self.read_snapshot(session, account, move |db, a| {
            db.snapshots(a, &playlist).map_err(|_| FAILURE.into())
        })
        .await
    }
    pub async fn snapshot_write(
        &self,
        session: Option<u64>,
        account: String,
        request: Write,
    ) -> Result<String, String> {
        if !self.snapshot_current(session, &account) {
            return Err(FAILURE.into());
        }
        let directory = self.export_directory.clone();
        match request {
            Write::Save {
                playlist,
                title,
                tracks,
                epoch,
            } => {
                let data = Prepared::new(
                    &playlist,
                    &title,
                    Source::Manual,
                    ytm_core::now_unix(),
                    &tracks,
                )
                .map_err(|_| FAILURE.to_string())?;
                self.snapshot_capture(session, account, data, Some(epoch))
                    .await
            }
            Write::Delete(id) => {
                // A delete must not race a deduplicated capture's metadata refresh.
                let _guard = self.snapshot_writes.lock().await;
                let status = self.status();
                let key = account.clone();
                self.index_db(None, move |db| {
                    if status.borrow().session != session
                        || status.borrow().account.as_deref() != Some(&key)
                        || db.account(session)? != key
                    {
                        return Err(HistoryError::Invalid);
                    }
                    db.snapshot_delete(&key, id)
                })
                .await
                .ok_or_else(|| FAILURE.to_string())?;
                self.snapshot_cleanup(&account).await;
                Ok("Snapshot deleted.".into())
            }
            Write::Export(snapshot) => tokio::task::spawn_blocking(move || {
                export_to(&directory().map_err(|_| FAILURE.to_string())?, &snapshot)
                    .map_err(|_| FAILURE.to_string())
            })
            .await
            .map_err(|_| FAILURE.to_string())?,
        }
    }
    pub(crate) async fn snapshot_capture(
        &self,
        session: Option<u64>,
        account: String,
        data: Prepared,
        epoch: Option<u64>,
    ) -> Result<String, String> {
        let _guard = self.snapshot_writes.lock().await;
        let epoch = epoch.unwrap_or_else(|| self.index_epoch.load(Ordering::SeqCst));
        if !self.snapshot_current(session, &account) {
            return Err(FAILURE.into());
        }
        loop {
            let key = account.clone();
            let discarded = self
                .index_db(Some(epoch), move |db| db.snapshot_discard_staging(&key))
                .await
                .ok_or_else(|| FAILURE.to_string())?;
            if discarded == 0 {
                break;
            }
        }
        self.snapshot_cleanup(&account).await;
        let data = Arc::new(data);
        let key = account.clone();
        let prepared = data.clone();
        let status = self.status();
        let begin = self
            .index_db(Some(epoch), move |db| {
                if status.borrow().session != session
                    || status.borrow().account.as_deref() != Some(&key)
                    || db.account(session)? != key
                {
                    return Err(HistoryError::Invalid);
                }
                db.snapshot_begin(&key, &prepared)
            })
            .await
            .ok_or_else(|| FAILURE.to_string())?;
        let id =
            match begin {
                Begin::Unchanged => {
                    for offset in (0..data.len()).step_by(CAPTURE_ROWS) {
                        let key = account.clone();
                        let prepared = data.clone();
                        self.index_db(Some(epoch), move |db| {
                            db.snapshot_refresh_metadata(&key, &prepared, offset)
                        })
                        .await
                        .ok_or_else(|| FAILURE.to_string())?;
                    }
                    return Ok(UNCHANGED.into());
                }
                Begin::Capacity => return Err(
                    "Snapshot storage is full. Delete old playlist histories before saving more."
                        .into(),
                ),
                Begin::Staging(id) => id,
            };
        let result: Result<(), String> = async {
            for offset in (0..data.len()).step_by(CAPTURE_ROWS) {
                let key = account.clone();
                let prepared = data.clone();
                self.index_db(Some(epoch), move |db| {
                    db.snapshot_stage(&key, id, &prepared, offset)
                })
                .await
                .ok_or_else(|| FAILURE.to_string())?;
                #[cfg(test)]
                {
                    let pause = {
                        let mut hook = self.snapshot_capture_pause.lock().unwrap();
                        if hook
                            .as_ref()
                            .is_some_and(|h| h.staged == (offset + CAPTURE_ROWS).min(data.len()))
                        {
                            hook.take()
                        } else {
                            None
                        }
                    };
                    if let Some(pause) = pause {
                        let _ = pause.reached.send(());
                        let _ = pause.resume.await;
                    }
                }
            }
            loop {
                let key = account.clone();
                if self
                    .index_db(Some(epoch), move |db| db.snapshot_publish(&key, id))
                    .await
                    .ok_or_else(|| FAILURE.to_string())?
                {
                    break;
                }
                self.snapshot_cleanup(&account).await;
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            let key = account.clone();
            self.index_db(None, move |db| db.snapshot_delete(&key, id))
                .await;
        }
        self.snapshot_cleanup(&account).await;
        result.map(|()| "Snapshot saved.".into())
    }
    pub(crate) async fn snapshot_cleanup(&self, account: &str) {
        if !ytm_core::history::library::valid_account(account) {
            return;
        }
        loop {
            let key = account.to_string();
            if self
                .index_db(None, move |db| db.snapshot_cleanup(&key))
                .await
                .unwrap_or(0)
                == 0
            {
                break;
            }
        }
    }
}
pub fn export(dir: &std::path::Path, snapshot: &Snapshot) -> anyhow::Result<String> {
    export_to(
        &crate::export_directory::Destination::Default(dir.to_owned()),
        snapshot,
    )
}
fn export_to(
    dir: &crate::export_directory::Destination,
    snapshot: &Snapshot,
) -> anyhow::Result<String> {
    let title: String = snapshot
        .title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let value = serde_json::json!({
        "format":"ytm-revamped-playlist-snapshot","version":1,
        "playlist_id":snapshot.playlist_id,"title":snapshot.title,"taken_at":snapshot.taken_at,"source":snapshot.source.as_str(),
        "tracks":snapshot.tracks.iter().map(|t|serde_json::json!({"video_id":t.video_id,"title":t.title,"artists":t.artists,"album":t.album,"duration_s":t.duration_s})).collect::<Vec<_>>()
    });
    crate::listening_history::export_named_to(
        dir,
        &value,
        &format!(
            "ytm-revamped-snapshot-{title}-{}",
            crate::listening_history::local_date(snapshot.taken_at, true)
        ),
    )
}
pub type ReadJob<'a> = Job<'a, Vec<Snapshot>>;

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn delete_waits_for_capture_before_reclaiming_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let h = ListeningHistory::start(dir.path().join("history.db"));
        h.scope(Some(1)).await;
        h.resolve(1, "a".repeat(64)).await;
        h.snapshot_write(
            Some(1),
            "a".repeat(64),
            Write::Save {
                playlist: "PLtest".into(),
                title: "Test".into(),
                tracks: vec![],
                epoch: h.index_epoch.load(Ordering::SeqCst),
            },
        )
        .await
        .unwrap();
        let id = h
            .snapshot_read(Some(1), "a".repeat(64), "PLtest".into())
            .await
            .unwrap()[0]
            .id;
        let guard = h.snapshot_writes.lock().await;
        let (started, ready) = tokio::sync::oneshot::channel();
        let port = h.clone();
        let delete = tokio::spawn(async move {
            started.send(()).unwrap();
            port.snapshot_write(Some(1), "a".repeat(64), Write::Delete(id))
                .await
        });
        ready.await.unwrap();
        h.index_db(None, |_| Ok(())).await.unwrap();
        assert_eq!(
            h.snapshot_read(Some(1), "a".repeat(64), "PLtest".into())
                .await
                .unwrap()
                .len(),
            1
        );
        drop(guard);
        delete.await.unwrap().unwrap();
        assert!(
            h.snapshot_read(Some(1), "a".repeat(64), "PLtest".into())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(h.finish().await);
    }
    #[test]
    fn export_shape_no_account_and_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = Snapshot {
            id: 1,
            playlist_id: "PLtest".into(),
            title: "../A:? playlist".into(),
            taken_at: 123,
            source: Source::Manual,
            tracks: vec![Track {
                video_id: "00000000001".into(),
                title: "Synthetic".into(),
                artists: vec![],
                album: None,
                duration_s: Some(12),
                thumbnail: None,
            }],
        };
        let a = export(dir.path(), &snapshot).unwrap();
        let original = std::fs::read(dir.path().join(&a)).unwrap();
        let b = export(dir.path(), &snapshot).unwrap();
        assert_ne!(a, b);
        assert_eq!(original, std::fs::read(dir.path().join(a)).unwrap());
        let v: serde_json::Value = serde_json::from_slice(&original).unwrap();
        assert_eq!(v["format"], "ytm-revamped-playlist-snapshot");
        assert_eq!(v["version"], 1);
        assert_eq!(v.as_object().unwrap().len(), 7);
        assert_eq!(v["tracks"][0].as_object().unwrap().len(), 5);
        assert!(!String::from_utf8(original).unwrap().contains("account"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
    #[tokio::test]
    async fn manual_capture_recording_off_scope_fencing_and_delete_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let h = ListeningHistory::start(dir.path().join("history.db"));
        h.scope(Some(1)).await;
        h.resolve(1, "a".repeat(64)).await;
        let request = Write::Save {
            playlist: "PLtest".into(),
            title: "Test".into(),
            tracks: vec![],
            epoch: h.index_epoch.load(Ordering::SeqCst),
        };
        assert_eq!(
            h.snapshot_write(Some(1), "a".repeat(64), request.clone())
                .await
                .unwrap(),
            "Snapshot saved."
        );
        assert_eq!(
            h.snapshot_write(Some(1), "a".repeat(64), request.clone())
                .await
                .unwrap(),
            UNCHANGED
        );
        assert!(
            h.snapshot_write(Some(2), "a".repeat(64), request.clone())
                .await
                .is_err()
        );
        assert!(
            h.snapshot_write(Some(1), "b".repeat(64), request.clone())
                .await
                .is_err()
        );
        h.action(
            Some(1),
            "a".repeat(64),
            crate::listening_history::Action::Delete,
        )
        .await;
        assert!(
            h.snapshot_write(Some(1), "a".repeat(64), request)
                .await
                .is_err(),
            "a pre-delete capture cannot recreate history"
        );
        assert!(
            h.snapshot_read(Some(1), "a".repeat(64), "PLtest".into())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(h.finish().await);
    }
}
