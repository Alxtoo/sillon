//! Dev command: record sanitized raw InnerTube responses for contract fixtures (parent-only, live).

use std::io::Write;
use std::path::Path;

use crate::cli;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use ytm_core::bridge::{BridgeHandle, SESSION_TIMEOUT};
use ytm_core::paths::AppPaths;

/// (file name, capture params)
pub fn capture_list(album: &str, artist: &str, playlist: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("home", json!({ "name": "home" })),
        ("search", json!({ "name": "search", "query": "daft punk" })),
        (
            "suggestions",
            json!({ "name": "suggestions", "query": "daft" }),
        ),
        ("playlist", json!({ "name": "playlist", "id": playlist })),
        ("liked", json!({ "name": "playlist", "id": "LM" })),
        ("album", json!({ "name": "album", "id": album })),
        ("artist", json!({ "name": "artist", "id": artist })),
        (
            "library_playlists",
            json!({ "name": "library", "section": "playlists" }),
        ),
        (
            "library_albums",
            json!({ "name": "library", "section": "albums" }),
        ),
        (
            "library_artists",
            json!({ "name": "library", "section": "artists" }),
        ),
        (
            "library_songs",
            json!({ "name": "library", "section": "songs" }),
        ),
        ("history", json!({ "name": "history" })),
        ("next", json!({ "name": "next", "video_id": "4D7u5KF7SP8" })),
    ]
}

pub async fn capture(
    bridge: &BridgeHandle,
    dir: &Path,
    list: Vec<(&'static str, Value)>,
) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut unknown_file = std::fs::File::create(dir.join("unknown-enums.txt"))?;
    for (name, params) in list {
        let result: Value = bridge
            .call("fixture.capture", params, SESSION_TIMEOUT)
            .await
            .with_context(|| format!("capturing {name}"))?;
        let message = write_capture(dir, name, &result, &mut unknown_file)?;
        println!("{message}");
    }
    Ok(())
}

fn write_capture(
    dir: &Path,
    name: &str,
    result: &Value,
    unknown_file: &mut impl Write,
) -> Result<String> {
    let Some(raw) = result.get("raw") else {
        bail!("capture {name}: no raw field")
    };
    let Some(unknown) = result.get("unknown_enums").and_then(Value::as_array) else {
        bail!("capture {name}: no unknown_enums array")
    };
    let mut lines = String::new();
    for entry in unknown {
        let (Some(key), Some(value)) = (entry["key"].as_str(), entry["value"].as_str()) else {
            bail!("capture {name}: invalid unknown enum")
        };
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric())
            || value.is_empty()
            || !value
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            bail!("capture {name}: invalid unknown enum")
        }
        lines.push_str(&format!("{key} {value}\n"));
    }
    unknown_file.write_all(lines.as_bytes())?;
    let path = dir.join(format!("{name}.json"));
    // Captured fixtures keep the same key order in either frontend build.
    let mut raw = raw.clone();
    raw.sort_all_objects();
    std::fs::write(&path, serde_json::to_string_pretty(&raw)? + "\n")?;
    Ok(format!(
        "wrote {} ({} unknown enums)",
        path.display(),
        unknown.len()
    ))
}

pub async fn run(
    paths: &AppPaths,
    dir: &Path,
    album: &str,
    artist: &str,
    playlist: &str,
) -> Result<()> {
    let services = cli::start_services_with(paths, cli::resources()?, true).await?;
    let result = capture(&services.bridge, dir, capture_list(album, artist, playlist)).await;
    services.finish().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn capture_output_separates_unknown_enums_and_reports_per_file_counts() {
        let dir = tempfile::tempdir().unwrap();
        let report_path = dir.path().join("unknown-enums.txt");
        let mut report = std::fs::File::create(&report_path).unwrap();
        let result = json!({"raw": {"type": "UNKNOWN_ENUM"}, "unknown_enums": [
            {"key": "type", "value": "PRIVATE_OWNER"}, {"key": "style", "value": "PRIVATE_STYLE"}
        ]});
        let message = write_capture(dir.path(), "home", &result, &mut report).unwrap();
        assert!(message.ends_with("(2 unknown enums)"));
        let message = write_capture(
            dir.path(),
            "search",
            &json!({"raw": {}, "unknown_enums": []}),
            &mut report,
        )
        .unwrap();
        assert!(message.ends_with("(0 unknown enums)"));
        assert_eq!(
            std::fs::read_to_string(report_path).unwrap(),
            "type PRIVATE_OWNER\nstyle PRIVATE_STYLE\n"
        );
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("home.json")).unwrap())
                .unwrap();
        assert_eq!(raw, result["raw"]);
    }

    #[test]
    fn captured_json_has_stable_nested_key_order() {
        let dir = tempfile::tempdir().unwrap();
        let result: Value =
            serde_json::from_str(r#"{"raw":{"z":{"z":1,"a":2},"a":[2,1]},"unknown_enums":[]}"#)
                .unwrap();
        write_capture(dir.path(), "home", &result, &mut Vec::new()).unwrap();
        let actual = std::fs::read_to_string(dir.path().join("home.json")).unwrap();
        assert_eq!(
            actual,
            "{\n  \"a\": [\n    2,\n    1\n  ],\n  \"z\": {\n    \"a\": 2,\n    \"z\": 1\n  }\n}\n"
        );
    }

    #[test]
    fn malformed_enum_reports_fail_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        for unknown in [
            json!(null),
            json!([{"key": "type", "value": "BAD\nLINE"}]),
            json!([{}]),
        ] {
            let mut report = Vec::new();
            assert!(
                write_capture(
                    dir.path(),
                    "home",
                    &json!({"raw": {}, "unknown_enums": unknown}),
                    &mut report
                )
                .is_err()
            );
            assert!(report.is_empty());
            assert!(!dir.path().join("home.json").exists());
        }
    }

    #[test]
    fn capture_list_has_thirteen_unique_files_and_threads_ids() {
        let list = capture_list("MPREabcd", "UCaaaaaaaaaaaaaaaaaaaaaa", "PLexample");
        assert_eq!(list.len(), 13);
        assert_eq!(
            list.iter()
                .map(|(name, _)| name)
                .collect::<HashSet<_>>()
                .len(),
            13
        );
        for (name, id) in [
            ("album", "MPREabcd"),
            ("artist", "UCaaaaaaaaaaaaaaaaaaaaaa"),
            ("playlist", "PLexample"),
            ("liked", "LM"),
        ] {
            assert_eq!(list.iter().find(|(n, _)| *n == name).unwrap().1["id"], id);
        }
        assert_eq!(list[1].1, json!({"name": "search", "query": "daft punk"}));
        assert_eq!(list[2].1, json!({"name": "suggestions", "query": "daft"}));
        assert_eq!(
            list[12].1,
            json!({"name": "next", "video_id": "4D7u5KF7SP8"})
        );
        for (i, section) in ["playlists", "albums", "artists", "songs"]
            .iter()
            .enumerate()
        {
            assert_eq!(
                list[7 + i].1,
                json!({"name": "library", "section": section})
            );
        }
    }
}
