//! P11.7a: a fresh ytm.db and history.db from this build must have exactly the schema and
//! `user_version` that the named Slint fallback (f7e0f81) creates. On a newer `user_version`,
//! f7e0f81 refuses history.db but moves ytm.db aside and starts it empty, so any new migration
//! needs a plan for that fallback first. The fixture comes from `tools/fallback-roundtrip.py`.
use ytm_core::{db::Db, history::HistoryDb};

fn schema(path: &std::path::Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    let mut lines = vec![format!("user_version {version}")];
    let mut stmt = conn
        .prepare("SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name")
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok(format!(
                "{} {} {}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_default()
            ))
        })
        .unwrap();
    lines.extend(rows.map(Result::unwrap));
    lines
}

#[test]
fn fresh_databases_match_the_f7e0f81_schema() {
    let dir = tempfile::tempdir().unwrap();
    let (db, history) = (dir.path().join("ytm.db"), dir.path().join("history.db"));
    drop(Db::open(&db).unwrap());
    drop(HistoryDb::open(&history).unwrap());
    let mut actual = vec!["[ytm.db]".to_owned()];
    actual.extend(schema(&db));
    actual.push("[history.db]".into());
    actual.extend(schema(&history));
    let expected = include_str!("fixtures/fallback-f7e0f81-schema.txt");
    assert_eq!(
        actual.join("\n").replace("\r\n", "\n"),
        expected.replace("\r\n", "\n").trim_end()
    );
}
