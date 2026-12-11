use super::*;
use crate::history::{MIGRATIONS, Outcome, Play, Source};
fn setup() -> (tempfile::TempDir, HistoryDb, String) {
    let dir = tempfile::tempdir().unwrap();
    let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    (dir, db, "a".repeat(64))
}
#[test]
fn migration_crud_isolation_invalid_load_and_history_delete() {
    let (_dir, mut db, a) = setup();
    let b = "b".repeat(64);
    db.resolve(1, &a).unwrap();
    let r = SmartPlaylist::default();
    let id = db.smart_save(&a, None, &r, 1).unwrap();
    assert!(db.smart_list(&b).unwrap().is_empty());
    assert!(db.smart_save(&b, Some(&id), &r, 2).is_err());
    db.smart_delete(&b, &id).unwrap();
    assert!(db.smart_exists(&a, &id).unwrap());
    db.conn
        .execute(
            "UPDATE smart_playlists SET rules_json='invalid' WHERE account=?1",
            [&a],
        )
        .unwrap();
    assert!(db.smart_list(&a).unwrap()[0].rules.is_err());
    db.smart_save(&a, Some(&id), &r, 3).unwrap();
    db.delete(Some(1)).unwrap();
    assert!(db.smart_exists(&a, &id).unwrap());
    db.smart_delete(&a, &id).unwrap();
    assert!(db.smart_list(&a).unwrap().is_empty());
    for _ in 0..100 {
        db.smart_save(&a, None, &r, 1).unwrap();
    }
    assert!(db.smart_save(&a, None, &r, 1).is_err());
    assert!(db.smart_save("pending:1", None, &r, 1).is_err());
    assert!(db.smart_list("signed-out").is_err());
}
#[test]
fn migration_from_six_preserves_metadata_and_thumbnails_are_sanitized() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        for sql in &MIGRATIONS[..6] {
            c.execute_batch(sql).unwrap();
        }
        c.pragma_update(None, "user_version", 6).unwrap();
    }
    let mut db = HistoryDb::open(&path).unwrap();
    let a = "a".repeat(64);
    let g = db.library_begin(&a).unwrap();
    let source = library::Source::liked();
    db.library_register(&a, g, std::slice::from_ref(&source))
        .unwrap();
    for (url, valid) in [
        ("https://evil.test/a", false),
        ("https://i.ytimg.com/vi/00000000001/default.jpg", true),
    ] {
        let track = crate::models::Track {
            video_id: "00000000001".into(),
            title: "test".into(),
            artists: vec![],
            album: None,
            duration_s: Some(90),
            thumbnail: Some(url.into()),
        };
        let metadata = Metadata::from_track(&track).unwrap();
        db.library_commit(&a, g, &source, &[metadata], library::State::Complete, None)
            .unwrap();
        assert_eq!(
            db.indexed_tracks(&a, None, 10).unwrap().tracks[0]
                .metadata
                .thumbnail
                .is_some(),
            valid
        );
    }
}
#[test]
fn grouped_stats_use_all_outcomes_and_isolate_accounts() {
    let (dir, mut db, a) = setup();
    db.resolve(1, &a).unwrap();
    let b = "b".repeat(64);
    db.resolve(2, &b).unwrap();
    let track = crate::models::Track {
        video_id: "00000000001".into(),
        title: "test".into(),
        artists: vec![],
        album: None,
        duration_s: Some(90),
        thumbnail: None,
    };
    let source = library::Source::liked();
    for account in [&a, &b] {
        let g = db.library_begin(account).unwrap();
        db.library_register(account, g, std::slice::from_ref(&source))
            .unwrap();
        db.library_commit(
            account,
            g,
            &source,
            &[Metadata::from_track(&track).unwrap()],
            library::State::Complete,
            None,
        )
        .unwrap();
    }
    let mut expected = Stats::default();
    let mut now = 0;
    for outcome in [
        Outcome::Completed,
        Outcome::Skipped,
        Outcome::InProgress,
        Outcome::Error,
        Outcome::Interrupted,
        Outcome::Stopped,
    ] {
        for seconds in [29.999, 30., 30.001] {
            now += 1;
            let mut p = Play::start(&track, false, now);
            p.outcome = outcome;
            p.played_s = seconds;
            p.source = Source::Queue;
            db.insert(Some(1), &p).unwrap();
            expected.record(outcome, seconds, now);
        }
    }
    for started in 100..103 {
        let mut p = Play::start(&track, false, started);
        p.outcome = Outcome::Completed;
        db.insert(Some(2), &p).unwrap();
    }
    for started in 103..105 {
        let mut p = Play::start(&track, false, started);
        p.outcome = Outcome::Skipped;
        p.played_s = 29.999;
        db.insert(Some(2), &p).unwrap();
    }
    let reader = HistoryDb::open_read_only(&dir.path().join("history.db")).unwrap();
    let snapshot = reader.smart_snapshot(&a, false).unwrap();
    assert_eq!(snapshot.stats[&track.video_id], expected);
    assert_eq!(snapshot.quality.recording_since, Some(1));
    assert!(!snapshot.quality.history_enabled);
    let other = reader.smart_snapshot(&b, true).unwrap();
    assert_eq!(
        other.stats[&track.video_id],
        Stats {
            plays: 3,
            skips: 2,
            last_played: Some(102),
        }
    );
    assert_eq!(other.quality.recording_since, Some(100));
}

#[test]
fn account_play_presence_includes_unindexed_tracks_and_is_scope_isolated() {
    let (_dir, mut db, a) = setup();
    db.resolve(1, &a).unwrap();
    assert!(!db.smart_snapshot(&a, true).unwrap().has_plays);
    let track = crate::models::Track {
        video_id: "00000000001".into(),
        title: "Synthetic".into(),
        artists: vec![],
        album: None,
        duration_s: Some(90),
        thumbnail: None,
    };
    let mut play = Play::start(&track, false, 1);
    play.outcome = Outcome::Skipped;
    play.played_s = 1.;
    db.insert(Some(1), &play).unwrap();
    assert!(!db.smart_snapshot(&a, true).unwrap().has_plays);
    play.outcome = Outcome::Completed;
    play.started_at = 2;
    db.insert(Some(1), &play).unwrap();
    let snapshot = db.smart_snapshot(&a, true).unwrap();
    assert!(snapshot.tracks.is_empty() && snapshot.stats.is_empty());
    assert!(snapshot.has_plays);
    assert!(!db.smart_snapshot(&"b".repeat(64), true).unwrap().has_plays);
}
