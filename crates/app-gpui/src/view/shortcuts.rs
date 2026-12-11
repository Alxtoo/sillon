//! Shortcut editing as in Slint's `shortcuts.slint` / `ui/shortcuts.rs`. Bindings, validity and
//! conflicts come from the runtime `shortcuts::Settings`; this file only owns the capture panel.
use super::*;
use ytm_app_runtime::shortcuts::{ALL, Action, Binding, Edit};

const UNAVAILABLE: &str = "A global shortcut could not be registered; another app may be using it.";

/// The open capture panel. `action == None` means normal shortcut dispatch is live.
#[derive(Default)]
pub(super) struct Capture {
    pub(super) action: Option<Action>,
    /// `View::capture_seq` when this panel opened; 0 when closed.
    pub(super) id: u64,
    pub(super) error: String,
    pub(super) pending: String,
    pub(super) conflict: bool,
}

impl View {
    /// Capture only counts while its section is mounted: even before the next render clears a
    /// leftover, no key is intercepted and no dispatch is suspended off the Shortcuts section.
    pub fn capturing(&self) -> bool {
        self.capture_action().is_some()
    }
    fn capture_action(&self) -> Option<Action> {
        self.shortcut_capture
            .action
            .filter(|_| self.shortcuts_shown())
    }
    /// Per-action registration failures from the native host, as Slint's `hotkeys::configure`.
    pub fn shortcut_registration(
        &mut self,
        failures: std::collections::BTreeSet<Action>,
        cx: &mut Context<Self>,
    ) {
        if failures.is_empty() {
            if self.settings_error.as_deref() == Some(UNAVAILABLE) {
                self.settings_error = None;
            }
        } else {
            self.settings_error = Some(UNAVAILABLE.into());
        }
        self.shortcut_failures = failures;
        cx.notify();
    }
    /// The native message window could not be created; nothing can be registered.
    pub fn hotkeys_unavailable(&mut self, cx: &mut Context<Self>) {
        self.hotkeys_unavailable = true;
        cx.notify();
    }
    pub(super) fn cancel_capture(&mut self, cx: &mut Context<Self>) {
        if self.shortcut_capture.action.is_some() {
            self.shortcut_capture = Capture::default();
            cx.notify();
        }
    }
    /// Navigation away: nothing stays suspended or armed behind an unmounted panel, and every
    /// callback of the frame being left is retired.
    pub fn leave_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.cancel_capture(cx);
        self.shortcut_reset_confirm = false;
        self.shortcut_fence += 1;
        // Rendered callbacks hold the old fence; a fresh frame re-issues them.
        cx.notify();
    }
    /// The Shortcuts section is what the top-level render mounts right now.
    pub(super) fn shortcuts_shown(&self) -> bool {
        !self.now_open
            && self.settings_category == 4
            && self.settings.is_some()
            && self
                .page
                .as_ref()
                .is_some_and(|p| p.kind == ytm_app_runtime::vm::model::PageKind::Settings)
    }
    /// Runs in every top-level render, whatever the page. Capture exists only while its panel is
    /// mounted and focused (focus events fire only for an active window, so blur is checked per
    /// frame), and the reset confirmation only while its section is shown.
    pub(super) fn reconcile_capture(&mut self, w: &Window, cx: &mut Context<Self>) {
        let shown = self.shortcuts_shown();
        if self.shortcut_capture.action.is_some()
            && !(shown && self.shortcut_capture_focus.contains_focused(w, cx))
        {
            self.shortcut_capture = Capture::default();
        }
        if !shown {
            self.shortcut_reset_confirm = false;
        }
    }
    pub(super) fn shortcuts_changed(&mut self, cx: &mut Context<Self>) {
        // Newer settings retire every rendered callback and disarm "Reset all".
        self.shortcut_fence += 1;
        self.shortcut_reset_confirm = false;
        if self.shortcuts_suspended {
            self.leave_shortcuts(cx);
        } else if let Some(action) = self.shortcut_capture.action
            && self.shortcut_capture.conflict
        {
            // The conflict was computed against older settings; re-derive it from the new ones.
            match self
                .shortcuts
                .conflict(action, &self.shortcut_capture.pending)
            {
                Some(other) => {
                    self.shortcut_capture.error = format!("Already used by {}", other.label())
                }
                None => {
                    self.shortcut_capture = Capture {
                        action: Some(action),
                        id: self.shortcut_capture.id,
                        ..Default::default()
                    }
                }
            }
        }
    }
    fn change_focus(&self, action: Action) -> FocusHandle {
        self.shortcut_change_focus[ALL.iter().position(|a| *a == action).unwrap_or(0)].clone()
    }
    fn begin_capture(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if !self.shortcuts_shown() {
            return;
        }
        // A new identity retires the replaced panel's buttons, even within one frame.
        self.capture_seq += 1;
        self.shortcut_capture = Capture {
            action: Some(action),
            id: self.capture_seq,
            ..Default::default()
        };
        self.shortcut_capture_focus.focus(w, cx);
        cx.notify();
    }
    /// Close the panel; focus returns to its Change button only if the panel held it.
    fn end_capture(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let held = self.shortcut_capture_focus.contains_focused(w, cx);
        self.cancel_capture(cx);
        if held {
            self.change_focus(action).focus(w, cx);
        }
    }
    /// Slint's `propose`: send `edit` when the runtime accepts `text`, otherwise show why.
    fn propose(
        &mut self,
        action: Action,
        text: &str,
        edit: Edit,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The runtime's own `assign` is the validator; the probe never touches mirrored state.
        match self.shortcuts.clone().assign(action, text, false) {
            Ok(()) => {
                self.send(UiCommand::ShortcutEdit(edit), cx);
                self.end_capture(action, w, cx);
            }
            Err(error) => {
                let pending = Binding::parse(text)
                    .ok()
                    .filter(|b| b.valid_for(action))
                    .map(|b| b.canonical())
                    .filter(|b| self.shortcuts.conflict(action, b).is_some());
                self.shortcut_capture = Capture {
                    action: Some(action),
                    id: self.shortcut_capture.id,
                    error,
                    conflict: pending.is_some(),
                    pending: pending.unwrap_or_default(),
                };
                if !self.shortcut_capture_focus.contains_focused(w, cx) {
                    self.shortcut_capture_focus.focus(w, cx);
                }
                cx.notify();
            }
        }
    }
    /// A registered global key arrives as WM_HOTKEY; while capturing it is the proposed chord.
    pub(super) fn capture_global(
        &mut self,
        fired: Action,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = self.capture_action() else {
            return false;
        };
        if let Ok(binding) = Binding::parse(self.shortcuts.binding(fired)) {
            let text = binding.canonical();
            self.propose(
                action,
                &text,
                Edit::Assign(action, text.clone(), false),
                w,
                cx,
            );
        }
        true
    }
    /// Runs as an app keystroke interceptor, ahead of key bindings and raw key handlers, so a
    /// captured chord can never also run an action. `main` is false for other windows (mini).
    pub(super) fn capture_key(
        &mut self,
        keystroke: &Keystroke,
        main: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = self.capture_action() else {
            return;
        };
        if !main {
            // Slint's mini window swallows keys while the main window captures.
            cx.stop_propagation();
            return;
        }
        let key = keystroke.key.as_str();
        let m = keystroke.modifiers;
        if key == "escape" {
            self.cancel_capture(cx);
            self.change_focus(action).focus(w, cx);
            cx.stop_propagation();
            return;
        }
        // Tab stays keyboard navigation (it reaches the panel's buttons), and Enter/Space belong
        // to a focused button. None of them can be a binding.
        let on_button = self.shortcut_capture_focus.contains_focused(w, cx)
            && !self.shortcut_capture_focus.is_focused(w);
        if key == "tab"
            || (self.shortcut_capture.conflict && key == "enter")
            || (on_button && matches!(key, "enter" | "space") && !m.modified())
        {
            return;
        }
        cx.stop_propagation();
        let text = format!(
            "{}{}{}{}{}",
            if m.platform { "Win+" } else { "" },
            if m.control { "Ctrl+" } else { "" },
            if m.alt { "Alt+" } else { "" },
            if m.shift { "Shift+" } else { "" },
            key
        );
        match Binding::parse(&text) {
            Ok(binding) => {
                let text = binding.canonical();
                self.propose(
                    action,
                    &text,
                    Edit::Assign(action, text.clone(), false),
                    w,
                    cx,
                );
            }
            Err(error) => {
                self.shortcut_capture = Capture {
                    action: Some(action),
                    id: self.shortcut_capture.id,
                    error: error.into(),
                    ..Default::default()
                };
                cx.notify();
            }
        }
    }
    fn shortcut_status(&self, action: Action) -> &'static str {
        let s = &self.shortcuts;
        let binding = s.binding(action);
        let global = s.global_actions.contains(action.id());
        let valid = Binding::parse(binding).is_ok_and(|b| b.global_valid());
        if global && !binding.is_empty() && !valid {
            "Global requires at least two modifiers"
        } else if self.hotkeys_unavailable {
            // Same set Slint reports when its message window is missing.
            if s.global_enabled && !self.shortcuts_suspended && action.global() && global && valid {
                "Global shortcuts unavailable"
            } else {
                ""
            }
        } else if self.shortcut_failures.contains(&action) {
            "In use by another app"
        } else {
            ""
        }
    }
    fn shortcut_button(
        &self,
        id: String,
        label: &'static str,
        name: String,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui_kit::component::button::Button {
        let fence = self.shortcut_fence;
        Button::element(SharedString::from(id), label)
            .accessibility_label(name)
            .disabled(self.failed.is_some() || self.shortcuts_suspended)
            .on_click(cx.listener(move |s, _, w, cx| {
                // A click through a retired frame, or after the section was left, does nothing.
                if s.shortcut_fence == fence && s.shortcuts_shown() {
                    click(s, w, cx)
                }
            }))
    }
    fn capture_panel(&self, action: Action, cx: &mut Context<Self>) -> AnyElement {
        let capture = &self.shortcut_capture;
        let (pending, panel) = (capture.pending.clone(), capture.id);
        let owner = self.shortcuts.conflict(action, &pending);
        div()
            .id("shortcut-capture")
            .test_support()
            .track_focus(&self.shortcut_capture_focus)
            .role(Role::Group)
            .aria_label(format!("Press a shortcut for {}", action.label()))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(self.tokens.focus)
            .rounded(px(self.tokens.radius[1]))
            .child(settings::text(
                "shortcut-capture-prompt",
                "Press a shortcut… (Esc to cancel)",
            ))
            .when(!capture.error.is_empty(), |d| {
                d.child(crate::components::live::live(
                    div()
                        .id("shortcut-capture-error")
                        .test_support()
                        .role(Role::Alert)
                        .aria_label(capture.error.clone())
                        .text_size(px(self.tokens.caption))
                        .child(capture.error.clone()),
                    true,
                ))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(capture.conflict, |d| {
                        d.child(self.shortcut_button(
                            "shortcut-replace".into(),
                            "Replace",
                            format!("Replace {}", action.label()),
                            cx,
                            move |s, w, cx| {
                                // Only the conflict this button was rendered for may be replaced:
                                // same panel, action, chord and current owner, with every shortcut
                                // edit this view sent already handled (any could move the owner).
                                let c = &s.shortcut_capture;
                                if c.id != panel
                                    || c.action != Some(action)
                                    || !s.shortcuts_synced()
                                    || !c.conflict
                                    || c.pending != pending
                                    || owner.is_none()
                                    || s.shortcuts.conflict(action, &pending) != owner
                                {
                                    return;
                                }
                                s.send(
                                    UiCommand::ShortcutEdit(Edit::Assign(
                                        action,
                                        pending.clone(),
                                        true,
                                    )),
                                    cx,
                                );
                                s.cancel_capture(cx);
                                s.change_focus(action).focus(w, cx);
                            },
                        ))
                    })
                    .child(self.shortcut_button(
                        "shortcut-capture-cancel".into(),
                        "Cancel",
                        "Cancel".into(),
                        cx,
                        move |s, w, cx| {
                            // A replaced or closed panel's Cancel never closes a newer one.
                            if s.shortcut_capture.id == panel {
                                s.cancel_capture(cx);
                                s.change_focus(action).focus(w, cx);
                            }
                        },
                    )),
            )
            .into_any_element()
    }
    pub(super) fn shortcut_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.shortcuts;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.setting_toggle(
                "shortcuts-global",
                "Allow global shortcuts (work when the app isn't focused)",
                s.global_enabled,
                UiCommand::ShortcutEdit(Edit::GlobalEnabled(!s.global_enabled)),
                cx,
            ))
            .child(
                settings::text(
                    "shortcuts-help",
                    "Global shortcuts require two modifiers: Control, Alt or Shift.",
                )
                .text_color(self.tokens.secondary),
            );
        let mut group = "";
        for (index, action) in ALL.into_iter().enumerate() {
            if action.group() != group {
                group = action.group();
                panel = panel.child(
                    settings::text(SharedString::from(format!("shortcut-group:{group}")), group)
                        .font_weight(FontWeight::SEMIBOLD),
                );
            }
            let id = action.id();
            let label = action.label();
            let binding = s.binding(action);
            let name = format!(
                "{label}: {}",
                if binding.is_empty() {
                    "Unbound".into()
                } else {
                    binding.replace("Ctrl", "Control")
                }
            );
            let global = s.global_actions.contains(id);
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id(SharedString::from(format!("shortcut:{id}")))
                        .test_support()
                        .role(Role::Label)
                        .aria_label(name.clone())
                        .aria_value(name)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(160.)).child(label))
                        .child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded(px(self.tokens.radius[0]))
                                .border_1()
                                .border_color(self.tokens.divider)
                                .bg(self.tokens.elevated)
                                .child(if binding.is_empty() {
                                    "Unbound".to_owned()
                                } else {
                                    binding.to_owned()
                                }),
                        ),
                )
                .child(
                    self.setting_reveal(
                        SharedString::from(format!("shortcut-change-row:{id}")),
                        self.shortcut_button(
                            format!("shortcut-change:{id}"),
                            "Change",
                            format!("Change {label}"),
                            cx,
                            move |s, w, cx| s.begin_capture(action, w, cx),
                        )
                        .ghost()
                        .track_focus(&self.shortcut_change_focus[index]),
                    ),
                )
                .child(
                    self.setting_reveal(
                        SharedString::from(format!("shortcut-clear-row:{id}")),
                        self.shortcut_button(
                            format!("shortcut-clear:{id}"),
                            "Clear",
                            format!("Clear {label}"),
                            cx,
                            move |s, _, cx| {
                                s.cancel_capture(cx);
                                s.send(UiCommand::ShortcutEdit(Edit::Clear(action)), cx);
                            },
                        )
                        .ghost(),
                    ),
                )
                .child(
                    self.setting_reveal(
                        SharedString::from(format!("shortcut-reset-row:{id}")),
                        self.shortcut_button(
                            format!("shortcut-reset:{id}"),
                            "Reset",
                            format!("Reset {label}"),
                            cx,
                            move |s, w, cx| {
                                s.cancel_capture(cx);
                                s.propose(
                                    action,
                                    action.default_binding(),
                                    Edit::Reset(action),
                                    w,
                                    cx,
                                );
                            },
                        )
                        .ghost(),
                    ),
                );
            if action.global() {
                let control = SharedString::from(format!("shortcut-global:{id}"));
                row = row.child(
                    self.setting_reveal(
                        control.clone(),
                        self.setting_control(
                            control,
                            "Global",
                            UiCommand::ShortcutEdit(Edit::Global(action, !global)),
                            cx,
                        )
                        .accessibility_label(format!("Global {label}"))
                        .toggled(global)
                        .selected(global),
                    ),
                );
            }
            panel = panel.child(row);
            let status = self.shortcut_status(action);
            if !status.is_empty() {
                panel = panel.child(
                    div()
                        .id(SharedString::from(format!("shortcut-status:{id}")))
                        .test_support()
                        .role(Role::Label)
                        .aria_label(status)
                        .aria_value(status)
                        .text_size(px(self.tokens.caption))
                        .text_color(self.tokens.secondary)
                        .child(status),
                );
            }
            if self.shortcut_capture.action == Some(action) {
                panel = panel.child(
                    self.setting_reveal("shortcut-capture-row", self.capture_panel(action, cx)),
                );
            }
        }
        let confirm = self.shortcut_reset_confirm;
        panel
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        self.setting_reveal(
                            "shortcuts-reset-all-row",
                            self.shortcut_button(
                                "shortcuts-reset-all".into(),
                                if confirm {
                                    "Confirm reset all shortcuts"
                                } else {
                                    "Reset all to defaults"
                                },
                                if confirm {
                                    "Confirm reset all shortcuts"
                                } else {
                                    "Reset all to defaults"
                                }
                                .into(),
                                cx,
                                move |s, _, cx| {
                                    // The step this frame rendered decides, never a flag that an
                                    // earlier click through the same frame changed.
                                    // An edit sent since this frame disarmed it, and one still
                                    // unprocessed means the mirror is not what would be reset.
                                    let armed = s.shortcut_reset_confirm && s.shortcuts_synced();
                                    if confirm && armed {
                                        s.send(UiCommand::ShortcutEdit(Edit::ResetAll), cx);
                                    } else if !confirm {
                                        s.cancel_capture(cx);
                                    }
                                    s.shortcut_reset_confirm = !confirm;
                                    s.shortcut_fence += 1;
                                    cx.notify();
                                },
                            )
                            .track_focus(&self.shortcut_reset_focus),
                        ),
                    )
                    .when(confirm, |d| {
                        d.child(self.setting_reveal(
                            "shortcuts-reset-cancel-row",
                            self.shortcut_button(
                                "shortcuts-reset-cancel".into(),
                                "Cancel reset",
                                "Cancel reset".into(),
                                cx,
                                |s, w, cx| {
                                    s.shortcut_reset_confirm = false;
                                    s.shortcut_fence += 1;
                                    s.shortcut_reset_focus.focus(w, cx);
                                    cx.notify();
                                },
                            ),
                        ))
                    }),
            )
            .into_any_element()
    }
}
