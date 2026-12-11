//! Persisted mini-player geometry; positions are logical offsets from a monitor work area.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(deserialize_with = "crate::settings::deserialize_or_true")]
    pub keep_on_top: bool,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub last_mini: bool,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub position: Option<Position>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keep_on_top: true,
            last_mini: false,
            position: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
    pub monitor: String,
}

impl Settings {
    pub fn sanitize(&mut self) {
        if let Some(p) = &mut self.position {
            if !p.x.is_finite() || !p.y.is_finite() {
                self.position = None;
                return;
            }
            p.x = p.x.clamp(-100_000., 100_000.);
            p.y = p.y.clamp(-100_000., 100_000.);
            p.monitor = p
                .monitor
                .chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect();
        }
    }
}

#[derive(Debug, Clone)]
pub struct Monitor {
    pub name: String,
    /// Physical work area (including negative virtual-desktop coordinates).
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub primary: bool,
}

/// Persist a physical outer origin as a logical offset from `monitor`'s work area.
pub fn position_on(monitor: &Monitor, x: f64, y: f64) -> Position {
    Position {
        x: (x - monitor.x) / monitor.scale,
        y: (y - monitor.y) / monitor.scale,
        monitor: monitor.name.clone(),
    }
}

/// Return physical coordinates. Require half the outer window to remain on its monitor.
pub fn placement(
    saved: Option<&Position>,
    monitors: &[Monitor],
    size: (f64, f64),
) -> Option<(f64, f64)> {
    let usable =
        |m: &&Monitor| m.scale.is_finite() && m.scale > 0. && m.width > 0. && m.height > 0.;
    if let Some(p) = saved.filter(|p| p.x.is_finite() && p.y.is_finite())
        && let Some(m) = monitors.iter().filter(usable).find(|m| m.name == p.monitor)
    {
        let (w, h) = (size.0 * m.scale, size.1 * m.scale);
        let (x, y) = (p.x * m.scale, p.y * m.scale);
        let visible = ((x + w).min(m.width) - x.max(0.)).max(0.)
            * ((y + h).min(m.height) - y.max(0.)).max(0.);
        if visible >= w * h * 0.5 {
            return Some((m.x + x, m.y + y));
        }
    }
    let m = monitors
        .iter()
        .filter(usable)
        .find(|m| m.primary)
        .or_else(|| monitors.iter().find(usable))?;
    Some((
        m.x + (m.width - (size.0 + 16.) * m.scale).max(0.),
        m.y + (m.height - (size.1 + 16.) * m.scale).max(0.),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn monitors() -> Vec<Monitor> {
        vec![
            Monitor {
                name: "primary".into(),
                x: 0.,
                y: 0.,
                width: 1920.,
                height: 1040.,
                scale: 1.,
                primary: true,
            },
            Monitor {
                name: "left".into(),
                x: -2240.,
                y: -100.,
                width: 2240.,
                height: 1300.,
                scale: 1.75,
                primary: false,
            },
        ]
    }
    #[test]
    fn removed_monitor_and_resolution_change_use_primary_work_area() {
        let m = monitors();
        let fallback = placement(None, &m, (360., 144.)).unwrap();
        assert_eq!(fallback, (1544., 880.));
        for monitor in ["removed", "primary"] {
            assert_eq!(
                placement(
                    Some(&Position {
                        x: 3000.,
                        y: 0.,
                        monitor: monitor.into()
                    }),
                    &m,
                    (360., 144.)
                ),
                Some(fallback)
            );
        }
        assert_eq!(placement(None, &[], (360., 144.)), None);
    }
    #[test]
    fn negative_coordinates_mixed_dpi_and_half_visible_boundary() {
        let m = monitors();
        let mut p = Position {
            x: 100.,
            y: 100.,
            monitor: "left".into(),
        };
        assert_eq!(placement(Some(&p), &m, (360., 144.)), Some((-2065., 75.)));
        p.x = -180.;
        p.y = 0.;
        assert_eq!(placement(Some(&p), &m, (360., 144.)), Some((-2555., -100.)));
        p.x = -181.;
        assert_eq!(
            placement(Some(&p), &m, (360., 144.)),
            placement(None, &m, (360., 144.))
        );
    }

    #[test]
    fn captured_position_restores_on_its_mixed_dpi_monitor() {
        // P11.6b: a window moved to the 168-DPI monitor reopens there, not centred on primary.
        let m = monitors();
        for (monitor, x, y) in [
            (&m[1], -2065., 75.),
            (&m[1], -1890., 600.),
            (&m[0], 37., 250.),
        ] {
            let saved = position_on(monitor, x, y);
            assert_eq!(saved.monitor, monitor.name);
            assert_eq!(placement(Some(&saved), &m, (416., 219.)), Some((x, y)));
        }
    }

    #[test]
    fn clearing_a_persisted_dj_ramp_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.toml");
        let mut settings = crate::settings::Settings::default();
        settings.dj.second_half_discovery = Some(4);
        settings.save(&path).unwrap();
        let mut settings = crate::settings::Settings::load(&path);
        settings.dj.second_half_discovery = None;
        settings.save(&path).unwrap();
        assert_eq!(
            crate::settings::Settings::load(&path)
                .dj
                .second_half_discovery,
            None
        );
    }

    #[test]
    fn persistence_roundtrip_clamping_and_secret_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.toml");
        std::fs::write(&path, "[mini_player]\nkeep_on_top = false\nlast_mini = true\n[mini_player.position]\nx = -200000.0\ny = 200000.0\nmonitor = 'synthetic'\n[integrations.lastfm]\napi_secret = 'fake-lastfm-\\é'\n[dj_prompts]\napi_key = 'fake-dj-\\é'\n").unwrap();
        let mut s = crate::settings::Settings::load(&path);
        assert!(!s.mini_player.keep_on_top && s.mini_player.last_mini);
        let position = s.mini_player.position.as_ref().unwrap();
        assert_eq!((position.x, position.y), (-100_000., 100_000.));
        for position in [s.mini_player.position.clone(), None] {
            s.mini_player.position = position;
            s.save(&path).unwrap();
            let loaded = crate::settings::Settings::load(&path);
            assert_eq!(loaded, s);
            assert_eq!(
                loaded.integrations.lastfm.api_secret.as_bytes(),
                "fake-lastfm-\\é".as_bytes()
            );
            assert_eq!(
                loaded.dj_prompts.api_key.as_bytes(),
                "fake-dj-\\é".as_bytes()
            );
        }
    }

    #[test]
    fn invalid_preferences_fall_back_without_losing_siblings() {
        let s: crate::settings::Settings = toml::from_str(
            "volume = 42.0\n[mini_player]\nkeep_on_top = 'bad'\nlast_mini = true\nposition = 2",
        )
        .unwrap();
        assert_eq!(s.volume, 42.);
        assert!(s.mini_player.keep_on_top && s.mini_player.last_mini);
        assert!(s.mini_player.position.is_none());
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut s = Settings {
                position: Some(Position {
                    x: invalid,
                    y: 0.,
                    monitor: "fake".into(),
                }),
                ..Default::default()
            };
            s.sanitize();
            assert!(s.position.is_none());
        }
        assert!(Settings::default().keep_on_top);
    }
}
