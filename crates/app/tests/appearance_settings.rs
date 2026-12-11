//! Persistence probes use only synthetic config files in temporary directories.
use ytm_app::settings::Settings;

const OLD: &str = "audio_device = 'synthetic-device'\nvolume = 37.0\nnormalization = false\n[[pinned]]\nid = 'PLsynthetic'\ntitle = 'Synthetic'\n";

fn round_trip(extra: &str) -> toml::Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, format!("{OLD}{extra}")).unwrap();
    let settings = Settings::load(&path);
    assert!(path.exists(), "appearance must not quarantine the config");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(settings.audio_device.as_deref(), Some("synthetic-device"));
    assert_eq!(settings.volume, 37.0);
    assert!(!settings.normalization);
    assert_eq!(settings.pinned.len(), 1);
    assert_eq!(settings.pinned[0].id, "PLsynthetic");
    assert_eq!(settings.pinned[0].title, "Synthetic");
    settings.save(&path).unwrap();
    assert_eq!(Settings::load(&path), settings);
    toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn old_config_gains_appearance_defaults_without_losing_audio_or_pins() {
    let saved = round_trip("");
    assert_eq!(saved["appearance"]["motion"].as_str(), Some("system"));
    assert_eq!(
        saved["appearance"]
            .get("accent_source")
            .and_then(toml::Value::as_str),
        Some("fixed")
    );
    assert_eq!(saved["appearance"]["theme"].as_str(), Some("midnight"));
    assert_eq!(saved["appearance"]["accent"].as_str(), Some("steel"));
    assert_eq!(saved["appearance"]["density"].as_str(), Some("comfortable"));
    assert_eq!(saved["appearance"]["radius"].as_str(), Some("default"));
    assert_eq!(saved["appearance"]["text_scale"].as_integer(), Some(100));
    // The sidebar is always the rail; no choice is persisted.
    assert!(saved["appearance"].get("sidebar").is_none());
}

#[test]
fn motion_round_trips_and_invalid_values_default_independently() {
    for (value, expected) in [
        ("'system'", "system"),
        ("'reduced'", "reduced"),
        ("'full'", "full"),
        ("'future'", "system"),
        ("false", "system"),
        ("7", "system"),
        ("[]", "system"),
        ("{}", "system"),
    ] {
        let saved = round_trip(&format!("[appearance]\nmotion={value}\naccent='rose'\n"));
        assert_eq!(saved["appearance"]["motion"].as_str(), Some(expected));
        assert_eq!(saved["appearance"]["accent"].as_str(), Some("rose"));
    }
}

#[test]
fn artwork_source_round_trips_and_invalid_values_default_independently() {
    for (value, expected) in [
        ("'artwork'", "artwork"),
        ("'fixed'", "fixed"),
        ("'future'", "fixed"),
        ("false", "fixed"),
        ("7", "fixed"),
        ("[]", "fixed"),
        ("{}", "fixed"),
    ] {
        let saved = round_trip(&format!(
            "[appearance]\naccent_source={value}\naccent='rose'\ntheme='midnight'\n"
        ));
        assert_eq!(
            saved["appearance"]
                .get("accent_source")
                .and_then(toml::Value::as_str),
            Some(expected)
        );
        assert_eq!(saved["appearance"]["accent"].as_str(), Some("rose"));
        assert_eq!(saved["appearance"]["theme"].as_str(), Some("midnight"));
    }
}

#[test]
fn customization_round_trips_and_sanitizes_fields_independently() {
    for theme in ["obsidian", "graphite", "midnight"] {
        for radius in ["subtle", "default", "round"] {
            for scale in [90, 100, 110, 120] {
                let saved = round_trip(&format!(
                    "[appearance]\ntheme='{theme}'\nradius='{radius}'\ntext_scale={scale}\nsidebar='rail'\n"
                ));
                assert_eq!(saved["appearance"]["theme"].as_str(), Some(theme));
                assert_eq!(saved["appearance"]["radius"].as_str(), Some(radius));
                assert_eq!(saved["appearance"]["text_scale"].as_integer(), Some(scale));
                // A legacy sidebar key loads and is dropped on save.
                assert!(saved["appearance"].get("sidebar").is_none());
            }
        }
    }
    for (input, expected) in [
        ("89", 90),
        ("96", 100),
        ("105", 100),
        ("116", 120),
        ("125", 120),
        ("84", 100),
        ("126", 100),
        ("-1", 100),
        ("999999", 100),
        ("1.2", 100),
        ("'120'", 100),
        ("[]", 100),
        ("{}", 100),
        ("false", 100),
    ] {
        let saved = round_trip(&format!(
            "[appearance]\ntheme='midnight'\ntext_scale={input}\nradius=false\nsidebar=[]\n"
        ));
        assert_eq!(saved["appearance"]["theme"].as_str(), Some("midnight"));
        assert_eq!(saved["appearance"]["radius"].as_str(), Some("default"));
        assert!(saved["appearance"].get("sidebar").is_none());
        assert_eq!(
            saved["appearance"]["text_scale"].as_integer(),
            Some(expected),
            "{input}"
        );
    }
}

#[test]
fn appearance_partial_unknown_keys_and_all_fields_round_trip() {
    for accent in ["steel", "brass", "sage", "teal", "iris", "rose", "#aBcDeF"] {
        let saved = round_trip(&format!(
            "[appearance]\ntheme = 'obsidian'\naccent = '{accent}'\ndensity = 'compact'\nfuture = 7\n"
        ));
        assert_eq!(saved["appearance"]["theme"].as_str(), Some("obsidian"));
        assert_eq!(
            saved["appearance"]["accent"].as_str(),
            Some(accent.to_lowercase().as_str())
        );
        assert_eq!(saved["appearance"]["density"].as_str(), Some("compact"));
    }
    let saved = round_trip("[appearance]\naccent = 'sage'\n");
    assert_eq!(saved["appearance"]["theme"].as_str(), Some("midnight"));
    assert_eq!(saved["appearance"]["density"].as_str(), Some("comfortable"));
}

#[test]
fn appearance_invalid_values_preserve_the_config_and_other_preferences() {
    for (field, default, bad_values) in [
        (
            "radius",
            "default",
            vec!["'future'", "7", "false", "[]", "{}"],
        ),
        (
            "theme",
            "midnight",
            vec!["'future'", "7", "false", "[]", "{}"],
        ),
        (
            "accent",
            "steel",
            vec![
                "'red'",
                "'#FFF'",
                "'E0A84F'",
                "'#GG0000'",
                "'#00000000'",
                "'#é0000'",
                "3",
                "true",
                "[]",
                "{}",
            ],
        ),
        (
            "density",
            "comfortable",
            vec!["'dense'", "7", "false", "[]", "{}"],
        ),
    ] {
        for value in bad_values {
            let saved = round_trip(&format!("[appearance]\n{field} = {value}\n"));
            assert_eq!(
                saved["appearance"][field].as_str(),
                Some(default),
                "{field}={value}"
            );
        }
    }
}

#[test]
fn malformed_block_and_one_bad_field_do_not_discard_valid_neighbours() {
    for value in ["7", "false", "'compact'", "[]"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, format!("appearance = {value}\n{OLD}")).unwrap();
        let loaded = Settings::load(&path);
        assert!(path.exists());
        assert_eq!(loaded.volume, 37.0);
        assert_eq!(loaded.pinned.len(), 1);
        assert_eq!(loaded.appearance, Default::default());
    }
    let saved = round_trip(
        "[appearance]\ntheme = 7\naccent = 'teal'\ndensity = 'compact'\nfuture = { nested = [1, 2] }\n",
    );
    assert_eq!(saved["appearance"]["theme"].as_str(), Some("midnight"));
    assert_eq!(saved["appearance"]["accent"].as_str(), Some("teal"));
    assert_eq!(saved["appearance"]["density"].as_str(), Some("compact"));
}

#[test]
fn each_invalid_field_preserves_all_six_customized_neighbours() {
    let customized: toml::Table = toml::from_str(
        "theme='midnight'\naccent='#aBcDeF'\ndensity='compact'\nradius='round'\n\
         text_scale=120\naccent_source='artwork'\nmotion='reduced'\n",
    )
    .unwrap();
    let defaults = toml::Value::try_from(ytm_app::settings::AppearanceSettings::default()).unwrap();
    let expected = round_trip(&format!(
        "[appearance]\n{}",
        toml::to_string(&customized).unwrap()
    ));
    let mut normalized = customized.clone();
    normalized.insert("accent".into(), toml::Value::String("#abcdef".into()));
    assert_eq!(expected["appearance"], toml::Value::Table(normalized));
    for field in customized.keys() {
        let mut mixed = customized.clone();
        mixed.insert(field.clone(), toml::Value::Array(vec![]));
        let saved = round_trip(&format!(
            "[appearance]\n{}",
            toml::to_string(&mixed).unwrap()
        ));
        for neighbour in customized.keys() {
            assert_eq!(
                &saved["appearance"][neighbour],
                if neighbour == field {
                    &defaults[neighbour]
                } else {
                    &expected["appearance"][neighbour]
                },
                "invalid {field}, checking {neighbour}"
            );
        }
    }
}

#[test]
fn legacy_sidebar_values_of_any_type_load_and_are_dropped() {
    for value in ["'full'", "'rail'", "'future'", "7", "false", "[]", "{}"] {
        let saved = round_trip(&format!(
            "[appearance]\nsidebar = {value}\ntheme = 'midnight'\ndensity = 'compact'\n"
        ));
        assert!(saved["appearance"].get("sidebar").is_none(), "{value}");
        assert_eq!(saved["appearance"]["theme"].as_str(), Some("midnight"));
        assert_eq!(saved["appearance"]["density"].as_str(), Some("compact"));
    }
}
