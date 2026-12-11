//! Offline organisation fixture. Only fresh phase-owned synthetic profiles.
use ytm_core::history::{HistoryDb, organisation::Write};

fn main() -> anyhow::Result<()> {
    let profile = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("profile required"))?,
    )
    .canonicalize()?;
    let root = std::path::Path::new(&std::env::var("SILLON_NATIVE_ROOT")?)
        .join("p11.5e/profiles")
        .canonicalize()?;
    anyhow::ensure!(
        profile != root && profile.starts_with(root),
        "synthetic profile only"
    );
    let file = profile.join("data/history.db");
    anyhow::ensure!(!file.exists(), "fresh profile required");
    std::fs::create_dir_all(profile.join("data"))?;
    let mut db = HistoryDb::open(&file)?;
    let account = ytm_app_runtime::listening_history::account_key("p115Synthetic||");
    db.resolve(113, &account)?;
    let now = 1794052800;
    let folder = db.organisation_write(
        &account,
        Write::Folder {
            id: None,
            name: "Night collection".into(),
        },
        now,
    )?;
    db.organisation_write(
        &account,
        Write::Pin {
            id: folder.clone(),
            pinned: true,
        },
        now,
    )?;
    db.organisation_write(
        &account,
        Write::Folder {
            id: None,
            name: "Empty local folder".into(),
        },
        now,
    )?;
    for (i, id) in ["PLlarge", "PLmissing1", "PLmissing2", "PLmissing3"]
        .iter()
        .enumerate()
    {
        db.organisation_write(
            &account,
            Write::Move {
                playlist_id: (*id).into(),
                folder_id: Some(folder.clone()),
                title: if i == 0 {
                    "Fixture large playlist".into()
                } else {
                    format!("Archived playlist {i}")
                },
                thumbnail: Some(format!("https://i.ytimg.com/vi/p113album{i}/default.jpg")),
            },
            now,
        )?;
    }
    db.organisation_write(
        &account,
        Write::Tags {
            playlist_id: "PLfixture".into(),
            tags: vec!["Calm".into(), "Evening".into()],
        },
        now,
    )?;
    db.organisation_write(
        &account,
        Write::Filter {
            id: None,
            name: "Evening picks".into(),
            text: "Fixture".into(),
            tags: vec!["calm".into()],
        },
        now,
    )?;
    let snapshot = db.organisation_snapshot(&account)?;
    assert_eq!(snapshot.folders.len(), 2);
    assert_eq!(snapshot.members.len(), 4);
    assert_eq!(snapshot.filters.len(), 1);
    assert!(
        snapshot
            .folders
            .iter()
            .any(|f| f.pinned && f.name == "Night collection")
    );
    println!("Synthetic folders, four members, tags and saved filter seeded");
    Ok(())
}
