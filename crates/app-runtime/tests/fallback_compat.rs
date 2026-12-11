//! P11.7a: data written by the named Slint fallback (f7e0f81) must read back without loss, and
//! what this build writes from it must be exactly what f7e0f81 wrote. A field that only this
//! build writes would make the rewrite differ from the fixture, and f7e0f81 would drop it on its
//! next save. Fixtures come from `examples/fallback_roundtrip.rs seed` built at f7e0f81
//! (`tools/fallback-roundtrip.py`); keep that in mind before changing a persisted format.
use std::path::Path;

use ytm_app_runtime::settings::Settings;
use ytm_core::smart::SmartPlaylist;

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fallback-f7e0f81");
    std::fs::read_to_string(path.join(name)).unwrap()
}

#[test]
fn f7e0f81_settings_survive_load_and_save_unchanged() {
    let written = fixture("config.toml");
    let expected: toml::Value = toml::from_str(&written).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, &written).unwrap();

    let loaded = Settings::load(&path);
    assert!(
        path.exists(),
        "a valid f7e0f81 file must not be moved aside"
    );
    assert_eq!(toml::Value::try_from(&loaded).unwrap(), expected);
    loaded.save(&path).unwrap();
    let rewritten: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        rewritten, expected,
        "this build added, dropped or changed a setting"
    );
    assert_eq!(Settings::load(&path), loaded);
}

#[test]
fn f7e0f81_queue_snapshot_restores_and_saves_unchanged() {
    let written = fixture("queue.json");
    let snapshot: ytm_player::QueueSnapshot = serde_json::from_str(&written).unwrap();
    let position = snapshot.position_s;
    let queue = ytm_player::Queue::restore(snapshot, 1).unwrap();
    assert_eq!(
        serde_json::to_value(queue.snapshot(position)).unwrap(),
        serde_json::from_str::<serde_json::Value>(&written).unwrap()
    );
}

#[test]
fn f7e0f81_smart_rules_flat_and_nested_read_and_store_unchanged() {
    for name in ["smart-flat.json", "smart-nested.json"] {
        let written = fixture(name);
        let rules = SmartPlaylist::from_json(&written).unwrap();
        // The store writes `serde_json::to_string(&rules.normalized())`.
        assert_eq!(
            serde_json::to_string(&rules.normalized().unwrap()).unwrap(),
            written.trim_end(),
            "{name}"
        );
    }
}
