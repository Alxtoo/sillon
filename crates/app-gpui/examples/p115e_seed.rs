//! Offline P11.5e nested-editor fixture; fresh phase-owned profiles only. Also writes the rules
//! the native scenario's edits must produce, serialized exactly as the store does.
use ytm_core::{
    history::{
        HistoryDb,
        library::{Kind, Metadata, Source, State},
    },
    models::{ArtistRef, Track},
    smart::*,
};

fn condition(c: Condition) -> Node {
    Node::Condition(c)
}
fn group(mode: Mode, items: Vec<Node>) -> Node {
    Node::Group(Group { mode, items })
}
fn root(node: Node) -> Group {
    match node {
        Node::Group(g) => g,
        Node::Condition(_) => unreachable!(),
    }
}
fn artist(text: &str) -> Node {
    condition(Condition::Artist {
        op: ArtistOp::Contains,
        text: text.into(),
    })
}
const LIKED: Condition = Condition::Liked { value: true };

fn main() -> anyhow::Result<()> {
    let profile = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("profile required"))?,
    )
    .canonicalize()?;
    let root_dir = std::path::Path::new(&std::env::var("SILLON_NATIVE_ROOT")?)
        .join("p11.5e/profiles")
        .canonicalize()?;
    anyhow::ensure!(
        profile != root_dir && profile.starts_with(root_dir),
        "synthetic profile only"
    );
    let file = profile.join("data/history.db");
    anyhow::ensure!(!file.exists(), "fresh profile required");
    std::fs::create_dir_all(profile.join("data"))?;
    let mut db = HistoryDb::open(&file)?;
    let account = ytm_app_runtime::listening_history::account_key("p115Synthetic||");
    db.resolve(113, &account)?;
    let now = 1794096000;
    let tracks: Vec<_> = (0..80)
        .map(|i| {
            Metadata::from_track(&Track {
                video_id: format!("p11{i:08}"),
                title: format!("Fixture track {i}"),
                artists: vec![ArtistRef {
                    name: format!("Synthetic artist {}", i % 20),
                    id: None,
                }],
                album: None,
                duration_s: Some(60 + (i % 5) * 45),
                thumbnail: None,
            })
            .unwrap()
        })
        .collect();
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
    let in_playlist = Condition::InPlaylist {
        playlist_id: "PLfixture".into(),
        negate: false,
    };
    let plays = Condition::Plays {
        op: PlaysOp::AtMost,
        n: 5,
    };
    // Depth 3: All [liked, Any [artist 1, All [duration < 2:00, plays <= 5]], in playlist].
    let nested = SmartPlaylist {
        name: "Nested fixture".into(),
        root: root(group(
            Mode::All,
            vec![
                condition(LIKED),
                group(
                    Mode::Any,
                    vec![
                        artist("artist 1"),
                        group(
                            Mode::All,
                            vec![
                                condition(Condition::Duration {
                                    op: DurationOp::ShorterThan,
                                    seconds: 120,
                                }),
                                condition(plays.clone()),
                            ],
                        ),
                    ],
                ),
                condition(in_playlist.clone()),
            ],
        )),
        sort: Sort::TitleAz,
        limit: Some(40),
        ..Default::default()
    };
    let flat = SmartPlaylist {
        name: "Flat fixture".into(),
        root: root(group(
            Mode::All,
            vec![
                condition(LIKED),
                condition(Condition::Title {
                    op: TitleOp::Contains,
                    text: "track".into(),
                }),
            ],
        )),
        sort: Sort::MostPlayed,
        limit: Some(30),
        ..Default::default()
    };
    // 50 conditions: every Add condition is disabled.
    let conditions = SmartPlaylist {
        name: "Conditions fixture".into(),
        root: root(group(
            Mode::All,
            vec![
                group(
                    Mode::Any,
                    (0..25).map(|i| artist(&format!("artist {i}"))).collect(),
                ),
                group(
                    Mode::Any,
                    (0..25)
                        .map(|i| {
                            condition(Condition::Title {
                                op: TitleOp::Contains,
                                text: format!("track {i}"),
                            })
                        })
                        .collect(),
                ),
            ],
        )),
        ..Default::default()
    };
    // 50 items in the top-level group: adding there is disabled for that reason.
    let items = SmartPlaylist {
        name: "Items fixture".into(),
        root: root(group(
            Mode::All,
            (0..MAX_GROUP_ITEMS)
                .map(|_| group(Mode::All, vec![]))
                .collect(),
        )),
        ..Default::default()
    };
    let empty_any = SmartPlaylist {
        name: "Empty Any fixture".into(),
        root: root(group(
            Mode::All,
            vec![condition(LIKED), group(Mode::Any, vec![])],
        )),
        ..Default::default()
    };
    for rules in [&nested, &flat, &conditions, &items, &empty_any] {
        db.smart_save(&account, None, rules, now)?;
    }
    // The nested definition after the scenario's edits: add a group to group 1, add a condition
    // to group 2, switch group 2 to All of, move "in playlist" into group 4, remove the duration
    // condition, and set group 2's artist to "artist 2".
    let edited = SmartPlaylist {
        root: root(group(
            Mode::All,
            vec![
                condition(LIKED),
                group(
                    Mode::All,
                    vec![
                        artist("artist 2"),
                        group(Mode::All, vec![condition(plays)]),
                        condition(LIKED),
                    ],
                ),
                group(Mode::Any, vec![condition(in_playlist), condition(LIKED)]),
            ],
        )),
        ..nested.clone()
    };
    std::fs::write(
        profile.join("p115e-expected-nested.json"),
        serde_json::to_string(&edited.normalized()?)?,
    )?;
    println!("Seeded 80 synthetic indexed tracks and five smart definitions");
    Ok(())
}
