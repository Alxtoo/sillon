use super::*;
use crate::components::live::live;
use ytm_app_runtime::vm::{
    model::{PageKind, SettingsView},
    pages::HeaderAction,
    stats_view::View as StatsView,
};

const PERIODS: [&str; 4] = ["Last 7 days", "Last 30 days", "Last 12 months", "All time"];
const SEGMENTS: [&str; 4] = ["Week", "Month", "Year", "All time"];
const CHART_HINT: &str = "Hover over a bar, or focus the chart and use Left and Right.";

fn activity_bar(index: usize, label: &str, fraction: f32, fill: Hsla) -> Stateful<Div> {
    div()
        .id(("stats-bar", index))
        .role(Role::Label)
        .aria_label(label.to_owned())
        .aria_value(label.to_owned())
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .justify_center()
        .items_end()
        .px(px(1.))
        .child(
            div()
                .w_full()
                .max_w(px(44.))
                .h(px(148. * fraction.clamp(0., 1.)))
                .rounded_t(px(4.))
                .bg(fill),
        )
}

struct ChartInteraction {
    focus: FocusHandle,
    page: (u64, u64),
    stats: Arc<StatsView>,
    hovered: Option<usize>,
    keyboard: Option<usize>,
    revealed: bool,
}

#[derive(IntoElement)]
struct ActivityChart {
    page: (u64, u64),
    stats: Arc<StatsView>,
    tokens: Tokens,
}

impl RenderOnce for ActivityChart {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = self.tokens;
        let interaction =
            w.use_keyed_state("stats-chart-interaction", cx, |_, cx| ChartInteraction {
                focus: cx.focus_handle().tab_stop(true),
                page: self.page,
                stats: self.stats.clone(),
                hovered: None,
                keyboard: None,
                revealed: false,
            });
        let previous = interaction.read(cx);
        if previous.page != self.page || !Arc::ptr_eq(&previous.stats, &self.stats) {
            interaction.update(cx, |state, _| {
                if state.page != self.page
                    || state.stats.period != self.stats.period
                    || state.stats.bars != self.stats.bars
                {
                    state.hovered = None;
                    state.keyboard = None;
                }
                state.page = self.page;
                state.stats = self.stats;
            });
        }
        let state = interaction.read(cx);
        let values = &state.stats.bars;
        let last = values.len().saturating_sub(1);
        let focus = state.focus.clone();
        let focused = !values.is_empty() && focus.is_focused(w);
        let inspected = state
            .hovered
            .or_else(|| focused.then_some(state.keyboard.unwrap_or(last)));
        let focus_color = t.focus;
        let mut bars = div()
            .id("stats-chart")
            .test_support()
            .role(Role::Group)
            .aria_label(format!("Time listened chart. {}", state.stats.summary))
            .h(px(150.))
            .flex()
            .items_end()
            .border_1()
            .border_color(t.divider)
            .when(!values.is_empty(), |d| {
                let interaction = interaction.clone();
                d.track_focus(&focus)
                    .aria_description("Use Left and Right Arrow to browse the bars.")
                    .focus_visible(move |s| s.border_color(focus_color))
                    .on_key_down(move |event, _, cx| {
                        let key = event.keystroke.key.as_str();
                        if event.keystroke.modifiers.modified() || !matches!(key, "left" | "right")
                        {
                            return;
                        }
                        interaction.update(cx, |state, cx| {
                            let index = state.hovered.or(state.keyboard).unwrap_or(last);
                            state.keyboard = Some(if key == "left" {
                                index.saturating_sub(1)
                            } else {
                                (index + 1).min(last)
                            });
                            state.hovered = None;
                            cx.notify();
                            cx.stop_propagation();
                        });
                    })
            });
        for (i, (label, fraction)) in values.iter().enumerate() {
            let fill = if i == last { t.accent } else { t.unplayed };
            bars = bars.child(
                activity_bar(i, label, *fraction, fill)
                    .test_support()
                    .when(inspected == Some(i), |d| d.bg(t.selected))
                    .on_mouse_move({
                        let interaction = interaction.clone();
                        move |_, _, cx| {
                            if interaction.read(cx).hovered != Some(i) {
                                interaction.update(cx, |state, cx| {
                                    state.hovered = Some(i);
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .on_hover({
                        let interaction = interaction.clone();
                        move |hovered, _, cx| {
                            if !hovered && interaction.read(cx).hovered == Some(i) {
                                interaction.update(cx, |state, cx| {
                                    state.hovered = None;
                                    cx.notify();
                                });
                            }
                        }
                    }),
            );
        }
        let readout = inspected
            .and_then(|i| values.get(i))
            .map_or(CHART_HINT, |(label, _)| label.as_str());
        let readout = SharedString::from(readout.to_owned());
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(bars)
            .child(div().flex().justify_between().children(
                state.stats.labels.iter().enumerate().map(|(i, label)| {
                    settings::text(("stats-axis", i), label.clone())
                        .text_size(px(t.caption))
                        .text_color(t.secondary)
                }),
            ))
            .when(!values.is_empty(), |d| {
                d.child(live(
                    div()
                        .id("stats-bucket-readout")
                        .role(Role::Status)
                        .aria_label(readout.clone())
                        .text_size(px(t.caption))
                        .text_color(if inspected.is_some() {
                            t.text
                        } else {
                            t.secondary
                        })
                        .child(readout.clone().test_text(readout)),
                    false,
                ))
            })
            .on_children_prepainted(move |bounds, w, cx| {
                let revealed = focused && w.last_input_was_keyboard();
                if interaction.read(cx).revealed != revealed {
                    interaction.update(cx, |state, _| state.revealed = revealed);
                    if revealed && let (Some(plot), Some(readout)) = (bounds.first(), bounds.last())
                    {
                        w.request_autoscroll(Bounds::from_corners(
                            plot.origin,
                            readout.bottom_right(),
                        ));
                    }
                }
            })
    }
}

impl View {
    pub(super) fn history_settings(&self, s: &SettingsView, cx: &mut Context<Self>) -> AnyElement {
        let mut panel = div().flex().flex_col().gap_3()
            .child(self.setting_toggle("listening-history", "Keep a listening history on this device", s.listening_history, UiCommand::ListeningHistory(!s.listening_history), cx))
            .child(settings::text("history-help", "Stays on this PC. Also indexes your library for Stats and Smart playlists, and automatically saves complete playlist snapshots while history is on."))
            .child(live(settings::text("history-status", s.history_text.clone()), false))
            .child(self.setting_reveal("history-export-actions", div().flex().flex_wrap().gap_2()
                .child(self.setting_control("history-export", "Export history", UiCommand::HistoryExport, cx).disabled(self.failed.is_some() || !s.history_available))
                .child(self.setting_control("history-csv", "Export CSV", UiCommand::StatsExport, cx).disabled(self.failed.is_some() || !s.history_available || !s.signed_in))))
            .child(self.setting_reveal("history-delete-actions", div().flex().gap_2()
                .child(self.setting_control("history-delete", if s.history_confirm_delete { "Confirm delete" } else { "Delete history…" }, UiCommand::HistoryDelete, cx).disabled(self.failed.is_some() || !s.history_available))
                .when(s.history_confirm_delete, |d| d.child(self.setting_control("history-cancel", "Cancel", UiCommand::HistoryDeleteCancel, cx)))));
        if s.history_confirm_delete {
            panel = panel.child(live(settings::text("history-delete-disclosure", "Deletes listening history, the library index and playlist snapshots for this account. Keeps smart playlists, folders, tags and saved filters."), false));
        }
        panel.child(live(settings::text("library-index-status", s.library_index_text.clone()), false))
            .child(self.setting_reveal("history-index-action", self.setting_control("library-index-refresh", "Refresh library index", UiCommand::LibraryIndexRefresh, cx).disabled(self.failed.is_some() || !s.library_index_enabled)))
            .child(settings::text("history-deferrals", "Organise folders, tags, saved filters and Smart playlists in Library. Use Smart DJ to plan your queue."))
            .into_any_element()
    }

    pub(super) fn cancel_history_confirmation(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .page
            .as_ref()
            .is_some_and(|p| p.kind == PageKind::Settings)
            && self.settings_category == 6
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.history_confirm_delete)
        {
            self.send(UiCommand::HistoryDeleteCancel, cx);
            return true;
        }
        if let Some(page) = &self.page {
            let cancel = page.rows.iter().find_map(|r| match r {
                FlatRow::Header(h) => h.actions.iter().position(|a| {
                    matches!(
                        a,
                        HeaderAction::SnapshotCancelDelete | HeaderAction::SmartCancelDelete
                    )
                }),
                _ => None,
            });
            if let Some(index) = cancel {
                self.send(UiCommand::HeaderAction(index, page.generation), cx);
                return true;
            }
        }
        false
    }

    fn history_choice(
        &self,
        id: &'static str,
        title: &'static str,
        labels: &[String],
        selected: usize,
        commands: Vec<Option<UiCommand>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let labels = labels.to_vec();
        let label = format!(
            "{title}: {}",
            labels.get(selected).map_or("", String::as_str)
        );
        Button::element(id, label)
            .disabled(self.failed.is_some() || labels.is_empty())
            .on_click(cx.listener(move |s, _, w, cx| {
                let restore = w.focused(cx).unwrap_or_else(|| s.content_focus.clone());
                s.popup(
                    title,
                    &labels.iter().map(String::as_str).collect::<Vec<_>>(),
                    false,
                    commands.clone(),
                    restore,
                    w,
                    cx,
                );
            }))
    }

    pub(super) fn render_snapshot_compare(
        &self,
        labels: &[String],
        selected: usize,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .p_4()
            .child(
                self.history_choice(
                    "snapshot-compare",
                    "Compare with",
                    labels,
                    selected,
                    (0..labels.len())
                        .map(|i| Some(UiCommand::SnapshotCompare(i, generation)))
                        .collect(),
                    cx,
                ),
            )
            .into_any_element()
    }

    pub(super) fn render_stats(&self, cx: &mut Context<Self>) -> AnyElement {
        let v = &self.stats;
        let t = &self.tokens;
        let generation = self.page.as_ref().map_or(0, |p| p.generation);
        let card = || {
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .p(px(18.))
                .gap(px(10.))
                .rounded(px(16.))
                .bg(t.surface)
        };
        let caption = |id: &'static str, label: &'static str| {
            settings::text(id, label)
                .text_size(px(t.caption))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.secondary)
        };
        let mut periods = crate::components::segmented();
        for (i, name) in SEGMENTS.iter().enumerate() {
            periods = periods.child(
                crate::components::segment(("stats-period", i), *name, i == v.period, t)
                    .accessibility_label(format!("Stats period: {}", PERIODS[i]))
                    .disabled(self.failed.is_some())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.send(UiCommand::StatsPeriod(i, generation), cx)
                    })),
            );
        }
        let mut months = crate::components::segmented();
        for (i, name) in [(4usize, "This month"), (5, "Last month")] {
            months = months.child(
                crate::components::segment(("stats-period", i), name, i == v.period, t)
                    .accessibility_label(format!("Monthly recap, {name}"))
                    .disabled(self.failed.is_some())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.send(UiCommand::StatsPeriod(i, generation), cx)
                    })),
            );
        }
        let mut panel = div()
            .w_full()
            .pb(px(16.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        settings::text("stats-heading", "Stats")
                            .flex_1()
                            .font_family("Segoe UI Variable Display")
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(t.title)),
                    )
                    .child(periods)
                    .child(
                        Button::element("stats-export", "Export CSV")
                            .disabled(self.failed.is_some() || !v.can_export)
                            .on_click(
                                cx.listener(|s, _, _, cx| s.send(UiCommand::StatsExport, cx)),
                            ),
                    )
                    .child(
                        Button::element("stats-settings", "Listening history settings")
                            .disabled(self.failed.is_some())
                            .on_click(
                                cx.listener(|s, _, _, cx| s.send(UiCommand::StatsSettings, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(caption("recap-heading", "Monthly recap"))
                    .child(months),
            );
        for (i, note) in v.notes.iter().enumerate() {
            panel = panel.child(live(
                settings::text(("stats-note", i), note.clone())
                    .text_size(px(t.caption))
                    .text_color(t.secondary),
                false,
            ));
        }
        if v.empty {
            panel = panel.child(card().items_center().py(px(40.)).child(settings::text("stats-empty", "No plays yet. Turn on listening history in Settings, and your stats will build up as you listen.").text_color(t.secondary)));
        }
        if v.error {
            panel = panel.child(
                Button::element("stats-retry", "Retry")
                    .disabled(self.failed.is_some())
                    .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::Retry, cx))),
            );
        }
        if v.ready {
            if let Some(recap) = &v.recap {
                // Stats and Page arrive separately. Bind replay only to the matching ranked list.
                let replay = self
                    .page
                    .as_ref()
                    .filter(|p| p.kind == PageKind::Stats)
                    .and_then(|p| {
                        let mut tracks = p
                            .rows
                            .iter()
                            .enumerate()
                            .filter_map(|(i, row)| match row {
                                FlatRow::Row { row, .. } => {
                                    row.track.as_ref().map(|t| (i, &t.video_id))
                                }
                                _ => None,
                            })
                            .peekable();
                        let first = tracks.peek()?.0;
                        tracks.map(|(_, id)| id).eq(&recap.songs).then_some(first)
                    });
                panel = panel.child(
                    card()
                        .child(
                            settings::text("recap-title", recap.title.clone())
                                .text_size(px(t.section))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(settings::text("recap-insight", recap.insight.clone()))
                        .when_some(replay, |d, row| {
                            d.child(
                                div().flex().child(
                                    Button::element("recap-replay", "Replay top songs")
                                        .tooltip("Replaces the current queue with these top songs")
                                        .accessibility_label(format!(
                                            "Replay top songs. Replaces the current queue. {}",
                                            recap.title
                                        ))
                                        .primary()
                                        .disabled(self.failed.is_some())
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.send(
                                                UiCommand::Activate {
                                                    generation,
                                                    row,
                                                    card: None,
                                                },
                                                cx,
                                            )
                                        })),
                                ),
                            )
                        }),
                );
            }
            let tile = |i: usize, label: &String, value: &String| {
                div()
                    .id(("stats-tile", i))
                    .test_support()
                    .role(Role::Label)
                    .aria_label(format!("{label}: {value}"))
                    .aria_value(format!("{label}: {value}"))
            };
            // Headline figures: time, plays, songs, artists.
            let kpis = div().flex().flex_wrap().gap(px(12.)).children(
                v.tiles
                    .iter()
                    .take(4)
                    .enumerate()
                    .map(|(i, (label, value))| {
                        tile(i, label, value)
                            .flex_1()
                            .min_w(px(150.))
                            .p(px(18.))
                            .rounded(px(16.))
                            .bg(t.surface)
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(t.caption))
                                    .text_color(t.secondary)
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .font_family("Segoe UI Variable Display")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.title))
                                    .child(value.clone()),
                            )
                            .when_some(v.details.get(i).filter(|d| !d.is_empty()), |d, detail| {
                                d.child(
                                    div()
                                        .text_size(px(t.caption))
                                        .text_color(t.secondary)
                                        .child(detail.clone()),
                                )
                            })
                    }),
            );
            let mut chart = card()
                .flex_basis(px(320.))
                .min_w(px(320.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(caption(
                            "stats-chart-title",
                            match v.period {
                                0 | 1 | 4 | 5 => "Listening time per day",
                                2 => "Listening time per week",
                                _ => "Listening time per month",
                            },
                        ))
                        .child(
                            settings::text("stats-maximum", v.maximum.clone())
                                .text_size(px(t.caption))
                                .text_color(t.secondary),
                        ),
                )
                .child(ActivityChart {
                    page: (self.account_epoch, generation),
                    stats: v.clone(),
                    tokens: t.clone(),
                })
                .child(settings::text("stats-summary", v.summary.clone()).text_size(px(t.label)));
            // The chart takes most of the spare width; habits fill their own row once wrapped.
            chart.style().flex_grow = Some(3.);
            let mut habits = card()
                .w(px(300.))
                .flex_grow_1()
                .child(caption("stats-habits-title", "Habits"));
            for (i, (label, value)) in v.tiles.iter().enumerate().skip(4) {
                let meter = v.meters.get(i).copied().flatten();
                habits = habits.child(
                    tile(i, label, value)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(12.))
                                .text_size(px(t.label))
                                .child(div().text_color(t.secondary).child(label.clone()))
                                .child(div().font_weight(FontWeight::MEDIUM).child(value.clone())),
                        )
                        .when_some(meter, |d, m| {
                            d.child(
                                div().h(px(6.)).rounded_full().bg(crate::theme::SOFT).child(
                                    div().h_full().w(relative(m)).rounded_full().bg(t.accent),
                                ),
                            )
                        }),
                );
            }
            panel = panel.child(kpis).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(chart)
                    .child(habits),
            );
        }
        panel.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{
        regressions::{full_key, setup},
        search_actions::tests::page,
    };
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::{find, texts};
    fn pop(cmd: &Commands) -> Option<UiCommand> {
        loop {
            let next = cmd.pop();
            if !matches!(next, Some(UiCommand::NearEnd(_))) {
                return next;
            }
        }
    }
    fn click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
        let id = id.into();
        let bounds = cx.update(|w, _| {
            find(w, &[], &id)
                .unwrap_or_else(|| panic!("missing {id:?}"))
                .bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
    }
    #[gpui_kit::test]
    fn monthly_recap_actions_follow_the_current_ranked_rows(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1100.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 17, &["one", "two"]);
                p.kind = PageKind::Stats;
                for entry in &mut p.rows {
                    if let FlatRow::Row { row, .. } = entry {
                        row.track = Some(ytm_core::models::Track {
                            video_id: row.id.clone(),
                            title: row.title.clone(),
                            artists: vec![],
                            album: None,
                            duration_s: None,
                            thumbnail: None,
                        });
                    }
                }
                p.rows.insert(0, FlatRow::Stats);
                s.apply(
                    UiUpdate::Stats(StatsView {
                        ready: true,
                        period: 4,
                        recap: Some(ytm_app_runtime::vm::stats_view::Recap {
                            title: "Your Jan 2026 recap so far".into(),
                            insight: "Two songs".into(),
                            songs: vec!["one".into(), "two".into()],
                        }),
                        ..Default::default()
                    }),
                    cx,
                );
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        click(cx, ("stats-period", 5usize));
        assert_eq!(pop(&cmd), Some(UiCommand::StatsPeriod(5, 17)));
        cx.update(|w, _| {
            let button = find(w, &[], &"recap-replay".into()).unwrap();
            assert!(
                button
                    .label()
                    .unwrap()
                    .contains("Replaces the current queue")
            );
        });
        click(cx, "recap-replay");
        assert_eq!(
            pop(&cmd),
            Some(UiCommand::Activate {
                generation: 17,
                row: 1,
                card: None
            })
        );
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut stats = (*s.stats).clone();
                stats.recap.as_mut().unwrap().songs.reverse();
                s.apply(UiUpdate::Stats(stats), cx);
            })
        });
        cx.update(|w, _| assert!(find(w, &[], &"recap-replay".into()).is_none()));
    }

    #[gpui_kit::test]
    fn stats_periods_commands_readiness_and_account_reset(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        click(cx, "stats");
        assert_eq!(pop(&cmd), Some(UiCommand::NavKey("stats".into())));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 9, &[]);
                p.rows = vec![FlatRow::Stats];
                s.apply(
                    UiUpdate::Stats(ytm_app_runtime::vm::stats_view::View {
                        ready: true,
                        can_export: true,
                        bars: vec![("Synthetic day: 2 min".into(), 1.)],
                        tiles: (0..8).map(|i| (format!("Tile {i}"), "2".into())).collect(),
                        summary: "Busiest day: Synthetic day: 2 min".into(),
                        ..Default::default()
                    }),
                    cx,
                );
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        cx.update(|w, cx| {
            let page = v.read(cx).page_width(w);
            let chart = find(w, &[], &"stats-chart".into()).unwrap().bounds();
            assert!(f32::from(chart.size.width) <= page, "chart fits the page");
            assert!(
                f32::from(chart.size.width) >= page / 2.,
                "chart is the main card"
            );
            // Four equal KPI tiles on one row; the rest are habit rows.
            let tile = |i: usize| find(w, &[], &("stats-tile", i).into()).unwrap().bounds();
            for i in 1..4 {
                assert_eq!(tile(i).top(), tile(0).top());
                assert!((f32::from(tile(i).size.width) - f32::from(tile(0).size.width)).abs() < 1.);
            }
            assert!(tile(6).top() > tile(0).bottom());
            let labels: Vec<_> = (0..4usize)
                .map(|i| {
                    let node = find(w, &[], &("stats-period", i).into()).unwrap();
                    (node.label().map(str::to_owned), node.checked())
                })
                .collect();
            assert_eq!(
                labels,
                [
                    (Some("Stats period: Last 7 days".into()), Some(true)),
                    (Some("Stats period: Last 30 days".into()), Some(false)),
                    (Some("Stats period: Last 12 months".into()), Some(false)),
                    (Some("Stats period: All time".into()), Some(false)),
                ]
            );
        });
        for i in 0usize..4 {
            click(cx, ("stats-period", i));
            assert_eq!(pop(&cmd), Some(UiCommand::StatsPeriod(i, 9)));
        }
        click(cx, "stats-export");
        assert_eq!(pop(&cmd), Some(UiCommand::StatsExport));
        click(cx, "stats-settings");
        assert_eq!(pop(&cmd), Some(UiCommand::StatsSettings));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::RevealHistorySettings, cx);
                assert_eq!(s.settings_category, 6);
                s.apply(
                    UiUpdate::Stats(ytm_app_runtime::vm::stats_view::View {
                        error: true,
                        ..Default::default()
                    }),
                    cx,
                );
            })
        });
        click(cx, "stats-export");
        assert_eq!(pop(&cmd), None);
        click(cx, "stats-retry");
        assert_eq!(pop(&cmd), Some(UiCommand::Retry));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.account_changed(2, cx);
                assert_eq!(s.stats, Default::default());
                assert!(s.items.is_empty());
            })
        });
    }
    #[gpui_kit::test]
    fn history_readiness_commands_confirmation_and_escape(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1100.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &[]);
                p.kind = PageKind::Settings;
                s.apply(UiUpdate::Settings(settings::tests::settings()), cx);
                s.apply(UiUpdate::Page(p), cx);
                s.settings_category = 6;
            })
        });
        for state in [
            "Waiting to identify your account…",
            "Opening listening history…",
            "History was saved by a newer version; recording is paused.",
            "Listening history is unavailable for this run.",
        ] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    let mut settings = s.settings.clone().unwrap();
                    settings.history_text = state.into();
                    s.apply(UiUpdate::Settings(settings), cx);
                })
            });
            for id in [
                "history-export",
                "history-csv",
                "history-delete",
                "library-index-refresh",
            ] {
                click(cx, id);
                assert_eq!(pop(&cmd), None);
            }
        }
        click(cx, "listening-history");
        assert_eq!(pop(&cmd), Some(UiCommand::ListeningHistory(true)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut settings = s.settings.clone().unwrap();
                assert!(!settings.listening_history);
                settings.history_available = true;
                settings.signed_in = true;
                settings.library_index_enabled = true;
                s.apply(UiUpdate::Settings(settings), cx);
            })
        });
        for (id, command) in [
            ("history-export", UiCommand::HistoryExport),
            ("history-csv", UiCommand::StatsExport),
            ("library-index-refresh", UiCommand::LibraryIndexRefresh),
            ("history-delete", UiCommand::HistoryDelete),
        ] {
            click(cx, id);
            assert_eq!(pop(&cmd), Some(command));
        }
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut settings = s.settings.clone().unwrap();
                settings.history_confirm_delete = true;
                s.apply(UiUpdate::Settings(settings), cx);
            })
        });
        click(cx, "history-cancel");
        assert_eq!(pop(&cmd), Some(UiCommand::HistoryDeleteCancel));
        full_key(cx, "escape");
        assert_eq!(pop(&cmd), Some(UiCommand::HistoryDeleteCancel));
        assert_eq!(pop(&cmd), None);
        click(cx, "history-delete");
        assert_eq!(pop(&cmd), Some(UiCommand::HistoryDelete));
    }
    #[gpui_kit::test]
    fn snapshot_actions_compare_cancel_and_stale_page(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        let actions = vec![
            HeaderAction::SnapshotPlay,
            HeaderAction::SnapshotAdd,
            HeaderAction::SnapshotExport,
            HeaderAction::SnapshotConfirmDelete,
            HeaderAction::SnapshotCancelDelete,
        ];
        let mut p = page(1, 8, &["p1100000001"]);
        p.rows.insert(
            0,
            FlatRow::SnapshotCompare {
                labels: vec!["Earlier version".into(), "Current playlist".into()],
                selected: 0,
            },
        );
        p.rows.insert(
            0,
            FlatRow::Header(ytm_app_runtime::vm::pages::Header {
                title: "Synthetic snapshot".into(),
                subtitle: "2 songs".into(),
                detail: String::new(),
                thumbnail: None,
                round: false,
                actions,
            }),
        );
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(p.clone()), cx)));
        for i in 0..5 {
            click(cx, ("header-action", i));
            assert_eq!(pop(&cmd), Some(UiCommand::HeaderAction(i, 8)));
        }
        click(cx, "snapshot-compare");
        click(cx, ("popup-choice", 1usize));
        assert_eq!(pop(&cmd), Some(UiCommand::SnapshotCompare(1, 8)));
        full_key(cx, "escape");
        assert_eq!(pop(&cmd), Some(UiCommand::HeaderAction(4, 8)));
        assert_eq!(pop(&cmd), None);
        click(cx, "snapshot-compare");
        full_key(cx, "escape");
        assert_eq!(pop(&cmd), None);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(2, 10, &["new"])), cx);
                s.apply(UiUpdate::Page(p), cx);
                assert_eq!(s.page.as_ref().unwrap().generation, 10);
                assert!(s.items.iter().all(|i| i.compare.is_none()));
                s.content_focus.focus(w, cx);
            })
        });
        full_key(cx, "enter");
        assert!(matches!(
            pop(&cmd),
            Some(UiCommand::Activate { generation: 10, .. })
        ));
    }
    #[test]
    fn chart_buckets_expose_text_equivalent_independent_of_bar_height() {
        for fraction in [0., 0.5, 1.] {
            let element = activity_bar(0, "Synthetic day: 2 min", fraction, rgb(0xabcdef).into());
            let mut node = accesskit::Node::new(element.a11y_role().unwrap());
            element.write_a11y_info(&mut node);
            assert_eq!(node.label(), Some("Synthetic day: 2 min"));
            assert_eq!(node.value(), node.label());
        }
    }
    fn chart_fixture(period: usize) -> StatsView {
        let count = [7, 30, 52, 60][period];
        let mut bars: Vec<_> = (0..count)
            .map(|i| {
                (
                    format!("Bucket {i}: {i} min"),
                    i as f32 / (count - 1) as f32,
                )
            })
            .collect();
        if period == 3 {
            bars[0].0 = "Before Jan 2022 (24 months): 0 min".into();
        }
        StatsView {
            period,
            ready: true,
            bars,
            tiles: (0..8).map(|i| (format!("Tile {i}"), "2".into())).collect(),
            summary: "Busiest bucket: 2 min".into(),
            can_export: true,
            ..Default::default()
        }
    }

    fn mount_chart(view: &Entity<View>, cx: &mut VisualTestContext, stats: StatsView) {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                let mut p = page(1, 1, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Stats(stats), cx);
                s.apply(UiUpdate::Page(p), cx);
            })
        });
    }

    fn expect_readout(cx: &mut VisualTestContext, expected: &str) {
        cx.update(|w, _| {
            assert!(
                texts(w).iter().any(|text| {
                    text.visible()
                        && text.path().last() == Some(&"stats-bucket-readout".into())
                        && text.text() == expected
                }),
                "expected visible chart readout {expected:?}",
            );
        });
    }

    #[gpui_kit::test]
    fn stats_chart_pointer_reads_zero_height_and_dense_buckets(cx: &mut TestAppContext) {
        let (view, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        mount_chart(&view, cx, chart_fixture(0));
        expect_readout(cx, CHART_HINT);
        for period in 0..4 {
            let stats = chart_fixture(period);
            cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Stats(stats.clone()), cx)));
            let last = stats.bars.len() - 1;
            for i in [0, last] {
                let position = cx.update(|w, _| {
                    let bar = find(w, &[], &("stats-bar", i).into()).unwrap();
                    assert_eq!(bar.value(), Some(stats.bars[i].0.as_str()));
                    bar.bounds().center()
                });
                cx.simulate_mouse_move(position, None, Modifiers::default());
                expect_readout(cx, &stats.bars[i].0);
            }
        }
        let mut stats = chart_fixture(3);
        let last = stats.bars.len() - 1;
        stats.bars[last].0 = "This month: 1 h 3 min".into();
        cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Stats(stats), cx)));
        expect_readout(cx, CHART_HINT);
        let (inside, outside) = cx.update(|w, _| {
            let bar = find(w, &[], &("stats-bar", last).into()).unwrap().bounds();
            let chart = find(w, &[], &"stats-chart".into()).unwrap().bounds();
            (bar.center(), point(chart.right() + px(4.), bar.center().y))
        });
        cx.simulate_mouse_move(inside, None, Modifiers::default());
        expect_readout(cx, "This month: 1 h 3 min");
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        expect_readout(cx, CHART_HINT);
    }

    #[gpui_kit::test]
    fn stats_chart_keyboard_uses_one_stop_and_resets_on_period_or_data_change(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(900.), px(600.)));
        let mut stats = chart_fixture(3);
        mount_chart(&view, cx, stats.clone());
        let chart_focused = |cx: &mut VisualTestContext| {
            cx.update(|w, _| find(w, &[], &"stats-chart".into()).unwrap().focused() == Some(true))
        };
        for _ in 0..64 {
            if chart_focused(cx) {
                break;
            }
            full_key(cx, "tab");
        }
        assert!(chart_focused(cx));
        expect_readout(cx, "Bucket 59: 59 min");
        full_key(cx, "left");
        expect_readout(cx, "Bucket 58: 58 min");
        full_key(cx, "ctrl-right");
        assert_eq!(
            pop(&cmd),
            Some(UiCommand::Shortcut(
                ytm_app_runtime::shortcuts::Action::Next
            ))
        );
        expect_readout(cx, "Bucket 58: 58 min");
        full_key(cx, "right");
        full_key(cx, "right");
        expect_readout(cx, "Bucket 59: 59 min");

        full_key(cx, "left");
        stats.period = 2;
        cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Stats(stats.clone()), cx)));
        expect_readout(cx, "Bucket 59: 59 min");
        full_key(cx, "left");
        stats.bars[59].0 = "This week: 1 h 3 min".into();
        cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Stats(stats), cx)));
        assert!(chart_focused(cx));
        expect_readout(cx, "This week: 1 h 3 min");
        full_key(cx, "tab");
        assert!(!chart_focused(cx));
        cx.update(|w, _| {
            for i in 0..60usize {
                assert_eq!(
                    find(w, &[], &("stats-bar", i).into()).unwrap().focused(),
                    None,
                    "bucket {i} must have no focus handle",
                );
            }
        });
    }

    #[gpui_kit::test]
    fn stats_shortcut_unmounts_now_playing_and_choice_escape_restores_focus(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| v.update(cx, |s, cx| s.open_now(w, cx)));
        full_key(cx, "ctrl-3");
        assert_eq!(
            pop(&cmd),
            Some(UiCommand::Shortcut(
                ytm_app_runtime::shortcuts::Action::Stats
            ))
        );
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                assert!(!s.now_open);
                let mut p = page(1, 1, &[]);
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        // The period is a segmented control: one press, no chooser popup to dismiss.
        click(cx, ("stats-period", 1usize));
        assert_eq!(pop(&cmd), Some(UiCommand::StatsPeriod(1, 1)));
        full_key(cx, "escape");
        assert_eq!(pop(&cmd), None);
        cx.update(|w, cx| {
            assert!(v.read(cx).popup.is_none());
            assert!(v.read(cx).root_focus.contains_focused(w, cx));
        });
    }
    #[gpui_kit::test]
    fn local_pages_omit_remote_mutations_and_snapshot_card_menus(cx: &mut TestAppContext) {
        use ytm_app_runtime::vm::rows::{Row, RowKind};
        let (v, cx, cmd, _rt) = setup(cx);
        for kind in [PageKind::Stats, PageKind::SmartPage] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    let mut p = page(1, 1, &["p1100000000"]);
                    p.kind = kind;
                    s.apply(UiUpdate::Page(p), cx);
                    s.row_menu(0, false, w, cx);
                })
            });
            cx.update(|w, _| {
                for i in 0usize..4 {
                    assert!(find(w, &[], &("popup-choice", i).into()).is_some());
                }
                assert!(find(w, &[], &("popup-choice", 4usize).into()).is_none());
                assert!(
                    find(
                        w,
                        &[],
                        &SharedString::from("row-like:song:p1100000000:#0").into()
                    )
                    .is_none()
                );
            });
            full_key(cx, "escape");
        }
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(2, 2, &[]);
                p.kind = PageKind::SmartPage;
                p.rows = vec![FlatRow::Cards {
                    section: 0,
                    cards: vec![Row {
                        kind: RowKind::Playlist,
                        id: "2".into(),
                        title: "Synthetic snapshot".into(),
                        subtitle: String::new(),
                        duration: String::new(),
                        thumbnail: None,
                        track: None,
                        set_video_id: None,
                        album_id: None,
                        artist_id: None,
                    }],
                }];
                s.apply(UiUpdate::Page(p), cx);
                s.row_menu(0, true, w, cx);
                assert!(s.popup.is_none());
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = s.page.clone().unwrap();
                let FlatRow::Cards { cards, .. } = p.rows.remove(0) else {
                    panic!("snapshot card")
                };
                p.rows = vec![FlatRow::Row {
                    row: cards[0].clone(),
                    section: 0,
                    index: 0,
                }];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        cx.update(|w, _| {
            assert!(find(w, &[], &SharedString::from("track:playlist:2:#0").into()).is_some());
            for prefix in ["track-menu", "play-next"] {
                assert!(
                    find(
                        w,
                        &[],
                        &SharedString::from(format!("{prefix}:playlist:2:#0")).into()
                    )
                    .is_none()
                );
            }
        });
        assert_eq!(pop(&cmd), None);
    }
}
#[cfg(test)]
mod audit_r1 {
    use super::*;
    use crate::view::{
        regressions::{full_key, setup},
        search_actions::tests::page,
    };
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    fn click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
        let id = id.into();
        let b = cx.update(|w, _| find(w, &[], &id).expect("mounted control").bounds());
        cx.simulate_click(b.center(), Modifiers::default());
    }
    fn snapshot_page(confirm: bool) -> PageView {
        let mut p = page(1, 8, &["synthetic"]);
        p.kind = PageKind::SmartPage;
        let mut actions = vec![
            HeaderAction::SnapshotPlay,
            HeaderAction::SnapshotAdd,
            HeaderAction::SnapshotExport,
            if confirm {
                HeaderAction::SnapshotConfirmDelete
            } else {
                HeaderAction::SnapshotDelete
            },
        ];
        if confirm {
            actions.push(HeaderAction::SnapshotCancelDelete);
        }
        p.rows.insert(
            0,
            FlatRow::SnapshotCompare {
                labels: vec!["Earlier version".into(), "Current playlist".into()],
                selected: 0,
            },
        );
        p.rows.insert(
            0,
            FlatRow::Header(ytm_app_runtime::vm::pages::Header {
                title: "Synthetic snapshot".into(),
                subtitle: "4 songs".into(),
                detail: String::new(),
                thumbnail: None,
                round: false,
                actions,
            }),
        );
        p
    }
    #[gpui_kit::test]
    fn snapshot_actions_do_not_overlap_comparison_at_900px_175pct(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(900.0 / 1.75), px(900.)));
        for confirm in [false, true] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.apply(UiUpdate::Page(snapshot_page(confirm)), cx)
                })
            });
            cx.update(|w, _| {
                let last = find(
                    w,
                    &[],
                    &("header-action", if confirm { 4usize } else { 3usize }).into(),
                )
                .unwrap()
                .bounds();
                let compare = find(w, &[], &"snapshot-compare".into()).unwrap().bounds();
                println!("confirm={confirm} last_action={last:?} compare={compare:?}");
                assert!(
                    last.bottom() <= compare.top(),
                    "snapshot header actions overlap the comparison control"
                );
            });
        }
    }
    #[gpui_kit::test]
    fn escape_while_compare_popup_open_only_dismisses_popup(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(snapshot_page(true)), cx)));
        while cmd.pop().is_some() {}
        click(cx, "snapshot-compare");
        full_key(cx, "escape");
        cx.update(|w, cx| {
            let s = v.read(cx);
            assert!(s.popup.is_none(), "Escape must close the compare popup");
            assert!(s.root_focus.contains_focused(w, cx));
        });
        while let Some(c) = cmd.pop() {
            assert!(
                matches!(c, UiCommand::NearEnd(_)),
                "Escape reached background snapshot confirmation: {c:?}"
            );
        }
    }
    #[gpui_kit::test]
    fn history_cancel_removed_control_leaves_mounted_focus(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &[]);
                p.kind = PageKind::Settings;
                let mut st = settings::tests::settings();
                st.history_available = true;
                st.history_confirm_delete = true;
                s.apply(UiUpdate::Settings(st), cx);
                s.apply(UiUpdate::Page(p), cx);
                s.settings_category = 6;
            })
        });
        while cmd.pop().is_some() {}
        click(cx, "history-cancel");
        assert_eq!(cmd.pop(), Some(UiCommand::HistoryDeleteCancel));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut st = s.settings.clone().unwrap();
                st.history_confirm_delete = false;
                s.apply(UiUpdate::Settings(st), cx);
            })
        });
        cx.update(|w, cx| {
            assert!(
                v.read(cx).root_focus.contains_focused(w, cx),
                "cancel removal stranded focus"
            )
        });
        full_key(cx, "tab");
        cx.update(|w, cx| assert!(v.read(cx).root_focus.contains_focused(w, cx)));
    }
}

#[cfg(test)]
mod audit_r1_period {
    use super::*;
    use crate::view::{
        regressions::{full_key, setup},
        search_actions::tests::page,
    };
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    fn focus_control(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
        let id = id.into();
        for _ in 0..64 {
            if cx.update(|w, _| find(w, &[], &id).unwrap().focused() == Some(true)) {
                return;
            }
            full_key(cx, "tab");
        }
        panic!("could not tab to {id:?}");
    }
    #[gpui_kit::test]
    fn period_escape_and_real_navigation_keep_their_focus_contract(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 9, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        while cmd.pop().is_some() {}
        focus_control(cx, ("stats-period", 0usize));
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::StatsPeriod(0, 9)));
        full_key(cx, "escape");
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused(),
                Some(true)
            )
        });
        assert!(cmd.pop().is_none());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.navigation(2, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Page(page(2, 10, &["new destination"])), cx);
            })
        });
        cx.update(|w, cx| assert!(v.read(cx).content_focus.is_focused(w)));
    }
    #[gpui_kit::test]
    fn compare_and_history_settings_acknowledgments_keep_mounted_focus(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        let mut p = page(1, 9, &[]);
        p.kind = PageKind::SmartPage;
        p.rows = vec![FlatRow::SnapshotCompare {
            labels: vec!["Earlier version".into(), "Current playlist".into()],
            selected: 0,
        }];
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(p.clone()), cx)));
        while cmd.pop().is_some() {}
        focus_control(cx, "snapshot-compare");
        full_key(cx, "enter");
        full_key(cx, "down");
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::SnapshotCompare(1, 9)));
        p.generation = 10;
        p.rows = vec![FlatRow::SnapshotCompare {
            labels: vec!["Earlier version".into(), "Current playlist".into()],
            selected: 1,
        }];
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(p), cx)));
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &"snapshot-compare".into()).unwrap().focused(),
                Some(true)
            )
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(2, 11, &[]);
                p.kind = PageKind::Settings;
                s.apply(UiUpdate::Settings(settings::tests::settings()), cx);
                s.apply(UiUpdate::Page(p), cx);
                s.settings_category = 6;
            })
        });
        while cmd.pop().is_some() {}
        focus_control(cx, "listening-history");
        full_key(cx, "enter");
        assert!(matches!(cmd.pop(), Some(UiCommand::ListeningHistory(_))));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut st = s.settings.clone().unwrap();
                st.listening_history = !st.listening_history;
                s.apply(UiUpdate::Settings(st), cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &"listening-history".into()).unwrap().focused(),
                Some(true)
            )
        });
    }
    #[gpui_kit::test]
    fn accepted_stats_period_keeps_focus_on_chooser_opener(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 9, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        while cmd.pop().is_some() {}
        for _ in 0..64 {
            if cx.update(|w, _| {
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused()
                    == Some(true)
            }) {
                break;
            }
            full_key(cx, "tab");
        }
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused(),
                Some(true),
                "setup must focus actual period control"
            )
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::StatsPeriod(0, 9)));
        cx.update(|w, cx| assert!(v.read(cx).popup.is_none() && w.focused(cx).is_some()));
        // stats_period() calls new_visit() before its Stats and Page output.
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Stats(ytm_app_runtime::vm::stats_view::View {
                        period: 0,
                        ..Default::default()
                    }),
                    cx,
                );
                let mut p = page(2, 10, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        cx.update(|w, cx| {
            assert!(find(w, &[], &("stats-period", 0usize).into()).is_some());
            assert_eq!(
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused(),
                Some(true),
                "accepted period change stole focus from the still-visible chooser opener"
            );
            assert!(v.read(cx).root_focus.contains_focused(w, cx));
        });
    }
}

#[cfg(test)]
mod round2_stats_history_probe {
    use super::*;
    use crate::view::{regressions::setup, search_actions::tests::page};
    use core::prelude::v1::test;
    use ytm_app_runtime::vm::ports::Navigation;
    fn check(cx: &mut TestAppContext, change_period: bool) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(800.)));
        let labels: Vec<_> = (0..100).map(|i| format!("origin-{i}")).collect();
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(page(1, 1, &labels)), cx)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.selected = 42;
                s.scroll.scroll_to(ListOffset {
                    item_ix: 42,
                    offset_in_item: px(13.25),
                });
                cx.notify();
            })
        });
        let before = cx.update(|_, cx| v.read(cx).scroll.logical_scroll_top());
        assert_eq!(before.item_ix, 42, "origin setup");
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.navigation(2, Navigation::Push);
                let mut p = page(2, 2, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        if change_period {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.apply(
                        UiUpdate::Stats(ytm_app_runtime::vm::stats_view::View {
                            period: 0,
                            ..Default::default()
                        }),
                        cx,
                    );
                    let mut p = page(3, 3, &[]);
                    p.kind = PageKind::Stats;
                    p.rows = vec![FlatRow::Stats];
                    s.apply(UiUpdate::Page(p), cx);
                })
            });
        }
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.navigation(4, Navigation::Back);
                s.apply(UiUpdate::Page(page(4, 4, &labels)), cx);
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            let after = s.scroll.logical_scroll_top();
            println!(
                "change_period={change_period}, selected={}, before={before:?}, after={after:?}",
                s.selected
            );
            assert_eq!(
                s.selected, 42,
                "Stats period must not add a navigation bookmark"
            );
            assert_eq!(
                after.item_ix, before.item_ix,
                "Back restores the origin anchor"
            );
            assert_eq!(after.offset_in_item, before.offset_in_item);
        });
    }
    #[gpui_kit::test]
    fn back_without_period_restores_origin_control(cx: &mut TestAppContext) {
        check(cx, false);
    }
    #[gpui_kit::test]
    fn back_after_stats_period_restores_origin(cx: &mut TestAppContext) {
        check(cx, true);
    }
    #[gpui_kit::test]
    fn period_after_back_keeps_forward_origin(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(800.)));
        let labels: Vec<_> = (0..100).map(|i| format!("origin-{i}")).collect();
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
                s.navigation(2, Navigation::Push);
                s.apply(UiUpdate::Page(page(2, 2, &labels)), cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.selected = 42;
                s.scroll.scroll_to(ListOffset {
                    item_ix: 42,
                    offset_in_item: px(13.25),
                });
                cx.notify();
            })
        });
        let before = cx.update(|_, cx| v.read(cx).scroll.logical_scroll_top());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.navigation(3, Navigation::Back);
                let mut p = page(3, 3, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p.clone()), cx);
                p.visit = 4;
                p.generation = 4;
                s.apply(
                    UiUpdate::Stats(ytm_app_runtime::vm::stats_view::View {
                        period: 0,
                        ..Default::default()
                    }),
                    cx,
                );
                s.apply(UiUpdate::Page(p), cx);
                assert_eq!(s.history_forward.len(), 1, "period must preserve Forward");
                s.navigation(5, Navigation::Forward);
                s.apply(UiUpdate::Page(page(5, 5, &labels)), cx);
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert_eq!(s.selected, 42);
            assert_eq!(s.scroll.logical_scroll_top(), before);
        });
    }
}

#[cfg(test)]
mod round2_period_keyboard {
    use super::*;
    use crate::view::{
        regressions::{full_key, setup},
        search_actions::tests::page,
    };
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    #[gpui_kit::test]
    fn keyboard_accept_keeps_actual_opener_after_ack(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(1000.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 9, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx)
            })
        });
        while cmd.pop().is_some() {}
        for _ in 0..64 {
            if cx.update(|w, _| {
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused()
                    == Some(true)
            }) {
                break;
            }
            full_key(cx, "tab");
        }
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused(),
                Some(true)
            )
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::StatsPeriod(0, 9)));
        cx.update(|_, cx| assert!(v.read(cx).popup.is_none()));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Stats(ytm_app_runtime::vm::stats_view::View {
                        period: 0,
                        ..Default::default()
                    }),
                    cx,
                );
                let mut p = page(2, 10, &[]);
                p.kind = PageKind::Stats;
                p.rows = vec![FlatRow::Stats];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        cx.update(|w, cx| {
            assert_eq!(
                find(w, &[], &("stats-period", 0usize).into())
                    .unwrap()
                    .focused(),
                Some(true)
            );
            assert!(v.read(cx).root_focus.contains_focused(w, cx));
        });
    }
}
