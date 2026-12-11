use std::path::{Path, PathBuf};
use ytm_extensions::manifest::*;

fn scratch() -> tempfile::TempDir {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/extension-fixtures");
    std::fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}
fn manifest() -> String {
    "id='fake-ext'\nname='Fake'\nversion='1.0.0'\napi_version=1\nnode='main.mjs'\ncapabilities=['events.track']\n".into()
}
fn fixture(dir: &Path, text: &str) -> PathBuf {
    let folder = dir.join("fake-ext");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("main.mjs"), "").unwrap();
    std::fs::write(folder.join("extension.toml"), text).unwrap();
    folder
}
#[test]
fn validates_every_field_and_path_boundary() {
    let temp = scratch();
    assert!(validate(&fixture(temp.path(), &manifest())).is_ok());
    let invalid = [
        manifest().replace("fake-ext", "Bad"),
        manifest().replace("fake-ext", "wrong-folder"),
        manifest().replace("name='Fake'", "name=''"),
        manifest().replace("name='Fake'", &format!("name='{}'", "x".repeat(61))),
        format!("{}description='{}'", manifest(), "x".repeat(201)),
        manifest().replace("version='1.0.0'", "version=''"),
        manifest().replace("api_version=1", "api_version=2"),
        format!("{}unknown=true", manifest()),
        manifest().replace("events.track", "file.read"),
        manifest().replace("node='main.mjs'\n", ""),
        format!("{}command='fake.exe'", manifest()),
        manifest().replace("node='main.mjs'", "node='../main.mjs'"),
        manifest().replace("node='main.mjs'", "node='C:/fake.exe'"),
        manifest().replace("node='main.mjs'", "node='/fake.exe'"),
        manifest().replace("node='main.mjs'", "node='main.mjs:stream'"),
        manifest().replace("node='main.mjs'", "node='missing.mjs'"),
        manifest().replace("node='main.mjs'", "command='main.mjs'"),
        format!("{}args=[{}]", manifest(), vec!["'x'"; 17].join(",")),
        format!("{}args=['{}']", manifest(), "x".repeat(201)),
        format!("{}args=[\"\\u0000\"]", manifest()),
        format!("{}#{}", manifest(), "x".repeat(16 * 1024)),
    ];
    for input in invalid {
        assert!(validate(&fixture(temp.path(), &input)).is_err(), "{input}");
    }
    let path = fixture(temp.path(), &manifest());
    std::fs::write(path.join("extension.toml"), [0xff]).unwrap();
    assert!(validate(&path).is_err());
    for id in ["aa", &"x".repeat(41), "abc_", "a b", "Äbc"] {
        assert!(!valid_id(id));
    }
    for id in ["abc", "123", "a-b", &"x".repeat(40)] {
        assert!(valid_id(id));
    }
}
#[test]
fn junctions_anywhere_in_folder_are_rejected() {
    let temp = scratch();
    let outside = scratch();
    let folder = fixture(temp.path(), &manifest());
    let junction = folder.canonicalize().unwrap().join("escape");
    let target = outside.path().canonicalize().unwrap();
    // Native junctions don't need Developer Mode or symlink privilege.
    let result = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(validate(&folder).unwrap_err().contains("Reparse"));
    std::fs::remove_dir(&junction).unwrap(); // Removes the junction itself, never the target.
}
#[test]
fn scan_is_bounded_and_capability_changes_disable_without_regranting() {
    let temp = scratch();
    for i in 0..25 {
        std::fs::create_dir(temp.path().join(format!("ext-{i}"))).unwrap();
    }
    assert_eq!(scan(temp.path()).len(), 20);
    let temp = scratch();
    fixture(temp.path(), &manifest());
    let mut prefs = Preferences::new();
    let old = [Capability::Track].into();
    prefs.insert(
        "fake-ext".into(),
        Consent {
            enabled: true,
            capabilities: old,
        },
    );
    reconcile(&mut prefs, &scan(temp.path()));
    assert!(prefs["fake-ext"].enabled);
    fixture(
        temp.path(),
        &manifest().replace("'events.track'", "'events.track','commands.playback'"),
    );
    reconcile(&mut prefs, &scan(temp.path()));
    assert!(!prefs["fake-ext"].enabled);
    assert!(
        !prefs["fake-ext"]
            .capabilities
            .contains(&Capability::ControlPlayback)
    );
    assert!(Preferences::default().is_empty());
}
#[test]
fn shipped_sample_validates() {
    let sample =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/extensions/track-logger");
    let v = validate(&sample).unwrap();
    assert_eq!(v.manifest.capabilities, [Capability::Track].into());
}
