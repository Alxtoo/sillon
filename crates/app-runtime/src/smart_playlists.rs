//! Offline smart-playlist service. Never routes through browse or remote mutation ports.
use crate::listening_history::{ListeningHistory, Status};
use std::{future::Future, pin::Pin};
use ytm_core::{
    history::{HistoryDb, HistoryError, smart::Definition},
    smart::{Evaluation, SmartPlaylist},
};
pub type Job<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;
#[derive(Clone, Debug)]
pub enum Read {
    List,
    Open(String),
    Editor(Option<String>),
    Preview(SmartPlaylist),
}
#[derive(Clone, Debug, Default)]
pub struct ReadResult {
    pub definitions: Vec<Definition>,
    pub playlists: Vec<(String, String)>,
    pub built: bool,
    pub rules: Option<SmartPlaylist>,
    pub invalid: bool,
    pub evaluation: Option<Evaluation>,
}
#[derive(Clone, Debug)]
pub enum Write {
    Save {
        id: Option<String>,
        rules: SmartPlaylist,
    },
    Delete(String),
    Export {
        rules: SmartPlaylist,
        evaluation: Evaluation,
    },
}
fn failure() -> String {
    "Smart playlist operation failed. Please try again.".into()
}
fn current(status: &Status, session: Option<u64>, account: &str) -> bool {
    status.available
        && status.session == session
        && status.account.as_deref() == Some(account)
        && ytm_core::history::library::valid_account(account)
}
impl ListeningHistory {
    /// Shared bounded read-only worker for local consumers; never uses the writer.
    pub(crate) async fn read_snapshot<T: Send + 'static>(
        &self,
        session: Option<u64>,
        account: String,
        read: impl FnOnce(&HistoryDb, &str) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        if !current(&self.status().borrow(), session, &account) {
            return Err(failure());
        }
        let permit = self
            .smart_reads
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| failure())?;
        // Recheck after waiting for another reader; VM generations fence late results.
        if !current(&self.status().borrow(), session, &account) {
            return Err(failure());
        }
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let db = HistoryDb::open_read_only(&path).map_err(|_| failure())?;
            read(&db, &account)
        })
        .await
        .map_err(|_| failure())?
    }
    pub async fn smart_read(
        &self,
        session: Option<u64>,
        account: String,
        request: Read,
        enabled: bool,
        seed: u64,
    ) -> Result<ReadResult, String> {
        self.read_snapshot(session, account, move |db, account| {
            let snapshot = db.smart_snapshot(account, enabled).map_err(|_| failure())?;
            let (rules, invalid) = match request {
                Read::List => (None, false),
                Read::Preview(r) => (Some(r), false),
                Read::Editor(None) => (Some(SmartPlaylist::default()), false),
                Read::Open(ref id) | Read::Editor(Some(ref id)) => {
                    let definition = snapshot
                        .definitions
                        .iter()
                        .find(|d| d.id == *id)
                        .ok_or_else(failure)?;
                    match &definition.rules {
                        Ok(r) => (Some(r.clone()), false),
                        Err(_) => (
                            Some(SmartPlaylist {
                                name: definition.name.clone(),
                                ..Default::default()
                            }),
                            true,
                        ),
                    }
                }
            };
            let evaluation = rules
                .as_ref()
                .filter(|_| !invalid)
                .map(|r| {
                    ytm_core::smart::evaluate(
                        &snapshot.tracks,
                        &snapshot.stats,
                        r,
                        ytm_core::now_unix(),
                        seed,
                        snapshot.quality,
                    )
                })
                .transpose()
                .map_err(|e| e.to_string())?;
            Ok(ReadResult {
                definitions: snapshot.definitions,
                playlists: snapshot.playlists,
                built: snapshot.built,
                rules,
                invalid,
                evaluation,
            })
        })
        .await
    }
    pub async fn smart_write(
        &self,
        session: Option<u64>,
        account: String,
        request: Write,
    ) -> Result<String, String> {
        if !current(&self.status().borrow(), session, &account) {
            return Err(failure());
        }
        if let Write::Export { rules, evaluation } = request {
            return tokio::task::spawn_blocking(move || {
                export(
                    &crate::listening_history::downloads().map_err(|_| failure())?,
                    &rules,
                    &evaluation,
                    ytm_core::now_unix(),
                )
                .map_err(|_| failure())
            })
            .await
            .map_err(|_| failure())?;
        }
        let status = self.status();
        self.index_db(None, move |db| {
            if !current(&status.borrow(), session, &account) || db.account(session)? != account {
                return Err(HistoryError::Invalid);
            }
            match request {
                Write::Save { id, rules } => {
                    db.smart_save(&account, id.as_deref(), &rules, ytm_core::now_unix())
                }
                Write::Delete(id) => db.smart_delete(&account, &id).map(|_| id),
                Write::Export { .. } => unreachable!(),
            }
        })
        .await
        .ok_or_else(failure)
    }
}
pub fn export(
    dir: &std::path::Path,
    rules: &SmartPlaylist,
    evaluation: &Evaluation,
    now: i64,
) -> anyhow::Result<String> {
    let name: String = rules
        .name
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
    let value = serde_json::json!({"format":"ytm-revamped-smart-playlist","version":1,"name":rules.name,"rules":rules,"exported_at":now,"tracks":evaluation.matches.iter().map(|m| serde_json::json!({"video_id":m.track.video_id,"title":m.track.title,"artists":m.track.artists,"album":m.track.album,"duration_s":m.track.duration_s})).collect::<Vec<_>>()});
    crate::listening_history::export_named(
        dir,
        &value,
        &format!(
            "ytm-revamped-smart-{name}-{}",
            crate::listening_history::local_date(now, true)
        ),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_has_required_shape_no_account_and_never_clobbers() {
        let dir = tempfile::tempdir().unwrap();
        let rules = SmartPlaylist {
            name: "../../unsafe:name".into(),
            ..Default::default()
        };
        let e = Evaluation {
            matches: vec![
                ytm_core::smart::Match {
                    track: ytm_core::models::Track {
                        video_id: "00000000001".into(),
                        title: "Synthetic song".into(),
                        artists: vec![ytm_core::models::ArtistRef {
                            name: "Synthetic artist".into(),
                            id: Some("UCsynthetic".into()),
                        }],
                        album: Some(ytm_core::models::AlbumRef {
                            name: "Synthetic album".into(),
                            id: Some("MPREsynthetic".into()),
                        }),
                        duration_s: Some(123),
                        thumbnail: Some("https://i.ytimg.com/vi/00000000001/default.jpg".into()),
                    },
                    reason: "Liked".into(),
                },
                ytm_core::smart::Match {
                    track: ytm_core::models::Track {
                        video_id: "00000000002".into(),
                        title: "Bare song".into(),
                        artists: vec![],
                        album: None,
                        duration_s: None,
                        thumbnail: None,
                    },
                    reason: "Liked".into(),
                },
            ],
            ..Default::default()
        };
        let a = export(dir.path(), &rules, &e, 100).unwrap();
        let bytes = std::fs::read(dir.path().join(&a)).unwrap();
        let b = export(dir.path(), &rules, &Evaluation::default(), 100).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(dir.path().join(&a)).unwrap(), bytes);
        assert!(!a.contains('/') && !a.contains(':'));
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["format"], "ytm-revamped-smart-playlist");
        assert_eq!(value["version"], 1);
        assert_eq!(value["name"], rules.name);
        assert_eq!(value["rules"], serde_json::to_value(&rules).unwrap());
        assert_eq!(value["exported_at"], 100);
        assert_eq!(
            value["tracks"],
            serde_json::json!([
                {"video_id":"00000000001","title":"Synthetic song","artists":[{"name":"Synthetic artist","id":"UCsynthetic"}],"album":{"name":"Synthetic album","id":"MPREsynthetic"},"duration_s":123},
                {"video_id":"00000000002","title":"Bare song","artists":[],"album":null,"duration_s":null}
            ])
        );
        let text = String::from_utf8(bytes).unwrap();
        for excluded in [
            "account",
            "session",
            "thumbnail",
            "artwork",
            "https://",
            "reason",
        ] {
            assert!(
                !text.contains(excluded),
                "unexpected export field: {excluded}"
            );
        }
        assert_eq!(value["rules"]["version"], 1);
    }
    #[tokio::test]
    async fn writer_crud_and_read_only_service_are_scope_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let history = ListeningHistory::start(path.clone());
        history.scope(Some(1)).await;
        history.resolve(1, "a".repeat(64)).await;
        let a = "a".repeat(64);
        let rules = SmartPlaylist::default();
        let id = history
            .smart_write(
                Some(1),
                a.clone(),
                Write::Save {
                    id: None,
                    rules: rules.clone(),
                },
            )
            .await
            .unwrap();
        let result = history
            .smart_read(Some(1), a.clone(), Read::Open(id.clone()), false, 1)
            .await
            .unwrap();
        assert_eq!(result.rules, Some(rules));
        assert!(!result.evaluation.unwrap().quality.history_enabled);
        history.scope(Some(2)).await;
        assert!(
            history
                .smart_write(Some(1), a.clone(), Write::Delete(id.clone()))
                .await
                .is_err()
        );
        assert!(
            HistoryDb::open_read_only(&path)
                .unwrap()
                .smart_exists(&a, &id)
                .unwrap()
        );
        assert!(history.finish().await);
    }
}
