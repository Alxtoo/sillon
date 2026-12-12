use super::*;
use crate::components::live::live;
use gpui_kit::component::button::{Button as KitButton, ButtonCustomVariant};
use ytm_app_runtime::vm::model::{PageKind, dj_model, dj_prompt_model};

#[derive(Default)]
pub(super) struct State {
    pub view: Option<dj_model::View>,
    pub prompt: dj_prompt_model::View,
    pub inputs: std::collections::HashMap<&'static str, Entity<InputState>>,
    /// The sequence of each input's latest admitted edit.
    sent: std::collections::HashMap<&'static str, u64>,
    subscriptions: Vec<Subscription>,
    pub(super) sliders: Vec<Entity<Slider>>,
    pub scroll: ScrollHandle,
    pub choice: Option<Entity<crate::components::popup::Popup>>,
    advanced: bool,
}

/// Process-wide, so sequences keep rising across remounts and views of the one runtime.
static EDIT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The runtime's character bound for an action's text.
fn bound(action: &str) -> usize {
    match action {
        "url" => dj_prompt_model::URL_MAX,
        "model" => dj_prompt_model::MODEL_MAX,
        _ => dj_prompt_model::TEXT_MAX,
    }
}

/// The last edit sequence the runtime applied for an action's input.
fn applied(p: &dj_prompt_model::View, action: &str) -> u64 {
    match action {
        "url" => p.url_seq,
        "model" => p.model_seq,
        _ => p.edit_seq,
    }
}

impl State {
    pub fn reset_controls(&mut self) {
        self.inputs.clear();
        self.sent.clear();
        self.subscriptions.clear();
        self.sliders.clear();
        self.scroll.set_offset(point(px(0.), px(0.)));
    }
}

/// A fresh sequence for an edit; the runtime reports it once applied.
pub(super) fn next_seq() -> u64 {
    EDIT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

pub(super) fn prompt_command(action: &str, text: &str, revision: u64) -> UiCommand {
    UiCommand::DjPrompt(dj_prompt_model::Command {
        action: action.into(),
        text: text.into(),
        revision,
    })
}

pub(super) fn discovery_percent(level: u8) -> u8 {
    level.min(4) * 25
}

pub(super) fn discovery_gauge(
    percent: u8,
    radius: f32,
    stroke: f32,
    t: &Tokens,
) -> impl IntoElement {
    use gpui_kit::base::plot::shape::{Arc, ArcData};
    let (track, accent) = (t.divider, t.accent);
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            let cap_radius = px(stroke / 2.);
            let arc = Arc::new()
                .inner_radius(radius - stroke / 2.)
                .outer_radius(radius + stroke / 2.);
            let start = 225_f32.to_radians();
            for (value, color) in [(100, track), (percent, accent)] {
                if value == 0 {
                    continue;
                }
                let end = start + 270_f32.to_radians() * f32::from(value) / 100.;
                arc.paint(
                    &ArcData::new(&(), 0, f32::from(value), start, end),
                    color,
                    &bounds,
                    w,
                );
                for angle in [start, end] {
                    let center = bounds.center()
                        + point(px(radius * angle.sin()), px(-radius * angle.cos()));
                    let cap = Bounds::new(
                        center - point(cap_radius, cap_radius),
                        size(px(stroke), px(stroke)),
                    );
                    w.paint_quad(fill(cap, color).corner_radii(cap_radius));
                }
            }
        },
    )
    .absolute()
    .size_full()
}

fn discovery_summary(level: u8, t: &Tokens) -> Div {
    let percent = discovery_percent(level);
    let explanation = [
        "Favour songs you know.",
        "Mostly familiar songs, with some discoveries.",
        "Balance familiar songs and new discoveries.",
        "Mostly discoveries, with some familiar songs.",
        "Favour new discoveries.",
    ][usize::from(level.min(4))];
    div()
        .flex()
        .items_center()
        .gap_6()
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(140.))
                .flex_shrink_0()
                .child(discovery_gauge(percent, 58., 8., t))
                .child(
                    settings::text("dj-discovery-value", format!("{percent}%"))
                        .aria_label(format!("New discoveries {percent}%"))
                        .font_family("Segoe UI Variable Display")
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(t.title * 32. / 28.))
                        .test_support(),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap_1()
                .child(
                    settings::text("dj-discoveries-heading", "New discoveries")
                        .text_size(px(t.section))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(settings::text("dj-discovery-help", explanation).text_color(t.secondary)),
        )
}

impl View {
    pub(super) fn apply_dj(&mut self, view: dj_model::View, cx: &App) {
        if self
            .dj
            .view
            .as_ref()
            .is_some_and(|old| old.revision != view.revision)
        {
            let choice = self.dj.choice.take();
            self.retire_choice(choice, cx);
        }
        self.dj.view = Some(view);
    }

    // The existing edit protocol invalidates even a request queued ahead of this manual change.
    pub(super) fn fence_manual_dj(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self
            .dj
            .inputs
            .get("edit")
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_else(|| self.dj.prompt.text.clone());
        let seq = next_seq();
        match self.commands.send(prompt_command("edit", &text, seq)) {
            Ok(_) => {
                self.dj.sent.insert("edit", seq);
                true
            }
            Err(error) => {
                self.status = error.into();
                cx.notify();
                false
            }
        }
    }

    fn dj_input(
        &mut self,
        action: &'static str,
        value: &str,
        label: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = if let Some(input) = self.dj.inputs.get(action) {
            input.clone()
        } else {
            // The Kit refuses an edit over the runtime's bound: the field keeps its text and
            // history, and emits no Change.
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(if action == "edit" {
                        "More familiar songs"
                    } else {
                        ""
                    })
                    .validate(move |text, _| text.chars().count() <= bound(action))
            });
            self.dj.subscriptions.push(cx.subscribe_in(
                &input,
                w,
                move |s, input, event, _, cx| {
                    if matches!(event, InputEvent::Change) && s.dj.inputs.get(action) == Some(input)
                    {
                        let text = input.read(cx).value().to_string();
                        let seq = next_seq();
                        if s.try_send(prompt_command(action, &text, seq), cx) {
                            s.dj.sent.insert(action, seq);
                        } else {
                            // Never applied, so the next render restores the runtime's text.
                            cx.notify();
                        }
                    }
                },
            ));
            self.dj.inputs.insert(action, input.clone());
            input
        };
        // Once the runtime has applied our latest admitted edit its text is authoritative: a
        // reset, a reload or a clear. Before that, and while an IME composes, the field is the
        // user's. A hand-edited config can hold more than the bound, which the field refuses.
        let value: String = value.chars().take(bound(action)).collect();
        if self
            .dj
            .sent
            .get(action)
            .is_none_or(|&n| n == applied(&self.dj.prompt, action))
            && *input.read(cx).value() != value
            && !input.update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
        {
            input.update(cx, |s, cx| s.set_value(value, w, cx));
        }
        Input::new(&input)
            .when(action == "edit", |i| {
                i.min_h(px(44.)).rounded(px(12.)).bg(self.tokens.elevated)
            })
            .aria_label(label.to_owned())
            .disabled(self.failed.is_some())
            .into_any_element()
    }

    pub(super) fn dj_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.dj.prompt.clone();
        let url = self.dj_input("url", &p.base_url, "DJ prompts base URL", w, cx);
        let model = self.dj_input("model", &p.model, "DJ prompts model", w, cx);
        div().flex().flex_col().gap_2()
            .child(settings::text("dj-settings-heading", "AI for Smart DJ and Smart Playlists").text_size(px(self.tokens.section)))
            .child(self.setting_toggle("dj-enabled", "Enable AI for DJ and Smart Playlists", p.enabled,
                prompt_command("enabled", if p.enabled { "false" } else { "true" }, p.revision), cx))
            .child(self.setting_reveal("dj-url", url))
            .child(self.setting_reveal("dj-model", model))
            .child(self.setting_toggle("dj-names", "Send my playlist tag names", p.send_names,
                prompt_command("names", if p.send_names { "false" } else { "true" }, p.revision), cx))
            .child(settings::text("dj-privacy", "DJ can share tag and smart playlist names. Smart Playlist Generate and Refine use this same provider, model and key. Choose any optional sharing in the playlist editor. Use OpenRouter or an OpenAI-compatible local server."))
            .child(settings::text("dj-key-status", p.key_status))
            .child(live(settings::text("dj-settings-status", p.status), false)).into_any_element()
    }

    fn dj_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        action: &str,
        value: usize,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> KitButton {
        self.bind_dj_action(
            Button::element(id, label).rounded(px(20.)),
            action,
            value,
            enabled,
            cx,
        )
    }

    fn bind_dj_action(
        &self,
        button: KitButton,
        action: &str,
        value: usize,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> KitButton {
        let command = UiCommand::Dj(
            action.into(),
            value,
            self.dj.view.as_ref().map_or(0, |v| v.revision),
        );
        button
            .min_h(px(40.))
            .disabled(self.failed.is_some() || !enabled)
            .on_click(cx.listener(move |s, _, _, cx| s.send(command.clone(), cx)))
    }

    fn prompt_button(
        &self,
        id: &'static str,
        label: &str,
        action: &str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let command = prompt_command(action, "", self.dj.prompt.revision);
        Button::element(id, label.to_owned())
            .min_h(px(44.))
            .rounded(px(12.))
            .disabled(self.failed.is_some() || !enabled)
            .on_click(cx.listener(move |s, _, _, cx| s.send(command.clone(), cx)))
    }

    fn prompt_box(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.dj.prompt.clone();
        let input = self.dj_input("edit", &p.text, "DJ prompt", w, cx);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                settings::text("prompt-heading", "Or describe the mix you want")
                    .text_color(self.tokens.secondary),
            )
            .child(
                self.form_reveal(
                    "prompt-edit",
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(input))
                        .child(self.prompt_button(
                            "prompt-submit",
                            if p.busy {
                                "Interpreting…"
                            } else {
                                "Interpret"
                            },
                            "submit",
                            p.ready && !p.busy,
                            cx,
                        )),
                    self.dj.scroll.clone(),
                ),
            )
            .when(!p.readiness_note.is_empty(), |d| {
                d.child(live(
                    settings::text("prompt-readiness", p.readiness_note),
                    false,
                ))
            })
            .child(
                settings::text("prompt-destination", p.note)
                    .text_size(px(self.tokens.caption))
                    .text_color(self.tokens.secondary),
            )
            .when(self.dj.advanced, |d| {
                d.child(settings::text(
                "prompt-limit",
                "Mood and tempo aren't available — only listening-history and library settings.",
            ))
            });
        if !p.error.is_empty() {
            panel = panel
                .child(live(
                    settings::text("prompt-error", p.error).role(Role::Alert),
                    true,
                ))
                .child(self.form_reveal(
                    "prompt-retry",
                    self.prompt_button(
                        "prompt-retry-button",
                        "Retry",
                        "retry",
                        p.ready && !p.busy,
                        cx,
                    ),
                    self.dj.scroll.clone(),
                ));
        }
        if !p.summary.is_empty() {
            panel = panel
                .child(live(settings::text("prompt-summary", p.summary), false))
                .child(
                    self.form_reveal(
                        "prompt-review",
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                self.prompt_button("prompt-apply", "Apply", "apply", true, cx)
                                    .primary(),
                            )
                            .child(self.prompt_button(
                                "prompt-cancel",
                                "Cancel",
                                "cancel",
                                true,
                                cx,
                            )),
                        self.dj.scroll.clone(),
                    ),
                );
        } else if p.busy {
            panel = panel.child(self.form_reveal(
                "prompt-pending",
                self.prompt_button("prompt-cancel", "Cancel", "cancel", true, cx),
                self.dj.scroll.clone(),
            ));
        }
        panel.into_any_element()
    }

    fn dj_slider(
        &mut self,
        index: usize,
        label: &'static str,
        action: &'static str,
        value: f32,
        max: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.dj.sliders.len() <= index {
            let slider =
                cx.new(|cx| Slider::new(label, 1., self.tokens.clone(), cx).range(0., max));
            self.dj
                .subscriptions
                .push(cx.subscribe(&slider, move |s, _, Commit(value), cx| {
                    if let Some(view) = &s.dj.view {
                        s.send(
                            UiCommand::Dj(action.into(), value.round() as usize, view.revision),
                            cx,
                        );
                    }
                }));
            self.dj.sliders.push(slider);
        }
        let slider = self.dj.sliders[index].clone();
        slider.update(cx, |s, cx| {
            s.sync(value, &self.tokens, cx);
            s.set_disabled(self.failed.is_some(), cx);
        });
        let control = if index == 0 {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    settings::text("dj-familiar", "Songs I know").text_color(self.tokens.secondary),
                )
                .child(div().flex_1().min_w_0().child(slider))
                .child(
                    settings::text("dj-discoveries", "New discoveries")
                        .text_color(self.tokens.secondary),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(settings::text(("dj-knob-label", index), label))
                .child(slider)
        };
        self.form_reveal(("dj-knob", index), control, self.dj.scroll.clone())
            .into_any_element()
    }

    pub(super) fn render_dj(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.dj.view.clone() else {
            return div().into_any_element();
        };
        let t = self.tokens.clone();
        let can_accept =
            v.ready && !v.busy && !v.preview.is_empty() && (v.minutes == 0 || !v.error);
        let filled = ButtonCustomVariant::new(cx)
            .color(t.text)
            .foreground(t.background)
            .hover(t.text.opacity(0.9))
            .active(t.text.opacity(0.8));
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .px(px(t.spacing[5]))
            .pt_2()
            .pb_8()
            .w_full()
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
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                settings::text("dj-title", "Smart DJ")
                                    .font_family("Segoe UI Variable Display")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.title)),
                            )
                            .child(live(
                                settings::text("dj-status", v.status.clone())
                                    .text_color(t.secondary)
                                    .role(if v.error { Role::Alert } else { Role::Status }),
                                v.error,
                            )),
                    )
                    .child(
                        self.form_reveal(
                            "dj-start-actions",
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    self.dj_button(
                                        "dj-toggle",
                                        if v.on {
                                            "Stop"
                                        } else if v.minutes == 0 {
                                            "Start"
                                        } else {
                                            "Start mix"
                                        },
                                        "toggle",
                                        0,
                                        v.on || v.can_start,
                                        cx,
                                    )
                                    .px(px(20.)),
                                )
                                .when(v.play_now, |d| {
                                    d.child(
                                        self.dj_button(
                                            "dj-play-now",
                                            "Play DJ now",
                                            "play-now",
                                            0,
                                            !v.busy,
                                            cx,
                                        )
                                        .px(px(20.))
                                        .primary(),
                                    )
                                }),
                            self.dj.scroll.clone(),
                        ),
                    ),
            );
        if v.needs_index {
            panel = panel.child(self.form_reveal(
                "dj-settings",
                self.dj_button("dj-open-settings", "Open Settings", "settings", 0, true, cx),
                self.dj.scroll.clone(),
            ));
        }
        if v.error {
            panel = panel.child(self.form_reveal(
                "dj-retry",
                self.dj_button("dj-retry-button", "Retry", "retry", 0, true, cx),
                self.dj.scroll.clone(),
            ));
        }
        let source = self
            .choice_button(
                "dj-source",
                "DJ pool source",
                v.sources.clone(),
                v.source,
                (0..v.sources.len())
                    .map(|i| UiCommand::Dj("source".into(), i, v.revision))
                    .collect(),
                true,
                cx,
            )
            .min_h(px(44.))
            .rounded(px(12.))
            .bg(t.elevated);
        let duration = self
            .choice_button(
                "dj-length",
                "Mix length",
                dj_model::DURATIONS
                    .iter()
                    .map(|&m| {
                        if m == 0 {
                            "Continuous".into()
                        } else {
                            format!("{m} min")
                        }
                    })
                    .collect(),
                dj_model::DURATIONS
                    .iter()
                    .position(|&m| m == v.minutes)
                    .unwrap_or_default(),
                dj_model::DURATIONS
                    .iter()
                    .map(|&m| UiCommand::Dj("duration".into(), m, v.revision))
                    .collect(),
                true,
                cx,
            )
            .min_h(px(44.))
            .rounded(px(12.))
            .bg(t.elevated)
            .disabled(self.failed.is_some() || v.busy);
        let mut mix = div()
            .flex()
            .flex_col()
            .id("dj-mix")
            .role(Role::Region)
            .aria_label("Mix")
            .gap_6()
            .flex_basis(px(320.))
            .flex_grow_1()
            .min_w_0()
            .child(discovery_summary(v.knobs.discovery, &t))
            .child(
                self.form_reveal(
                    "dj-length-control",
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            settings::text("dj-length-label", "Mix length").text_color(t.secondary),
                        )
                        .child(duration),
                    self.dj.scroll.clone(),
                ),
            )
            .child(
                self.form_reveal(
                    "dj-source-control",
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            settings::text("dj-source-label", "Play songs from")
                                .text_color(t.secondary),
                        )
                        .child(source),
                    self.dj.scroll.clone(),
                ),
            );
        if self.dj.prompt.visible {
            mix = mix.child(self.prompt_box(w, cx));
        }
        mix = mix.child(self.form_reveal(
            "dj-advanced",
            div().flex().child({
                let view = cx.entity();
                crate::components::disclosure(
                    Button::element("dj-advanced-toggle", "Advanced")
                        .min_h(px(40.))
                        .icon(if self.dj.advanced {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .ghost()
                        .selected(self.dj.advanced)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.dj.advanced = !s.dj.advanced;
                            cx.notify();
                        })),
                    self.dj.advanced,
                    move |open, _, cx| {
                        view.update(cx, |s, cx| {
                            s.dj.advanced = open;
                            cx.notify();
                        })
                    },
                )
            }),
            self.dj.scroll.clone(),
        ));
        if self.dj.advanced {
            mix = mix
                .child(self.dj_slider(
                    0,
                    "Familiar to Discovery",
                    "discovery",
                    f32::from(v.knobs.discovery),
                    4.,
                    cx,
                ))
                .child(
                    settings::text("dj-note", v.note.clone())
                        .text_size(px(t.caption))
                        .text_color(t.secondary),
                );
            for (index, label, action, value, max, help) in [
                (
                    1,
                    "DJ artist spacing",
                    "spacing",
                    [2, 4, 8]
                        .iter()
                        .position(|n| *n == v.knobs.spacing)
                        .unwrap_or(1),
                    2.,
                    "Low · Medium · High. How far apart songs by the same artist play.",
                ),
                (
                    2,
                    "DJ skipped songs",
                    "skipped",
                    match v.knobs.skipped {
                        ytm_core::dj::Skipped::Include => 0,
                        ytm_core::dj::Skipped::Fewer => 1,
                        ytm_core::dj::Skipped::Exclude => 2,
                    },
                    2.,
                    "Include · Fewer · Exclude. Songs you often skip.",
                ),
                (
                    3,
                    "DJ liked songs",
                    "liked",
                    usize::from(v.knobs.prefer_liked),
                    1.,
                    "Neutral · Prefer. Favour songs you liked.",
                ),
                (
                    4,
                    "DJ second-half discovery",
                    "ramp",
                    v.knobs
                        .second_half_discovery
                        .map_or(0, |v| usize::from(v) + 1),
                    5.,
                    "Same throughout · 0 / 4 · 1 / 4 · 2 / 4 · 3 / 4 · 4 / 4.",
                ),
            ] {
                mix = mix
                    .child(self.dj_slider(index, label, action, value as f32, max, cx))
                    .child(settings::text(("dj-knob-help", index), help));
            }
            if v.tags.is_empty() {
                mix = mix.child(settings::text(
                    "dj-no-tags",
                    "Tag playlists in Library → Playlists to use them here",
                ));
            }
            for (preferred, action, label) in [
                (false, "pool-tag", "Pool tags (1–3)"),
                (true, "prefer-tag", "Prefer tags (up to 3)"),
            ] {
                if !v.tags.is_empty() && (preferred || v.knobs.tag_pool) {
                    let selected = if preferred {
                        &v.knobs.preferred_tags
                    } else {
                        &v.knobs.pool_tags
                    };
                    let mut chips = div().flex().flex_wrap().gap_1();
                    for (i, (key, name)) in v.tags.iter().enumerate() {
                        let on = selected.contains(key);
                        let enabled = v.ready
                            && if on {
                                preferred || selected.len() > 1
                            } else {
                                selected.len() < 3
                            };
                        chips = chips.child(
                            self.dj_button(
                                SharedString::from(format!("dj-{action}-{key}")),
                                format!(
                                    "{} tag: {name}",
                                    if preferred { "Prefer" } else { "Pool" }
                                ),
                                action,
                                i,
                                enabled,
                                cx,
                            )
                            .selected(on)
                            .toggled(on),
                        );
                    }
                    mix = mix
                        .child(settings::text(action, label))
                        .child(self.form_reveal(action, chips, self.dj.scroll.clone()));
                }
            }
        }
        let mut preview = div()
            .id("dj-preview")
            .role(Role::Region)
            .aria_label("Coming up")
            .flex()
            .flex_col()
            .flex_basis(px(380.))
            .flex_grow(1.3)
            .min_w_0()
            .gap_1()
            .bg(t.surface)
            .p_4()
            .border_1()
            .border_color(self.tokens.divider)
            .rounded(px(16.))
            .child(
                self.form_reveal(
                    "dj-preview-actions",
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .px_2()
                        .pb_2()
                        .gap_2()
                        .child(
                            settings::text("dj-preview-title", "Coming up")
                                .flex_grow_1()
                                .font_family("Segoe UI Variable Display")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(self.tokens.section)),
                        )
                        .child(
                            self.dj_button("dj-refresh", "Refresh", "refresh", 0, v.ready, cx)
                                .px(px(16.)),
                        )
                        .child(
                            self.dj_button("dj-accept", "Accept all", "accept", 0, can_accept, cx)
                                .custom(filled)
                                .px(px(16.))
                                .when(can_accept && self.failed.is_none(), |b| b.bg(t.text)),
                        ),
                    self.dj.scroll.clone(),
                ),
            );
        if !v.estimate.is_empty() {
            preview = preview.child(live(
                settings::text("dj-estimate", v.estimate.clone())
                    .role(Role::Status)
                    .text_color(t.secondary)
                    .px_2()
                    .pb_2(),
                false,
            ));
        }
        for (i, planned) in v.preview.iter().enumerate() {
            let locked = v.locked.get(i).copied().unwrap_or(false);
            let lock_label = format!(
                "{} {}",
                if locked { "Unlock" } else { "Lock" },
                planned.track.title
            );
            let subtitle = format!("{} · {}", planned.track.artist_line(), planned.reason,);
            let image = planned.track.thumbnail.as_deref().and_then(|url| {
                self.artwork
                    .image(url, crate::artwork::pixels(40., w.scale_factor()))
            });
            if let Some(url) = &planned.track.thumbnail {
                self.wanted_artwork
                    .push((url.clone(), crate::artwork::pixels(40., w.scale_factor())));
            }
            preview = preview.child(
                self.form_reveal(
                    ("dj-preview-row", i),
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_2()
                        .min_h(px(t.row + 8.))
                        .child(artwork(image, 40., &t, true))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    settings::text(("dj-track", i), planned.track.title.clone())
                                        .font_weight(FontWeight::MEDIUM)
                                        .truncate(),
                                )
                                .child(
                                    settings::text(("dj-track-detail", i), subtitle)
                                        .truncate()
                                        .text_size(px(self.tokens.caption))
                                        .text_color(self.tokens.secondary),
                                ),
                        )
                        .child(
                            settings::text(
                                ("dj-duration", i),
                                ytm_app_runtime::vm::rows::duration_text(planned.track.duration_s),
                            )
                            .text_size(px(self.tokens.caption))
                            .text_color(self.tokens.secondary),
                        )
                        .child(
                            self.bind_dj_action(
                                IconButton::element(("dj-lock", i), IconName::Lock, lock_label)
                                    .size(px(40.))
                                    .rounded(px(12.))
                                    .when(locked, |b| b.custom(filled))
                                    .when(locked && !v.busy && self.failed.is_none(), |b| {
                                        b.bg(t.text)
                                    }),
                                "lock",
                                i,
                                !v.busy,
                                cx,
                            )
                            .when(v.busy, |b| b.tooltip("Wait for planning to finish"))
                            .toggled(locked),
                        )
                        .child(
                            self.bind_dj_action(
                                IconButton::element(
                                    ("dj-reject", i),
                                    IconName::X,
                                    format!("Reject {}", planned.track.title),
                                )
                                .size(px(40.))
                                .rounded(px(12.)),
                                "reject",
                                i,
                                true,
                                cx,
                            ),
                        ),
                    self.dj.scroll.clone(),
                ),
            );
        }
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(40.))
                .child(mix)
                .child(preview),
        );
        div()
            .id("dj-page")
            .track_focus(&self.content_focus)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.dj.scroll)
            .child(panel)
            .into_any_element()
    }

    pub(super) fn local_command_valid(&self, command: &UiCommand) -> bool {
        match command {
            UiCommand::SmartAssist(_, generation)
            | UiCommand::SmartPrompt(_, generation)
            | UiCommand::SmartEdit(_, _, _, generation)
            | UiCommand::SmartTree(_, generation)
            | UiCommand::SmartSave(generation)
            | UiCommand::SmartCancel(generation) => self
                .page
                .as_ref()
                .is_some_and(|p| p.kind == PageKind::SmartEditor && p.generation == *generation),
            UiCommand::Dj(_, _, revision) => {
                self.page
                    .as_ref()
                    .is_some_and(|p| p.kind == PageKind::SmartDj)
                    && self
                        .dj
                        .view
                        .as_ref()
                        .is_some_and(|v| v.revision == *revision)
            }
            UiCommand::DjPrompt(c) => {
                let settings = matches!(c.action.as_str(), "enabled" | "url" | "model" | "names");
                self.page.as_ref().is_some_and(|p| {
                    p.kind
                        == if settings {
                            PageKind::Settings
                        } else {
                            PageKind::SmartDj
                        }
                }) && (settings || c.action == "edit" || c.revision == self.dj.prompt.revision)
            }
            _ => true,
        }
    }
}
