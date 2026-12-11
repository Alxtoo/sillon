use super::*;

#[test]
fn thumbnail_canonicalisation_is_bounded_and_idempotent() {
    let expanding = format!("https://yt3.ggpht.com/{}", "a".repeat(2020));
    assert!(expanding.len() <= 2048);
    assert!(
        crate::thumbnail::sized_url(&expanding, 256, 256)
            .unwrap()
            .len()
            > 2048
    );
    for raw in [
        "https://evil.example/image".to_owned(),
        format!("https://i.ytimg.com/{}", "a".repeat(2100)),
        expanding,
    ] {
        assert_eq!(thumbnail(Some(&raw)), None);
    }
    for raw in [
        "https://i.ytimg.com/vi/fake/default.jpg",
        "https://yt3.ggpht.com/fake=w32-h32?synthetic=yes",
    ] {
        let canonical = thumbnail(Some(raw));
        assert!(canonical.is_some());
        assert_eq!(thumbnail(canonical.as_deref()), canonical);
    }
}

fn folder(db: &mut HistoryDb, a: &str, name: &str) -> String {
    db.organisation_write(
        a,
        Write::Folder {
            id: None,
            name: name.into(),
        },
        10,
    )
    .unwrap()
}
fn move_to(id: &str, folder: &str) -> Write {
    Write::Move {
        playlist_id: id.into(),
        folder_id: Some(folder.into()),
        title: "Last known".into(),
        thumbnail: Some("https://evil.example/image".into()),
    }
}
#[test]
fn migration_is_additive_isolated_and_history_deletion_preserves_user_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let mut db = HistoryDb::open(&path).unwrap();
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    db.resolve(1, &a).unwrap();
    let id = folder(&mut db, &a, " Workout ");
    let other = folder(&mut db, &a, "Other");
    folder(&mut db, &b, "workout");
    assert!(
        db.organisation_write(
            &a,
            Write::Folder {
                id: None,
                name: "WORKOUT".into()
            },
            0
        )
        .is_err()
    );
    db.organisation_write(&a, move_to("PLfake", &id), 1)
        .unwrap();
    db.organisation_write(&a, move_to("PLfake", &other), 2)
        .unwrap();
    db.organisation_write(
        &a,
        Write::Tags {
            playlist_id: "PLfake".into(),
            tags: vec![" ÉTÉ ".into(), "été".into()],
        },
        0,
    )
    .unwrap();
    db.organisation_write(
        &a,
        Write::Filter {
            id: None,
            name: "Summer".into(),
            text: "Mix".into(),
            tags: vec!["ÉTÉ".into()],
        },
        0,
    )
    .unwrap();
    let before = db.organisation_snapshot(&a).unwrap();
    assert_eq!(before.members.len(), 1);
    assert_eq!(before.members[0].folder_id, other);
    assert_eq!(before.members[0].thumbnail, None);
    assert_eq!(before.tags["PLfake"], vec!["ÉTÉ"]);
    assert_eq!(before.filters[0].tags, vec!["été"]);
    assert!(db.organisation_snapshot(&b).unwrap().members.is_empty());
    assert!(
        db.organisation_write(&b, move_to("PLfake", &id), 0)
            .is_err()
    );
    db.delete(Some(1)).unwrap();
    assert_eq!(db.organisation_snapshot(&a).unwrap(), before);
    db.organisation_write(&a, Write::DeleteFolder(other), 0)
        .unwrap();
    let after = db.organisation_snapshot(&a).unwrap();
    assert!(after.members.is_empty());
    assert_eq!(after.tags, before.tags);
    drop(db);
    assert_eq!(
        HistoryDb::open(&path)
            .unwrap()
            .organisation_snapshot(&a)
            .unwrap(),
        after
    );
}

#[test]
fn upgrade_from_schema_seven_preserves_existing_definitions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let a = "a".repeat(64);
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        for migration in &super::super::MIGRATIONS[..7] {
            conn.execute_batch(migration).unwrap();
        }
        conn.execute(
            "INSERT INTO smart_playlists VALUES (?1,'old','Keep me','{}',0,0)",
            [&a],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 7).unwrap();
    }
    let db = HistoryDb::open(&path).unwrap();
    assert!(db.smart_exists(&a, "old").unwrap());
    assert!(db.organisation_snapshot(&a).unwrap().folders.is_empty());
}
#[test]
fn every_cap_and_validation_rolls_back_without_losing_existing_values() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    let a = "a".repeat(64);
    for account in ["signed-out", "pending:1", "not-a-hash"] {
        assert!(db.organisation_snapshot(account).is_err());
        assert!(
            db.organisation_write(account, Write::DeleteFolder("x".into()), 0)
                .is_err()
        );
    }
    for bad in ["".into(), " ".into(), "x".repeat(61), "a\nb".into()] {
        assert!(
            db.organisation_write(
                &a,
                Write::Folder {
                    id: None,
                    name: bad
                },
                0
            )
            .is_err()
        );
    }
    let id = folder(&mut db, &a, &"é".repeat(60));
    for i in 1..MAX_FOLDERS {
        folder(&mut db, &a, &format!("Folder {i}"));
    }
    assert!(
        db.organisation_write(
            &a,
            Write::Folder {
                id: None,
                name: "Overflow".into()
            },
            0
        )
        .is_err()
    );
    for i in 0..MAX_ITEMS {
        db.organisation_write(&a, move_to(&format!("PL{i}"), &id), 0)
            .unwrap();
    }
    assert!(
        db.organisation_write(&a, move_to("overflow", &id), 0)
            .is_err()
    );
    db.organisation_write(&a, move_to("PL0", &id), 1).unwrap();
    assert!(db.organisation_write(&a, move_to("", &id), 0).is_err());
    for bad in [vec!["".into()], vec!["é".repeat(31)], vec!["a".into(); 21]] {
        assert!(
            db.organisation_write(
                &a,
                Write::Tags {
                    playlist_id: "PL0".into(),
                    tags: bad
                },
                0
            )
            .is_err()
        );
    }
    for i in 0..15 {
        db.organisation_write(
            &a,
            Write::Tags {
                playlist_id: format!("PL{i}"),
                tags: (0..20).map(|j| format!("tag-{}", i * 20 + j)).collect(),
            },
            0,
        )
        .unwrap();
    }
    assert!(
        db.organisation_write(
            &a,
            Write::Tags {
                playlist_id: "PL15".into(),
                tags: vec!["overflow".into()]
            },
            0
        )
        .is_err()
    );
    assert!(
        !db.organisation_snapshot(&a)
            .unwrap()
            .tags
            .contains_key("PL15")
    );
    for i in 0..MAX_FILTERS {
        db.organisation_write(
            &a,
            Write::Filter {
                id: None,
                name: format!("Filter {i}"),
                text: "é".repeat(200),
                tags: vec![],
            },
            0,
        )
        .unwrap();
    }
    assert!(
        db.organisation_write(
            &a,
            Write::Filter {
                id: None,
                name: "Overflow".into(),
                text: "".into(),
                tags: vec![]
            },
            0
        )
        .is_err()
    );
    let saved = db.organisation_snapshot(&a).unwrap().filters[0].id.clone();
    for (name, text) in [
        ("".into(), "".into()),
        ("x".repeat(41), "".into()),
        ("Fine".into(), "é".repeat(201)),
    ] {
        assert!(
            db.organisation_write(
                &a,
                Write::Filter {
                    id: Some(saved.clone()),
                    name,
                    text,
                    tags: vec![]
                },
                0
            )
            .is_err()
        );
    }
}
#[test]
fn rename_pin_reorder_refresh_filter_crud_and_bounded_turns() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    let a = "a".repeat(64);
    let first = folder(&mut db, &a, "One");
    let second = folder(&mut db, &a, "Two");
    db.organisation_write(
        &a,
        Write::Reorder {
            id: second.clone(),
            down: false,
        },
        0,
    )
    .unwrap();
    assert_eq!(db.organisation_snapshot(&a).unwrap().folders[0].id, second);
    db.organisation_write(
        &a,
        Write::Pin {
            id: first.clone(),
            pinned: true,
        },
        0,
    )
    .unwrap();
    db.organisation_write(
        &a,
        Write::Folder {
            id: Some(first.clone()),
            name: "Renamed".into(),
        },
        0,
    )
    .unwrap();
    assert_eq!(
        db.organisation_snapshot(&a).unwrap().folders[0].name,
        "Renamed"
    );
    db.organisation_write(&a, move_to("PLfake", &first), 0)
        .unwrap();
    let member = Member {
        playlist_id: "PLfake".into(),
        folder_id: first,
        title: "Fresh title".into(),
        thumbnail: Some("https://i.ytimg.com/vi/fake/default.jpg".into()),
    };
    assert!(
        db.organisation_write(
            &a,
            Write::Refresh(vec![member.clone(); REFRESH_BATCH + 1]),
            0
        )
        .is_err()
    );
    db.organisation_write(&a, Write::Refresh(vec![member; REFRESH_BATCH]), 1)
        .unwrap();
    assert_eq!(
        db.organisation_snapshot(&a).unwrap().members[0].title,
        "Fresh title"
    );
    assert!(
        db.organisation_snapshot(&a).unwrap().members[0]
            .thumbnail
            .is_some()
    );
    db.organisation_write(
        &a,
        Write::Move {
            playlist_id: "PLfake".into(),
            folder_id: None,
            title: "".into(),
            thumbnail: None,
        },
        0,
    )
    .unwrap();
    assert!(db.organisation_snapshot(&a).unwrap().members.is_empty());
    let id = db
        .organisation_write(
            &a,
            Write::Filter {
                id: None,
                name: "One".into(),
                text: "mix".into(),
                tags: vec![],
            },
            0,
        )
        .unwrap();
    db.organisation_write(
        &a,
        Write::Filter {
            id: Some(id.clone()),
            name: "Two".into(),
            text: "MIX".into(),
            tags: vec![],
        },
        0,
    )
    .unwrap();
    assert_eq!(db.organisation_snapshot(&a).unwrap().filters[0].name, "Two");
    db.organisation_write(&a, Write::DeleteFilter(id), 0)
        .unwrap();
    assert!(db.organisation_snapshot(&a).unwrap().filters.is_empty());
}
#[test]
fn too_new_is_untouched_and_corruption_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let db = HistoryDb::open(&path).unwrap();
        db.conn
            .pragma_update(
                None,
                "user_version",
                super::super::MIGRATIONS.len() as i64 + 1,
            )
            .unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    assert!(HistoryDb::open(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let corrupt = dir.path().join("corrupt.db");
    std::fs::write(&corrupt, b"synthetic corrupt fixture").unwrap();
    let db = HistoryDb::open(&corrupt).unwrap();
    assert!(
        db.organisation_snapshot(&"a".repeat(64))
            .unwrap()
            .folders
            .is_empty()
    );
    assert!(
        std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .any(|e| std::fs::read(e.path()).is_ok_and(|v| v == b"synthetic corrupt fixture"))
    );
}

#[test]
#[cfg(not(debug_assertions))]
#[ignore = "release-only high-cardinality latency probe"]
fn organisation_writer_latency_release() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
    let a = "a".repeat(64);
    let folder = folder(&mut db, &a, "Full folder");
    {
        let tx = db.conn.transaction().unwrap();
        for i in 0..MAX_DISTINCT_TAGS {
            tx.execute(
                "INSERT INTO playlist_tag_dictionary VALUES (?1,?2,?2)",
                params![a, format!("tag-{i}")],
            )
            .unwrap();
        }
        for i in 0..MAX_ITEMS {
            tx.execute(
                "INSERT INTO playlist_folder_items VALUES (?1,?2,?3,'Synthetic',NULL,0)",
                params![a, format!("PL{i}"), folder],
            )
            .unwrap();
            for j in 0..MAX_TAGS {
                let tag = format!("tag-{}", (i * 20 + j) % MAX_DISTINCT_TAGS);
                tx.execute(
                    "INSERT INTO playlist_tags VALUES (?1,?2,?3,?3)",
                    params![a, format!("PL{i}"), tag],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let begin = std::time::Instant::now();
    db.organisation_write(
        &a,
        Write::Tags {
            playlist_id: "PL0".into(),
            tags: vec!["tag-1".into()],
        },
        1,
    )
    .unwrap();
    let tags = begin.elapsed();
    let begin = std::time::Instant::now();
    db.organisation_write(
        &a,
        Write::Refresh(
            (0..REFRESH_BATCH)
                .map(|i| Member {
                    playlist_id: format!("PL{i}"),
                    folder_id: folder.clone(),
                    title: "Changed".into(),
                    thumbnail: None,
                })
                .collect(),
        ),
        1,
    )
    .unwrap();
    let refresh = begin.elapsed();
    let begin = std::time::Instant::now();
    db.organisation_write(&a, Write::DeleteFolder(folder), 1)
        .unwrap();
    let delete = begin.elapsed();
    eprintln!(
        "2,000 members / 40,000 tag rows: tags={tags:?}, refresh={refresh:?}, delete={delete:?}"
    );
    for duration in [tags, refresh, delete] {
        assert!(duration < std::time::Duration::from_millis(250));
    }
}
