//! Keyboard menus position their owner and open synchronously; no pending open survives input.
use super::*;

pub(super) enum Target {
    Queue(u64),
    Page {
        key: String,
        visit: u64,
        cards: bool,
    },
    Suggestion {
        index: usize,
        generation: u64,
    },
}

// Match GPUI's authored-length snapping (device-pixel ties toward zero).
fn layout_pixels(value: f32, w: &Window) -> Pixels {
    px(snapped(value, w.scale_factor()))
}

/// Device-pixel-snapped logical length, matching what layout actually produces for `value`.
pub(super) fn snapped(value: f32, scale: f32) -> f32 {
    (value * scale - 0.5).ceil() / scale
}

impl View {
    /// Reveals queue row `index` at the top, within the end-of-list clamp, and returns
    /// the point under that row.
    fn queue_reveal_anchor(&self, index: usize, w: &Window) -> Option<Point<Pixels>> {
        let scroll = self.queue_scroll.0.borrow();
        let viewport = scroll.base_handle.bounds();
        if viewport.size.height <= px(0.) {
            return None;
        }
        let height = layout_pixels(self.tokens.row, w);
        let top = height * index;
        let offset = -top.min((height * self.queue_ids.len() - viewport.size.height).max(px(0.)));
        scroll.base_handle.set_offset(point(px(0.), offset));
        Some(point(
            viewport.left(),
            viewport.top() + top + offset + height,
        ))
    }

    /// P114C-R7-002: a same-frame reorder can move a keyboard-revealed entry into the
    /// end-of-list clamp. Re-anchor the menu to the entry's new row before painting.
    pub(super) fn reconcile_queue_reveal(&mut self, w: &Window, cx: &mut Context<Self>) {
        let Some((entry, popup)) = self.queue_reveal else {
            return;
        };
        let Some(open) = self.popup.clone().filter(|p| p.entity_id() == popup) else {
            self.queue_reveal = None;
            return;
        };
        if let Some(anchor) = self
            .queue_ids
            .iter()
            .position(|id| *id == entry)
            .and_then(|index| self.queue_reveal_anchor(index, w))
        {
            open.update(cx, |p, _| p.anchor = Some(anchor));
        }
    }

    pub(super) fn keyboard_page_menu(
        &mut self,
        cards: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = if cards {
            self.card_selected
        } else {
            self.selected
        };
        let Some(item) = (if cards { &self.cards } else { &self.items }).get(index) else {
            return;
        };
        let Some(page) = &self.page else { return };
        self.keyboard_menu(
            Target::Page {
                key: item.id.clone(),
                visit: page.visit,
                cards,
            },
            w,
            cx,
        );
    }

    pub(super) fn keyboard_menu(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        if self.failed.is_some() || self.popup.is_some() {
            return;
        }
        let anchor = match target {
            Target::Queue(entry) => {
                if !self.queue_open {
                    return;
                }
                let Some(index) = self.queue_ids.iter().position(|id| *id == entry) else {
                    return;
                };
                let Some(anchor) = self.queue_reveal_anchor(index, w) else {
                    return;
                };
                self.queue_anchor = None;
                self.queue_scroll.0.borrow_mut().deferred_scroll_to_item = None;
                // Keep the explicit reveal attached to its entry through pre-layout queue updates.
                self.queue_scroll
                    .scroll_to_item_strict(index, ScrollStrategy::Top);
                self.queue_menu(entry, Some(anchor), w, cx);
                self.queue_reveal = self.popup.as_ref().map(|p| (entry, p.entity_id()));
                anchor
            }
            Target::Page { key, visit, cards } => {
                let index = if cards {
                    self.card_selected
                } else {
                    self.selected
                };
                if !self.page.as_ref().is_some_and(|p| p.visit == visit)
                    || !(if cards { &self.cards } else { &self.items })
                        .get(index)
                        .is_some_and(|i| i.id == key)
                {
                    return;
                }
                let Some(band) = self
                    .layout
                    .iter()
                    .position(|e| e.cards == cards && e.rows.contains(&index))
                else {
                    return;
                };
                let viewport = self.scroll.viewport_bounds();
                if viewport.size.height <= px(0.) {
                    return;
                }
                // Every browse entry has an explicit height, including header decorations.
                let heights: Vec<_> = self
                    .layout
                    .iter()
                    .map(|e| layout_pixels(self.entry_height(e), w))
                    .collect();
                let top: Pixels = heights[..band].iter().copied().sum();
                let total: Pixels = heights.iter().copied().sum();
                let offset = top.min((total - viewport.size.height).max(px(0.)));
                let mut remaining = offset;
                let mut item_ix = 0;
                while item_ix + 1 < heights.len() && remaining >= heights[item_ix] {
                    remaining -= heights[item_ix];
                    item_ix += 1;
                }
                self.scroll.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item: remaining,
                });
                let anchor = if self.is_home() {
                    let entry = &self.layout[band];
                    let column = index - entry.rows.start;
                    let x = if cards {
                        let handle = self
                            .mix_scroll
                            .entry(entry.id.clone())
                            .or_insert_with(gpui_kit::base::VirtualListScrollHandle::new);
                        let stride = px(self.card_width + home::MIX_GAP);
                        let left = stride * column;
                        let scroll = (-handle.offset().x)
                            .max(left + px(self.card_width) - viewport.size.width)
                            .min(left);
                        handle.set_offset(point(-scroll, px(0.)));
                        left - scroll
                    } else {
                        (viewport.size.width + px(home::PICK_GAP)) / entry.columns as f32 * column
                    };
                    point(
                        viewport.left() + x,
                        viewport.top() + top - offset + heights[band],
                    )
                } else if cards {
                    let column = index - self.layout[band].rows.start;
                    let (inset, gap, height) = if self.is_library() {
                        (0., library::GAP, self.card_height - library::GAP)
                    } else {
                        let rem = f32::from(w.rem_size());
                        (
                            rem * 0.75,
                            rem * 0.5,
                            self.card_height - 8. + self.card_width - self.tokens.card,
                        )
                    };
                    // The measured card canvas is inside the button's two-pixel border.
                    point(
                        viewport.left()
                            + layout_pixels(inset, w)
                            + (layout_pixels(self.card_width, w) + layout_pixels(gap, w)) * column
                            + layout_pixels(2., w),
                        viewport.top() + top - offset + layout_pixels(height, w)
                            - layout_pixels(2., w),
                    )
                } else {
                    point(
                        viewport.left(),
                        viewport.top() + top - offset + heights[band],
                    )
                };
                self.row_menu(index, cards, w, cx);
                anchor
            }
            Target::Suggestion { index, generation } => {
                if generation != self.suggestion_generation {
                    return;
                }
                let Some(view) = &self.suggestions else {
                    return;
                };
                if index >= view.rows.len() {
                    return;
                }
                let scroll = &self.suggestion_scroll;
                let viewport = scroll.bounds();
                let Some(bounds) = scroll.bounds_for_item(view.queries.len() + index) else {
                    return;
                };
                // ScrollHandle child bounds exclude its current scroll offset.
                let offset = (viewport.top() - bounds.top()).clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(point(px(0.), offset));
                // Replace any earlier active-item reveal with the same deterministic position.
                scroll.scroll_to_top_of_item(view.queries.len() + index);
                let anchor = point(bounds.left(), bounds.bottom() + offset);
                self.suggestion_menu(index, w, cx);
                anchor
            }
        };
        if let Some(popup) = &self.popup {
            popup.update(cx, |p, _| p.anchor = Some(anchor));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::regressions::{full_key, setup};
    use super::super::search_actions::tests::page;
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;

    #[gpui_kit::test]
    fn card_keyboard_menu_reveals_offscreen_selection(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        let mut p = page(1, 1, &[]);
        let row = match page(1, 1, &["album"]).rows.remove(0) {
            FlatRow::Row { mut row, .. } => {
                row.kind = ytm_app_runtime::vm::rows::RowKind::Album;
                row
            }
            _ => unreachable!(),
        };
        p.rows = vec![FlatRow::Cards {
            section: 0,
            cards: vec![row; 120],
        }];
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(p), cx)));
        for key in ["menu", "shift-f10"] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.card_selected = 90;
                    s.scroll.scroll_to_reveal_item(0);
                    s.card_focus.focus(w, cx);
                    cx.notify();
                })
            });
            cx.update(|_, cx| assert!(!v.read(cx).card_bounds.borrow().contains_key(&90)));
            full_key(cx, key);
            cx.update(|_, cx| {
                let s = v.read(cx);
                assert_eq!(
                    s.popup.as_ref().unwrap().read(cx).anchor,
                    Some(s.card_bounds.borrow()[&90].bottom_left())
                );
            });
            full_key(cx, "escape");
        }
    }

    #[gpui_kit::test]
    fn page_keyboard_menu_reveals_offscreen_selection(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let ids: Vec<_> = (0..120).map(|i| format!("song-{i}")).collect();
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Page(page(
                        1,
                        1,
                        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
                    )),
                    cx,
                )
            })
        });
        for key in ["menu", "shift-f10"] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.selected = 90;
                    s.scroll.scroll_to_reveal_item(0);
                    s.content_focus.focus(w, cx);
                    cx.notify();
                })
            });
            cx.update(|_, cx| assert!(!v.read(cx).row_bounds.borrow().contains_key(&90)));
            full_key(cx, key);
            cx.update(|_, cx| {
                let s = v.read(cx);
                assert_eq!(
                    s.popup.as_ref().unwrap().read(cx).anchor,
                    Some(s.row_bounds.borrow()[&90].bottom_left())
                );
            });
            full_key(cx, "enter");
            assert_eq!(
                cmd.pop(),
                Some(UiCommand::Activate {
                    generation: 1,
                    row: 90,
                    card: None
                })
            );
        }
    }

    #[gpui_kit::test]
    fn suggestion_keyboard_menu_reveals_wheel_scrolled_focused_row(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        let rows = page(1, 1, &["suggestion"])
            .rows
            .into_iter()
            .filter_map(|r| match r {
                FlatRow::Row { row, .. } => Some(row),
                _ => None,
            })
            .collect::<Vec<_>>();
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 1,
                        view: Some(ytm_app_runtime::vm::search::SuggestionsView {
                            queries: vec![],
                            rows: vec![rows[0].clone(); 60],
                        }),
                    },
                    cx,
                );
                s.search.focus_handle(cx).focus(w, cx);
            })
        });
        for _ in 0..30 {
            if cx.update(|w, _| {
                find(w, &[], &("suggestion-item", 0usize).into())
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
                find(w, &[], &("suggestion-item", 0usize).into())
                    .unwrap()
                    .focused(),
                Some(true)
            )
        });
        let position = cx.update(|_, cx| v.read(cx).suggestion_bounds.borrow()[&0].center());
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), -px(1800.))),
            ..Default::default()
        });
        cx.update(|_, cx| assert!(v.read(cx).suggestion_bounds.borrow()[&0].bottom() < px(0.)));
        full_key(cx, "shift-f10");
        cx.update(|w, cx| {
            let s = v.read(cx);
            let bounds = s.suggestion_bounds.borrow()[&0];
            assert!(bounds.top() >= px(0.) && bounds.bottom() < w.viewport_size().height);
            assert_eq!(
                s.popup.as_ref().unwrap().read(cx).anchor,
                Some(bounds.bottom_left())
            );
        });
    }
}

#[cfg(test)]
mod r3_sibling_adversarial {
    use super::super::regressions::{full_key, setup};
    use super::super::search_actions::tests::page;
    use super::super::{FlatRow, UiCommand, UiUpdate};
    use super::Target;
    use core::prelude::v1::test;
    use gpui_kit::{Focusable, TestAppContext, point, px};

    #[gpui_kit::test]
    fn page_menu_retains_identity_across_refresh(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let mut ids: Vec<_> = (0..120).map(|i| format!("song-{i}")).collect();
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Page(page(
                        1,
                        1,
                        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
                    )),
                    cx,
                )
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.selected = 90;
                s.content_focus.clone().focus(w, cx);
                cx.notify();
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.keyboard_page_menu(false, w, cx);
                assert!(s.popup.is_some(), "menu opens synchronously");
                let anchor = s.popup.as_ref().unwrap().read(cx).anchor;
                assert!(anchor.is_some());
                ids.swap(90, 60);
                s.apply(
                    UiUpdate::Page(page(
                        1,
                        2,
                        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
                    )),
                    cx,
                );
            })
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert_eq!(s.selected, 60);

            assert!(
                s.popup.is_some(),
                "an open menu retains its action identity across same-visit refresh"
            );
            assert_eq!(
                s.popup.as_ref().unwrap().read(cx).anchor,
                Some(s.scroll.viewport_bounds().origin + point(px(0.), px(s.tokens.row)))
            );
        });
        full_key(cx, "enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Activate {
                generation: 2,
                row: 60,
                card: None
            })
        );
    }
    #[gpui_kit::test]
    fn page_dismissed_menu_stays_closed_after_changed_visit_identity_focus_and_popup(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        let ids: Vec<_> = (0..120).map(|i| format!("song-{i}")).collect();
        for (start, cancel) in [
            (10, "visit"),
            (20, "remove"),
            (30, "popup"),
            (40, "focus-back"),
        ] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.popup = None;
                    s.apply(
                        UiUpdate::Page(page(
                            start,
                            start,
                            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
                        )),
                        cx,
                    );
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.selected = 90;
                    s.content_focus.clone().focus(w, cx);
                    cx.notify();
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.keyboard_page_menu(false, w, cx);
                    assert!(s.popup.is_some(), "menu opens synchronously");
                    // The synchronous menu is already open; dismiss it before superseding input.
                    s.popup = None;
                    match cancel {
                        "visit" => s.apply(
                            UiUpdate::Page(page(
                                start + 1,
                                start + 1,
                                &ids.iter().map(String::as_str).collect::<Vec<_>>(),
                            )),
                            cx,
                        ),
                        "remove" => s.apply(
                            UiUpdate::Page(page(
                                start,
                                start + 1,
                                &ids.iter()
                                    .filter(|i| i.as_str() != "song-90")
                                    .map(String::as_str)
                                    .collect::<Vec<_>>(),
                            )),
                            cx,
                        ),
                        "focus-back" => {
                            s.card_focus.clone().focus(w, cx);
                            s.content_focus.clone().focus(w, cx);
                        }
                        "popup" => s.popup(
                            "Other",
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
                assert_eq!(s.popup.is_some(), cancel == "popup", "{cancel}");
            });
        }
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn suggestion_dismissed_menu_stays_closed_after_new_generation_and_focus_back(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        let row = match page(1, 1, &["suggestion"]).rows.remove(0) {
            FlatRow::Row { row, .. } => row,
            _ => unreachable!(),
        };
        for (generation, cancel) in [(1, "generation"), (3, "dismiss"), (5, "focus-back")] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.apply(
                        UiUpdate::Suggestions {
                            generation,
                            view: Some(ytm_app_runtime::vm::search::SuggestionsView {
                                queries: vec![],
                                rows: vec![row.clone(); 60],
                            }),
                        },
                        cx,
                    );
                    s.search.focus_handle(cx).focus(w, cx);
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.keyboard_menu(
                        Target::Suggestion {
                            index: 50,
                            generation,
                        },
                        w,
                        cx,
                    );
                    assert!(s.popup.is_some(), "menu opens synchronously");
                    // The synchronous menu is already open; dismiss it before superseding input.
                    s.popup = None;
                    match cancel {
                        "generation" => s.apply(
                            UiUpdate::Suggestions {
                                generation: generation + 1,
                                view: Some(ytm_app_runtime::vm::search::SuggestionsView {
                                    queries: vec![],
                                    rows: vec![row.clone(); 60],
                                }),
                            },
                            cx,
                        ),
                        "focus-back" => {
                            s.content_focus.clone().focus(w, cx);
                            s.search.focus_handle(cx).focus(w, cx);
                        }
                        "dismiss" => s.apply(
                            UiUpdate::Suggestions {
                                generation,
                                view: None,
                            },
                            cx,
                        ),
                        _ => unreachable!(),
                    }
                })
            });
            cx.update(|_, cx| {
                assert!(v.read(cx).popup.is_none(), "{cancel}");
            });
        }
        assert!(cmd.pop().is_none());
    }
}

#[cfg(test)]
mod r3_key_pairs {
    use super::super::regressions::{full_key, setup};
    use super::super::search_actions::tests::page;
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;

    #[gpui_kit::test]
    fn command_without_pointer_or_key_cannot_reopen_dismissed_menu(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["song"])), cx)
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.selected = 0;
                s.content_focus.clone().focus(w, cx);
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.keyboard_page_menu(false, w, cx);
                assert!(s.popup.is_some(), "menu opens synchronously");
                s.popup = None;
                s.send(UiCommand::Back, cx);
            })
        });
        cx.update(|_, cx| {
            assert!(v.read(cx).popup.is_none());
        });
        let mut commands = Vec::new();
        while let Some(command) = cmd.pop() {
            if !matches!(command, UiCommand::NearEnd(_)) {
                commands.push(command);
            }
        }
        assert_eq!(commands, vec![UiCommand::Back]);
    }

    fn pair(w: &mut Window, cx: &mut App, key: &'static str) {
        let keystroke = Keystroke::parse(key).unwrap();
        w.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    }

    #[gpui_kit::test]
    fn page_and_card_navigation_roundtrips_cancel_before_layout(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        for cards in [false, true] {
            let ids: Vec<_> = (0..120).map(|i| format!("song-{i}")).collect();
            let mut p = page(1, 1, &ids.iter().map(String::as_str).collect::<Vec<_>>());
            if cards {
                let rows = p
                    .rows
                    .into_iter()
                    .filter_map(|r| match r {
                        FlatRow::Row { mut row, .. } => {
                            row.kind = ytm_app_runtime::vm::rows::RowKind::Album;
                            Some(row)
                        }
                        _ => None,
                    })
                    .collect();
                p.rows = vec![FlatRow::Cards {
                    section: 0,
                    cards: rows,
                }];
            }
            cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(p), cx)));
            for navigation in [["tab", "shift-tab"], ["down", "up"]] {
                cx.update(|w, cx| {
                    v.update(cx, |s, cx| {
                        s.selected = 60;
                        s.card_selected = 60;
                        (if cards {
                            s.card_focus.clone()
                        } else {
                            s.content_focus.clone()
                        })
                        .focus(w, cx);
                        cx.notify();
                    })
                });
                cx.update(|w, cx| {
                    pair(w, cx, "menu");
                    assert!(v.read(cx).popup.is_some(), "menu opens synchronously");
                    v.update(cx, |s, cx| {
                        s.popup = None;
                        (if cards {
                            &s.card_focus
                        } else {
                            &s.content_focus
                        })
                        .focus(w, cx);
                    });
                    let focus = w.focused(cx).unwrap();
                    pair(w, cx, navigation[0]);
                    if navigation[0] == "tab" {
                        assert!(!focus.is_focused(w));
                    } else {
                        let s = v.read(cx);
                        assert_ne!(if cards { s.card_selected } else { s.selected }, 60);
                    }
                    pair(w, cx, navigation[1]);
                    assert!(focus.is_focused(w));
                    let s = v.read(cx);
                    assert_eq!(if cards { s.card_selected } else { s.selected }, 60);
                });
                cx.update(|_, cx| {
                    let s = v.read(cx);
                    assert!(s.popup.is_none());
                });
            }
        }
        while let Some(command) = cmd.pop() {
            assert!(matches!(command, UiCommand::NearEnd(_)), "{command:?}");
        }
    }

    #[gpui_kit::test]
    fn suggestion_navigation_roundtrips_cancel_before_layout(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let row = match page(1, 1, &["suggestion"]).rows.remove(0) {
            FlatRow::Row { row, .. } => row,
            _ => unreachable!(),
        };
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 1,
                        view: Some(ytm_app_runtime::vm::search::SuggestionsView {
                            queries: vec![],
                            rows: vec![row; 60],
                        }),
                    },
                    cx,
                );
                s.search.focus_handle(cx).focus(w, cx);
            })
        });
        for _ in 0..30 {
            if cx.update(|w, _| {
                find(w, &[], &("suggestion-item", 0usize).into())
                    .unwrap()
                    .focused()
                    == Some(true)
            }) {
                break;
            }
            full_key(cx, "tab");
        }
        for navigation in [["tab", "shift-tab"], ["down", "up"]] {
            cx.update(|w, cx| {
                assert_eq!(
                    find(w, &[], &("suggestion-item", 0usize).into())
                        .unwrap()
                        .focused(),
                    Some(true)
                );
                let origin = w.focused(cx).unwrap();
                pair(w, cx, "menu");
                assert!(v.read(cx).popup.is_some(), "menu opens synchronously");
                v.update(cx, |s, _| s.popup = None);
                origin.focus(w, cx);
                let focus = w.focused(cx).unwrap();
                pair(w, cx, navigation[0]);
                if navigation[0] == "tab" {
                    assert!(!focus.is_focused(w));
                }
                pair(w, cx, navigation[1]);
                assert!(focus.is_focused(w));
            });
            cx.update(|_, cx| {
                let s = v.read(cx);
                assert!(s.popup.is_none());
            });
        }
        assert!(cmd.pop().is_none());
    }
}

#[cfg(test)]
mod r4_uia_focus_fallback {
    use super::super::regressions::setup;
    use super::super::{QueueRowView, UiUpdate};
    use gpui_kit::{KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput, TestAppContext};
    fn focus_variant(cx: &mut TestAppContext, key: &'static str) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let ids: Vec<u64> = (2000..2173).collect();
                let rows = ids
                    .iter()
                    .map(|_| QueueRowView {
                        title: "UIA focus duplicate".into(),
                        subtitle: String::new(),
                        duration_s: None,
                        thumbnail: None,
                        current: false,
                        suggested: false,
                        dj: false,
                    })
                    .collect();
                s.queue_identity(s.account_epoch, 1, ids);
                s.apply(
                    UiUpdate::Queue {
                        generation: 1,
                        rows,
                    },
                    cx,
                );
                s.queue_open = true;
                s.queue_selected = 129;
                s.queue_focus.clone().focus(w, cx);
                cx.notify();
            })
        });
        cx.update(|w, cx| {
            let keystroke = Keystroke::parse(key).unwrap();
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
            assert!(v.read(cx).popup.is_some(), "menu opens synchronously");
            // These are the built-in AccessKit Focus fallback's exact two calls:
            // Window::handle_a11y_action -> Window::focus, not View::focus.
            let other = v.read(cx).expand_focus.clone();
            let origin = v.read(cx).queue_focus.clone();
            w.focus(&other, cx);
            assert!(other.is_focused(w));
            assert!(!origin.is_focused(w));
            w.focus(&origin, cx);
            assert!(origin.is_focused(w));
            assert_eq!(v.read(cx).queue_selected, 129);
        });
        cx.update(|_, cx| {
            let s = v.read(cx);
            assert!(
                s.popup.is_none(),
                "UIA Focus away and back must not leave a stale popup"
            );
        });
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn r4_uia_menu_focus_roundtrip(cx: &mut TestAppContext) {
        focus_variant(cx, "menu")
    }
    #[gpui_kit::test]
    fn r4_uia_shift_f10_focus_roundtrip(cx: &mut TestAppContext) {
        focus_variant(cx, "shift-f10")
    }
}

#[cfg(test)]
mod r4_geometry {
    use super::super::regressions::setup;
    use super::super::search_actions::tests::page;
    use super::*;
    use core::prelude::v1::test;

    fn check(surface: &str, cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        for scale in [1., 1.75, 2.] {
            cx.update(|w, _| w.set_scale_factor(scale));
            for width in [900., 1280.] {
                cx.simulate_resize(size(px(width), px(700.)));
                let mut p = page(1, 1, &vec!["song"; 120]);
                let rows: Vec<_> = p
                    .rows
                    .iter()
                    .filter_map(|r| match r {
                        FlatRow::Row { row, .. } => Some(row.clone()),
                        _ => None,
                    })
                    .collect();
                if surface == "card" {
                    p.rows = vec![FlatRow::Cards {
                        section: 0,
                        cards: rows
                            .iter()
                            .cloned()
                            .map(|mut r| {
                                r.kind = ytm_app_runtime::vm::rows::RowKind::Album;
                                r
                            })
                            .collect(),
                    }];
                }
                cx.update(|w, cx| {
                    v.update(cx, |s, cx| {
                        s.popup = None;
                        s.apply(UiUpdate::Page(p), cx);
                        if surface == "queue" {
                            s.queue_identity(s.account_epoch, 1, (0..120).collect());
                            s.apply(
                                UiUpdate::Queue {
                                    generation: 1,
                                    rows: (0..120)
                                        .map(|_| QueueRowView {
                                            title: "duplicate".into(),
                                            subtitle: String::new(),
                                            duration_s: None,
                                            thumbnail: None,
                                            current: false,
                                            suggested: false,
                                            dj: false,
                                        })
                                        .collect(),
                                },
                                cx,
                            );
                            s.queue_open = true;
                        } else if surface == "suggestion" {
                            s.apply(
                                UiUpdate::Suggestions {
                                    generation: 1,
                                    view: Some(ytm_app_runtime::vm::search::SuggestionsView {
                                        queries: vec!["query".into(); 7],
                                        rows,
                                    }),
                                },
                                cx,
                            );
                            s.search.focus_handle(cx).focus(w, cx);
                        }
                        cx.notify();
                    })
                });
                for index in [0, 90, 119] {
                    cx.update(|w, cx| {
                        v.update(cx, |s, cx| {
                            s.popup = None;
                            s.selected = index;
                            s.card_selected = index;
                            s.queue_selected = index;
                            s.scroll.scroll_to(ListOffset::default());
                            s.queue_scroll
                                .0
                                .borrow()
                                .base_handle
                                .set_offset(point(px(0.), px(0.)));
                            s.content_focus.focus(w, cx);
                            cx.notify();
                        })
                    });
                    let anchor = cx.update(|w, cx| {
                        v.update(cx, |s, cx| {
                            match surface {
                                "queue" => s.keyboard_menu(Target::Queue(index as u64), w, cx),
                                "suggestion" => s.keyboard_menu(
                                    Target::Suggestion {
                                        index,
                                        generation: 1,
                                    },
                                    w,
                                    cx,
                                ),
                                _ => s.keyboard_page_menu(surface == "card", w, cx),
                            }
                            s.popup
                                .as_ref()
                                .expect("must open before layout")
                                .read(cx)
                                .anchor
                                .unwrap()
                        })
                    });
                    cx.update(|_, cx| {
                        let s = v.read(cx);
                        let actual = match surface {
                            "queue" => s.queue_bounds.borrow()[&(index as u64)],
                            "suggestion" => s.suggestion_bounds.borrow()[&index],
                            "card" => s.card_bounds.borrow()[&index],
                            _ => s.row_bounds.borrow()[&index],
                        }.bottom_left();
                        assert!((anchor.x - actual.x).abs() < px(0.002) && (anchor.y - actual.y).abs() < px(0.002),
                            "{surface} scale={scale} width={width} index={index}: computed={anchor:?} actual={actual:?}");
                    });
                    // Exercise raw accessibility Focus after an immediate open, with no app helper.
                    cx.update(|w, cx| {
                        v.update(cx, |s, cx| {
                            s.popup = None;
                            match surface {
                                "queue" => s.keyboard_menu(Target::Queue(index as u64), w, cx),
                                "suggestion" => s.keyboard_menu(
                                    Target::Suggestion {
                                        index,
                                        generation: 1,
                                    },
                                    w,
                                    cx,
                                ),
                                _ => s.keyboard_page_menu(surface == "card", w, cx),
                            }
                            assert!(s.popup.is_some());
                        });
                        let origin = v.read(cx).content_focus.clone();
                        let other = v.read(cx).expand_focus.clone();
                        w.focus(&other, cx);
                        w.focus(&origin, cx);
                    });
                    cx.update(|_, cx| {
                        assert!(v.read(cx).popup.is_none(), "{surface}: no stale popup")
                    });
                }
            }
        }
    }
    #[gpui_kit::test]
    fn immediate_queue_menu_rejects_removed_epoch_closed_and_failed_actions(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, commands, _rt) = setup(cx);
        for change in ["remove", "epoch", "close", "failure"] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.failed = None;
                    s.account_blocked = false;
                    let generation = s.queue_generation + 1;
                    s.queue_identity(s.account_epoch, generation, vec![10, 20]);
                    s.apply(
                        UiUpdate::Queue {
                            generation,
                            rows: (0..2)
                                .map(|_| QueueRowView {
                                    title: "duplicate".into(),
                                    subtitle: String::new(),
                                    duration_s: None,
                                    thumbnail: None,
                                    current: false,
                                    suggested: false,
                                    dj: false,
                                })
                                .collect(),
                        },
                        cx,
                    );
                    s.queue_open = true;
                    s.queue_focus.focus(w, cx);
                })
            });
            cx.update(|w, cx| {
                let popup = v.update(cx, |s, cx| {
                    s.keyboard_menu(Target::Queue(10), w, cx);
                    let popup = s.popup.clone().unwrap();
                    match change {
                        "remove" => {
                            let generation = s.queue_generation + 1;
                            s.queue_identity(s.account_epoch, generation, vec![20]);
                            s.apply(
                                UiUpdate::Queue {
                                    generation,
                                    rows: vec![s.queue[1].clone()],
                                },
                                cx,
                            );
                        }
                        "epoch" => s.account_changed(s.account_epoch + 1, cx),
                        "close" => s.apply(UiUpdate::QueueOpen(false), cx),
                        "failure" => s.transport_error("synthetic failure".into(), cx),
                        _ => unreachable!(),
                    }
                    popup
                });
                popup.update(cx, |_, cx| {
                    cx.emit(crate::components::popup::Dismiss(Some(0)))
                });
            });
            cx.update(|_, cx| assert!(v.read(cx).popup.is_none()));
            assert!(
                commands.pop().is_none(),
                "{change}: stale action dispatched"
            );
        }
    }
    #[gpui_kit::test]
    fn queue_immediate_bounds_match_layout(cx: &mut TestAppContext) {
        check("queue", cx);
    }
    #[gpui_kit::test]
    fn page_immediate_bounds_match_layout(cx: &mut TestAppContext) {
        check("page", cx);
    }
    #[gpui_kit::test]
    fn card_immediate_bounds_match_layout(cx: &mut TestAppContext) {
        check("card", cx);
    }
    #[gpui_kit::test]
    fn suggestion_immediate_bounds_match_layout(cx: &mut TestAppContext) {
        check("suggestion", cx);
    }
}

#[cfg(test)]
mod r6_geometry {
    use super::super::regressions::setup;
    use super::super::search_actions::tests::page;
    use super::*;
    use core::prelude::v1::test;

    fn check(surface: &str, cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        let count = match surface {
            "suggestion" => 129,
            "card" => 521,
            _ => 4097,
        };
        let mut failures = Vec::new();
        let mut checked = 0;
        for text_scale in [90, 100, 110, 120] {
            for density in [
                ytm_app_runtime::settings::Density::Comfortable,
                ytm_app_runtime::settings::Density::Compact,
            ] {
                let appearance = AppearanceSettings {
                    text_scale,
                    density,
                    ..Default::default()
                };
                cx.update(|_, cx| {
                    v.update(cx, |s, cx| {
                        s.apply(UiUpdate::Appearance((&appearance).into()), cx)
                    })
                });
                for scale in [1.25, 1.5, 2.] {
                    cx.update(|w, _| w.set_scale_factor(scale));
                    for width in [900., 1280.] {
                        cx.simulate_resize(size(px(width), px(700.)));
                        let mut p = page(1, 1, &vec!["song"; count]);
                        let rows: Vec<_> = p
                            .rows
                            .iter()
                            .filter_map(|r| match r {
                                FlatRow::Row { row, .. } => Some(row.clone()),
                                _ => None,
                            })
                            .collect();
                        if surface == "card" {
                            p.rows = vec![FlatRow::Cards {
                                section: 0,
                                cards: rows
                                    .iter()
                                    .cloned()
                                    .map(|mut r| {
                                        r.kind = ytm_app_runtime::vm::rows::RowKind::Album;
                                        r
                                    })
                                    .collect(),
                            }];
                        }
                        cx.update(|w, cx| {
                            v.update(cx, |s, cx| {
                                s.popup = None;
                                s.apply(UiUpdate::Page(p), cx);
                                if surface == "queue" {
                                    s.queue_identity(
                                        s.account_epoch,
                                        1,
                                        (0..count as u64).collect(),
                                    );
                                    s.apply(
                                        UiUpdate::Queue {
                                            generation: 1,
                                            rows: (0..count)
                                                .map(|_| QueueRowView {
                                                    title: "duplicate".into(),
                                                    subtitle: String::new(),
                                                    duration_s: None,
                                                    thumbnail: None,
                                                    current: false,
                                                    suggested: false,
                                                    dj: false,
                                                })
                                                .collect(),
                                        },
                                        cx,
                                    );
                                    s.queue_open = true;
                                } else if surface == "suggestion" {
                                    s.apply(
                                        UiUpdate::Suggestions {
                                            generation: 1,
                                            view: Some(
                                                ytm_app_runtime::vm::search::SuggestionsView {
                                                    queries: vec!["query".into(); 7],
                                                    rows,
                                                },
                                            ),
                                        },
                                        cx,
                                    );
                                    s.search.focus_handle(cx).focus(w, cx);
                                }
                                cx.notify();
                            })
                        });
                        for index in [0, 1, count / 2, count - 2, count - 1] {
                            cx.update(|w, cx| {
                                v.update(cx, |s, cx| {
                                    s.popup = None;
                                    s.selected = index;
                                    s.card_selected = index;
                                    s.queue_selected = index;
                                    s.scroll.scroll_to(ListOffset::default());
                                    s.queue_scroll
                                        .0
                                        .borrow()
                                        .base_handle
                                        .set_offset(point(px(0.), px(0.)));
                                    s.content_focus.focus(w, cx);
                                    cx.notify();
                                })
                            });
                            let anchor = cx.update(|w, cx| {
                                v.update(cx, |s, cx| {
                                    match surface {
                                        "queue" => {
                                            s.keyboard_menu(Target::Queue(index as u64), w, cx)
                                        }
                                        "suggestion" => s.keyboard_menu(
                                            Target::Suggestion {
                                                index,
                                                generation: 1,
                                            },
                                            w,
                                            cx,
                                        ),
                                        _ => s.keyboard_page_menu(surface == "card", w, cx),
                                    }
                                    s.popup
                                        .as_ref()
                                        .expect("must open before layout")
                                        .read(cx)
                                        .anchor
                                        .unwrap()
                                })
                            });
                            cx.update(|_, cx| {
                        let s = v.read(cx);
                        let actual = match surface {
                            "queue" => s.queue_bounds.borrow()[&(index as u64)],
                            "suggestion" => s.suggestion_bounds.borrow()[&index],
                            "card" => s.card_bounds.borrow()[&index],
                            _ => s.row_bounds.borrow()[&index],
                        }.bottom_left();
                        checked+=1;
                        if (anchor.x-actual.x).abs()>px(0.02)||(anchor.y-actual.y).abs()>px(0.02) {
                           failures.push(format!("{surface} scale={scale} width={width} text={text_scale} density={density:?} index={index} cols={} computed={anchor:?} actual={actual:?}",s.card_columns));
                        }
                    });
                            // Exercise raw accessibility Focus after an immediate open, with no app helper.
                            cx.update(|w, cx| {
                                v.update(cx, |s, cx| {
                                    s.popup = None;
                                    match surface {
                                        "queue" => {
                                            s.keyboard_menu(Target::Queue(index as u64), w, cx)
                                        }
                                        "suggestion" => s.keyboard_menu(
                                            Target::Suggestion {
                                                index,
                                                generation: 1,
                                            },
                                            w,
                                            cx,
                                        ),
                                        _ => s.keyboard_page_menu(surface == "card", w, cx),
                                    }
                                    assert!(s.popup.is_some());
                                });
                                let origin = v.read(cx).content_focus.clone();
                                let other = v.read(cx).expand_focus.clone();
                                w.focus(&other, cx);
                                w.focus(&origin, cx);
                            });
                            cx.update(|_, cx| {
                                assert!(v.read(cx).popup.is_none(), "{surface}: no stale popup")
                            });
                        }
                    }
                }
            }
        }
        eprintln!(
            "R6 {surface}: checked={checked} failures={}",
            failures.len()
        );
        for f in &failures {
            eprintln!("{f}");
        }
        assert!(
            failures.is_empty(),
            "{surface}: {} anchor mismatches",
            failures.len()
        );
    }
    #[gpui_kit::test]
    fn r6_queue_extended_geometry(cx: &mut TestAppContext) {
        check("queue", cx);
    }
    #[gpui_kit::test]
    fn r6_page_extended_geometry(cx: &mut TestAppContext) {
        check("page", cx);
    }
    #[gpui_kit::test]
    fn r6_card_extended_geometry(cx: &mut TestAppContext) {
        check("card", cx);
    }
    #[gpui_kit::test]
    fn r6_suggestion_extended_geometry(cx: &mut TestAppContext) {
        check("suggestion", cx);
    }
}
