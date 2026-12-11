//! Pure appearance resolution. Packed colours are ARGB, independent of Slint.
use crate::settings::{AppearanceSettings, Density};

/// Read before the first frame and refreshed by the native motion subclass
/// when Windows broadcasts an animation preference change.
pub fn system_reduced_motion() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        };
        use windows::core::BOOL;
        let mut animations = BOOL(1);
        // SAFETY: the GET operation writes one BOOL to a valid, live pointer.
        let result = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut animations as *mut BOOL).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        result.is_ok() && !animations.as_bool()
    }
    #[cfg(not(windows))]
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub background: u32,
    pub surface: u32,
    pub elevated: u32,
    pub hover: u32,
    pub pressed: u32,
    pub selected: u32,
    pub border: u32,
    pub text: u32,
    pub text_muted: u32,
    pub text_faint: u32,
    pub text_disabled: u32,
    pub danger: u32,
    /// Decorative fill for the unplayed part of the level-bar seek strip.
    pub unplayed: u32,
    pub scrim: u32,
    pub shadow: u32,
}

const THEMES: &[(&str, &str, ThemePalette)] = &[
    (
        "obsidian",
        "Obsidian",
        ThemePalette {
            background: 0xff12151c,
            surface: 0xff181c25,
            elevated: 0xff20252f,
            hover: 0xff272d39,
            pressed: 0xff2d3442,
            selected: 0xff2e3544,
            border: 0xff2a303c,
            text: 0xffece7dd,
            text_muted: 0xffa0a5b1,
            text_faint: 0xff6d7382,
            text_disabled: 0xff4c5260,
            danger: 0xffe5675b,
            unplayed: 0xff3c4351,
            scrim: 0xa0000000,
            shadow: 0x40000000,
        },
    ),
    (
        "graphite",
        "Graphite",
        ThemePalette {
            background: 0xff141414,
            surface: 0xff1b1b1c,
            elevated: 0xff232325,
            hover: 0xff2b2b2e,
            pressed: 0xff323236,
            selected: 0xff34343a,
            border: 0xff2e2e32,
            text: 0xffedeae4,
            text_muted: 0xffa6a4a0,
            text_faint: 0xff75736f,
            text_disabled: 0xff52514e,
            danger: 0xffe5675b,
            unplayed: 0xff434348,
            scrim: 0xa0000000,
            shadow: 0x40000000,
        },
    ),
    (
        "midnight",
        "Midnight",
        ThemePalette {
            background: 0xff0b0f1a,
            surface: 0xff111628,
            elevated: 0xff181e33,
            hover: 0xff20273f,
            pressed: 0xff272f4a,
            selected: 0xff29324f,
            border: 0xff252d47,
            text: 0xffe6e8f2,
            text_muted: 0xff9da3bd,
            text_faint: 0xff6a718e,
            text_disabled: 0xff4a5069,
            danger: 0xffef7070,
            unplayed: 0xff3a4468,
            scrim: 0xa0000000,
            shadow: 0x40000000,
        },
    ),
];

pub const ACCENT_PRESETS: &[(&str, u32)] = &[
    ("steel", 0x8ea6d9),
    ("brass", 0xe0a84f),
    ("sage", 0x8fbf8a),
    ("teal", 0x4fb8c4),
    ("iris", 0x9a8cf0),
    ("rose", 0xe58aa5),
];

/// Available themes in display order, from the resolver's own table.
pub fn theme_choices() -> Vec<(&'static str, &'static str)> {
    THEMES.iter().map(|(id, label, _)| (*id, *label)).collect()
}

pub fn theme_palette(id: &str) -> Option<ThemePalette> {
    THEMES
        .iter()
        .find(|(name, _, _)| *name == id)
        .map(|(_, _, palette)| *palette)
}

pub fn accent_rgb(id: &str) -> Option<u32> {
    ACCENT_PRESETS
        .iter()
        .find(|(name, _)| *name == id)
        .map(|(_, rgb)| *rgb)
        .or_else(|| {
            let hex = id.strip_prefix('#')?;
            (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u32::from_str_radix(hex, 16).ok())
                .flatten()
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppearanceView {
    pub settings: AppearanceSettings,
    pub palette: ThemePalette,
    pub accent: u32,
    pub accent_hover: u32,
    pub focus: u32,
    pub on_accent: u32,
    pub compact: bool,
}

impl AppearanceView {
    /// Keep a playing title legible on the selected row even with a dark artwork accent.
    pub fn accent_on_selected(&self) -> u32 {
        let mut ink = self.accent;
        while ink != 0xffffffff && contrast(ink, self.palette.selected) < 4.5 {
            ink = shift_channels(ink, [1; 3]);
        }
        ink
    }
}

impl From<&AppearanceSettings> for AppearanceView {
    fn from(settings: &AppearanceSettings) -> Self {
        let mut settings = settings.clone();
        settings.sanitize();
        let palette = theme_palette(&settings.theme).unwrap();
        let accent = 0xff000000 | accent_rgb(&settings.accent).unwrap();
        let dark = 0xff1a1408;
        let on_accent = if contrast(accent, dark) >= contrast(accent, palette.text) {
            dark
        } else {
            palette.text
        };
        let accent = readable_fill(accent, on_accent);
        let nominal_hover = shift_channels(accent, [10, 17, 23]);
        let accent_hover = if contrast(nominal_hover, on_accent) >= 4.5 {
            nominal_hover
        } else {
            // Start a full hover step away from the foreground, not just at the threshold.
            let direction = if on_accent == dark { 1 } else { -1 };
            readable_fill(
                shift_channels(accent, [10 * direction, 17 * direction, 23 * direction]),
                on_accent,
            )
        };
        Self {
            palette,
            accent,
            accent_hover,
            focus: visible_focus(accent, &palette),
            on_accent,
            compact: settings.density == Density::Compact,
            settings,
        }
    }
}

fn shift_channels(rgb: u32, increments: [i16; 3]) -> u32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    u32::from_be_bytes([
        255,
        (i16::from(r) + increments[0]).clamp(0, 255) as u8,
        (i16::from(g) + increments[1]).clamp(0, 255) as u8,
        (i16::from(b) + increments[2]).clamp(0, 255) as u8,
    ])
}

fn readable_fill(mut fill: u32, foreground: u32) -> u32 {
    let direction = if luminance(fill) > luminance(foreground) {
        1
    } else {
        -1
    };
    // The prescribed foregrounds reach 4.5:1 at white or black, respectively.
    for _ in 0..255 {
        if contrast(fill, foreground) >= 4.5 {
            break;
        }
        fill = shift_channels(fill, [direction; 3]);
    }
    fill
}

fn visible_focus(accent: u32, palette: &ThemePalette) -> u32 {
    let fills = [
        palette.background,
        palette.surface,
        palette.elevated,
        palette.hover,
    ];
    let mut focus = shift_channels(accent, [18, 28, 30]);
    loop {
        if fills.iter().all(|&fill| contrast(focus, fill) >= 3.0) {
            return focus;
        }
        if focus == 0xffffffff {
            return palette.text;
        }
        focus = shift_channels(focus, [1; 3]);
    }
}

fn luminance(rgb: u32) -> f64 {
    let [_, r, g, b] = rgb.to_be_bytes();
    let linear = |channel: u8| {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast(a: u32, b: u32) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_and_contrast_match_reference_values() {
        assert_eq!(luminance(0xff000000), 0.0);
        assert_eq!(luminance(0xffffffff), 1.0);
        // Values straddle the sRGB linear/gamma branch at 0.04045.
        assert!((luminance(0xff0a0a0a) - 0.003035269835488375).abs() < 1e-12);
        assert!((luminance(0xff0b0b0b) - 0.003346535763899161).abs() < 1e-12);
        assert!((luminance(0xffff0000) - 0.2126).abs() < 1e-12);
        assert!((luminance(0xff00ff00) - 0.7152).abs() < 1e-12);
        assert!((luminance(0xff0000ff) - 0.0722).abs() < 1e-12);
        assert_eq!(contrast(0xff000000, 0xffffffff), 21.0);
        assert_eq!(contrast(0xff123456, 0xff123456), 1.0);
        assert_eq!(
            contrast(0xff123456, 0xffabcdef),
            contrast(0xffabcdef, 0xff123456)
        );
    }

    #[test]
    fn synthetic_artwork_range_passes_every_theme_contrast_rule() {
        for r in (0..=255).step_by(31) {
            for g in (0..=255).step_by(31) {
                for b in (0..=255).step_by(31) {
                    let Some(rgb) =
                        crate::artwork_accent::artwork_accent(&[r, g, b, 255].repeat(64), 8, 8)
                    else {
                        continue;
                    };
                    for (theme, _, _) in THEMES {
                        let view = AppearanceView::from(&AppearanceSettings {
                            theme: (*theme).into(),
                            accent: format!("#{rgb:06x}"),
                            ..Default::default()
                        });
                        assert_focus_contrast(&view);
                        assert!(contrast(view.accent, view.on_accent) >= 4.5);
                        assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
                        assert!(contrast(view.accent_on_selected(), view.palette.selected) >= 4.5);
                    }
                }
            }
        }
    }

    #[test]
    fn every_theme_meets_text_and_accent_contrast() {
        assert_eq!(
            theme_choices(),
            vec![
                ("obsidian", "Obsidian"),
                ("graphite", "Graphite"),
                ("midnight", "Midnight")
            ]
        );
        for (id, _, p) in THEMES {
            for fill in [p.background, p.surface, p.elevated] {
                assert!(contrast(p.text, fill) >= 7.0, "{id}: text");
                assert!(contrast(p.text_muted, fill) >= 4.5, "{id}: muted");
            }
            for fill in [p.background, p.surface] {
                assert!(contrast(p.text_faint, fill) >= 3.0, "{id}: faint");
            }
            assert!(contrast(p.danger, p.background) >= 4.5, "{id}: danger");
            for (accent, _) in ACCENT_PRESETS {
                let view = AppearanceView::from(&AppearanceSettings {
                    theme: (*id).into(),
                    accent: (*accent).into(),
                    ..Default::default()
                });
                assert_focus_contrast(&view);
                assert!(contrast(view.accent, view.on_accent) >= 4.5);
                assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
            }
        }
    }

    #[test]
    fn default_is_midnight_with_steel() {
        let view = AppearanceView::from(&AppearanceSettings::default());
        assert_eq!(view.palette, theme_palette("midnight").unwrap());
        assert_eq!(view.palette.unplayed, 0xff3a4468);
        assert_eq!(view.accent_on_selected(), view.accent);
        assert_eq!(
            (view.accent, view.accent_hover, view.focus, view.on_accent),
            (0xff8ea6d9, 0xff98b7f0, 0xffa0c2f7, 0xff1a1408)
        );
        assert!(!view.compact);
    }

    #[test]
    fn brass_on_obsidian_is_exactly_the_original_palette() {
        let view = AppearanceView::from(&AppearanceSettings {
            theme: "obsidian".into(),
            accent: "brass".into(),
            ..Default::default()
        });
        assert_eq!(
            (view.accent, view.accent_hover, view.focus, view.on_accent),
            (0xffe0a84f, 0xffeab966, 0xfff2c46d, 0xff1a1408)
        );
    }

    #[test]
    fn unplayed_bars_sit_between_divider_and_faint_text() {
        for (id, _, p) in THEMES {
            assert!(
                luminance(p.border) < luminance(p.unplayed)
                    && luminance(p.unplayed) < luminance(p.text_faint),
                "{id}"
            );
        }
    }

    fn assert_focus_contrast(view: &AppearanceView) {
        for fill in [
            view.palette.background,
            view.palette.surface,
            view.palette.elevated,
            view.palette.hover,
        ] {
            assert!(
                contrast(view.focus, fill) >= 3.0,
                "{}: focus {:08x} on {:08x}",
                view.settings.accent,
                view.focus,
                fill
            );
        }
    }

    #[test]
    fn dark_custom_focus_has_contrast_on_every_required_surface() {
        for rgb in [
            0x0e0911, 0, 0x010101, 0x101010, 0x20252f, 0x272d39, 0x300000, 0x003000, 0x000030,
        ] {
            let view = AppearanceView::from(&AppearanceSettings {
                accent: format!("#{rgb:06x}"),
                ..Default::default()
            });
            assert_focus_contrast(&view);
        }
    }

    #[test]
    fn every_preset_keeps_exact_resolved_colours_and_passes_contrast() {
        for (id, accent, hover, focus) in [
            ("steel", 0xff8ea6d9, 0xff98b7f0, 0xffa0c2f7),
            ("brass", 0xffe0a84f, 0xffeab966, 0xfff2c46d),
            ("sage", 0xff8fbf8a, 0xff99d0a1, 0xffa1dba8),
            ("teal", 0xff4fb8c4, 0xff59c9db, 0xff61d4e2),
            ("iris", 0xff9a8cf0, 0xffa49dff, 0xffaca8ff),
            ("rose", 0xffe58aa5, 0xffef9bbc, 0xfff7a6c3),
        ] {
            let view = AppearanceView::from(&AppearanceSettings {
                accent: id.into(),
                ..Default::default()
            });
            assert_eq!(
                (view.accent, view.accent_hover, view.focus, view.on_accent),
                (accent, hover, focus, 0xff1a1408)
            );
            assert!(contrast(view.accent, view.on_accent) >= 4.5);
            assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
            assert_focus_contrast(&view);
        }
    }

    #[test]
    fn custom_hover_keeps_text_readable_and_visibly_changes_fill() {
        let view = AppearanceView::from(&AppearanceSettings {
            accent: "#606060".into(),
            ..Default::default()
        });
        assert_eq!(view.accent, 0xff606060);
        assert_eq!(view.on_accent, view.palette.text);
        assert!(contrast(view.accent, view.on_accent) >= 4.5);
        assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
        assert!(luminance(view.accent_hover) < luminance(view.accent));
        assert_eq!(view.settings.accent, "#606060");
    }

    #[test]
    fn custom_midtone_adjusts_rendered_fill_but_preserves_setting() {
        for (id, foreground) in [("#707070", 0xffece7dd), ("#757575", 0xff1a1408)] {
            let settings = AppearanceSettings {
                theme: "obsidian".into(),
                accent: id.into(),
                ..Default::default()
            };
            let view = AppearanceView::from(&settings);
            assert_eq!(view.settings, settings);
            assert_eq!(view.on_accent, foreground);
            assert!(contrast(view.accent, view.on_accent) >= 4.5);
            assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
            assert_ne!(view.accent, view.accent_hover);
            assert_focus_contrast(&view);
        }
    }

    #[test]
    fn sampled_custom_colours_keep_text_and_focus_contrast() {
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(17) {
                    let settings = AppearanceSettings {
                        accent: format!("#{r:02x}{g:02x}{b:02x}"),
                        ..Default::default()
                    };
                    let view = AppearanceView::from(&settings);
                    assert_eq!(view.settings, settings);
                    assert!(contrast(view.accent, view.on_accent) >= 4.5);
                    assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
                    assert_focus_contrast(&view);
                }
            }
        }
    }

    #[test]
    fn focus_falls_back_to_theme_text_when_lightening_cannot_pass() {
        let palette = ThemePalette {
            background: 0xffffffff,
            ..theme_palette("obsidian").unwrap()
        };
        assert_eq!(visible_focus(0xffe0a84f, &palette), palette.text);
    }

    #[test]
    fn presets_lighten_without_overflow_and_choose_readable_foregrounds() {
        for (id, rgb) in ACCENT_PRESETS
            .iter()
            .copied()
            .chain([("#ffffff", 0xffffff), ("#000000", 0)])
        {
            let view = AppearanceView::from(&AppearanceSettings {
                accent: id.into(),
                ..Default::default()
            });
            assert_eq!(view.accent, 0xff000000 | rgb);
            assert!(luminance(view.accent_hover) >= luminance(view.accent));
            assert!(luminance(view.focus) >= luminance(view.accent_hover));
            assert!(contrast(view.accent, view.on_accent) >= 4.5);
            assert!(contrast(view.accent_hover, view.on_accent) >= 4.5);
            assert_eq!(
                view.on_accent,
                if rgb == 0 {
                    view.palette.text
                } else {
                    0xff1a1408
                }
            );
        }
    }
}
