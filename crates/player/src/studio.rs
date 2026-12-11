//! Fixed-band Audio Studio settings and the single mpv/lavfi chain builder.
use serde::{Deserialize, Deserializer, Serialize};

pub const FREQUENCIES: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const CUSTOM: &str = "Custom (modified)";
pub const MAX_PRESETS: usize = 20;
pub const FALLBACK_STATUS: &str = "Equalizer couldn't be applied — playing without it";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub preamp: f64,
    pub bands: [f64; 10],
}

pub fn builtins() -> Vec<Preset> {
    [
        ("Flat", [0.; 10]),
        ("Bass boost", [4., 4., 3., 1.5, 0., 0., 0., 0., 0., 0.]),
        ("Treble boost", [0., 0., 0., 0., 0., 0., 1., 2., 3., 4.]),
        ("Vocal", [-2., -2., -1., 0., 1., 3., 3., 1., 0., -1.]),
        ("Acoustic", [1., 1., 0., 0., 1., 1.5, 2., 2., 1., 0.]),
        ("Electronic", [4., 3., 1., 0., -1., -1., 0., 2., 3., 2.]),
        ("Late night", [-3., -2., -1., 0., 1., 1.5, 1., 0., 0., 0.]),
    ]
    .into_iter()
    .map(|(name, bands)| Preset {
        name: name.into(),
        preamp: 0.,
        bands,
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StudioSettings {
    pub enabled: bool,
    pub preamp: f64,
    pub bands: [f64; 10],
    pub prevent_clipping: bool,
    pub selected_preset: String,
    pub user_presets: Vec<Preset>,
}

impl Default for StudioSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp: 0.,
            bands: [0.; 10],
            prevent_clipping: true,
            selected_preset: "Flat".into(),
            user_presets: Vec::new(),
        }
    }
}

pub fn gain(value: f64, max: f64) -> f64 {
    if value.is_finite() {
        (value.clamp(-12., max) * 2.).round() / 2. + 0.
    } else {
        0.
    }
}

fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.chars().count()) && !name.chars().any(char::is_control)
}

impl StudioSettings {
    pub fn sanitize(&mut self) {
        self.preamp = gain(self.preamp, 6.);
        self.bands = self.bands.map(|v| gain(v, 12.));
        let mut names: std::collections::HashSet<_> =
            builtins().iter().map(|p| p.name.to_lowercase()).collect();
        names.insert(CUSTOM.to_lowercase());
        self.user_presets.retain_mut(|p| {
            p.name = p.name.trim().to_owned();
            valid_name(&p.name)
                && p.preamp.is_finite()
                && (-12. ..=6.).contains(&p.preamp)
                && p.bands
                    .iter()
                    .all(|v| v.is_finite() && (-12. ..=12.).contains(v))
                && names.insert(p.name.to_lowercase())
        });
        self.user_presets.truncate(MAX_PRESETS);
        for p in &mut self.user_presets {
            p.preamp = gain(p.preamp, 6.);
            p.bands = p.bands.map(|v| gain(v, 12.));
        }
        let selected = self
            .presets()
            .into_iter()
            .find(|p| p.name == self.selected_preset);
        if !selected.is_some_and(|p| p.preamp == self.preamp && p.bands == self.bands) {
            self.selected_preset = CUSTOM.into();
        }
    }

    pub fn presets(&self) -> Vec<Preset> {
        let mut presets = builtins();
        presets.extend(self.user_presets.clone());
        presets
    }

    pub fn select(&mut self, name: &str) -> bool {
        let Some(p) = self.presets().into_iter().find(|p| p.name == name) else {
            return false;
        };
        self.preamp = p.preamp;
        self.bands = p.bands;
        self.selected_preset = p.name;
        true
    }

    pub fn save_as(&mut self, name: &str) -> Result<(), &'static str> {
        let name = self.checked_name(name)?;
        if self.user_presets.len() >= MAX_PRESETS {
            return Err("You can save up to 20 presets.");
        }
        self.user_presets.push(Preset {
            name: name.clone(),
            preamp: self.preamp,
            bands: self.bands,
        });
        self.selected_preset = name;
        Ok(())
    }

    fn checked_name(&self, name: &str) -> Result<String, &'static str> {
        let name = name.trim();
        if !valid_name(name) {
            return Err("Use a name of 1–40 characters, without control characters.");
        }
        if name.to_lowercase() == CUSTOM.to_lowercase()
            || self
                .presets()
                .iter()
                .any(|p| p.name.to_lowercase() == name.to_lowercase())
        {
            return Err("A preset with that name already exists.");
        }
        Ok(name.into())
    }

    pub fn rename(&mut self, name: &str) -> Result<(), &'static str> {
        if !valid_name(name.trim()) {
            return Err("Use a name of 1–40 characters, without control characters.");
        }
        let Some(index) = self
            .user_presets
            .iter()
            .position(|p| p.name == self.selected_preset)
        else {
            return Err("Select a user preset to rename.");
        };
        let name = if name.trim().to_lowercase() == self.selected_preset.to_lowercase() {
            name.trim().to_owned()
        } else {
            self.checked_name(name)?
        };
        let p = &mut self.user_presets[index];
        p.name = name.clone();
        self.selected_preset = name;
        Ok(())
    }

    pub fn delete_selected(&mut self) {
        self.user_presets.retain(|p| p.name != self.selected_preset);
        self.selected_preset = CUSTOM.into();
    }
}

// Decode fields and presets independently: a malformed entry cannot discard its valid siblings.
impl<'de> Deserialize<'de> for StudioSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let mut s = Self::default();
        if let Some(v) = value.get("enabled").and_then(|v| v.as_bool()) {
            s.enabled = v;
        }
        if let Some(v) = value.get("prevent_clipping").and_then(|v| v.as_bool()) {
            s.prevent_clipping = v;
        }
        if let Some(v) = value.get("preamp").and_then(|v| v.as_f64()) {
            s.preamp = v;
        }
        if let Some(v) = value
            .get("bands")
            .and_then(|v| v.as_array())
            .filter(|v| v.len() == 10)
        {
            for (band, v) in s.bands.iter_mut().zip(v) {
                *band = v.as_f64().unwrap_or(0.);
            }
        }
        if let Some(v) = value.get("selected_preset").and_then(|v| v.as_str()) {
            s.selected_preset = v.into();
        }
        if let Some(v) = value.get("user_presets").and_then(|v| v.as_array()) {
            s.user_presets = v
                .iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect();
        }
        s.sanitize();
        Ok(s)
    }
}

/// Global Studio `af` value; per-file normalization belongs to mpv's mixer.
pub fn audio_filter_chain(studio: &StudioSettings) -> Option<String> {
    let mut filters = Vec::new();
    if studio.enabled {
        let preamp = gain(studio.preamp, 6.);
        let bands = studio.bands.map(|v| gain(v, 12.));
        let boost = (bands.into_iter().fold(f64::NEG_INFINITY, f64::max) + preamp).max(0.);
        if preamp != 0. {
            filters.push(format!("volume={preamp:.2}dB"));
        }
        if studio.prevent_clipping && boost > 0. {
            filters.push(format!("volume=-{boost:.2}dB"));
        }
        for (frequency, gain) in FREQUENCIES.into_iter().zip(bands) {
            if gain != 0. {
                // One octave matches the spacing of the fixed graphic-EQ bands.
                filters.push(format!("equalizer=f={frequency}:t=o:w=1:g={gain:.2}"));
            }
        }
        if studio.prevent_clipping && boost > 0. {
            // Disable automatic makeup gain; compensate the 5 ms lookahead latency.
            filters.push("alimiter=limit=0.95:attack=5:release=50:level=false:latency=true".into());
        }
    }
    (!filters.is_empty()).then(|| format!("lavfi=[{}]", filters.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_enforce_character_limit_even_for_case_only_rename() {
        let mut s = StudioSettings::default();
        let name = "İ".repeat(40);
        s.save_as(&name).unwrap();
        assert!(s.rename(&name.to_lowercase()).is_err());
        assert_eq!(s.selected_preset, name);
        assert!(s.save_as(&"x".repeat(41)).is_err());
        assert!(s.save_as("  ").is_err());
        assert!(s.save_as("bad\nname").is_err());
        s.rename("Personal").unwrap();
        s.rename("PERSONAL").unwrap();
        assert_eq!(s.selected_preset, "PERSONAL");
    }
    #[test]
    fn chain_matrix_order_headroom_and_stable_format() {
        let mut s = StudioSettings {
            preamp: 2.,
            bands: [0.; 10],
            ..Default::default()
        };
        s.bands[2] = 3.5;
        assert_eq!(audio_filter_chain(&s), None);
        s.enabled = true;
        let tail = "volume=2.00dB,volume=-5.50dB,equalizer=f=125:t=o:w=1:g=3.50,alimiter=limit=0.95:attack=5:release=50:level=false:latency=true";
        assert_eq!(audio_filter_chain(&s), Some(format!("lavfi=[{tail}]")));
        s.prevent_clipping = false;
        assert_eq!(
            audio_filter_chain(&s).unwrap(),
            "lavfi=[volume=2.00dB,equalizer=f=125:t=o:w=1:g=3.50]"
        );
        s.prevent_clipping = true;
        s.preamp = -4.;
        assert!(!audio_filter_chain(&s).unwrap().contains("alimiter"));
        s.bands = [0.; 10];
        s.preamp = -0.;
        assert_eq!(audio_filter_chain(&s), None);
    }
    #[test]
    fn bounds_nonfinite_and_presets() {
        let mut s = StudioSettings {
            preamp: f64::INFINITY,
            bands: [f64::NAN, -100., 100., 0.24, 0.26, 0., 0., 0., 0., 0.],
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.preamp, 0.);
        assert_eq!(&s.bands[..5], &[0., -12., 12., 0., 0.5]);
        for i in 0..22 {
            s.user_presets.push(Preset {
                name: format!("Preset {i}"),
                preamp: 0.,
                bands: [0.; 10],
            });
        }
        s.user_presets.insert(
            0,
            Preset {
                name: "flat".into(),
                preamp: 0.,
                bands: [0.; 10],
            },
        );
        s.user_presets.insert(
            0,
            Preset {
                name: "".into(),
                preamp: 0.,
                bands: [0.; 10],
            },
        );
        s.user_presets.insert(
            0,
            Preset {
                name: "invalid".into(),
                preamp: f64::NAN,
                bands: [0.; 10],
            },
        );
        s.sanitize();
        assert_eq!(s.user_presets.len(), 20);
        assert_eq!(s.user_presets[0].name, "Preset 0");
        assert!(s.save_as("other").is_err());
        assert!(s.save_as("FLAT").is_err());
    }
}
