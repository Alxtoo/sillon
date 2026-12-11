use super::*;
use gpui_kit::component::Sizable;
use ytm_app_runtime::{
    appearance,
    settings::{AccentSource, Density, Radius},
};

const PREVIEW: &str =
    "Appearance preview: Home, Preview song, Current song, Play, Shuffle and progress";
const ICONS: [IconName; 9] = [
    IconName::User,
    IconName::Palette,
    IconName::Volume2,
    IconName::SlidersVertical,
    IconName::Keyboard,
    IconName::Link,
    IconName::Clock,
    IconName::Puzzle,
    IconName::Info,
];
const DESCRIPTIONS: [&str; 9] = [
    "Your YouTube Music sign-in.",
    "Theme, accent colour, density and motion.",
    "How music sounds and what keeps playing in the background.",
    "",
    "Keyboard shortcuts in the app and across Windows.",
    "Mini player, Discord, Last.fm and AI features.",
    "Listening history, stats and the library index on this PC.",
    "Local extensions. Only enable extensions you trust.",
    "",
];
const CATEGORIES: [&str; 9] = [
    "Account",
    "Appearance",
    "Playback & Audio",
    "Audio Studio",
    "Shortcuts",
    "Integrations",
    "History & Library",
    "Extensions",
    "About",
];

#[derive(IntoElement)]
pub(super) struct SettingControl {
    pub(super) id: ElementId,
    pub(super) child: AnyElement,
    pub(super) scroll: ScrollHandle,
}
impl RenderOnce for SettingControl {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = SharedString::from(format!("settings-reveal:{:?}", self.id));
        let state = w.use_keyed_state(id.clone(), cx, |_, cx| {
            (cx.focus_handle().tab_stop(false), None::<FocusHandle>)
        });
        let group = state.read(cx).0.clone();
        let container = group.clone();
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(self.child)
            .on_children_prepainted(move |bounds, w, cx| {
                let focused = group
                    .contains_focused(w, cx)
                    .then(|| w.focused(cx))
                    .flatten();
                let changed = state.update(cx, |state, _| {
                    let changed = state.1 != focused;
                    state.1 = focused.clone();
                    changed
                });
                if changed
                    && focused.is_some()
                    && let Some(bounds) = bounds.first()
                {
                    let viewport = self.scroll.bounds();
                    let delta = if bounds.top() < viewport.top() {
                        viewport.top() - bounds.top()
                    } else if bounds.bottom() > viewport.bottom() {
                        viewport.bottom() - bounds.bottom()
                    } else {
                        px(0.)
                    };
                    if delta != px(0.) {
                        let offset = self.scroll.offset();
                        self.scroll.set_offset(point(
                            offset.x,
                            (offset.y + delta).clamp(-self.scroll.max_offset().y, px(0.)),
                        ));
                        w.refresh();
                    }
                }
            })
            .id(id)
            .track_focus(&container)
    }
}

pub(super) fn text(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(label.clone())
        .aria_value(label.clone())
        .child(label)
}

impl View {
    pub fn native_shortcuts(&self) -> (&ytm_app_runtime::shortcuts::Settings, bool) {
        (&self.shortcuts, self.shortcuts_suspended)
    }

    pub fn native_settings(&self) -> Option<&ytm_app_runtime::vm::model::SettingsView> {
        self.settings.as_ref()
    }
    /// Slint `shell::motion`: follow a live Windows animation-setting change.
    pub fn system_motion_changed(&mut self, cx: &mut Context<Self>) {
        let reduced = ytm_app_runtime::appearance::system_reduced_motion();
        tracing::debug!(reduced, "GPUI system motion preference refreshed");
        self.tokens = crate::theme::Tokens::resolve(&self.appearance, reduced);
        self.tokens.install(cx);
        cx.notify();
    }
    pub fn settings_native_error(&mut self, message: &str, cx: &mut Context<Self>) {
        self.settings_error = Some(message.into());
        cx.notify();
    }
    pub fn settings_saved(
        &mut self,
        normalization: bool,
        device: usize,
        shuffle: ytm_player::ShuffleMode,
        error: Option<std::io::ErrorKind>,
        cx: &mut Context<Self>,
    ) {
        if let Some(settings) = &mut self.settings {
            settings.normalization = normalization;
            settings.device_index = device;
            settings.shuffle_mode = shuffle;
        }
        self.settings_error = error.map(|_| "Could not save settings. Changes apply now but may be lost when you quit. Check the profile is writable and try again.".into());
        cx.notify();
    }
    pub(super) fn setting_reveal(
        &self,
        id: impl Into<ElementId>,
        child: impl IntoElement,
    ) -> SettingControl {
        SettingControl {
            id: id.into(),
            child: child.into_any_element(),
            scroll: self.settings_scroll.clone(),
        }
    }
    pub(super) fn setting_control(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        command: UiCommand,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let reason = match &command {
            UiCommand::CloseToTray(_) if self.settings.as_ref().is_some_and(|s| !s.tray) => {
                Some("Enable the notification-area icon first")
            }
            UiCommand::DiscordWhenPaused(_)
                if self.settings.as_ref().is_some_and(|s| !s.discord_enabled) =>
            {
                Some("Enable Discord presence first")
            }
            UiCommand::Extension(ytm_extensions::Action::Toggle(id, _))
                if self.extensions.rows.iter().any(|r| r.id == *id && !r.valid) =>
            {
                Some("Invalid extension; see status")
            }
            _ => None,
        };
        Button::element(id, label)
            .disabled(self.failed.is_some() || self.shortcuts_suspended || reason.is_some())
            .when_some(reason, |b, reason| b.tooltip(reason))
            .on_click(cx.listener(move |s, _, _, cx| s.send(command.clone(), cx)))
    }
    /// Confirms the consent this frame displayed, by its host identity: the host grants nothing
    /// if another consent is pending by then. Offered only while the mirror still shows it.
    fn extension_confirm(
        &self,
        confirmation: &ytm_extensions::Confirmation,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let shown = confirmation.clone();
        Button::element("extension-confirm", "Confirm enable")
            .disabled(self.failed.is_some() || self.shortcuts_suspended)
            .track_focus(&self.extension_consent_focus)
            .on_click(cx.listener(move |s, _, _, cx| {
                if s.extensions.confirmation.as_ref() == Some(&shown) {
                    let confirm = ytm_extensions::Action::Confirm(shown.serial);
                    s.send(UiCommand::Extension(confirm), cx);
                }
            }))
    }
    fn setting_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        command: UiCommand,
        cx: &mut Context<Self>,
    ) -> SettingControl {
        let id = id.into();
        self.setting_reveal(id.clone(), self.setting_control(id, label, command, cx))
    }
    /// A switch row: the whole row is the toggle button; the switch shows its state.
    pub(super) fn setting_toggle(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        value: bool,
        command: UiCommand,
        cx: &mut Context<Self>,
    ) -> SettingControl {
        let id = id.into();
        let label = label.into();
        let t = &self.tokens;
        let control = self
            .setting_control(id.clone(), label.clone(), command, cx)
            .ghost()
            .toggled(value)
            .w_full()
            .h_auto()
            .min_h(px(40.))
            .px(px(0.))
            .rounded(px(10.))
            .bg(transparent_black())
            .text_size(px(t.body))
            .gap(px(24.))
            .child(div().flex_1())
            .child(crate::components::switch(value, t));
        self.setting_reveal(id, control)
    }
    /// Segments for a one-of-many setting; ids are `(label, index)`.
    fn choice_segments(
        &self,
        label: &'static str,
        choices: Vec<(String, bool, UiCommand)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &self.tokens;
        let blocked = self.failed.is_some() || self.shortcuts_suspended;
        crate::components::segmented()
            .flex_wrap()
            .rounded(px(18.))
            .bg(t.elevated)
            .children(
                choices
                    .into_iter()
                    .enumerate()
                    .map(|(i, (name, selected, command))| {
                        let reason = match &command {
                            UiCommand::DiscordWhenPaused(_)
                                if self.settings.as_ref().is_some_and(|s| !s.discord_enabled) =>
                            {
                                Some("Enable Discord presence first")
                            }
                            _ => None,
                        };
                        self.setting_reveal(
                            (label, i),
                            crate::components::segment((label, i), name, selected, t)
                                .disabled(blocked || reason.is_some())
                                .when_some(reason, |b, reason| b.tooltip(reason))
                                .on_click(
                                    cx.listener(move |s, _, _, cx| s.send(command.clone(), cx)),
                                ),
                        )
                    }),
            )
    }
    /// A titled group of rows on one card, divided by hairlines (Settings artboard).
    pub(super) fn settings_card(&self, title: Option<&'static str>, rows: Vec<AnyElement>) -> Div {
        let t = &self.tokens;
        let mut card = div()
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(t.surface)
            .shadow(vec![BoxShadow {
                inset: true,
                color: hsla(0., 0., 1., 0.04),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(1.),
            }]);
        for (i, row) in rows.into_iter().enumerate() {
            if i > 0 {
                card = card.child(div().h(px(1.)).mx(px(18.)).bg(t.divider.opacity(0.75)));
            }
            card = card.child(div().px(px(18.)).py(px(12.)).child(row));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .flex_shrink_0()
            .when_some(title, |d, title| {
                d.child(
                    div()
                        .ml(px(4.))
                        .text_size(px(t.caption))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.secondary)
                        .child(title),
                )
            })
            .child(card)
    }
    /// Label (and help) on the left, control on the right.
    pub(super) fn setting_row(&self, left: impl IntoElement, control: impl IntoElement) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(24.))
            .min_h(px(40.))
            .child(div().flex_1().min_w_0().child(left))
            .child(control)
    }
    /// Help text under a setting: 12 px, muted.
    pub(super) fn setting_help(&self, element: Stateful<Div>) -> Stateful<Div> {
        element
            .mt(px(3.))
            .text_size(px(self.tokens.caption))
            .text_color(self.tokens.secondary)
            .line_height(relative(1.45))
    }
    fn setting_choices(
        &self,
        label: &'static str,
        choices: Vec<(String, bool, UiCommand)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(text(label, label).font_weight(FontWeight::MEDIUM))
            .child(self.choice_segments(label, choices, cx))
            .into_any_element()
    }
    pub(super) fn apply_custom_accent(&mut self, cx: &mut Context<Self>) {
        let value = self.custom_accent.read(cx).value().to_string();
        if !value.starts_with('#') || appearance::accent_rgb(&value).is_none() {
            self.settings_error = Some("Use a colour like #E0A84F".into());
            cx.notify();
        } else {
            self.settings_error = None;
            self.send(UiCommand::AppearanceAccent(value), cx);
        }
    }
    fn appearance_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let a = &self.appearance;
        let mut panel = div().flex().flex_col().gap_3();
        panel = panel.child(
            self.setting_choices(
                "Theme",
                appearance::theme_choices()
                    .into_iter()
                    .map(|(id, name)| {
                        (
                            name.into(),
                            a.theme == id,
                            UiCommand::AppearanceTheme(id.into()),
                        )
                    })
                    .collect(),
                cx,
            ),
        );
        panel = panel.child(self.setting_button(
            "theme-defaults",
            "Use theme defaults",
            UiCommand::AppearanceThemeDefaults,
            cx,
        ));
        panel = panel.child(
            self.setting_choices(
                "Accent colour",
                appearance::ACCENT_PRESETS
                    .iter()
                    .map(|(id, _)| {
                        (
                            id.to_string(),
                            a.accent == *id,
                            UiCommand::AppearanceAccent(id.to_string()),
                        )
                    })
                    .collect(),
                cx,
            ),
        );
        panel = panel.child(
            self.setting_choices(
                "Accent source",
                [
                    ("Fixed colour", "fixed", AccentSource::Fixed),
                    ("From artwork", "artwork", AccentSource::Artwork),
                ]
                .into_iter()
                .map(|(name, id, v)| {
                    (
                        name.into(),
                        a.accent_source == v,
                        UiCommand::AppearanceAccentSource(id.into()),
                    )
                })
                .collect(),
                cx,
            ),
        );
        panel = panel.child(text(
            "artwork-fallback",
            "Artwork mode falls back to the selected colour when artwork is unavailable.",
        ));
        panel = panel.child(
            self.setting_reveal(
                "custom-accent-row",
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.custom_accent)
                                .aria_label("Custom colour")
                                .w_full(),
                        ),
                    )
                    .child(
                        Button::element("custom-apply", "Apply custom colour")
                            .disabled(self.failed.is_some())
                            .on_click(cx.listener(|s, _, _, cx| s.apply_custom_accent(cx))),
                    ),
            ),
        );
        panel = panel.child(
            self.setting_choices(
                "Density",
                [
                    ("Comfortable", "comfortable", Density::Comfortable),
                    ("Compact", "compact", Density::Compact),
                ]
                .into_iter()
                .map(|(name, id, v)| {
                    (
                        name.into(),
                        a.density == v,
                        UiCommand::AppearanceDensity(id.into()),
                    )
                })
                .collect(),
                cx,
            ),
        );
        panel = panel.child(
            self.setting_choices(
                "Corner radius",
                [
                    ("Subtle", "subtle", Radius::Subtle),
                    ("Default", "default", Radius::Default),
                    ("Round", "round", Radius::Round),
                ]
                .into_iter()
                .map(|(name, id, v)| {
                    (
                        name.into(),
                        a.radius == v,
                        UiCommand::AppearanceRadius(id.into()),
                    )
                })
                .collect(),
                cx,
            ),
        );
        panel = panel.child(
            self.setting_choices(
                "Text size",
                [90, 100, 110, 120]
                    .into_iter()
                    .map(|v| {
                        (
                            format!("{v} %"),
                            a.text_scale == v,
                            UiCommand::AppearanceTextScale(v),
                        )
                    })
                    .collect(),
                cx,
            ),
        );
        panel = panel.child(
            self.setting_choices(
                "Motion",
                [
                    ("System", "system"),
                    ("Reduced", "reduced"),
                    ("Full", "full"),
                ]
                .into_iter()
                .map(|(name, id)| {
                    (
                        name.into(),
                        a.motion.id() == id,
                        UiCommand::AppearanceMotion(id.into()),
                    )
                })
                .collect(),
                cx,
            ),
        );
        // Slint `AppearancePreview`: beside the controls when wide, below them otherwise.
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(px(self.tokens.spacing[4]))
                    .child(
                        panel
                            .flex_1()
                            .min_w(px(320.))
                            .max_w(px(720.))
                            .p(px(18.))
                            .rounded(px(16.))
                            .bg(self.tokens.surface),
                    )
                    .child(self.appearance_preview()),
            )
            .child(self.setting_button(
                "appearance-reset",
                "Restore appearance defaults",
                UiCommand::AppearanceReset,
                cx,
            ))
            .into_any_element()
    }
    /// The real tokens on non-interactive samples; one text node names the whole preview.
    fn appearance_preview(&self) -> Div {
        let t = &self.tokens;
        let row = |title: &'static str, playing: bool| {
            div()
                .h(px(t.row))
                .px(px(t.spacing[2]))
                .flex()
                .items_center()
                .gap(px(t.spacing[2]))
                .rounded(px(t.radius[1]))
                .when(playing, |d| d.bg(t.elevated))
                .child(crate::components::artwork(None, t.row - 12., t, false))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .when(playing, |d| d.text_color(t.accent))
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(t.caption))
                                .text_color(t.secondary)
                                .child("Artist · Album"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(t.caption))
                        .text_color(t.secondary)
                        .child("3:45"),
                )
        };
        let button = |label: &'static str, primary: bool| {
            div()
                .h(px(t.control))
                .px(px(t.spacing[3]))
                .flex()
                .items_center()
                .rounded(px(t.radius[1]))
                .border_1()
                .border_color(t.divider)
                .when(primary, |d| d.bg(t.accent).text_color(t.on_accent))
                .child(label)
        };
        div()
            .w(px(320.))
            .p(px(t.spacing[2]))
            .flex()
            .flex_col()
            .gap(px(t.spacing[1]))
            .bg(t.surface)
            .border_1()
            .border_color(t.divider)
            .rounded(px(t.radius[2]))
            .child(
                div()
                    .id("appearance-preview")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(PREVIEW)
                    .aria_value(PREVIEW)
                    .text_size(px(t.caption))
                    .text_color(t.secondary)
                    .child("Preview"),
            )
            .child(
                div()
                    .h(px(t.control))
                    .px(px(t.spacing[2]))
                    .flex()
                    .items_center()
                    .gap(px(t.spacing[2]))
                    .rounded(px(t.radius[1]))
                    .bg(t.selected)
                    .child(gpui_kit::component::Icon::new(IconName::House))
                    .child("Home"),
            )
            .child(row("Preview song", false))
            .child(row("Current song", true))
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing[1]))
                    .child(button("Play", true))
                    .child(button("Shuffle", false)),
            )
            .child(
                div()
                    .h(px(4.))
                    .my(px(t.spacing[2]))
                    .rounded_full()
                    .bg(t.divider)
                    .child(div().h_full().w(relative(0.4)).rounded_full().bg(t.accent)),
            )
    }
    pub(super) fn render_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let category = self.settings_category;
        // Use the category strip before the sidebar would crowd the eleven faders.
        let side = self.page_width(w) >= if category == 3 { 900. } else { 640. };
        if category == 7 && self.extension_consent_pending {
            self.extension_consent_pending = false;
            self.extension_consent_focus.focus(w, cx);
        }
        self.settings_volume.update(cx, |s, cx| {
            s.sync(self.now.volume as f32, &self.tokens, cx);
            s.set_disabled(self.failed.is_some(), cx);
            // Same accessible note as the player-bar slider.
            s.set_note(self.now.muted.then_some("Muted"), cx);
        });
        // Appearance widens by the preview column (Slint settings-max-width + s5 + 320).
        let width = if category == 1 {
            720. + 24. + 320.
        } else {
            720.
        };
        let t = self.tokens.clone();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .pt(px(6.))
            .pb(px(24.))
            .when(category != 3, |d| {
                d.max_w(px(width)).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            text("settings-heading", CATEGORIES[category])
                                .text_size(px(t.body * 20. / 14.))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .when(!DESCRIPTIONS[category].is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(t.label))
                                    .text_color(t.secondary)
                                    .child(DESCRIPTIONS[category]),
                            )
                        }),
                )
            });
        if let Some(error) = self.settings_error.clone() {
            panel = panel.child(crate::components::live::live(
                div()
                    .id("settings-error")
                    .role(Role::Alert)
                    .aria_label(error.clone())
                    .text_color(t.danger)
                    .child(error),
                true,
            ));
        }
        if let Some(s) = self.settings.clone() {
            match category {
                0 => {
                    panel = panel
                        .child(self.settings_card(
                            Some("Account"),
                            vec![
                                self.setting_row(
                                    text("account-status", s.account_text)
                                        .font_weight(FontWeight::MEDIUM),
                                    if s.signed_in {
                                        self.setting_button(
                                            "settings-signout",
                                            "Sign out",
                                            UiCommand::SignOut,
                                            cx,
                                        )
                                    } else {
                                        self.setting_reveal(
                                            "settings-signin",
                                            self.setting_control(
                                                "settings-signin",
                                                "Sign in",
                                                UiCommand::SignIn,
                                                cx,
                                            )
                                            .primary(),
                                        )
                                    },
                                )
                                .into_any_element(),
                            ],
                        ))
                        .child(self.settings_card(
                            Some("Cookies"),
                            vec![
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(div().flex_1().min_w_0().child(self.setting_reveal(
                                        "cookie-input",
                                        Input::new(&self.cookie_path)
                                            .aria_label("Path to a cookies.txt file"),
                                    )))
                                    .child(
                                        Button::element("cookies-import", "Import cookies.txt")
                                            .disabled(
                                                self.failed.is_some() || self.shortcuts_suspended,
                                            )
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                let path =
                                                    s.cookie_path.read(cx).value().to_string();
                                                if path.trim().is_empty() {
                                                    s.settings_error = Some(
                                                        "Enter a cookies.txt file path.".into(),
                                                    );
                                                    cx.notify();
                                                } else {
                                                    s.send(UiCommand::ImportCookies(path), cx);
                                                }
                                            })),
                                    )
                                    .into_any_element(),
                            ],
                        ));
                }
                1 => panel = panel.child(self.appearance_settings(cx)),
                2 => {
                    let mut normalization = div().flex().flex_col().child(self.setting_toggle(
                        "normalization",
                        "Loudness normalization",
                        s.normalization,
                        UiCommand::Normalization(!s.normalization),
                        cx,
                    ));
                    normalization = normalization.child(self.setting_help(text(
                        "normalization-help",
                        "Turns loud tracks down, independently of the equalizer.",
                    )));
                    let mut shuffle_label = div().flex().flex_col().child(
                        text("Shuffle style", "Shuffle style").font_weight(FontWeight::MEDIUM),
                    );
                    if s.shuffle_mode == ytm_player::ShuffleMode::Discovery
                        && !s.discovery_has_signals
                    {
                        shuffle_label = shuffle_label.child(self.setting_help(text("discovery-help", "Listening history is off or empty, so Discovery currently works like Balanced.")));
                    }
                    panel = panel
                        .child(self.settings_card(
                            Some("Output"),
                            vec![
                                self.setting_choices(
                                    "Output device",
                                    s.devices
                                        .iter()
                                        .enumerate()
                                        .map(|(i, name)| {
                                            (
                                                name.clone(),
                                                i == s.device_index,
                                                UiCommand::AudioDevice(i),
                                            )
                                        })
                                        .collect(),
                                    cx,
                                ),
                                self.setting_row(
                                    text("volume-label", "Volume").font_weight(FontWeight::MEDIUM),
                                    div().w(px(220.)).child(self.setting_reveal(
                                        "settings-volume",
                                        self.settings_volume.clone(),
                                    )),
                                )
                                .into_any_element(),
                                normalization.into_any_element(),
                            ],
                        ))
                        .child(self.settings_card(
                            Some("Shuffle"),
                            vec![
                                self.setting_row(
                                    shuffle_label,
                                    self.choice_segments(
                                        "Shuffle style",
                                        [
                                            ("Random", ytm_player::ShuffleMode::Random),
                                            ("Balanced", ytm_player::ShuffleMode::Balanced),
                                            ("Discovery", ytm_player::ShuffleMode::Discovery),
                                        ]
                                        .into_iter()
                                        .map(|(name, v)| {
                                            (
                                                name.into(),
                                                s.shuffle_mode == v,
                                                UiCommand::ShuffleMode(v),
                                            )
                                        })
                                        .collect(),
                                        cx,
                                    ),
                                )
                                .into_any_element(),
                            ],
                        ))
                        .child(
                            self.settings_card(
                                Some("Background"),
                                [
                                    (
                                        "close-to-tray",
                                        "Keep playing when the window is closed",
                                        s.close_to_tray,
                                        UiCommand::CloseToTray(!s.close_to_tray),
                                    ),
                                    (
                                        "tray-icon",
                                        "Show an icon in the notification area",
                                        s.tray,
                                        UiCommand::TrayIcon(!s.tray),
                                    ),
                                    (
                                        "media-controls",
                                        "Media controls and the Windows media overlay",
                                        s.media_controls,
                                        UiCommand::MediaControls(!s.media_controls),
                                    ),
                                ]
                                .into_iter()
                                .map(|(id, label, value, command)| {
                                    self.setting_toggle(id, label, value, command, cx)
                                        .into_any_element()
                                })
                                .collect(),
                            ),
                        );
                }
                3 => panel = panel.child(self.render_studio(w, cx)),
                4 => {
                    panel = panel.child(self.settings_card(None, vec![self.shortcut_settings(cx)]))
                }
                5 => {
                    let dj = self.dj_settings(w, cx);
                    let toggle = |s: &Self, id, label, value, command, cx: &mut Context<Self>| {
                        s.setting_toggle(id, label, value, command, cx)
                            .into_any_element()
                    };
                    let mut lastfm = vec![toggle(
                        self,
                        "lastfm-enable",
                        "Scrobble to Last.fm",
                        s.lastfm_enabled,
                        UiCommand::LastfmEnabled(!s.lastfm_enabled),
                        cx,
                    )];
                    let lastfm_status = self
                        .setting_help(text("lastfm-status", s.lastfm_text.clone()))
                        .mt_0();
                    lastfm.push(
                        match match s.lastfm_action {
                            "connect" => Some(("Connect Last.fm", UiCommand::LastfmConnect)),
                            "cancel" => Some(("Cancel Last.fm", UiCommand::LastfmCancel)),
                            "disconnect" => {
                                Some(("Disconnect Last.fm", UiCommand::LastfmDisconnect))
                            }
                            _ => None,
                        } {
                            Some((label, command)) => self
                                .setting_row(
                                    lastfm_status,
                                    self.setting_button("lastfm-action", label, command, cx),
                                )
                                .into_any_element(),
                            None => lastfm_status.into_any_element(),
                        },
                    );
                    panel = panel
                        .child(self.settings_card(
                            Some("Mini player"),
                            vec![toggle(
                                self,
                                "mini-on-top",
                                "Keep mini player on top",
                                s.mini_player_on_top,
                                UiCommand::MiniPlayerOnTop(!s.mini_player_on_top),
                                cx,
                            )],
                        ))
                        .child(self.settings_card(
                            Some("Discord"),
                            vec![
                                toggle(
                                    self,
                                    "discord-enable",
                                    "Show what I'm listening to on Discord",
                                    s.discord_enabled,
                                    UiCommand::DiscordEnabled(!s.discord_enabled),
                                    cx,
                                ),
                                self.setting_row(
                                    text("When paused", "When paused")
                                        .font_weight(FontWeight::MEDIUM),
                                    self.choice_segments(
                                        "When paused",
                                        [("Clear my status", 0), ("Show as paused", 1)]
                                            .into_iter()
                                            .map(|(label, i)| {
                                                (
                                                    label.into(),
                                                    s.discord_when_paused == i,
                                                    UiCommand::DiscordWhenPaused(i),
                                                )
                                            })
                                            .collect(),
                                        cx,
                                    ),
                                )
                                .into_any_element(),
                                self.setting_help(text("discord-status", s.discord_text.clone()))
                                    .mt_0()
                                    .into_any_element(),
                            ],
                        ))
                        .child(self.settings_card(Some("Last.fm"), lastfm))
                        .child(self.settings_card(
                            Some("Local APIs"),
                            [
                                (
                                    "widget-server",
                                    "Stream widget server (Amuse)",
                                    s.widget_server,
                                    UiCommand::WidgetServer(!s.widget_server),
                                    "While on, any program or web page on this PC can read the current track. Read-only.",
                                    "widget-server-status",
                                    s.widget_server_text.clone(),
                                ),
                                (
                                    "control-pipe",
                                    "Toolbelt volume control",
                                    s.control_pipe,
                                    UiCommand::ControlPipe(!s.control_pipe),
                                    "Lets apps running under your account read and change the volume.",
                                    "control-pipe-status",
                                    s.control_pipe_text.clone(),
                                ),
                            ]
                            .into_iter()
                            .map(|(id, label, value, command, help, status_id, status)| {
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(toggle(self, id, label, value, command, cx))
                                    .child(self.setting_help(text((id, 0usize), help)).mt_0())
                                    .when(!status.is_empty(), |d| {
                                        d.child(self.setting_help(text(status_id, status)))
                                    })
                                    .into_any_element()
                            })
                            .collect(),
                        ))
                        .child(self.settings_card(Some("AI"), vec![dj]));
                }
                6 => {
                    panel =
                        panel.child(self.settings_card(None, vec![self.history_settings(&s, cx)]))
                }
                7 => {
                    let mut rows = vec![
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .flex_wrap()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(200.))
                                    .child(if self.extensions.rows.is_empty() {
                                        text(
                                            "extension-empty",
                                            "No extensions found. Copy an extension folder into the extensions folder, then rescan.",
                                        )
                                    } else {
                                        text("extension-warning", "Only enable extensions you trust.")
                                    }),
                            )
                            .child(self.setting_button(
                                "extensions-open",
                                "Open extensions folder",
                                UiCommand::ExtensionsOpen,
                                cx,
                            ))
                            .child(self.setting_button(
                                "extensions-rescan",
                                "Rescan",
                                UiCommand::Extension(ytm_extensions::Action::Rescan),
                                cx,
                            ))
                            .into_any_element(),
                    ];
                    for row in &self.extensions.rows {
                        let mut item = div()
                            .flex()
                            .flex_col()
                            .child(self.setting_toggle(
                                SharedString::from(format!("extension:{}", row.id)),
                                format!("Enable {} {}", row.name, row.version),
                                row.enabled,
                                UiCommand::Extension(ytm_extensions::Action::Toggle(
                                    row.id.clone(),
                                    !row.enabled,
                                )),
                                cx,
                            ))
                            .child(self.setting_help(text(
                                SharedString::from(format!("extension-description:{}", row.id)),
                                row.description.clone(),
                            )))
                            .child(self.setting_help(text(
                                SharedString::from(format!("extension-status:{}", row.id)),
                                row.status.clone(),
                            )));
                        if row.status.starts_with("Failed:") {
                            item = item.child(div().mt(px(8.)).child(self.setting_button(
                                SharedString::from(format!("extension-error:{}", row.id)),
                                "View error",
                                UiCommand::ExtensionViewError(row.id.clone()),
                                cx,
                            )));
                        }
                        rows.push(item.into_any_element());
                    }
                    panel = panel.child(self.settings_card(None, rows));
                    if let Some(confirmation) = &self.extensions.confirmation {
                        panel = panel.child(self.settings_card(
                            Some("Confirm"),
                            vec![
                                    crate::components::live::live(
                                        text("extension-disclosure", confirmation.text.clone()),
                                        false,
                                    )
                                    .into_any_element(),
                                    self.setting_reveal(
                                        "extension-consent-actions",
                                        div()
                                            .flex()
                                            .gap_2()
                                            .child(
                                                self.extension_confirm(confirmation, cx).primary(),
                                            )
                                            .child(self.setting_control(
                                                "extension-cancel",
                                                "Cancel extension enable",
                                                UiCommand::Extension(
                                                    ytm_extensions::Action::Cancel,
                                                ),
                                                cx,
                                            )),
                                    )
                                    .into_any_element(),
                                ],
                        ));
                    }
                }
                _ => {
                    panel = panel
                        .child(self.settings_card(Some("Updates"), vec![self.update_settings(cx)]))
                }
            }
        } else {
            panel = panel.child(text("settings-waiting", "Waiting for settings…"));
        }
        div()
            .id("settings-page")
            .track_focus(&self.settings_focus)
            .role(Role::Group)
            .aria_label("Settings")
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if !s.settings_tabs[s.settings_category].is_focused(w)
                    || e.keystroke.modifiers.control
                    || e.keystroke.modifiers.alt
                {
                    return;
                }
                let next = match e.keystroke.key.as_str() {
                    "down" | "right" => (s.settings_category + 1).min(8),
                    "up" | "left" => s.settings_category.saturating_sub(1),
                    "home" => 0,
                    "end" => 8,
                    _ => return,
                };
                s.leave_shortcuts(cx);
                s.settings_category = next;
                s.settings_category_scroll.scroll_to_item(next);
                s.settings_scroll.set_offset(point(px(0.), px(0.)));
                s.settings_tabs[next].focus(w, cx);
                cx.notify();
                cx.stop_propagation();
            }))
            .flex()
            .size_full()
            .min_w_0()
            .when(!side, |d| d.flex_col())
            .gap(px(if side { 32. } else { 12. }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .when(side, |d| d.w(px(220.)))
                    // The strip scrolls; it must not widen the page to its content.
                    .when(!side, |d| d.w_full().min_w_0().overflow_hidden())
                    .child(
                        div()
                            .id("settings-title")
                            .role(Role::Heading)
                            .aria_label("Settings")
                            .ml(px(14.))
                            .mb(px(14.))
                            .font_family("Segoe UI Variable Display")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(t.title))
                            .when(!side, |d| d.mb(px(4.)))
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .id("settings-categories")
                            .role(Role::TabList)
                            .aria_label("Settings sections")
                            .track_scroll(&self.settings_category_scroll)
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .overflow_y_scroll()
                            .when(!side, |d| {
                                d.h(px(44.))
                                    .flex_row()
                                    .items_center()
                                    .overflow_y_hidden()
                                    .overflow_x_scroll()
                            })
                            .children(CATEGORIES.iter().enumerate().map(|(i, label)| {
                                let current = i == category;
                                Button::element(("settings-category", i), *label)
                                    .icon(
                                        gpui_kit::component::Icon::new(ICONS[i]).with_size(px(16.)),
                                    )
                                    .selected(current)
                                    .flex_shrink_0()
                                    // Kit buttons centre their content; the spacer left-aligns it.
                                    .when(side, |b| b.w_full().child(div().flex_1()))
                                    .h(px(38.))
                                    .px(px(14.))
                                    .gap(px(12.))
                                    .text_size(px(t.body))
                                    .bg(if current {
                                        crate::theme::SOFT_HOVER.opacity(0.66)
                                    } else {
                                        transparent_black()
                                    })
                                    .text_color(if current { t.text } else { t.secondary })
                                    .tab_stop(current)
                                    .track_focus(&self.settings_tabs[i])
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.leave_shortcuts(cx);
                                        s.settings_category = i;
                                        s.settings_category_scroll.scroll_to_item(i);
                                        s.settings_scroll.set_offset(point(px(0.), px(0.)));
                                        s.settings_tabs[i].focus(w, cx);
                                        cx.notify();
                                    }))
                            })),
                    ),
            )
            .child(
                div()
                    .id("settings-panel")
                    .test_support()
                    .role(Role::Group)
                    .aria_label(format!("Settings: {}", CATEGORIES[category]))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.settings_scroll)
                    .child(panel),
            )
            .into_any_element()
    }
}

impl View {
    fn editor_focused(&self, w: &Window, cx: &App) -> bool {
        [
            &self.search,
            &self.filter_input,
            &self.custom_accent,
            &self.cookie_path,
            &self.playlist_name,
            &self.preset_name,
        ]
        .iter()
        .any(|input| input.focus_handle(cx).is_focused(w))
            || self
                .smart
                .inputs
                .values()
                .chain(self.dj.inputs.values())
                .any(|input| input.focus_handle(cx).is_focused(w))
    }
    pub fn global_shortcut(
        &mut self,
        action: ytm_app_runtime::shortcuts::Action,
        active: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.capture_global(action, w, cx) {
            return;
        }
        if self.shortcuts_suspended
            || self.popup.is_some()
            || self.dialog.is_some()
            || self.consent_mounted(w)
            || self.failed.is_some()
            || (active && self.editor_focused(w, cx))
        {
            return;
        }
        self.dispatch_shortcut(action, w, cx);
        tracing::info!(?action, "GPUI hotkey command accepted");
    }
    pub(super) fn settings_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.popup.is_some()
            || self.dialog.is_some()
            || self.consent_mounted(w)
            || self.editor_focused(w, cx)
        {
            return false;
        }
        // Space belongs to the focused control (rows, toggles and sliders included).
        if e.keystroke.key == "space"
            && !e.keystroke.modifiers.control
            && !e.keystroke.modifiers.alt
            && !self.root_focus.is_focused(w)
            && !self.now_focus.is_focused(w)
        {
            return false;
        }
        self.local_shortcut(e, false, w, cx)
    }
    /// The mini window's keys, as Slint `mini-player.slint` and `connect_mini`: capture mode
    /// suppresses them all; Escape expands; then the saved mini bindings; then plain Space
    /// toggles and plain arrows seek 5 s within the track. `own_space`: the focused control
    /// activates on Space itself (Slint Options `space-activates: true` and its `Switch`).
    pub(crate) fn mini_shortcut(
        &mut self,
        e: &KeyDownEvent,
        own_space: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.capturing() {
            cx.stop_propagation();
            return true;
        }
        let m = &e.keystroke.modifiers;
        let plain = !(m.control || m.alt || m.shift || m.platform);
        let key = e.keystroke.key.as_str();
        if key == "escape" {
            return !e.is_held && self.mini_key(UiCommand::ExpandMiniPlayer, cx);
        }
        // The mini keeps its fixed Space even when the saved Play/Pause binding changes, and
        // even over the other focused mini buttons (Slint `space-activates: false`).
        if key == "space" && plain && own_space {
            return false;
        }
        if key == "space" && plain {
            if e.is_held {
                cx.stop_propagation();
                return true;
            }
            return self.mini_key(UiCommand::TogglePause, cx);
        }
        if self.local_shortcut(e, true, w, cx) {
            return true;
        }
        let step = match key {
            "left" => -5.,
            "right" => 5.,
            _ => return false,
        };
        if !plain || !self.now.has_track {
            return false;
        }
        let from = self.mini_seek.unwrap_or(self.now.position);
        let position = (from + step).min(self.now.duration).max(0.);
        if !self.mini_key(UiCommand::Seek(position), cx) {
            return false;
        }
        // Slint's in-out mini `position`: repeated arrows step from the pending seek until a
        // real position or track change (not a metadata-only update) resynchronises it.
        self.mini_seek = Some(position);
        true
    }
    fn mini_key(&mut self, command: UiCommand, cx: &mut Context<Self>) -> bool {
        let sent = self.try_send(command, cx);
        if sent {
            cx.stop_propagation();
        }
        sent
    }
    fn local_shortcut(
        &mut self,
        e: &KeyDownEvent,
        mini: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use ytm_app_runtime::shortcuts::{ALL, Binding};
        if self.shortcuts_suspended || self.capturing() || e.is_held || self.failed.is_some() {
            return false;
        }
        let key = if e.keystroke.key == "space" {
            "Space"
        } else {
            &e.keystroke.key
        };
        let action = ALL.into_iter().filter(|a| !mini || a.mini()).find(|a| {
            Binding::parse(self.shortcuts.binding(*a)).is_ok_and(|b| {
                b.key.eq_ignore_ascii_case(key)
                    && b.ctrl == e.keystroke.modifiers.control
                    && b.alt == e.keystroke.modifiers.alt
                    && b.shift == e.keystroke.modifiers.shift
                    && !e.keystroke.modifiers.platform
            })
        });
        let Some(action) = action else {
            return false;
        };
        self.dispatch_shortcut(action, w, cx);
        cx.stop_propagation();
        true
    }
    fn dispatch_shortcut(
        &mut self,
        action: ytm_app_runtime::shortcuts::Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use ytm_app_runtime::shortcuts::Action;
        if self.now_open
            && matches!(
                action,
                Action::Home
                    | Action::Search
                    | Action::Library
                    | Action::Stats
                    | Action::Dj
                    | Action::Settings
                    | Action::Back
                    | Action::Forward
                    | Action::Filter
                    | Action::Queue
            )
        {
            self.close_now(w, cx);
        }
        match action {
            Action::Back => self.send(UiCommand::Back, cx),
            Action::Forward => self.send(UiCommand::Forward, cx),
            Action::Search => self.search.focus_handle(cx).focus(w, cx),
            Action::Filter if !self.filter.label.is_empty() => self.focus_filter(w, cx),
            Action::NowPlaying => self.open_now(w, cx),
            Action::Dj => self.send(UiCommand::Shortcut(action), cx),
            _ => self.send(UiCommand::Shortcut(action), cx),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::regressions::setup;
    use super::{AppearanceSettings, Density, PageView, Tokens, UiCommand, UiUpdate};
    use gpui_kit::base::test_support::find;
    use gpui_kit::{ElementId, Focusable, Modifiers, TestAppContext, VisualTestContext, point, px};
    use ytm_app_runtime::vm::model::{PageKind, SettingsView};
    pub(in crate::view) fn settings() -> SettingsView {
        SettingsView {
            signed_in: false,
            account_text: "Not signed in.".into(),
            devices: vec!["Default".into()],
            device_index: 0,
            media_controls: false,
            tray: false,
            close_to_tray: false,
            mini_player_on_top: true,
            discord_enabled: false,
            discord_when_paused: 0,
            discord_text: "Not configured".into(),
            lastfm_enabled: false,
            lastfm_text: "Not configured".into(),
            lastfm_action: "",
            widget_server: false,
            widget_server_text: String::new(),
            control_pipe: false,
            control_pipe_text: String::new(),
            normalization: true,
            listening_history: false,
            library_index_text: String::new(),
            library_index_enabled: false,
            history_text: String::new(),
            history_available: false,
            history_confirm_delete: false,
            shuffle_mode: Default::default(),
            discovery_has_signals: false,
            volume: 1.,
        }
    }
    pub(in crate::view) fn page(visit: u64, kind: PageKind) -> PageView {
        PageView {
            visit,
            generation: visit,
            update_in_place: false,
            ready: true,
            kind,
            title: "Settings".into(),
            provisional_title: String::new(),
            status: String::new(),
            status_kind: "",
            show_heading: true,
            chips: vec![],
            chip_index: 0,
            rows: vec![],
            liked: Default::default(),
            pinned: Default::default(),
            removable: false,
            playing: None,
        }
    }
    pub(in crate::view) fn click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
        let id = id.into();
        let bounds = cx.update(|w, _| {
            find(w, &[], &id)
                .unwrap_or_else(|| panic!("missing {id:?}"))
                .bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
    }
    #[gpui_kit::test]
    fn settings_destination_and_general_binding_mirror_runtime(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        click(cx, "settings");
        assert_eq!(cmd.pop(), Some(UiCommand::NavKey("settings".into())));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        click(cx, ("settings-category", 2usize));
        click(cx, "normalization");
        assert_eq!(cmd.pop(), Some(UiCommand::Normalization(false)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                assert!(
                    s.settings.as_ref().unwrap().normalization,
                    "no guessed state before acknowledgment"
                );
                s.settings_saved(false, 0, ytm_player::ShuffleMode::Random, None, cx);
                assert!(!s.settings.as_ref().unwrap().normalization);
            })
        });
        click(cx, "normalization");
        assert_eq!(cmd.pop(), Some(UiCommand::Normalization(true)));
        click(cx, ("Output device", 0usize));
        assert_eq!(cmd.pop(), Some(UiCommand::AudioDevice(0)));
        for (index, mode) in [
            ytm_player::ShuffleMode::Random,
            ytm_player::ShuffleMode::Balanced,
            ytm_player::ShuffleMode::Discovery,
        ]
        .into_iter()
        .enumerate()
        {
            click(cx, ("Shuffle style", index));
            assert_eq!(cmd.pop(), Some(UiCommand::ShuffleMode(mode)));
        }
        cx.update(|w, cx| {
            v.read(cx)
                .settings_volume
                .read(cx)
                .focus
                .clone()
                .focus(w, cx)
        });
        // Like the player bar's, this slider sets the level and unmutes in one command.
        let slider = |level| UiCommand::SetVolume {
            level: Some(level),
            muted: Some(false),
        };
        cx.simulate_keystrokes("home");
        assert_eq!(cmd.pop(), Some(slider(0.)));
        cx.simulate_keystrokes("right");
        assert_eq!(cmd.pop(), Some(slider(2.)));
        // It also carries the player bar's "Muted" description.
        let described = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|w, _| {
                gpui_kit::base::test_support::find_all(w, &[], &"range".into())
                    .iter()
                    .any(|n| {
                        n.label().is_some_and(|l| l == "Settings volume")
                            && n.description().is_some_and(|d| d.contains("Muted"))
                    })
            })
        };
        assert!(!described(cx));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Now(ytm_app_runtime::vm::player::NowPlayingView {
                        volume: 40.,
                        muted: true,
                        ..Default::default()
                    }),
                    cx,
                )
            })
        });
        assert!(described(cx));
    }
    #[gpui_kit::test]
    fn settings_appearance_commands_live_tokens_and_validation(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
                s.settings_category = 1;
            })
        });
        click(cx, ("Theme", 2usize));
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::AppearanceTheme("midnight".into()))
        );
        click(cx, ("Accent colour", 4usize));
        assert_eq!(cmd.pop(), Some(UiCommand::AppearanceAccent("iris".into())));
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let a = AppearanceSettings {
                    theme: "midnight".into(),
                    accent: "iris".into(),
                    density: Density::Compact,
                    text_scale: 120,
                    motion: ytm_app_runtime::settings::Motion::Reduced,
                    ..Default::default()
                };
                s.apply(UiUpdate::Appearance((&a).into()), cx);
                assert_eq!(s.tokens, Tokens::resolve(&a, false));
                assert!(cx.reduce_motion());
                s.custom_accent
                    .update(cx, |i, cx| i.set_value("#wrong", w, cx));
                s.apply_custom_accent(cx);
                assert!(s.settings_error.is_some());
                s.custom_accent
                    .update(cx, |i, cx| i.set_value("#123456", w, cx));
                s.apply_custom_accent(cx);
                assert!(s.settings_error.is_none());
            })
        });
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::AppearanceAccent("#123456".into()))
        );
        assert_eq!(cmd.pop(), None);
    }
    #[gpui_kit::test]
    fn settings_account_integrations_and_fence_use_commands(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        click(cx, "settings-signin");
        assert_eq!(cmd.pop(), Some(UiCommand::SignIn));
        // Background playback toggles live in the Playback & Audio "Background" card.
        click(cx, ("settings-category", 2usize));
        for (id, command) in [
            ("media-controls", UiCommand::MediaControls(true)),
            ("tray-icon", UiCommand::TrayIcon(true)),
        ] {
            click(cx, id);
            assert_eq!(cmd.pop(), Some(command));
        }
        // Tall enough that the Local APIs card is on screen without scrolling.
        cx.simulate_resize(gpui_kit::size(px(1280.), px(1800.)));
        click(cx, ("settings-category", 5usize));
        for (id, command) in [
            ("mini-on-top", UiCommand::MiniPlayerOnTop(false)),
            ("discord-enable", UiCommand::DiscordEnabled(true)),
            ("lastfm-enable", UiCommand::LastfmEnabled(true)),
            ("widget-server", UiCommand::WidgetServer(true)),
            ("control-pipe", UiCommand::ControlPipe(true)),
        ] {
            click(cx, id);
            assert_eq!(cmd.pop(), Some(command));
        }
        // Status wording is covered by vm::messages tests; `find` only sees interactive nodes.
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut view = settings();
                view.widget_server = true;
                view.widget_server_text = "Port 9863 is in use".into();
                view.control_pipe = true;
                view.control_pipe_text = "Listening for volume control.".into();
                s.apply(UiUpdate::Settings(view), cx);
            })
        });
        for (id, command) in [
            ("widget-server", UiCommand::WidgetServer(false)),
            ("control-pipe", UiCommand::ControlPipe(false)),
        ] {
            click(cx, id);
            assert_eq!(cmd.pop(), Some(command));
        }
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.account_changed(4, cx);
                assert!(s.settings.is_none());
                assert!(!s.signed_in);
            })
        });
    }
    #[gpui_kit::test]
    fn settings_history_restores_category_and_scroll(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
                s.settings_category = 1;
                s.settings_scroll.set_offset(point(px(0.), px(-125.)));
                s.navigation(2, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx);
                s.settings_category = 0;
                s.navigation(3, ytm_app_runtime::vm::ports::Navigation::Back);
                s.apply(UiUpdate::Page(page(3, PageKind::Settings)), cx);
                assert_eq!(s.settings_category, 1);
                assert_eq!(s.settings_scroll.offset().y, px(-125.));
            })
        });
    }
    #[gpui_kit::test]
    fn settings_shortcuts_follow_saved_bindings_and_do_not_steal_text(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.shortcuts
                    .assign(
                        ytm_app_runtime::shortcuts::Action::Settings,
                        "Ctrl+6",
                        false,
                    )
                    .unwrap();
                s.root_focus.focus(w, cx);
            })
        });
        cx.simulate_keystrokes("ctrl-6");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Shortcut(
                ytm_app_runtime::shortcuts::Action::Settings
            ))
        );
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.search.focus_handle(cx).focus(w, cx);
            })
        });
        cx.simulate_keystrokes("ctrl-6");
        assert_eq!(cmd.pop(), None);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                for action in [
                    ytm_app_runtime::shortcuts::Action::Search,
                    ytm_app_runtime::shortcuts::Action::Filter,
                    ytm_app_runtime::shortcuts::Action::Back,
                    ytm_app_runtime::shortcuts::Action::Forward,
                ] {
                    s.shortcuts.assign(action, "", false).unwrap();
                }
                s.back = true;
                s.forward = true;
                s.root_focus.focus(w, cx);
            })
        });
        cx.simulate_keystrokes("alt-left alt-right ctrl-l ctrl-f");
        assert_eq!(cmd.pop(), None);
        cx.update(|w, cx| assert!(v.read(cx).root_focus.is_focused(w)));
    }
    #[gpui_kit::test]
    fn settings_narrow_category_keyboard_reveals_selected_tab(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(gpui_kit::size(px(600.), px(700.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        cx.simulate_keystrokes("end");
        cx.update(|w, cx| {
            let bounds = find(w, &[], &("settings-category", 8usize).into())
                .unwrap()
                .bounds();
            assert!(v.read(cx).settings_tabs[8].is_focused(w));
            assert!(
                bounds.left() >= v.read(cx).settings_category_scroll.bounds().left()
                    && bounds.right() <= v.read(cx).settings_category_scroll.bounds().right(),
                "{bounds:?}"
            );
        });
    }
    #[gpui_kit::test]
    fn settings_tab_reveals_controls_below_the_fold(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(gpui_kit::size(px(900.), px(650.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        cx.simulate_keystrokes("right");
        cx.update(|_, cx| {
            assert!(v.read(cx).custom_accent.read(cx).input_bounds().size.width >= px(100.))
        });
        let mut reached = false;
        for _ in 0..36 {
            cx.simulate_keystrokes("tab");
            // Revealing a newly focused control schedules one subsequent layout.
            cx.update(|w, cx| w.draw(cx).clear(cx));
            reached = cx.update(|w, _| {
                let control = find(w, &[], &"appearance-reset".into()).unwrap();
                if control.focused() == Some(true) {
                    let panel = find(w, &[], &"settings-panel".into()).unwrap().bounds();
                    assert!(
                        panel.contains(&control.bounds().center()),
                        "focused control is clipped: {:?} / {panel:?}",
                        control.bounds()
                    );
                    true
                } else {
                    false
                }
            });
            if reached {
                break;
            }
        }
        assert!(reached, "Reset must be keyboard reachable");
        cx.update(|_, cx| v.read(cx).settings_scroll.set_offset(point(px(0.), px(0.))));
        cx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
        cx.update(|w, cx| {
            w.draw(cx).clear(cx);
            assert_eq!(v.read(cx).settings_scroll.offset().y, px(0.));
        });
    }
    #[gpui_kit::test]
    fn settings_remaining_appearance_bindings_and_category_keyboard(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(gpui_kit::size(px(1280.), px(1800.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        cx.simulate_keystrokes("right");
        cx.update(|w, cx| {
            assert_eq!(v.read(cx).settings_category, 1);
            assert!(v.read(cx).settings_tabs[1].is_focused(w));
        });
        for (id, command) in [
            (
                ("Accent source", 1usize),
                UiCommand::AppearanceAccentSource("artwork".into()),
            ),
            (
                ("Density", 1),
                UiCommand::AppearanceDensity("compact".into()),
            ),
            (
                ("Corner radius", 2),
                UiCommand::AppearanceRadius("round".into()),
            ),
            (("Text size", 3), UiCommand::AppearanceTextScale(120)),
            (("Motion", 1), UiCommand::AppearanceMotion("reduced".into())),
        ] {
            click(cx, id);
            assert_eq!(cmd.pop(), Some(command));
        }
        click(cx, "theme-defaults");
        assert_eq!(cmd.pop(), Some(UiCommand::AppearanceThemeDefaults));
        click(cx, "appearance-reset");
        assert_eq!(cmd.pop(), Some(UiCommand::AppearanceReset));
        cx.update(|w, cx| v.update(cx, |s, cx| s.settings_tabs[1].focus(w, cx)));
        cx.simulate_keystrokes("end home right");
        cx.update(|_, cx| assert_eq!(v.read(cx).settings_category, 1));
    }
    #[gpui_kit::test]
    fn settings_account_signout_lastfm_actions_and_extensions_keep_targets(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(gpui_kit::size(px(1280.), px(1800.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut m = settings();
                m.signed_in = true;
                m.tray = true;
                m.discord_enabled = true;
                s.apply(UiUpdate::Settings(m), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        click(cx, "settings-signout");
        assert_eq!(cmd.pop(), Some(UiCommand::SignOut));
        click(cx, ("settings-category", 2usize));
        click(cx, "close-to-tray");
        assert_eq!(cmd.pop(), Some(UiCommand::CloseToTray(true)));
        click(cx, ("settings-category", 5usize));
        click(cx, ("When paused", 1usize));
        assert_eq!(cmd.pop(), Some(UiCommand::DiscordWhenPaused(1)));
        for (action, command) in [
            ("connect", UiCommand::LastfmConnect),
            ("cancel", UiCommand::LastfmCancel),
            ("disconnect", UiCommand::LastfmDisconnect),
        ] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.settings.as_mut().unwrap().lastfm_action = action;
                    cx.notify();
                })
            });
            click(cx, "lastfm-action");
            assert_eq!(cmd.pop(), Some(command));
        }
        click(cx, ("settings-category", 7usize));
        click(cx, "extensions-rescan");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Extension(ytm_extensions::Action::Rescan))
        );
        click(cx, "extensions-open");
        assert_eq!(cmd.pop(), Some(UiCommand::ExtensionsOpen));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Extensions(ytm_extensions::State {
                        rows: vec![ytm_extensions::Row {
                            id: "synthetic".into(),
                            name: "Fixture".into(),
                            version: "1".into(),
                            description: String::new(),
                            status: "Failed: fixture".into(),
                            enabled: false,
                            valid: true,
                        }],
                        confirmation: Some(ytm_extensions::Confirmation {
                            id: "synthetic".into(),
                            text: "Synthetic permission request".into(),
                            serial: 7,
                        }),
                        ..Default::default()
                    }),
                    cx,
                )
            })
        });
        // Nothing is serialized app-side any more: each consent action is sent at once.
        for (id, command) in [
            (
                "extension:synthetic",
                UiCommand::Extension(ytm_extensions::Action::Toggle("synthetic".into(), true)),
            ),
            (
                "extension-error:synthetic",
                UiCommand::ExtensionViewError("synthetic".into()),
            ),
            (
                "extension-confirm",
                UiCommand::Extension(ytm_extensions::Action::Confirm(7)),
            ),
            (
                "extension-cancel",
                UiCommand::Extension(ytm_extensions::Action::Cancel),
            ),
        ] {
            click(cx, gpui_kit::SharedString::from(id));
            assert_eq!(cmd.pop(), Some(command));
        }
    }
    #[test]
    fn fix1_settings_semantic_text_has_accesskit_label_and_value() {
        use gpui_kit::Element;
        let text = super::text("disclosure", "Only enable ones you trust; read the queue");
        let mut node = gpui_kit::accesskit::Node::new(text.a11y_role().unwrap());
        text.write_a11y_info(&mut node);
        assert_eq!(
            node.label(),
            Some("Only enable ones you trust; read the queue")
        );
        // Windows derives the UIA name of static text from its value.
        assert_eq!(node.value(), node.label());
    }

    #[gpui_kit::test]
    fn fix1_extension_consent_focus_reveals_actions_below_inventory(cx: &mut TestAppContext) {
        let (v, cx, commands, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
                s.settings_category = 7;
                let state = ytm_extensions::State {
                    rows: (0..20)
                        .map(|i| ytm_extensions::Row {
                            id: format!("fake-{i}"),
                            name: format!("Fake {i}"),
                            version: "1".into(),
                            description: "Local synthetic extension".into(),
                            status: "Disabled".into(),
                            enabled: false,
                            valid: true,
                        })
                        .collect(),
                    confirmation: Some(ytm_extensions::Confirmation {
                        id: "fake-19".into(),
                        text: "Program trust and all requested capabilities".into(),
                        serial: 19,
                    }),
                    ..Default::default()
                };
                s.apply(UiUpdate::Extensions(state.clone()), cx);
                s.apply(UiUpdate::Extensions(state), cx);
            })
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.update(|w, cx| {
            let s = v.read(cx);
            assert!(s.extension_consent_focus.is_focused(w));
            assert!(s.settings_scroll.offset().y < px(0.));
            let confirm = find(w, &[], &"extension-confirm".into()).unwrap().bounds();
            assert!(s.settings_scroll.bounds().contains(&confirm.center()));
            let cancel = find(w, &[], &"extension-cancel".into()).unwrap().bounds();
            assert!(s.settings_scroll.bounds().contains(&cancel.center()));
        });
        let keystroke = gpui_kit::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui_kit::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
        assert_eq!(
            commands.pop(),
            Some(UiCommand::Extension(ytm_extensions::Action::Confirm(19)))
        );
        assert_eq!(commands.pop(), None);
    }

    #[gpui_kit::test]
    fn settings_failure_is_visible_and_does_not_claim_persistence(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
                s.settings_saved(
                    false,
                    0,
                    Default::default(),
                    Some(std::io::ErrorKind::PermissionDenied),
                    cx,
                );
                assert!(
                    s.settings_error
                        .as_ref()
                        .unwrap()
                        .contains("Could not save")
                );
            })
        });
    }
}
