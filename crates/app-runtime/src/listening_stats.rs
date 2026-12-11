//! Local statistics and CSV jobs, using the same bounded read worker as smart playlists.
use crate::listening_history::ListeningHistory;
use ytm_core::history::{
    HistoryDb,
    stats::{CivilDate, LocalCalendar, Stats},
};

pub struct WindowsCalendar;
impl LocalCalendar for WindowsCalendar {
    fn date(&self, unix: i64) -> CivilDate {
        // Reuse the established per-timestamp Windows timezone/DST conversion.
        let text = crate::listening_history::local_date(unix, false);
        let mut parts = text.split('-');
        match (
            parts.next().and_then(|s| s.parse().ok()),
            parts.next().and_then(|s| s.parse().ok()),
            parts.next().and_then(|s| s.parse().ok()),
        ) {
            (Some(year), Some(month), Some(day)) => CivilDate { year, month, day },
            _ => CivilDate::from_ordinal(unix.div_euclid(86400)),
        }
    }
}
impl ListeningHistory {
    pub async fn stats_read(&self, session: Option<u64>, account: String) -> Result<Stats, String> {
        self.read_snapshot(session, account, |db, account| {
            db.listening_stats(account, &WindowsCalendar, ytm_core::now_unix())
                .map_err(|_| "Couldn't load listening stats. Please retry.".into())
        })
        .await
        .map_err(|_| "Couldn't load listening stats. Please retry.".into())
    }
    pub async fn stats_export(
        &self,
        session: Option<u64>,
        account: String,
    ) -> Result<String, String> {
        let directory = self.export_directory.clone();
        self.read_snapshot(session, account, move |db, account| {
            let dir = directory().map_err(|_| "Couldn't open Downloads.".to_string())?;
            export_to(db, account, &dir, ytm_core::now_unix())
                .map(|(_, count)| {
                    format!(
                        "Exported {} to Downloads",
                        crate::vm::stats_view::quantity(count, "play", "plays")
                    )
                })
                .map_err(|_| "Couldn't export listening history. Please retry.".into())
        })
        .await
    }
}
pub fn export(
    db: &HistoryDb,
    account: &str,
    dir: &std::path::Path,
    now: i64,
) -> anyhow::Result<(String, u64)> {
    export_to(
        db,
        account,
        &crate::export_directory::Destination::Default(dir.to_owned()),
        now,
    )
}
fn export_to(
    db: &HistoryDb,
    account: &str,
    dir: &crate::export_directory::Destination,
    now: i64,
) -> anyhow::Result<(String, u64)> {
    crate::listening_history::export_stream(
        dir,
        &format!(
            "ytm-revamped-plays-{}",
            crate::listening_history::local_date(now, true)
        ),
        "csv",
        |file| {
            let mut writer = std::io::BufWriter::new(file);
            let count = db.export_plays_csv(account, &mut writer)?;
            std::io::Write::flush(&mut writer)?;
            Ok(count)
        },
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn stats_service_shares_reader_and_rechecks_scope_after_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let account = "a".repeat(64);
        {
            let mut db = HistoryDb::open(&path).unwrap();
            db.resolve(1, &account).unwrap();
            let mut play = ytm_core::history::Play::start(
                &ytm_core::models::Track {
                    video_id: "00000000001".into(),
                    title: "Synthetic".into(),
                    artists: vec![],
                    album: None,
                    duration_s: None,
                    thumbnail: None,
                },
                false,
                100,
            );
            play.played_s = 31.;
            play.outcome = ytm_core::history::Outcome::Completed;
            db.insert(Some(1), &play).unwrap();
        }
        let history = ListeningHistory::start(path);
        history.scope(Some(1)).await;
        let result = history.stats_read(Some(1), account.clone()).await.unwrap();
        assert_eq!(result.periods[3].totals.plays, 1);
        let permit = history.smart_reads.clone().acquire_owned().await.unwrap();
        let reader = history.clone();
        let task = tokio::spawn(async move { reader.stats_read(Some(1), account).await });
        tokio::task::yield_now().await;
        history.scope(Some(2)).await;
        drop(permit);
        assert!(task.await.unwrap().is_err());
        assert!(history.finish().await);
    }
    #[test]
    fn csv_atomic_collision_keeps_existing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let account = "a".repeat(64);
        let (a, n) = export(&db, &account, dir.path(), 100).unwrap();
        assert_eq!(n, 0);
        let bytes = std::fs::read(dir.path().join(&a)).unwrap();
        let (b, _) = export(&db, &account, dir.path(), 100).unwrap();
        assert_ne!(a, b);
        assert!(a.ends_with(".csv"));
        assert_eq!(std::fs::read(dir.path().join(a)).unwrap(), bytes);
        assert!(bytes.starts_with(b"\xef\xbb\xbf"));
    }
}
