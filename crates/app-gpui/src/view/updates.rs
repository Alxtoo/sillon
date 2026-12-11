//! Settings → About → Updates (ytm_app_runtime::updates).
use super::*;
use crate::components::live::live;
use ytm_app_runtime::updates::Action;

impl View {
    pub(super) fn update_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let u = self.updates.clone().unwrap_or_default();
        let blocked = self.failed.is_some() || self.shortcuts_suspended || u.busy || u.restarting;
        let mut actions = div().flex().flex_wrap().gap_2().child(
            self.setting_control(
                "updates-check",
                "Check now",
                UiCommand::Update(Action::CheckNow),
                cx,
            )
            .disabled(blocked),
        );
        if let Some(version) = u.available.clone() {
            actions = actions.child(if u.portable {
                Button::element("updates-releases", "Open Releases")
                    .disabled(blocked)
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !crate::native::open_releases() {
                            s.settings_native_error("Could not open Releases in the browser.", cx);
                        }
                    }))
            } else {
                Button::element("updates-install", format!("Install {version} and restart"))
                    .primary()
                    .disabled(blocked)
                    .on_click(cx.listener(move |_, _, w, cx| {
                        let answer = w.prompt(
                            PromptLevel::Info,
                            &format!("Install Sillon {version} and restart?"),
                            Some("Sillon closes, installs the update and starts again. Playback stops."),
                            &[PromptButton::ok("Install and restart"), PromptButton::cancel("Cancel")],
                            cx,
                        );
                        let version = version.clone();
                        cx.spawn(async move |this, cx| {
                            if answer.await != Ok(0) {
                                return;
                            }
                            let _ = this.update(cx, |s, cx| {
                                // Only the version this dialog named; the runtime checks it again.
                                let shown = s.updates.as_ref().and_then(|u| u.available.as_deref());
                                if shown == Some(version.as_str()) {
                                    s.send(UiCommand::Update(Action::Install(version)), cx);
                                }
                            });
                        })
                        .detach();
                    }))
            });
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(settings::text(
                "about-version",
                format!("Sillon {}", env!("CARGO_PKG_VERSION")),
            ))
            .child(self.setting_toggle(
                "check-updates",
                "Check for updates automatically",
                u.enabled,
                UiCommand::Update(Action::Enable(!u.enabled)),
                cx,
            ))
            .child(settings::text(
                "updates-help",
                "Checks GitHub Releases shortly after start and then daily. Nothing is installed until you confirm.",
            ))
            .when(!u.status.is_empty(), |d| {
                d.child(live(settings::text("updates-status", u.status.clone()), false))
            })
            .child(self.setting_reveal("updates-actions", actions))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::regressions::setup;
    use super::super::settings::tests::{click, page, settings};
    use super::Action;
    use gpui_kit::TestAppContext;
    use gpui_kit::base::test_support::find;
    use ytm_app_runtime::updates::View as Updates;
    use ytm_app_runtime::vm::model::{PageKind, UiCommand, UiUpdate};

    #[gpui_kit::test]
    fn updates_check_confirm_install_and_restart(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let push = |cx: &mut gpui_kit::VisualTestContext, u: Updates| {
            cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Updates(u), cx)));
            cx.run_until_parked();
        };
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Settings(settings()), cx);
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            })
        });
        click(cx, ("settings-category", 8usize));
        let available = Updates {
            enabled: true,
            status: "Sillon 9.0.0 is available.".into(),
            available: Some("9.0.0".into()),
            ..Updates::default()
        };
        push(cx, available.clone());
        click(cx, "check-updates");
        assert_eq!(cmd.pop(), Some(UiCommand::Update(Action::Enable(false))));
        click(cx, "updates-check");
        assert_eq!(cmd.pop(), Some(UiCommand::Update(Action::CheckNow)));
        // Cancel in the native dialog sends nothing.
        click(cx, "updates-install");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(cmd.pop(), None);
        // A different version arriving while the dialog is open is not installed.
        click(cx, "updates-install");
        push(
            cx,
            Updates {
                available: Some("9.0.1".into()),
                ..available.clone()
            },
        );
        cx.simulate_prompt_answer("Install and restart");
        cx.run_until_parked();
        assert_eq!(cmd.pop(), None);
        click(cx, "updates-install");
        cx.simulate_prompt_answer("Install and restart");
        cx.run_until_parked();
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Update(Action::Install("9.0.1".into())))
        );
        // Busy disables the actions; a portable copy offers Releases instead of Setup.
        push(
            cx,
            Updates {
                busy: true,
                ..available.clone()
            },
        );
        click(cx, "updates-check");
        assert_eq!(cmd.pop(), None);
        push(
            cx,
            Updates {
                portable: true,
                ..available.clone()
            },
        );
        cx.update(|w, _| {
            assert!(find(w, &[], &"updates-install".into()).is_none());
            assert!(find(w, &[], &"updates-releases".into()).is_some());
        });
        push(
            cx,
            Updates {
                restarting: true,
                ..available
            },
        );
        assert!(
            cx.cx.windows().is_empty(),
            "restarting closes the windows so Setup can run"
        );
    }
}
