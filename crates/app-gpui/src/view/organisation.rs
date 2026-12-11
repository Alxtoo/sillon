use super::*;
use crate::components::popup::{Dismiss, Popup};
use ytm_app_runtime::vm::{organisation as org, rows::RowKind};

#[cfg(test)]
#[path = "organisation_tests.rs"]
mod tests;

fn choices(editor: &org::Editor) -> Vec<(String, &'static str, String)> {
    let mut result = vec![("Cancel".into(), "cancel", String::new())];
    if editor.kind == "tags" {
        result.push(("Add tag".into(), "add-tag", String::new()));
        result.extend(
            editor
                .tags
                .iter()
                .map(|tag| (format!("Remove tag {tag}"), "remove-tag", tag.clone())),
        );
    }
    result.extend(editor.choices.iter().map(|(id, text)| {
        if editor.kind == "tags" {
            (format!("Suggested tag {text}"), "add-tag", text.clone())
        } else {
            (text.clone(), "choose", id.clone())
        }
    }));
    if editor.kind != "move" {
        result.push((
            if editor.kind == "delete" {
                "Confirm delete"
            } else {
                "Save"
            }
            .into(),
            "submit",
            String::new(),
        ));
    }
    result
}

pub(super) fn menu(kind: RowKind, pinned: bool) -> Vec<(&'static str, &'static str)> {
    match kind {
        RowKind::Playlist => vec![
            ("Move to folder…", "folder-move"),
            ("Edit tags…", "tags-edit"),
        ],
        RowKind::UnavailablePlaylist => vec![("Remove from folder", "folder-remove")],
        RowKind::Folder => vec![
            ("Rename", "folder-rename"),
            (if pinned { "Unpin" } else { "Pin" }, "folder-pin"),
            ("Move up", "folder-up"),
            ("Move down", "folder-down"),
            ("Delete", "folder-delete"),
        ],
        _ => vec![],
    }
}

impl View {
    fn invalidate_organisation_popup(&mut self, cx: &App) {
        if self.organisation_popup.take().is_some() {
            self.popup_subscription = None;
            self.organisation_opener = self.popup.as_ref().map(|p| p.read(cx).restore.clone());
        }
    }

    pub(super) fn apply_organisation(&mut self, view: org::View, cx: &App) {
        let previous = self.organisation.dialog.as_ref();
        if let Some(editor) = &view.dialog {
            let new_editor = previous.is_none_or(|old| {
                old.kind != editor.kind || old.id != editor.id || old.revision != editor.revision
            });
            if new_editor
                || previous.is_some_and(|old| {
                    self.organisation_input.read(cx).value().as_ref() == old.value
                })
            {
                self.organisation_value_sync = Some(editor.value.clone());
            }
        }
        if previous.map(|e| (&e.kind, &e.id, e.revision))
            != view.dialog.as_ref().map(|e| (&e.kind, &e.id, e.revision))
        {
            // Invalidate before repaint: an old popup can still emit in this frame.
            self.invalidate_organisation_popup(cx);
        }
        self.organisation = view;
        self.organisation_dirty = true;
    }

    pub(super) fn organisation_action(
        &mut self,
        action: &str,
        id: &str,
        value: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.organisation.visible {
            return;
        }
        if matches!(
            action,
            "cancel" | "submit" | "choose" | "value" | "add-tag" | "remove-tag"
        ) {
            let Some(editor) = &self.organisation.dialog else {
                return;
            };
            let key = (
                editor.kind.clone(),
                editor.id.clone(),
                self.filter.visit,
                self.account_epoch,
                editor.revision,
            );
            if self.organisation_popup.as_ref() != Some(&key) {
                return;
            }
            self.send(
                UiCommand::OrganisationEditor {
                    action: action.into(),
                    id: id.into(),
                    value: value.into(),
                    visit: key.2,
                    epoch: key.3,
                    revision: key.4,
                },
                cx,
            );
            if action == "cancel" {
                self.invalidate_organisation_popup(cx);
            }
            return;
        }
        if matches!(action, "tag" | "apply" | "sort" | "clear-filter") {
            // A filter visit resets the list, but only Navigation may change bookmarks.
            self.pending_focus = false;
        }
        self.send(
            UiCommand::Organisation(action.into(), id.into(), value.into(), self.filter.visit),
            cx,
        );
    }

    pub(super) fn sync_organisation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, title, seq, epoch, restore)) = self.organisation_delete.take() {
            self.confirm_saved_filter(id, title, seq, epoch, restore, w, cx);
        }
        if let Some(text) = self.organisation_filter_sync.take() {
            self.filter_input
                .update(cx, |s, cx| s.set_value(text, w, cx));
        }
        if !self.organisation_dirty || self.failed.is_some() {
            return;
        }
        self.organisation_dirty = false;
        if !self.filter.label.is_empty() {
            self.filter_input
                .update(cx, |s, cx| s.set_placeholder(self.filter.label, w, cx));
        }
        let Some(editor) = self.organisation.dialog.clone() else {
            if (self.organisation_popup.take().is_some()
                || self.organisation_opener.take().is_some())
                && let Some(popup) = self.popup.take()
            {
                let p = popup.read(cx);
                if p.focus.contains_focused(w, cx) || w.focused(cx).is_none() {
                    p.restore.clone().focus(w, cx);
                }
                self.popup_subscription = None;
            }
            return;
        };
        let key = (
            editor.kind.clone(),
            editor.id.clone(),
            self.filter.visit,
            self.account_epoch,
            editor.revision,
        );
        let actions = choices(&editor);
        let labels: Vec<String> = actions.iter().map(|(text, _, _)| text.clone()).collect();
        let new = self.organisation_popup.as_ref() != Some(&key) || self.popup.is_none();
        if new {
            let restore = self
                .organisation_opener
                .take()
                .or_else(|| {
                    self.organisation_popup
                        .as_ref()
                        .and(self.popup.as_ref())
                        .map(|p| p.read(cx).restore.clone())
                })
                .unwrap_or_else(|| w.focused(cx).unwrap_or_else(|| self.content_focus.clone()));
            let popup = cx.new(|cx| {
                Popup::new(
                    &editor.title,
                    &labels.iter().map(String::as_str).collect::<Vec<_>>(),
                    true,
                    restore,
                    self.tokens.clone(),
                    w,
                    cx,
                )
            });
            self.popup = Some(popup);
            self.organisation_popup = Some(key.clone());
            self.menu_target = None;
            self.pending_focus = false;
        }
        let input = !matches!(editor.kind.as_str(), "delete" | "move");
        if input {
            self.organisation_input.update(cx, |s, cx| {
                s.set_placeholder(
                    if editor.kind == "tags" {
                        "New playlist tag"
                    } else {
                        &editor.title
                    },
                    w,
                    cx,
                );
            });
            if let Some(value) = self.organisation_value_sync.take() {
                self.organisation_input.update(cx, |s, cx| {
                    if s.value().as_ref() != value {
                        s.set_value(value, w, cx);
                    }
                });
            }
        }
        let popup = self.popup.as_ref().unwrap().clone();
        popup.update(cx, |p, cx| {
            p.keep_open = true;
            p.input_disabled = !self.organisation.enabled;
            p.sync_choices(&actions, w, cx);
            p.input = input.then(|| self.organisation_input.clone());
            p.input_submit = input.then_some(if editor.kind == "tags" {
                1
            } else {
                labels.len() - 1
            });
            p.note = if self.organisation.enabled {
                editor.error.clone()
            } else {
                "Updating…".into()
            };
            p.disabled_choices = if self.organisation.enabled {
                vec![]
            } else {
                (1..labels.len()).collect()
            };
            cx.notify();
        });
        if new && input {
            self.organisation_input.focus_handle(cx).focus(w, cx);
        }
        if new && editor.kind == "move" && self.organisation.enabled && labels.len() > 1 {
            popup.update(cx, |p, cx| p.focus_choice(1, w, cx));
        }
        self.popup_subscription = Some(cx.subscribe(&popup, move |s, _, Dismiss(index), cx| {
            if s.organisation_popup.as_ref() != Some(&key)
                || s.account_epoch != key.3
                || s.filter.visit != key.2
                || s.organisation
                    .dialog
                    .as_ref()
                    .is_none_or(|e| e.kind != key.0 || e.id != key.1 || e.revision != key.4)
            {
                return;
            }
            let (action, id) = index
                .and_then(|i| actions.get(i))
                .map(|(_, a, id)| (*a, id.as_str()))
                .unwrap_or(("cancel", ""));
            if action != "cancel" && !s.organisation.enabled {
                return;
            }
            s.organisation_action(action, id, "", cx);
        }));
    }

    fn organisation_button(
        &self,
        id: &'static str,
        label: &'static str,
        action: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::element(id, label)
            .disabled(
                self.failed.is_some()
                    || !self.organisation.enabled
                    || (action == "save-filter" && !self.organisation.active),
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                s.organisation_opener = w.focused(cx);
                s.organisation_action(action, "", "", cx);
            }))
    }

    pub(super) fn organisation_controls(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.organisation.visible {
            return div().into_any_element();
        }
        let library = self.filter.label == "Filter playlists";
        let mut panel = div()
            .id("organisation-controls")
            .role(Role::Group)
            .aria_label("Playlist organisation")
            .px_4()
            .flex()
            .flex_col()
            .gap_2();
        if library {
            let mut chips = div()
                .id("organisation-chips")
                .test_support()
                .flex()
                .gap_2()
                .w(px(190.))
                .h(px(self.tokens.control + 6.))
                .overflow_x_scroll()
                .track_scroll(&self.organisation_chips_scroll);
            let mut index = 0;
            let focused = w.focused(cx);
            let reveal = focused != self.organisation_chips_focus;
            self.organisation_chips_focus = focused;
            for chip in &self.organisation.chips {
                let id = chip.id.clone();
                let action = if chip.saved { "apply" } else { "tag" };
                let label = format!(
                    "{}: {}",
                    if chip.saved { "Saved filter" } else { "Tag" },
                    chip.text
                );
                let focus = w
                    .use_keyed_state(
                        SharedString::from(format!("org-chip-{action}-{id}")),
                        cx,
                        |_, cx| cx.focus_handle().tab_stop(true),
                    )
                    .read(cx)
                    .clone();
                if reveal && focus.is_focused(w) {
                    self.organisation_chips_scroll.scroll_to_item(index);
                }
                index += 1;
                chips = chips.child(
                    Button::element(
                        SharedString::from(format!("org-{action}-{id}")),
                        chip.text.clone(),
                    )
                    .track_focus(&focus)
                    .accessibility_label(label)
                    .selected(chip.selected)
                    .disabled(!self.organisation.enabled || self.failed.is_some())
                    .when(chip.saved, |b| {
                        let (mouse_id, key_id, mouse_title, key_title) =
                            (id.clone(), id.clone(), chip.text.clone(), chip.text.clone());
                        b.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |s, _, w, cx| {
                                if s.organisation.enabled {
                                    s.saved_filter_menu(&mouse_id, &mouse_title, w, cx);
                                    cx.stop_propagation();
                                }
                            }),
                        )
                        .on_key_down(cx.listener(
                            move |s, e: &KeyDownEvent, w, cx| {
                                if s.organisation.enabled
                                    && (e.keystroke.key == "menu"
                                        || (e.keystroke.key == "f10"
                                            && e.keystroke.modifiers.shift))
                                {
                                    s.saved_filter_menu(&key_id, &key_title, w, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                    })
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.organisation_action(action, &id, "", cx)),
                    ),
                );
                if chip.saved {
                    let id = chip.id.clone();
                    let title = chip.text.clone();
                    let focus = w
                        .use_keyed_state(
                            SharedString::from(format!("org-menu-{id}")),
                            cx,
                            |_, cx| cx.focus_handle().tab_stop(true),
                        )
                        .read(cx)
                        .clone();
                    if reveal && focus.is_focused(w) {
                        self.organisation_chips_scroll.scroll_to_item(index);
                    }
                    index += 1;
                    chips = chips.child(
                        IconButton::element(
                            SharedString::from(format!("saved-menu-{id}")),
                            IconName::Ellipsis,
                            format!("Saved filter actions: {title}"),
                        )
                        .track_focus(&focus)
                        .disabled(!self.organisation.enabled || self.failed.is_some())
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.saved_filter_menu(&id, &title, w, cx)),
                        ),
                    );
                }
            }
            panel = panel
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(210.))
                                .child(self.filter_controls(cx)),
                        )
                        .child(chips)
                        .child(self.organisation_button(
                            "org-save-filter",
                            "Save filter",
                            "save-filter",
                            cx,
                        ))
                        .child(
                            Button::element(
                                "org-sort",
                                ["YouTube order", "Title A–Z", "Title Z–A"]
                                    [self.organisation.sort.min(2)],
                            )
                            .accessibility_label(format!(
                                "Sort playlists: {}",
                                ["YouTube order", "Title A–Z", "Title Z–A"]
                                    [self.organisation.sort.min(2)]
                            ))
                            .disabled(self.failed.is_some())
                            .on_click(cx.listener(|s, _, w, cx| {
                                let restore =
                                    w.focused(cx).unwrap_or_else(|| s.content_focus.clone());
                                s.popup(
                                    "Sort playlists",
                                    &["YouTube order", "Title A–Z", "Title Z–A"],
                                    false,
                                    (0..3)
                                        .map(|i| {
                                            Some(UiCommand::Organisation(
                                                "sort".into(),
                                                String::new(),
                                                i.to_string(),
                                                s.filter.visit,
                                            ))
                                        })
                                        .collect(),
                                    restore,
                                    w,
                                    cx,
                                );
                            })),
                        )
                        .child(self.organisation_button("org-new", "New folder", "new-folder", cx)),
                )
                .when(self.organisation.active, |d| {
                    d.child(
                        Button::element("org-clear", "Clear filter")
                            .disabled(self.failed.is_some())
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.organisation_action("clear-filter", "", "", cx)
                            })),
                    )
                });
        }
        if !self.organisation.status.is_empty() {
            panel = panel.child(crate::components::live::live(
                settings::text("organisation-status", self.organisation.status.clone())
                    .test_support(),
                false,
            ));
            if !matches!(
                self.organisation.status.as_str(),
                "Sign in to organise playlists"
                    | "Waiting to identify your account…"
                    | "Loading playlist organisation…"
            ) {
                panel = panel.child(
                    Button::element("org-retry", "Retry organisation")
                        .disabled(self.failed.is_some())
                        .on_click(
                            cx.listener(|s, _, _, cx| s.organisation_action("retry", "", "", cx)),
                        ),
                );
            }
        }
        panel.into_any_element()
    }

    fn saved_filter_menu(&mut self, id: &str, title: &str, w: &mut Window, cx: &mut Context<Self>) {
        let restore = w.focused(cx).unwrap_or_else(|| self.content_focus.clone());
        self.popup(
            title,
            &["Rename", "Delete"],
            false,
            vec![],
            restore.clone(),
            w,
            cx,
        );
        let popup = self.popup.as_ref().unwrap().clone();
        let (id, title, seq, epoch) = (
            id.to_owned(),
            title.to_owned(),
            self.filter.visit,
            self.account_epoch,
        );
        self.popup_subscription = Some(cx.subscribe(&popup, move |s, _, Dismiss(index), cx| {
            s.popup = None;
            if s.filter.visit != seq || s.account_epoch != epoch || !s.organisation.enabled {
                return;
            }
            match index {
                Some(0) => {
                    s.organisation_opener = Some(restore.clone());
                    s.organisation_action("rename-filter", &id, "", cx);
                }
                Some(1) => {
                    let (id, title, restore) = (id.clone(), title.clone(), restore.clone());
                    s.organisation_delete = Some((id, title, seq, epoch, restore));
                }
                _ => {}
            }
            cx.notify();
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn confirm_saved_filter(
        &mut self,
        id: String,
        title: String,
        seq: u64,
        epoch: u64,
        restore: FocusHandle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.filter.visit != seq || self.account_epoch != epoch {
            return;
        }
        self.popup(
            &format!("Delete saved filter {title}?"),
            &["Cancel", "Confirm delete"],
            true,
            vec![],
            restore,
            w,
            cx,
        );
        let popup = self.popup.as_ref().unwrap().clone();
        self.popup_subscription = Some(cx.subscribe(&popup, move |s, _, Dismiss(index), cx| {
            if *index == Some(1)
                && s.filter.visit == seq
                && s.account_epoch == epoch
                && s.organisation.enabled
                && s.organisation.chips.iter().any(|c| c.saved && c.id == id)
            {
                s.organisation_action("delete-filter", &id, "", cx);
            }
            s.popup = None;
            cx.notify();
        }));
    }
}
