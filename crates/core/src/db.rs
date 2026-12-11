//! The local SQLite database: `%LOCALAPPDATA%\ytm-revamped\ytm.db`.
//! It holds cache-like data (queue snapshots, page cache) and the pending Last.fm
//! scrobble queue (track metadata only), never secrets or stream URLs.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};

/// Applied in order; `PRAGMA user_version` records how many ran. Append only.
pub const MIGRATIONS: &[&str] = &["CREATE TABLE queue_state (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        snapshot TEXT NOT NULL,
        saved_at INTEGER NOT NULL
    );", "CREATE TABLE page_cache (key TEXT PRIMARY KEY, body TEXT NOT NULL, fetched_at INTEGER NOT NULL, used_at INTEGER NOT NULL);
CREATE INDEX page_cache_used ON page_cache(used_at);", "CREATE TABLE page_cache_gen (key TEXT PRIMARY KEY, gen INTEGER NOT NULL)", "CREATE TABLE cache_owner (id INTEGER PRIMARY KEY CHECK (id = 1), owner TEXT NOT NULL)", "CREATE TABLE scrobble_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner TEXT NOT NULL,
    video_id TEXT NOT NULL,
    artist TEXT NOT NULL,
    track TEXT NOT NULL,
    album TEXT,
    duration_s INTEGER,
    timestamp INTEGER NOT NULL,
    UNIQUE(owner, video_id, timestamp)
);
CREATE INDEX scrobble_queue_ts ON scrobble_queue(owner, timestamp, id);"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedScrobble {
    pub id: i64,
    pub owner: String,
    pub video_id: String,
    pub artist: String,
    pub track: String,
    pub album: Option<String>,
    pub duration_s: Option<i64>,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enqueued {
    pub inserted: bool,
    pub evicted: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database schema {found} is newer than this build ({known})")]
    TooNew { found: i64, known: i64 },
    #[error("database schema {found} does not match this build ({known})")]
    SchemaMismatch { found: i64, known: i64 },
}

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// Input id is ignored. Insertion and the global 5000-row cap commit together.
    pub fn scrobble_enqueue(&self, s: &QueuedScrobble) -> Result<Enqueued, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO scrobble_queue (owner, video_id, artist, track, album, duration_s, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(owner, video_id, timestamp) DO NOTHING",
            params![s.owner, s.video_id, s.artist, s.track, s.album, s.duration_s, s.timestamp],
        )? != 0;
        let evicted = tx.execute(
            "DELETE FROM scrobble_queue WHERE id IN (
                SELECT id FROM scrobble_queue ORDER BY timestamp, id
                LIMIT MAX((SELECT COUNT(*) FROM scrobble_queue) - 5000, 0))",
            [],
        )?;
        tx.commit()?;
        Ok(Enqueued { inserted, evicted })
    }

    pub fn scrobble_batch(
        &self,
        owner: &str,
        limit: usize,
    ) -> Result<Vec<QueuedScrobble>, DbError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, owner, video_id, artist, track, album, duration_s, timestamp
            FROM scrobble_queue WHERE owner = ?1 ORDER BY timestamp, id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![owner, limit.min(5000) as i64], |r| {
            Ok(QueuedScrobble {
                id: r.get(0)?,
                owner: r.get(1)?,
                video_id: r.get(2)?,
                artist: r.get(3)?,
                track: r.get(4)?,
                album: r.get(5)?,
                duration_s: r.get(6)?,
                timestamp: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn scrobble_delete(&self, ids: &[i64]) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut stmt = tx.prepare("DELETE FROM scrobble_queue WHERE id = ?1")?;
            for id in ids {
                stmt.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn scrobble_drop_older_than(&self, cutoff: i64) -> Result<usize, DbError> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM scrobble_queue WHERE timestamp < ?1", [cutoff])?)
    }

    pub fn scrobble_count(&self, owner: &str) -> Result<u32, DbError> {
        Ok(self.conn.lock().unwrap().query_row(
            "SELECT COUNT(*) FROM scrobble_queue WHERE owner = ?1",
            [owner],
            |r| r.get(0),
        )?)
    }

    pub fn cache_get(&self, key: &str, now: i64) -> Result<Option<(String, i64)>, DbError> {
        let conn = self.conn.lock().unwrap();
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT body, fetched_at FROM page_cache WHERE key = ?1",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if row.is_some() {
            conn.execute(
                "UPDATE page_cache SET used_at = ?2 WHERE key = ?1",
                params![key, now],
            )?;
        }
        Ok(row)
    }

    pub fn cache_put(&self, key: &str, body: &str, now: i64) -> Result<(), DbError> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO page_cache (key, body, fetched_at, used_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(key) DO UPDATE SET body = excluded.body, fetched_at = excluded.fetched_at, used_at = excluded.used_at",
            params![key, body, now],
        )?;
        Ok(())
    }

    /// `(key generation, global generation)`; the global one is the `*` row bumped by `cache_clear_all`.
    pub fn cache_generation(&self, key: &str) -> Result<(i64, i64), DbError> {
        Ok(self.conn.lock().unwrap().query_row(
            "SELECT COALESCE((SELECT gen FROM page_cache_gen WHERE key = ?1), 0),
                    COALESCE((SELECT gen FROM page_cache_gen WHERE key = '*'), 0)",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    pub fn cache_put_if_generation(
        &self,
        key: &str,
        body: &str,
        now: i64,
        generation: (i64, i64),
    ) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO page_cache (key, body, fetched_at, used_at)
             SELECT ?1, ?2, ?3, ?3
             WHERE COALESCE((SELECT gen FROM page_cache_gen WHERE key = ?1), 0) = ?4
               AND COALESCE((SELECT gen FROM page_cache_gen WHERE key = '*'), 0) = ?5
             ON CONFLICT(key) DO UPDATE SET body = excluded.body, fetched_at = excluded.fetched_at, used_at = excluded.used_at",
            params![key, body, now, generation.0, generation.1],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Account switch: every cached page goes, and writes that started before this cannot land.
    pub fn cache_clear_all(&self) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO page_cache_gen (key, gen) VALUES ('*', 1)
             ON CONFLICT(key) DO UPDATE SET gen = gen + 1",
            [],
        )?;
        tx.execute("DELETE FROM page_cache", [])?;
        tx.commit()?;
        Ok(())
    }

    /// Ownership and invalidation commit together; a failed wipe leaves the old owner intact.
    pub(crate) fn cache_set_owner(&self, owner: &str, force: bool) -> Result<i64, DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved: Option<String> = tx
            .query_row("SELECT owner FROM cache_owner WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        if force || saved.as_deref() != Some(owner) {
            tx.execute("DELETE FROM page_cache", [])?;
            tx.execute("INSERT INTO page_cache_gen (key, gen) VALUES ('*', 1) ON CONFLICT(key) DO UPDATE SET gen = gen + 1", [])?;
            tx.execute("INSERT INTO cache_owner (id, owner) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET owner = excluded.owner", [owner])?;
        }
        let generation = tx.query_row(
            "SELECT COALESCE((SELECT gen FROM page_cache_gen WHERE key = '*'), 0)",
            [],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(generation)
    }

    pub(crate) fn cache_delete_at(&self, key: &str, global: i64) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i64 = tx.query_row(
            "SELECT COALESCE((SELECT gen FROM page_cache_gen WHERE key = '*'), 0)",
            [],
            |r| r.get(0),
        )?;
        if current == global {
            tx.execute("INSERT INTO page_cache_gen (key, gen) VALUES (?1, 1) ON CONFLICT(key) DO UPDATE SET gen = gen + 1", [key])?;
            tx.execute("DELETE FROM page_cache WHERE key = ?1", [key])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn cache_trim_at(&self, max_rows: usize, global: i64) -> Result<(), DbError> {
        self.conn.lock().unwrap().execute(
            "DELETE FROM page_cache WHERE COALESCE((SELECT gen FROM page_cache_gen WHERE key = '*'), 0) = ?2 AND key IN (SELECT key FROM page_cache ORDER BY used_at DESC LIMIT -1 OFFSET ?1)",
            params![max_rows as i64, global],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn execute_for_test(&self, sql: &str) {
        self.conn.lock().unwrap().execute_batch(sql).unwrap();
    }

    pub fn cache_delete(&self, key: &str) -> Result<(), DbError> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO page_cache_gen (key, gen) VALUES (?1, 1)
            ON CONFLICT(key) DO UPDATE SET gen = gen + 1",
            [key],
        )?;
        tx.execute("DELETE FROM page_cache WHERE key = ?1", [key])?;
        tx.commit()?;
        Ok(())
    }

    pub fn cache_trim(&self, max_rows: usize) -> Result<(), DbError> {
        self.conn.lock().unwrap().execute(
            "DELETE FROM page_cache WHERE key IN (SELECT key FROM page_cache ORDER BY used_at DESC LIMIT -1 OFFSET ?1)",
            [max_rows as i64],
        )?;
        Ok(())
    }

    /// Opens or creates the database. A corrupt or too-new file is moved aside
    /// (`ytm.db.corrupt-<unix>-<n>`) and replaced, preserving its sidecars.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match Self::probe(path) {
            Ok(()) => {}
            Err(DbError::TooNew { .. }) => {
                Self::move_aside(path)?;
            }
            Err(DbError::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
                if matches!(
                    error.code,
                    rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt
                ) =>
            {
                Self::move_aside(path)?;
            }
            Err(error) => return Err(error),
        }
        Self::open_and_migrate(path)
    }

    fn probe(path: &Path) -> Result<(), DbError> {
        if path.try_exists()? {
            // A read-write connection would checkpoint and remove sidecars on close.
            let conn = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            conn.busy_timeout(std::time::Duration::from_secs(2))?;
            Self::checked_version(&conn)?;
        }
        Ok(())
    }

    pub(crate) fn move_aside(path: &Path) -> Result<(), DbError> {
        let append = |path: &Path, suffix: &str| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            std::path::PathBuf::from(name)
        };
        let sources = [
            path.to_path_buf(),
            append(path, "-wal"),
            append(path, "-shm"),
        ];
        let unix = crate::now_unix();
        'candidate: for n in 0_u64.. {
            let suffix = format!(".corrupt-{unix}-{n}");
            let aside = append(path, &suffix);
            let targets = [
                aside.clone(),
                append(&aside, "-wal"),
                append(&aside, "-shm"),
            ];
            for target in &targets {
                if target.try_exists()? {
                    continue 'candidate;
                }
            }
            for (source, target) in sources.iter().zip(targets) {
                if source.try_exists()? {
                    std::fs::rename(source, target)?;
                }
            }
            return Ok(());
        }
        unreachable!("exhausted database backup suffixes")
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        Self::migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Opens a separate connection without creating, migrating or replacing the database.
    pub fn open_existing(path: &Path) -> Result<Self, DbError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        let found: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let known = MIGRATIONS.len() as i64;
        if found != known {
            return Err(DbError::SchemaMismatch { found, known });
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn open_and_migrate(path: &Path) -> Result<Self, DbError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn checked_version(conn: &Connection) -> Result<i64, DbError> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let known = MIGRATIONS.len() as i64;
        if version > known {
            return Err(DbError::TooNew {
                found: version,
                known,
            });
        }
        Ok(version)
    }

    fn migrate(conn: &Connection) -> Result<(), DbError> {
        let version = Self::checked_version(conn)?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64, DbError> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    pub fn save_queue(&self, snapshot_json: &str, saved_at: i64) -> Result<(), DbError> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO queue_state (id, snapshot, saved_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET snapshot = excluded.snapshot, saved_at = excluded.saved_at",
            params![snapshot_json, saved_at],
        )?;
        Ok(())
    }

    pub fn load_queue(&self) -> Result<Option<String>, DbError> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT snapshot FROM queue_state WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn clear_queue(&self) -> Result<(), DbError> {
        self.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM queue_state", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrobble(owner: &str, video: &str, timestamp: i64) -> QueuedScrobble {
        QueuedScrobble {
            id: -1,
            owner: owner.into(),
            video_id: video.into(),
            artist: "Fake artist".into(),
            track: "Fake track".into(),
            album: Some("Fake album".into()),
            duration_s: Some(120),
            timestamp,
        }
    }

    #[test]
    fn scrobble_migration_from_v4_and_reopen_preserve_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake.db");
        {
            let conn = Connection::open(&path).unwrap();
            for migration in &MIGRATIONS[..4] {
                conn.execute_batch(migration).unwrap();
            }
            conn.execute_batch("PRAGMA user_version = 4; INSERT INTO queue_state VALUES (1, '{}', 1); INSERT INTO page_cache VALUES ('home', '{}', 2, 3);").unwrap();
        }
        let rows = {
            let db = Db::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), 5);
            assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
            assert_eq!(db.cache_get("home", 4).unwrap(), Some(("{}".into(), 2)));
            assert_eq!(
                db.scrobble_enqueue(&scrobble("fake-a", "fake-video", 2))
                    .unwrap(),
                Enqueued {
                    inserted: true,
                    evicted: 0
                }
            );
            db.scrobble_batch("fake-a", 50).unwrap()
        };
        let db = Db::open(&path).unwrap();
        assert_eq!(db.scrobble_batch("fake-a", 50).unwrap(), rows);
    }

    #[test]
    fn open_existing_requires_exact_schema_and_never_replaces_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake.db");
        assert!(Db::open_existing(&path).is_err());
        assert!(!path.exists());
        std::fs::write(&path, b"fake-corrupt-database").unwrap();
        assert!(Db::open_existing(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"fake-corrupt-database");
        std::fs::remove_file(&path).unwrap();
        for version in [0, 4, MIGRATIONS.len() as i64 + 1] {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();
            drop(conn);
            let before = std::fs::read(&path).unwrap();
            assert!(
                matches!(Db::open_existing(&path), Err(DbError::SchemaMismatch { found, .. }) if found == version)
            );
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn open_existing_is_a_separate_wal_connection_with_bounded_busy_wait() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake.db");
        let main = Db::open(&path).unwrap();
        main.save_queue("{}", 1).unwrap();
        let integration = Db::open_existing(&path).unwrap();
        let guard = integration.conn.lock().unwrap();
        assert_eq!(
            guard
                .pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
                .unwrap(),
            2000
        );
        assert_eq!(
            guard
                .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
                .unwrap(),
            "wal"
        );
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        drop(guard);
        std::thread::scope(|scope| {
            let enqueue =
                scope.spawn(|| integration.scrobble_enqueue(&scrobble("fake-a", "fake-video", 1)));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while integration.conn.try_lock().is_ok() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "enqueue did not acquire integration mutex"
                );
                std::thread::yield_now();
            }
            let start = std::time::Instant::now();
            assert_eq!(main.load_queue().unwrap().as_deref(), Some("{}"));
            assert!(start.elapsed() < std::time::Duration::from_millis(250));
            writer.execute_batch("ROLLBACK").unwrap();
            assert!(enqueue.join().unwrap().unwrap().inserted);
        });
    }

    #[test]
    fn scrobbles_are_deduplicated_ordered_and_owner_separated() {
        let db = std::sync::Arc::new(Db::open_in_memory().unwrap());
        let cache = crate::page_cache::PageCache::new(db.clone(), "fake-youtube");
        for s in [
            scrobble("fake-a", "fake-late", 3),
            scrobble("fake-a", "fake-first", 1),
            scrobble("fake-a", "fake-second", 1),
            scrobble("fake-b", "fake-first", 1),
        ] {
            assert!(db.scrobble_enqueue(&s).unwrap().inserted);
        }
        assert_eq!(
            db.scrobble_enqueue(&scrobble("fake-a", "fake-first", 1))
                .unwrap(),
            Enqueued {
                inserted: false,
                evicted: 0
            }
        );
        assert!(db.scrobble_batch("fake-a", 0).unwrap().is_empty());
        let rows = db.scrobble_batch("fake-a", usize::MAX).unwrap();
        assert_eq!(
            rows.iter().map(|s| s.video_id.as_str()).collect::<Vec<_>>(),
            ["fake-first", "fake-second", "fake-late"]
        );
        assert!(rows.iter().all(|s| s.id > 0 && s.owner == "fake-a"));
        assert_eq!(db.scrobble_batch("fake-a", 1).unwrap(), rows[..1]);
        assert_eq!(db.scrobble_count("fake-b").unwrap(), 1);
        assert_eq!(db.scrobble_count("missing").unwrap(), 0);
        db.cache_clear_all().unwrap();
        assert!(cache.set_owner("none"));
        assert_eq!(db.scrobble_batch("fake-a", 50).unwrap(), rows);
        assert_eq!(db.scrobble_count("fake-b").unwrap(), 1);
        db.scrobble_delete(&[]).unwrap();
        db.scrobble_delete(&[rows[1].id, rows[1].id, -999]).unwrap();
        assert_eq!(db.scrobble_count("fake-a").unwrap(), 2);
        assert_eq!(db.scrobble_drop_older_than(1).unwrap(), 0);
        assert_eq!(db.scrobble_drop_older_than(2).unwrap(), 2);
        assert_eq!(db.scrobble_count("fake-b").unwrap(), 0);
        assert_eq!(db.scrobble_batch("fake-a", 50).unwrap(), rows[2..]);
    }

    #[test]
    fn scrobble_cap_is_global_evicts_oldest_and_reports_counts() {
        let db = Db::open_in_memory().unwrap();
        for i in 0..5000 {
            let owner = if i % 2 == 0 { "fake-a" } else { "fake-b" };
            assert_eq!(
                db.scrobble_enqueue(&scrobble(owner, "fake-video", i))
                    .unwrap(),
                Enqueued {
                    inserted: true,
                    evicted: 0
                }
            );
        }
        assert_eq!(
            db.scrobble_enqueue(&scrobble("fake-b", "fake-video", 4999))
                .unwrap(),
            Enqueued {
                inserted: false,
                evicted: 0
            }
        );
        assert_eq!(
            db.scrobble_enqueue(&scrobble("fake-b", "fake-video", 5000))
                .unwrap(),
            Enqueued {
                inserted: true,
                evicted: 1
            }
        );
        assert_eq!(db.scrobble_batch("fake-a", 1).unwrap()[0].timestamp, 2);
        assert_eq!(
            db.scrobble_count("fake-a").unwrap() + db.scrobble_count("fake-b").unwrap(),
            5000
        );
        assert_eq!(
            db.scrobble_enqueue(&scrobble("fake-a", "fake-too-old", -1))
                .unwrap(),
            Enqueued {
                inserted: true,
                evicted: 1
            }
        );
        assert_eq!(db.scrobble_batch("fake-a", 1).unwrap()[0].timestamp, 2);
    }

    #[test]
    fn failed_scrobble_eviction_and_delete_roll_back() {
        let db = Db::open_in_memory().unwrap();
        db.execute_for_test("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<5000) INSERT INTO scrobble_queue(owner, video_id, artist, track, timestamp) SELECT 'fake-a', 'fake-video', 'Fake artist', 'Fake track', x FROM n;
            CREATE TRIGGER fail_scrobble_delete BEFORE DELETE ON scrobble_queue WHEN OLD.timestamp = 2 BEGIN SELECT RAISE(ABORT, 'fake failure'); END;");
        let rows = db.scrobble_batch("fake-a", 2).unwrap();
        assert!(db.scrobble_delete(&[rows[0].id, rows[1].id]).is_err());
        assert_eq!(db.scrobble_batch("fake-a", 2).unwrap(), rows);
        db.scrobble_enqueue(&scrobble("fake-a", "fake-video", 5001))
            .unwrap();
        assert!(
            db.scrobble_enqueue(&scrobble("fake-a", "fake-video", 5002))
                .is_err()
        );
        assert_eq!(db.scrobble_count("fake-a").unwrap(), 5000);
        assert!(
            !db.scrobble_batch("fake-a", 5000)
                .unwrap()
                .iter()
                .any(|s| s.timestamp == 5002)
        );
    }
    #[test]
    fn page_cache_put_get_trim() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        db.cache_put("a", "{\"v\":1}", 10).unwrap();
        db.cache_put("b", "{\"v\":2}", 11).unwrap();
        assert_eq!(
            db.cache_get("a", 20).unwrap(),
            Some(("{\"v\":1}".into(), 10))
        );
        db.cache_trim(1).unwrap(); // "a" was used at 20, "b" at 11 -> b goes
        assert!(db.cache_get("b", 21).unwrap().is_none());
        assert!(db.cache_get("a", 22).unwrap().is_some());
        db.cache_delete("a").unwrap();
        assert!(db.cache_get("a", 23).unwrap().is_none());
    }

    #[test]
    fn cache_generation_survives_missing_rows_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        let generations = {
            let db = Db::open(&path).unwrap();
            let first = db.cache_generation("home").unwrap();
            assert_eq!(first, (0, 0));
            db.cache_delete("home").unwrap();
            let second = db.cache_generation("home").unwrap();
            db.cache_delete("home").unwrap();
            [first, second]
        };
        let db = Db::open(&path).unwrap();
        let current = db.cache_generation("home").unwrap();
        assert_eq!(current, (2, 0));
        for generation in generations {
            db.cache_put_if_generation("home", "stale", 1, generation)
                .unwrap();
            assert!(db.cache_get("home", 2).unwrap().is_none());
        }
        db.cache_put_if_generation("home", "fresh", 3, current)
            .unwrap();
        db.cache_put_if_generation("home", "stale", 4, generations[0])
            .unwrap();
        assert_eq!(db.cache_get("home", 5).unwrap(), Some(("fresh".into(), 3)));
        let other = db.cache_generation("other").unwrap();
        db.cache_put_if_generation("other", "unrelated", 6, other)
            .unwrap();
        assert!(db.cache_get("other", 7).unwrap().is_some());
    }

    #[test]
    fn failed_cache_invalidation_rolls_back_generation() {
        let db = Db::open_in_memory().unwrap();
        db.cache_put("home", "keep", 1).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_delete BEFORE DELETE ON page_cache
            BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
            )
            .unwrap();
        assert!(db.cache_delete("home").is_err());
        assert_eq!(db.cache_generation("home").unwrap(), (0, 0));
        assert_eq!(db.cache_get("home", 2).unwrap(), Some(("keep".into(), 1)));
    }

    #[test]
    fn migration_from_version_2_keeps_queue_and_pages() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.db");
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..2] {
                conn.execute_batch(sql).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO queue_state VALUES (1, '{}', 1);
                INSERT INTO page_cache VALUES ('home', '{}', 2, 3);
                PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
        assert_eq!(db.cache_get("home", 4).unwrap(), Some(("{}".into(), 2)));
        let count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM page_cache_gen", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn migration_from_version_1_keeps_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO queue_state (id, snapshot, saved_at) VALUES (1, '{}', 1)",
                [],
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
    }

    #[test]
    fn db_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Db>();
    }

    #[test]
    fn unopenable_directory_is_not_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(Db::open(&path), Err(DbError::Sqlite(_))));
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn migration_failure_preserves_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE queue_state (marker TEXT); INSERT INTO queue_state VALUES ('keep');",
            )
            .unwrap();
        }
        assert!(matches!(Db::open(&path), Err(DbError::Sqlite(_))));
        let conn = Connection::open(&path).unwrap();
        let marker: String = conn
            .query_row("SELECT marker FROM queue_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(marker, "keep");
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(!std::fs::read_dir(dir.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".corrupt-")
        }));
    }

    #[test]
    fn move_aside_preserves_sidecars_with_one_unique_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        for round in 0..2 {
            for name in ["ytm.db", "ytm.db-wal", "ytm.db-shm"] {
                std::fs::write(dir.path().join(name), format!("fake {name} {round}")).unwrap();
            }
            Db::move_aside(&path).unwrap();
        }
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries.len(), 6);
        for name in entries.iter().filter(|name| {
            name.starts_with("ytm.db.corrupt-")
                && !name.ends_with("-wal")
                && !name.ends_with("-shm")
        }) {
            let main = std::fs::read_to_string(dir.path().join(name)).unwrap();
            let round = main.split_whitespace().last().unwrap();
            for side in ["ytm.db-wal", "ytm.db-shm"] {
                assert_eq!(
                    std::fs::read_to_string(
                        dir.path()
                            .join(format!("{name}{}", side.strip_prefix("ytm.db").unwrap()))
                    )
                    .unwrap(),
                    format!("fake {side} {round}")
                );
            }
        }
    }

    #[test]
    fn fresh_database_runs_all_migrations() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn queue_round_trip_and_overwrite() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.load_queue().unwrap(), None);
        db.save_queue(r#"{"v":1}"#, 10).unwrap();
        db.save_queue(r#"{"v":2}"#, 20).unwrap();
        assert_eq!(db.load_queue().unwrap().as_deref(), Some(r#"{"v":2}"#));
        let saved_at: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT saved_at FROM queue_state WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(saved_at, 20);
        db.clear_queue().unwrap();
        assert_eq!(db.load_queue().unwrap(), None);
    }

    #[test]
    fn reopening_keeps_data_and_does_not_rerun_migrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("ytm.db");
        Db::open(&path).unwrap().save_queue("{}", 1).unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn corrupt_file_is_moved_aside_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        std::fs::write(&path, b"this is not a sqlite database, just junk bytes....").unwrap();
        let db = Db::open(&path).unwrap();
        assert_eq!(db.load_queue().unwrap(), None);
        let aside: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("ytm.db.corrupt-"))
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
    }

    #[test]
    fn newer_wal_schema_preserves_sidecars_on_open() {
        const CHILD_PATH: &str = "YTM_TEST_NEWER_WAL_PATH";
        if let Some(path) = std::env::var_os(CHILD_PATH) {
            let conn = Connection::open(path).unwrap();
            conn.pragma_update(None, "journal_mode", "WAL").unwrap();
            conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
            conn.execute_batch("CREATE TABLE marker (value TEXT); INSERT INTO marker VALUES ('synthetic preserved row'); PRAGMA user_version = 999;").unwrap();
            // Exit without closing SQLite, as after an interrupted application.
            std::process::exit(0);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "db::tests::newer_wal_schema_preserves_sidecars_on_open",
            ])
            .env(CHILD_PATH, &path)
            .status()
            .unwrap();
        assert!(status.success());
        let original = std::fs::read(&path).unwrap();
        let wal = std::fs::read(dir.path().join("ytm.db-wal")).unwrap();
        assert!(!wal.is_empty());
        assert!(dir.path().join("ytm.db-shm").is_file());
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(db.load_queue().unwrap(), None);
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let name = p.file_name().unwrap().to_string_lossy();
                name.starts_with("ytm.db.corrupt-")
                    && !name.ends_with("-wal")
                    && !name.ends_with("-shm")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        let backup = &backups[0];
        let name = backup.file_name().unwrap().to_string_lossy();
        assert!(
            std::fs::read(backup).unwrap() == original,
            "main database changed before backup"
        );
        assert!(
            std::fs::read(dir.path().join(format!("{name}-wal"))).unwrap() == wal,
            "WAL changed before backup"
        );
        assert!(dir.path().join(format!("{name}-shm")).is_file());
        let conn = Connection::open_with_flags(
            backup,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            999
        );
        assert_eq!(
            conn.query_row("SELECT value FROM marker", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "synthetic preserved row"
        );
    }

    #[test]
    fn newer_schema_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ytm.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 999).unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn clear_all_blocks_every_in_flight_write() {
        let db = Db::open_in_memory().unwrap();
        db.cache_put("home", "{}", 1).unwrap();
        let before = db.cache_generation("home").unwrap();
        db.cache_clear_all().unwrap();
        assert!(db.cache_get("home", 2).unwrap().is_none());
        db.cache_put_if_generation("home", "{\"stale\":1}", 3, before)
            .unwrap();
        assert!(
            db.cache_get("home", 4).unwrap().is_none(),
            "a write from before clear_all must not land"
        );
        let after = db.cache_generation("home").unwrap();
        db.cache_put_if_generation("home", "{\"fresh\":1}", 5, after)
            .unwrap();
        assert!(db.cache_get("home", 6).unwrap().is_some());
        assert_ne!(before, after);
    }
}
