use super::*;
use crate::history::{MIGRATIONS, Outcome, Play, Source as PlaySource};
fn key() -> String {
    "a".repeat(64)
}
fn track(n: usize) -> Metadata {
    Metadata {
        video_id: format!("{n:011}"),
        title: "Synthetic".into(),
        artists: vec![],
        album: None,
        album_id: None,
        duration_s: Some(100),
        thumbnail: None,
    }
}
fn db() -> (tempfile::TempDir, HistoryDb) {
    let dir = tempfile::tempdir().unwrap();
    let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    (dir, db)
}
fn sources() -> Vec<Source> {
    vec![
        Source::liked(),
        Source::songs(),
        Source {
            id: "PLsynthetic".into(),
            title: "Synthetic playlist".into(),
            kind: Kind::Playlist,
        },
    ]
}
fn full(db: &mut HistoryDb, key: &str, tracks: &[Metadata]) -> i64 {
    while db.library_cleanup(key).unwrap() != 0 {}
    let g = db.library_begin(key).unwrap();
    let sources = sources();
    db.library_register(key, g, &sources).unwrap();
    for s in &sources {
        db.library_commit(key, g, s, tracks, State::Complete, None)
            .unwrap();
    }
    db.library_finish(key, g, true, None, 100).unwrap();
    while db.library_cleanup(key).unwrap() != 0 {}
    g
}
#[test]
fn migration_from_master_reopen_and_read_only_old_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        for sql in &MIGRATIONS[..3] {
            c.execute_batch(sql).unwrap();
        }
        c.pragma_update(None, "user_version", 3).unwrap();
    }
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        HistoryDb::open_read_only(&path)
            .unwrap()
            .library_summaries()
            .unwrap()
            .is_empty()
    );
    assert_eq!(bytes, std::fs::read(&path).unwrap());
    {
        let mut db = HistoryDb::open(&path).unwrap();
        full(&mut db, &key(), &[track(1)]);
    }
    let db = HistoryDb::open(&path).unwrap();
    assert_eq!(db.library_summary(&key()).unwrap().tracks, 1);
    assert!(db.library_summary(&key()).unwrap().coverage.complete);
}
#[test]
fn partial_failed_pending_preserve_memberships_and_gc_requires_every_source_and_list() {
    let (_dir, mut db) = db();
    let key = key();
    full(&mut db, &key, &[track(1), track(2)]);
    for state in [State::Partial, State::Failed, State::Pending] {
        let g = db.library_begin(&key).unwrap();
        db.library_register(&key, g, &sources()).unwrap();
        db.library_commit(
            &key,
            g,
            &Source::liked(),
            &[track(3)],
            state,
            Some(Reason::Error),
        )
        .unwrap();
        db.library_commit(
            &key,
            g,
            &Source::songs(),
            &[track(3)],
            State::Complete,
            None,
        )
        .unwrap();
        db.library_finish(&key, g, false, Some(Reason::Capped), 200)
            .unwrap();
        let p = db.indexed_tracks(&key, None, 100).unwrap();
        assert_eq!(p.tracks.len(), 3);
        assert!(!p.coverage.complete);
        assert!(p.tracks[0].liked);
        assert!(!p.tracks[2].liked);
        assert_eq!(p.coverage.last_complete_refresh, Some(100));
    }
    // Complete list removes a disappeared playlist, but failed songs prevent orphan GC.
    let g = db.library_begin(&key).unwrap();
    db.library_register(&key, g, &[Source::liked(), Source::songs()])
        .unwrap();
    db.library_commit(&key, g, &Source::liked(), &[], State::Complete, None)
        .unwrap();
    db.library_commit(
        &key,
        g,
        &Source::songs(),
        &[],
        State::Failed,
        Some(Reason::Error),
    )
    .unwrap();
    db.library_finish(&key, g, true, None, 250).unwrap();
    assert_eq!(db.library_sources(&key).unwrap().len(), 2);
    assert_eq!(db.library_summary(&key).unwrap().tracks, 3);
    full(&mut db, &key, &[track(4)]);
    let p = db.indexed_tracks(&key, None, 100).unwrap();
    assert_eq!(p.tracks.len(), 1);
    assert_eq!(p.tracks[0].metadata, track(4));
    assert!(p.coverage.complete);
}
#[test]
fn membership_flags_coverage_and_keyset_pages() {
    let (_dir, mut db) = db();
    let key = key();
    full(&mut db, &key, &[track(1), track(2), track(3)]);
    let p = db.indexed_tracks(&key, None, 2).unwrap();
    assert_eq!(p.tracks.len(), 2);
    let t = &p.tracks[0];
    assert!(t.liked && t.in_library_songs);
    assert_eq!(t.playlists, ["PLsynthetic"]);
    let p2 = db.indexed_tracks(&key, p.next.as_deref(), 2).unwrap();
    assert_eq!(p2.tracks[0].metadata, track(3));
    assert!(p2.next.is_none());
    let g = db.library_begin(&key).unwrap();
    db.library_register(&key, g, &sources()).unwrap();
    for s in sources() {
        db.library_commit(&key, g, &s, &[], State::Complete, None)
            .unwrap();
    }
    db.library_finish(&key, g, false, Some(Reason::Capped), 200)
        .unwrap();
    assert!(!db.indexed_tracks(&key, None, 1).unwrap().coverage.complete);
}
#[test]
fn scope_isolation_delete_plays_and_index_atomically_and_reject_pending() {
    let (_dir, mut db) = db();
    let a = key();
    let b = "b".repeat(64);
    db.resolve(1, &a).unwrap();
    db.resolve(2, &b).unwrap();
    full(&mut db, &a, &[track(1)]);
    full(&mut db, &b, &[track(2)]);
    let p = Play {
        video_id: "00000000001".into(),
        title: "Synthetic".into(),
        artist: None,
        artist_id: None,
        album: None,
        duration_s: None,
        source: PlaySource::Queue,
        started_at: 1,
        ended_at: Some(2),
        played_s: 1.,
        max_position_s: 1.,
        outcome: Outcome::Completed,
    };
    db.insert(Some(1), &p).unwrap();
    db.insert(Some(2), &p).unwrap();
    for bad in ["pending:1", "signed-out", "raw-account", "A"] {
        assert!(db.library_begin(bad).is_err());
    }
    assert_eq!(db.delete(Some(1)).unwrap(), 1);
    assert_eq!(db.library_summary(&a).unwrap().tracks, 0);
    assert_eq!(db.library_summary(&b).unwrap().tracks, 1);
    assert_eq!(db.summary(Some(2)).unwrap().plays, 1);
    db.library_finish(&a, 1, true, None, 300).unwrap();
    assert_eq!(db.library_summary(&a).unwrap().tracks, 0);
}
#[test]
fn validation_text_and_json_bounds_no_transport_fields() {
    let (_dir, mut db) = db();
    let key = key();
    let g = db.library_begin(&key).unwrap();
    db.library_register(&key, g, &sources()).unwrap();
    let t = Track {
        video_id: "abcdefghijk".into(),
        title: "é".repeat(900),
        artists: vec![
            ArtistRef {
                name: "𝄞".repeat(900),
                id: Some("fake-token".into())
            };
            1000
        ],
        album: Some(crate::models::AlbumRef {
            name: "z".repeat(900),
            id: Some("https://fake.invalid/token".into()),
        }),
        duration_s: Some(100),
        thumbnail: Some("https://fake.invalid/private-cookie".into()),
    };
    let mut m = Metadata::from_track(&t).unwrap();
    assert_eq!(m.title.chars().count(), 256);
    assert_eq!(m.artists.len(), 8);
    assert!(m.artists[0].id.is_none());
    assert!(m.album_id.is_none());
    db.library_commit(
        &key,
        g,
        &Source::liked(),
        &[m.clone()],
        State::Complete,
        None,
    )
    .unwrap();
    m.video_id = "bad-id".into();
    assert!(
        db.library_commit(&key, g, &Source::liked(), &[m], State::Complete, None)
            .is_err()
    );
    assert_eq!(db.library_summary(&key).unwrap().tracks, 1);
    assert_eq!(playlist_id("VLPLsynthetic").as_deref(), Some("PLsynthetic"));
    assert!(playlist_id("PLbad?token").is_none());
}
#[test]
fn account_row_and_source_caps_enforced_in_store() {
    let (_dir, mut db) = db();
    let key = key();
    let g = db.library_begin(&key).unwrap();
    let mut list = sources();
    for n in 0..5 {
        list.push(Source {
            id: format!("PL{n}"),
            title: String::new(),
            kind: Kind::Playlist,
        });
    }
    db.library_register(&key, g, &list).unwrap();
    let mut longest = std::time::Duration::ZERO;
    for (i, s) in list.iter().take(5).enumerate() {
        let started = std::time::Instant::now();
        let batch = (i * 5000..(i + 1) * 5000).map(track).collect::<Vec<_>>();
        assert_eq!(
            db.library_commit(&key, g, s, &batch, State::Complete, None)
                .unwrap(),
            State::Complete
        );
        longest = longest.max(started.elapsed());
    }
    eprintln!("Largest 5000-track source commit in debug: {longest:?}");
    assert_eq!(
        db.library_commit(&key, g, &list[5], &[track(25000)], State::Complete, None)
            .unwrap(),
        State::Partial
    );
    assert_eq!(db.library_summary(&key).unwrap().tracks, 25000);
    assert!(
        db.library_commit(
            &key,
            g,
            &list[5],
            &vec![track(0); 5001],
            State::Complete,
            None
        )
        .is_err()
    );
    assert!(
        db.library_register(&key, g, &vec![Source::liked(); 203])
            .is_err()
    );
}
#[test]
fn newer_schema_with_index_does_not_change_main_or_wal() {
    let (dir, mut db) = db();
    let key = key();
    full(&mut db, &key, &[track(1)]);
    db.conn.pragma_update(None, "user_version", 99).unwrap();
    let path = dir.path().join("history.db");
    let wal = dir.path().join("history.db-wal");
    let bytes = std::fs::read(&path).unwrap();
    let frames = std::fs::read(&wal).unwrap();
    assert!(HistoryDb::open(&path).is_err());
    assert!(HistoryDb::open_read_only(&path).is_err());
    assert_eq!(bytes, std::fs::read(path).unwrap());
    assert_eq!(frames, std::fs::read(wal).unwrap());
}

#[test]
fn staging_is_bounded_invisible_and_cancelled_or_crashed_generations_are_discarded() {
    let (dir, mut db) = db();
    let k = key();
    full(&mut db, &k, &[track(1)]);
    let before = db.library_summary(&k).unwrap();
    let g = db.library_begin(&k).unwrap();
    db.library_register(&k, g, &sources()).unwrap();
    let mut rich = track(2);
    rich.title = "𝄞".repeat(300);
    rich.album = Some("𝄞".repeat(300));
    rich.artists = vec![
        ArtistRef {
            name: "\u{0001}".repeat(300),
            id: None
        };
        20
    ];
    let row = Prepared::new(&rich).unwrap();
    assert!(row.artists_json.len() <= 4096);
    assert!(row.metadata.artists.len() <= 8);
    assert_eq!(row.metadata.title.chars().count(), 256);
    assert_eq!(row.metadata.album.as_ref().unwrap().chars().count(), 256);
    assert!(
        row.metadata
            .artists
            .iter()
            .all(|a| a.name.chars().count() <= 256)
    );
    assert!(
        db.library_stage(
            &k,
            g,
            &Source::liked(),
            0,
            &vec![row.clone(); CHUNK_ROWS + 1]
        )
        .is_err()
    );
    db.library_stage(&k, g, &Source::liked(), 0, std::slice::from_ref(&row))
        .unwrap();
    assert_eq!(
        db.indexed_tracks(&k, None, 10).unwrap().tracks[0].metadata,
        track(1)
    );
    let mut during = db.library_summary(&k).unwrap().coverage;
    assert!(during.refreshing);
    during.refreshing = false;
    assert_eq!(during, before.coverage);
    db.library_finish(&k, g, false, Some(Reason::Cancelled), 200)
        .unwrap();
    let after = db.library_summary(&k).unwrap();
    assert_eq!(after.coverage, before.coverage);
    assert_eq!(after.last_refresh, before.last_refresh);
    assert!(
        db.library_stage(&k, g, &Source::liked(), 0, std::slice::from_ref(&row))
            .is_err()
    );
    let g = db.library_begin(&k).unwrap();
    db.library_register(&k, g, &sources()).unwrap();
    db.library_stage(&k, g, &Source::liked(), 0, &[row])
        .unwrap();
    drop(db);
    let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    assert_eq!(
        db.conn
            .query_row("SELECT COUNT(*) FROM library_staging", [], |r| r
                .get::<_, u32>(0))
            .unwrap(),
        0
    );
    assert_eq!(db.library_summary(&k).unwrap().coverage, before.coverage);
    assert_eq!(
        db.indexed_tracks(&k, None, 10).unwrap().tracks[0].metadata,
        track(1)
    );
}

#[test]
fn newly_discovered_sources_remain_pending_after_cancellation() {
    let (_dir, mut db) = db();
    full(&mut db, &key(), &[track(1)]);
    let g = db.library_begin(&key()).unwrap();
    db.library_register(
        &key(),
        g,
        &[Source {
            id: "PLnew".into(),
            kind: Kind::Playlist,
            title: "New".into(),
        }],
    )
    .unwrap();
    db.library_finish(&key(), g, false, Some(Reason::Cancelled), 200)
        .unwrap();
    let c = db.library_summary(&key()).unwrap().coverage;
    assert_eq!(c.complete_sources, 3);
    assert_eq!(c.pending, 1);
    assert!(!c.complete);
    assert!(c.source_list_complete);
}

#[test]
fn migration_from_v4_preserves_metadata_memberships_and_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        for sql in &MIGRATIONS[..4] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 4).unwrap();
        conn.execute("INSERT INTO library_tracks VALUES (?1,'00000000001','Synthetic','[]',NULL,NULL,NULL,NULL,100,100)", [&key()]).unwrap();
        conn.execute(
            "INSERT INTO library_refresh VALUES (?1,1,1,NULL,100,100)",
            [&key()],
        )
        .unwrap();
        for s in [Source::liked(), Source::songs()] {
            conn.execute(
                "INSERT INTO library_sources VALUES (?1,?2,?3,?4,'complete',NULL,1,100,1)",
                params![key(), s.id, s.kind.as_str(), s.title],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO library_membership VALUES (?1,?2,'00000000001',0)",
                params![key(), s.id],
            )
            .unwrap();
        }
    }
    let before = HistoryDb::open_read_only(&path)
        .unwrap()
        .indexed_tracks(&key(), None, 10)
        .unwrap();
    let mut db = HistoryDb::open(&path).unwrap();
    let after = db.indexed_tracks(&key(), None, 10).unwrap();
    assert_eq!(before.coverage, after.coverage);
    assert_eq!(before.tracks[0].metadata, after.tracks[0].metadata);
    assert!(after.tracks[0].liked && after.tracks[0].in_library_songs);
    // A later unfinished generation may not GC data just because old statuses were complete.
    let g = db.library_begin(&key()).unwrap();
    db.library_register(&key(), g, &[Source::liked(), Source::songs()])
        .unwrap();
    db.library_finish(&key(), g, true, None, 200).unwrap();
    assert_eq!(
        db.library_summary(&key())
            .unwrap()
            .coverage
            .last_complete_refresh,
        Some(100)
    );
}

fn empty_refresh(db: &mut HistoryDb, list_complete: bool, reason: Option<Reason>) {
    let g = db.library_begin(&key()).unwrap();
    db.library_register(&key(), g, &[Source::liked(), Source::songs()])
        .unwrap();
    for source in [Source::liked(), Source::songs()] {
        db.library_promote(&key(), g, &source, State::Complete, None)
            .unwrap();
    }
    db.library_finish(&key(), g, list_complete, reason, 200)
        .unwrap();
}
fn rows(db: &HistoryDb, table: &str) -> usize {
    db.conn
        .query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE account=?1"),
            [key()],
            |r| r.get::<_, u32>(0),
        )
        .unwrap() as usize
}
fn instrument_cleanup(db: &HistoryDb) {
    db.conn.execute_batch("
        CREATE TEMP TABLE cleanup_counts(members INTEGER, heads INTEGER, payloads INTEGER);
        INSERT INTO cleanup_counts VALUES (0,0,0);
        CREATE TEMP TRIGGER count_members AFTER DELETE ON library_membership BEGIN UPDATE cleanup_counts SET members=members+1; END;
        CREATE TEMP TRIGGER count_heads AFTER DELETE ON library_track_heads BEGIN UPDATE cleanup_counts SET heads=heads+1; END;
        CREATE TEMP TRIGGER count_payloads AFTER DELETE ON library_track_data BEGIN UPDATE cleanup_counts SET payloads=payloads+1; END;
    ").unwrap();
}
fn checked_cleanup(db: &mut HistoryDb) -> usize {
    db.conn
        .execute("UPDATE cleanup_counts SET members=0,heads=0,payloads=0", [])
        .unwrap();
    let progress = db.library_cleanup(&key()).unwrap();
    let (members, heads, payloads): (i64, i64, i64) = db
        .conn
        .query_row("SELECT * FROM cleanup_counts", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert!(members <= CLEANUP_MEMBERSHIPS as i64);
    assert!(heads <= CLEANUP_TRACKS as i64);
    assert!(payloads <= CLEANUP_TRACKS as i64);
    assert!(progress <= CLEANUP_MEMBERSHIPS.max(CLEANUP_TRACKS));
    progress
}
#[test]
fn tombstones_hide_immediately_and_cleanup_resumes_after_reopen() {
    let (dir, mut db) = db();
    full(
        &mut db,
        &key(),
        &(0..MAX_SOURCE_TRACKS).map(track).collect::<Vec<_>>(),
    );
    empty_refresh(&mut db, true, None);
    assert_eq!(rows(&db, "library_membership"), MAX_SOURCE_TRACKS);
    assert_eq!(db.library_sources(&key()).unwrap().len(), 2);
    let page = db.indexed_tracks(&key(), None, 1000).unwrap();
    assert_eq!(page.coverage.sources_total, 2);
    assert!(page.coverage.complete);
    assert!(
        page.tracks
            .iter()
            .all(|t| t.playlists.is_empty() && !t.liked && !t.in_library_songs)
    );
    instrument_cleanup(&db);
    assert_eq!(checked_cleanup(&mut db), CLEANUP_MEMBERSHIPS);
    assert_eq!(rows(&db, "library_sources"), 3);
    drop(db);
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    assert_eq!(
        rows(&db, "library_membership"),
        MAX_SOURCE_TRACKS - CLEANUP_MEMBERSHIPS
    );
    assert_eq!(db.library_sources(&key()).unwrap().len(), 2);
    instrument_cleanup(&db);
    let mut turns = 0;
    while checked_cleanup(&mut db) != 0 {
        turns += 1;
    }
    assert!(turns > 4);
    assert_eq!(rows(&db, "library_membership"), 0);
    assert_eq!(rows(&db, "library_sources"), 2);
    assert_eq!(rows(&db, "library_track_heads"), 0);
    assert_eq!(rows(&db, "library_track_data"), 0);
}
#[test]
fn partial_and_cancelled_lists_do_not_authorise_removal_or_gc() {
    let (_dir, mut db) = db();
    for reason in [Reason::Capped, Reason::Cancelled, Reason::Error] {
        full(&mut db, &key(), &[track(1)]);
        empty_refresh(&mut db, false, Some(reason));
        while db.library_cleanup(&key()).unwrap() != 0 {}
        assert_eq!(rows(&db, "library_sources"), 3);
        assert_eq!(rows(&db, "library_membership"), 1);
        assert_eq!(rows(&db, "library_track_heads"), 1);
        assert_eq!(db.library_sources(&key()).unwrap().len(), 3);
    }
}
#[test]
fn returning_tombstone_is_deleted_before_registration_and_starts_fresh() {
    let (_dir, mut db) = db();
    full(&mut db, &key(), &(0..2001).map(track).collect::<Vec<_>>());
    empty_refresh(&mut db, true, None);
    assert_eq!(db.library_cleanup(&key()).unwrap(), CLEANUP_MEMBERSHIPS);
    let g = db.library_begin(&key()).unwrap();
    assert!(db.library_register(&key(), g, &sources()).is_err());
    while db.library_cleanup(&key()).unwrap() != 0 {}
    db.library_register(&key(), g, &sources()).unwrap();
    let returning = db
        .library_sources(&key())
        .unwrap()
        .into_iter()
        .find(|s| s.id == "PLsynthetic")
        .unwrap();
    assert_eq!(returning.status, "pending");
    assert_eq!(returning.item_count, 0);
    assert_eq!(returning.fetched_at, None);
    db.library_commit(
        &key(),
        g,
        &sources()[2],
        &[track(7000)],
        State::Complete,
        None,
    )
    .unwrap();
    let page = db.indexed_tracks(&key(), Some("00000006999"), 100).unwrap();
    assert_eq!(page.tracks[0].playlists, ["PLsynthetic"]);
    assert_eq!(rows(&db, "library_membership"), 1);
}
#[test]
fn account_membership_cap_preserves_old_source_and_allows_replacement_at_cap() {
    let (_dir, mut db) = db();
    let g = db.library_begin(&key()).unwrap();
    let list = (0..21)
        .map(|i| Source {
            id: format!("PL{i}"),
            kind: Kind::Playlist,
            title: "Synthetic".into(),
        })
        .collect::<Vec<_>>();
    db.library_register(&key(), g, &list).unwrap();
    let batch = (0..MAX_SOURCE_TRACKS).map(track).collect::<Vec<_>>();
    for s in &list[..20] {
        assert_eq!(
            db.library_commit(&key(), g, s, &batch, State::Complete, None)
                .unwrap(),
            State::Complete
        );
        while db.library_cleanup(&key()).unwrap() != 0 {}
    }
    assert_eq!(rows(&db, "library_membership"), MAX_MEMBERSHIPS);
    assert_eq!(
        db.library_commit(&key(), g, &list[0], &batch, State::Complete, None)
            .unwrap(),
        State::Complete
    );
    assert_eq!(
        db.library_commit(&key(), g, &list[20], &[track(6000)], State::Complete, None)
            .unwrap(),
        State::Partial
    );
    assert_eq!(rows(&db, "library_membership"), MAX_MEMBERSHIPS);
    assert_eq!(rows(&db, "library_track_heads"), MAX_SOURCE_TRACKS);
    let capped = db
        .library_sources(&key())
        .unwrap()
        .into_iter()
        .find(|s| s.id == "PL20")
        .unwrap();
    assert_eq!(capped.status, "partial");
    assert_eq!(capped.reason.as_deref(), Some("capped"));
    assert_eq!(capped.item_count, 0);
    // An existing source also keeps its old memberships if the replacement would exceed the cap.
    db.library_commit(&key(), g, &list[0], &batch[..4999], State::Complete, None)
        .unwrap();
    db.library_commit(&key(), g, &list[20], &[track(6000)], State::Complete, None)
        .unwrap();
    assert_eq!(
        db.library_commit(&key(), g, &list[0], &batch, State::Complete, None)
            .unwrap(),
        State::Partial
    );
    assert_eq!(rows(&db, "library_membership"), MAX_MEMBERSHIPS);
    assert_eq!(
        db.library_sources(&key())
            .unwrap()
            .into_iter()
            .find(|s| s.id == "PL0")
            .unwrap()
            .item_count,
        4999
    );
    // Crossing the cap is also rejected when starting strictly below it.
    db.library_commit(&key(), g, &list[0], &batch[..4998], State::Complete, None)
        .unwrap();
    assert_eq!(rows(&db, "library_membership"), MAX_MEMBERSHIPS - 1);
    assert_eq!(
        db.library_commit(&key(), g, &list[0], &batch, State::Complete, None)
            .unwrap(),
        State::Partial
    );
    assert_eq!(rows(&db, "library_membership"), MAX_MEMBERSHIPS - 1);
}

fn legacy_overcap_db() -> (tempfile::TempDir, HistoryDb, Vec<Source>) {
    let (dir, mut db) = db();
    let mut sources = vec![Source::liked(), Source::songs()];
    sources.extend((0..22).map(|i| Source {
        id: format!("PL{i}"),
        kind: Kind::Playlist,
        title: "Synthetic".into(),
    }));
    let g = db.library_begin(&key()).unwrap();
    db.library_register(&key(), g, &sources).unwrap();
    db.library_commit(
        &key(),
        g,
        &sources[0],
        &(0..MAX_SOURCE_TRACKS).map(track).collect::<Vec<_>>(),
        State::Complete,
        None,
    )
    .unwrap();
    let tx = db.conn.transaction().unwrap();
    for source in &sources[2..] {
        tx.execute("INSERT INTO library_membership SELECT account,?2,video_id,position FROM library_membership WHERE account=?1 AND source_id='LM'", params![key(),source.id]).unwrap();
    }
    tx.execute(
        "DELETE FROM library_membership WHERE account=?1 AND source_id='LM'",
        [key()],
    )
    .unwrap();
    tx.execute("UPDATE library_sources SET status='complete',reason=NULL,item_count=CASE WHEN kind='playlist' THEN 5000 ELSE 0 END,fetched_at=100,committed_generation=?2 WHERE account=?1", params![key(),g]).unwrap();
    tx.commit().unwrap();
    db.library_finish(&key(), g, true, None, 100).unwrap();
    // Reproduce the reviewer's persisted schema-5 state, before the account cap existed.
    db.conn
        .execute_batch(
            "DROP TABLE playlist_folders;
DROP TABLE playlist_folder_items;
DROP TABLE playlist_tags;
DROP TABLE playlist_tag_dictionary;
DROP TABLE playlist_saved_filters;
DROP TABLE playlist_snapshot_items;
DROP TABLE playlist_snapshot_metadata;
DROP TABLE playlist_snapshot_gc;
DROP TABLE playlist_snapshots;
DROP TABLE smart_playlists;
DROP VIEW library_tracks;
ALTER TABLE library_track_data DROP COLUMN thumbnail;
CREATE VIEW library_tracks AS SELECT h.account,h.video_id,d.title,d.artists_json,
 d.primary_artist,d.primary_artist_id,d.album,d.album_id,d.duration_s,d.updated_at
 FROM library_track_heads h JOIN library_track_data d ON d.id=h.data_id;
ALTER TABLE library_refresh DROP COLUMN gc_after; PRAGMA user_version=5;",
        )
        .unwrap();
    drop(db);
    let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    assert_eq!(rows(&db, "library_membership"), 110_000);
    (dir, db, sources)
}

#[test]
fn overcap_complete_empty_refresh_recovers_without_disappearing_sources() {
    let (_dir, mut db, sources) = legacy_overcap_db();
    let g = db.library_begin(&key()).unwrap();
    db.library_register(&key(), g, &sources).unwrap();
    for (i, source) in sources.iter().enumerate() {
        assert_eq!(
            db.library_promote(&key(), g, source, State::Complete, None)
                .unwrap(),
            State::Complete
        );
        assert_eq!(
            rows(&db, "library_membership"),
            110_000 - i.saturating_sub(1) * 5000
        );
    }
    db.library_finish(&key(), g, true, None, 200).unwrap();
    while db.library_cleanup(&key()).unwrap() != 0 {}
    assert_eq!(rows(&db, "library_membership"), 0);
    assert_eq!(rows(&db, "library_track_heads"), 0);
    assert_eq!(rows(&db, "library_sources"), sources.len());
    let coverage = db.library_summary(&key()).unwrap().coverage;
    assert!(coverage.complete);
    assert_eq!(coverage.sources_total, sources.len());
    assert_eq!(coverage.last_complete_refresh, Some(200));
}

#[test]
fn overcap_replacements_accept_equal_size_but_reject_growth() {
    let (_dir, mut db, sources) = legacy_overcap_db();
    let g = db.library_begin(&key()).unwrap();
    db.library_register(&key(), g, &sources).unwrap();
    let source = &sources[2];
    let batch = (1..=MAX_SOURCE_TRACKS).map(track).collect::<Vec<_>>();
    assert_eq!(
        db.library_commit(&key(), g, source, &batch, State::Complete, None)
            .unwrap(),
        State::Complete
    );
    assert_eq!(rows(&db, "library_membership"), 110_000);
    let page = db.indexed_tracks(&key(), Some("00000004999"), 1).unwrap();
    assert_eq!(page.tracks[0].playlists, [source.id.as_str()]);
    assert_eq!(
        db.library_commit(&key(), g, source, &batch[..4999], State::Complete, None)
            .unwrap(),
        State::Complete
    );
    assert_eq!(rows(&db, "library_membership"), 109_999);
    assert_eq!(
        db.library_commit(&key(), g, source, &batch, State::Complete, None)
            .unwrap(),
        State::Partial
    );
    assert_eq!(rows(&db, "library_membership"), 109_999);
    let capped = db
        .library_sources(&key())
        .unwrap()
        .into_iter()
        .find(|s| s.id == source.id)
        .unwrap();
    assert_eq!(capped.status, "partial");
    assert_eq!(capped.reason.as_deref(), Some("capped"));
    assert_eq!(capped.item_count, 4999);
    let page = db.indexed_tracks(&key(), Some("00000004999"), 1).unwrap();
    assert!(page.tracks[0].playlists.is_empty());
}
#[test]
fn gc_bounds_scanned_and_deleted_tracks_and_new_refresh_revokes_gc() {
    let (dir, mut db) = db();
    full(&mut db, &key(), &(0..1001).map(track).collect::<Vec<_>>());
    let g = db.library_begin(&key()).unwrap();
    db.library_register(&key(), g, &sources()).unwrap();
    for s in sources() {
        db.library_commit(&key(), g, &s, &[track(0)], State::Complete, None)
            .unwrap();
    }
    db.library_finish(&key(), g, true, None, 200).unwrap();
    instrument_cleanup(&db);
    assert_eq!(checked_cleanup(&mut db), CLEANUP_TRACKS);
    assert_eq!(
        rows(&db, "library_track_heads"),
        1001 - (CLEANUP_TRACKS - 1)
    );
    let cursor: String = db
        .conn
        .query_row(
            "SELECT gc_after FROM library_refresh WHERE account=?1",
            [key()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cursor, track(CLEANUP_TRACKS - 1).video_id);
    drop(db);
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    instrument_cleanup(&db);
    assert_eq!(checked_cleanup(&mut db), CLEANUP_TRACKS);
    assert_eq!(rows(&db, "library_track_heads"), 502);
    db.library_begin(&key()).unwrap();
    while checked_cleanup(&mut db) != 0 {}
    assert_eq!(rows(&db, "library_track_heads"), 502);
}
#[test]
fn delete_scope_includes_tombstones_and_pending_gc() {
    let (_dir, mut db) = db();
    db.resolve(1, &key()).unwrap();
    let b = "b".repeat(64);
    full(&mut db, &b, &[track(9)]);
    full(&mut db, &key(), &[track(1)]);
    empty_refresh(&mut db, true, None);
    assert_eq!(rows(&db, "library_sources"), 3);
    db.delete(Some(1)).unwrap();
    for table in [
        "library_sources",
        "library_membership",
        "library_track_heads",
        "library_track_data",
        "library_refresh",
    ] {
        assert_eq!(rows(&db, table), 0);
    }
    assert_eq!(db.library_cleanup(&key()).unwrap(), 0);
    assert_eq!(db.library_summary(&b).unwrap().tracks, 1);
}
