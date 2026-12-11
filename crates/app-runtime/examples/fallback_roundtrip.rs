//! P11.7a cross-build harness for synthetic profiles laid out by `AppPaths::under(root)`.
//!
//! `seed <root>` writes every persisted format with non-default values (fresh root only).
//! `rewrite <root>` reads and rewrites each format with this build's own code, as a frontend does.
//! `dump <root>` prints config, the decrypted sessions and the queue as JSON (SQLite rows are
//! dumped by `tools/fallback-roundtrip.py`, which also drives the builds and diffs the dumps).
//!
//! The source compiles unchanged at Slint f7e0f81 when `ytm_app_runtime` is replaced by `ytm_app`
//! (the harness copies it there); nothing else differs in the APIs it uses.
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use ytm_app_runtime as runtime;
use ytm_core::{
    db::{Db, QueuedScrobble},
    history::{
        HistoryDb, Outcome, Play,
        library::{Kind, Metadata, Source, State},
        organisation::Write,
        snapshots::{self, Begin, CAPTURE_ROWS, Prepared},
    },
    models::{AlbumRef, ArtistRef, Track},
    paths::AppPaths,
    session::{Cookie, CookieJar, SessionStore},
    smart::*,
};
use ytm_integrations::lastfm::session::{LastfmSession, SessionFile};

/// Fixed so a rewrite with the same clock leaves timestamps unchanged.
const NOW: i64 = 1_794_096_000;
const SESSION: u64 = 117;
pub const EXTENSION: &str = "p117-fixture";

fn account() -> String {
    runtime::listening_history::account_key("p117Synthetic||")
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, root, env) = match args.as_slice() {
        [command, root] => (command, root, false),
        [command, root, flag] if flag == "--env" => (command, root, true),
        _ => bail!("usage: fallback_roundtrip seed|rewrite|dump <synthetic root> [--env]"),
    };
    let paths = if env {
        env_paths(Path::new(root))?
    } else {
        AppPaths::under(&synthetic_root(Path::new(root))?)
    };
    match command.as_str() {
        "seed" => seed(&paths),
        "rewrite" => rewrite(&paths),
        "dump" => {
            println!("{}", serde_json::to_string_pretty(&dump(&paths)?)?);
            Ok(())
        }
        _ => bail!("unknown command {command}"),
    }
}

/// Refuse the live profile, wherever APPDATA and LOCALAPPDATA point.
fn synthetic_root(root: &Path) -> anyhow::Result<PathBuf> {
    ensure!(root.is_absolute(), "absolute root required");
    std::fs::create_dir_all(root)?;
    let root = root.canonicalize()?;
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let live = PathBuf::from(base).join("ytm-revamped");
            let live = live.canonicalize().unwrap_or(live);
            ensure!(
                !root.starts_with(&live) && !live.starts_with(&root),
                "refusing a root that overlaps the live profile"
            );
        }
    }
    Ok(root)
}

/// `--env`: the `AppPaths::from_env` layout f7e0f81 uses (it has no `--profile`). Both variables
/// must point inside `root`, and `root` must be outside the user's own AppData.
fn env_paths(root: &Path) -> anyhow::Result<AppPaths> {
    ensure!(
        root.is_absolute() && root.is_dir(),
        "existing absolute root required"
    );
    let root = root.canonicalize()?;
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let own = PathBuf::from(home).join("AppData");
        let own = own.canonicalize().unwrap_or(own);
        ensure!(
            !root.starts_with(&own),
            "refusing a root inside the user's AppData"
        );
    }
    let paths = AppPaths::from_env()?;
    for dir in [&paths.config_dir, &paths.data_dir] {
        let parent = dir.parent().context("profile parent")?;
        std::fs::create_dir_all(parent)?;
        ensure!(
            parent.canonicalize()?.starts_with(&root),
            "APPDATA and LOCALAPPDATA must be inside the synthetic root"
        );
    }
    Ok(paths)
}

fn track(i: usize) -> Track {
    Track {
        video_id: format!("p117{i:07}"),
        title: format!("Fallback track {i}"),
        artists: vec![ArtistRef {
            name: format!("Synthetic artist {}", i % 4),
            id: Some(format!("UCp117artist{}", i % 4)),
        }],
        album: Some(AlbumRef {
            name: "Fallback album".into(),
            id: Some("MPREp117album".into()),
        }),
        duration_s: Some(60 + (i % 3) as u32 * 30),
        thumbnail: Some(format!("https://i.ytimg.com/vi/p117{i:07}/default.jpg")),
    }
}

// Field-by-field edits keep the source building at f7e0f81, where the AI settings type has another path.
#[allow(clippy::field_reassign_with_default)]
fn settings() -> runtime::settings::Settings {
    use runtime::settings::*;
    let mut s = Settings::default();
    s.audio_device = Some("Synthetic device".into());
    s.mini_player.keep_on_top = false;
    s.mini_player.last_mini = false;
    s.mini_player.position = Some(runtime::mini_player::Position {
        x: 37.5,
        y: 250.0,
        monitor: r"\\.\DISPLAY117".into(),
    });
    s.volume = 4.0;
    s.shortcuts
        .bindings
        .insert("mute".into(), "Ctrl+Alt+Shift+F9".into());
    s.shortcuts
        .bindings
        .insert("now_playing".into(), "Ctrl+Shift+N".into());
    // Global shortcuts stay off in synthetic profiles; the chosen action is still persisted.
    s.shortcuts.global_enabled = false;
    s.shortcuts.global_actions.insert("mute".into());
    s.normalization = false;
    s.audio_studio.enabled = true;
    s.audio_studio.preamp = -1.5;
    s.audio_studio.bands = [1., 0.5, 0., -0.5, -1., 0., 1.5, 2., 0., -2.];
    s.audio_studio.prevent_clipping = false;
    s.audio_studio.selected_preset = "P117 preset".into();
    s.audio_studio.user_presets = vec![ytm_player::studio::Preset {
        name: "P117 preset".into(),
        preamp: -1.5,
        bands: [1., 0.5, 0., -0.5, -1., 0., 1.5, 2., 0., -2.],
    }];
    s.listening_history = true;
    s.dj.discovery = 3;
    s.dj.second_half_discovery = Some(1);
    s.dj.spacing = 8;
    s.dj.skipped = ytm_core::dj::Skipped::Exclude;
    s.dj.prefer_liked = false;
    s.dj.preferred_tags = vec!["calm".into()];
    s.dj.tag_pool = true;
    s.dj.pool_tags = vec!["evening".into()];
    s.dj_prompts.enabled = true;
    s.dj_prompts.base_url = "http://127.0.0.1:9/v1".into();
    s.dj_prompts.model = "synthetic-model".into();
    s.dj_prompts.send_tag_names = true;
    s.dj_prompts.api_key = "sk-synthetic-p117".into();
    s.dj_sources.insert(account(), "smart-source".into());
    s.shuffle_mode = ytm_player::ShuffleMode::Discovery;
    s.pinned = vec![
        Pinned {
            id: "PLp117fixture".into(),
            title: "Fallback playlist".into(),
            thumbnail: Some("https://i.ytimg.com/vi/p117pin/default.jpg".into()),
        },
        Pinned {
            id: "PLp117second".into(),
            title: "Second pin".into(),
            thumbnail: None,
        },
    ];
    s.appearance.theme = "obsidian".into();
    s.appearance.accent = "#3a7bd5".into();
    s.appearance.accent_source = AccentSource::Artwork;
    s.appearance.density = Density::Compact;
    s.appearance.radius = Radius::Round;
    s.appearance.text_scale = 110;
    s.appearance.motion = Motion::Reduced;
    s.integrations.media_controls = false;
    s.integrations.tray = false;
    s.integrations.close_to_tray = false;
    s.integrations.discord.enabled = false;
    s.integrations.discord.app_id = "11711711711711711".into();
    s.integrations.discord.when_paused = WhenPaused::Paused;
    s.integrations.lastfm.enabled = false;
    s.integrations.lastfm.api_key = "0123456789abcdef0123456789abcdef".into();
    s.integrations.lastfm.api_secret = "fedcba9876543210fedcba9876543210".into();
    s.extensions.insert(
        EXTENSION.into(),
        ytm_extensions::manifest::Consent {
            enabled: true,
            capabilities: [ytm_extensions::manifest::Capability::Track].into(),
        },
    );
    s
}

fn group(mode: Mode, items: Vec<Node>) -> Group {
    Group { mode, items }
}

fn rules() -> [SmartPlaylist; 2] {
    let liked = Node::Condition(Condition::Liked { value: true });
    let flat = SmartPlaylist {
        name: "Flat fallback".into(),
        root: group(
            Mode::All,
            vec![
                liked.clone(),
                Node::Condition(Condition::Title {
                    op: TitleOp::Contains,
                    text: "track".into(),
                }),
            ],
        ),
        sort: Sort::MostPlayed,
        limit: Some(30),
        ..Default::default()
    };
    // Depth 3 with an empty Any, which the flat Slint editor never produces.
    let nested = SmartPlaylist {
        name: "Nested fallback".into(),
        root: group(
            Mode::All,
            vec![
                liked,
                Node::Group(group(
                    Mode::Any,
                    vec![
                        Node::Condition(Condition::Artist {
                            op: ArtistOp::Contains,
                            text: "artist 1".into(),
                        }),
                        Node::Group(group(
                            Mode::All,
                            vec![
                                Node::Condition(Condition::Duration {
                                    op: DurationOp::ShorterThan,
                                    seconds: 120,
                                }),
                                Node::Condition(Condition::Plays {
                                    op: PlaysOp::AtMost,
                                    n: 5,
                                }),
                            ],
                        )),
                        Node::Group(group(Mode::Any, vec![])),
                    ],
                )),
                Node::Condition(Condition::InPlaylist {
                    playlist_id: "PLp117fixture".into(),
                    negate: false,
                }),
            ],
        ),
        sort: Sort::TitleAz,
        limit: Some(40),
        ..Default::default()
    };
    [flat, nested]
}

fn seed(paths: &AppPaths) -> anyhow::Result<()> {
    for dir in [&paths.config_dir, &paths.data_dir] {
        ensure!(
            !dir.exists() || std::fs::read_dir(dir)?.next().is_none(),
            "fresh profile required"
        );
    }
    let settings = settings();
    settings.save(&paths.config_file())?;
    let loaded = runtime::settings::Settings::load(&paths.config_file());
    ensure!(
        loaded == settings,
        "seeded settings must survive this build's own load:\n{}\n---\n{}",
        toml::to_string(&settings)?,
        toml::to_string(&loaded)?
    );
    // An extension that exists and asks exactly for the consented capability, so consent survives
    // reconciliation at start-up. It only waits for stdin to close.
    let ext = paths.config_dir.join("extensions").join(EXTENSION);
    std::fs::create_dir_all(&ext)?;
    std::fs::write(
        ext.join("extension.toml"),
        format!(
            "id = \"{EXTENSION}\"\nname = \"P11.7 fixture\"\nversion = \"1.0.0\"\napi_version = 1\n\
             node = \"main.mjs\"\ncapabilities = [\"events.track\"]\n"
        ),
    )?;
    std::fs::write(ext.join("main.mjs"), "process.stdin.resume();\n")?;

    // Synthetic cookies only: they name no real account and cannot authenticate.
    let jar = CookieJar::new(
        ["SAPISID", "__Secure-3PAPISID", "SID"]
            .into_iter()
            .map(|name| Cookie {
                name: name.into(),
                value: format!("p117-synthetic-{name}"),
                domain: "youtube.com".into(),
                include_subdomains: true,
                path: "/".into(),
                expires: Some(NOW + 365 * 86_400),
                secure: true,
                http_only: false,
            })
            .collect(),
    );
    SessionStore::new(paths.session_file()).save(&jar)?;
    SessionFile::new(paths.lastfm_session_file()).save(&LastfmSession {
        name: "p117-synthetic".into(),
        key: "p117syntheticsessionkey000000000".into(),
        api_key: "0123456789abcdef0123456789abcdef".into(),
    })?;

    std::fs::create_dir_all(&paths.data_dir)?;
    let db = Db::open(&paths.database_file())?;
    let mut queue = ytm_player::Queue::new(7);
    queue.play_now((0..6).map(track).collect(), 2);
    queue.add(vec![track(6)]);
    queue.set_repeat(ytm_player::Repeat::All);
    db.save_queue(&serde_json::to_string(&queue.snapshot(12.5))?, NOW)?;
    db.cache_put("p117-cache", r#"{"synthetic":true}"#, NOW)?;
    db.scrobble_enqueue(&QueuedScrobble {
        id: 0,
        owner: "p117-synthetic".into(),
        video_id: "p1170000001".into(),
        artist: "Synthetic artist 1".into(),
        track: "Fallback track 1".into(),
        album: Some("Fallback album".into()),
        duration_s: Some(90),
        timestamp: NOW - 600,
    })?;
    drop(db);

    let mut db = HistoryDb::open(&paths.history_file())?;
    let account = account();
    db.resolve(SESSION, &account)?;
    let tracks: Vec<_> = (0..12).map(track).collect();
    let metadata: Vec<_> = tracks
        .iter()
        .map(|t| Metadata::from_track(t).context("track metadata"))
        .collect::<anyhow::Result<_>>()?;
    let sources = [
        Source::liked(),
        Source::songs(),
        Source {
            id: "PLp117fixture".into(),
            kind: Kind::Playlist,
            title: "Fallback playlist".into(),
        },
    ];
    let generation = db.library_begin(&account)?;
    db.library_register(&account, generation, &sources)?;
    for source in &sources {
        db.library_commit(
            &account,
            generation,
            source,
            &metadata,
            State::Complete,
            None,
        )?;
    }
    db.library_finish(&account, generation, true, None, NOW)?;
    for i in 0..20 {
        let mut play = Play::start(&tracks[i % 12], i % 5 == 0, NOW - i as i64 * 3_600);
        play.ended_at = Some(play.started_at + 60);
        play.played_s = 60.;
        play.max_position_s = 60.;
        play.outcome = if i % 4 == 0 {
            Outcome::Skipped
        } else {
            Outcome::Completed
        };
        db.insert(Some(SESSION), &play)?;
    }
    for rules in rules() {
        db.smart_save(&account, None, &rules, NOW)?;
    }
    for (i, picks) in [[0, 1, 2, 3], [1, 0, 4, 3]].iter().enumerate() {
        let rows: Vec<_> = picks.iter().map(|&n| tracks[n].clone()).collect();
        let data = Prepared::new(
            "PLp117fixture",
            "Fallback playlist",
            snapshots::Source::Manual,
            NOW - (2 - i as i64) * 86_400,
            &rows,
        )?;
        let Begin::Staging(id) = db.snapshot_begin(&account, &data)? else {
            bail!("unexpected snapshot state");
        };
        for offset in (0..data.len()).step_by(CAPTURE_ROWS) {
            db.snapshot_stage(&account, id, &data, offset)?;
        }
        ensure!(db.snapshot_publish(&account, id)?, "snapshot publish");
    }
    let folder = db.organisation_write(
        &account,
        Write::Folder {
            id: None,
            name: "Fallback folder".into(),
        },
        NOW,
    )?;
    db.organisation_write(
        &account,
        Write::Pin {
            id: folder.clone(),
            pinned: true,
        },
        NOW,
    )?;
    db.organisation_write(
        &account,
        Write::Move {
            playlist_id: "PLp117fixture".into(),
            folder_id: Some(folder),
            title: "Fallback playlist".into(),
            thumbnail: Some("https://i.ytimg.com/vi/p117pin/default.jpg".into()),
        },
        NOW,
    )?;
    db.organisation_write(
        &account,
        Write::Tags {
            playlist_id: "PLp117fixture".into(),
            tags: vec!["Calm".into(), "Evening".into()],
        },
        NOW,
    )?;
    db.organisation_write(
        &account,
        Write::Filter {
            id: None,
            name: "Evening picks".into(),
            text: "Fallback".into(),
            tags: vec!["calm".into()],
        },
        NOW,
    )?;
    drop(db);
    // Opening runs the start-up sweep of superseded library rows (both builds), so the baseline
    // dump already reflects it.
    drop(HistoryDb::open(&paths.history_file())?);
    println!("seeded {}", paths.config_dir.display());
    Ok(())
}

/// Each format goes through this build's reader and writer, as a frontend does on a settings
/// change, a sign-in refresh, a queue save or a Smart, folder, tag or filter edit.
fn rewrite(paths: &AppPaths) -> anyhow::Result<()> {
    runtime::settings::Settings::load(&paths.config_file()).save(&paths.config_file())?;
    let store = SessionStore::new(paths.session_file());
    let (id, jar) = store.load_with_id()?.context("session missing")?;
    ensure!(store.save_if_current(id, &jar)?, "session rewrite");
    let lastfm = SessionFile::new(paths.lastfm_session_file());
    lastfm.save(&lastfm.load()?.context("Last.fm session missing")?)?;

    let db = Db::open(&paths.database_file())?;
    let json = db.load_queue()?.context("queue missing")?;
    let snapshot: ytm_player::QueueSnapshot = serde_json::from_str(&json)?;
    let position = snapshot.position_s;
    let queue = ytm_player::Queue::restore(snapshot, 1).map_err(|e| anyhow::anyhow!("{e}"))?;
    db.save_queue(&serde_json::to_string(&queue.snapshot(position))?, NOW)?;
    drop(db);

    let mut db = HistoryDb::open(&paths.history_file())?;
    let account = account();
    for definition in db.smart_list(&account)? {
        let rules = definition.rules.map_err(|e| anyhow::anyhow!("{e}"))?;
        db.smart_save(&account, Some(&definition.id), &rules, NOW)?;
    }
    let organisation = db.organisation_snapshot(&account)?;
    for folder in organisation.folders {
        db.organisation_write(
            &account,
            Write::Folder {
                id: Some(folder.id),
                name: folder.name,
            },
            NOW,
        )?;
    }
    for (playlist_id, tags) in organisation.tags {
        db.organisation_write(&account, Write::Tags { playlist_id, tags }, NOW)?;
    }
    for filter in organisation.filters {
        db.organisation_write(
            &account,
            Write::Filter {
                id: Some(filter.id),
                name: filter.name,
                text: filter.text,
                tags: filter.tags,
            },
            NOW,
        )?;
    }
    println!("rewrote {}", paths.config_dir.display());
    Ok(())
}

fn dump(paths: &AppPaths) -> anyhow::Result<serde_json::Value> {
    let config: toml::Value = toml::from_str(&std::fs::read_to_string(paths.config_file())?)?;
    let session = SessionStore::new(paths.session_file())
        .load_with_id()?
        .map(|(id, jar)| serde_json::json!({ "id": id, "cookies": jar.to_netscape() }));
    let lastfm = SessionFile::new(paths.lastfm_session_file())
        .load()?
        .map(|s| serde_json::json!({ "name": s.name, "key": s.key, "api_key": s.api_key }));
    let queue = Db::open_existing(&paths.database_file())?
        .load_queue()?
        .map(|json| serde_json::from_str::<serde_json::Value>(&json))
        .transpose()?;
    let parsed = runtime::settings::Settings::load(&paths.config_file());
    Ok(serde_json::json!({
        "config": config,
        "config_parses_unchanged": toml::Value::try_from(&parsed)? == config,
        "session": session,
        "lastfm": lastfm,
        "queue": queue,
    }))
}
