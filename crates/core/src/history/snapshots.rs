//! Account-local playlist versions. Staging and tombstones keep writer turns bounded.
//! Automatic capture requires listening history; remote restoration is deliberately absent.
use super::{HistoryDb, HistoryError, library, text};
use crate::models::Track;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

pub const MAX_ITEMS: usize = 300_000;
pub const MAX_VERSIONS: usize = 30;
/// Rich metadata needs smaller turns to leave room in the queued-play latency budget.
pub const CAPTURE_ROWS: usize = 64;
pub const MIGRATION: &str = "
CREATE TABLE playlist_snapshots(
 id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, playlist_id TEXT NOT NULL,
 title TEXT NOT NULL, taken_at INTEGER NOT NULL, source TEXT NOT NULL,
 track_count INTEGER NOT NULL, content_hash TEXT NOT NULL, state TEXT NOT NULL
);
CREATE INDEX snapshot_playlist ON playlist_snapshots(account,playlist_id,state,id);
CREATE INDEX snapshot_account ON playlist_snapshots(account,state,id);
CREATE TABLE playlist_snapshot_items(
 snapshot_id INTEGER NOT NULL, position INTEGER NOT NULL, video_id TEXT NOT NULL,
 PRIMARY KEY(snapshot_id,position)
);
CREATE INDEX snapshot_item_video ON playlist_snapshot_items(video_id,snapshot_id);
CREATE TABLE playlist_snapshot_metadata(
 account TEXT NOT NULL, video_id TEXT NOT NULL, title TEXT NOT NULL, artists TEXT NOT NULL,
 album TEXT, duration_s INTEGER, thumbnail TEXT, PRIMARY KEY(account,video_id)
);
CREATE TABLE playlist_snapshot_gc(account TEXT PRIMARY KEY, after_id TEXT);";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Auto,
    Manual,
}
impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Manual => "Manual",
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: i64,
    pub playlist_id: String,
    pub title: String,
    pub taken_at: i64,
    pub source: Source,
    pub tracks: Vec<Track>,
}
impl Snapshot {
    pub fn ids(&self) -> Vec<String> {
        self.tracks.iter().map(|t| t.video_id.clone()).collect()
    }
}
#[derive(Clone, Debug)]
pub struct Prepared {
    pub playlist_id: String,
    pub title: String,
    pub source: Source,
    pub taken_at: i64,
    hash: String,
    rows: Vec<(Track, String)>,
}
impl Prepared {
    pub fn new(
        playlist: &str,
        title: &str,
        source: Source,
        at: i64,
        tracks: &[Track],
    ) -> Result<Self, HistoryError> {
        let playlist_id = library::playlist_id(playlist).ok_or(HistoryError::Invalid)?;
        if tracks.len() > 5000 {
            return Err(HistoryError::Invalid);
        }
        let mut hash = Sha256::new();
        let mut rows = vec![];
        for track in tracks {
            let track = library::Metadata::from_track(track)
                .ok_or(HistoryError::Invalid)?
                .track();
            hash.update(track.video_id.as_bytes());
            // Video IDs have validated fixed width, so ordering and duplicates are unambiguous.
            let artists =
                serde_json::to_string(&track.artists).map_err(|_| HistoryError::Invalid)?;
            rows.push((track, artists));
        }
        Ok(Self {
            playlist_id,
            title: text(title),
            source,
            taken_at: at,
            hash: format!("{:x}", hash.finalize()),
            rows,
        })
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin {
    Unchanged,
    Staging(i64),
    Capacity,
}
fn check(account: &str) -> Result<(), HistoryError> {
    if library::valid_account(account) {
        Ok(())
    } else {
        Err(HistoryError::Invalid)
    }
}

fn metadata(
    tx: &rusqlite::Transaction<'_>,
    account: &str,
    t: &Track,
    artists: &str,
) -> Result<(), HistoryError> {
    tx.prepare_cached("INSERT INTO playlist_snapshot_metadata(account,video_id,title,artists,album,duration_s,thumbnail) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(account,video_id) DO UPDATE SET title=excluded.title,artists=excluded.artists,album=excluded.album,duration_s=excluded.duration_s,thumbnail=excluded.thumbnail")?.execute(
                params![account,t.video_id,t.title,artists,t.album.as_ref().map(|a| &a.name),t.duration_s,t.thumbnail])?;
    Ok(())
}
impl HistoryDb {
    /// Called under the application's capture lock, before starting a new capture.
    /// A dropped async capture may have left an unpublished stage in this process.
    pub fn snapshot_discard_staging(&mut self, account: &str) -> Result<usize, HistoryError> {
        check(account)?;
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE playlist_snapshots SET state='deleting' WHERE id IN
             (SELECT id FROM playlist_snapshots WHERE account=?1 AND state='staging' LIMIT 250)",
            [account],
        )?;
        if changed > 0 {
            tx.execute("INSERT INTO playlist_snapshot_gc(account,after_id) VALUES(?1,'') ON CONFLICT(account) DO UPDATE SET after_id=''", [account])?;
        }
        tx.commit()?;
        Ok(changed)
    }
    /// All snapshot reads run in one SQLite read transaction on the shared reader.
    pub fn snapshots(&self, account: &str, playlist: &str) -> Result<Vec<Snapshot>, HistoryError> {
        check(account)?;
        let playlist = library::playlist_id(playlist).ok_or(HistoryError::Invalid)?;
        let tx = self.conn.unchecked_transaction()?;
        let mut q = tx.prepare("SELECT id,playlist_id,title,taken_at,source FROM playlist_snapshots WHERE account=?1 AND playlist_id=?2 AND state='ready' ORDER BY id DESC")?;
        let mut snapshots = q
            .query_map(params![account, playlist], |r| {
                Ok(Snapshot {
                    id: r.get(0)?,
                    playlist_id: r.get(1)?,
                    title: r.get(2)?,
                    taken_at: r.get(3)?,
                    source: if r.get::<_, String>(4)? == "auto" {
                        Source::Auto
                    } else {
                        Source::Manual
                    },
                    tracks: vec![],
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(q);
        let mut q = tx.prepare("SELECT i.video_id,m.title,m.artists,m.album,m.duration_s,m.thumbnail FROM playlist_snapshot_items i LEFT JOIN playlist_snapshot_metadata m ON m.account=?1 AND m.video_id=i.video_id WHERE i.snapshot_id=?2 ORDER BY i.position")?;
        for snapshot in &mut snapshots {
            snapshot.tracks = q
                .query_map(params![account, snapshot.id], |r| {
                    let id: String = r.get(0)?;
                    Ok(Track {
                        title: r
                            .get::<_, Option<String>>(1)?
                            .unwrap_or_else(|| format!("Unavailable track ({id})")),
                        video_id: id,
                        artists: r
                            .get::<_, Option<String>>(2)?
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        album: r
                            .get::<_, Option<String>>(3)?
                            .map(|name| crate::models::AlbumRef { name, id: None }),
                        duration_s: r.get(4)?,
                        thumbnail: r
                            .get::<_, Option<String>>(5)?
                            .and_then(|s| crate::thumbnail::sized_url(&s, 160, 160)),
                    })
                })?
                .collect::<Result<_, _>>()?;
        }
        drop(q);
        tx.commit()?;
        Ok(snapshots)
    }
    pub fn snapshot_begin(
        &mut self,
        account: &str,
        data: &Prepared,
    ) -> Result<Begin, HistoryError> {
        check(account)?;
        let latest: Option<(i64,String)> = self.conn.query_row(
            "SELECT id,content_hash FROM playlist_snapshots WHERE account=?1 AND playlist_id=?2 AND state='ready' ORDER BY id DESC LIMIT 1",
            params![account,data.playlist_id], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((id, hash)) = latest
            && hash == data.hash
        {
            self.conn.execute(
                "UPDATE playlist_snapshots SET title=?3 WHERE account=?1 AND id=?2",
                params![account, id, data.title],
            )?;
            return Ok(Begin::Unchanged);
        }
        // Refuse an impossible retention target rather than silently deleting protected versions.
        let protected: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(track_count),0) FROM playlist_snapshots s WHERE account=?1 AND state='ready' AND
             (id=(SELECT MIN(id) FROM playlist_snapshots WHERE account=s.account AND playlist_id=s.playlist_id AND state='ready')
              OR (playlist_id<>?2 AND id=(SELECT MAX(id) FROM playlist_snapshots WHERE account=s.account AND playlist_id=s.playlist_id AND state='ready')))",
            params![account,data.playlist_id], |r| r.get(0))?;
        if protected + data.len() as i64 > MAX_ITEMS as i64 {
            return Ok(Begin::Capacity);
        }
        self.conn.execute("INSERT INTO playlist_snapshots(account,playlist_id,title,taken_at,source,track_count,content_hash,state) VALUES(?1,?2,?3,?4,?5,?6,?7,'staging')",
            params![account,data.playlist_id,data.title,data.taken_at,data.source.as_str(),data.len() as i64,data.hash])?;
        Ok(Begin::Staging(self.conn.last_insert_rowid()))
    }
    pub fn snapshot_refresh_metadata(
        &mut self,
        account: &str,
        data: &Prepared,
        offset: usize,
    ) -> Result<(), HistoryError> {
        check(account)?;
        let tx = self.conn.unchecked_transaction()?;
        for (t, artists) in data.rows.iter().skip(offset).take(CAPTURE_ROWS) {
            metadata(&tx, account, t, artists)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn snapshot_stage(
        &mut self,
        account: &str,
        id: i64,
        data: &Prepared,
        offset: usize,
    ) -> Result<(), HistoryError> {
        check(account)?;
        let valid: bool = self.conn.query_row("SELECT EXISTS(SELECT 1 FROM playlist_snapshots WHERE account=?1 AND id=?2 AND state='staging' AND content_hash=?3)",params![account,id,data.hash],|r|r.get(0))?;
        if !valid || offset > data.len() {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.unchecked_transaction()?;
        for (position, (t, artists)) in data.rows.iter().enumerate().skip(offset).take(CAPTURE_ROWS)
        {
            metadata(&tx, account, t, artists)?;
            tx.prepare_cached("INSERT INTO playlist_snapshot_items(snapshot_id,position,video_id) VALUES(?1,?2,?3)")?.execute(params![id,position as i64,t.video_id])?;
        }
        tx.commit()?;
        Ok(())
    }
    /// One retention decision per turn. A false result needs another turn before publication.
    pub fn snapshot_publish(&mut self, account: &str, id: i64) -> Result<bool, HistoryError> {
        check(account)?;
        let (playlist,count): (String,i64) = self.conn.query_row("SELECT playlist_id,track_count FROM playlist_snapshots WHERE account=?1 AND id=?2 AND state='staging'",params![account,id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let actual: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM playlist_snapshot_items WHERE snapshot_id=?1",
            [id],
            |r| r.get(0),
        )?;
        if actual != count {
            return Err(HistoryError::Invalid);
        }
        let versions:i64 = self.conn.query_row("SELECT COUNT(*) FROM playlist_snapshots WHERE account=?1 AND playlist_id=?2 AND state='ready'",params![account,playlist],|r|r.get(0))?;
        let total:i64 = self.conn.query_row("SELECT COALESCE(SUM(track_count),0) FROM playlist_snapshots WHERE account=?1 AND state='ready'",[account],|r|r.get(0))?;
        if versions >= MAX_VERSIONS as i64 || total + count > MAX_ITEMS as i64 {
            let victim:Option<i64> = self.conn.query_row(
                "SELECT id FROM playlist_snapshots s WHERE account=?1 AND state='ready' AND (?3=0 OR playlist_id=?2)
                 AND id<>(SELECT MIN(id) FROM playlist_snapshots WHERE account=s.account AND playlist_id=s.playlist_id AND state='ready')
                 AND (playlist_id=?2 OR id<>(SELECT MAX(id) FROM playlist_snapshots WHERE account=s.account AND playlist_id=s.playlist_id AND state='ready'))
                 ORDER BY (id=(SELECT MAX(id) FROM playlist_snapshots WHERE account=s.account AND playlist_id=s.playlist_id AND state='ready')),id LIMIT 1",
                params![account,playlist,versions>=MAX_VERSIONS as i64],|r|r.get(0)).optional()?;
            let victim = victim.ok_or(HistoryError::Invalid)?;
            let newest: i64 = self.conn.query_row("SELECT MAX(id) FROM playlist_snapshots WHERE account=?1 AND playlist_id=?2 AND state='ready'",params![account,playlist],|r|r.get(0))?;
            if victim == newest {
                let tx = self.conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE playlist_snapshots SET state='deleting' WHERE id=?1",
                    [victim],
                )?;
                tx.execute(
                    "UPDATE playlist_snapshots SET state='ready' WHERE id=?1",
                    [id],
                )?;
                tx.execute("INSERT INTO playlist_snapshot_gc(account,after_id) VALUES(?1,'') ON CONFLICT(account) DO UPDATE SET after_id=''",[account])?;
                tx.commit()?;
                return Ok(true);
            }
            self.snapshot_delete(account, victim)?;
            return Ok(false);
        }
        self.conn.execute(
            "UPDATE playlist_snapshots SET state='ready' WHERE account=?1 AND id=?2",
            params![account, id],
        )?;
        Ok(true)
    }
    pub fn snapshot_delete(&mut self, account: &str, id: i64) -> Result<(), HistoryError> {
        check(account)?;
        self.conn.execute(
            "UPDATE playlist_snapshots SET state='deleting' WHERE account=?1 AND id=?2",
            params![account, id],
        )?;
        self.conn.execute("INSERT INTO playlist_snapshot_gc(account,after_id) VALUES(?1,'') ON CONFLICT(account) DO UPDATE SET after_id=''",[account])?;
        Ok(())
    }
    /// At most 250 item or metadata rows per turn; no cascading deletes.
    pub fn snapshot_cleanup(&mut self, account: &str) -> Result<usize, HistoryError> {
        check(account)?;
        let victim:Option<i64> = self.conn.query_row("SELECT id FROM playlist_snapshots WHERE account=?1 AND state='deleting' ORDER BY id LIMIT 1",[account],|r|r.get(0)).optional()?;
        if let Some(id) = victim {
            let n = self.conn.execute("DELETE FROM playlist_snapshot_items WHERE snapshot_id=?1 AND position IN (SELECT position FROM playlist_snapshot_items WHERE snapshot_id=?1 LIMIT 250)",[id])?;
            if n == 0 {
                self.conn
                    .execute("DELETE FROM playlist_snapshots WHERE id=?1", [id])?;
            }
            return Ok(n.max(1));
        }
        let after: Option<String> = self
            .conn
            .query_row(
                "SELECT after_id FROM playlist_snapshot_gc WHERE account=?1",
                [account],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let Some(after) = after else {
            return Ok(0);
        };
        let tx = self.conn.unchecked_transaction()?;
        let ids=tx.prepare("SELECT video_id FROM playlist_snapshot_metadata WHERE account=?1 AND video_id>?2 ORDER BY video_id LIMIT 250")?.query_map(params![account,after],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
        for id in &ids {
            tx.prepare_cached("DELETE FROM playlist_snapshot_metadata WHERE account=?1 AND video_id=?2 AND NOT EXISTS(SELECT 1 FROM playlist_snapshot_items i JOIN playlist_snapshots s ON s.id=i.snapshot_id WHERE i.video_id=?2 AND s.account=?1)")?.execute(params![account,id])?;
        }
        tx.execute(
            "UPDATE playlist_snapshot_gc SET after_id=?2 WHERE account=?1",
            params![account, ids.last()],
        )?;
        tx.commit()?;
        Ok(ids.len().max(1))
    }
}

pub(super) fn delete(tx: &rusqlite::Transaction<'_>, account: &str) -> Result<(), HistoryError> {
    tx.execute(
        "UPDATE playlist_snapshots SET state='deleting' WHERE account=?1",
        [account],
    )?;
    tx.execute("INSERT INTO playlist_snapshot_gc(account,after_id) VALUES(?1,'') ON CONFLICT(account) DO UPDATE SET after_id=''",[account])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(i: usize) -> Track {
        Track {
            video_id: format!("{i:011}"),
            title: format!("Track {i}"),
            artists: vec![],
            album: None,
            duration_s: Some(60),
            thumbnail: Some("https://untrusted.invalid/x".into()),
        }
    }
    fn prepared(playlist: &str, at: i64, ids: &[usize]) -> Prepared {
        Prepared::new(
            playlist,
            &format!("Title {at}"),
            Source::Manual,
            at,
            &ids.iter().map(|&i| track(i)).collect::<Vec<_>>(),
        )
        .unwrap()
    }
    fn database() -> HistoryDb {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        for sql in super::super::MIGRATIONS {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", super::super::MIGRATIONS.len() as i64)
            .unwrap();
        HistoryDb { conn }
    }
    fn save(db: &mut HistoryDb, a: &str, p: &Prepared) -> i64 {
        let Begin::Staging(id) = db.snapshot_begin(a, p).unwrap() else {
            panic!("expected new snapshot")
        };
        for offset in (0..p.len()).step_by(CAPTURE_ROWS) {
            db.snapshot_stage(a, id, p, offset).unwrap();
        }
        while !db.snapshot_publish(a, id).unwrap() {}
        while db.snapshot_cleanup(a).unwrap() > 0 {}
        id
    }
    fn organise(db: &mut HistoryDb, account: &str) -> super::super::organisation::Snapshot {
        use super::super::organisation::Write;
        let folder = db
            .organisation_write(
                account,
                Write::Folder {
                    id: None,
                    name: "Keep folder".into(),
                },
                1,
            )
            .unwrap();
        for write in [
            Write::Pin {
                id: folder.clone(),
                pinned: true,
            },
            Write::Move {
                playlist_id: "PLtest".into(),
                folder_id: Some(folder),
                title: "Keep membership".into(),
                thumbnail: None,
            },
            Write::Tags {
                playlist_id: "PLtest".into(),
                tags: vec!["Keep tag".into()],
            },
            Write::Filter {
                id: None,
                name: "Keep filter".into(),
                text: "Keep text".into(),
                tags: vec!["Keep tag".into()],
            },
        ] {
            db.organisation_write(account, write, 2).unwrap();
        }
        db.organisation_snapshot(account).unwrap()
    }
    fn assert_tag_dictionary(db: &HistoryDb, account: &str) {
        let tag: (String, String) = db
            .conn
            .query_row(
                "SELECT tag_key,tag FROM playlist_tag_dictionary WHERE account=?1",
                [account],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(tag, ("keep tag".into(), "Keep tag".into()));
    }
    #[test]
    fn upgrade_from_master_schema_eight_preserves_organisation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        for sql in &super::super::MIGRATIONS[..8] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 8).unwrap();
        let mut db = HistoryDb { conn };
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let before_a = organise(&mut db, &a);
        let before_b = organise(&mut db, &b);
        assert!(db.snapshots(&a, "PLtest").is_err());
        drop(db);

        let mut db = HistoryDb::open(&path).unwrap();
        let version: i64 = db
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 9);
        assert_eq!(db.organisation_snapshot(&a).unwrap(), before_a);
        assert_eq!(db.organisation_snapshot(&b).unwrap(), before_b);
        assert_tag_dictionary(&db, &a);
        assert_tag_dictionary(&db, &b);
        save(&mut db, &a, &prepared("PLtest", 1, &[1, 2]));
        drop(db);
        let db = HistoryDb::open(&path).unwrap();
        assert_eq!(db.snapshots(&a, "PLtest").unwrap().len(), 1);
        assert!(db.snapshots(&b, "PLtest").unwrap().is_empty());
        assert_eq!(db.organisation_snapshot(&a).unwrap(), before_a);
        assert_eq!(db.organisation_snapshot(&b).unwrap(), before_b);
    }
    #[test]
    fn isolation_dedup_rename_duplicates_metadata_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        db.resolve(1, &a).unwrap();
        let p = prepared("PLtest", 1, &[1, 1, 2]);
        let id = save(&mut db, &a, &p);
        assert!(db.snapshots(&b, "PLtest").unwrap().is_empty());
        assert!(db.snapshot_begin("pending:1", &p).is_err());
        let mut rename = p.clone();
        rename.title = "Renamed".into();
        assert_eq!(db.snapshot_begin(&a, &rename).unwrap(), Begin::Unchanged);
        rename.rows[2].0.title = "Latest metadata".into();
        db.snapshot_refresh_metadata(&a, &rename, 0).unwrap();
        let snapshots = db.snapshots(&a, "PLtest").unwrap();
        assert_eq!(db.snapshots(&a, "VLPLtest").unwrap()[0].id, id);
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].title, "Renamed");
        assert_eq!(snapshots[0].tracks[2].title, "Latest metadata");
        assert_eq!(
            snapshots[0].ids(),
            vec!["00000000001", "00000000001", "00000000002"]
        );
        assert!(snapshots[0].tracks.iter().all(|t| t.thumbnail.is_none()));
        save(&mut db, &b, &p);
        db.conn.execute("DELETE FROM playlist_snapshot_metadata WHERE account=?1 AND video_id='00000000001'",[&a]).unwrap();
        assert!(
            db.snapshots(&a, "PLtest").unwrap()[0].tracks[0]
                .title
                .starts_with("Unavailable")
        );
        let rules = crate::smart::SmartPlaylist::default();
        let smart = db.smart_save(&a, None, &rules, 1).unwrap();
        let organisation_a = organise(&mut db, &a);
        let organisation_b = organise(&mut db, &b);
        db.delete(Some(1)).unwrap();
        assert!(db.snapshots(&a, "PLtest").unwrap().is_empty());
        while db.snapshot_cleanup(&a).unwrap() > 0 {}
        assert_eq!(
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM playlist_snapshot_items WHERE snapshot_id=?1",
                    [id],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM playlist_snapshot_metadata WHERE account=?1",
                    [&a],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert!(!smart.is_empty());
        assert_eq!(db.smart_snapshot(&a, false).unwrap().definitions.len(), 1);
        assert_eq!(db.snapshots(&b, "PLtest").unwrap().len(), 1);
        assert_eq!(db.organisation_snapshot(&a).unwrap(), organisation_a);
        assert_eq!(db.organisation_snapshot(&b).unwrap(), organisation_b);
        assert_tag_dictionary(&db, &a);
        assert_tag_dictionary(&db, &b);
    }
    #[test]
    fn thirty_versions_preserve_endpoints_and_gc() {
        let mut db = database();
        let a = "a".repeat(64);
        let first = save(&mut db, &a, &prepared("PLtest", 1, &[1]));
        let mut newest = 0;
        for i in 2..40 {
            newest = save(&mut db, &a, &prepared("PLtest", i, &[i as usize]));
        }
        let all = db.snapshots(&a, "PLtest").unwrap();
        assert_eq!(all.len(), 30);
        assert_eq!(all[0].id, newest);
        assert_eq!(all.last().unwrap().id, first);
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM playlist_snapshot_metadata WHERE account=?1",
                [&a],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 30);
    }
    #[test]
    fn migration_and_interrupted_stage_never_visible() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let c = rusqlite::Connection::open(&path).unwrap();
        for sql in &super::super::MIGRATIONS[..8] {
            c.execute_batch(sql).unwrap();
        }
        c.pragma_update(None, "user_version", 8).unwrap();
        drop(c);
        let mut db = HistoryDb::open(&path).unwrap();
        let a = "a".repeat(64);
        let p = prepared("PLtest", 1, &[1, 2]);
        let Begin::Staging(id) = db.snapshot_begin(&a, &p).unwrap() else {
            panic!()
        };
        db.snapshot_stage(&a, id, &p, 0).unwrap();
        assert!(db.snapshots(&a, "PLtest").unwrap().is_empty());
        drop(db);
        let mut db = HistoryDb::open(&path).unwrap();
        while db.snapshot_cleanup(&a).unwrap() > 0 {}
        assert_eq!(
            db.conn
                .query_row("SELECT COUNT(*) FROM playlist_snapshot_items", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn abandoned_stage_is_reclaimed_without_restart_or_losing_ready_versions() {
        let mut db = database();
        let a = "a".repeat(64);
        let first = save(&mut db, &a, &prepared("PLtest", 1, &[1]));
        let pending = prepared("PLtest", 2, &[2, 3]);
        let Begin::Staging(id) = db.snapshot_begin(&a, &pending).unwrap() else {
            panic!()
        };
        db.snapshot_stage(&a, id, &pending, 0).unwrap();
        assert_eq!(db.snapshot_discard_staging(&a).unwrap(), 1);
        assert_eq!(db.snapshot_discard_staging(&a).unwrap(), 0);
        while db.snapshot_cleanup(&a).unwrap() > 0 {}
        assert_eq!(db.snapshots(&a, "PLtest").unwrap()[0].id, first);
        let items: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM playlist_snapshot_items", [], |r| {
                r.get(0)
            })
            .unwrap();
        let metadata: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM playlist_snapshot_metadata", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!((items, metadata), (1, 1));
        save(&mut db, &a, &pending);
        assert_eq!(db.snapshots(&a, "PLtest").unwrap().len(), 2);
    }
    #[test]
    fn account_item_cap_keeps_each_oldest_and_newest() {
        let mut db = database();
        let a = "a".repeat(64);
        let ids: Vec<_> = (0..5000).collect();
        // Sixty protected 5k snapshots fill the account. A replacement newest is possible;
        // a new playlist cannot be admitted without violating endpoint protection.
        for i in 0..30 {
            let name = format!("PL{i}");
            save(&mut db, &a, &prepared(&name, 1, &ids));
            let mut changed = ids.clone();
            changed.reverse();
            save(&mut db, &a, &prepared(&name, 2, &changed));
        }
        assert_eq!(
            db.snapshot_begin(&a, &prepared("PLnew", 3, &[1])).unwrap(),
            Begin::Capacity
        );
        let mut changed = ids.clone();
        changed.rotate_left(1);
        save(&mut db, &a, &prepared("PL0", 3, &changed));
        let n:i64=db.conn.query_row("SELECT SUM(track_count) FROM playlist_snapshots WHERE account=?1 AND state='ready'",[&a],|r|r.get(0)).unwrap();
        assert_eq!(n, MAX_ITEMS as i64);
        for i in 0..30 {
            let snapshots = db.snapshots(&a, &format!("PL{i}")).unwrap();
            assert_eq!(snapshots.len(), 2);
            assert_eq!(snapshots.last().unwrap().taken_at, 1);
        }
    }
    #[test]
    fn bounded_5000_writer_turns_and_latency() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let a = "a".repeat(64);
        let p = prepared("PLlarge", 1, &(0..5000).collect::<Vec<_>>());
        let Begin::Staging(id) = db.snapshot_begin(&a, &p).unwrap() else {
            panic!()
        };
        let mut worst = std::time::Duration::ZERO;
        for offset in (0..5000).step_by(CAPTURE_ROWS) {
            let before = db.change_count();
            let start = std::time::Instant::now();
            db.snapshot_stage(&a, id, &p, offset).unwrap();
            worst = worst.max(start.elapsed());
            assert!(db.change_count() - before <= 500);
        }
        assert!(db.snapshot_publish(&a, id).unwrap());
        db.snapshot_delete(&a, id).unwrap();
        loop {
            let start = std::time::Instant::now();
            let n = db.snapshot_cleanup(&a).unwrap();
            worst = worst.max(start.elapsed());
            assert!(n <= 250);
            if n == 0 {
                break;
            }
        }
        eprintln!("snapshot 5k writer max turn: {worst:?}");
        if !cfg!(debug_assertions) {
            assert!(worst < std::time::Duration::from_millis(250));
        }
    }
}
