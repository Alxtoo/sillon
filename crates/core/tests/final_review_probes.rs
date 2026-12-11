use std::sync::Arc;
use ytm_core::{db::Db, page_cache::PageCache};

#[test]
fn failed_account_wipe_stays_fail_closed_after_restart() {
    for owner in ["session:b", "none"] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("synthetic.db");
        let db = Arc::new(Db::open(&path).unwrap());
        let cache = PageCache::new(db.clone(), "session:a");
        cache.put("home", &vec!["synthetic-account-a"]);
        let fault = rusqlite::Connection::open(&path).unwrap();
        fault.execute_batch("CREATE TRIGGER reject_delete BEFORE DELETE ON page_cache BEGIN SELECT RAISE(ABORT, 'synthetic wipe failure'); END;").unwrap();
        assert!(!cache.set_owner(owner));
        assert!(cache.get::<Vec<String>>("home").is_none());
        drop(fault);
        drop(cache);
        drop(db);
        let restarted = PageCache::new(Arc::new(Db::open(&path).unwrap()), owner);
        assert!(
            restarted.get::<Vec<String>>("home").is_none(),
            "restart re-enables previous-account pages after a failed wipe"
        );
        let fault = rusqlite::Connection::open(&path).unwrap();
        let saved: String = fault
            .query_row("SELECT owner FROM cache_owner WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            saved, "session:a",
            "failed wipe must not advance the durable owner"
        );
        fault.execute_batch("DROP TRIGGER reject_delete").unwrap();
        let retried = PageCache::new(Arc::new(Db::open(&path).unwrap()), owner);
        assert!(retried.get::<Vec<String>>("home").is_none());
        let saved: String = fault
            .query_row("SELECT owner FROM cache_owner WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(saved, owner);
    }
}

#[test]
fn migration_from_version_3_preserves_data_until_owner_open() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("synthetic.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        for sql in &ytm_core::db::MIGRATIONS[..3] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch("INSERT INTO queue_state VALUES (1, '{}', 1); INSERT INTO page_cache VALUES ('home', '[1]', 2, 3); PRAGMA user_version = 3;").unwrap();
    }
    let db = Arc::new(Db::open(&path).unwrap());
    assert_eq!(
        db.schema_version().unwrap(),
        ytm_core::db::MIGRATIONS.len() as i64
    );
    assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
    assert!(db.cache_get("home", 4).unwrap().is_some());
    let cache = PageCache::new(db.clone(), "session:b");
    assert!(cache.get::<Vec<u8>>("home").is_none());
    assert_eq!(db.load_queue().unwrap().as_deref(), Some("{}"));
    cache.put("home", &vec![2u8]);
    let reopened = PageCache::new(db, "session:b");
    assert_eq!(reopened.get::<Vec<u8>>("home").unwrap().value, vec![2]);
}

#[test]
fn old_open_handle_cannot_read_write_or_invalidate_new_owner() {
    let db = Arc::new(Db::open_in_memory().unwrap());
    let old = PageCache::new(db.clone(), "session:a");
    old.put("home", &vec![1u8]);
    let new = PageCache::new(db, "session:b");
    new.put("home", &vec![2u8]);
    assert!(old.get::<Vec<u8>>("home").is_none());
    old.put("home", &vec![3u8]);
    old.invalidate("home");
    assert_eq!(new.get::<Vec<u8>>("home").unwrap().value, vec![2]);
}
