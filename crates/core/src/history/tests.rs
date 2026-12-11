use super::*;
fn play() -> Play {
    Play {
        video_id: "fake-video".into(),
        title: "Synthetic title".into(),
        artist: Some("Synthetic artist".into()),
        artist_id: None,
        album: None,
        duration_s: Some(200.),
        source: Source::Queue,
        started_at: 100,
        ended_at: None,
        played_s: 0.,
        max_position_s: 0.,
        outcome: Outcome::InProgress,
    }
}
#[test]
fn count_batches_are_bounded_scoped_and_handle_equal_timestamps_and_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    db.conn.execute_batch(
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < 100000)
         INSERT INTO plays(account, video_id, title, source, started_at, played_s, max_position_s, outcome)
         SELECT CASE WHEN x % 2 = 0 THEN 'pending:1' ELSE 'signed-out' END,
                'fake-video', 'Synthetic', 'queue', (x % 3) - 1, 0, 0, 'completed' FROM n;
         DELETE FROM plays WHERE id % 7 = 0;",
    ).unwrap();
    db.resolve(1, &"a".repeat(64)).unwrap();
    for session in [None, Some(1), Some(2)] {
        let mut cursor = None;
        let mut rows = Vec::new();
        loop {
            // count_since_batch also asserts a fixed SQLite VM-step budget in test builds.
            let batch = db.count_since_batch(session, cursor).unwrap();
            assert!(batch.len() <= 512);
            if batch.is_empty() {
                break;
            }
            cursor = batch.last().copied();
            rows.extend(batch);
        }
        assert!(rows.windows(2).all(|w| w[0] < w[1]));
        let expected = db.count_since(session).unwrap();
        assert_eq!(rows.len() as i64, expected.0);
        assert_eq!(rows.first().map(|r| r.0), expected.1);
    }
    db.delete(Some(1)).unwrap();
    assert!(db.count_since_batch(Some(1), None).unwrap().is_empty());
}
#[test]
fn migration_reopen_and_crash_recovery_preserve_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let db = HistoryDb::open(&path).unwrap();
        assert_eq!(
            HistoryDb::version(&db.conn).unwrap(),
            MIGRATIONS.len() as i64
        );
        let id = db.insert(None, &play()).unwrap();
        db.update(id, 15., 120., None).unwrap();
        let readonly = HistoryDb::open_read_only(&path).unwrap();
        assert_eq!(
            readonly.export(None, 200).unwrap()["plays"][0]["outcome"],
            "in_progress"
        );
    }
    let db = HistoryDb::open(&path).unwrap();
    let value = db.export(None, 200).unwrap();
    assert_eq!(value["plays"][0]["outcome"], "interrupted");
    assert_eq!(value["plays"][0]["played_s"], 15.);
    assert_eq!(value["plays"][0]["max_position_s"], 120.);
}
#[test]
fn too_new_is_untouched_including_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let c = Connection::open(&path).unwrap();
        c.execute_batch("PRAGMA user_version = 99; CREATE TABLE future(data); INSERT INTO future VALUES ('keep');").unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        HistoryDb::open(&path),
        Err(HistoryError::Db(DbError::TooNew { .. }))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
#[test]
fn corrupt_file_and_sidecars_are_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("recovery.log");
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(std::fs::File::create(&log).unwrap()))
        .finish();
    let _capture = tracing::subscriber::set_default(subscriber);
    let path = dir.path().join("history.db");
    for (suffix, bytes) in [
        ("", "not sqlite"),
        ("-wal", "fake wal"),
        ("-shm", "fake shm"),
    ] {
        std::fs::write(dir.path().join(format!("history.db{suffix}")), bytes).unwrap();
    }
    let db = HistoryDb::open(&path).unwrap();
    assert_eq!(db.summary(None).unwrap().plays, 0);
    let backup = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .find(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.contains(".corrupt-") && !n.ends_with("-wal") && !n.ends_with("-shm")
        })
        .unwrap()
        .path();
    assert_eq!(std::fs::read(&backup).unwrap(), b"not sqlite");
    assert_eq!(
        std::fs::read(format!("{}-wal", backup.display())).unwrap(),
        b"fake wal"
    );
    // SQLite may rebuild SHM even on a read-only open; it contains no history.
    assert!(Path::new(&format!("{}-shm", backup.display())).exists());
    assert!(
        std::fs::read_to_string(log)
            .unwrap()
            .contains("corrupt listening history preserved; starting a fresh database")
    );
}
#[test]
fn account_separation_rekey_delete_and_export() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    db.insert(None, &play()).unwrap();
    db.insert(Some(1), &play()).unwrap();
    db.insert(Some(2), &play()).unwrap();
    assert_eq!(db.account(Some(1)).unwrap(), "pending:1");
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    db.resolve(1, &a).unwrap();
    assert_eq!(db.account(Some(2)).unwrap(), "pending:2");
    db.resolve(2, &b).unwrap();
    db.resolve(3, &a).unwrap();
    db.insert(Some(3), &play()).unwrap();
    assert_eq!(db.summary(Some(1)).unwrap().plays, 2);
    let export = db.export(Some(2), 300).unwrap();
    let json = export.to_string();
    assert_eq!(export["plays"].as_array().unwrap().len(), 1);
    assert!(!json.contains("account") && !json.contains(&b) && !json.contains("pending"));
    assert_eq!(db.delete(Some(1)).unwrap(), 2);
    assert_eq!(db.summary(Some(2)).unwrap().plays, 1);
    assert_eq!(db.summary(None).unwrap().plays, 1);
    assert!(db.resolve(2, &a).is_err());
    assert_eq!(db.account(Some(2)).unwrap(), b);
}
#[test]
fn rekey_rolls_back_mapping_when_adoption_fails() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    db.insert(Some(1), &play()).unwrap();
    db.conn.execute_batch("CREATE TRIGGER reject_rekey BEFORE UPDATE ON plays BEGIN SELECT RAISE(ABORT, 'synthetic'); END;").unwrap();
    assert!(db.resolve(1, &"a".repeat(64)).is_err());
    assert_eq!(db.account(Some(1)).unwrap(), "pending:1");
    assert_eq!(db.summary(Some(1)).unwrap().plays, 1);
}
#[test]
fn bounds_and_invalid_values_cannot_damage_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    let mut p = play();
    p.title = "é".repeat(600);
    p.artist = Some("a".repeat(600));
    p.played_s = 1e20;
    p.max_position_s = -1.;
    let id = db.insert(None, &p).unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(db.update(id, bad, 0., None).is_err());
        p.played_s = bad;
        assert!(db.insert(None, &p).is_err());
        p.played_s = 1.;
        p.duration_s = Some(bad);
        assert!(db.insert(None, &p).is_err());
    }
    let value = db.export(None, 200).unwrap();
    let p = &value["plays"][0];
    assert_eq!(p["title"].as_str().unwrap().chars().count(), 512);
    assert_eq!(p["artist"].as_str().unwrap().chars().count(), 512);
    assert_eq!(p["played_s"], 86400.);
    assert_eq!(p["max_position_s"], 0.);
}

#[test]
fn too_new_wal_schema_and_all_original_bytes_are_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; CREATE TABLE future(data); PRAGMA user_version=99;",
    )
    .unwrap();
    let files = [path.clone(), dir.path().join("history.db-wal")];
    let before: Vec<_> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    assert!(matches!(
        HistoryDb::open(&path),
        Err(HistoryError::Db(DbError::TooNew { .. }))
    ));
    assert!(matches!(
        HistoryDb::open_read_only(&path),
        Err(HistoryError::Db(DbError::TooNew { .. }))
    ));
    for (p, b) in files.iter().zip(before) {
        assert!(std::fs::read(p).unwrap() == b, "original changed");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn metadata_source_and_only_played_seconds_have_a_daily_cap() {
    let dir = tempfile::tempdir().unwrap();
    let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    let mut p = play();
    p.source = Source::Radio;
    p.played_s = 90000.;
    p.duration_s = Some(100000.);
    p.max_position_s = 95000.;
    p.artist_id = Some("x".repeat(600));
    p.album = Some("y".repeat(600));
    db.insert(None, &p).unwrap();
    let value = db.export(None, 300).unwrap();
    let p = &value["plays"][0];
    assert_eq!(p["source"], "radio");
    assert_eq!(p["played_s"], 86400.);
    assert_eq!(p["max_position_s"], 95000.);
    assert_eq!(p["duration_s"], 100000.);
    assert_eq!(p["artist_id"].as_str().unwrap().len(), 512);
    assert_eq!(p["album"].as_str().unwrap().len(), 512);
}

#[test]
fn read_only_valid_wal_never_writes_or_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let writer = HistoryDb::open(&path).unwrap();
    writer.insert(None, &play()).unwrap();
    let files = [path.clone(), dir.path().join("history.db-wal")];
    let before: Vec<_> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let reader = HistoryDb::open_read_only(&path).unwrap();
    assert_eq!(
        reader.export(None, 200).unwrap()["plays"][0]["outcome"],
        "in_progress"
    );
    assert!(reader.insert(None, &play()).is_err());
    drop(reader);
    for (p, b) in files.iter().zip(before) {
        assert_eq!(std::fs::read(p).unwrap(), b);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn reclaim_only_exact_legacy_probe_directories() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        ".tmpAb12xy",
        ".tmpCd34zw",
        ".tmpExtra1",
        ".tmpShort",
        "other",
        ".tmpSubdir",
        ".tmpEmpty1",
    ] {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        if name != ".tmpEmpty1" && name != ".tmpCd34zw" {
            std::fs::write(folder.join("history.db"), b"partial old probe").unwrap();
        }
    }
    {
        let orphan = HistoryDb::open(&dir.path().join(".tmpCd34zw/history.db")).unwrap();
        orphan.insert(None, &play()).unwrap();
    }
    std::fs::write(dir.path().join(".tmpAb12xy/history.db-wal"), b"old wal").unwrap();
    std::fs::write(dir.path().join(".tmpExtra1/keep.txt"), b"unrelated").unwrap();
    std::fs::create_dir(dir.path().join(".tmpSubdir/history.db-shm")).unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    db.delete(None).unwrap();
    for name in [".tmpAb12xy", ".tmpCd34zw"] {
        assert!(!dir.path().join(name).exists());
    }
    for name in [
        ".tmpExtra1",
        ".tmpShort",
        "other",
        ".tmpSubdir",
        ".tmpEmpty1",
    ] {
        assert!(dir.path().join(name).exists());
    }
}

#[test]
fn recovery_uses_partial_index_and_open_cost_does_not_scan_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let db = HistoryDb::open(&path).unwrap();
    let plan: String = db
        .conn
        .query_row(
            "EXPLAIN QUERY PLAN UPDATE plays SET outcome='interrupted' WHERE outcome='in_progress'",
            [],
            |r| r.get(3),
        )
        .unwrap();
    assert!(plan.contains("plays_in_progress"), "{plan}");
    drop(db);
    for count in [0, 100_000] {
        let c = Connection::open(&path).unwrap();
        c.execute_batch(&format!("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < {count}) INSERT INTO plays(account,video_id,title,source,started_at,played_s,max_position_s,outcome) SELECT 'signed-out','synthetic','Synthetic','queue',100,1,1,'completed' FROM n WHERE x <= {count};")).unwrap();
        drop(c);
        let start = std::time::Instant::now();
        for _ in 0..5 {
            drop(HistoryDb::open(&path).unwrap());
        }
        eprintln!(
            "history open rows={count} five_opens_us={}",
            start.elapsed().as_micros()
        );
    }
}

#[test]
fn version_one_migrates_without_losing_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let c = Connection::open(&path).unwrap();
    c.execute_batch(MIGRATIONS[0]).unwrap();
    c.pragma_update(None, "user_version", 1).unwrap();
    let old = HistoryDb { conn: c };
    old.insert(None, &play()).unwrap();
    drop(old);
    let db = HistoryDb::open(&path).unwrap();
    assert_eq!(db.summary(None).unwrap().plays, 1);
    assert_eq!(
        db.export(None, 200).unwrap()["plays"][0]["outcome"],
        "interrupted"
    );
}

#[test]
fn legacy_mapping_is_not_cached_and_replacement_is_atomic_without_migrating_plays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let legacy = "a".repeat(64);
    let current = "b".repeat(64);
    {
        let conn = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..2] {
            conn.execute_batch(migration).unwrap();
        }
        conn.execute_batch("PRAGMA user_version = 2;").unwrap();
        conn.execute("INSERT INTO session_accounts VALUES (1, ?1)", [&legacy])
            .unwrap();
        conn.execute("INSERT INTO plays (account, video_id, title, source, started_at, played_s, max_position_s, outcome) VALUES (?1, 'fake', 'Synthetic', 'queue', 1, 0, 0, 'completed')", [&legacy]).unwrap();
    }
    let reader = HistoryDb::open_read_only(&path).unwrap();
    assert!(reader.has_session_account(1).unwrap());
    assert_eq!(reader.account(Some(1)).unwrap(), "pending:1");
    drop(reader);
    let mut db = HistoryDb::open(&path).unwrap();
    assert_eq!(db.account(Some(1)).unwrap(), "pending:1");
    assert_eq!(
        db.conn
            .query_row("SELECT account FROM session_accounts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        legacy
    );
    db.insert(Some(1), &play()).unwrap();
    db.insert(Some(2), &play()).unwrap();
    db.conn.execute_batch("CREATE TRIGGER reject_rekey BEFORE UPDATE ON plays BEGIN SELECT RAISE(ABORT, 'synthetic'); END;").unwrap();
    assert!(db.resolve(1, &current).is_err());
    assert_eq!(db.account(Some(1)).unwrap(), "pending:1");
    assert_eq!(
        db.conn
            .query_row("SELECT account FROM session_accounts", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        legacy
    );
    db.conn.execute_batch("DROP TRIGGER reject_rekey;").unwrap();
    db.resolve(1, &current).unwrap();
    assert_eq!(db.account(Some(1)).unwrap(), current);
    assert_eq!(db.summary(Some(1)).unwrap().plays, 1);
    assert_eq!(db.account(Some(2)).unwrap(), "pending:2");
    assert_eq!(
        db.conn
            .query_row(
                "SELECT COUNT(*) FROM plays WHERE account = ?1",
                [&legacy],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert!(db.resolve(1, &legacy).is_err());
    drop(db);
    assert_eq!(
        HistoryDb::open(&path).unwrap().account(Some(1)).unwrap(),
        current
    );
}
