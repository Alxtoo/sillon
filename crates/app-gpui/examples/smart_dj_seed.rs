//! Offline Smart/DJ fixture; fresh phase-owned profiles only.
use ytm_core::{
    history::{
        HistoryDb,
        library::{Kind, Metadata, Source, State},
        organisation::Write,
    },
    models::{ArtistRef, Track},
    smart::{Condition, Group, Mode, Node, SmartPlaylist},
};

fn main() -> anyhow::Result<()> {
    let profile = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("profile required"))?,
    )
    .canonicalize()?;
    let native = std::path::PathBuf::from(std::env::var("SILLON_NATIVE_ROOT")?);
    anyhow::ensure!(
        ["p11.5e", "p11.5f", "p11.5g"]
            .iter()
            .filter_map(|phase| std::fs::canonicalize(native.join(phase).join("profiles")).ok())
            .any(|root| profile != root && profile.starts_with(root)),
        "synthetic profile only"
    );
    let file = profile.join("data/history.db");
    anyhow::ensure!(!file.exists(), "fresh profile required");
    std::fs::create_dir_all(profile.join("data"))?;
    let mut db = HistoryDb::open(&file)?;
    let account = ytm_app_runtime::listening_history::account_key("p115Synthetic||");
    db.resolve(113, &account)?;
    let now = 1794096000;
    let mut tracks: Vec<_> = (0..80)
        .map(|i| {
            Metadata::from_track(&Track {
                video_id: format!("p11{i:08}"),
                title: format!("Fixture track {i}"),
                artists: vec![ArtistRef {
                    name: format!("Synthetic artist {}", i % 20),
                    id: None,
                }],
                album: None,
                duration_s: Some(60),
                thumbnail: None,
            })
            .unwrap()
        })
        .collect();
    // The inclusive artist OR in the playlist preview must retain this collaboration.
    tracks[61].artists.push(ArtistRef {
        name: "Energy".into(),
        id: None,
    });
    let sources = [
        Source::liked(),
        Source::songs(),
        Source {
            id: "PLfixture".into(),
            kind: Kind::Playlist,
            title: "Fixture playlist".into(),
        },
    ];
    let generation = db.library_begin(&account)?;
    db.library_register(&account, generation, &sources)?;
    for source in &sources {
        db.library_commit(&account, generation, source, &tracks, State::Complete, None)?;
    }
    db.library_finish(&account, generation, true, None, now)?;
    db.organisation_write(
        &account,
        Write::Tags {
            playlist_id: "PLfixture".into(),
            tags: vec!["Calm".into(), "Evening".into()],
        },
        now,
    )?;
    let flat = SmartPlaylist {
        name: "Flat fixture".into(),
        root: Group {
            mode: Mode::All,
            items: vec![Node::Condition(Condition::Liked { value: true })],
        },
        limit: Some(30),
        ..Default::default()
    };
    let nested = SmartPlaylist {
        name: "Nested fixture".into(),
        root: Group {
            mode: Mode::Any,
            items: vec![Node::Group(flat.root.clone())],
        },
        ..flat.clone()
    };
    for rules in [&flat, &nested] {
        db.smart_save(&account, None, rules, now)?;
    }
    println!("Seeded 80 synthetic indexed tracks, tags, flat and nested definitions");
    Ok(())
}
