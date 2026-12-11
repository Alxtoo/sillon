//! Bounded grouped familiarity read, using the same qualifying-play definition as smart/stats.
use super::{HistoryDb, HistoryError, library::valid_account};
use rusqlite::params;

pub const MAX_DISCOVERY_SIGNALS: usize = 200_000;

pub struct Signal {
    pub video_id: String,
    pub plays: u32,
    pub last_played: i64,
}

impl HistoryDb {
    /// One grouped query, including videos outside the library index. Run on a read-only worker.
    pub fn discovery_signals(
        &self,
        account: &str,
        limit: usize,
    ) -> Result<Vec<Signal>, HistoryError> {
        if !valid_account(account) {
            return Err(HistoryError::Invalid);
        }
        Ok(self
            .conn
            .prepare(
                "SELECT video_id,COUNT(*),MAX(started_at) FROM plays
             WHERE account=?1 AND (outcome='completed' OR played_s>=30)
             GROUP BY video_id ORDER BY MAX(started_at) DESC,video_id LIMIT ?2",
            )?
            .query_map(
                params![account, limit.min(MAX_DISCOVERY_SIGNALS) as i64],
                |r| {
                    Ok(Signal {
                        video_id: r.get(0)?,
                        plays: r.get::<_, i64>(1)?.clamp(0, i64::from(u32::MAX)) as u32,
                        last_played: r.get(2)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_query_caps_at_two_hundred_thousand_most_recent() {
        let dir = tempfile::tempdir().unwrap();
        let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let account = "a".repeat(64);
        db.conn.execute(
            "WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<200001)
             INSERT INTO plays(account,video_id,title,source,started_at,played_s,max_position_s,outcome)
             SELECT ?1,printf('synthetic-%06d',i),'Synthetic','queue',i,30,30,'completed' FROM n",
            [&account],
        ).unwrap();
        let signals = db.discovery_signals(&account, usize::MAX).unwrap();
        assert_eq!(signals.len(), MAX_DISCOVERY_SIGNALS);
        assert_eq!(signals.first().unwrap().last_played, 200001);
        assert_eq!(signals.last().unwrap().last_played, 2);
    }

    #[test]
    fn grouped_definition_isolation_recency_and_cap() {
        let dir = tempfile::tempdir().unwrap();
        let db = HistoryDb::open(&dir.path().join("history.db")).unwrap();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        for (account, id, seconds, outcome, date) in [
            (&a, "same", 0., "completed", 10),
            (&a, "same", 30., "skipped", 20),
            (&a, "same", 29.99, "stopped", 99),
            (&a, "short", 29., "skipped", 100),
            (&a, "progress", 30., "in_progress", 30),
            (&a, "stopped", 31., "stopped", 31),
            (&a, "error", 32., "error", 32),
            (&a, "interrupted", 33., "interrupted", 33),
            (&b, "same", 60., "completed", 50),
        ] {
            db.conn.execute("INSERT INTO plays(account,video_id,title,source,started_at,played_s,max_position_s,outcome)
                VALUES(?1,?2,'Synthetic','queue',?3,?4,?4,?5)",
                params![account,id,date,seconds,outcome]).unwrap();
        }
        let s = db.discovery_signals(&a, 200_000).unwrap();
        assert_eq!(s.len(), 5);
        let same = s.iter().find(|s| s.video_id == "same").unwrap();
        assert_eq!((same.plays, same.last_played), (2, 20));
        let other = db.discovery_signals(&b, 200_000).unwrap();
        assert_eq!((other[0].plays, other[0].last_played), (1, 50));
        let capped = db.discovery_signals(&a, 2).unwrap();
        assert_eq!(
            capped
                .iter()
                .map(|s| s.video_id.as_str())
                .collect::<Vec<_>>(),
            ["interrupted", "error"]
        );
        assert!(db.discovery_signals("pending:1", 10).is_err());
        assert!(
            db.discovery_signals(&"c".repeat(64), 10)
                .unwrap()
                .is_empty()
        );
    }
}
