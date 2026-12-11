//! Bounded metadata only; refresh state and memberships share the history writer transaction.
use super::{HistoryDb, HistoryError};
use crate::models::{ArtistRef, Track};
use rusqlite::{OptionalExtension, Transaction, params};
use std::collections::BTreeMap;

fn text(value: &str) -> String {
    value.chars().take(256).collect()
}

pub const MAX_TRACKS: usize = 25_000;
pub const MAX_SOURCE_TRACKS: usize = 5_000;
pub const MAX_PLAYLISTS: usize = 200;
/// Includes retained memberships of partial and removing sources, across all playlists.
pub const MAX_MEMBERSHIPS: usize = 100_000;
pub const CLEANUP_MEMBERSHIPS: usize = 1_000;
pub const CLEANUP_TRACKS: usize = 250;
pub const CLEANUP_MIGRATION: &str = "
ALTER TABLE library_refresh ADD COLUMN gc_after TEXT;
";
pub const MIGRATION: &str = "
CREATE TABLE library_tracks (
 account TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL,
 artists_json TEXT NOT NULL, primary_artist TEXT, primary_artist_id TEXT,
 album TEXT, album_id TEXT, duration_s INTEGER, updated_at INTEGER NOT NULL,
 PRIMARY KEY(account, video_id)
);
CREATE TABLE library_sources (
 account TEXT NOT NULL, source_id TEXT NOT NULL, kind TEXT NOT NULL,
 title TEXT NOT NULL, status TEXT NOT NULL, reason TEXT, item_count INTEGER NOT NULL DEFAULT 0,
 fetched_at INTEGER, generation INTEGER NOT NULL, PRIMARY KEY(account, source_id)
);
CREATE TABLE library_membership (
 account TEXT NOT NULL, source_id TEXT NOT NULL, video_id TEXT NOT NULL, position INTEGER NOT NULL,
 PRIMARY KEY(account, source_id, position)
);
CREATE INDEX library_membership_track ON library_membership(account, video_id);
CREATE TABLE library_refresh (
 account TEXT PRIMARY KEY, generation INTEGER NOT NULL, list_complete INTEGER NOT NULL DEFAULT 0,
 list_reason TEXT, last_refresh INTEGER, last_complete_refresh INTEGER
);";

pub const CHUNK_ROWS: usize = 250;
pub const STAGING_MIGRATION: &str = "
ALTER TABLE library_refresh ADD COLUMN in_progress INTEGER NOT NULL DEFAULT 0;
ALTER TABLE library_sources ADD COLUMN committed_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE library_tracks RENAME TO library_old_tracks;
CREATE TABLE library_track_data (
 id INTEGER PRIMARY KEY, account TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL,
 artists_json TEXT NOT NULL, primary_artist TEXT, primary_artist_id TEXT,
 album TEXT, album_id TEXT, duration_s INTEGER, updated_at INTEGER NOT NULL
);
INSERT INTO library_track_data SELECT rowid,* FROM library_old_tracks;
CREATE INDEX library_data_account ON library_track_data(account);
CREATE TABLE library_track_heads (
 account TEXT NOT NULL, video_id TEXT NOT NULL, data_id INTEGER NOT NULL,
 PRIMARY KEY(account,video_id)
);
CREATE INDEX library_heads_data ON library_track_heads(data_id);
INSERT INTO library_track_heads SELECT account,video_id,rowid FROM library_old_tracks;
DROP TABLE library_old_tracks;
CREATE VIEW library_tracks AS SELECT h.account,h.video_id,d.title,d.artists_json,
 d.primary_artist,d.primary_artist_id,d.album,d.album_id,d.duration_s,d.updated_at
 FROM library_track_heads h JOIN library_track_data d ON d.id=h.data_id;
CREATE TABLE library_staging (
 account TEXT NOT NULL, source_id TEXT NOT NULL, generation INTEGER NOT NULL,
 position INTEGER NOT NULL, data_id INTEGER NOT NULL, video_id TEXT NOT NULL,
 PRIMARY KEY(account, source_id, generation, position)
);
CREATE INDEX library_staging_data ON library_staging(data_id);";

/// Only the constructor can create these bounded, serialized rows. Run it off the writer.
#[derive(Clone, Debug)]
pub struct Prepared {
    metadata: Metadata,
    artists_json: String,
}
impl Prepared {
    pub fn new(metadata: &Metadata) -> Result<Self, HistoryError> {
        let mut metadata = metadata.bounded().ok_or(HistoryError::Invalid)?;
        let mut artists_json =
            serde_json::to_string(&metadata.artists).map_err(|_| HistoryError::Invalid)?;
        while artists_json.len() > 4096 {
            metadata.artists.pop();
            artists_json =
                serde_json::to_string(&metadata.artists).map_err(|_| HistoryError::Invalid)?;
        }
        Ok(Self {
            metadata,
            artists_json,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Liked,
    LibrarySongs,
    Playlist,
}
impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Liked => "liked",
            Self::LibrarySongs => "library_songs",
            Self::Playlist => "playlist",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Complete,
    Partial,
    Failed,
    Pending,
}
impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Pending => "pending",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Capped,
    Cancelled,
    Error,
    NotFound,
}
impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Capped => "capped",
            Self::Cancelled => "cancelled",
            Self::Error => "error",
            Self::NotFound => "not_found",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Source {
    pub id: String,
    pub kind: Kind,
    pub title: String,
}
impl Source {
    pub fn liked() -> Self {
        Self {
            id: "LM".into(),
            kind: Kind::Liked,
            title: "Liked Music".into(),
        }
    }
    pub fn songs() -> Self {
        Self {
            id: "library_songs".into(),
            kind: Kind::LibrarySongs,
            title: "Library songs".into(),
        }
    }
    fn valid(&self) -> bool {
        match self.kind {
            Kind::Liked => self.id == "LM",
            Kind::LibrarySongs => self.id == "library_songs",
            Kind::Playlist => {
                playlist_id(&self.id).as_deref() == Some(&self.id) && self.id.starts_with("PL")
            }
        }
    }
}
/// Mirrors bridge/src/browse.mjs playlistIdOf, including VL normalization.
pub fn playlist_id(id: &str) -> Option<String> {
    let id = id.strip_prefix("VL").unwrap_or(id);
    ((2..=80).contains(&id.len()) && id.bytes().all(id_byte)).then(|| id.to_owned())
}
fn id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}
pub fn valid_account(account: &str) -> bool {
    account.len() == 64
        && account
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn check_account(account: &str) -> Result<(), HistoryError> {
    if valid_account(account) {
        Ok(())
    } else {
        Err(HistoryError::Invalid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub video_id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub duration_s: Option<u32>,
    pub thumbnail: Option<String>,
}
impl Metadata {
    pub fn from_track(track: &Track) -> Option<Self> {
        if track.video_id.len() != 11 || !track.video_id.bytes().all(id_byte) {
            return None;
        }
        Some(Self {
            video_id: track.video_id.clone(),
            title: text(&track.title),
            artists: track
                .artists
                .iter()
                .take(8)
                .map(|a| ArtistRef {
                    name: text(&a.name),
                    id: a
                        .id
                        .as_ref()
                        .filter(|s| s.len() == 24 && s.starts_with("UC") && s.bytes().all(id_byte))
                        .cloned(),
                })
                .collect(),
            album: track.album.as_ref().map(|a| text(&a.name)),
            album_id: track
                .album
                .as_ref()
                .and_then(|a| a.id.as_ref())
                .filter(|s| {
                    (8..=64).contains(&s.len()) && s.starts_with("MPRE") && s.bytes().all(id_byte)
                })
                .cloned(),
            duration_s: track.duration_s,
            thumbnail: track
                .thumbnail
                .as_deref()
                .filter(|u| u.len() <= 2048)
                .and_then(|u| crate::thumbnail::sized_url(u, 160, 160)),
        })
    }
    pub fn track(&self) -> Track {
        Track {
            video_id: self.video_id.clone(),
            title: self.title.clone(),
            artists: self.artists.clone(),
            album: self.album.as_ref().map(|name| crate::models::AlbumRef {
                name: name.clone(),
                id: self.album_id.clone(),
            }),
            duration_s: self.duration_s,
            thumbnail: self.thumbnail.clone(),
        }
    }
    fn bounded(&self) -> Option<Self> {
        Self::from_track(&self.track())
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    pub sources_total: usize,
    pub complete_sources: usize,
    pub partial: usize,
    pub failed: usize,
    pub pending: usize,
    pub source_list_complete: bool,
    pub source_list_reason: Option<String>,
    pub last_complete_refresh: Option<i64>,
    pub complete: bool,
    pub refreshing: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub tracks: usize,
    pub coverage: Coverage,
    pub last_refresh: Option<i64>,
    pub sources: BTreeMap<(String, String), usize>,
}
#[derive(Clone, Debug)]
pub struct IndexedTrack {
    pub metadata: Metadata,
    pub liked: bool,
    pub in_library_songs: bool,
    pub playlists: Vec<String>,
}
#[derive(Debug)]
pub struct Page {
    pub tracks: Vec<IndexedTrack>,
    pub coverage: Coverage,
    pub next: Option<String>,
}
#[derive(Debug)]
pub struct SourceCoverage {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub reason: Option<String>,
    pub item_count: usize,
    pub fetched_at: Option<i64>,
}

pub(super) fn delete(tx: &Transaction<'_>, account: &str) -> Result<(), HistoryError> {
    for table in [
        "library_staging",
        "library_membership",
        "library_sources",
        "library_track_heads",
        "library_track_data",
        "library_refresh",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE account = ?1"),
            [account],
        )?;
    }
    Ok(())
}
impl HistoryDb {
    pub fn library_begin(&mut self, account: &str) -> Result<i64, HistoryError> {
        check_account(account)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM library_staging WHERE account=?1", [account])?;
        tx.execute("INSERT INTO library_refresh(account, generation) VALUES (?1,1) ON CONFLICT(account) DO UPDATE SET generation=generation+1", [account])?;
        let generation = tx.query_row(
            "SELECT generation FROM library_refresh WHERE account=?1",
            [account],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE library_refresh SET in_progress=1,gc_after=NULL WHERE account=?1",
            [account],
        )?;
        tx.commit()?;
        Ok(generation)
    }
    pub fn library_register(
        &mut self,
        account: &str,
        generation: i64,
        sources: &[Source],
    ) -> Result<(), HistoryError> {
        check_account(account)?;
        if sources.len() > MAX_PLAYLISTS + 2 || sources.iter().any(|s| !s.valid()) {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.transaction()?;
        if !current(&tx, account, generation)? {
            return Err(HistoryError::Invalid);
        }
        for source in sources {
            // Finish previously authorised removal before re-adding a fresh source.
            let removing: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM library_sources WHERE account=?1 AND source_id=?2 AND status='removing')", params![account,source.id], |r| r.get(0))?;
            if removing {
                return Err(HistoryError::Invalid);
            }
            tx.execute("INSERT INTO library_sources(account,source_id,kind,title,status,reason,generation) VALUES (?1,?2,?3,?4,'pending','cancelled',?5) ON CONFLICT(account,source_id) DO UPDATE SET generation=excluded.generation", params![account,source.id,source.kind.as_str(),text(&source.title),generation])?;
        }
        tx.commit()?;
        Ok(())
    }
    /// Convenience for synchronous callers; the app uses stage/promote in separate writer turns.
    pub fn library_commit(
        &mut self,
        account: &str,
        generation: i64,
        source: &Source,
        tracks: &[Metadata],
        state: State,
        reason: Option<Reason>,
    ) -> Result<State, HistoryError> {
        if tracks.len() > MAX_SOURCE_TRACKS {
            return Err(HistoryError::Invalid);
        }
        let rows = tracks
            .iter()
            .map(Prepared::new)
            .collect::<Result<Vec<_>, _>>()?;
        if state == State::Complete {
            for (i, chunk) in rows.chunks(CHUNK_ROWS).enumerate() {
                self.library_stage(account, generation, source, i * CHUNK_ROWS, chunk)?;
            }
        }
        self.library_promote(account, generation, source, state, reason)
    }
    pub fn library_stage(
        &mut self,
        account: &str,
        generation: i64,
        source: &Source,
        offset: usize,
        rows: &[Prepared],
    ) -> Result<(), HistoryError> {
        check_account(account)?;
        if !source.valid()
            || rows.len() > CHUNK_ROWS
            || offset.saturating_add(rows.len()) > MAX_SOURCE_TRACKS
        {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.transaction()?;
        check_source(&tx, account, generation, source)?;
        {
            let mut data = tx.prepare_cached("INSERT INTO library_track_data(account,video_id,title,artists_json,primary_artist,primary_artist_id,album,album_id,duration_s,updated_at,thumbnail) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)")?;
            let mut insert =
                tx.prepare_cached("INSERT INTO library_staging VALUES (?1,?2,?3,?4,?5,?6)")?;
            for (i, row) in rows.iter().enumerate() {
                let t = &row.metadata;
                data.execute(params![
                    account,
                    t.video_id,
                    t.title,
                    row.artists_json,
                    t.artists.first().map(|a| &a.name),
                    t.artists.first().and_then(|a| a.id.as_ref()),
                    t.album,
                    t.album_id,
                    t.duration_s,
                    crate::now_unix(),
                    t.thumbnail
                ])?;
                insert.execute(params![
                    account,
                    source.id,
                    generation,
                    (offset + i) as i64,
                    tx.last_insert_rowid(),
                    t.video_id
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    /// Metadata and memberships become visible together, only after the entire source succeeds.
    pub fn library_promote(
        &mut self,
        account: &str,
        generation: i64,
        source: &Source,
        mut state: State,
        mut reason: Option<Reason>,
    ) -> Result<State, HistoryError> {
        check_account(account)?;
        if !source.valid() || (state == State::Complete) != reason.is_none() {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.transaction()?;
        check_source(&tx, account, generation, source)?;
        if state == State::Complete {
            let count: u32 = tx.query_row("SELECT COUNT(*) FROM (SELECT video_id FROM library_tracks WHERE account=?1 UNION SELECT video_id FROM library_staging WHERE account=?1 AND source_id=?2 AND generation=?3)", params![account,source.id,generation], |r| r.get(0))?;
            let (old_total, old_source, staged): (i64, i64, i64) = tx.query_row("SELECT (SELECT COUNT(*) FROM library_membership WHERE account=?1), (SELECT COUNT(*) FROM library_membership WHERE account=?1 AND source_id=?2), (SELECT COUNT(*) FROM library_staging WHERE account=?1 AND source_id=?2 AND generation=?3)", params![account,source.id,generation], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            let new_total = old_total - old_source + staged;
            // Legacy over-cap stores must be able to shrink through complete replacements.
            if count as usize > MAX_TRACKS
                || (new_total > MAX_MEMBERSHIPS as i64 && new_total > old_total)
            {
                state = State::Partial;
                reason = Some(Reason::Capped);
            }
        }
        if state == State::Complete {
            tx.execute("INSERT INTO library_track_heads SELECT account,video_id,data_id FROM library_staging WHERE account=?1 AND source_id=?2 AND generation=?3 ORDER BY position ON CONFLICT(account,video_id) DO UPDATE SET data_id=excluded.data_id", params![account,source.id,generation])?;
            tx.execute(
                "DELETE FROM library_membership WHERE account=?1 AND source_id=?2",
                params![account, source.id],
            )?;
            tx.execute("INSERT INTO library_membership SELECT account,source_id,video_id,position FROM library_staging WHERE account=?1 AND source_id=?2 AND generation=?3", params![account,source.id,generation])?;
        }
        tx.execute("UPDATE library_sources SET title=?7,status=?3,reason=?4,fetched_at=?5,committed_generation=?6,item_count=CASE WHEN ?3='complete' THEN (SELECT COUNT(*) FROM library_membership WHERE account=?1 AND source_id=?2) ELSE item_count END WHERE account=?1 AND source_id=?2", params![account,source.id,state.as_str(),reason.map(Reason::as_str),crate::now_unix(),generation,text(&source.title)])?;
        tx.execute(
            "DELETE FROM library_staging WHERE account=?1 AND source_id=?2 AND generation=?3",
            params![account, source.id, generation],
        )?;
        tx.commit()?;
        Ok(state)
    }
    pub fn library_finish(
        &mut self,
        account: &str,
        generation: i64,
        list_complete: bool,
        reason: Option<Reason>,
        now: i64,
    ) -> Result<(), HistoryError> {
        check_account(account)?;
        if list_complete != reason.is_none() {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.transaction()?;
        // Delete history invalidates even a late completion of the old refresh.
        if !current(&tx, account, generation)? {
            return Ok(());
        }
        tx.execute(
            "DELETE FROM library_staging WHERE account=?1 AND generation=?2",
            params![account, generation],
        )?;
        tx.execute(
            "UPDATE library_refresh SET in_progress=0 WHERE account=?1",
            [account],
        )?;
        if reason == Some(Reason::Cancelled) {
            tx.commit()?;
            return Ok(());
        }
        if reason == Some(Reason::Error) {
            tx.execute("UPDATE library_sources SET reason='error' WHERE account=?1 AND status='pending' AND fetched_at IS NULL", [account])?;
        }
        if list_complete {
            tx.execute(
                "UPDATE library_sources SET status='removing' WHERE account=?1 AND generation<>?2",
                params![account, generation],
            )?;
        }
        let incomplete: i64 = tx.query_row(
            "SELECT COUNT(*) FROM library_sources WHERE account=?1 AND status<>'removing' AND (status<>'complete' OR committed_generation<>?2)",
            params![account,generation],
            |r| r.get(0),
        )?;
        let required: i64 = tx.query_row("SELECT COUNT(*) FROM library_sources WHERE account=?1 AND source_id IN ('LM','library_songs') AND status='complete'",[account],|r| r.get(0))?;
        let complete = list_complete && incomplete == 0 && required == 2;
        tx.execute("UPDATE library_refresh SET gc_after=CASE WHEN ?2 THEN '' ELSE NULL END WHERE account=?1", params![account,complete])?;
        tx.execute("UPDATE library_refresh SET list_complete=?2,list_reason=?3,last_refresh=?4,last_complete_refresh=CASE WHEN ?5 THEN ?4 ELSE last_complete_refresh END WHERE account=?1", params![account,list_complete,reason.map(Reason::as_str),now,complete])?;
        tx.commit()?;
        Ok(())
    }
    /// One bounded writer turn. Resume persisted tombstones before registering a new source list.
    /// A positive return means progress (including GC rows examined); zero means finished.
    pub fn library_cleanup(&mut self, account: &str) -> Result<usize, HistoryError> {
        check_account(account)?;
        let tx = self.conn.transaction()?;
        let source: Option<String> = tx.query_row("SELECT source_id FROM library_sources WHERE account=?1 AND status='removing' LIMIT 1", [account], |r| r.get(0)).optional()?;
        if let Some(source) = source {
            let removed = tx.execute("DELETE FROM library_membership WHERE rowid IN (SELECT rowid FROM library_membership WHERE account=?1 AND source_id=?2 LIMIT ?3)", params![account,source,CLEANUP_MEMBERSHIPS as i64])?;
            tx.execute("DELETE FROM library_sources WHERE account=?1 AND source_id=?2 AND NOT EXISTS(SELECT 1 FROM library_membership WHERE account=?1 AND source_id=?2)", params![account,source])?;
            tx.commit()?;
            return Ok(removed.max(1));
        }
        let after: Option<String> = tx
            .query_row(
                "SELECT gc_after FROM library_refresh WHERE account=?1",
                [account],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(after) = after {
            // Bound examined rows too: LIMIT on an orphan-only search can scan every live track.
            let ids = tx.prepare("SELECT video_id FROM library_track_heads WHERE account=?1 AND video_id>?2 ORDER BY video_id LIMIT ?3")?.query_map(params![account,after,CLEANUP_TRACKS as i64], |r| r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
            for id in &ids {
                tx.execute("DELETE FROM library_track_heads WHERE account=?1 AND video_id=?2 AND NOT EXISTS(SELECT 1 FROM library_membership WHERE account=?1 AND video_id=?2)", params![account,id])?;
            }
            tx.execute(
                "UPDATE library_refresh SET gc_after=?2 WHERE account=?1",
                params![account, ids.last()],
            )?;
            tx.commit()?;
            return Ok(ids.len().max(1));
        }
        // Payloads are reclaimed only after their references have switched or been discarded.
        let removed = tx.execute("DELETE FROM library_track_data WHERE id IN (SELECT d.id FROM library_track_data d WHERE d.account=?1 AND NOT EXISTS(SELECT 1 FROM library_track_heads h WHERE h.data_id=d.id) AND NOT EXISTS(SELECT 1 FROM library_staging s WHERE s.data_id=d.id) LIMIT ?2)", params![account,CLEANUP_TRACKS as i64])?;
        tx.commit()?;
        Ok(removed)
    }
    pub fn library_summary(&self, account: &str) -> Result<Summary, HistoryError> {
        let _snapshot = self.conn.unchecked_transaction()?;
        self.library_summary_inner(account)
    }
    pub(super) fn library_summary_inner(&self, account: &str) -> Result<Summary, HistoryError> {
        let mut summary = Summary::default();
        // A read-only CLI can inspect a pre-index database without migrating it.
        if Self::version(&self.conn)? < 4 {
            return Ok(summary);
        }
        summary.tracks = self.conn.query_row(
            "SELECT COUNT(*) FROM library_tracks WHERE account=?1",
            [account],
            |r| r.get::<_, u32>(0),
        )? as usize;
        let mut stmt = self.conn.prepare("SELECT kind,status,COUNT(*) FROM library_sources WHERE account=?1 AND status<>'removing' GROUP BY kind,status")?;
        for row in stmt.query_map([account], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)? as usize,
            ))
        })? {
            let (kind, status, n) = row?;
            summary.coverage.sources_total += n;
            match status.as_str() {
                "complete" => summary.coverage.complete_sources += n,
                "partial" => summary.coverage.partial += n,
                "failed" => summary.coverage.failed += n,
                _ => summary.coverage.pending += n,
            }
            summary.sources.insert((kind, status), n);
        }
        if let Some((list, reason, last, full)) = self.conn.query_row("SELECT list_complete,list_reason,last_refresh,last_complete_refresh FROM library_refresh WHERE account=?1", [account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()? {
            summary.coverage.source_list_complete = list;
            summary.coverage.source_list_reason = reason;
            summary.last_refresh = last;
            summary.coverage.last_complete_refresh = full;
        }
        if Self::version(&self.conn)? >= 5 {
            summary.coverage.refreshing = self
                .conn
                .query_row(
                    "SELECT in_progress FROM library_refresh WHERE account=?1",
                    [account],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(false);
        }
        let required = summary
            .sources
            .get(&("liked".into(), "complete".into()))
            .copied()
            .unwrap_or(0)
            + summary
                .sources
                .get(&("library_songs".into(), "complete".into()))
                .copied()
                .unwrap_or(0);
        summary.coverage.complete = required == 2
            && summary.coverage.source_list_complete
            && summary.coverage.sources_total >= 2
            && summary.coverage.complete_sources == summary.coverage.sources_total;
        Ok(summary)
    }
    pub fn library_sources(&self, account: &str) -> Result<Vec<SourceCoverage>, HistoryError> {
        Ok(self.conn.prepare("SELECT source_id,kind,status,reason,item_count,fetched_at FROM library_sources WHERE account=?1 AND status<>'removing' ORDER BY source_id")?.query_map([account], |r| Ok(SourceCoverage { id:r.get(0)?,kind:r.get(1)?,status:r.get(2)?,reason:r.get(3)?,item_count:r.get::<_,u32>(4)? as usize,fetched_at:r.get(5)? }))?.collect::<Result<_,_>>()?)
    }
    /// Pure read, stable keyset pagination (at most 1,000 tracks per call).
    pub fn indexed_tracks(
        &self,
        account: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Page, HistoryError> {
        check_account(account)?;
        let _snapshot = self.conn.unchecked_transaction()?;
        let coverage = self.library_summary_inner(account)?.coverage;
        if Self::version(&self.conn)? < 4 {
            return Ok(Page {
                tracks: vec![],
                coverage,
                next: None,
            });
        }
        let limit = limit.clamp(1, 1000);
        let sql = if Self::version(&self.conn)? >= 7 {
            "SELECT video_id,title,artists_json,album,album_id,duration_s,thumbnail FROM library_tracks WHERE account=?1 AND video_id>?2 ORDER BY video_id LIMIT ?3"
        } else {
            "SELECT video_id,title,artists_json,album,album_id,duration_s,NULL FROM library_tracks WHERE account=?1 AND video_id>?2 ORDER BY video_id LIMIT ?3"
        };
        let mut tracks = self
            .conn
            .prepare(sql)?
            .query_map(
                params![account, after.unwrap_or(""), (limit + 1) as i64],
                |r| {
                    let json: String = r.get(2)?;
                    Ok(IndexedTrack {
                        metadata: Metadata {
                            video_id: r.get(0)?,
                            title: r.get(1)?,
                            artists: serde_json::from_str(&json)
                                .map_err(|_| rusqlite::Error::InvalidQuery)?,
                            album: r.get(3)?,
                            album_id: r.get(4)?,
                            duration_s: r.get(5)?,
                            thumbnail: r.get(6)?,
                        },
                        liked: false,
                        in_library_songs: false,
                        playlists: vec![],
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let next = (tracks.len() > limit).then(|| tracks[limit - 1].metadata.video_id.clone());
        tracks.truncate(limit);
        let mut members = self.conn.prepare("SELECT DISTINCT m.source_id,s.kind FROM library_membership m JOIN library_sources s ON s.account=m.account AND s.source_id=m.source_id WHERE m.account=?1 AND m.video_id=?2 AND s.status<>'removing' ORDER BY m.source_id")?;
        for track in &mut tracks {
            for row in members.query_map(params![account, track.metadata.video_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })? {
                let (id, kind) = row?;
                match kind.as_str() {
                    "liked" => track.liked = true,
                    "library_songs" => track.in_library_songs = true,
                    _ => track.playlists.push(id),
                }
            }
        }
        Ok(Page {
            tracks,
            coverage,
            next,
        })
    }
    pub fn library_video_ids(
        &self,
        account: &str,
    ) -> Result<std::collections::HashSet<String>, HistoryError> {
        check_account(account)?;
        Ok(self
            .conn
            .prepare("SELECT video_id FROM library_tracks WHERE account=?1 LIMIT 25000")?
            .query_map([account], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }
    pub fn library_summaries(&self) -> Result<Vec<(String, Summary)>, HistoryError> {
        if Self::version(&self.conn)? < 4 {
            return Ok(vec![]);
        }
        let keys = self
            .conn
            .prepare("SELECT account FROM library_refresh ORDER BY account")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        keys.into_iter()
            .map(|k| self.library_summary(&k).map(|s| (k, s)))
            .collect()
    }
}
fn check_source(
    tx: &Transaction<'_>,
    account: &str,
    generation: i64,
    source: &Source,
) -> Result<(), HistoryError> {
    let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM library_sources WHERE account=?1 AND source_id=?2 AND generation=?3)", params![account,source.id,generation], |r| r.get(0))?;
    if !exists || !current(tx, account, generation)? {
        return Err(HistoryError::Invalid);
    }
    Ok(())
}
fn current(tx: &Transaction<'_>, account: &str, generation: i64) -> Result<bool, HistoryError> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM library_refresh WHERE account=?1 AND generation=?2 AND in_progress=1)",
        params![account, generation],
        |r| r.get(0),
    )?)
}
#[cfg(test)]
mod tests;
