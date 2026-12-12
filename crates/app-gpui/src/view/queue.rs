//! Queue presentation only: identities and order come from the runtime.
use super::*;
use ytm_app_runtime::vm::rows::duration_text;
pub(super) const WIDTH: f32 = 340.;

// Compute once per queue update, never on a playback position tick.
fn summary(rows: &[QueueRowView]) -> String {
    let count = match rows.len() {
        0 => return String::new(),
        1 => "1 track".to_owned(),
        n => format!("{n} tracks"),
    };
    let total = rows
        .iter()
        .filter_map(|row| row.duration_s)
        .try_fold(0u32, u32::checked_add);
    let Some(total) = total.filter(|s| *s > 0) else {
        return count;
    };
    let partial = rows
        .iter()
        .any(|row| row.duration_s.unwrap_or_default() == 0);
    let prefix = if partial { "≥ " } else { "" };
    format!("{count} · {prefix}{}", duration_text(Some(total)))
}

// Only the queue's completed layout may establish identity and fractional displacement.
pub(super) struct Anchor {
    entry: u64,
    index: usize,
    fraction: f64,
    row: f32,
    scale: f32,
    pending: bool,
    // Scroll offset and item height at capture, so later user scrolling can be rebased.
    offset: f64,
    height: f64,
}

struct QueueLayout(WeakEntity<View>);
impl UniformListDecoration for QueueLayout {
    fn compute(
        &self,
        mut range: std::ops::Range<usize>,
        _: Bounds<Pixels>,
        offset: Point<Pixels>,
        height: Pixels,
        _: usize,
        w: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let _ = self.0.update(cx, |s, _| {
            // The keyboard reveal has had its layout; later updates follow the anchor.
            s.queue_reveal = None;
            let viewport = s.queue_scroll.0.borrow().base_handle.bounds();
            let bounds = s.queue_bounds.borrow();
            // Compare painted pixel edges: summed f32 bounds can leave a subpixel residue.
            let device = |p: Pixels| (p.to_f64() * f64::from(w.scale_factor())).round();
            s.queue_anchor = range.find_map(|index| {
                let entry = s.queue_ids[index];
                let b = bounds.get(&entry)?;
                (device(b.bottom()) > device(viewport.top())
                    && device(b.top()) < device(viewport.bottom()))
                .then(|| Anchor {
                    entry,
                    index,
                    fraction: (viewport.top().to_f64() - b.top().to_f64()) / height.to_f64(),
                    row: s.tokens.row,
                    scale: w.scale_factor(),
                    pending: false,
                    offset: offset.y.to_f64(),
                    height: height.to_f64(),
                })
            });
        });
        div().into_any_element()
    }
}

#[derive(Clone)]
struct QueueDrag {
    entry: u64,
    epoch: u64,
    title: String,
}
impl Render for QueueDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p_2().bg(rgb(0x242830)).child(self.title.clone())
    }
}

impl View {
    pub fn queue_identity(&mut self, epoch: u64, generation: u64, entries: Vec<u64>) {
        if epoch == self.account_epoch
            && !self.account_blocked
            && generation >= self.queue_generation
        {
            self.queue_pending_ids = Some((generation, entries));
        }
    }
    pub(super) fn apply_queue(&mut self, generation: u64, rows: Vec<QueueRowView>) {
        let ids = self
            .queue_pending_ids
            .take()
            .filter(|(g, ids)| *g == generation && ids.len() == rows.len())
            .map(|(_, ids)| ids)
            .unwrap_or_default();
        // UniformList applies this request after layout, so reconcile it before replacing IDs.
        {
            let mut scroll = self.queue_scroll.0.borrow_mut();
            scroll.deferred_scroll_to_item =
                scroll.deferred_scroll_to_item.and_then(|mut request| {
                    let entry = self.queue_ids.get(request.item_index)?;
                    request.item_index = ids.iter().position(|id| id == entry)?;
                    Some(request)
                });
        }
        let selected = self.queue_ids.get(self.queue_selected).copied();
        self.queue_selected = selected
            .and_then(|id| ids.iter().position(|i| *i == id))
            .unwrap_or(self.queue_selected.min(rows.len().saturating_sub(1)));
        self.queue_anchor = self.queue_anchor.take().and_then(|mut anchor| {
            // A removed anchor keeps the offset, subject to UniformList's normal clamping.
            anchor.index = ids.iter().position(|id| *id == anchor.entry)?;
            anchor.pending = true;
            Some(anchor)
        });
        if let Some((entry, from, to)) = self.queue_move_pending.take()
            && ids.get(to) == Some(&entry)
        {
            if self.queue_open && selected == Some(entry) && from.abs_diff(to) > 1 {
                self.queue_scroll
                    .scroll_to_item(to, ScrollStrategy::Nearest);
            }
            self.status = format!(
                "Moved {} to position {} in Up next.",
                rows[to].title,
                to + 1
            );
        }
        self.queue_ids = ids;
        self.queue_summary = summary(&rows);
        self.queue = Arc::new(rows);
        self.queue_generation = generation;
    }
    fn queue_action(&mut self, entry: u64, action: &str, cx: &mut Context<Self>) {
        let Some(index) = self.queue_ids.iter().position(|id| *id == entry) else {
            return;
        };
        self.queue_selected = index;
        let generation = self.queue_generation;
        match action {
            "play" => self.send(UiCommand::QueueJump(index, generation), cx),
            "remove" => self.send(UiCommand::QueueRemove(index, generation), cx),
            "up" if index > 0 => self.move_queue(entry, self.queue_ids[index - 1], cx),
            "down" if index + 1 < self.queue_ids.len() => {
                self.move_queue(entry, self.queue_ids[index + 1], cx)
            }
            "first" => self.move_queue(entry, self.queue_ids[0], cx),
            "last" => self.move_queue(entry, self.queue_ids[self.queue_ids.len() - 1], cx),
            _ => {}
        }
    }
    fn move_queue(&mut self, entry: u64, target: u64, cx: &mut Context<Self>) {
        if self.failed.is_some() || self.account_blocked {
            return;
        }
        let Some(from) = self.queue_ids.iter().position(|id| *id == entry) else {
            return;
        };
        let Some(to) = self.queue_ids.iter().position(|id| *id == target) else {
            return;
        };
        if from != to && self.try_send(UiCommand::QueueMove(from, to, self.queue_generation), cx) {
            self.queue_selected = from;
            self.queue_move_pending = Some((entry, from, to));
        }
    }
    pub(super) fn queue_menu(
        &mut self,
        entry: u64,
        position: Option<Point<Pixels>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.failed.is_some() {
            return;
        }
        let Some(i) = self.queue_ids.iter().position(|id| *id == entry) else {
            return;
        };
        self.queue_selected = i;
        let mut actions = vec![("Play", "play")];
        if i > 0 {
            actions.push(("Move up", "up"));
        }
        if i + 1 < self.queue.len() {
            actions.push(("Move down", "down"));
        }
        if i > 1 {
            actions.push(("Move to top", "first"));
        }
        if i + 2 < self.queue.len() {
            actions.push(("Move to end", "last"));
        }
        actions.push(("Remove from queue", "remove"));
        let labels: Vec<_> = actions.iter().map(|a| a.0).collect();
        let title = self.queue[i].title.clone();
        self.popup(
            &title,
            &labels,
            false,
            vec![],
            self.queue_focus.clone(),
            w,
            cx,
        );
        let epoch = self.account_epoch;
        let popup = self.popup.as_ref().unwrap().clone();
        popup.update(cx, |p, _| {
            p.anchor = position.or_else(|| {
                self.queue_bounds
                    .borrow()
                    .get(&entry)
                    .map(|b| b.bottom_left())
            });
        });
        self.popup_subscription = Some(cx.subscribe(
            &popup,
            move |s, _, crate::components::popup::Dismiss(choice), cx| {
                if epoch == s.account_epoch
                    && s.queue_open
                    && let Some((_, action)) = choice.and_then(|i| actions.get(i))
                {
                    s.queue_action(entry, action, cx);
                }
                s.popup = None;
                cx.notify();
            },
        ));
    }
    fn queue_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.queue_focus.is_focused(w) {
            return;
        }
        let key = e.keystroke.key.as_str();
        if let Some(entry) = self.queue_ids.get(self.queue_selected).copied() {
            match key {
                "up" if e.keystroke.modifiers.alt => self.queue_action(entry, "up", cx),
                "down" if e.keystroke.modifiers.alt => self.queue_action(entry, "down", cx),
                "delete" | "backspace" => self.queue_action(entry, "remove", cx),
                "enter" | "space" => self.queue_action(entry, "play", cx),
                "menu" => self.keyboard_menu(keyboard_menu::Target::Queue(entry), w, cx),
                "f10" if e.keystroke.modifiers.shift => {
                    self.keyboard_menu(keyboard_menu::Target::Queue(entry), w, cx)
                }
                "up" | "down" | "home" | "end" | "pageup" | "pagedown" => {
                    let last = self.queue_ids.len() - 1;
                    let page = || {
                        let height = self
                            .queue_scroll
                            .0
                            .borrow()
                            .base_handle
                            .bounds()
                            .size
                            .height;
                        (f32::from(height) / self.tokens.row).floor().max(1.) as usize
                    };
                    self.queue_selected = match key {
                        "home" => 0,
                        "end" => last,
                        "pageup" => self.queue_selected.saturating_sub(page()),
                        "pagedown" => (self.queue_selected + page()).min(last),
                        "up" => self.queue_selected.saturating_sub(1),
                        _ => (self.queue_selected + 1).min(last),
                    };
                    self.queue_scroll
                        .scroll_to_item(self.queue_selected, ScrollStrategy::Nearest);
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
        }
    }
    pub(super) fn render_queue(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.queue_bounds.borrow_mut().clear();
        let placement = cx.entity().downgrade();
        div()
            .id("queue-group")
            .role(Role::Group)
            .aria_label("Up next")
            .track_focus(&self.queue_focus)
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(self.tokens.surface)
            .p_3()
            .on_key_down(cx.listener(|s, e, w, cx| s.queue_key(e, w, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Up next"))
                            .when(!self.queue_summary.is_empty(), |d| {
                                d.child(
                                    settings::text("queue-summary", self.queue_summary.clone())
                                        .test_support()
                                        .truncate()
                                        .text_size(px(self.tokens.caption))
                                        .text_color(self.tokens.secondary),
                                )
                            }),
                    )
                    .when(self.dj.view.as_ref().is_some_and(|v| v.on), |d| {
                        d.child(
                            Button::element("queue-dj", "DJ")
                                .accessibility_label("Open Smart DJ")
                                .disabled(self.failed.is_some())
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.send(UiCommand::NavKey("dj".into()), cx)
                                })),
                        )
                    })
                    .when_some(self.now.queue_undo, |d, token| {
                        let epoch = self.account_epoch;
                        d.child(
                            Button::element("queue-undo", "Undo")
                                .accessibility_label("Undo last queue edit")
                                .disabled(self.failed.is_some() || self.account_blocked)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.send(UiCommand::UndoQueueEdit { epoch, token }, cx)
                                })),
                        )
                    })
                    .child(
                        Button::element("queue-clear", "Clear")
                            .disabled(self.failed.is_some() || self.account_blocked)
                            .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::QueueClear, cx))),
                    ),
            )
            .when(self.queue.is_empty(), |d| {
                d.child(
                    div()
                        .id("queue-empty")
                        .role(Role::Status)
                        .aria_label("Queue is empty")
                        .child("Queue is empty"),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        canvas(
                            move |_, w, cx| {
                                let _ = placement.update(cx, |s, cx| {
                                    let Some(anchor) = &s.queue_anchor else {
                                        return;
                                    };
                                    if !(anchor.pending
                                        || anchor.row != s.tokens.row
                                        || anchor.scale != w.scale_factor())
                                    {
                                        return;
                                    }
                                    let offset = s.queue_scroll.0.borrow().base_handle.offset();
                                    // P114C-R7-001: keep a wheel delta made after the anchor was captured.
                                    let moved = (anchor.offset - offset.y.to_f64()) / anchor.height;
                                    let (index, fraction) = (anchor.index, anchor.fraction + moved);
                                    // Measure the actual row in this layout, before UniformList consumes offset.
                                    let height = s
                                        .render_queue_row(0, w, cx)
                                        .layout_as_root(
                                            size(
                                                AvailableSpace::MaxContent,
                                                AvailableSpace::MinContent,
                                            ),
                                            w,
                                            cx,
                                        )
                                        .height
                                        .to_f64();
                                    s.queue_scroll.0.borrow().base_handle.set_offset(point(
                                        offset.x,
                                        Pixels::from(-height * (index as f64 + fraction)),
                                    ));
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        uniform_list(
                            "queue-list",
                            self.queue_ids.len(),
                            cx.processor(|s, range: std::ops::Range<usize>, w, cx| {
                                range
                                    .map(|index| s.render_queue_row(index, w, cx))
                                    .collect()
                            }),
                        )
                        .with_decoration(QueueLayout(cx.entity().downgrade()))
                        .track_scroll(&self.queue_scroll)
                        .size_full(),
                    ),
            )
    }
    fn render_queue_row(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = &self.queue[index];
        let entry = self.queue_ids[index];
        let image = row.thumbnail.as_deref().and_then(|url| {
            self.artwork.image(
                url,
                crate::artwork::pixels(self.tokens.row - 12., w.scale_factor()),
            )
        });
        if let Some(url) = &row.thumbnail {
            self.wanted_artwork.push((
                url.clone(),
                crate::artwork::pixels(self.tokens.row - 12., w.scale_factor()),
            ));
        }
        let epoch = self.account_epoch;
        let disabled = self.failed.is_some() || self.account_blocked;
        let source = if row.dj {
            "Smart DJ"
        } else if row.suggested {
            "Suggested"
        } else {
            ""
        };
        let subtitle = match (row.subtitle.is_empty(), source.is_empty()) {
            (_, true) => row.subtitle.clone(),
            (true, _) => source.to_owned(),
            _ => format!("{} · {source}", row.subtitle),
        };
        let bounds = self.queue_bounds.clone();
        let invoke = cx.entity().downgrade();
        let drag = QueueDrag {
            entry,
            epoch,
            title: row.title.clone(),
        };
        div()
            .id(SharedString::from(format!("queue-entry:{entry}")))
            .relative()
            .child(
                canvas(
                    move |b, _, _| {
                        bounds.borrow_mut().insert(entry, b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .test_support()
            .h(px(self.tokens.row))
            .w_full()
            .flex()
            .items_center()
            .when(!disabled, |d| {
                d.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .on_drop(cx.listener(move |s, drag: &QueueDrag, w, cx| {
                        if drag.epoch == s.account_epoch {
                            s.queue_focus.clone().focus(w, cx);
                            s.move_queue(drag.entry, entry, cx);
                        }
                    }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    s.queue_menu(entry, Some(e.position), w, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                TrackRow::element(
                    SharedString::from(format!("queue-track:{entry}")),
                    &row.title,
                    &subtitle,
                    &duration_text(row.duration_s),
                    image,
                    row.current,
                    self.queue_selected == index,
                    disabled,
                    false,
                    &self.tokens,
                )
                .focusable(false)
                .flex_1()
                .min_w_0()
                .when(
                    self.queue_selected == index && self.queue_focus.is_focused(w),
                    |b| b.border_color(self.tokens.focus),
                )
                .on_a11y_action(AccessibleAction::Click, move |_, w, cx| {
                    let _ = invoke.update(cx, |s, cx| {
                        s.queue_focus.clone().focus(w, cx);
                        s.queue_action(entry, "play", cx);
                    });
                })
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    s.queue_focus.clone().focus(w, cx);
                    if let Some(i) = s.queue_ids.iter().position(|id| *id == entry) {
                        s.queue_selected = i;
                    }
                    if event.is_keyboard() || event.click_count() == 2 {
                        s.queue_action(entry, "play", cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                IconButton::element(
                    SharedString::from(format!("queue-menu:{entry}")),
                    IconName::Ellipsis,
                    "Queue actions",
                )
                .tab_stop(false)
                .disabled(disabled)
                .on_click(cx.listener(move |s, _, w, cx| s.queue_menu(entry, None, w, cx))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::regressions::full_key;
    use super::{QueueRowView, UiCommand, UiUpdate, View};
    use gpui_kit::base::test_support::find;
    use gpui_kit::{Context, Modifiers, MouseButton, TestAppContext, point, px};
    fn rows(ids: &[u64]) -> Vec<QueueRowView> {
        ids.iter()
            .map(|_| QueueRowView {
                title: "Duplicate".into(),
                subtitle: "Artist".into(),
                duration_s: Some(200),
                thumbnail: None,
                current: false,
                suggested: false,
                dj: false,
            })
            .collect()
    }
    fn update(s: &mut View, ids: &[u64], cx: &mut Context<View>) {
        let gen_id = s.queue_generation + 1;
        s.queue_identity(s.account_epoch, gen_id, ids.to_vec());
        s.apply(
            UiUpdate::Queue {
                generation: gen_id,
                rows: rows(ids),
            },
            cx,
        );
    }
    #[test]
    fn summary_counts_duplicates_and_never_promises_an_unknown_duration() {
        assert_eq!(super::summary(&[]), "");
        let mut queue = rows(&[10, 20, 30]);
        assert_eq!(super::summary(&queue[..1]), "1 track · 3:20");
        assert_eq!(super::summary(&queue), "3 tracks · 10:00");
        queue[0].duration_s = Some(3500);
        assert_eq!(super::summary(&queue), "3 tracks · 1:05:00");
        queue[1].duration_s = None;
        assert_eq!(super::summary(&queue), "3 tracks · ≥ 1:01:40");
        queue[0].duration_s = Some(u32::MAX);
        assert_eq!(super::summary(&queue), "3 tracks");
        queue[0].duration_s = Some(0);
        assert_eq!(super::summary(&queue[..2]), "2 tracks");
    }

    #[gpui_kit::test]
    fn queue_summary_and_sources_follow_the_visible_generation(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut rows = rows(&[1, 2]);
                rows[0].dj = true;
                rows[1].subtitle.clear();
                rows[1].suggested = true;
                s.queue_open = true;
                s.queue_identity(s.account_epoch, 2, vec![1, 2]);
                s.apply(
                    UiUpdate::Queue {
                        generation: 2,
                        rows,
                    },
                    cx,
                );
                s.apply(
                    UiUpdate::Queue {
                        generation: 1,
                        rows: vec![],
                    },
                    cx,
                );
            })
        });
        cx.update(|w, cx| {
            let label = |id: &'static str| {
                find(w, &[], &id.into())
                    .unwrap()
                    .label()
                    .unwrap()
                    .to_owned()
            };
            assert_eq!(label("queue-summary"), "2 tracks · 6:40");
            assert_eq!(label("queue-track:1"), "Duplicate  Artist · Smart DJ");
            assert_eq!(label("queue-track:2"), "Duplicate  Suggested");
            v.update(cx, |s, cx| s.account_changed(s.account_epoch + 1, cx));
        });
        cx.update(|w, cx| {
            assert!(v.read(cx).queue_summary.is_empty());
            assert!(find(w, &[], &"queue-summary".into()).is_none());
        });
        assert!(cmd.pop().is_none());
    }

    #[gpui_kit::test]
    fn queue_page_keys_reveal_selection_without_playing(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &(0..150).collect::<Vec<_>>(), cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        full_key(cx, "pagedown");
        let step = cx.update(|_, cx| v.read(cx).queue_selected);
        assert!((2..149).contains(&step));
        for (key, expected) in [
            ("end", 149),
            ("pagedown", 149),
            ("pageup", 149 - step),
            ("home", 0),
            ("pageup", 0),
        ] {
            full_key(cx, key);
            cx.update(|w, cx| {
                assert_eq!(v.read(cx).queue_selected, expected);
                assert!(find(w, &[], &format!("queue-entry:{expected}").into()).is_some());
            });
        }
        assert!(cmd.pop().is_none());
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(0, 1)));
    }

    #[gpui_kit::test]
    fn move_to_end_reveals_only_the_confirmed_entry(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        let mut ids = (0..100).collect::<Vec<_>>();
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &ids, cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
                s.queue_action(0, "last", cx);
            })
        });
        assert_eq!(cmd.pop(), Some(UiCommand::QueueMove(0, 99, 1)));
        cx.update(|w, cx| {
            assert!(find(w, &[], &"queue-entry:99".into()).is_none());
            ids.rotate_left(1);
            v.update(cx, |s, cx| update(s, &ids, cx));
        });
        cx.update(|w, cx| {
            assert_eq!(v.read(cx).queue_selected, 99);
            assert!(find(w, &[], &"queue-entry:0".into()).is_some());
        });
        assert!(cmd.pop().is_none());
    }

    #[gpui_kit::test]
    fn queue_menu_moves_to_live_edges_by_identity(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        for (key_count, target) in [(3, 0), (4, 5)] {
            let generation = cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    update(s, &[10, 20, 30, 40, 50], cx);
                    s.queue_open = true;
                    s.queue_menu(30, None, w, cx);
                    update(s, &[10, 20, 40, 30, 50, 60], cx);
                    s.queue_generation
                })
            });
            for _ in 0..key_count {
                full_key(cx, "down");
            }
            full_key(cx, "enter");
            assert_eq!(cmd.pop(), Some(UiCommand::QueueMove(3, target, generation)));
            assert!(cmd.pop().is_none());
        }
    }

    // Ported from the round-2 auditor's two offscreen-selection probes.
    fn offscreen_reorder(cx: &mut TestAppContext, key: &str) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &(0..120).collect::<Vec<_>>(), cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_selected = 21;
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(20. * s.tokens.row + 7.)));
                cx.notify();
            })
        });
        cx.update(|w, _| assert!(find(w, &[], &"queue-entry:21".into()).is_some()));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids: Vec<_> = (0..120).collect();
                ids.swap(21, 90);
                update(s, &ids, cx);
            })
        });
        cx.update(|w, cx| {
            let s = v.read(cx);
            assert_eq!(s.queue_ids[s.queue_selected], 21);
            assert_eq!(s.queue_selected, 90);
            assert!(s.queue_focus.is_focused(w));
            assert_eq!(
                s.queue_scroll.0.borrow().base_handle.offset().y,
                -px(20. * s.tokens.row + 7.)
            );
            assert!(find(w, &[], &"queue-entry:21".into()).is_none());
        });
        full_key(cx, key);
        assert_menu_anchor(&v, cx, 21);
        assert!(cmd.pop().is_none());
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(90, 2)));
    }
    fn assert_menu_anchor(
        v: &gpui_kit::Entity<View>,
        cx: &mut gpui_kit::VisualTestContext,
        entry: u64,
    ) {
        cx.update(|w, cx| {
            let row = find(w, &[], &format!("queue-entry:{entry}").into())
                .unwrap()
                .bounds();
            let surface = find(w, &[], &"popup-surface".into()).unwrap().bounds();
            assert_eq!(
                v.read(cx).popup.as_ref().unwrap().read(cx).anchor,
                Some(row.bottom_left())
            );
            assert!(row.top() >= px(0.) && row.bottom() <= w.viewport_size().height);
            assert!(surface.left() >= px(0.) && surface.right() <= w.viewport_size().width);
            assert!(
                surface.top() >= px(0.) && surface.bottom() <= w.viewport_size().height + px(1.)
            );
        });
    }
    /// P114C-R7-001: a wheel delta and a queue update land before the next queue layout.
    fn wheel_during_queue_change(cx: &mut TestAppContext, wheel_first: bool) {
        use gpui_kit::{PlatformInput, ScrollDelta, ScrollEvent};
        let (v, cx, _, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &(0..120).collect::<Vec<_>>(), cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(20. * s.tokens.row + 7.)));
                cx.notify();
            })
        });
        let (row, position) = cx.update(|w, cx| {
            let s = v.read(cx);
            assert_eq!(s.queue_anchor.as_ref().unwrap().entry, 20);
            let entry = find(w, &[], &"queue-entry:20".into()).unwrap();
            (s.tokens.row, entry.bounds().center())
        });
        cx.update(|w, cx| {
            let wheel = PlatformInput::Scroll(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), -px(3. * row))),
                ..Default::default()
            });
            // Entry 1000 is inserted first, so entry 20 moves to index 21.
            let ids: Vec<u64> = std::iter::once(1000).chain(0..120).collect();
            if wheel_first {
                w.dispatch_event(wheel, cx);
                v.update(cx, |s, cx| update(s, &ids, cx));
            } else {
                v.update(cx, |s, cx| update(s, &ids, cx));
                w.dispatch_event(wheel, cx);
            }
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.update(|_, cx| {
            let y = v.read(cx).queue_scroll.0.borrow().base_handle.offset().y;
            let expected = -(24. * row + 7.);
            assert!(
                (f32::from(y) - expected).abs() < 0.01,
                "wheel_first={wheel_first}: offset {y:?}, expected {expected} (entry 20 + 3 rows)"
            );
        });
    }
    #[gpui_kit::test]
    fn p116e_wheel_before_queue_update_is_kept(cx: &mut TestAppContext) {
        wheel_during_queue_change(cx, true);
    }
    #[gpui_kit::test]
    fn p116e_wheel_after_queue_update_is_kept(cx: &mut TestAppContext) {
        wheel_during_queue_change(cx, false);
    }
    #[gpui_kit::test]
    fn r2_offscreen_menu_after_reorder(cx: &mut TestAppContext) {
        offscreen_reorder(cx, "menu");
    }
    #[gpui_kit::test]
    fn r2_offscreen_shift_f10_after_reorder(cx: &mut TestAppContext) {
        offscreen_reorder(cx, "shift-f10");
    }

    #[gpui_kit::test]
    fn r2_keyboard_menu_after_wheel_scroll(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &(0..120).collect::<Vec<_>>(), cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        for key in ["menu", "shift-f10"] {
            let position = cx.update(|w, _| {
                find(w, &[], &"queue-entry:0".into())
                    .unwrap()
                    .bounds()
                    .center()
            });
            cx.simulate_event(gpui_kit::ScrollEvent {
                position,
                delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), -px(2500.))),
                ..Default::default()
            });
            cx.update(|w, cx| {
                assert!(find(w, &[], &"queue-entry:0".into()).is_none());
                assert_eq!(v.read(cx).queue_selected, 0);
            });
            full_key(cx, key);
            assert_menu_anchor(&v, cx, 0);
            full_key(cx, "escape");
        }
    }

    #[gpui_kit::test]
    fn r2_dismissed_menu_stays_closed_after_removed_epoch_closed_focus_and_superseded_targets(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{KeyDownEvent, Keystroke};
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        for cancel in ["remove", "epoch", "close", "focus", "selection", "menu"] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.popup = None;
                    s.account_blocked = false;
                    update(s, &(0..120).collect::<Vec<_>>(), cx);
                    s.queue_open = true;
                    s.queue_selected = 90;
                    s.queue_focus.focus(w, cx);
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.queue_key(
                        &KeyDownEvent {
                            keystroke: Keystroke::parse("menu").unwrap(),
                            is_held: false,
                            prefer_character_input: false,
                        },
                        w,
                        cx,
                    );
                    assert!(s.popup.is_some(), "menu opens synchronously");

                    // The synchronous menu is already open; dismiss it before superseding input.
                    s.popup = None;
                    match cancel {
                        "remove" => {
                            update(s, &(0..120).filter(|i| *i != 90).collect::<Vec<_>>(), cx)
                        }
                        "epoch" => s.account_changed(s.account_epoch + 1, cx),
                        "close" => s.apply(UiUpdate::QueueOpen(false), cx),
                        "focus" => s.content_focus.focus(w, cx),
                        "selection" => s.queue_selected = 91,
                        "menu" => s.popup(
                            "Superseding",
                            &["Cancel"],
                            false,
                            vec![],
                            s.content_focus.clone(),
                            w,
                            cx,
                        ),
                        _ => unreachable!(),
                    }
                })
            });
            cx.update(|_, cx| {
                let s = v.read(cx);
                assert_eq!(s.popup.is_some(), cancel == "menu", "{cancel}");
            });
        }
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn duplicates_keyboard_reorder_remove_and_menu_follow_entry(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &[10, 20, 30], cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        full_key(cx, "down");
        full_key(cx, "alt-up");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueMove(1, 0, 1)));
        assert!(cmd.pop().is_none());
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &[20, 10, 30], cx);
                assert_eq!(s.queue_selected, 0);
                assert!(s.queue_focus.is_focused(w));
                assert!(s.status.contains("position 1"));
            })
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(0, 2)));
        full_key(cx, "delete");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueRemove(0, 2)));
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &[10, 30], cx);
                assert_eq!(s.queue_ids[s.queue_selected], 10);
                assert!(s.queue_focus.is_focused(w));
                s.queue_menu(30, None, w, cx);
                update(s, &[30, 10], cx);
            })
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(0, 4)));
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn queue_drag_uses_entry_identity_and_retains_focus(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                update(s, &[10, 20, 30], cx);
                s.queue_open = true;
            })
        });
        let (from, to) = cx.update(|w, _| {
            (
                find(w, &[], &"queue-entry:10".into())
                    .unwrap()
                    .bounds()
                    .center(),
                find(w, &[], &"queue-entry:30".into())
                    .unwrap()
                    .bounds()
                    .center(),
            )
        });
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(
            from + point(px(0.), px(12.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert_eq!(cmd.pop(), Some(UiCommand::QueueMove(0, 2, 1)));
        assert!(cmd.pop().is_none());
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &[20, 30, 10], cx);
                assert_eq!(s.queue_selected, 2);
                assert!(s.queue_focus.is_focused(w));
            })
        });
    }
    #[gpui_kit::test]
    fn queue_refresh_keeps_fractional_anchor_and_rejects_stale_identity(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = super::super::regressions::setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                update(s, &(0..100).collect::<Vec<_>>(), cx);
                s.queue_open = true;
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(20. * s.tokens.row + 7.)));
                s.queue_selected = 21;
                cx.notify();
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut changed = s.queue_ids.clone();
                changed.swap(20, 25);
                changed.swap(21, 26);
                update(s, &changed, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                assert_eq!(s.queue_selected, 26);
                assert_eq!(
                    s.queue_scroll.0.borrow().base_handle.offset().y,
                    -px(25. * s.tokens.row + 7.)
                );
                assert_eq!(
                    s.queue_bounds.borrow()[&20].top()
                        - s.queue_scroll.0.borrow().base_handle.bounds().top(),
                    -px(7.)
                );
                s.queue_identity(99, 3, vec![999]);
                assert!(s.queue_pending_ids.is_none());
                s.queue_identity(0, 1, vec![999]);
                assert!(s.queue_pending_ids.is_none());
                s.account_changed(1, cx);
                assert!(s.queue_ids.is_empty());
                assert!(s.queue_anchor.is_none());
            })
        });
    }
    #[gpui_kit::test]
    fn now_queue_access_retains_panel_and_clear_command(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, &[10, 20], cx);
                s.queue_open = true;
                s.open_now(w, cx);
            })
        });
        let bounds = cx.update(|w, _| find(w, &[], &"now-queue".into()).unwrap().bounds());
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.update(|_, cx| {
            assert!(!v.read(cx).now_open);
            assert!(v.read(cx).queue_open);
        });
        let bounds = cx.update(|w, _| find(w, &[], &"queue-clear".into()).unwrap().bounds());
        cx.simulate_click(bounds.center(), Modifiers::default());
        assert_eq!(cmd.pop(), Some(UiCommand::QueueClear));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                update(s, &[], cx);
                s.now.queue_undo = Some(8);
                cx.notify();
            })
        });
        super::super::settings::tests::click(cx, "queue-undo");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::UndoQueueEdit { epoch: 0, token: 8 })
        );
        assert!(cmd.pop().is_none());
    }

    #[gpui_kit::test]
    fn player_updates_mirror_modes_and_never_emit_seek_or_volume(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        super::super::settings::tests::click(cx, "player-options");
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                assert_eq!(s.now.volume, 1.);
                let mut now = s.now.clone();
                now.shuffle = true;
                now.volume = 3.;
                now.has_track = true;
                now.position = 42.;
                s.apply(UiUpdate::Now(now), cx);
                s.apply(
                    UiUpdate::Position {
                        position: 44.,
                        elapsed: "0:44".into(),
                    },
                    cx,
                );
            })
        });
        cx.update(|w, _| {
            let node = |id: &'static str, i: usize| find(w, &[], &(id, i).into()).unwrap();
            // Shuffle on with the default style selects that style; repeat stays Off.
            assert_eq!(node("options-shuffle", 0).checked(), Some(false));
            assert_eq!(node("options-shuffle", 2).checked(), Some(true), "Balanced");
            assert_eq!(node("options-shuffle", 0).label(), Some("Shuffle: Off"));
            assert_eq!(node("options-repeat", 0).checked(), Some(true));
            assert_eq!(node("options-repeat", 1).checked(), Some(false));
            assert_eq!(node("options-repeat", 0).label(), Some("Repeat: Off"));
        });
        assert!(cmd.pop().is_none());
    }
}

#[cfg(test)]
mod independent_audit_probes {
    use super::{Context, KeyDownEvent, QueueRowView, UiUpdate, View};
    use gpui_kit::{Keystroke, TestAppContext, point, px};
    fn update(s: &mut View, ids: Vec<u64>, cx: &mut Context<View>) {
        let generation = s.queue_generation + 1;
        let rows = ids
            .iter()
            .map(|id| QueueRowView {
                title: format!("Audit entry {id}"),
                subtitle: String::new(),
                duration_s: None,
                thumbnail: None,
                current: false,
                suggested: false,
                dj: false,
            })
            .collect();
        s.queue_identity(s.account_epoch, generation, ids);
        s.apply(UiUpdate::Queue { generation, rows }, cx);
    }
    #[gpui_kit::test]
    fn audit_pending_numeric_scroll_must_follow_identity_on_reorder(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..120).collect(), cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(20. * s.tokens.row + 7.)));
                s.queue_selected = 21;
                cx.notify();
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.queue_key(
                    &KeyDownEvent {
                        keystroke: Keystroke::parse("down").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    },
                    w,
                    cx,
                );
                assert_eq!(s.queue_selected, 22);
                let mut ids: Vec<_> = (0..120).collect();
                ids.swap(20, 90);
                ids.swap(22, 91);
                update(s, ids, cx);
                assert_eq!(s.queue_selected, 91);
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            let offset = s.queue_scroll.0.borrow().base_handle.offset().y;
            eprintln!(
                "AUDIT selected_entry={} selected_index={} actual_offset={} expected_offset={}",
                s.queue_ids[s.queue_selected],
                s.queue_selected,
                f32::from(offset),
                -(90. * s.tokens.row + 7.)
            );
            assert_eq!(
                offset,
                -px(90. * s.tokens.row + 7.),
                "queued pre-refresh numeric scroll must not override the retained identity anchor"
            );
        });
    }
    #[gpui_kit::test]
    fn audit_queue_menu_uses_established_anchor_contract(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, vec![10, 20], cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
                cx.notify();
            })
        });
        let bounds = cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &"queue-menu:20".into())
                .unwrap()
                .bounds()
        });
        cx.simulate_click(bounds.center(), gpui_kit::Modifiers::default());
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(
                s.popup.as_ref().unwrap().read(cx).anchor.is_some(),
                "queue menus must retain the row/pointer anchor contract"
            );
        });
    }
    #[gpui_kit::test]
    fn pending_scroll_removed_target_cannot_override_retained_anchor(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..120).collect(), cx);
                s.queue_open = true;
                s.queue_focus.focus(w, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(20. * s.tokens.row + 7.)));
                s.queue_selected = 21;
                cx.notify();
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.queue_key(
                    &KeyDownEvent {
                        keystroke: Keystroke::parse("down").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    },
                    w,
                    cx,
                );
                assert_eq!(s.queue_selected, 22);
                let mut ids: Vec<_> = (0..120).collect();
                ids.swap(20, 90);
                ids.swap(22, 91);
                ids.retain(|id| *id != 22);
                update(s, ids, cx);
                assert_eq!(s.queue_selected, 22);
                assert_eq!(s.queue_ids[s.queue_selected], 91);
                assert!(s.queue_scroll.0.borrow().deferred_scroll_to_item.is_none());
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            let offset = s.queue_scroll.0.borrow().base_handle.offset().y;
            eprintln!(
                "AUDIT selected_entry={} selected_index={} actual_offset={} expected_offset={}",
                s.queue_ids[s.queue_selected],
                s.queue_selected,
                f32::from(offset),
                -(90. * s.tokens.row + 7.)
            );
            assert_eq!(
                offset,
                -px(90. * s.tokens.row + 7.),
                "queued pre-refresh numeric scroll must not override the retained identity anchor"
            );
        });
    }

    #[gpui_kit::test]
    fn queue_pointer_and_keyboard_menus_use_row_context_and_snap(cx: &mut TestAppContext) {
        use super::super::regressions::full_key;
        use gpui_kit::{Modifiers, MouseButton, base::test_support::find};
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, vec![10, 20], cx);
                s.queue_open = true;
                s.queue_selected = 1;
                s.queue_focus.focus(w, cx);
            })
        });
        for key in ["menu", "shift-f10"] {
            let row = cx.update(|w, _| find(w, &[], &"queue-entry:20".into()).unwrap().bounds());
            full_key(cx, key);
            cx.update(|w, cx| {
                let s = v.read(cx);
                assert_eq!(
                    s.popup.as_ref().unwrap().read(cx).anchor,
                    Some(row.bottom_left())
                );
                let surface = find(w, &[], &"popup-surface".into()).unwrap().bounds();
                assert!((f32::from(surface.top() - row.bottom())).abs() <= 1.);
                assert!(surface.left() >= px(0.) && surface.right() <= w.viewport_size().width);
            });
            full_key(cx, "escape");
        }
        let pos = cx.update(|w, _| {
            find(w, &[], &"queue-entry:20".into())
                .unwrap()
                .bounds()
                .center()
        });
        cx.simulate_mouse_down(pos, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(pos, MouseButton::Right, Modifiers::default());
        cx.update(|w, cx| {
            assert_eq!(
                v.read(cx).popup.as_ref().unwrap().read(cx).anchor,
                Some(pos)
            );
            let surface = find(w, &[], &"popup-surface".into()).unwrap().bounds();
            assert!((f32::from(surface.top() - pos.y)).abs() <= 1.);
            assert!(surface.left() >= px(0.) && surface.right() <= w.viewport_size().width);
        });
        while cmd.pop().is_some() {}
        // A menu already open for a removed duplicate must not act on its replacement.
        cx.update(|_, cx| v.update(cx, |s, cx| update(s, vec![10, 30], cx)));
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), None);
    }
}

#[cfg(test)]
mod r3_adversarial {
    use super::super::regressions::full_key;
    use super::{Context, KeyDownEvent, QueueRowView, UiCommand, UiUpdate, View};
    use gpui_kit::{Keystroke, TestAppContext, base::test_support::find, point, px};
    fn update(s: &mut View, ids: Vec<u64>, cx: &mut Context<View>) {
        let generation = s.queue_generation + 1;
        let rows = ids
            .iter()
            .map(|_| QueueRowView {
                title: "Identical song".into(),
                subtitle: String::new(),
                duration_s: None,
                thumbnail: None,
                current: false,
                suggested: false,
                dj: false,
            })
            .collect();
        s.queue_identity(s.account_epoch, generation, ids);
        s.apply(UiUpdate::Queue { generation, rows }, cx);
    }
    fn request(s: &mut View, key: &'static str, w: &mut gpui_kit::Window, cx: &mut Context<View>) {
        s.queue_key(
            &KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            },
            w,
            cx,
        );
        assert!(s.popup.is_some(), "menu opens synchronously");
    }
    fn assert_anchor(v: &gpui_kit::Entity<View>, cx: &mut gpui_kit::VisualTestContext, entry: u64) {
        cx.update(|w, cx| {
            let s = v.read(cx);
            let row = find(w, &[], &format!("queue-entry:{entry}").into())
                .unwrap()
                .bounds();
            let surface = find(w, &[], &"popup-surface".into()).unwrap().bounds();
            assert_eq!(
                s.popup.as_ref().unwrap().read(cx).anchor,
                Some(row.bottom_left())
            );
            assert!(row.top() >= px(0.) && row.bottom() <= w.viewport_size().height);
            assert!(
                surface.top() >= px(0.) && surface.bottom() <= w.viewport_size().height + px(1.)
            );
            assert!(surface.left() >= px(0.) && surface.right() <= w.viewport_size().width);
            eprintln!(
                "R3 entry={entry} index={} generation={} row={row:?} popup={surface:?}",
                s.queue_selected, s.queue_generation
            );
        });
    }
    fn offscreen_variant(cx: &mut TestAppContext, key: &str) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..137).collect(), cx);
                s.queue_open = true;
                s.queue_focus.clone().focus(w, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_selected = 18;
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(17. * s.tokens.row + 11.)));
                cx.notify();
            })
        });
        cx.update(|w, _| assert!(find(w, &[], &"queue-entry:18".into()).is_some()));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids: Vec<_> = (0..137).collect();
                ids.swap(18, 111);
                update(s, ids, cx);
            })
        });
        cx.update(|w, cx| {
            let s = v.read(cx);
            assert_eq!(s.queue_selected, 111);
            assert!(s.queue_focus.is_focused(w));
            assert_eq!(
                s.queue_scroll.0.borrow().base_handle.offset().y,
                -px(17. * s.tokens.row + 11.)
            );
            assert!(find(w, &[], &"queue-entry:18".into()).is_none());
        });
        full_key(cx, key);
        assert_anchor(&v, cx, 18);
        assert!(cmd.pop().is_none());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids = s.queue_ids.clone();
                ids.swap(111, 6);
                update(s, ids, cx);
            })
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(6, 3)));
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn offscreen_menu_variant(cx: &mut TestAppContext) {
        offscreen_variant(cx, "menu")
    }
    #[gpui_kit::test]
    fn offscreen_shift_f10_variant(cx: &mut TestAppContext) {
        offscreen_variant(cx, "shift-f10")
    }
    #[gpui_kit::test]
    fn two_reorders_after_immediate_open_reveal_same_entry(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..137).collect(), cx);
                s.queue_open = true;
                s.queue_focus.clone().focus(w, cx);
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.queue_selected = 111;
                request(s, "menu", w, cx);
                let mut ids = s.queue_ids.clone();
                ids.swap(111, 80);
                update(s, ids.clone(), cx);
                ids.swap(80, 55);
                update(s, ids, cx);
                assert!(s.popup.is_some());
            })
        });
        assert_anchor(&v, cx, 111);
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(55, 3)));
        assert!(cmd.pop().is_none());
    }
    /// P114C-R7-002: the end-of-list clamp moves the row after a same-frame reorder.
    #[gpui_kit::test]
    fn p116e_keyboard_menu_follows_reorder_to_the_list_end(cx: &mut TestAppContext) {
        for (key, to) in [("menu", 136), ("shift-f10", 135), ("menu", 135)] {
            let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    update(s, (0..137).collect(), cx);
                    s.queue_open = true;
                    s.queue_focus.clone().focus(w, cx);
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.queue_selected = 40;
                    request(s, key, w, cx);
                    let mut ids = s.queue_ids.clone();
                    ids.swap(40, to);
                    update(s, ids, cx);
                })
            });
            eprintln!("R7-002 key={key} to={to}");
            assert_anchor(&v, cx, 40);
            full_key(cx, "enter");
            assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(to, 2)));
            assert!(cmd.pop().is_none());
        }
    }
    #[gpui_kit::test]
    fn dismissed_menus_cannot_retarget_duplicate(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        for cancel in [
            "replace",
            "epoch",
            "close",
            "selection",
            "popup",
            "failure",
            "focus-back",
        ] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.failed = None;
                    s.popup = None;
                    s.account_blocked = false;
                    update(s, (0..137).collect(), cx);
                    s.queue_open = true;
                    s.queue_selected = 111;
                    s.queue_focus.clone().focus(w, cx);
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    request(s, "shift-f10", w, cx);
                    // The synchronous menu is already open; dismiss it before superseding input.
                    s.popup = None;
                    match cancel {
                        "replace" => {
                            let mut ids = s.queue_ids.clone();
                            ids[111] = 999;
                            update(s, ids, cx);
                        }
                        "epoch" => s.account_changed(s.account_epoch + 1, cx),
                        "close" => {
                            s.apply(UiUpdate::QueueOpen(false), cx);
                            s.apply(UiUpdate::QueueOpen(true), cx);
                        }
                        "focus-back" => {
                            s.content_focus.clone().focus(w, cx);
                            s.queue_focus.clone().focus(w, cx);
                        }
                        "selection" => s.queue_selected = 112,
                        "popup" => s.popup(
                            "Superseding",
                            &["Cancel"],
                            false,
                            vec![],
                            s.content_focus.clone(),
                            w,
                            cx,
                        ),
                        "failure" => s.transport_error("audit failure".into(), cx),
                        _ => unreachable!(),
                    }
                })
            });
            cx.update(|_, cx| {
                let s = v.read(cx);
                assert_eq!(s.popup.is_some(), cancel == "popup", "{cancel}");
            });
            assert!(cmd.pop().is_none(), "{cancel}");
        }
    }
    #[gpui_kit::test]
    fn newest_keyboard_request_wins(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..137).collect(), cx);
                s.queue_open = true;
                s.queue_focus.clone().focus(w, cx);
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.queue_selected = 111;
                request(s, "menu", w, cx);
                s.popup = None;
                s.queue_focus.focus(w, cx);
                s.queue_selected = 112;
                request(s, "shift-f10", w, cx);
            })
        });
        assert_anchor(&v, cx, 112);
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::QueueJump(112, 1)));
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn tab_roundtrip_before_menu_layout_must_cancel_open(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..137).collect(), cx);
                s.queue_open = true;
                s.queue_selected = 111;
                s.queue_focus.clone().focus(w, cx);
            })
        });
        cx.update(|w, cx| {
            let menu = Keystroke::parse("menu").unwrap();
            w.dispatch_event(
                gpui_kit::PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: menu.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            w.dispatch_event(
                gpui_kit::PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke: menu }),
                cx,
            );
            assert!(v.read(cx).popup.is_some(), "menu opens synchronously");
            v.update(cx, |s, _| s.popup = None);
            v.read(cx).queue_focus.clone().focus(w, cx);
            // Complete Tab/Shift+Tab pairs, dispatched before the next frame.
            for key in ["tab", "shift-tab"] {
                let keystroke = Keystroke::parse(key).unwrap();
                w.dispatch_event(
                    gpui_kit::PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui_kit::PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }),
                    cx,
                );
                assert_eq!(v.read(cx).queue_focus.is_focused(w), key == "shift-tab");
            }
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(
                s.popup.is_none(),
                "focus left and returned before layout; dismissed menu must remain closed"
            );
        });
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn queued_full_key_navigation_roundtrip_must_cancel_open(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = super::super::regressions::setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                update(s, (0..137).collect(), cx);
                s.queue_open = true;
                s.queue_selected = 111;
                s.queue_focus.clone().focus(w, cx);
            })
        });
        cx.update(|w, cx| {
            for key in ["menu", "down", "up"] {
                if key == "down" {
                    assert!(v.read(cx).popup.is_some());
                    v.update(cx, |s, _| s.popup = None);
                    v.read(cx).queue_focus.clone().focus(w, cx);
                }
                let keystroke = Keystroke::parse(key).unwrap();
                w.dispatch_event(
                    gpui_kit::PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui_kit::PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }),
                    cx,
                );
            }
            let s = v.read(cx);
            assert_eq!(s.queue_selected, 111);
            assert!(s.popup.is_none());
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(
                s.popup.is_none(),
                "selection changed after dismissal; menu must stay closed"
            );
        });
        assert!(cmd.pop().is_none());
    }
}

#[cfg(test)]
mod r5_fractional_queue_controls {
    //! P114C-R5-001: queue scroll reconciliation must use the device-snapped row height.
    use super::super::regressions::{full_key, setup};
    use super::*;
    use core::prelude::v1::test;
    fn queue(s: &mut View, ids: Vec<u64>, cx: &mut Context<View>) {
        let generation = s.queue_generation + 1;
        let rows = ids
            .iter()
            .map(|_| QueueRowView {
                title: "scaled duplicate".into(),
                subtitle: String::new(),
                duration_s: None,
                thumbnail: None,
                current: false,
                suggested: false,
                dj: false,
            })
            .collect();
        s.queue_identity(s.account_epoch, generation, ids);
        s.apply(UiUpdate::Queue { generation, rows }, cx);
    }
    fn check(cx: &mut TestAppContext, scale: f32, density: ytm_app_runtime::settings::Density) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            w.set_scale_factor(scale);
            v.update(cx, |s, cx| {
                let appearance = AppearanceSettings {
                    text_scale: 110,
                    density,
                    ..Default::default()
                };
                s.apply(UiUpdate::Appearance((&appearance).into()), cx);
                queue(s, (0..4097).collect(), cx);
                s.queue_open = true;
                s.queue_selected = 3000;
                s.queue_focus.focus(w, cx);
                cx.notify();
            });
        });
        full_key(cx, "menu");
        full_key(cx, "escape");
        let before = cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(s.popup.is_none());
            let b = s.queue_bounds.borrow()[&3000];
            let viewport = s.queue_scroll.0.borrow().base_handle.bounds();
            assert!(
                (b.top() - viewport.top()).abs() < px(0.01),
                "control real entry3000 at viewport top: {b:?} {viewport:?}"
            );
            eprintln!(
                "R5 scale anchor before: logical_row={} real_row={} offset={:?} row3000={b:?}",
                s.tokens.row,
                b.size.height,
                s.queue_scroll.0.borrow().base_handle.offset()
            );
            b.top() - viewport.top()
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids = s.queue_ids.clone();
                ids.swap(3000, 100);
                queue(s, ids, cx);
                cx.notify();
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            let actual = s.queue_bounds.borrow().get(&3000).copied();
            eprintln!(
                "R5 scale anchor after: retained={actual:?} offset={:?} mounted={:?}",
                s.queue_scroll.0.borrow().base_handle.offset(),
                s.queue_bounds.borrow().keys().collect::<Vec<_>>()
            );
            assert!(
                actual.is_some(),
                "real first-visible entry3000 must remain mounted after moving to100"
            );
            assert!(
                (actual.unwrap().top()
                    - s.queue_scroll.0.borrow().base_handle.bounds().top()
                    - before)
                    .abs()
                    < px(0.02)
            );
        });
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn r5_control_unscaled_compact(cx: &mut TestAppContext) {
        check(cx, 1., ytm_app_runtime::settings::Density::Compact)
    }
    #[gpui_kit::test]
    fn r5_control_scaled_comfortable(cx: &mut TestAppContext) {
        check(cx, 1.75, ytm_app_runtime::settings::Density::Comfortable)
    }
    #[gpui_kit::test]
    fn r5_repeat_scaled_compact(cx: &mut TestAppContext) {
        check(cx, 1.75, ytm_app_runtime::settings::Density::Compact)
    }
}

#[cfg(test)]
mod r6_scroll {
    use super::super::regressions::{full_key, setup};
    use super::*;
    use core::prelude::v1::test;
    use ytm_app_runtime::settings::Density;

    fn queue(s: &mut View, ids: Vec<u64>, cx: &mut Context<View>) {
        let generation = s.queue_generation + 1;
        let rows = ids
            .iter()
            .map(|_| QueueRowView {
                title: "independent duplicate".into(),
                subtitle: String::new(),
                duration_s: None,
                thumbnail: None,
                current: false,
                suggested: false,
                dj: false,
            })
            .collect();
        s.queue_identity(s.account_epoch, generation, ids);
        s.apply(UiUpdate::Queue { generation, rows }, cx);
    }
    fn pair(w: &mut Window, cx: &mut App, key: &'static str) {
        let k = Keystroke::parse(key).unwrap();
        w.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: k.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: k }), cx);
    }
    fn configure(
        v: &Entity<View>,
        cx: &mut VisualTestContext,
        scale: f32,
        text_scale: u16,
        density: Density,
        count: usize,
        target: usize,
    ) {
        cx.update(|w, cx| {
            w.set_scale_factor(scale);
            v.update(cx, |s, cx| {
                s.popup = None;
                let a = AppearanceSettings {
                    text_scale,
                    density,
                    ..Default::default()
                };
                s.apply(UiUpdate::Appearance((&a).into()), cx);
                queue(s, (0..count as u64).collect(), cx);
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), px(0.)));
                s.queue_open = true;
                s.queue_selected = target;
                s.queue_focus.focus(w, cx);
                cx.notify();
            });
        });
    }
    fn case(
        v: &Entity<View>,
        cx: &mut VisualTestContext,
        target: usize,
        phase: f32,
        tolerance: f32,
    ) -> Option<String> {
        // Observe actual row height, independently of the candidate's helper.
        full_key(cx, "menu");
        full_key(cx, "escape");
        let height = cx.update(|_, cx| {
            f32::from(
                v.read(cx).queue_bounds.borrow()[&(target as u64)]
                    .size
                    .height,
            )
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), -px(height * target as f32 + phase)));
                cx.notify();
            })
        });
        let (entry, before, offset) = cx.update(|_, cx| {
            let s = v.read(cx);
            let viewport = s.queue_scroll.0.borrow().base_handle.bounds();
            let (entry, b) = s
                .queue_bounds
                .borrow()
                .iter()
                .filter(|(_, b)| {
                    b.bottom() > viewport.top() + px(0.001) && b.top() <= viewport.top() + px(0.001)
                })
                .map(|(&id, &b)| (id, b))
                .min_by(|a, b| a.1.top().partial_cmp(&b.1.top()).unwrap())
                .unwrap();
            (
                entry,
                f32::from(b.top() - viewport.top()),
                s.queue_scroll.0.borrow().base_handle.offset(),
            )
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids = s.queue_ids.clone();
                let old = ids.iter().position(|i| *i == entry).unwrap();
                ids.swap(old, 100);
                queue(s, ids, cx);
                cx.notify();
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            let actual = s.queue_bounds.borrow().get(&entry).copied();
            let after = actual.map(|b| f32::from(b.top() - s.queue_scroll.0.borrow().base_handle.bounds().top()));
            if after.is_none_or(|a| (a-before).abs() > tolerance) {
                Some(format!("entry={entry} requested_entry={target} height={height} phase={phase} offset={offset:?} before={before} after={after:?} new_offset={:?}",
                             s.queue_scroll.0.borrow().base_handle.offset()))
            } else { None }
        })
    }
    #[gpui_kit::test]
    fn r6_subpixel_visible_preceding_row(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        configure(&v, cx, 1., 100, Density::Comfortable, 4097, 3000);
        let failure = case(&v, cx, 3000, 47.7, 0.02);
        eprintln!("R6 subpixel preceding-row result: {failure:?}");
        assert!(cmd.pop().is_none());
        assert!(
            failure.is_none(),
            "actual rendered first row must retain identity: {failure:?}"
        );
    }
    #[gpui_kit::test]
    fn r6_fractional_past_top_control(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        configure(&v, cx, 1., 100, Density::Comfortable, 4097, 3000);
        assert!(case(&v, cx, 3000, 0.3, 0.02).is_none());
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn r6_long_one_physical_pixel_visible_row(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        configure(&v, cx, 1.75, 90, Density::Compact, 25001, 22000);
        let failure = case(&v, cx, 22000, 39.7, 0.02);
        eprintln!("R6 ONE PHYSICAL PIXEL: {failure:?}");
        assert!(cmd.pop().is_none());
        assert!(
            failure.is_none(),
            "one-physical-pixel-visible entry22000 must follow reorder to100: {failure:?}"
        );
    }
    #[gpui_kit::test]
    fn r6_fractional_long_scroll_matrix(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let mut checked = 0;
        let mut failures = Vec::new();
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for text in [90, 100, 110, 120] {
                for density in [Density::Compact, Density::Comfortable] {
                    for (count, target) in
                        [(1000, 800), (4097, 3000), (25001, 22000), (100000, 90000)]
                    {
                        configure(&v, cx, scale, text, density, count, target);
                        let height = cx.update(|_, cx| {
                            f32::from(
                                v.read(cx)
                                    .queue_bounds
                                    .borrow()
                                    .values()
                                    .next()
                                    .unwrap()
                                    .size
                                    .height,
                            )
                        });
                        for phase in [0., 0.3, 7., height - 0.3, height - 0.1] {
                            configure(&v, cx, scale, text, density, count, target);
                            if let Some(f) = case(
                                &v,
                                cx,
                                target,
                                phase,
                                if target > 10000 { 0.25 } else { 0.02 },
                            ) {
                                failures.push(format!(
                                    "scale={scale} text={text} density={density:?} {f}"
                                ));
                            }
                            checked += 1;
                        }
                    }
                }
            }
        }
        eprintln!("R6 MATRIX checked={checked} failed={}", failures.len());
        for f in &failures {
            eprintln!("R6 MATRIX FAIL {f}");
        }
        assert!(cmd.pop().is_none());
        assert!(
            failures.is_empty(),
            "scroll identity failures: {} / {checked}",
            failures.len()
        );
    }
    fn dpi(cx: &mut TestAppContext, old: f32, new: f32, menu: bool) {
        let (v, cx, cmd, _rt) = setup(cx);
        configure(&v, cx, old, 110, Density::Compact, 4097, 3000);
        full_key(cx, "menu");
        full_key(cx, "escape");
        let before = cx.update(|_, cx| {
            let s = v.read(cx);
            let b = s.queue_bounds.borrow()[&3000];
            f32::from(b.top() - s.queue_scroll.0.borrow().base_handle.bounds().top())
        });
        cx.update(|w, cx| {
            w.set_scale_factor(new);
            assert_eq!(
                v.read(cx).queue_anchor.as_ref().unwrap().scale,
                old,
                "control: no render between scale change and update"
            );
            if menu {
                pair(w, cx, "menu");
                assert!(v.read(cx).popup.is_some());
                pair(w, cx, "escape");
                assert!(v.read(cx).popup.is_none());
                assert_eq!(
                    v.read(cx).queue_anchor.as_ref().unwrap().scale,
                    new,
                    "key dispatcher redraws a dirty window before handling keys"
                );
            }
            v.update(cx, |s, cx| {
                let mut ids = s.queue_ids.clone();
                ids.swap(3000, 100);
                queue(s, ids, cx);
                cx.notify();
            });
        });
        let after = cx.update(|_, cx| {
            let s = v.read(cx);
            let b = s.queue_bounds.borrow().get(&3000).copied();
            eprintln!(
                "R6 DPI old={old} new={new} menu={menu} before={before} retained={b:?} offset={:?}",
                s.queue_scroll.0.borrow().base_handle.offset()
            );
            b.map(|b| f32::from(b.top() - s.queue_scroll.0.borrow().base_handle.bounds().top()))
        });
        assert!(cmd.pop().is_none());
        assert!(
            after.is_some_and(|a| (a - before).abs() < 0.02),
            "scale transition {old}->{new} menu={menu} loses scroll anchor: {after:?}"
        );
    }
    #[gpui_kit::test]
    fn r6_dpi_to_175_menu_before_render(cx: &mut TestAppContext) {
        dpi(cx, 1., 1.75, true)
    }
    #[gpui_kit::test]
    fn r6_dpi_to_100_menu_before_render(cx: &mut TestAppContext) {
        dpi(cx, 1.75, 1., true)
    }
    #[gpui_kit::test]
    fn r6_dpi_to_175_queue_before_render(cx: &mut TestAppContext) {
        dpi(cx, 1., 1.75, false)
    }
    #[gpui_kit::test]
    fn r6_dpi_to_100_queue_before_render(cx: &mut TestAppContext) {
        dpi(cx, 1.75, 1., false)
    }

    fn hidden(cx: &mut TestAppContext, old: f32, new: f32) {
        let (v, cx, cmd, _rt) = setup(cx);
        configure(&v, cx, old, 110, Density::Compact, 4097, 3000);
        full_key(cx, "menu");
        full_key(cx, "escape");
        cx.update(|_, cx| {
            let s = v.read(cx);
            let b = s.queue_bounds.borrow()[&3000];
            assert!(
                (b.top() - s.queue_scroll.0.borrow().base_handle.bounds().top()).abs() < px(0.02)
            );
        });
        cx.update(|w, cx| {
            w.set_scale_factor(new);
            v.update(cx, |s, cx| s.apply(UiUpdate::QueueOpen(false), cx));
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(!s.queue_open);
            assert_eq!(s.queue_anchor.as_ref().unwrap().scale, old);
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids = s.queue_ids.clone();
                ids.swap(3000, 100);
                queue(s, ids, cx);
            })
        });
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::QueueOpen(true), cx)));
        cx.update(|_, cx| {
            let s = v.read(cx);
            let actual = s.queue_bounds.borrow().get(&3000).copied();
            eprintln!(
                "R6 HIDDEN SCALE old={old} new={new} retained={actual:?} offset={:?} mounted={:?}",
                s.queue_scroll.0.borrow().base_handle.offset(),
                s.queue_bounds.borrow().keys().collect::<Vec<_>>()
            );
            assert!(
                actual.is_some(),
                "DPI render with queue hidden must not discard first-visible entry3000 on reorder"
            );
            assert!(
                (actual.unwrap().top() - s.queue_scroll.0.borrow().base_handle.bounds().top())
                    .abs()
                    < px(0.02)
            );
        });
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn r6_hidden_queue_dpi_to_175(cx: &mut TestAppContext) {
        hidden(cx, 1., 1.75)
    }
    #[gpui_kit::test]
    fn r6_hidden_queue_dpi_to_100(cx: &mut TestAppContext) {
        hidden(cx, 1.75, 1.)
    }

    #[gpui_kit::test]
    fn r6_first_queue_updates_before_any_render(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cmd, _) = Commands::new();
        let cmd = Arc::new(cmd);
        let (mail, _) = Mailbox::new();
        let mut built = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            w.set_scale_factor(1.75);
            let v = cx.new(|cx| {
                View::new(
                    cmd.clone(),
                    Arc::new(mail),
                    Arc::new(Images::new(HttpFetch::new(), None)),
                    rt.handle().clone(),
                    1.,
                    Default::default(),
                    w,
                    cx,
                )
            });
            v.update(cx, |s, cx| {
                assert!(s.queue_anchor.is_none());
                queue(s, (0..173).collect(), cx);
                s.queue_selected = 129;
                s.queue_scroll.scroll_to_item(129, ScrollStrategy::Nearest);
                let mut ids = s.queue_ids.clone();
                ids.swap(129, 60);
                queue(s, ids, cx);
                assert_eq!(s.queue_selected, 60);
                assert_eq!(
                    s.queue_scroll
                        .0
                        .borrow()
                        .deferred_scroll_to_item
                        .as_ref()
                        .unwrap()
                        .item_index,
                    60
                );
                s.queue_open = true;
                cx.notify();
            });
            built = Some(v.clone());
            gpui_kit::base::Root::new(v, w, cx)
        });
        let v = built.unwrap();
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert_eq!(s.queue_anchor.as_ref().unwrap().scale, 1.75);
            assert!(s.queue_bounds.borrow().contains_key(&129));
            assert_eq!(s.queue_ids[60], 129);
        });
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn r6_appearance_changes_keep_visible_fraction(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for hidden in [false, true] {
                configure(&v, cx, scale, 90, Density::Compact, 100000, 90000);
                full_key(cx, "menu");
                full_key(cx, "escape");
                cx.update(|_, cx| {
                    v.update(cx, |s, cx| {
                        let handle = &s.queue_scroll.0.borrow().base_handle;
                        let offset = handle.offset();
                        handle.set_offset(point(offset.x, offset.y - px(13.)));
                        cx.notify();
                    })
                });
                let (entry, fraction) = cx.update(|_, cx| {
                    let s = v.read(cx);
                    let viewport = s.queue_scroll.0.borrow().base_handle.bounds();
                    let bounds = s.queue_bounds.borrow();
                    let (&entry, b) = bounds
                        .iter()
                        .find(|(_, b)| b.top() <= viewport.top() && b.bottom() > viewport.top())
                        .unwrap();
                    (
                        entry,
                        (viewport.top().to_f64() - b.top().to_f64()) / b.size.height.to_f64(),
                    )
                });
                if hidden {
                    cx.update(|_, cx| {
                        v.update(cx, |s, cx| s.apply(UiUpdate::QueueOpen(false), cx))
                    });
                }
                cx.update(|_, cx| {
                    v.update(cx, |s, cx| {
                        let appearance = AppearanceSettings {
                            text_scale: 120,
                            density: Density::Comfortable,
                            ..Default::default()
                        };
                        s.apply(UiUpdate::Appearance((&appearance).into()), cx);
                        // Multiple updates before layout must keep mapping the same semantic anchor.
                        let mut ids = s.queue_ids.clone();
                        ids.swap(entry as usize, 300);
                        queue(s, ids, cx);
                        let mut ids = s.queue_ids.clone();
                        ids.swap(300, 100);
                        queue(s, ids, cx);
                    })
                });
                if hidden {
                    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::QueueOpen(true), cx)));
                }
                cx.update(|w, cx| {
                    let s = v.read(cx);
                    let b = s.queue_bounds.borrow()[&entry];
                    let actual = b.top() - s.queue_scroll.0.borrow().base_handle.bounds().top();
                    assert!(
                        (actual.to_f64() + fraction * b.size.height.to_f64()).abs()
                            <= 0.51 / f64::from(w.scale_factor())
                    );
                });
            }
        }
        assert!(cmd.pop().is_none());
    }

    #[gpui_kit::test]
    fn r6_removed_anchor_keeps_offset_and_explicit_scroll_wins(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        configure(&v, cx, 1.75, 110, Density::Compact, 4097, 3000);
        full_key(cx, "menu");
        full_key(cx, "escape");
        let offset = cx.update(|_, cx| v.read(cx).queue_scroll.0.borrow().base_handle.offset());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                queue(
                    s,
                    s.queue_ids
                        .iter()
                        .copied()
                        .filter(|id| *id != 3000)
                        .collect(),
                    cx,
                );
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert_eq!(s.queue_scroll.0.borrow().base_handle.offset(), offset);
            assert!(s.queue_bounds.borrow().contains_key(&3001));
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll.scroll_to_item(200, ScrollStrategy::Top);
                let mut ids = s.queue_ids.clone();
                ids.swap(200, 50);
                queue(s, ids, cx);
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(s.queue_bounds.borrow().contains_key(&200));
            assert_eq!(s.queue_anchor.as_ref().unwrap().entry, 200);
        });
        // A user scroll replaces the anchor on the next completed layout.
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.queue_scroll
                    .0
                    .borrow()
                    .base_handle
                    .set_offset(point(px(0.), px(-800.)));
                cx.notify();
            })
        });
        let entry = cx.update(|_, cx| v.read(cx).queue_anchor.as_ref().unwrap().entry);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut ids = s.queue_ids.clone();
                let index = ids.iter().position(|id| *id == entry).unwrap();
                ids.swap(index, 100);
                queue(s, ids, cx);
            })
        });
        cx.update(|_, cx| assert!(v.read(cx).queue_bounds.borrow().contains_key(&entry)));
        assert!(cmd.pop().is_none());
    }
}
