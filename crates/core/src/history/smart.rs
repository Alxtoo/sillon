//! Small definition writes use the history writer; evaluation reads use a separate read-only DB.
use super::{
    HistoryDb, HistoryError,
    library::{self, IndexedTrack, Metadata},
};
use crate::smart::{Quality, SmartPlaylist, Stats};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

pub const MIGRATION: &str = "
ALTER TABLE library_track_data ADD COLUMN thumbnail TEXT;
DROP VIEW library_tracks;
CREATE VIEW library_tracks AS SELECT h.account,h.video_id,d.title,d.artists_json,
 d.primary_artist,d.primary_artist_id,d.album,d.album_id,d.duration_s,d.updated_at,d.thumbnail
 FROM library_track_heads h JOIN library_track_data d ON d.id=h.data_id;
CREATE TABLE smart_playlists (
 account TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, rules_json TEXT NOT NULL,
 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(account,id)
);";
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub id: String,
    pub name: String,
    pub rules: Result<SmartPlaylist, crate::smart::Validation>,
}
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub definitions: Vec<Definition>,
    pub tracks: Vec<IndexedTrack>,
    pub stats: HashMap<String, Stats>,
    pub has_plays: bool,
    pub quality: Quality,
    pub playlists: Vec<(String, String)>,
    pub built: bool,
}
fn account(account: &str) -> Result<(), HistoryError> {
    if library::valid_account(account) {
        Ok(())
    } else {
        Err(HistoryError::Invalid)
    }
}
impl HistoryDb {
    pub fn smart_list(&self, scope: &str) -> Result<Vec<Definition>, HistoryError> {
        account(scope)?;
        Ok(self.conn.prepare("SELECT id,name,rules_json FROM smart_playlists WHERE account=?1 ORDER BY name,id LIMIT 100")?.query_map([scope], |r| {
            let json: String = r.get(2)?;
            Ok(Definition { id: r.get(0)?, name: r.get(1)?, rules: SmartPlaylist::from_json(&json) })
        })?.collect::<Result<_,_>>()?)
    }
    pub fn smart_save(
        &mut self,
        scope: &str,
        id: Option<&str>,
        rules: &SmartPlaylist,
        now: i64,
    ) -> Result<String, HistoryError> {
        account(scope)?;
        let rules = rules.normalized().map_err(|_| HistoryError::Invalid)?;
        let json = serde_json::to_string(&rules).map_err(|_| HistoryError::Invalid)?;
        if json.len() > crate::smart::MAX_JSON_BYTES {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.transaction()?;
        let id = if let Some(id) = id {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM smart_playlists WHERE account=?1 AND id=?2)",
                params![scope, id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(HistoryError::Invalid);
            }
            tx.execute("UPDATE smart_playlists SET name=?3,rules_json=?4,updated_at=?5 WHERE account=?1 AND id=?2", params![scope,id,rules.name,json,now])?;
            id.to_owned()
        } else {
            let count: u32 = tx.query_row(
                "SELECT COUNT(*) FROM smart_playlists WHERE account=?1",
                [scope],
                |r| r.get(0),
            )?;
            if count >= 100 {
                return Err(HistoryError::Invalid);
            }
            let id: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO smart_playlists VALUES (?1,?2,?3,?4,?5,?5)",
                params![scope, id, rules.name, json, now],
            )?;
            id
        };
        tx.commit()?;
        Ok(id)
    }
    pub fn smart_delete(&self, scope: &str, id: &str) -> Result<(), HistoryError> {
        account(scope)?;
        self.conn.execute(
            "DELETE FROM smart_playlists WHERE account=?1 AND id=?2",
            params![scope, id],
        )?;
        Ok(())
    }
    /// A single WAL snapshot, including definitions, metadata, memberships, and one grouped stats query.
    /// Invoke only on a blocking task with open_read_only(), never on the history writer.
    pub fn smart_snapshot(&self, scope: &str, enabled: bool) -> Result<Snapshot, HistoryError> {
        account(scope)?;
        let _snapshot = self.conn.unchecked_transaction()?;
        let definitions = self.smart_list(scope)?;
        let summary = self.library_summary_inner(scope)?;
        let built = summary.last_refresh.is_some();
        let mut tracks = self.conn.prepare("SELECT video_id,title,artists_json,album,album_id,duration_s,thumbnail FROM library_tracks WHERE account=?1 ORDER BY video_id LIMIT 25000")?.query_map([scope], |r| {
            let json: String = r.get(2)?;
            Ok(IndexedTrack { metadata: Metadata { video_id:r.get(0)?,title:r.get(1)?,artists:serde_json::from_str(&json).map_err(|_| rusqlite::Error::InvalidQuery)?,album:r.get(3)?,album_id:r.get(4)?,duration_s:r.get(5)?,thumbnail:r.get(6)? }, liked:false,in_library_songs:false,playlists:vec![] })
        })?.collect::<Result<Vec<_>,_>>()?;
        let positions: HashMap<_, _> = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.metadata.video_id.clone(), i))
            .collect();
        for row in self.conn.prepare("SELECT DISTINCT m.video_id,m.source_id,s.kind FROM library_membership m JOIN library_sources s ON s.account=m.account AND s.source_id=m.source_id WHERE m.account=?1 AND s.status<>'removing' ORDER BY m.video_id,m.source_id")?.query_map([scope], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))? {
            let (video,id,kind) = row?;
            if let Some(i) = positions.get(&video) {
                match kind.as_str() { "liked" => tracks[*i].liked = true, "library_songs" => tracks[*i].in_library_songs = true, _ => tracks[*i].playlists.push(id) }
            }
        }
        let playlists = self.conn.prepare("SELECT source_id,title FROM library_sources WHERE account=?1 AND kind='playlist' AND status<>'removing' ORDER BY title,source_id LIMIT 200")?.query_map([scope], |r| Ok((r.get(0)?,r.get(1)?)))?.collect::<Result<_,_>>()?;
        let mut stats = HashMap::new();
        let mut has_plays = false;
        let mut recording_since: Option<i64> = None;
        // All outcomes share the same >=30s rule; completed counts even below 30s.
        for row in self.conn.prepare("SELECT video_id,SUM(CASE WHEN outcome='completed' OR played_s>=30 THEN 1 ELSE 0 END),SUM(CASE WHEN outcome='skipped' AND played_s<30 THEN 1 ELSE 0 END),MAX(CASE WHEN outcome='completed' OR played_s>=30 THEN started_at END),MIN(started_at) FROM plays WHERE account=?1 GROUP BY video_id")?.query_map([scope], |r| Ok((r.get::<_,String>(0)?,Stats { plays:r.get::<_,i64>(1)? as u64,skips:r.get::<_,i64>(2)? as u64,last_played:r.get(3)? },r.get::<_,i64>(4)?)))? {
            let (id, value, first) = row?;
            has_plays |= value.plays > 0;
            recording_since = Some(recording_since.map_or(first, |s| s.min(first)));
            if positions.contains_key(&id) { stats.insert(id, value); }
        }
        Ok(Snapshot {
            definitions,
            tracks,
            stats,
            has_plays,
            quality: Quality::new(&summary.coverage, enabled, recording_since),
            playlists,
            built,
        })
    }
    pub fn smart_exists(&self, scope: &str, id: &str) -> Result<bool, HistoryError> {
        account(scope)?;
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM smart_playlists WHERE account=?1 AND id=?2",
                params![scope, id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}
#[cfg(test)]
mod tests;
