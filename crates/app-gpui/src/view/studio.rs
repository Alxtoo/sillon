use super::*;
use crate::components::popup::{Dismiss, Popup};
use ytm_app_runtime::vm::model::studio_model::Command as StudioCommand;

mod lyrics;

fn studio_pill(id: impl Into<ElementId>, label: &str, t: &Tokens) -> gpui_kit::base::Button {
    let focus = t.focus;
    let hover = t.hover;
    gpui_kit::base::Button::new(id)
        .accessibility_label(label.to_owned())
        .child(label.to_owned())
        .min_h(px(t.control.max(40.)))
        .px_4()
        .rounded_full()
        .border_1()
        .border_color(transparent_black())
        .text_size(px(t.body * 13. / 14.))
        .font_weight(FontWeight::MEDIUM)
        .hover(move |d| d.border_color(hover))
        .focus_visible(move |d| d.border_color(focus))
}

fn studio_output(t: &Tokens, levels: Option<[usize; 2]>) -> Div {
    let description = match levels {
        Some([l, r]) => format!("Output level: left {l} of 28, right {r} of 28"),
        None => "Output level unavailable".to_owned(),
    };
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(
            div()
                .text_color(t.secondary)
                .text_size(px(t.body * 13. / 14.))
                .child(if levels.is_some() {
                    "Output"
                } else {
                    "Output unavailable"
                }),
        )
        .child(
            div()
                .id("output-meter")
                .test_support()
                .role(Role::Image)
                .aria_label(description)
                .flex()
                .flex_col()
                .gap_1()
                .children(levels.unwrap_or([0; 2]).map(|lit| {
                    div().flex().gap(px(2.)).children((1..=28).map(|i| {
                        let color = if i == lit {
                            t.accent
                        } else if i < lit {
                            t.secondary
                        } else {
                            t.divider
                        };
                        div().w(px(6.)).h(px(9.)).rounded(px(1.)).bg(color)
                    }))
                })),
        )
}

impl View {
    fn studio_switch(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        command: fn(bool) -> StudioCommand,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Switch {
        let t = &self.tokens;
        let focus = t.focus;
        let view = cx.weak_entity();
        let activate = move |cx: &mut App| {
            let _ = view.update(cx, |s, cx| {
                s.send(UiCommand::AudioStudio(command(!checked)), cx)
            });
        };
        let toggle = activate.clone();
        gpui_kit::base::Switch::new(id)
            .checked(checked)
            .accessibility_label(label)
            .disabled(self.failed.is_some())
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(40.))
            .when(id == "eq-enable", |d| d.flex_row_reverse())
            .border_1()
            .border_color(transparent_black())
            .rounded(px(12.))
            .focus_visible(move |d| d.border_color(focus))
            .child(
                div()
                    .w(px(44.))
                    .h(px(24.))
                    .p(px(3.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(if checked { t.accent } else { t.divider })
                    .when(checked, |d| d.justify_end())
                    .child(div().size(px(18.)).rounded_full().bg(if checked {
                        t.on_accent
                    } else {
                        t.secondary
                    })),
            )
            .child(label)
            .on_change(move |_, _, _, cx| toggle(cx))
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| activate(cx))
    }

    pub(super) fn action_status(&self) -> impl IntoElement {
        let text = if self.mutations > 0 {
            "Updating…".to_owned()
        } else {
            self.status.clone()
        };
        crate::components::live::live(
            div()
                .id("action-status")
                .test_support()
                .role(Role::Status)
                .aria_label(text.clone())
                .px_4()
                .pb_2()
                .text_size(px(self.tokens.caption))
                .text_color(self.tokens.secondary)
                .child(text.clone().test_text(text)),
            false,
        )
    }

    /// Also called by the mini window: the hidden main window does not render (P117C-R1-004).
    pub(crate) fn refresh_accent(&mut self, cx: &mut Context<Self>) {
        let accent = self
            .now
            .thumbnail
            .as_deref()
            .and_then(|u| self.artwork.accent(u));
        let tokens = Tokens::with_artwork(
            &self.appearance,
            ytm_app_runtime::appearance::system_reduced_motion(),
            accent,
        );
        if self.tokens != tokens {
            self.tokens = tokens;
            self.tokens.install(cx);
        }
    }
    pub(super) fn open_now(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_shortcuts(cx);
        self.now_open = true;
        self.now_focus.clone().focus(w, cx);
        cx.notify();
    }
    pub(super) fn close_now(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.now_open = false;
        self.studio_open = false;
        self.expand_focus.clone().focus(w, cx);
        cx.notify();
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn popup(
        &mut self,
        title: &str,
        labels: &[&str],
        modal: bool,
        commands: Vec<Option<UiCommand>>,
        restore: FocusHandle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_target = None;
        self.pending_focus = false;
        let popup =
            cx.new(|cx| Popup::new(title, labels, modal, restore, self.tokens.clone(), w, cx));
        self.popup_subscription = Some(cx.subscribe(&popup, move |this, _, Dismiss(index), cx| {
            if index.is_none() && modal {
                this.send(UiCommand::CloseDialog, cx);
            }
            if let Some(command) = index.and_then(|i| commands.get(i)).cloned().flatten() {
                this.send(command, cx);
            }
            this.popup = None;
            cx.notify();
        }));
        self.popup = Some(popup);
        cx.notify();
    }
    pub(super) fn open_track_menu(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.row_menu(index, false, w, cx);
    }
    pub(super) fn render_studio(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(studio) = self.studio.clone() else {
            return div()
                .child(settings::text(
                    "studio-waiting",
                    "Audio Studio is waiting for settings.",
                ))
                .into_any_element();
        };
        let failed = self.failed.is_some();
        // Read alongside playback updates. Keyed state releases the session when this panel unmounts.
        let output = if failed {
            None
        } else if w.is_visible() && self.now.has_track && self.now.playing && !self.now.loading {
            let device = self.settings.as_ref().map_or(0, |s| s.device_index);
            w.use_keyed_state(("studio-output", device), cx, |_, _| {
                output_meter::OutputMeter::default()
            })
            .update(cx, |meter, _| meter.sample())
            .map(|peaks| peaks.map(output_meter::segments))
        } else {
            Some([0; 2])
        };
        // Rename, Delete and ConfirmDelete act on the runtime's selected preset. They send only
        // while every Studio command this view sent has been handled (any of them may change the
        // selection or the pending delete) and the current mirror still shows the preset, and the
        // pending delete, this frame displayed.
        let target = studio.settings.selected_preset.clone();
        let curve = (studio.settings.preamp, studio.settings.bands);
        let current = move |s: &View, pending: bool| {
            s.studio_synced()
                && s.studio.as_ref().is_some_and(|v| {
                    v.user_selected
                        && v.settings.selected_preset == target
                        && (!pending || v.confirm_delete)
                })
        };
        let t = &self.tokens;
        let last_reveal = w.use_keyed_state("studio-fader-reveal", cx, |_, _| None);
        let scroll = self.studio_band_scroll.clone();
        let faders = std::iter::once(&self.preamp).chain(&self.bands);
        let handles: Vec<_> = faders
            .clone()
            .map(|slider| slider.read(cx).focus.clone())
            .collect();
        let mut bands = div()
            .on_children_prepainted(move |_, w, cx| {
                let focus = handles.iter().position(|handle| handle.is_focused(w));
                let reveal = focus.map(|i| (i, scroll.bounds().size.width));
                if *last_reveal.read(cx) != reveal {
                    last_reveal.update(cx, |last, _| *last = reveal);
                    if let Some((i, _)) = reveal {
                        scroll.scroll_to_item(i);
                        // Prepaint already applied scrolling for this frame.
                        w.defer(cx, |w, _| w.refresh());
                    }
                }
            })
            .id("studio-bands")
            .role(Role::Group)
            .aria_label("Equalizer bands")
            .aria_description("Gain in decibels, in half-decibel steps")
            .track_scroll(&self.studio_band_scroll)
            .overflow_x_scroll()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_8()
            .pt(px(28.))
            .pb_6()
            .rounded(px(16.))
            .border_1()
            .border_color(t.divider)
            .bg(t.surface);
        let gains = std::iter::once(&studio.settings.preamp).chain(&studio.settings.bands);
        for ((label, slider), gain) in [
            "Preamp", "31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
        ]
        .into_iter()
        .zip(faders)
        .zip(gains)
        {
            slider.update(cx, |s, cx| {
                s.sync(*gain as f32, t, cx);
                s.set_disabled(failed, cx);
            });
            bands = bands.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .when(label == "Preamp", |d| {
                        d.pr_6().border_r_1().border_color(t.divider)
                    })
                    .child(slider.clone())
                    .child(
                        div()
                            .text_size(px(t.caption))
                            .text_color(t.secondary)
                            .child(label),
                    ),
            );
        }
        let mut presets = div().flex().flex_wrap().gap_2();
        for (i, name) in studio.names.iter().enumerate() {
            let name = name.clone();
            let selected = i == studio.selected;
            presets = presets.child(
                studio_pill(("preset", i), &name, t)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .bg(if selected { t.text } else { t.elevated })
                    .text_color(if selected { t.background } else { t.text })
                    .disabled(failed)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.send(
                            UiCommand::AudioStudio(StudioCommand::Select(name.clone())),
                            cx,
                        )
                    })),
            );
        }
        let editing = self.preset_editor_open || studio.user_selected;
        presets = presets.child(
            studio_pill(
                "preset-editor",
                if self.preset_editor_open && !studio.user_selected {
                    "Cancel"
                } else {
                    "Save as…"
                },
                t,
            )
            .border_color(t.divider)
            .disabled(failed)
            .on_click(cx.listener(move |s, _, w, cx| {
                s.preset_editor_open = !editing || studio.user_selected;
                if s.preset_editor_open {
                    s.preset_name.focus_handle(cx).focus(w, cx);
                }
                cx.notify();
            })),
        );
        let enable = self.studio_switch(
            "eq-enable",
            "Equalizer",
            studio.settings.enabled,
            StudioCommand::Enable,
            cx,
        );
        let clipping = self.studio_switch(
            "eq-clipping",
            "Prevent clipping",
            studio.settings.prevent_clipping,
            StudioCommand::PreventClipping,
            cx,
        );
        let reset = cx.weak_entity();
        div()
            .id("studio-panel")
            .track_focus(&self.studio_focus)
            .role(Role::Group)
            .aria_label("Audio Studio")
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_6()
            .px_4()
            .pt_2()
            .pb_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_color(t.secondary)
                                    .text_size(px(t.body * 13. / 14.))
                                    .child("Settings"),
                            )
                            .child(
                                settings::text("studio-heading", "Audio Studio")
                                    .role(Role::Heading)
                                    .font_family("Segoe UI Variable Display")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.title)),
                            ),
                    )
                    .child(enable),
            )
            .child(presets)
            .when(editing, |d| {
                d.child(
                    Input::new(&self.preset_name)
                        .min_h(px(40.))
                        .aria_label("Equalizer preset name"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::element("preset-save", "Save as")
                                .min_h(px(40.))
                                .disabled(failed)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    // The runtime saves its current curve: only the one shown here.
                                    if !s.studio_synced()
                                        || s.studio.as_ref().is_none_or(|v| {
                                            (v.settings.preamp, v.settings.bands) != curve
                                        })
                                    {
                                        return;
                                    }
                                    s.send(
                                        UiCommand::AudioStudio(StudioCommand::SaveAs(
                                            s.preset_name.read(cx).value().to_string(),
                                        )),
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            Button::element(
                                "preset-rename",
                                if studio.user_selected {
                                    "Rename preset"
                                } else {
                                    "Rename preset — built-in preset"
                                },
                            )
                            .min_h(px(40.))
                            .disabled(failed || !studio.user_selected)
                            .on_click(cx.listener({
                                let current = current.clone();
                                move |s, _, _, cx| {
                                    if !current(s, false) {
                                        return;
                                    }
                                    s.send(
                                        UiCommand::AudioStudio(StudioCommand::Rename(
                                            s.preset_name.read(cx).value().to_string(),
                                        )),
                                        cx,
                                    )
                                }
                            })),
                        )
                        .child(
                            Button::element(
                                "preset-delete",
                                if studio.user_selected {
                                    "Delete preset"
                                } else {
                                    "Delete preset — built-in preset"
                                },
                            )
                            .min_h(px(40.))
                            .disabled(failed || !studio.user_selected)
                            .track_focus(&self.preset_delete_focus)
                            .on_click(cx.listener({
                                let current = current.clone();
                                move |s, _, _, cx| {
                                    if current(s, false) {
                                        s.send(UiCommand::AudioStudio(StudioCommand::Delete), cx)
                                    }
                                }
                            })),
                        ),
                )
            })
            // The runtime owns the pending delete; its ConfirmDelete is unqualified (see `current`).
            .when(studio.confirm_delete, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::element("preset-delete-confirm", "Confirm delete preset")
                                .min_h(px(40.))
                                .disabled(failed)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if current(s, true) {
                                        s.send(
                                            UiCommand::AudioStudio(StudioCommand::ConfirmDelete),
                                            cx,
                                        )
                                    }
                                })),
                        )
                        .child(
                            Button::element("preset-delete-cancel", "Cancel")
                                .min_h(px(40.))
                                .disabled(failed)
                                .on_click(cx.listener(|s, _, w, cx| {
                                    s.send(UiCommand::AudioStudio(StudioCommand::CancelDelete), cx);
                                    s.preset_delete_focus.focus(w, cx);
                                })),
                        ),
                )
            })
            .child(bands)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(clipping)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_4()
                            .child(studio_output(t, output))
                            .child(
                                studio_pill("eq-reset", "Reset", t)
                                    .accessibility_label("Reset to Flat")
                                    .border_color(t.divider)
                                    .disabled(failed)
                                    .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                                        let _ = reset.update(cx, |s, cx| {
                                            s.send(UiCommand::AudioStudio(StudioCommand::Reset), cx)
                                        });
                                    })
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.send(UiCommand::AudioStudio(StudioCommand::Reset), cx)
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("studio-status")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(studio.status.clone())
                    .child(studio.status.clone().test_text(studio.status)),
            )
            .into_any_element()
    }
    pub(super) fn render_now(
        &mut self,
        transport: Div,
        mini: impl IntoElement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (lyrics_controls, lyrics) = self.render_lyrics(w, cx);
        let wide = self.studio_open || f32::from(w.viewport_size().width) >= 880.;
        let size = (if self.studio_open || (!wide && lyrics.is_some()) {
            120.
        } else {
            f32::from(w.viewport_size().height) - 340.
        })
        .clamp(100., 420.)
        .min(f32::from(w.viewport_size().width) * 0.4);
        let mut wanted = Vec::new();
        if let Some(u) = self.now.thumbnail.clone() {
            wanted.push((u.clone(), crate::artwork::pixels(48., w.scale_factor())));
            wanted.push((u, crate::artwork::pixels(size, w.scale_factor())));
        }
        self.artwork.retain(&wanted, w, cx);
        let image = self.now.thumbnail.as_deref().and_then(|u| {
            self.artwork
                .image(u, crate::artwork::pixels(size, w.scale_factor()))
        });
        let failed = self.failed.is_some();
        let mut copy = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .when(!wide, |d| d.w_full().items_center())
            .child(
                div()
                    .id("now-title")
                    .test_support()
                    .role(Role::Label)
                    .aria_value(if self.now.has_track {
                        self.now.title.clone()
                    } else {
                        "Nothing playing".into()
                    })
                    .aria_label(if self.now.has_track {
                        self.now.title.clone()
                    } else {
                        "Nothing playing".into()
                    })
                    .text_size(px(self.tokens.title))
                    .child(
                        if self.now.has_track {
                            self.now.title.clone()
                        } else {
                            "Nothing playing".into()
                        }
                        .test_text(if self.now.has_track {
                            self.now.title.clone()
                        } else {
                            "Nothing playing".into()
                        }),
                    ),
            )
            .child(
                div()
                    .id("now-artist")
                    .test_support()
                    .role(Role::Label)
                    .aria_value(self.now.subtitle.clone())
                    .aria_label(self.now.subtitle.clone())
                    .text_size(px(self.tokens.section))
                    .text_color(self.tokens.secondary)
                    .child(
                        self.now
                            .subtitle
                            .clone()
                            .test_text(self.now.subtitle.clone()),
                    ),
            )
            .child(
                div()
                    .id("now-album")
                    .test_support()
                    .role(Role::Label)
                    .aria_value(self.now.album.clone())
                    .aria_label(self.now.album.clone())
                    .child(self.now.album.clone().test_text(self.now.album.clone())),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(self.now.elapsed.clone())
                    .child(div().flex_1().child(self.seek.clone()))
                    .child(self.now.total.clone()),
            )
            .child(transport)
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .child(
                        crate::components::LikeButton::element(
                            "now-like",
                            self.current_like().0,
                            self.current_like().1,
                            self.current_like_label(),
                            &self.tokens,
                        )
                        .disabled(failed || !self.now.has_track)
                        .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::LikeCurrent, cx))),
                    )
                    .child(
                        Button::element("now-queue", "Queue")
                            .disabled(failed)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.close_now(w, cx);
                                if !s.queue_open {
                                    s.send(UiCommand::ToggleQueue, cx);
                                }
                            })),
                    )
                    .child(mini)
                    .child(div().flex_1().child(self.volume.clone())),
            );
        copy = copy.children(lyrics);
        if self.studio_open {
            copy = copy.child(self.render_studio(w, cx));
        }
        div()
            .id("now-playing")
            .track_focus(&self.now_focus)
            .tab_group()
            .role(Role::Group)
            .aria_label("Now Playing")
            .size_full()
            .flex()
            .flex_col()
            .bg(self.tokens.background)
            .text_color(self.tokens.text)
            .text_size(px(self.tokens.body))
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::Escape, w, cx| {
                    if s.preset_name
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                    {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if s.preset_name
                    .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                {
                    return;
                }
                if s.popup.is_some() {
                    return;
                }
                if s.settings_shortcut(e, w, cx) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => s.close_now(w, cx),
                    "tab" => {
                        if e.keystroke.modifiers.shift {
                            w.focus_prev(cx);
                        } else {
                            w.focus_next(cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .justify_between()
                    .p_3()
                    .child(
                        Button::element("collapse", "Close Now Playing")
                            .on_click(cx.listener(|s, _, w, cx| s.close_now(w, cx))),
                    )
                    .child(lyrics_controls)
                    .child(
                        Button::element("studio", "Audio Studio")
                            .selected(self.studio_open)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.studio_open = !s.studio_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.mutations > 0 || !self.status.is_empty(), |d| {
                d.child(self.action_status())
            })
            .child(
                div()
                    .id("now-scroll")
                    .overflow_y_scroll()
                    .flex_1()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .when(!wide, |d| d.flex_col())
                            .items_center()
                            .gap_6()
                            // Static Prism: artwork-local color bands, no frame scheduling in any window state.
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .p_3()
                                    .rounded(px(self.tokens.radius[2]))
                                    .bg(self.tokens.accent.opacity(0.08))
                                    .child(artwork(image, size, &self.tokens, false))
                                    .child(div().flex().gap_1().children(
                                        [0.15, 0.3, 0.5, 0.75].map(|a| {
                                            div()
                                                .flex_1()
                                                .h(px(3.))
                                                .bg(self.tokens.accent.opacity(a))
                                        }),
                                    )),
                            )
                            .child(copy),
                    ),
            )
            .when_some(self.failed.clone(), |d, text| {
                d.child(
                    div()
                        .id("now-failure")
                        .role(Role::Alert)
                        .aria_label(text.clone())
                        .p_3()
                        .child(text),
                )
            })
            .children(self.popup.clone())
            .into_any_element()
    }
}
