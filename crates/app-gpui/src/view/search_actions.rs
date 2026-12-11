use super::*;
use crate::components::live::live;
use gpui_kit::component::{Icon, Sizable};
use ytm_app_runtime::vm::{
    model::DialogView,
    rows::{Row, RowKind},
};

impl View {
    pub fn like_known(
        &mut self,
        epoch: u64,
        id: &str,
        liked: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if epoch < self.account_epoch || self.failed.is_some() {
            return;
        }
        if let Some(liked) = liked {
            self.liked.insert(id.to_owned(), liked);
        } else {
            self.liked.remove(id);
        }
        if let Some(page) = &mut self.page {
            if liked == Some(true) {
                page.liked.insert(id.to_owned());
            } else {
                page.liked.remove(id);
            }
        }
        if self.now.video_id == id {
            self.now.liked = liked.unwrap_or(false);
        }
        cx.notify();
    }

    pub fn likes_reset(&mut self, epoch: u64, cx: &mut Context<Self>) {
        if epoch < self.account_epoch || self.failed.is_some() {
            return;
        }
        self.liked.clear();
        // Click-owned spinners survive a same-account knowledge reset (LS-R2-004): the runtime
        // still owns the lookup and clears them on completion or an account change.
        if let Some(page) = &mut self.page {
            page.liked.clear();
        }
        self.now.liked = false;
        cx.notify();
    }

    pub fn like_pending(&mut self, epoch: u64, id: &str, pending: bool, cx: &mut Context<Self>) {
        if epoch < self.account_epoch || self.failed.is_some() {
            return;
        }
        if pending {
            self.like_pending.insert(id.to_owned());
        } else {
            self.like_pending.remove(id);
        }
        cx.notify();
    }

    /// The runtime's knowledge of the playing song and whether its click is still resolving.
    pub(crate) fn current_like(&self) -> (Option<bool>, bool) {
        let id = &self.now.video_id;
        (self.liked.get(id).copied(), self.like_pending.contains(id))
    }

    pub(crate) fn current_like_label(&self) -> &'static str {
        crate::components::like_button_name(self.current_like().0)
    }

    fn suggestion_option(
        &self,
        index: usize,
        label: String,
        cx: &mut Context<Self>,
    ) -> impl ParentElement + Styled + StatefulInteractiveElement + IntoElement + use<> {
        let focus = cx.entity().downgrade();
        let select = cx.entity().downgrade();
        let selected = self.suggestion_selected == Some(index);
        div()
            .id(("suggestion-option", index))
            .test_support()
            .role(Role::ListBoxOption)
            .aria_label(label)
            .aria_selected(selected)
            .on_a11y_action(AccessibleAction::Focus, move |_, w, cx| {
                let _ = focus.update(cx, |s, cx| {
                    s.search.focus_handle(cx).focus(w, cx);
                    // UIA may focus an option before Select or RemoveFromSelection.
                    s.suggestion_scroll.scroll_to_item(index);
                    cx.notify();
                });
            })
            .on_a11y_action(AccessibleAction::Click, move |_, _, cx| {
                // SelectionItem Click requests the opposite of this published selected state.
                let _ = select.update(cx, |s, cx| {
                    if !selected {
                        s.suggestion_selected = Some(index);
                    } else if s.suggestion_selected == Some(index) {
                        s.suggestion_selected = None;
                    }
                    if s.suggestion_selected.is_some() {
                        s.suggestion_scroll.scroll_to_item(index);
                    }
                    cx.notify();
                });
            })
    }

    pub(super) fn submit_search(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.suggestion_selected {
            self.choose_suggestion(index, cx);
        } else {
            self.suggestions = None;
            self.send(
                UiCommand::SearchSubmitted(self.search.read(cx).value().to_string()),
                cx,
            );
        }
    }

    fn choose_suggestion(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(view) = &self.suggestions else {
            return;
        };
        let command = if index < view.queries.len() {
            UiCommand::SuggestionQuery(index, self.suggestion_generation)
        } else if index - view.queries.len() < view.rows.len() {
            UiCommand::SuggestionItem(index - view.queries.len(), self.suggestion_generation)
        } else {
            return;
        };
        self.suggestions = None;
        self.suggestion_selected = None;
        self.send(command, cx);
        cx.notify();
    }

    fn move_suggestion(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self
            .suggestions
            .as_ref()
            .map_or(0, |v| v.queries.len() + v.rows.len());
        if count > 0 {
            self.suggestion_selected = Some(match self.suggestion_selected {
                None => {
                    if down {
                        0
                    } else {
                        count - 1
                    }
                }
                Some(i) => {
                    if down {
                        (i + 1).min(count - 1)
                    } else {
                        i.saturating_sub(1)
                    }
                }
            });
            self.suggestion_scroll
                .scroll_to_item(self.suggestion_selected.unwrap());
            cx.notify();
        }
    }

    pub(super) fn escape_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.suggestions.is_some() {
            self.suggestions = None;
            self.suggestion_selected = None;
            self.suggestions_dismissed = true;
        } else if !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", w, cx));
            self.send(UiCommand::SearchEdited(String::new()), cx);
        }
        cx.notify();
    }

    pub(super) fn edit_filter(&mut self, text: String, cx: &mut Context<Self>) {
        if self.filter.label.is_empty() {
            return;
        }
        if self.organisation.visible {
            self.send(UiCommand::FilterEdited(text, self.filter.visit), cx);
            return;
        }
        if self.filter_bookmark.is_none() && !text.trim().is_empty() {
            self.filter_bookmark = Some(self.bookmark());
        }
        self.filter_transition = true;
        self.filter_restore = text.trim().is_empty();
        self.send(UiCommand::FilterEdited(text, self.filter.visit), cx);
    }

    pub(super) fn sync_search_actions(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = &self.popup
            && let Some(id) = &self.menu_target
        {
            let pinned = self.is_pinned(id);
            let liked = self.liked.get(id).copied();
            popup.update(cx, |p, cx| p.sync_toggle_labels(liked, pinned, cx));
        }
        if let Some(query) = self.query_sync.take() {
            self.search.update(cx, |s, cx| s.set_value(query, w, cx));
        }
        if self.filter_reset {
            self.filter_reset = false;
            self.filter_input.update(cx, |s, cx| s.set_value("", w, cx));
        }
        if let Some(dialog) = self.dialog.take() {
            let restore = self.content_focus.clone();
            match dialog {
                DialogView::None | DialogView::Message(_) => {
                    self.popup = None;
                }
                DialogView::Duplicate(text) => self.popup(
                    &text,
                    &["Skip", "Add anyway"],
                    true,
                    vec![
                        Some(UiCommand::Duplicate(false)),
                        Some(UiCommand::Duplicate(true)),
                    ],
                    restore,
                    w,
                    cx,
                ),
                DialogView::AddToPlaylist(rows) => {
                    let mut labels: Vec<String> = rows
                        .iter()
                        .map(|(title, subtitle)| {
                            if subtitle.is_empty() {
                                title.clone()
                            } else {
                                format!("{title} — {subtitle}")
                            }
                        })
                        .collect();
                    let mut commands: Vec<_> = (0..rows.len())
                        .map(|i| Some(UiCommand::PlaylistChosen(i)))
                        .collect();
                    labels.extend(["Create playlist".into(), "Cancel".into()]);
                    commands.extend([None, Some(UiCommand::CloseDialog)]);
                    let count = rows.len();
                    self.popup(
                        "Add to playlist",
                        &labels.iter().map(String::as_str).collect::<Vec<_>>(),
                        true,
                        commands,
                        restore,
                        w,
                        cx,
                    );
                    let popup = self.popup.as_ref().unwrap().clone();
                    popup.update(cx, |p, _| {
                        p.input = Some(self.playlist_name.clone());
                        p.input_submit = Some(count);
                        p.note = if rows.is_empty() {
                            "No playlists listed. Create one, or close and try again.".into()
                        } else {
                            String::new()
                        };
                    });
                    // Replace the generic handler so Create reads the current title, not an old render.
                    self.popup_subscription = Some(cx.subscribe(&popup, move |s, _, crate::components::popup::Dismiss(index), cx| {
                        let command = match *index {
                            Some(i) if i < count => UiCommand::PlaylistChosen(i),
                            Some(i) if i == count => UiCommand::CreatePlaylist(s.playlist_name.read(cx).value().to_string()),
                            _ => UiCommand::CloseDialog,
                        };
                        let invalid = matches!(&command, UiCommand::CreatePlaylist(t) if t.trim().is_empty() || t.trim().encode_utf16().count() > 150);
                        s.send(command, cx);
                        if !invalid { s.popup = None; }
                        cx.notify();
                    }));
                }
            }
        }
    }

    pub(super) fn search_field(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let bounds = self.search_bounds.clone();
        let owner = cx.entity_id();
        let expanded = self.suggestions.is_some() && self.failed.is_none();
        let hint = self
            .shortcuts
            .binding(ytm_app_runtime::shortcuts::Action::Search)
            .replace('+', " ");
        let field = div()
            .occlude()
            .relative()
            .child(
                canvas(
                    move |b, _, cx| {
                        if bounds.replace(Some(b)) != Some(b) {
                            cx.notify(owner);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .id("search-field")
            .test_support()
            .role(Role::ComboBox)
            .aria_label("Music search")
            .aria_expanded(expanded)
            .a11y_synthetic_children(move |builder| {
                // The editor and list are real children of this composite.
                if expanded && let Some(list) = builder.parent_node().children().last().copied() {
                    builder.parent_node().set_controls([list]);
                }
            })
            .w(px(380.))
            .h(px(32.))
            .min_w_0()
            .flex_shrink_1()
            .flex()
            .items_center()
            .when(self.failed.is_none(), |d| {
                d.child(
                    Input::new(&self.search)
                        .aria_label("Search YouTube Music")
                        .prefix(
                            Icon::new(IconName::Search)
                                .with_size(px(16.))
                                .text_color(self.tokens.secondary),
                        )
                        // The configured Search shortcut, as a key hint (mockup "Ctrl K").
                        .when(!hint.is_empty(), |i| {
                            i.suffix(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(6.))
                                    .bg(crate::theme::SOFT.opacity(0.85))
                                    .text_size(px(self.tokens.caption * 11. / 12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(self.tokens.secondary)
                                    .child(hint.clone()),
                            )
                        })
                        .w_full()
                        .min_w_0()
                        .size_full()
                        .pl(px(14.))
                        .pr(px(6.))
                        .py_0()
                        .gap(px(10.))
                        .rounded_full()
                        .bg(self.tokens.elevated)
                        .border_color(self.tokens.elevated)
                        .text_size(px(self.tokens.label)),
                )
            })
            .when(self.failed.is_some(), |d| {
                d.child(
                    gpui_kit::base::Button::new("failed-search")
                        .role(Role::TextInput)
                        .disabled(true)
                        .w_full()
                        .h_full()
                        .rounded_full()
                        .bg(self.tokens.elevated)
                        .text_color(self.tokens.disabled)
                        .accessibility_label("Search YouTube Music")
                        .aria_description(DISABLED_REASON)
                        .child(self.search.read(cx).value()),
                )
            })
            .child(self.suggestion_list(window, cx))
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::Enter, w, cx| {
                    if s.search
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                    {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::MoveDown, w, cx| {
                    if !s
                        .search
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                        && s.suggestions.is_some()
                    {
                        s.move_suggestion(true, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::MoveUp, w, cx| {
                    if !s
                        .search
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                        && s.suggestions.is_some()
                    {
                        s.move_suggestion(false, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::Escape, w, cx| {
                    if !s
                        .search
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                    {
                        s.escape_search(w, cx);
                    }
                    cx.stop_propagation();
                }),
            );
        if expanded {
            deferred(field).with_priority(10).into_any_element()
        } else {
            field.into_any_element()
        }
    }

    pub(super) fn suggestion_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.suggestions.is_none() || self.failed.is_some() {
            return div().into_any_element();
        }
        let Some(bounds) = self.search_bounds.get() else {
            return div().into_any_element();
        };
        let width = px(320.).min(window.viewport_size().width);
        let mut list = div()
            .id("suggestions")
            .occlude()
            .role(Role::ListBox)
            .aria_label("Search suggestions")
            .flex()
            .flex_col()
            .w(width)
            .max_h((window.viewport_size().height - bounds.bottom() - px(20.)).max(px(80.)))
            .overflow_y_scroll()
            .track_scroll(&self.suggestion_scroll)
            .p_2()
            .rounded(px(self.tokens.radius[1]))
            .bg(self.tokens.elevated);
        if let Some(view) = &self.suggestions {
            for (index, title) in view.queries.iter().enumerate() {
                list = list.child(
                    self.suggestion_option(index, title.clone(), cx)
                        .flex_shrink_0()
                        .child(
                            gpui_kit::base::Button::new(("suggestion", index))
                                .accessibility_label(title.clone())
                                .child(title.clone())
                                .h(px(self.tokens.control))
                                .px_3()
                                .rounded(px(self.tokens.radius[0]))
                                .border_2()
                                .border_color(transparent_black())
                                .focus_visible({
                                    let color = self.tokens.focus;
                                    move |style| style.border_color(color)
                                })
                                .bg(if self.suggestion_selected == Some(index) {
                                    self.tokens.surface
                                } else {
                                    self.tokens.elevated
                                })
                                .justify_start()
                                .w_full()
                                .on_click(
                                    cx.listener(move |s, _, _, cx| s.choose_suggestion(index, cx)),
                                ),
                        ),
                );
            }
            for (index, row) in view.rows.iter().enumerate() {
                let choice = view.queries.len() + index;
                let row_bounds = self.suggestion_bounds.clone();
                list = list.child(
                    self.suggestion_option(choice, format!("{}  {}", row.title, row.subtitle), cx)
                        .relative()
                        .flex_shrink_0()
                        .child(
                            canvas(
                                move |b, _, _| {
                                    row_bounds.borrow_mut().insert(index, b);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                        .flex()
                        .items_center()
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                s.suggestion_menu(index, w, cx);
                                if let Some(popup) = &s.popup {
                                    popup.update(cx, |p, _| p.anchor = Some(e.position));
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                            if e.keystroke.key == "menu"
                                || e.keystroke.key == "f10" && e.keystroke.modifiers.shift
                            {
                                s.keyboard_menu(
                                    keyboard_menu::Target::Suggestion {
                                        index,
                                        generation: s.suggestion_generation,
                                    },
                                    w,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            TrackRow::element(
                                ("suggestion-item", index),
                                &row.title,
                                &row.subtitle,
                                &row.duration,
                                None,
                                false,
                                self.suggestion_selected == Some(choice),
                                false,
                                false,
                                &self.tokens,
                            )
                            .flex_1()
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.choose_suggestion(choice, cx)),
                            ),
                        )
                        .child(
                            IconButton::element(
                                ("suggestion-menu", index),
                                IconName::Ellipsis,
                                "Suggestion actions",
                            )
                            .on_click(
                                cx.listener(move |s, _, w, cx| s.suggestion_menu(index, w, cx)),
                            ),
                        ),
                );
            }
        }
        anchored()
            .position(point(bounds.right() - width, bounds.bottom()))
            .snap_to_window()
            .child(list)
            .into_any_element()
    }

    pub(super) fn suggestion_menu(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.suggestions.as_ref().and_then(|v| v.rows.get(index)) else {
            return;
        };
        let title = row.title.clone();
        let target = row.id.clone();
        let entries = menu_entries(
            row,
            false,
            self.liked.get(&row.id).copied(),
            false,
            self.is_pinned(&row.id),
        );
        let generation = self.suggestion_generation;
        let commands = entries
            .iter()
            .map(|(_, action)| {
                Some(if *action == "activate" {
                    UiCommand::SuggestionItem(index, generation)
                } else {
                    UiCommand::SuggestionMenu {
                        generation,
                        index,
                        action: (*action).into(),
                    }
                })
            })
            .collect();
        if !entries.is_empty() {
            self.popup(
                &title,
                &entries.iter().map(|(l, _)| *l).collect::<Vec<_>>(),
                false,
                commands,
                self.search.focus_handle(cx),
                w,
                cx,
            );
            self.menu_target = Some(target);
            if let Some(bounds) = self.suggestion_bounds.borrow().get(&index)
                && let Some(popup) = &self.popup
            {
                popup.update(cx, |p, _| p.anchor = Some(bounds.bottom_left()));
            }
        }
    }

    fn is_pinned(&self, id: &str) -> bool {
        use ytm_app_runtime::settings::canonical_playlist_id;
        self.pinned
            .iter()
            .any(|p| canonical_playlist_id(&p.id) == canonical_playlist_id(id))
    }

    pub(super) fn filter_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("song-filter")
            .flex()
            .flex_col()
            .when(!self.organisation.visible, |d| d.px_4())
            .gap_2()
            .when(!self.filter.label.is_empty(), |d| {
                d.aria_label(self.filter.label)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .when(self.failed.is_none(), |d| {
                                d.child(div().flex_1().child(Input::new(&self.filter_input)))
                            })
                            .when(self.failed.is_some(), |d| {
                                d.child(
                                    gpui_kit::base::Button::new("failed-filter")
                                        .role(Role::TextInput)
                                        .disabled(true)
                                        .flex_1()
                                        .accessibility_label(self.filter.label)
                                        .aria_description(DISABLED_REASON)
                                        .child(self.filter_input.read(cx).value()),
                                )
                            })
                            .when(!self.filter_input.read(cx).value().is_empty(), |d| {
                                d.child(
                                    IconButton::element(
                                        "filter-clear",
                                        IconName::X,
                                        if self.organisation.visible {
                                            "Clear playlist filter"
                                        } else {
                                            "Clear song filter"
                                        },
                                    )
                                    .when(self.failed.is_some(), |b| {
                                        b.disabled(true).tooltip(DISABLED_REASON)
                                    })
                                    .on_click(cx.listener(
                                        |s, _, w, cx| {
                                            s.filter_input
                                                .update(cx, |i, cx| i.set_value("", w, cx));
                                            s.edit_filter(String::new(), cx);
                                            s.filter_input.focus_handle(cx).focus(w, cx);
                                        },
                                    )),
                                )
                            }),
                    )
                    .child(live(
                        div()
                            .id("filter-status")
                            .role(Role::Status)
                            .aria_label(self.filter.status.clone())
                            .child(self.filter.status.clone()),
                        false,
                    ))
                    .when(self.filter.retry && self.failed.is_none(), |d| {
                        d.child(Button::element("filter-retry", "Retry filter").on_click(
                            cx.listener(|s, _, _, cx| {
                                s.send(UiCommand::FilterRetry(s.filter.visit), cx)
                            }),
                        ))
                    })
            })
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::Escape, w, cx| {
                    if !s
                        .filter_input
                        .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                    {
                        if s.filter_input.read(cx).value().is_empty() {
                            s.content_focus.clone().focus(w, cx);
                        } else {
                            s.filter_input.update(cx, |i, cx| i.set_value("", w, cx));
                            s.edit_filter(String::new(), cx);
                        }
                    }
                    cx.stop_propagation();
                }),
            )
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::Enter, w, cx| {
                    s.focus_filtered_row(w, cx)
                }),
            )
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::MoveDown, w, cx| {
                    s.focus_filtered_row(w, cx)
                }),
            )
            .into_any_element()
    }

    fn focus_filtered_row(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .filter_input
            .update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
        {
            return;
        }
        if let Some(row) = self.filter.first_row {
            self.selected = self
                .items
                .iter()
                .position(|i| i.target == Some((row, None)))
                .unwrap_or(usize::MAX);
            self.content_focus.clone().focus(w, cx);
            self.reveal_selection(false);
        }
        cx.stop_propagation();
    }

    pub(super) fn row_menu(
        &mut self,
        index: usize,
        cards: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.failed.is_some() {
            return;
        }
        let Some(item) = (if cards { &self.cards } else { &self.items })
            .get(index)
            .cloned()
        else {
            return;
        };
        let Some((row, card)) = item.target else {
            return;
        };
        let Some(page) = &self.page else { return };
        let target = match page.rows.get(row) {
            Some(FlatRow::Row { row, .. }) => Some(row),
            Some(FlatRow::Cards { cards, .. }) => card.and_then(|i| cards.get(i)),
            _ => None,
        };
        let Some(target) = target else { return };
        let menu_target = target.id.clone();
        let subtitle = target.subtitle.clone();
        let mut entries = menu_entries(
            target,
            card.is_some(),
            self.liked.get(&target.id).copied(),
            page.removable,
            self.is_pinned(&target.id),
        );
        if self.organisation.visible {
            entries.extend(super::organisation::menu(
                target.kind,
                page.pinned.contains(&target.id),
            ));
        }
        if matches!(
            page.kind,
            ytm_app_runtime::vm::model::PageKind::Stats
                | ytm_app_runtime::vm::model::PageKind::SmartPage
                | PageKind::Library(LibraryTab::Smart)
        ) {
            let track = matches!(target.kind, RowKind::Song | RowKind::Video);
            entries.retain(|(_, action)| {
                !matches!(
                    *action,
                    "like" | "add-to-playlist" | "remove-from-playlist" | "pin"
                ) && (track || !matches!(*action, "play" | "play-next" | "add-to-queue"))
            });
        }
        if entries.is_empty() {
            return;
        }
        let generation = page.generation;
        let visit = page.visit;
        let epoch = self.account_epoch;
        let key = item.id.clone();
        let commands: Vec<Option<UiCommand>> = entries
            .iter()
            .map(|(_, action)| {
                Some(if *action == "activate" {
                    UiCommand::Activate {
                        generation,
                        row,
                        card,
                    }
                } else {
                    UiCommand::Menu {
                        generation,
                        row,
                        card,
                        action: (*action).into(),
                    }
                })
            })
            .collect();
        let restore = if cards {
            self.card_selected = index;
            self.card_focus.clone()
        } else {
            self.selected = index;
            self.content_focus.clone()
        };
        self.popup(
            &item.label,
            &entries.iter().map(|(label, _)| *label).collect::<Vec<_>>(),
            false,
            commands.clone(),
            restore,
            w,
            cx,
        );
        self.menu_target = Some(menu_target);
        let popup = self.popup.as_ref().unwrap().clone();
        popup.update(cx, |p, _| p.subtitle = subtitle);
        self.popup_subscription = Some(cx.subscribe(
            &popup,
            move |s, _, crate::components::popup::Dismiss(choice), cx| {
                let command = choice.and_then(|i| commands.get(i)).cloned().flatten();
                if let Some(command) = command
                    && s.account_epoch == epoch
                    && let Some(page) = s.page.as_ref().filter(|p| p.visit == visit)
                    && let Some((row, card)) = (if cards { &s.cards } else { &s.items })
                        .iter()
                        .find(|i| i.id == key)
                        .and_then(|i| i.target)
                {
                    let generation = page.generation;
                    let command = match command {
                        UiCommand::Activate { .. } => UiCommand::Activate {
                            generation,
                            row,
                            card,
                        },
                        UiCommand::Menu { action, .. } => UiCommand::Menu {
                            generation,
                            row,
                            card,
                            action,
                        },
                        _ => unreachable!(),
                    };
                    if matches!(&command, UiCommand::Menu { action, .. } if action.starts_with("folder-") || action == "tags-edit") {
                        if !s.organisation.enabled { return; }
                        s.organisation_opener = Some(if cards { s.card_focus.clone() } else { s.content_focus.clone() });
                    }
                    s.send(command, cx);
                }
                s.popup = None;
                cx.notify();
            },
        ));
        if self.organisation.visible && !self.organisation.enabled {
            popup.update(cx, |p, _| {
                p.disabled_choices = entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (_, action))| {
                        (action.starts_with("folder-") || *action == "tags-edit").then_some(i)
                    })
                    .collect();
                p.note = if self.organisation.status.is_empty() {
                    "Updating…".into()
                } else {
                    self.organisation.status.clone()
                };
            });
        }
        if let Some(bounds) = (if cards {
            &self.card_bounds
        } else {
            &self.row_bounds
        })
        .borrow()
        .get(&index)
            && let Some(popup) = &self.popup
        {
            popup.update(cx, |p, _| p.anchor = Some(bounds.bottom_left()));
        }
    }
}

fn menu_entries(
    row: &Row,
    card: bool,
    liked: Option<bool>,
    removable: bool,
    pinned: bool,
) -> Vec<(&'static str, &'static str)> {
    let track = matches!(row.kind, RowKind::Song | RowKind::Video);
    let collection = matches!(row.kind, RowKind::Album | RowKind::Playlist);
    let mut entries = Vec::new();
    if track {
        entries.push(("Play", "activate"));
    }
    if collection {
        entries.push(("Play", "play"));
    }
    if track || collection && !card {
        entries.push(("Play next", "play-next"));
    }
    if track || collection {
        entries.push(("Add to queue", "add-to-queue"));
    }
    if track {
        entries.push(("Start radio", "radio"));
        if !card {
            entries.push((crate::components::popup::like_label(liked), "like"));
        }
        entries.push(("Add to playlist…", "add-to-playlist"));
    }
    if removable && row.set_video_id.is_some() {
        entries.push(("Remove from playlist", "remove-from-playlist"));
    }
    if row.kind == RowKind::Playlist {
        entries.push((
            if pinned {
                "Unpin from sidebar"
            } else {
                "Pin to sidebar"
            },
            "pin",
        ));
    }
    if row.album_id.is_some() {
        entries.push(("Go to album", "go-album"));
    }
    if row.artist_id.is_some() {
        entries.push(("Go to artist", "go-artist"));
    }
    entries
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::regressions::{full_key, setup};
    use super::*;
    use core::prelude::v1::test;
    use ytm_app_runtime::vm::{model::PageKind, search::SuggestionsView};

    pub(in crate::view) fn page(visit: u64, generation: u64, ids: &[&str]) -> PageView {
        PageView {
            generation,
            visit,
            update_in_place: false,
            ready: true,
            kind: PageKind::Page,
            title: "Fixture".into(),
            provisional_title: String::new(),
            status: String::new(),
            status_kind: "",
            show_heading: true,
            chips: vec![],
            chip_index: 0,
            rows: ids
                .iter()
                .enumerate()
                .map(|(i, id)| FlatRow::Row {
                    section: 0,
                    index: i,
                    row: Row {
                        kind: RowKind::Song,
                        id: (*id).into(),
                        title: (*id).into(),
                        subtitle: String::new(),
                        duration: String::new(),
                        thumbnail: None,
                        track: None,
                        set_video_id: Some(format!("set-{id}")),
                        album_id: None,
                        artist_id: None,
                    },
                })
                .collect(),
            liked: Default::default(),
            pinned: Default::default(),
            removable: true,
            playing: None,
        }
    }

    #[gpui_kit::test]
    fn search_edits_submit_suggestions_escape_and_query_sync(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| v.read(cx).search.focus_handle(cx).focus(w, cx));
        cx.simulate_input("song");
        assert_eq!(cmd.pop(), Some(UiCommand::SearchEdited("song".into())));
        assert!(cmd.pop().is_none());
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::SearchSubmitted("song".into())));
        assert!(cmd.pop().is_none());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 3,
                        view: Some(SuggestionsView {
                            queries: vec!["song live".into(), "song album".into()],
                            rows: vec![],
                        }),
                    },
                    cx,
                )
            })
        });
        full_key(cx, "down");
        full_key(cx, "down");
        full_key(cx, "up");
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::SuggestionQuery(0, 3)));
        assert!(cmd.pop().is_none());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 4,
                        view: Some(SuggestionsView {
                            queries: vec!["new".into()],
                            rows: vec![],
                        }),
                    },
                    cx,
                );
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 2,
                        view: Some(SuggestionsView {
                            queries: vec!["stale".into()],
                            rows: vec![],
                        }),
                    },
                    cx,
                );
                assert_eq!(s.suggestions.as_ref().unwrap().queries, ["new"]);
            })
        });
        full_key(cx, "escape");
        cx.update(|_, cx| {
            assert!(v.read(cx).suggestions.is_none());
            assert_eq!(v.read(cx).search.read(cx).value().as_ref(), "song");
        });
        full_key(cx, "escape");
        assert_eq!(cmd.pop(), Some(UiCommand::SearchEdited(String::new())));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Query("runtime query".into()), cx)
            })
        });
        cx.update(|_, cx| assert_eq!(v.read(cx).search.read(cx).value().as_ref(), "runtime query"));
        assert!(
            cmd.pop().is_none(),
            "runtime sync must not schedule another suggestion request"
        );
    }

    #[gpui_kit::test]
    fn suggestion_pointer_choice_does_not_select_background_track(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Page(page(1, 10, &["a", "b", "c", "d", "e", "f"])),
                    cx,
                );
                s.selected = 5;
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 3,
                        view: Some(SuggestionsView {
                            queries: vec!["first".into(), "second".into(), "third".into()],
                            rows: vec![],
                        }),
                    },
                    cx,
                );
            })
        });
        while cmd.pop().is_some() {}
        let bounds = cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &("suggestion", 2usize).into())
                .unwrap()
                .bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
        assert_eq!(cmd.pop(), Some(UiCommand::SuggestionQuery(2, 3)));
        assert!(cmd.pop().is_none());
        cx.update(|_, cx| assert_eq!(v.read(cx).selected, 5));
    }

    #[test]
    fn menus_offer_only_supported_actions_and_exact_remove_identity() {
        let p = page(1, 1, &["song"]);
        let FlatRow::Row { row, .. } = &p.rows[0] else {
            panic!()
        };
        let entries = menu_entries(row, false, Some(false), true, false);
        assert_eq!(
            entries.iter().map(|(_, a)| *a).collect::<Vec<_>>(),
            [
                "activate",
                "play-next",
                "add-to-queue",
                "radio",
                "like",
                "add-to-playlist",
                "remove-from-playlist"
            ]
        );
        let mut row = row.clone();
        row.set_video_id = None;
        assert!(
            !menu_entries(&row, false, Some(true), true, false)
                .iter()
                .any(|(_, a)| *a == "remove-from-playlist")
        );
        row.kind = RowKind::Playlist;
        assert_eq!(
            menu_entries(&row, true, Some(false), false, true),
            vec![
                ("Play", "play"),
                ("Add to queue", "add-to-queue"),
                ("Unpin from sidebar", "pin")
            ]
        );
    }

    #[gpui_kit::test]
    fn open_menu_rebinds_retained_identity_after_continuation_and_never_removed_target(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        for removed in [false, true] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.apply(UiUpdate::Page(page(1, 10, &["a", "b"])), cx)
                })
            });
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.open_track_menu(0, w, cx);
                    s.apply(
                        UiUpdate::Page(page(1, 11, if removed { &["b"] } else { &["b", "a"] })),
                        cx,
                    );
                })
            });
            while let Some(command) = cmd.pop() {
                assert!(matches!(command, UiCommand::NearEnd(_)));
            }
            for _ in 0..4 {
                full_key(cx, "down");
            }
            full_key(cx, "enter");
            if removed {
                assert!(cmd.pop().is_none());
            } else {
                assert_eq!(
                    cmd.pop(),
                    Some(UiCommand::Menu {
                        generation: 11,
                        row: 1,
                        card: None,
                        action: "like".into()
                    })
                );
            }
            cx.update(|_, cx| v.update(cx, |s, _| s.page = None));
        }
    }

    #[gpui_kit::test]
    fn pointer_menu_choice_does_not_hit_dismiss_backdrop(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(page(1, 10, &["a"])), cx)));
        cx.update(|w, cx| v.update(cx, |s, cx| s.open_track_menu(0, w, cx)));
        while cmd.pop().is_some() {}
        let bounds = cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &("popup-choice", 4usize).into())
                .unwrap()
                .bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Menu {
                generation: 10,
                row: 0,
                card: None,
                action: "like".into()
            })
        );
        assert!(cmd.pop().is_none());
        cx.update(|w, cx| v.update(cx, |s, cx| s.open_track_menu(0, w, cx)));
        cx.simulate_click(point(px(2.), px(2.)), Modifiers::default());
        cx.update(|_, cx| assert!(v.read(cx).popup.is_none()));
        assert!(cmd.pop().is_none());
    }

    #[gpui_kit::test]
    fn playlist_dialog_uses_runtime_choices_create_title_and_live_progress(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Dialog(DialogView::AddToPlaylist(vec![(
                        "Fixture playlist".into(),
                        String::new(),
                    )])),
                    cx,
                )
            })
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::PlaylistChosen(0)));
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Dialog(DialogView::AddToPlaylist(vec![])), cx);
                s.playlist_name
                    .update(cx, |i, cx| i.set_value("New fixture", w, cx));
            })
        });
        cx.update(|w, cx| {
            v.read(cx)
                .playlist_name
                .clone()
                .update(cx, |i, cx| i.set_value("", w, cx))
        });
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::CreatePlaylist(String::new())));
        cx.update(|w, cx| {
            assert!(
                v.read(cx)
                    .popup
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .focus
                    .contains_focused(w, cx)
            );
            v.read(cx)
                .playlist_name
                .clone()
                .update(cx, |i, cx| i.set_value("New fixture", w, cx));
        });
        full_key(cx, "enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::CreatePlaylist("New fixture".into()))
        );
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.mutations_pending(1, 1, cx);
                let element = s.action_status().into_element();
                let mut node = accesskit::Node::new(element.a11y_role().unwrap());
                element.write_a11y_info(&mut node);
                assert_eq!(node.live(), Some(accesskit::Live::Polite));
                assert_eq!(node.label(), Some("Updating…"));
                s.mutations_pending(1, 0, cx);
                assert_eq!(s.mutations, 0);
                s.mutations_pending(1, 1, cx);
                s.account_changed(2, cx);
                assert_eq!(s.mutations, 0);
                s.mutations_pending(1, 1, cx);
                assert_eq!(s.mutations, 0);
                s.mutations_pending(2, 1, cx);
                s.transport_error("test failure".into(), cx);
                s.mutations_pending(2, 1, cx);
                assert_eq!(s.mutations, 0);
            })
        });
    }

    #[gpui_kit::test]
    fn filter_shortcut_from_search_and_down_focus_the_runtime_first_row(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["a", "b"])), cx);
                s.apply(
                    UiUpdate::Filter(ytm_app_runtime::vm::filter::View {
                        visit: 4,
                        label: "Filter songs",
                        first_row: Some(1),
                        ..Default::default()
                    }),
                    cx,
                );
            })
        });
        cx.update(|w, cx| v.read(cx).search.focus_handle(cx).focus(w, cx));
        full_key(cx, "ctrl-f");
        cx.update(|w, cx| assert!(v.read(cx).filter_input.focus_handle(cx).is_focused(w)));
        full_key(cx, "down");
        cx.update(|w, cx| {
            assert!(v.read(cx).content_focus.is_focused(w));
            assert_eq!(v.read(cx).selected, 1);
        });
        while let Some(command) = cmd.pop() {
            assert!(matches!(command, UiCommand::NearEnd(_)));
        }
    }

    #[gpui_kit::test]
    fn filter_clear_restores_identity_anchor_and_current_generation_menu(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let ids: Vec<_> = (0..50).map(|i| format!("song-{i}")).collect();
        let refs: Vec<_> = ids.iter().map(String::as_str).collect();
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &refs)), cx);
                s.apply(
                    UiUpdate::Filter(ytm_app_runtime::vm::filter::View {
                        visit: 7,
                        label: "Filter songs in this playlist",
                        ..Default::default()
                    }),
                    cx,
                );
                s.selected = 10;
                s.scroll.scroll_to(ListOffset {
                    item_ix: 10,
                    offset_in_item: px(7.),
                });
                s.filter_input.focus_handle(cx).focus(w, cx);
                s.edit_filter("song-10".into(), cx);
                s.apply(UiUpdate::Page(page(2, 2, &["song-10"])), cx);
            })
        });
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::FilterEdited("song-10".into(), 7))
        );
        cx.update(|w, cx| {
            assert!(v.read(cx).filter_input.focus_handle(cx).is_focused(w));
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.edit_filter(String::new(), cx);
                s.apply(UiUpdate::Page(page(3, 3, &refs)), cx);
                assert_eq!(s.items[s.selected].video_id, "song-10");
                assert_eq!(
                    s.scroll.logical_scroll_top(),
                    ListOffset {
                        item_ix: 10,
                        offset_in_item: px(7.)
                    }
                );
                assert!(s.history_back.is_empty());
            })
        });
        while cmd.pop().is_some() {}
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.content_focus.focus(w, cx);
                s.open_track_menu(s.selected, w, cx);
            })
        });
        full_key(cx, "down");
        full_key(cx, "enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Menu {
                generation: 3,
                row: 10,
                card: None,
                action: "play-next".into()
            })
        );
    }

    #[gpui_kit::test]
    fn like_optimism_and_rollback_update_all_duplicate_rows_and_player(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["song", "song"])), cx);
                s.now.video_id = "song".into();
                for liked in [true, false] {
                    s.like_known(0, "song", Some(liked), cx);
                    assert_eq!(s.now.liked, liked);
                    assert_eq!(s.page.as_ref().unwrap().liked.contains("song"), liked);
                }
            })
        });
        while let Some(command) = cmd.pop() {
            assert!(matches!(command, UiCommand::NearEnd(_)));
        }
    }
}

#[cfg(test)]
mod independent_audit_probes {
    use super::super::regressions::{full_key, setup};
    use super::tests::page;
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    use ytm_app_runtime::vm::search::SuggestionsView;
    fn suggest(v: &Entity<View>, cx: &mut VisualTestContext, many: bool) {
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 10, &["song"]);
                p.pinned.insert("PLfixture".into());
                s.apply(UiUpdate::Page(p), cx);
                s.apply(
                    UiUpdate::Pinned(vec![ytm_app_runtime::settings::Pinned {
                        id: "PLfixture".into(),
                        title: "Fixture".into(),
                        thumbnail: None,
                    }]),
                    cx,
                );
                let mut row = match page(1, 1, &["PLfixture"]).rows.remove(0) {
                    FlatRow::Row { row, .. } => row,
                    _ => unreachable!(),
                };
                row.kind = RowKind::Playlist;
                row.set_video_id = None;
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 3,
                        view: Some(SuggestionsView {
                            queries: if many {
                                (0..7).map(|i| format!("q{i}")).collect()
                            } else {
                                vec!["query".into()]
                            },
                            rows: if many {
                                vec![row.clone(), row.clone(), row]
                            } else {
                                vec![row]
                            },
                        }),
                    },
                    cx,
                );
            })
        });
        cx.update(|w, cx| v.read(cx).search.focus_handle(cx).focus(w, cx));
        cx.update(|w, cx| assert!(v.read(cx).search.focus_handle(cx).is_focused(w)));
    }
    #[gpui_kit::test]
    fn audit_suggestion_menu_reflects_existing_pin(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
        cx.update(|w, cx| v.update(cx, |s, cx| s.suggestion_menu(0, w, cx)));
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 3usize).into())
                    .unwrap()
                    .label(),
                Some("Unpin from sidebar"),
                "already pinned suggestion must offer Unpin"
            )
        });
    }
    #[gpui_kit::test]
    fn audit_suggestion_menu_has_row_anchor(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
        cx.update(|w, cx| v.update(cx, |s, cx| s.suggestion_menu(0, w, cx)));
        cx.update(|_, cx| {
            assert!(
                v.read(cx).popup.as_ref().unwrap().read(cx).anchor.is_some(),
                "suggestion menu is centered rather than anchored to its row"
            )
        });
    }
    #[gpui_kit::test]
    fn audit_suggestion_right_click_opens_menu(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
        let pos = cx.update(|w, _| {
            find(w, &[], &("suggestion-item", 0usize).into())
                .unwrap()
                .bounds()
                .center()
        });
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Right,
            position: pos,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Right,
            position: pos,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
        cx.update(|_, cx| {
            assert!(
                v.read(cx).popup.is_some(),
                "right-click on a suggestion must open its supported menu"
            )
        });
    }
    #[gpui_kit::test]
    fn audit_suggestion_keyboard_menu_opens(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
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
                Some(true),
                "control: suggestion row must own focus"
            )
        });
        full_key(cx, "shift-f10");
        cx.update(|_, cx| {
            assert!(
                v.read(cx).popup.is_some(),
                "Shift+F10 on the active item suggestion must open its menu"
            )
        });
        cx.update(|w, _| {
            assert!(
                find(w, &[], &("popup-choice", 3usize).into())
                    .unwrap()
                    .label()
                    .unwrap()
                    .contains("pin")
            )
        });
    }
    #[gpui_kit::test]
    fn audit_suggestion_keyboard_reveals_active(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.simulate_resize(size(px(900.), px(320.)));
        suggest(&v, cx, true);
        for _ in 0..10 {
            full_key(cx, "down");
        }
        cx.update(|w, cx| {
            assert_eq!(v.read(cx).suggestion_selected, Some(9));
            let sb = v.read(cx).search_bounds.get().unwrap();
            let list = Bounds::new(
                sb.bottom_left(),
                size(
                    sb.size.width,
                    (w.viewport_size().height - sb.bottom() - px(20.)).max(px(80.)),
                ),
            );
            let item = find(w, &[], &("suggestion-item", 2usize).into())
                .expect("active suggestion is not painted inside clipped viewport")
                .bounds();
            eprintln!("list={list:?}, active={item:?}");
            assert!(
                item.top() >= list.top() && item.bottom() <= list.bottom(),
                "active suggestion is clipped outside its scroll viewport"
            );
        });
    }
    #[gpui_kit::test]
    fn audit_filter_escape_clears_filter_preserves_search(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["song"])), cx);
                s.apply(
                    UiUpdate::Filter(ytm_app_runtime::vm::filter::View {
                        visit: 1,
                        label: "Filter songs",
                        ..Default::default()
                    }),
                    cx,
                );
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.search
                    .update(cx, |i, cx| i.set_value("search stays", w, cx));
                s.filter_input.focus_handle(cx).focus(w, cx);
            })
        });
        cx.simulate_input("song");
        while cmd.pop().is_some() {}
        full_key(cx, "escape");
        cx.update(|_, cx| {
            assert!(v.read(cx).filter_input.read(cx).value().is_empty());
            assert_eq!(v.read(cx).search.read(cx).value().as_ref(), "search stays");
        });
        assert_eq!(cmd.pop(), Some(UiCommand::FilterEdited(String::new(), 1)));
    }
    #[gpui_kit::test]
    fn audit_suggestion_keyboard_active_is_accessible(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
        full_key(cx, "down");
        cx.update(|w, cx| {
            assert_eq!(v.read(cx).suggestion_selected, Some(0));
            assert_eq!(
                find(w, &[], &("suggestion-option", 0usize).into())
                    .unwrap()
                    .selected(),
                Some(true),
                "active listbox option has no accessibility selected state"
            );
        });
    }
    #[gpui_kit::test]
    fn audit_track_pointer_and_keyboard_activation(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["song"])), cx)
            })
        });
        while cmd.pop().is_some() {}
        let pos = cx.update(|_, cx| v.read(cx).row_bounds.borrow()[&0].center());
        cx.simulate_click(pos, Modifiers::default());
        assert!(cmd.pop().is_none(), "single pointer click must only select");
        for key in ["enter", "space"] {
            full_key(cx, key);
            assert_eq!(
                cmd.pop(),
                Some(UiCommand::Activate {
                    generation: 1,
                    row: 0,
                    card: None
                })
            );
            assert!(cmd.pop().is_none());
        }
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: pos,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: pos,
            modifiers: Modifiers::default(),
            click_count: 2,
        });
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Activate {
                generation: 1,
                row: 0,
                card: None
            })
        );
        assert!(cmd.pop().is_none());
    }
    #[gpui_kit::test]
    fn audit_search_enter_does_not_submit_marked_ime_text(cx: &mut TestAppContext) {
        use gpui_kit::EntityInputHandler;
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            let input = v.read(cx).search.clone();
            input.focus_handle(cx).focus(w, cx);
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "\u{306b}", Some(1..1), w, cx)
            });
        });
        while cmd.pop().is_some() {}
        full_key(cx, "enter");
        let actual = cmd.pop();
        assert!(
            actual.is_none(),
            "Enter during IME composition submitted {actual:?}"
        );
    }
    #[gpui_kit::test]
    fn fix1_pin_updates_and_like_updates_refresh_open_partial_context_menus(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, _cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.suggestions.as_mut().unwrap().rows[0].id = "VLPLfixture".into();
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 3usize).into())
                    .unwrap()
                    .label(),
                Some("Unpin from sidebar")
            )
        });
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Pinned(vec![]), cx)));
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 3usize).into())
                    .unwrap()
                    .label(),
                Some("Pin to sidebar")
            )
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.page = None;
                let row = &mut s.suggestions.as_mut().unwrap().rows[0];
                row.id = "song".into();
                row.kind = RowKind::Song;
                s.like_known(0, "song", Some(true), cx);
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Remove from liked songs")
            )
        });
        cx.update(|_, cx| v.update(cx, |s, cx| s.like_known(0, "song", Some(false), cx)));
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Add to liked songs")
            )
        });
    }

    #[gpui_kit::test]
    fn fix1_ime_enter_with_active_suggestion_and_after_commit(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        for active in [false, true] {
            cx.update(|w, cx| {
                let input = v.read(cx).search.clone();
                input.focus_handle(cx).focus(w, cx);
                input.update(cx, |i, cx| {
                    i.replace_and_mark_text_in_range(None, "\u{306b}", Some(1..1), w, cx)
                });
            });
            if active {
                suggest(&v, cx, false);
                cx.update(|_, cx| v.update(cx, |s, _| s.suggestion_selected = Some(0)));
            }
            while cmd.pop().is_some() {}
            full_key(cx, "enter");
            assert!(cmd.pop().is_none());
            cx.update(|w, cx| {
                v.read(cx).search.clone().update(cx, |i, cx| {
                    i.replace_text_in_range(None, "committed", w, cx)
                })
            });
            while cmd.pop().is_some() {}
            full_key(cx, "enter");
            assert!(
                matches!(cmd.pop(),Some(UiCommand::SearchSubmitted(q)) if q.contains("committed"))
            );
            assert!(cmd.pop().is_none());
        }
    }

    #[gpui_kit::test]
    fn fix1_filter_and_playlist_editor_enter_wait_for_composition(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["song"])), cx);
                s.apply(
                    UiUpdate::Filter(ytm_app_runtime::vm::filter::View {
                        visit: 1,
                        label: "Filter songs",
                        first_row: Some(0),
                        ..Default::default()
                    }),
                    cx,
                );
            })
        });
        for dialog in [false, true] {
            if dialog {
                cx.update(|_, cx| {
                    v.update(cx, |s, cx| {
                        s.apply(UiUpdate::Dialog(DialogView::AddToPlaylist(vec![])), cx)
                    })
                });
            }
            let input = cx.update(|_, cx| {
                if dialog {
                    v.read(cx).playlist_name.clone()
                } else {
                    v.read(cx).filter_input.clone()
                }
            });
            cx.update(|w, cx| {
                input.focus_handle(cx).focus(w, cx);
                input.update(cx, |i, cx| {
                    i.replace_and_mark_text_in_range(None, "\u{306b}", Some(1..1), w, cx)
                });
            });
            while cmd.pop().is_some() {}
            full_key(cx, "enter");
            assert!(cmd.pop().is_none());
            cx.update(|w, cx| assert!(input.focus_handle(cx).is_focused(w)));
            cx.update(|w, cx| {
                input.update(cx, |i, cx| {
                    i.replace_text_in_range(None, "committed", w, cx)
                })
            });
            while cmd.pop().is_some() {}
            full_key(cx, "enter");
            if dialog {
                assert_eq!(
                    cmd.pop(),
                    Some(UiCommand::CreatePlaylist("committed".into()))
                );
            } else {
                cx.update(|w, cx| assert!(v.read(cx).content_focus.is_focused(w)));
            }
        }
    }

    #[gpui_kit::test]
    fn fix1_max_suggestions_reveal_scaled_and_hover_does_not_scroll(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        for scale in [1., 1.75] {
            cx.update(|w, _| w.set_scale_factor(scale));
            cx.simulate_resize(size(px(900.), px(320.)));
            suggest(&v, cx, true);
            for _ in 0..10 {
                full_key(cx, "down");
            }
            cx.update(|w, cx| {
                let s = v.read(cx);
                let b = find(w, &[], &("suggestion-item", 2usize).into())
                    .unwrap()
                    .bounds();
                let list = s.suggestion_scroll.bounds();
                assert!(
                    b.top() >= list.top() && b.bottom() <= list.bottom(),
                    "{scale}: {b:?} outside {list:?}"
                );
                assert_eq!(
                    find(w, &[], &("suggestion-option", 9usize).into())
                        .unwrap()
                        .selected(),
                    Some(true)
                );
            });
            let offset = cx.update(|_, cx| v.read(cx).suggestion_scroll.offset());
            cx.simulate_event(MouseMoveEvent {
                position: point(px(170.), px(60.)),
                pressed_button: None,
                modifiers: Modifiers::default(),
            });
            cx.update(|_, cx| assert_eq!(v.read(cx).suggestion_scroll.offset(), offset));
            full_key(cx, "up");
            cx.update(|w, _| {
                assert_eq!(
                    find(w, &[], &("suggestion-option", 8usize).into())
                        .unwrap()
                        .selected(),
                    Some(true)
                );
                assert_eq!(
                    find(w, &[], &("suggestion-option", 9usize).into())
                        .unwrap()
                        .selected(),
                    Some(false)
                );
            });
            for _ in 0..9 {
                full_key(cx, "up");
            }
            cx.update(|w, cx| {
                let b = find(w, &[], &("suggestion", 0usize).into())
                    .unwrap()
                    .bounds();
                let list = v.read(cx).suggestion_scroll.bounds();
                assert!(b.top() >= list.top() && b.bottom() <= list.bottom());
            });
        }
    }

    #[gpui_kit::test]
    fn fix1_menu_key_pointer_and_uia_anchor_dispatch_current_suggestion_generation(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        suggest(&v, cx, false);
        for key in ["menu", "shift-f10"] {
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
            full_key(cx, key);
            cx.update(|_, cx| {
                let s = v.read(cx);
                assert_eq!(
                    s.popup.as_ref().unwrap().read(cx).anchor,
                    Some(s.suggestion_bounds.borrow()[&0].bottom_left())
                );
            });
            full_key(cx, "escape");
        }
        let pos = cx.update(|w, _| {
            find(w, &[], &("suggestion-item", 0usize).into())
                .unwrap()
                .bounds()
                .center()
        });
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Right,
            position: pos,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Right,
            position: pos,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
        cx.update(|_, cx| {
            assert_eq!(
                v.read(cx).popup.as_ref().unwrap().read(cx).anchor,
                Some(pos)
            )
        });
        while cmd.pop().is_some() {}
        for _ in 0..3 {
            full_key(cx, "down");
        }
        full_key(cx, "enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::SuggestionMenu {
                generation: 3,
                index: 0,
                action: "pin".into()
            })
        );
        assert!(cmd.pop().is_none());
    }
}

#[cfg(test)]
mod round2_audit_probes {
    use super::super::regressions::setup;
    use super::tests::page;
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    use ytm_app_runtime::vm::search::SuggestionsView;

    #[gpui_kit::test]
    fn r2_known_liked_suggestion_survives_unrelated_page(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let mut first = page(1, 1, &["song"]);
                first.liked.insert("song".into());
                let row = match first.rows[0].clone() {
                    FlatRow::Row { row, .. } => row,
                    _ => unreachable!(),
                };
                s.apply(UiUpdate::Page(first), cx);
                s.like_known(0, "song", Some(true), cx);
                s.apply(UiUpdate::Page(page(2, 2, &["unrelated"])), cx);
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 3,
                        view: Some(SuggestionsView {
                            queries: vec!["query".into()],
                            rows: vec![row],
                        }),
                    },
                    cx,
                );
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Remove from liked songs"),
                "known liked song was forgotten by an unrelated Page; Like toggles it to unlike"
            )
        });
    }

    #[gpui_kit::test]
    fn r2_liked_current_track_suggestion_uses_runtime_knowledge(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let row = match page(1, 1, &["song"]).rows.remove(0) {
                    FlatRow::Row { row, .. } => row,
                    _ => unreachable!(),
                };
                s.apply(UiUpdate::Page(page(1, 1, &["unrelated"])), cx);
                let mut now = s.now.clone();
                now.video_id = "song".into();
                now.has_track = true;
                now.liked = true;
                s.like_known(0, "song", Some(true), cx);
                s.apply(UiUpdate::Now(now), cx);
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 3,
                        view: Some(SuggestionsView {
                            queries: vec!["query".into()],
                            rows: vec![row],
                        }),
                    },
                    cx,
                );
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Remove from liked songs")
            )
        });
    }
    #[gpui_kit::test]
    fn r2_like_context_reconciles_false_append_now_and_account_clear(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["song"])), cx);
                s.like_known(0, "other", Some(true), cx);
                s.like_known(0, "song", Some(true), cx);
                s.like_known(0, "song", Some(false), cx);
                s.apply(UiUpdate::Page(page(2, 2, &["song"])), cx);
                assert_eq!(s.liked.get("song"), Some(&false));
                assert_eq!(s.liked.get("other"), Some(&true));
                s.like_known(0, "append", Some(true), cx);
                s.apply(
                    UiUpdate::Append {
                        generation: 2,
                        rows: page(2, 2, &["append"]).rows,
                        liked: ["append".into()].into(),
                    },
                    cx,
                );
                assert_eq!(s.liked.get("append"), Some(&true));
                let mut now = s.now.clone();
                now.video_id = "song".into();
                now.has_track = true;
                now.liked = true;
                s.like_known(0, "song", Some(true), cx);
                s.apply(UiUpdate::Now(now.clone()), cx);
                assert!(s.page.as_ref().unwrap().liked.contains("song"));
                now.liked = false;
                s.like_known(0, "song", Some(false), cx);
                s.apply(UiUpdate::Now(now), cx);
                assert_eq!(s.liked.get("song"), Some(&false));
                assert!(!s.page.as_ref().unwrap().liked.contains("song"));
                let row = match page(1, 1, &["unknown"]).rows.remove(0) {
                    FlatRow::Row { row, .. } => row,
                    _ => unreachable!(),
                };
                assert_eq!(
                    menu_entries(&row, false, s.liked.get("unknown").copied(), false, false)[4].0,
                    "Like / unlike"
                );
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 3,
                        view: Some(SuggestionsView {
                            queries: vec![],
                            rows: vec![row],
                        }),
                    },
                    cx,
                );
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Like / unlike")
            )
        });
        cx.update(|_, cx| v.update(cx, |s, cx| s.like_known(0, "unknown", Some(true), cx)));
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Remove from liked songs")
            )
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.account_changed(2, cx);
                assert!(s.liked.is_empty());
                let mut now = s.now.clone();
                now.video_id = "old".into();
                now.has_track = true;
                now.liked = true;
                s.apply(UiUpdate::Now(now), cx);
                assert!(s.liked.is_empty());
            })
        });
    }

    #[gpui_kit::test]
    fn r2_suggestion_pointer_and_enter_activate_selected_and_unselected_once(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        for selected in [false, true] {
            for media in [false, true] {
                for keyboard in [false, true] {
                    let choice = usize::from(media);
                    cx.update(|w, cx| {
                        v.update(cx, |s, cx| {
                            let row = match page(1, 1, &["song"]).rows.remove(0) {
                                FlatRow::Row { row, .. } => row,
                                _ => unreachable!(),
                            };
                            s.apply(
                                UiUpdate::Suggestions {
                                    generation: 3,
                                    view: Some(SuggestionsView {
                                        queries: vec!["query".into()],
                                        rows: vec![row],
                                    }),
                                },
                                cx,
                            );
                            s.suggestion_selected = selected.then_some(choice);
                            s.search.focus_handle(cx).focus(w, cx);
                        })
                    });
                    while cmd.pop().is_some() {}
                    let id: ElementId = (
                        if media {
                            "suggestion-item"
                        } else {
                            "suggestion"
                        },
                        0usize,
                    )
                        .into();
                    if keyboard {
                        for _ in 0..40 {
                            if cx.update(|w, _| find(w, &[], &id).unwrap().focused() == Some(true))
                            {
                                break;
                            }
                            super::super::regressions::full_key(cx, "tab");
                        }
                        cx.update(|w, _| {
                            assert_eq!(find(w, &[], &id).unwrap().focused(), Some(true))
                        });
                        super::super::regressions::full_key(cx, "enter");
                    } else {
                        let pos = cx.update(|w, _| find(w, &[], &id).unwrap().bounds().center());
                        cx.simulate_click(pos, Modifiers::default());
                    }
                    assert_eq!(
                        cmd.pop(),
                        Some(if media {
                            UiCommand::SuggestionItem(0, 3)
                        } else {
                            UiCommand::SuggestionQuery(0, 3)
                        })
                    );
                    assert!(cmd.pop().is_none());
                }
            }
        }
    }
}
#[cfg(test)]
mod round3_audit_probes {
    use super::super::regressions::{full_key, setup};
    use super::tests::page;
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    use ytm_app_runtime::vm::search::SuggestionsView;
    fn apply_trace(
        s: &mut View,
        updates: Vec<ytm_app_runtime::vm::model::tests::Recorded>,
        cx: &mut Context<View>,
    ) {
        use ytm_app_runtime::vm::model::tests::Recorded;
        for update in updates {
            match update {
                Recorded::LikeKnown(epoch, id, liked) => s.like_known(epoch, &id, liked, cx),
                Recorded::LikesReset(epoch) => s.likes_reset(epoch, cx),
                Recorded::Update(u) => s.apply(*u, cx),
                Recorded::Account(epoch) => s.account_changed(epoch, cx),
                _ => {}
            }
        }
    }
    fn song() -> Row {
        match page(1, 1, &["aaaaaaaaaaa"]).rows.remove(0) {
            FlatRow::Row { row, .. } => row,
            _ => unreachable!(),
        }
    }
    #[gpui_kit::test]
    fn r3_later_volume_snapshot_cannot_contradict_runtime_like(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let (trace, snapshot, target) = {
            let _guard = rt.enter();
            ytm_app_runtime::vm::model::tests::r3_passive_now_trace()
        };
        // LS-R1-002: the runtime's own Now projection now follows the Liked page's knowledge
        // too (it stayed false before); the toggle still unlikes.
        assert!(snapshot && !target);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                apply_trace(s, trace, cx);
                assert!(s.now.liked);
                assert!(s.page.as_ref().unwrap().liked.contains("aaaaaaaaaaa"));
                assert_eq!(s.current_like_label(), "Like");
                assert_eq!(s.current_like().0, Some(true));
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 5,
                        view: Some(SuggestionsView {
                            queries: vec![],
                            rows: vec![song()],
                        }),
                    },
                    cx,
                );
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w,_|{
            let label=find(w,&[],&("popup-choice",4usize).into()).unwrap().label().map(str::to_owned);
            println!("R3 later Now menu={label:?}, actual runtime toggles to liked={target}");
            assert_eq!(label.as_deref(),Some("Remove from liked songs"),"later non-like Now overwrote authoritative Page like; runtime toggle actually unlikes");
        });
    }
    #[gpui_kit::test]
    fn r3_passive_capacity_does_not_leave_a_false_remove_label(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let (trace, target) = {
            let _guard = rt.enter();
            ytm_app_runtime::vm::model::tests::r3_passive_capacity_trace()
        };
        assert!(target);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                apply_trace(s, trace, cx);
                assert!(s.liked.len() <= ytm_app_runtime::vm::likes::MAX_KNOWN);
                assert!(!s.liked.contains_key("aaaaaaaaaaa"));
                s.apply(UiUpdate::Page(page(100, 100, &["unrelated"])), cx);
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 105,
                        view: Some(SuggestionsView {
                            queries: vec![],
                            rows: vec![song()],
                        }),
                    },
                    cx,
                );
                s.suggestion_menu(0, w, cx);
            })
        });
        cx.update(|w, _| {
            let label = find(w, &[], &("popup-choice", 4usize).into())
                .unwrap()
                .label()
                .map(str::to_owned);
            println!("R3 capacity menu={label:?}, actual runtime toggles to liked={target}");
            assert_eq!(
                label.as_deref(),
                Some("Like / unlike"),
                "runtime forgets passive true at capacity, view retains it forever"
            );
        });
    }
    #[gpui_kit::test]
    fn r3_runtime_rapid_toggle_retry_and_failure_remain_consistent(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let trace = rt.block_on(ytm_app_runtime::vm::model::tests::r3_rapid_failure_trace());
        for (updates, expected) in trace {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    apply_trace(s, updates, cx);
                    assert_eq!(s.liked.get("aaaaaaaaaaa"), Some(&expected));
                    assert_eq!(
                        s.page.as_ref().unwrap().liked.contains("aaaaaaaaaaa"),
                        expected
                    );
                })
            });
        }
    }
    #[gpui_kit::test]
    fn r3_stale_page_append_and_suggestions_do_not_change_new_context(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.like_known(0, "aaaaaaaaaaa", Some(true), cx);
                let mut p = page(2, 10, &["aaaaaaaaaaa"]);
                p.liked.insert("aaaaaaaaaaa".into());
                s.apply(UiUpdate::Page(p), cx);
                s.apply(UiUpdate::Page(page(1, 9, &["aaaaaaaaaaa"])), cx);
                s.apply(
                    UiUpdate::Append {
                        generation: 9,
                        rows: page(1, 9, &["aaaaaaaaaaa"]).rows,
                        liked: Default::default(),
                    },
                    cx,
                );
                assert_eq!(s.liked.get("aaaaaaaaaaa"), Some(&true));
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 12,
                        view: Some(SuggestionsView {
                            queries: vec!["new".into()],
                            rows: vec![],
                        }),
                    },
                    cx,
                );
                s.apply(
                    UiUpdate::Suggestions {
                        generation: 11,
                        view: Some(SuggestionsView {
                            queries: vec!["old".into()],
                            rows: vec![],
                        }),
                    },
                    cx,
                );
                s.search.focus_handle(cx).focus(w, cx);
            })
        });
        cx.update(|w, cx| v.read(cx).search.focus_handle(cx).focus(w, cx));
        while cmd.pop().is_some() {}
        full_key(cx, "down");
        full_key(cx, "enter");
        assert_eq!(cmd.pop(), Some(UiCommand::SuggestionQuery(0, 12)));
        assert!(cmd.pop().is_none());
    }

    #[gpui_kit::test]
    fn r3_fragments_never_supply_authority_and_reset_clears_all_surfaces(cx: &mut TestAppContext) {
        let (v, cx, _, _) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &["song"]);
                p.liked.insert("song".into());
                s.apply(UiUpdate::Page(p), cx);
                let mut now = s.now.clone();
                now.video_id = "song".into();
                now.has_track = true;
                now.liked = true;
                s.apply(UiUpdate::Now(now), cx);
                s.apply(
                    UiUpdate::RowLiked {
                        video_id: "song".into(),
                        liked: true,
                    },
                    cx,
                );
                assert!(s.liked.is_empty() && !s.now.liked);
                assert_eq!(s.current_like_label(), "Like / unlike");
                s.like_known(0, "song", Some(true), cx);
                assert!(s.now.liked && s.page.as_ref().unwrap().liked.contains("song"));
                assert_eq!(s.current_like_label(), "Like");
                assert_eq!(s.current_like().0, Some(true));
                s.likes_reset(0, cx);
                assert!(
                    s.liked.is_empty() && !s.now.liked && s.page.as_ref().unwrap().liked.is_empty()
                );
                assert_eq!(s.current_like_label(), "Like / unlike");
                s.like_known(0, "song", Some(false), cx);
                assert_eq!(s.current_like_label(), "Like");
                assert_eq!(s.current_like().0, Some(false));
                s.like_known(0, "song", None, cx);
                assert_eq!(s.current_like_label(), "Like / unlike");
                s.account_changed(2, cx);
                s.like_known(1, "old", Some(true), cx);
                assert!(s.liked.is_empty());
                s.like_known(2, "new", Some(false), cx);
                s.likes_reset(1, cx);
                assert_eq!(s.liked.get("new"), Some(&false));
            })
        });
    }
}

#[cfg(test)]
mod round4_audit_probes {
    //! P114B-R4-001: between a capacity reset and the owned-value replay, the row heart
    //! must use neutral wording; after the replay, labels match the runtime toggle.
    use super::super::regressions::setup;
    use super::tests::page;
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    use ytm_app_runtime::vm::model::tests::Recorded;

    fn apply(s: &mut View, events: Vec<Recorded>, cx: &mut Context<View>) {
        for event in events {
            match event {
                Recorded::LikeKnown(e, id, x) => s.like_known(e, &id, x, cx),
                Recorded::LikesReset(e) => s.likes_reset(e, cx),
                Recorded::Account(e) => s.account_changed(e, cx),
                Recorded::Mutations(e, n) => s.mutations_pending(e, n, cx),
                Recorded::Update(x) => s.apply(*x, cx),
                _ => {}
            }
        }
    }

    #[gpui_kit::test]
    fn r4_reset_replay_gap_row_label_must_be_neutral(cx: &mut TestAppContext) {
        let (v, cx, cmd, rt) = setup(cx);
        let (prefix, _tail, target) =
            rt.block_on(ytm_app_runtime::vm::model::tests::r4_reset_during_flight_trace());
        assert!(
            !target,
            "control: the runtime's next toggle unlikes the owned true"
        );
        let id = cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                apply(s, prefix, cx);
                assert!(!s.liked.contains_key("aaaaaaaaaaa"));
                let item = s
                    .items
                    .iter()
                    .find(|i| i.video_id == "aaaaaaaaaaa")
                    .unwrap();
                ElementId::from(SharedString::from(format!("row-like:{}", item.id)))
            })
        });
        let (label, pos) = cx.update(|w, _| {
            let button = find(w, &[], &id).expect("visible row heart");
            (button.label().unwrap().to_owned(), button.bounds().center())
        });
        while cmd.pop().is_some() {}
        cx.simulate_click(pos, Modifiers::default());
        let command = cmd.pop().unwrap();
        assert!(matches!(command, UiCommand::Menu { ref action, .. } if action == "like"));
        assert!(cmd.pop().is_none(), "exactly one command");
        assert!(
            label.starts_with("Like / unlike:"),
            "unknown state must use neutral wording; label={label}"
        );
    }

    #[gpui_kit::test]
    fn r4_reset_replay_gap_menu_and_completed_replay_are_correct(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let (prefix, tail, target) =
            rt.block_on(ytm_app_runtime::vm::model::tests::r4_reset_during_flight_trace());
        assert!(!target);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                apply(s, prefix, cx);
                let row = match page(10, 10, &["aaaaaaaaaaa"]).rows.remove(0) {
                    FlatRow::Row { row, .. } => row,
                    _ => unreachable!(),
                };
                assert_eq!(
                    menu_entries(&row, false, s.liked.get(&row.id).copied(), false, false)[4].0,
                    "Like / unlike"
                );
                apply(s, tail, cx);
                assert_eq!(s.liked.get("aaaaaaaaaaa"), Some(&true));
                assert!(s.page.as_ref().unwrap().liked.contains("aaaaaaaaaaa"));
                let row_index = s
                    .items
                    .iter()
                    .position(|i| i.video_id == "aaaaaaaaaaa")
                    .unwrap();
                s.open_track_menu(row_index, w, cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &("popup-choice", 4usize).into())
                    .unwrap()
                    .label(),
                Some("Remove from liked songs")
            )
        });
    }
}
#[cfg(test)]
mod liked_listing {
    use super::super::regressions::setup;
    use super::*;
    use core::prelude::v1::test;
    use ytm_app_runtime::vm::model::tests::Recorded;

    fn apply(s: &mut View, updates: Vec<Recorded>, cx: &mut Context<View>) {
        for update in updates {
            match update {
                Recorded::LikeKnown(epoch, id, liked) => s.like_known(epoch, &id, liked, cx),
                Recorded::LikesReset(epoch) => s.likes_reset(epoch, cx),
                Recorded::LikePending(epoch, id, p) => s.like_pending(epoch, &id, p, cx),
                Recorded::Update(u) => s.apply(*u, cx),
                Recorded::Account(epoch) => s.account_changed(epoch, cx),
                _ => {}
            }
        }
    }

    /// LS-R2-005 (owner: "need to double like to see it update the playlist"): liking the
    /// playing song while Liked Music is open lists it at the top without navigation or a
    /// manual refresh, with a filled heart; a failed write removes it again.
    #[gpui_kit::test]
    fn a_like_appears_on_the_open_liked_page_and_rolls_back(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let (liked, rolled_back) =
            rt.block_on(ytm_app_runtime::vm::model::tests::liked_page_provisional_trace());
        let ids = |s: &View| {
            s.items
                .iter()
                .filter(|i| !i.video_id.is_empty())
                .map(|i| i.video_id.clone())
                .collect::<Vec<_>>()
        };
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                apply(s, liked, cx);
                assert_eq!(ids(s), ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
                assert!(s.page.as_ref().unwrap().liked.contains("aaaaaaaaaaa"));
                apply(s, rolled_back, cx);
                assert_eq!(ids(s), ["bbbbbbbbbbb"]);
            })
        });
    }

    /// LS-R2-004: a passive LikeIndex overflow keeps the spinner of a click whose lookup is
    /// still held; its completion clears it, and so does an account change.
    #[gpui_kit::test]
    fn passive_overflow_keeps_a_held_click_pending(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let (held, done) =
            rt.block_on(ytm_app_runtime::vm::model::tests::held_lookup_overflow_trace());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                apply(s, held, cx);
                assert!(
                    s.like_pending.contains("aaaaaaaaaaa"),
                    "reset kept the spinner"
                );
                apply(s, done, cx);
                assert!(
                    !s.like_pending.contains("aaaaaaaaaaa"),
                    "completion clears it"
                );
                s.like_pending(s.account_epoch, "bbbbbbbbbbb", true, cx);
                s.account_changed(s.account_epoch + 1, cx);
                assert!(s.like_pending.is_empty(), "an account change clears it");
            })
        });
    }

    /// Owner report (redesign r2): every row of Liked Music showed the same outline heart.
    /// The painted heart must follow the runtime's like knowledge, row by row, with one click
    /// unliking at once and a failed request restoring the filled heart.
    #[gpui_kit::test]
    fn liked_rows_paint_a_filled_heart_that_follows_one_click(cx: &mut TestAppContext) {
        let (v, cx, _cmd, rt) = setup(cx);
        let mut steps = rt
            .block_on(ytm_app_runtime::vm::model::tests::liked_listing_trace())
            .into_iter();
        cx.update(|w, _| w.simulate_a11y_activation());
        let paint = |cx: &mut VisualTestContext, updates| {
            cx.update(|_, cx| v.update(cx, |s, cx| apply(s, updates, cx)));
            cx.run_until_parked();
            cx.update(|w, cx| w.draw(cx).clear(cx));
            let tree = cx.update(|w, _| w.debug_a11y_tree_json().expect("accessibility tree"));
            let ids: Vec<_> = cx.update(|_, cx| {
                v.read(cx)
                    .items
                    .iter()
                    .filter(|i| i.track)
                    .map(|i| (i.video_id.clone(), i.id.clone()))
                    .collect()
            });
            ids.into_iter()
                .map(|(video, id)| {
                    let selector = |p: &str| -> &'static str {
                        Box::leak(format!("{p}heart:row-like:{id}").into_boxed_str())
                    };
                    let filled = cx.debug_bounds(selector("liked-")).is_some();
                    let outline = cx.debug_bounds(selector("")).is_some();
                    assert!(filled != outline, "{video}: exactly one painted heart");
                    // LS-R1-007: a known state is a toggle with a stable name.
                    let node = a11y_node(&tree, &format!("row-like:{id}"));
                    assert_eq!(
                        node["toggled"].as_str(),
                        Some(if filled { "True" } else { "False" }),
                        "{video}: {node}"
                    );
                    assert!(node["label"].as_str().unwrap().starts_with("Like: "));
                    (video, filled)
                })
                .collect::<Vec<_>>()
        };
        let liked = |ids: &[(&str, bool)]| {
            ids.iter()
                .map(|(id, liked)| ((*id).to_owned(), *liked))
                .collect::<Vec<_>>()
        };
        let (a, b, c) = ("aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc");
        // The disk-cached listing already paints every song as liked.
        let cached = paint(cx, steps.next().unwrap());
        assert_eq!(cached, liked(&[(a, true), (b, true), (c, true)]));
        // The fresh listing replaces it; no stale row or heart remains.
        let fresh = paint(cx, steps.next().unwrap());
        assert_eq!(fresh, liked(&[(a, true), (b, true)]));
        cx.update(|_, cx| assert!(!v.read(cx).liked.contains_key(c)));
        // One click: the heart empties at once, before the request completes.
        let clicked = paint(cx, steps.next().unwrap());
        assert_eq!(clicked, liked(&[(a, true), (b, false)]));
        // The request failed: the filled heart is restored and the failure is announced.
        let rolled_back = paint(cx, steps.next().unwrap());
        assert_eq!(rolled_back, liked(&[(a, true), (b, true)]));
        cx.update(|_, cx| assert!(!v.read(cx).toast.is_empty()));
        // Unknown and waiting on its lookup: a plain button with neutral wording.
        let row = cx.update(|_, cx| {
            let s = v.read(cx);
            s.items.iter().find(|i| i.video_id == b).unwrap().id.clone()
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.like_known(0, b, None, cx);
                s.like_pending(0, b, true, cx);
            })
        });
        cx.run_until_parked();
        cx.update(|w, cx| w.draw(cx).clear(cx));
        let tree = cx.update(|w, _| w.debug_a11y_tree_json().unwrap());
        let node = a11y_node(&tree, &format!("row-like:{row}"));
        assert!(node.get("toggled").is_none(), "{node}");
        assert!(
            node["label"]
                .as_str()
                .unwrap()
                .starts_with("Like / unlike: ")
        );
    }

    /// The `aria` section of the first accessibility node whose element id contains `element`.
    fn a11y_node(json: &str, element: &str) -> serde_json::Value {
        fn walk(v: &serde_json::Value, element: &str) -> Option<serde_json::Value> {
            match v {
                serde_json::Value::Object(map) => {
                    if map
                        .get("element_id")
                        .and_then(|e| e.as_str())
                        .is_some_and(|e| e.contains(element))
                    {
                        return map.get("aria").cloned();
                    }
                    map.values().find_map(|v| walk(v, element))
                }
                serde_json::Value::Array(items) => items.iter().find_map(|v| walk(v, element)),
                _ => None,
            }
        }
        walk(&serde_json::from_str(json).unwrap(), element)
            .unwrap_or_else(|| panic!("no accessibility node for {element}"))
    }
}
