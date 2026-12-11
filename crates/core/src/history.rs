//! Durable, account-scoped local listening facts. Never part of the page cache.
use crate::db::{Db, DbError};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub mod discovery;
pub mod library;
pub mod organisation;
pub mod smart;
pub mod snapshots;
pub mod stats;
mod stats_store;

/// Append only; independent of ytm.db's schema.
pub const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE plays (
 id INTEGER PRIMARY KEY, account TEXT NOT NULL, video_id TEXT NOT NULL,
 title TEXT NOT NULL, artist TEXT, artist_id TEXT, album TEXT, duration_s REAL,
 source TEXT NOT NULL, started_at INTEGER NOT NULL, ended_at INTEGER,
 played_s REAL NOT NULL, max_position_s REAL NOT NULL, outcome TEXT NOT NULL
);
CREATE INDEX plays_account_started ON plays(account, started_at);
CREATE INDEX plays_account_video ON plays(account, video_id);
CREATE TABLE session_accounts (session_id INTEGER PRIMARY KEY, account TEXT NOT NULL);
",
    "CREATE INDEX plays_in_progress ON plays(outcome) WHERE outcome = 'in_progress';",
    "ALTER TABLE session_accounts ADD COLUMN identity_version INTEGER NOT NULL DEFAULT 1;",
    library::MIGRATION,
    library::STAGING_MIGRATION,
    library::CLEANUP_MIGRATION,
    smart::MIGRATION,
    organisation::MIGRATION,
    snapshots::MIGRATION,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    InProgress,
    Completed,
    Skipped,
    Stopped,
    Error,
    Interrupted,
}
impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Skipped => "skipped",
            Self::Stopped => "stopped",
            Self::Error => "error",
            Self::Interrupted => "interrupted",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Queue,
    Radio,
}
impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Radio => "radio",
        }
    }
}

/// Export shape intentionally has no account, session, thumbnail or stream data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Play {
    pub video_id: String,
    pub title: String,
    pub artist: Option<String>,
    pub artist_id: Option<String>,
    pub album: Option<String>,
    pub duration_s: Option<f64>,
    pub source: Source,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub played_s: f64,
    pub max_position_s: f64,
    pub outcome: Outcome,
}
impl Play {
    pub fn start(track: &crate::models::Track, suggested: bool, started_at: i64) -> Self {
        Self {
            video_id: track.video_id.clone(),
            title: track.title.clone(),
            artist: (!track.artists.is_empty()).then(|| track.artist_line()),
            artist_id: track.artists.first().and_then(|a| a.id.clone()),
            album: track.album.as_ref().map(|a| a.name.clone()),
            duration_s: track.duration_s.map(f64::from),
            source: if suggested {
                Source::Radio
            } else {
                Source::Queue
            },
            started_at,
            ended_at: None,
            played_s: 0.,
            max_position_s: 0.,
            outcome: Outcome::InProgress,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("invalid listening history value")]
    Invalid,
}
impl From<rusqlite::Error> for HistoryError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(DbError::Sqlite(e))
    }
}
impl From<std::io::Error> for HistoryError {
    fn from(e: std::io::Error) -> Self {
        Self::Db(DbError::Io(e))
    }
}
fn nonnegative(v: f64) -> Result<f64, HistoryError> {
    if !v.is_finite() {
        return Err(HistoryError::Invalid);
    }
    Ok(v.max(0.))
}
fn text(s: &str) -> String {
    s.chars().take(512).collect()
}
pub fn pending(session: u64) -> String {
    format!("pending:{session}")
}

pub struct HistoryDb {
    conn: Connection,
}
#[derive(Debug, Default, PartialEq)]
pub struct Summary {
    pub plays: i64,
    pub played_s: f64,
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub outcomes: BTreeMap<String, i64>,
    pub sources: BTreeMap<String, i64>,
}
impl HistoryDb {
    pub fn change_count(&self) -> u64 {
        self.conn.total_changes()
    }
    pub fn open(path: &Path) -> Result<Self, HistoryError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            reclaim_probes(parent)?;
        }
        match Self::open_inner(path) {
            Err(HistoryError::Db(DbError::Sqlite(rusqlite::Error::SqliteFailure(e, _))))
                if matches!(
                    e.code,
                    rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt
                ) =>
            {
                Db::move_aside(path)?;
                tracing::warn!("corrupt listening history preserved; starting a fresh database");
                Self::open_inner(path)
            }
            result => result,
        }
    }
    fn open_inner(path: &Path) -> Result<Self, HistoryError> {
        if path.try_exists()? {
            // A read-only connection sees WAL schema updates without checkpointing on close.
            let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            Self::version(&conn)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(250))?;
        let version = Self::version(&conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        conn.execute(
            "UPDATE plays SET outcome = 'interrupted' WHERE outcome = 'in_progress'",
            [],
        )?;
        conn.execute_batch(
            "DELETE FROM library_staging; DELETE FROM library_track_data WHERE NOT EXISTS(SELECT 1 FROM library_track_heads h WHERE h.data_id=library_track_data.id); UPDATE library_refresh SET in_progress=0;",
        )?;
        conn.execute("INSERT INTO playlist_snapshot_gc(account,after_id) SELECT DISTINCT account,'' FROM playlist_snapshots WHERE state='staging' ON CONFLICT(account) DO UPDATE SET after_id=''", [])?;
        conn.execute(
            "UPDATE playlist_snapshots SET state='deleting' WHERE state='staging'",
            [],
        )?;
        Ok(Self { conn })
    }
    pub fn open_read_only(path: &Path) -> Result<Self, HistoryError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let found = Self::version(&conn)?;
        // Version 2 only adds an index; version 1 has the same read schema.
        if found < 1 {
            return Err(DbError::SchemaMismatch {
                found,
                known: MIGRATIONS.len() as i64,
            }
            .into());
        }
        Ok(Self { conn })
    }
    fn version(conn: &Connection) -> Result<i64, HistoryError> {
        let found = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let known = MIGRATIONS.len() as i64;
        if found > known {
            return Err(DbError::TooNew { found, known }.into());
        }
        Ok(found)
    }
    pub fn account(&self, session: Option<u64>) -> Result<String, HistoryError> {
        let Some(id) = session else {
            return Ok("signed-out".into());
        };
        // Legacy channel mappings cannot identify a DATASYNC account; leave their plays untouched.
        if Self::version(&self.conn)? < 3 {
            return Ok(pending(id));
        }
        Ok(self
            .conn
            .query_row(
                "SELECT account FROM session_accounts WHERE session_id = ?1 AND identity_version = 2",
                [id as i64],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| pending(id)))
    }
    pub fn has_session_account(&self, session: u64) -> Result<bool, HistoryError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_accounts WHERE session_id = ?1)",
            [session as i64],
            |r| r.get(0),
        )?)
    }
    /// Mapping and adoption are indivisible; a late result only affects its own session.
    pub fn resolve(&mut self, session: u64, account: &str) -> Result<(), HistoryError> {
        if account.len() != 64
            || !account
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.transaction()?;
        let saved: Option<String> = tx
            .query_row(
                "SELECT account FROM session_accounts WHERE session_id = ?1 AND identity_version = 2",
                [session as i64],
                |r| r.get(0),
            )
            .optional()?;
        if saved.as_deref().is_some_and(|s| s != account) {
            return Err(HistoryError::Invalid);
        }
        tx.execute(
            "INSERT INTO session_accounts (session_id, account, identity_version) VALUES (?1, ?2, 2)
             ON CONFLICT(session_id) DO UPDATE SET account = excluded.account, identity_version = 2",
            params![session as i64, account],
        )?;
        tx.execute(
            "UPDATE plays SET account = ?1 WHERE account = ?2",
            params![account, pending(session)],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn insert(&self, session: Option<u64>, play: &Play) -> Result<i64, HistoryError> {
        let played = nonnegative(play.played_s)?.min(86400.);
        let position = nonnegative(play.max_position_s)?;
        let duration = play.duration_s.map(nonnegative).transpose()?;
        self.conn.execute("INSERT INTO plays (account, video_id, title, artist, artist_id, album, duration_s, source, started_at, ended_at, played_s, max_position_s, outcome) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![self.account(session)?, text(&play.video_id), text(&play.title), play.artist.as_deref().map(text), play.artist_id.as_deref().map(text), play.album.as_deref().map(text), duration, play.source.as_str(), play.started_at, play.ended_at, played, position, play.outcome.as_str()])?;
        Ok(self.conn.last_insert_rowid())
    }
    pub fn update(
        &self,
        id: i64,
        played: f64,
        position: f64,
        end: Option<(i64, Outcome)>,
    ) -> Result<(), HistoryError> {
        self.conn.execute("UPDATE plays SET played_s = ?2, max_position_s = ?3, ended_at = ?4, outcome = ?5 WHERE id = ?1 AND outcome = 'in_progress'", params![id, nonnegative(played)?.min(86400.), nonnegative(position)?, end.map(|e| e.0), end.map_or(Outcome::InProgress, |e| e.1).as_str()])?;
        Ok(())
    }
    pub fn delete(&mut self, session: Option<u64>) -> Result<usize, HistoryError> {
        let account = self.account(session)?;
        let pending = session.map(pending).unwrap_or_else(|| account.clone());
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "DELETE FROM plays WHERE account = ?1 OR account = ?2",
            params![account, pending],
        )?;
        library::delete(&tx, &account)?;
        library::delete(&tx, &pending)?;
        snapshots::delete(&tx, &account)?;
        tx.commit()?;
        Ok(n)
    }
    pub fn count_since(&self, session: Option<u64>) -> Result<(i64, Option<i64>), HistoryError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), MIN(started_at) FROM plays WHERE account = ?1",
            [self.account(session)?],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
    /// Bounded index reads let the writer service controls between counting batches.
    pub fn count_since_batch(
        &self,
        session: Option<u64>,
        after: Option<(i64, i64)>,
    ) -> Result<Vec<(i64, i64)>, HistoryError> {
        let account = self.account(session)?;
        let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?));
        let mut statement = if after.is_some() {
            // Separate seeks avoid rescanning equal timestamps before the cursor.
            self.conn.prepare_cached(
                "SELECT started_at, id FROM plays WHERE account = ?1 AND started_at = ?2 AND id > ?3
                 UNION ALL
                 SELECT started_at, id FROM plays WHERE account = ?1 AND started_at > ?2
                 ORDER BY started_at, id LIMIT 512",
            )?
        } else {
            self.conn.prepare_cached(
                "SELECT started_at, id FROM plays WHERE account = ?1 ORDER BY started_at, id LIMIT 512",
            )?
        };
        #[cfg(test)]
        statement.reset_status(rusqlite::StatementStatus::VmStep);
        let rows = if let Some((started, id)) = after {
            statement
                .query_map(params![account, started, id], read)?
                .collect::<Result<_, _>>()?
        } else {
            statement
                .query_map([account], read)?
                .collect::<Result<_, _>>()?
        };
        #[cfg(test)]
        assert!(statement.get_status(rusqlite::StatementStatus::VmStep) < 20_000);
        Ok(rows)
    }
    pub fn summary(&self, session: Option<u64>) -> Result<Summary, HistoryError> {
        self.summary_for(&self.account(session)?)
    }
    fn summary_for(&self, account: &str) -> Result<Summary, HistoryError> {
        let mut s = self.conn.query_row("SELECT COUNT(*), COALESCE(SUM(played_s), 0), MIN(started_at), MAX(started_at) FROM plays WHERE account = ?1", [account], |r| Ok(Summary { plays: r.get(0)?, played_s: r.get(1)?, first: r.get(2)?, last: r.get(3)?, ..Default::default() }))?;
        for (sql, out) in [
            (
                "SELECT outcome, COUNT(*) FROM plays WHERE account = ?1 GROUP BY outcome",
                &mut s.outcomes,
            ),
            (
                "SELECT source, COUNT(*) FROM plays WHERE account = ?1 GROUP BY source",
                &mut s.sources,
            ),
        ] {
            let mut stmt = self.conn.prepare(sql)?;
            *out = stmt
                .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
        }
        Ok(s)
    }
    pub fn summaries(&self) -> Result<Vec<(String, Summary)>, HistoryError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT account FROM plays ORDER BY account")?;
        let keys = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        keys.into_iter()
            .map(|k| self.summary_for(&k).map(|s| (k, s)))
            .collect()
    }
    pub fn export(
        &self,
        session: Option<u64>,
        now: i64,
    ) -> Result<serde_json::Value, HistoryError> {
        let mut stmt = self.conn.prepare("SELECT video_id, title, artist, artist_id, album, duration_s, source, started_at, ended_at, played_s, max_position_s, outcome FROM plays WHERE account = ?1 ORDER BY started_at, id")?;
        let plays = stmt.query_map([self.account(session)?], |r| Ok(serde_json::json!({
            "video_id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?,
            "artist": r.get::<_, Option<String>>(2)?, "artist_id": r.get::<_, Option<String>>(3)?, "album": r.get::<_, Option<String>>(4)?,
            "duration_s": r.get::<_, Option<f64>>(5)?, "source": r.get::<_, String>(6)?, "started_at": r.get::<_, i64>(7)?, "ended_at": r.get::<_, Option<i64>>(8)?,
            "played_s": r.get::<_, f64>(9)?, "max_position_s": r.get::<_, f64>(10)?, "outcome": r.get::<_, String>(11)?
        })))?.collect::<Result<Vec<_>, _>>()?;
        Ok(
            serde_json::json!({"format":"ytm-revamped-history", "version":1, "exported_at":now, "plays":plays}),
        )
    }
}

// 195a469 used tempfile's default .tmp + six alphanumerics in the DB directory.
fn reclaim_probes(parent: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|s| s.strip_prefix(".tmp")) else {
            continue;
        };
        if suffix.len() != 6
            || !suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            || !entry.file_type()?.is_dir()
        {
            continue;
        }
        let files = std::fs::read_dir(entry.path())?.collect::<Result<Vec<_>, _>>()?;
        if !files.iter().any(|f| f.file_name() == "history.db")
            || !files.iter().all(|f| {
                matches!(
                    f.file_name().to_str(),
                    Some("history.db" | "history.db-wal" | "history.db-shm")
                ) && f.file_type().is_ok_and(|t| t.is_file())
            })
        {
            continue;
        }
        // Never recurse: unexpected additions or linked files/directories are not ours.
        for file in files {
            std::fs::remove_file(file.path())?;
        }
        std::fs::remove_dir(entry.path())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
