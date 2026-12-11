//! Nocturne × Signal tokens. Palette resolution stays separate from component geometry.
use gpui_kit::{component::Theme, *};
use std::time::Duration;
use ytm_app_runtime::{
    appearance::AppearanceView,
    settings::{AccentSource, AppearanceSettings, Motion},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub background: Hsla,
    pub surface: Hsla,
    pub elevated: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub selected: Hsla,
    pub divider: Hsla,
    pub text: Hsla,
    pub secondary: Hsla,
    pub disabled: Hsla,
    pub accent: Hsla,
    pub accent_on_selected: Hsla,
    pub on_accent: Hsla,
    pub focus: Hsla,
    pub danger: Hsla,
    /// Unplayed bars of the level-bar seek strip (decorative).
    pub unplayed: Hsla,
    pub shadow: Hsla,
    pub shadow_blur: f32,
    pub shadow_offset: f32,
    pub caption: f32,
    pub body: f32,
    /// Button and menu labels (13 px at 100 %).
    pub label: f32,
    pub section: f32,
    pub title: f32,
    pub spacing: [f32; 6],
    pub radius: [f32; 3],
    pub control: f32,
    pub row: f32,
    pub card: f32,
    pub motion: [Duration; 3],
}
/// Soft white fills for secondary buttons, segments and menus.
pub const SOFT: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 1.,
    a: 0.07,
};
pub const SOFT_HOVER: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 1.,
    a: 0.12,
};
pub const SOFT_PRESSED: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 1.,
    a: 0.16,
};
// Builders without `Tokens` (Kit button wrappers) read the installed label size.
static LABEL_PX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x4150_0000); // 13.0
pub fn label_px() -> f32 {
    f32::from_bits(LABEL_PX.load(std::sync::atomic::Ordering::Relaxed))
}
fn color(argb: u32) -> Hsla {
    rgba(argb.rotate_left(8)).into()
}
impl Tokens {
    pub fn resolve(settings: &AppearanceSettings, system_reduced: bool) -> Self {
        Self::with_artwork(settings, system_reduced, None)
    }
    pub fn with_artwork(
        settings: &AppearanceSettings,
        system_reduced: bool,
        artwork: Option<u32>,
    ) -> Self {
        let mut resolved = settings.clone();
        if resolved.accent_source == AccentSource::Artwork
            && let Some(rgb) = artwork
        {
            resolved.accent = format!("#{:06x}", rgb & 0xffffff);
        }
        let a = AppearanceView::from(&resolved);
        let p = a.palette;
        let scale = f32::from(a.settings.text_scale) / 100.;
        let reduced = a.settings.motion == Motion::Reduced
            || (a.settings.motion == Motion::System && system_reduced);
        Self {
            background: color(p.background),
            surface: color(p.surface),
            elevated: color(p.elevated),
            hover: color(p.hover),
            pressed: color(p.pressed),
            selected: color(p.selected),
            divider: color(p.border),
            text: color(p.text),
            secondary: color(p.text_muted),
            disabled: color(p.text_disabled),
            accent: color(a.accent),
            accent_on_selected: color(a.accent_on_selected()),
            on_accent: color(a.on_accent),
            focus: color(a.focus),
            danger: color(p.danger),
            unplayed: color(p.unplayed),
            shadow: color(p.shadow),
            shadow_blur: 12.,
            shadow_offset: 4.,
            caption: 12. * scale,
            body: 14. * scale,
            label: 13. * scale,
            section: 18. * scale,
            title: 28. * scale,
            spacing: [4., 8., 12., 16., 24., 32.],
            radius: match a.settings.radius.step() {
                0 => [2., 4., 6.],
                2 => [6., 12., 16.],
                _ => [4., 8., 12.],
            },
            control: if a.compact { 32. } else { 36. },
            row: (if a.compact { 40f32 } else { 44f32 })
                .max((14. * scale * 1.4).ceil() + (12. * scale * 1.4).ceil() + 4.),
            card: if a.compact { 136. } else { 152. },
            motion: [80, 140, 120].map(|ms| Duration::from_millis(if reduced { 0 } else { ms })),
        }
    }
    pub fn install(&self, cx: &mut App) {
        cx.set_reduce_motion(self.motion[0].is_zero());
        LABEL_PX.store(self.label.to_bits(), std::sync::atomic::Ordering::Relaxed);
        Theme::update(cx, |t| {
            t.font_family = "Segoe UI Variable Text".into();
            t.font_size = px(self.body);
            t.radius = px(self.radius[1]);
            t.radius_lg = px(self.radius[2]);
            t.focus_ring = true;
            t.background = self.background;
            t.foreground = self.text;
            t.border = self.divider;
            t.primary = self.accent;
            t.primary_foreground = self.on_accent;
            t.primary_hover = self.accent.opacity(0.9);
            t.primary_active = self.accent.opacity(0.8);
            t.button_primary = self.accent;
            t.button_primary_foreground = self.on_accent;
            t.button_primary_hover = t.primary_hover;
            t.button_primary_active = t.primary_active;
            t.ring = self.focus;
            t.muted = self.surface;
            t.muted_foreground = self.secondary;
            t.button = self.surface;
            t.button_foreground = self.text;
            t.button_hover = self.hover;
            t.button_active = self.pressed;
            // Borderless soft fills (redesign r2): white 7 / 12 / 16 % over the midnight surfaces.
            t.button_secondary = SOFT;
            t.button_secondary_hover = SOFT_HOVER;
            t.button_secondary_active = SOFT_PRESSED;
            t.button_secondary_foreground = self.text;
            t.secondary_active = SOFT_HOVER;
            t.secondary_foreground = self.secondary;
            // Ghost (icon) buttons hover at half of `accent`.
            t.accent = hsla(0., 0., 1., 0.14);
            t.accent_foreground = self.text;
            t.input = self.elevated;
            t.slider_bar = self.accent;
            t.slider_thumb = self.accent;
            t.motion.duration_fast = self.motion[0];
            t.motion.duration_normal = self.motion[1];
            t.motion.duration_slow = self.motion[2];
            t.motion.spring_control = gpui_kit::base::Spring::new(self.motion[0]);
        });
    }
}
#[cfg(test)]
mod tests {
    use super::{AppearanceSettings, Motion, Tokens};
    use ytm_app_runtime::settings::{Density, Radius};
    #[test]
    fn preferences_map_without_changing_persisted_contract() {
        let mut a = AppearanceSettings::default();
        let base = Tokens::resolve(&a, false);
        for id in ["obsidian", "graphite"] {
            a.theme = id.into();
            assert_ne!(Tokens::resolve(&a, false).surface, base.surface);
        }
        a.accent = "sage".into();
        assert_ne!(Tokens::resolve(&a, false).accent, base.accent);
        a.density = Density::Compact;
        assert!(Tokens::resolve(&a, false).row < base.row);
        a.radius = Radius::Round;
        assert!(Tokens::resolve(&a, false).radius[1] > base.radius[1]);
        a.text_scale = 120;
        assert!(Tokens::resolve(&a, false).body > base.body);
        a.text_scale = u16::MAX;
        assert_eq!(Tokens::resolve(&a, false).body, base.body);
        a.motion = Motion::Reduced;
        assert!(
            Tokens::resolve(&a, false)
                .motion
                .iter()
                .all(|d| d.is_zero())
        );
        a.motion = Motion::System;
        assert!(Tokens::resolve(&a, true).motion[0].is_zero());
        a.motion = Motion::Full;
        assert!(!Tokens::resolve(&a, true).motion[0].is_zero());
    }
}

#[cfg(test)]
mod artwork_tests {
    use super::{AccentSource, AppearanceSettings, AppearanceView, Motion, Tokens, color};
    #[test]
    fn presets_modes_fallback_and_resolver_contrast_are_preserved() {
        for theme in ["obsidian", "graphite", "midnight"] {
            for accent in [
                "steel", "brass", "sage", "teal", "iris", "rose", "#000000", "#707070", "#ffffff",
            ] {
                for source in [AccentSource::Fixed, AccentSource::Artwork] {
                    let settings = AppearanceSettings {
                        theme: theme.into(),
                        accent: accent.into(),
                        accent_source: source,
                        ..Default::default()
                    };
                    for art in [None, Some(0xcba14d), Some(0)] {
                        let t = Tokens::with_artwork(&settings, false, art);
                        let mut expected = settings.clone();
                        if source == AccentSource::Artwork
                            && let Some(rgb) = art
                        {
                            expected.accent = format!("#{rgb:06x}");
                        }
                        let resolved = AppearanceView::from(&expected);
                        assert_eq!(
                            (t.accent, t.on_accent, t.focus),
                            (
                                color(resolved.accent),
                                color(resolved.on_accent),
                                color(resolved.focus)
                            )
                        );
                        if art.is_none() {
                            assert_eq!(t, Tokens::resolve(&settings, false));
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn every_motion_duration_is_zero_for_reduced_and_system_reduced() {
        for (motion, os, zero) in [
            (Motion::Reduced, false, true),
            (Motion::Reduced, true, true),
            (Motion::System, true, true),
            (Motion::System, false, false),
            (Motion::Full, true, false),
        ] {
            let settings = AppearanceSettings {
                motion,
                ..Default::default()
            };
            assert!(
                Tokens::with_artwork(&settings, os, Some(0xcba14d))
                    .motion
                    .iter()
                    .all(|d| d.is_zero() == zero)
            );
        }
    }
}

#[cfg(test)]
mod policy_tests {
    use super::{AppearanceSettings, Motion, Tokens};
    use gpui_kit::TestAppContext;
    #[gpui_kit::test]
    fn fix1_real_motion_policy_tracks_theme_and_os_refresh(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        for (motion, os, expected) in [
            (Motion::Reduced, false, true),
            (Motion::Full, true, false),
            (Motion::System, false, false),
            (Motion::System, true, true),
            (Motion::System, false, false),
        ] {
            cx.update(|cx| {
                Tokens::resolve(
                    &AppearanceSettings {
                        motion,
                        ..Default::default()
                    },
                    os,
                )
                .install(cx);
                assert_eq!(cx.reduce_motion(), expected);
            });
        }
    }
}
