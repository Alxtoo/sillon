use super::{HistoryDb, HistoryError, library::valid_account, stats::*};
use std::io::Write;

impl HistoryDb {
    /// One account-scoped, indexed, ordered streaming scan. Metadata enrichment is
    /// bounded to the forty winning tracks, never joined onto the history scan.
    pub fn listening_stats(
        &self,
        account: &str,
        calendar: &impl LocalCalendar,
        now: i64,
    ) -> Result<Stats, HistoryError> {
        if !valid_account(account) {
            return Err(HistoryError::Invalid);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut agg = Aggregator::new(calendar, now);
        {
            let mut stmt = tx.prepare("SELECT video_id,title,COALESCE(artist,''),artist_id,album,duration_s,started_at,played_s,outcome FROM plays WHERE account=?1 ORDER BY started_at,id")?;
            let mut rows = stmt.query([account])?;
            while let Some(r) = rows.next()? {
                agg.push(Record {
                    video_id: r.get_ref(0)?.as_str().map_err(|_| HistoryError::Invalid)?,
                    title: r.get_ref(1)?.as_str().map_err(|_| HistoryError::Invalid)?,
                    artist: r.get_ref(2)?.as_str().map_err(|_| HistoryError::Invalid)?,
                    artist_id: r
                        .get_ref(3)?
                        .as_str_or_null()
                        .map_err(|_| HistoryError::Invalid)?,
                    album: r
                        .get_ref(4)?
                        .as_str_or_null()
                        .map_err(|_| HistoryError::Invalid)?,
                    duration_s: r.get(5)?,
                    started_at: r.get(6)?,
                    played_s: r.get(7)?,
                    outcome: r.get_ref(8)?.as_str().map_err(|_| HistoryError::Invalid)?,
                });
            }
        }
        let mut result = agg.finish();
        {
            let mut stmt = tx.prepare(
                "SELECT thumbnail,album_id FROM library_tracks WHERE account=?1 AND video_id=?2",
            )?;
            for period in &mut result.periods {
                for top in &mut period.tracks {
                    let mut rows = stmt.query([account, &top.track.video_id])?;
                    if let Some(r) = rows.next()? {
                        top.track.thumbnail = r.get(0)?;
                        if let Some(album) = &mut top.track.album {
                            album.id = r.get(1)?;
                        }
                    }
                }
            }
        }
        tx.commit()?;
        Ok(result)
    }

    /// RFC 4180, UTF-8 BOM, and spreadsheet formula protection. Only public play
    /// columns leave the database; one row at a time is held in memory.
    pub fn export_plays_csv(
        &self,
        account: &str,
        out: &mut impl Write,
    ) -> Result<u64, HistoryError> {
        if !valid_account(account) {
            return Err(HistoryError::Invalid);
        }
        out.write_all(b"\xef\xbb\xbfstarted_at,ended_at,video_id,title,artist,album,duration_s,played_s,outcome,source\r\n")?;
        let mut stmt = self.conn.prepare("SELECT started_at,ended_at,video_id,title,artist,album,duration_s,played_s,outcome,source FROM plays WHERE account=?1 ORDER BY started_at,id")?;
        let mut rows = stmt.query([account])?;
        let mut count = 0;
        while let Some(r) = rows.next()? {
            let cells = [
                utc_iso(r.get(0)?),
                r.get::<_, Option<i64>>(1)?.map(utc_iso).unwrap_or_default(),
                r.get(2)?,
                r.get(3)?,
                r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                r.get::<_, Option<f64>>(6)?
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                r.get::<_, f64>(7)?.to_string(),
                r.get(8)?,
                r.get(9)?,
            ];
            for (i, cell) in cells.iter().enumerate() {
                if i != 0 {
                    out.write_all(b",")?;
                }
                csv_cell(out, cell)?;
            }
            out.write_all(b"\r\n")?;
            count += 1;
        }
        Ok(count)
    }
}
fn csv_cell(out: &mut impl Write, value: &str) -> std::io::Result<()> {
    out.write_all(b"\"")?;
    if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        out.write_all(b"'")?;
    }
    for part in value.split_inclusive('"') {
        out.write_all(part.as_bytes())?;
        if part.ends_with('"') {
            out.write_all(b"\"")?;
        }
    }
    out.write_all(b"\"")
}
fn utc_iso(unix: i64) -> String {
    let date = CivilDate::from_ordinal(unix.div_euclid(86400));
    let time = unix.rem_euclid(86400);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        date.iso(),
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Utc;
    impl LocalCalendar for Utc {
        fn date(&self, unix: i64) -> CivilDate {
            CivilDate::from_ordinal(unix.div_euclid(86400))
        }
    }
    #[test]
    fn query_and_csv_isolate_same_video_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        for (account, t, seconds, outcome) in [
            (&a, 0, 29.9, "skipped"),
            (&a, 86400, 31., "stopped"),
            (&b, 172800, 90., "completed"),
            (&b, 259200, 100., "completed"),
        ] {
            db.conn.execute("INSERT INTO plays(account,video_id,title,artist,album,source,started_at,ended_at,played_s,max_position_s,outcome) VALUES(?1,'00000000001',?2,'Étoile','Album','queue',?3,?3,?4,0,?5)", rusqlite::params![account,"=SUM(1,2)\"\r\nline",t,seconds,outcome]).unwrap();
        }
        let sa = db.listening_stats(&a, &Utc, 259200).unwrap();
        let sb = db.listening_stats(&b, &Utc, 259200).unwrap();
        assert_eq!(
            (sa.periods[3].totals.plays, sa.periods[3].totals.skips),
            (1, 1)
        );
        assert_eq!(
            (sb.periods[3].totals.plays, sb.periods[3].totals.skips),
            (2, 0)
        );
        assert_eq!(sa.recording_since.unwrap().ordinal(), 0);
        assert_eq!(sb.recording_since.unwrap().ordinal(), 2);
        let mut bytes = Vec::new();
        assert_eq!(db.export_plays_csv(&a, &mut bytes).unwrap(), 2);
        assert!(bytes.starts_with(b"\xef\xbb\xbf"));
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"'=SUM(1,2)\"\"\r\nline\""));
        assert!(text.contains("1970-01-02T00:00:00Z"));
        assert!(text.contains("Étoile"));
        for secret in [&a[..], &b[..], "account", "session"] {
            assert!(!text.contains(secret));
        }
        assert!(db.listening_stats("signed-out", &Utc, 0).is_err());
        assert!(db.export_plays_csv("pending:1", &mut Vec::new()).is_err());
    }
    #[test]
    fn ordinary_same_second_plays_count_one_first_per_account() {
        use crate::{
            history::{Outcome, Play},
            models::Track,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        db.resolve(1, &a).unwrap();
        db.resolve(2, &b).unwrap();
        let track = Track {
            video_id: "00000000001".into(),
            title: "Synthetic short track".into(),
            artists: vec![],
            album: None,
            duration_s: Some(0),
            thumbnail: None,
        };
        for (session, outcome) in [
            (1, Outcome::Skipped),
            (1, Outcome::Completed),
            (2, Outcome::Completed),
            (1, Outcome::Completed),
        ] {
            let mut play = Play::start(&track, false, 100);
            play.played_s = 0.1;
            play.outcome = outcome;
            play.ended_at = Some(100);
            db.insert(Some(session), &play).unwrap();
        }
        for (account, expected) in [(&a, (2, 1, 1)), (&b, (1, 1, 0))] {
            let stats = db.listening_stats(account, &Utc, 100).unwrap();
            for p in &stats.periods {
                assert_eq!((p.totals.plays, p.totals.first, p.totals.repeats), expected);
            }
        }
    }
    #[test]
    fn regular_history_insert_normalizes_empty_artist_ids_for_stats() {
        use crate::{
            history::{Outcome, Play},
            models::{ArtistRef, Track},
        };
        for id in ["", " \t "] {
            let dir = tempfile::tempdir().unwrap();
            let mut db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
            let account = "a".repeat(64);
            db.resolve(1, &account).unwrap();
            let track = Track {
                video_id: "00000000001".into(),
                title: "Synthetic".into(),
                artists: vec![ArtistRef {
                    name: "Unidentified".into(),
                    id: Some(id.into()),
                }],
                album: None,
                duration_s: Some(60),
                thumbnail: None,
            };
            let mut play = Play::start(&track, false, 100);
            play.played_s = 31.;
            play.outcome = Outcome::Completed;
            db.insert(Some(1), &play).unwrap();
            let stats = db.listening_stats(&account, &Utc, 100).unwrap();
            assert_eq!(stats.periods[3].artists[0].id, None);
            assert_eq!(stats.periods[3].tracks[0].track.artists[0].id, None);
        }
    }
    #[test]
    fn csv_formula_and_quote_boundaries() {
        for prefix in ['=', '+', '-', '@', '\t', '\r'] {
            let mut bytes = Vec::new();
            csv_cell(&mut bytes, &format!("{prefix}abc")).unwrap();
            assert_eq!(
                String::from_utf8(bytes).unwrap(),
                format!("\"'{prefix}abc\"")
            );
        }
        let mut bytes = Vec::new();
        csv_cell(&mut bytes, "a,\"b\"\nc").unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "\"a,\"\"b\"\"\nc\"");
        assert_eq!(utc_iso(1792397700), "2026-10-19T08:15:00Z");
        assert_eq!(utc_iso(-1), "1969-12-31T23:59:59Z");
    }
}
