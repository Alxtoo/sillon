//! Local service: all writes use bounded history-writer turns; no browse dependency.
use crate::listening_history::{ListeningHistory, Status};
use ytm_core::history::{
    HistoryError,
    organisation::{REFRESH_BATCH, Snapshot, Write},
};

fn current(status: &Status, session: Option<u64>, account: &str) -> bool {
    status.available
        && status.session == session
        && status.account.as_deref() == Some(account)
        && ytm_core::history::library::valid_account(account)
}
impl ListeningHistory {
    pub async fn organisation_read(
        &self,
        session: Option<u64>,
        account: String,
    ) -> Result<Snapshot, String> {
        self.read_snapshot(session, account, |db, account| {
            db.organisation_snapshot(account).map_err(|e| e.to_string())
        })
        .await
    }
    pub async fn organisation_write(
        &self,
        session: Option<u64>,
        account: String,
        request: Write,
    ) -> Result<String, String> {
        let requests = if let Write::Refresh(rows) = request {
            rows.chunks(REFRESH_BATCH)
                .map(|rows| Write::Refresh(rows.to_vec()))
                .collect()
        } else {
            vec![request]
        };
        let mut value = String::new();
        for request in requests {
            let status = self.status();
            if !current(&status.borrow(), session, &account) {
                return Err("Account changed. Please retry.".into());
            }
            let account = account.clone();
            value = self
                .index_db(None, move |db| {
                    if !current(&status.borrow(), session, &account)
                        || db.account(session)? != account
                    {
                        return Err(HistoryError::Invalid);
                    }
                    Ok(db
                        .organisation_write(&account, request, ytm_core::now_unix())
                        .map_err(|e| e.to_string()))
                })
                .await
                .ok_or("Playlist organisation is unavailable. Please retry.")??;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn writer_refresh_splits_batches_and_rejects_old_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let history = ListeningHistory::start(dir.path().join("history.db"));
        history.scope(Some(1)).await;
        history.resolve(1, "a".repeat(64)).await;
        let a = "a".repeat(64);
        let id = history
            .organisation_write(
                Some(1),
                a.clone(),
                Write::Folder {
                    id: None,
                    name: "Local".into(),
                },
            )
            .await
            .unwrap();
        let rows: Vec<_> = (0..101)
            .map(|i| ytm_core::history::organisation::Member {
                playlist_id: format!("PLfake{i}"),
                folder_id: id.clone(),
                title: "Updated".into(),
                thumbnail: None,
            })
            .collect();
        for row in &rows {
            history
                .organisation_write(
                    Some(1),
                    a.clone(),
                    Write::Move {
                        playlist_id: row.playlist_id.clone(),
                        folder_id: Some(id.clone()),
                        title: "Old".into(),
                        thumbnail: None,
                    },
                )
                .await
                .unwrap();
        }
        history
            .organisation_write(Some(1), a.clone(), Write::Refresh(rows))
            .await
            .unwrap();
        assert!(
            history
                .organisation_read(Some(1), a.clone())
                .await
                .unwrap()
                .members
                .iter()
                .all(|m| m.title == "Updated")
        );
        history.scope(Some(2)).await;
        assert!(
            history
                .organisation_write(Some(1), a.clone(), Write::DeleteFolder(id))
                .await
                .is_err()
        );
        assert!(history.organisation_read(Some(1), a).await.is_err());
        history.resolve(2, "b".repeat(64)).await;
        assert!(
            history
                .organisation_read(Some(2), "b".repeat(64))
                .await
                .unwrap()
                .folders
                .is_empty()
        );
        assert!(history.finish().await);
    }
}
