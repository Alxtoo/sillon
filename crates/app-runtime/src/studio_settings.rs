//! Typed Audio Studio persistence regressions.
#[cfg(test)]
mod tests {
    use crate::settings::Settings;
    #[test]
    fn studio_roundtrip_preserves_provider_secrets_and_clears_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "future = 'keep'\naudio_device = 'old'\n[audio_studio]\nfuture = 42\n[integrations.lastfm]\napi_secret = 'fake-lastfm-secret'\nfuture = 'keep too'\n[dj_prompts]\napi_key = 'fake-dj-key'\n").unwrap();
        let mut s = Settings::load(&path);
        s.audio_studio.enabled = true;
        s.audio_studio.select("Vocal");
        s.audio_studio.save_as("Mine").unwrap();
        s.audio_device = None;
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        let text = std::fs::read_to_string(&path).unwrap();
        let v: toml::Value = toml::from_str(&text).unwrap();
        assert!(v.get("future").is_none());
        assert!(v["audio_studio"].get("future").is_none());
        assert!(v["integrations"]["lastfm"].get("future").is_none());
        assert_eq!(
            v["integrations"]["lastfm"]["api_secret"].as_str(),
            Some("fake-lastfm-secret")
        );
        assert_eq!(v["dj_prompts"]["api_key"].as_str(), Some("fake-dj-key"));
        assert!(v.get("audio_device").is_none());
        s.audio_studio.delete_selected();
        s.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded, s);
        assert!(loaded.audio_studio.user_presets.is_empty());
        assert_eq!(
            loaded.integrations.lastfm.api_secret.as_bytes(),
            b"fake-lastfm-secret"
        );
        assert_eq!(loaded.dj_prompts.api_key.as_bytes(), b"fake-dj-key");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn malformed_sections_and_presets_are_individually_tolerated() {
        for section in [
            "audio_studio = 3",
            "audio_studio = []",
            "[audio_studio]\nenabled = 'yes'\npreamp = nan\nbands = [inf, -inf, 30, -30, 0.26, 0, 0, 0, 0, 0]",
        ] {
            let s: Settings = toml::from_str(&format!("volume = 37\n{section}")).unwrap();
            assert_eq!(s.volume, 37.);
            assert!(!s.audio_studio.enabled);
            assert_eq!(s.audio_studio.preamp, 0.);
            assert!(
                s.audio_studio
                    .bands
                    .iter()
                    .all(|v| v.is_finite() && (-12. ..=12.).contains(v))
            );
        }
        let text = "[audio_studio]\npreamp = 99\nuser_presets = [{name = '', preamp = 0, bands = [0,0,0,0,0,0,0,0,0,0]}, {name = 'Valid', preamp = 1, bands = [0,0,0,0,0,0,0,0,0,0]}, {name = 'VALID', preamp = 2, bands = [0,0,0,0,0,0,0,0,0,0]}, {name = 'bad', preamp = inf, bands = [0,0,0,0,0,0,0,0,0,0]}, {name = 'bad shape', bands = [1]}, {name = 'Also valid', preamp = 0, bands = [0,0,0,0,0,0,0,0,0,0]}]";
        let s: Settings = toml::from_str(text).unwrap();
        assert_eq!(s.audio_studio.preamp, 6.);
        assert_eq!(
            s.audio_studio
                .user_presets
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Valid", "Also valid"]
        );
    }
}
