//! Offline acceptance fixture; never reads a default profile.
use ytm_core::{
    history::{
        HistoryDb, Outcome, Play,
        snapshots::{Begin, CAPTURE_ROWS, Prepared, Source},
    },
    models::{AlbumRef, ArtistRef, Track},
};
fn main() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("synthetic profile required"))?,
    )
    .canonicalize()?;
    let root = std::path::Path::new(&std::env::var("SILLON_NATIVE_ROOT")?)
        .join("p11.5e/profiles")
        .canonicalize()?;
    anyhow::ensure!(
        path.starts_with(&root) && path != root,
        "synthetic profile only"
    );
    let file = path.join("data/history.db");
    anyhow::ensure!(!file.exists(), "fresh profile required");
    std::fs::create_dir_all(path.join("data"))?;
    let mut db = HistoryDb::open(&file)?;
    let account = ytm_app_runtime::listening_history::account_key("p115Synthetic||");
    db.resolve(113, &account)?;
    let tracks: Vec<_> = (0..8)
        .map(|i| Track {
            video_id: format!("p11{i:08}"),
            title: format!("Fixture track {i}"),
            artists: vec![ArtistRef {
                name: "Synthetic silence".into(),
                id: None,
            }],
            album: Some(AlbumRef {
                name: "Fixture album".into(),
                id: Some("fixture-album".into()),
            }),
            duration_s: Some(60),
            thumbnail: Some("https://i.ytimg.com/vi/p112fixture/default.jpg".into()),
        })
        .collect();
    let now: i64 = std::env::args()
        .nth(2)
        .ok_or_else(|| anyhow::anyhow!("shared synthetic timestamp required"))?
        .parse()?;
    anyhow::ensure!(now > 0 && now <= ytm_core::now_unix(), "invalid timestamp");
    for i in 0..40 {
        let mut play = Play::start(&tracks[i % 8], false, now - (i as i64) * 86400);
        play.ended_at = Some(play.started_at + 60);
        play.played_s = 60.;
        play.max_position_s = 60.;
        play.outcome = Outcome::Completed;
        db.insert(Some(113), &play)?;
    }
    for (i, selected) in [vec![0, 1, 2, 3], vec![1, 0, 4, 3]].iter().enumerate() {
        let rows: Vec<_> = selected.iter().map(|&n| tracks[n].clone()).collect();
        let data = Prepared::new(
            "PLfixture",
            "Fixture playlist",
            Source::Manual,
            now - ((2 - i) as i64) * 86400,
            &rows,
        )?;
        let Begin::Staging(id) = db.snapshot_begin(&account, &data)? else {
            anyhow::bail!("unexpected seed state");
        };
        for offset in (0..data.len()).step_by(CAPTURE_ROWS) {
            db.snapshot_stage(&account, id, &data, offset)?;
        }
        assert!(db.snapshot_publish(&account, id)?);
    }
    assert_eq!(db.snapshots(&account, "PLfixture")?.len(), 2);
    println!("Synthetic history and two snapshots seeded");
    Ok(())
}
