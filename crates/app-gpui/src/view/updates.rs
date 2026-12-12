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
        let portable = u.portable;
        if let Some(version) = u.available.clone() {
            let (id, label, title, detail, confirm) = if portable {
                (
                    "updates-install-windows",
                    "Install on Windows".to_string(),
                    format!("Install Sillon {version} on Windows?"),
                    "Playback stops and Sillon closes. Setup installs or upgrades the Windows copy and starts it. Your portable folder stays unchanged.",
                    "Install on Windows",
                )
            } else {
                (
                    "updates-install",
                    format!("Install {version} and restart"),
                    format!("Install Sillon {version} and restart?"),
                    "Sillon closes, installs the update and starts again. Playback stops.",
                    "Install and restart",
                )
            };
            actions = actions.child(
                Button::element(id, label)
                    .primary()
                    .disabled(blocked)
                    .on_click(cx.listener(move |_, _, w, cx| {
                        let answer = w.prompt(
                            PromptLevel::Info,
                            &title,
                            Some(detail),
                            &[PromptButton::ok(confirm), PromptButton::cancel("Cancel")],
                            cx,
                        );
                        let version = version.clone();
                        cx.spawn(async move |this, cx| {
                            if answer.await != Ok(0) {
                                return;
                            }
                            let _ = this.update(cx, |s, cx| {
                                if s.updates.as_ref().is_some_and(|shown| {
                                    !shown.busy
                                        && !shown.restarting
                                        && shown.portable == portable
                                        && shown.available.as_deref() == Some(version.as_str())
                                }) {
                                    let action = if portable {
                                        Action::InstallOnWindows(version)
                                    } else {
                                        Action::Install(version)
                                    };
                                    s.send(UiCommand::Update(action), cx);
                                }
                            });
                        })
                        .detach();
                    })),
            );
        }
        if portable {
            actions = actions.child(
                Button::element("updates-releases", "Open Releases")
                    .disabled(blocked)
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !crate::native::open_releases() {
                            s.settings_native_error("Could not open Releases in the browser.", cx);
                        }
                    })),
            );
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
            .when(portable, |d| {
                d.child(settings::text(
                    "updates-portable",
                    "You’re running a portable copy. Choose Check now to see if you can install or upgrade the Windows copy.",
                ))
            })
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
        // Busy disables the actions.
        push(
            cx,
            Updates {
                busy: true,
                ..available.clone()
            },
        );
        click(cx, "updates-check");
        assert_eq!(cmd.pop(), None);
        let portable = Updates {
            portable: true,
            ..available.clone()
        };
        push(
            cx,
            Updates {
                available: None,
                ..portable.clone()
            },
        );
        cx.update(|w, _| {
            assert!(find(w, &[], &"updates-install".into()).is_none());
            assert!(find(w, &[], &"updates-install-windows".into()).is_none());
            assert!(find(w, &[], &"updates-releases".into()).is_some());
        });
        push(cx, portable.clone());
        cx.update(|w, _| {
            assert!(find(w, &[], &"updates-install".into()).is_none());
            assert!(find(w, &[], &"updates-releases".into()).is_some());
        });
        click(cx, "updates-install-windows");
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(cmd.pop(), None);
        for stale in [
            available.clone(),
            Updates {
                available: Some("9.0.1".into()),
                ..portable.clone()
            },
            Updates {
                busy: true,
                ..portable.clone()
            },
        ] {
            push(cx, portable.clone());
            click(cx, "updates-install-windows");
            push(cx, stale);
            cx.simulate_prompt_answer("Install on Windows");
            cx.run_until_parked();
            assert_eq!(cmd.pop(), None);
        }
        push(cx, portable);
        click(cx, "updates-install-windows");
        cx.simulate_prompt_answer("Install on Windows");
        cx.run_until_parked();
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Update(Action::InstallOnWindows("9.0.0".into())))
        );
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
