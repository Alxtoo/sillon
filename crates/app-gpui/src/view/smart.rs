use super::*;
use crate::components::{
    live::live,
    popup::{Dismiss, Popup},
};
use std::collections::HashMap;
use ytm_app_runtime::vm::{
    model::{
        PageKind,
        smart_assist::{self, Action as AssistantAction},
    },
    smart_editor::{Editor, FIELDS},
    smart_tree::{Command as TreeCommand, Focus, FocusKind, Op, Row, RowKind, TEXT_MAX},
};
use ytm_core::smart::Mode;

/// A text input: `"name"`, `"limit"`, or `"value"` with its node id and field.
pub(super) type InputKey = (&'static str, u64, usize);

#[derive(Default)]
pub(super) struct State {
    pub editor: Option<Editor>,
    pub inputs: HashMap<InputKey, Entity<InputState>>,
    /// Admitted text awaiting its VM echo, including the original draft during proposal review.
    pending_text: HashMap<(u64, InputKey), (u64, String)>,
    subscriptions: HashMap<InputKey, Subscription>,
    /// Focus targets keyed by node id and action, never by label or position.
    pub focus: HashMap<(u64, &'static str), FocusHandle>,
    /// The last runtime focus target taken, and one waiting for a window.
    focused: u64,
    pending: Option<Focus>,
    pub scroll: ScrollHandle,
    pub choice: Option<Entity<Popup>>,
    pub choice_revision: u64,
}

impl State {
    pub fn reset_inputs(&mut self) {
        self.choice_revision += 1;
        self.inputs.clear();
        self.pending_text.clear();
        self.subscriptions.clear();
        self.focus.clear();
        self.pending = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }
}

/// What open choices and menus were built from: nodes, modes, fields, operators and moves.
fn shape(e: &Editor) -> Vec<(u64, [usize; 4], Vec<Op>)> {
    e.tree
        .iter()
        .flat_map(|t| &t.rows)
        .map(|r| {
            let key = match &r.kind {
                RowKind::Group { mode, .. } => [0, usize::from(*mode == Mode::Any), 0, r.depth],
                RowKind::Condition { form, .. } => [1, form.field, form.op, r.depth],
                RowKind::Add { condition, group } => [
                    2,
                    usize::from(condition.is_some()),
                    usize::from(group.is_some()),
                    r.depth,
                ],
            };
            (r.id, key, r.moves.iter().map(|m| m.1.clone()).collect())
        })
        .collect()
}

/// The editor instance a frame showed (0 while loading); commands carry it.
fn instance(e: &Editor) -> u64 {
    e.tree.as_ref().map_or(0, |t| t.instance)
}

fn tree_command(op: Op, generation: u64, instance: u64) -> UiCommand {
    UiCommand::SmartTree(
        TreeCommand {
            op,
            seq: super::dj::next_seq(),
            instance,
        },
        generation,
    )
}

impl View {
    pub(super) fn local_composing(&self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.smart
            .inputs
            .values()
            .chain(self.dj.inputs.values())
            .any(|input| {
                input.focus_handle(cx).is_focused(w)
                    && input.update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
            })
    }

    pub(super) fn retire_choice(&mut self, choice: Option<Entity<Popup>>, cx: &App) {
        if let Some(choice) = choice
            && self.popup.as_ref() == Some(&choice)
        {
            self.focus_restore = Some(choice.read(cx).restore.clone());
            self.popup_subscription = None;
            self.popup = None;
        }
    }

    pub(super) fn apply_smart(&mut self, editor: Editor, cx: &App) {
        // Controls belong to the instance rendered. Only unacknowledged original text can
        // outlive its controls, while a proposal is temporarily displayed in their place.
        let replaced = self
            .smart
            .editor
            .as_ref()
            .is_some_and(|old| instance(old) != instance(&editor));
        if replaced {
            self.smart.inputs.clear();
            self.smart.subscriptions.clear();
            self.smart.focus.clear();
            self.smart.pending = None;
        }
        if replaced
            || self.smart.editor.as_ref().is_some_and(|old| {
                shape(old) != shape(&editor)
                    || old.playlists != editor.playlists
                    || old.nested != editor.nested
            })
        {
            self.smart.choice_revision += 1;
            let choice = self.smart.choice.take();
            self.retire_choice(choice, cx);
        }
        // Controls of removed nodes go, and so does a value input whose field changed.
        let live: HashMap<u64, Option<usize>> = editor
            .tree
            .iter()
            .flat_map(|t| &t.rows)
            .filter_map(|r| match &r.kind {
                RowKind::Condition { form, .. } => Some((r.id, Some(form.field))),
                RowKind::Group { .. } => Some((r.id, None)),
                RowKind::Add { .. } => None,
            })
            .collect();
        let keep = |(kind, node, field): &InputKey| {
            *kind != "value" || live.get(node) == Some(&Some(*field))
        };
        self.smart.inputs.retain(|k, _| keep(k));
        let current = instance(&editor);
        let original = editor.assistant.as_ref().and_then(|v| v.original_instance);
        self.smart
            .pending_text
            .retain(|(id, key), _| (*id == current && keep(key)) || Some(*id) == original);
        self.smart.subscriptions.retain(|k, _| keep(k));
        self.smart
            .focus
            .retain(|(node, _), _| live.contains_key(node));
        if let Some(focus) = editor.tree.as_ref().and_then(|t| t.focus)
            && focus.seq > self.smart.focused
        {
            self.smart.focused = focus.seq;
            self.smart.pending = Some(focus);
        }
        self.smart.editor = Some(editor);
    }

    fn smart_focus(&mut self, node: u64, action: &'static str, cx: &mut App) -> FocusHandle {
        self.smart
            .focus
            .entry((node, action))
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// Focus the control the runtime named after an add, remove or move.
    fn take_tree_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self.smart.pending.take() else {
            return;
        };
        if self.popup.is_some() {
            return;
        }
        let Some(kind) = self
            .smart
            .editor
            .as_ref()
            .and_then(|e| e.tree.as_ref())
            .and_then(|t| {
                t.rows
                    .iter()
                    .find(|r| r.id == focus.node && !matches!(r.kind, RowKind::Add { .. }))
            })
            .map(|r| r.kind.clone())
        else {
            return;
        };
        let action = match (focus.kind, kind) {
            (FocusKind::Moved, _) => "move",
            (_, RowKind::Group { .. }) => "mode",
            _ => "field",
        };
        self.smart_focus(focus.node, action, cx).focus(w, cx);
    }

    /// A text input whose runtime text wins once the runtime applied its latest edit.
    #[allow(clippy::too_many_arguments)]
    fn tree_input(
        &mut self,
        key: InputKey,
        value: &str,
        applied: u64,
        label: String,
        enabled: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let instance = self.smart.editor.as_ref().map_or(0, instance);
        let input = if let Some(input) = self.smart.inputs.get(&key) {
            input.clone()
        } else {
            // Inputs are rebuilt for every editor instance, so this one stays bound to it.
            // The Kit refuses an edit over the runtime's bound: no history entry, no Change.
            let bound = if key.0 == "prompt" { 500 } else { TEXT_MAX };
            let input = cx.new(|cx| {
                InputState::new(w, cx).validate(move |text, _| text.chars().count() <= bound)
            });
            self.smart.subscriptions.insert(
                key,
                cx.subscribe(&input, move |s, input, event, cx| {
                    if !matches!(event, InputEvent::Change)
                        || s.smart.inputs.get(&key) != Some(&input)
                    {
                        return;
                    }
                    let Some(generation) = s
                        .page
                        .as_ref()
                        .filter(|p| p.kind == PageKind::SmartEditor)
                        .map(|p| p.generation)
                    else {
                        return;
                    };
                    let text = input.read(cx).value().to_string();
                    let seq = super::dj::next_seq();
                    let command = if key.0 == "prompt" {
                        UiCommand::SmartPrompt(
                            smart_assist::Prompt {
                                instance,
                                seq,
                                text: text.clone(),
                            },
                            generation,
                        )
                    } else {
                        let op = match key.0 {
                            "name" => Op::Name(text.clone()),
                            "limit" => Op::Limit(text.clone()),
                            _ => Op::Value {
                                node: key.1,
                                field: key.2,
                                value: text.clone(),
                            },
                        };
                        UiCommand::SmartTree(TreeCommand { instance, seq, op }, generation)
                    };
                    if s.try_send(command, cx) {
                        s.smart.pending_text.insert((instance, key), (seq, text));
                    } else {
                        // Never applied, so the next render restores the runtime's text.
                        cx.notify();
                    }
                }),
            );
            self.smart.inputs.insert(key, input.clone());
            input
        };
        let pending = (instance, key);
        if self
            .smart
            .pending_text
            .get(&pending)
            .is_some_and(|(seq, _)| *seq <= applied)
        {
            self.smart.pending_text.remove(&pending);
        }
        let value: String = self
            .smart
            .pending_text
            .get(&pending)
            .map_or(value, |(_, text)| text.as_str())
            .chars()
            .take(if key.0 == "prompt" { 500 } else { TEXT_MAX })
            .collect();
        if *input.read(cx).value() != value
            && !input.update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
        {
            input.update(cx, |s, cx| s.set_value(value, w, cx));
        }
        Input::new(&input)
            .aria_label(label)
            .disabled(self.failed.is_some() || !enabled)
            .into_any_element()
    }

    pub(super) fn form_reveal(
        &self,
        id: impl Into<ElementId>,
        child: impl IntoElement,
        scroll: ScrollHandle,
    ) -> settings::SettingControl {
        settings::SettingControl {
            id: id.into(),
            child: child.into_any_element(),
            scroll,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn local_choice(
        &self,
        id: impl Into<ElementId>,
        title: &str,
        labels: Vec<String>,
        selected: usize,
        commands: Vec<UiCommand>,
        dj: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.choice_button(id, title, labels, selected, commands, dj, cx)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn choice_button(
        &self,
        id: impl Into<ElementId>,
        title: &str,
        labels: Vec<String>,
        selected: usize,
        commands: Vec<UiCommand>,
        dj: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let title = title.to_owned();
        let revision = if dj {
            self.dj.view.as_ref().map_or(0, |v| v.revision)
        } else {
            self.smart.choice_revision
        };
        let label = format!(
            "{title}: {}",
            labels.get(selected).map_or("", String::as_str)
        );
        Button::element(id, labels.get(selected).cloned().unwrap_or_default())
            .w_full()
            .justify_between()
            .dropdown_caret(true)
            .accessibility_label(label)
            .disabled(self.failed.is_some() || labels.is_empty())
            .on_click(cx.listener(move |s, _, w, cx| {
                s.open_choice(&title, &labels, commands.clone(), dj, revision, w, cx)
            }))
    }

    /// Open a choice or menu built for `revision`; a stale frame's opener does nothing.
    #[allow(clippy::too_many_arguments)]
    fn open_choice(
        &mut self,
        title: &str,
        labels: &[String],
        commands: Vec<UiCommand>,
        dj: bool,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = if dj {
            self.dj.view.as_ref().map_or(0, |v| v.revision)
        } else {
            self.smart.choice_revision
        };
        if current != revision || commands.iter().any(|c| !self.local_command_valid(c)) {
            return;
        }
        let restore = w.focused(cx).unwrap_or_else(|| self.content_focus.clone());
        self.popup(
            title,
            &labels.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
            vec![],
            restore,
            w,
            cx,
        );
        let popup = self.popup.clone().unwrap();
        if dj {
            self.dj.choice = Some(popup.clone());
        } else {
            self.smart.choice = Some(popup.clone());
        }
        self.popup_subscription =
            Some(cx.subscribe(&popup, move |s, source, Dismiss(index), cx| {
                if s.popup.as_ref() != Some(&source) {
                    return;
                }
                if let Some(command) = index.and_then(|i| commands.get(i)) {
                    let mut command = command.clone();
                    // Each structural operation gets its own sequence when it is chosen.
                    if let UiCommand::SmartTree(c, _) = &mut command {
                        c.seq = super::dj::next_seq();
                    }
                    s.send(command, cx);
                }
                s.popup = None;
                cx.notify();
            }));
    }

    fn smart_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        command: UiCommand,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let label = label.into();
        let visible = match label.as_ref() {
            "Save smart playlist" => "Save",
            "Cancel smart playlist editing" => "Cancel",
            "Delete smart playlist…" => "Delete…",
            _ => label.as_ref(),
        };
        let enabled = enabled && self.failed.is_none();
        let invoke = command.clone();
        let view = cx.entity().downgrade();
        Button::element(id, visible.to_owned())
            .accessibility_label(label)
            .disabled(!enabled)
            .when(enabled, |button| {
                crate::components::accessible_click(button, move |_, cx| {
                    let _ = view.update(cx, |s, cx| s.send(invoke.clone(), cx));
                })
            })
            .on_click(cx.listener(move |s, _, _, cx| s.send(command.clone(), cx)))
    }

    /// A button sending one tree operation, with a fresh sequence per click.
    #[allow(clippy::too_many_arguments)]
    fn tree_button(
        &mut self,
        id: impl Into<ElementId>,
        visible: &str,
        label: String,
        focus: (u64, &'static str),
        op: Op,
        (generation, instance): (u64, u64),
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::button::Button {
        let handle = self.smart_focus(focus.0, focus.1, cx);
        Button::element(id, visible.to_owned())
            .accessibility_label(label)
            .disabled(self.failed.is_some())
            .track_focus(&handle)
            .on_click(cx.listener(move |s, _, _, cx| {
                s.send(tree_command(op.clone(), generation, instance), cx)
            }))
    }

    fn move_menu(
        &mut self,
        row: &Row,
        (generation, instance): (u64, u64),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let handle = self.smart_focus(row.id, "move", cx);
        let labels: Vec<String> = row.moves.iter().map(|m| m.0.clone()).collect();
        let commands: Vec<UiCommand> = row
            .moves
            .iter()
            .map(|m| {
                UiCommand::SmartTree(
                    TreeCommand {
                        op: m.1.clone(),
                        seq: 0,
                        instance,
                    },
                    generation,
                )
            })
            .collect();
        let title = format!("Move {}", row.label);
        let revision = self.smart.choice_revision;
        let none = labels.is_empty();
        Button::element(("smart-move", row.id as usize), "Move…")
            .accessibility_label(if none {
                format!("{title} — unavailable: no moves available")
            } else {
                title.clone()
            })
            .disabled(self.failed.is_some() || none)
            .tooltip(if none {
                "No moves available here"
            } else {
                "Move up, down, into a neighbouring group or out of this group"
            })
            .track_focus(&handle)
            .on_click(cx.listener(move |s, _, w, cx| {
                s.open_choice(&title, &labels, commands.clone(), false, revision, w, cx)
            }))
            .into_any_element()
    }

    fn tree_row(
        &mut self,
        row: &Row,
        playlists: &[(String, String)],
        stamp: (u64, u64),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id as usize;
        let node = row.id;
        let caption = px(self.tokens.caption);
        let (generation, instance) = stamp;
        let tree = |op: Op| {
            UiCommand::SmartTree(
                TreeCommand {
                    op,
                    seq: 0,
                    instance,
                },
                generation,
            )
        };
        let (reveal, content) = match &row.kind {
            RowKind::Group {
                mode,
                number,
                items,
            } => {
                let focus = self.smart_focus(node, "mode", cx);
                let choice = self
                    .choice_button(
                        ("smart-mode", id),
                        &format!("Match mode, {}", row.label),
                        vec!["All of".into(), "Any of".into()],
                        usize::from(*mode == Mode::Any),
                        [Mode::All, Mode::Any]
                            .map(|mode| tree(Op::Mode { group: node, mode }))
                            .to_vec(),
                        false,
                        cx,
                    )
                    .track_focus(&focus);
                let mut d = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(settings::text(
                        ("smart-group-label", id),
                        if row.depth == 0 {
                            "Match".to_owned()
                        } else {
                            format!("Group {number}")
                        },
                    ))
                    .child(div().w(px(120.)).child(choice))
                    .child(
                        settings::text(
                            ("smart-group-count", id),
                            format!("{items} item{}", if *items == 1 { "" } else { "s" }),
                        )
                        .text_size(caption)
                        .text_color(self.tokens.secondary),
                    );
                if row.removable {
                    d = d
                        .child(div().flex_1())
                        .child(self.move_menu(row, stamp, cx))
                        .child(self.tree_button(
                            ("smart-remove", id),
                            "Remove group",
                            format!("Remove {} and everything in it", row.label),
                            (node, "remove"),
                            Op::Remove { node },
                            stamp,
                            cx,
                        ));
                }
                (("smart-node-reveal", id), d)
            }
            RowKind::Condition { form, value_seq } => {
                let fields: Vec<String> = FIELDS.iter().map(|s| (*s).into()).collect();
                let operators = form.operators();
                let field = form.field;
                let focus = self.smart_focus(node, "field", cx);
                let field_choice = self
                    .choice_button(
                        ("smart-field", id),
                        &format!("Field, {}", row.label),
                        fields.clone(),
                        field,
                        (0..fields.len())
                            .map(|f| tree(Op::Field { node, field: f }))
                            .collect(),
                        false,
                        cx,
                    )
                    .track_focus(&focus);
                let op_choice = self.local_choice(
                    ("smart-op", id),
                    &format!("Operator, {}", row.label),
                    operators.clone(),
                    form.op,
                    (0..operators.len())
                        .map(|op| tree(Op::Operator { node, field, op }))
                        .collect(),
                    false,
                    cx,
                );
                let value_label = format!("Value, {}", row.label);
                let value = |value: &str| {
                    tree(Op::Value {
                        node,
                        field,
                        value: value.into(),
                    })
                };
                let value = match form.kind() {
                    "bool" => Some(self.local_choice(
                        ("smart-value", id),
                        &value_label,
                        vec!["Yes".into(), "No".into()],
                        usize::from(form.value != "yes"),
                        vec![value("yes"), value("no")],
                        false,
                        cx,
                    )),
                    "playlist" => Some(
                        self.local_choice(
                            ("smart-value", id),
                            &value_label,
                            playlists.iter().map(|p| p.1.clone()).collect(),
                            playlists
                                .iter()
                                .position(|p| p.0 == form.value)
                                .unwrap_or(usize::MAX),
                            playlists.iter().map(|p| value(&p.0)).collect(),
                            false,
                            cx,
                        ),
                    ),
                    "none" => None,
                    _ => Some(self.tree_input(
                        ("value", node, field),
                        &form.value,
                        *value_seq,
                        value_label,
                        true,
                        w,
                        cx,
                    )),
                };
                let cell = || div().flex_1().min_w(px(140.));
                let d = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(cell().child(field_choice))
                    .child(cell().child(op_choice))
                    .when_some(value, |d, value| d.child(cell().child(value)))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(self.move_menu(row, stamp, cx))
                            .child(self.tree_button(
                                ("smart-remove", id),
                                "Remove",
                                format!("Remove {}", row.label),
                                (node, "remove"),
                                Op::Remove { node },
                                stamp,
                                cx,
                            )),
                    );
                (("smart-node-reveal", id), d)
            }
            RowKind::Add { condition, group } => {
                let to = row.label.trim_start_matches("Add ");
                let add = |action: &'static str,
                           visible: &str,
                           reason: &Option<String>,
                           op: Op,
                           s: &mut Self,
                           cx: &mut Context<Self>| {
                    let label = match reason {
                        Some(reason) => format!("{visible} {to} — unavailable: {reason}"),
                        None => format!("{visible} {to}"),
                    };
                    let button = s
                        .tree_button((action, id), visible, label, (node, action), op, stamp, cx)
                        .disabled(s.failed.is_some() || reason.is_some());
                    match reason {
                        Some(reason) => button.tooltip(reason.clone()),
                        None => button,
                    }
                };
                let condition_button = add(
                    "smart-add-condition",
                    "Add condition",
                    condition,
                    Op::AddCondition { group: node },
                    self,
                    cx,
                );
                let group_button = add(
                    "smart-add-group",
                    "Add group",
                    group,
                    Op::AddGroup { group: node },
                    self,
                    cx,
                );
                let mut reasons: Vec<&String> = condition.iter().chain(group.iter()).collect();
                reasons.dedup();
                let d = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(condition_button)
                    .child(group_button)
                    .when(!reasons.is_empty(), |d| {
                        d.child(
                            settings::text(
                                ("smart-add-reason", id),
                                reasons
                                    .iter()
                                    .map(|r| r.as_str())
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            )
                            .text_size(caption)
                            .text_color(self.tokens.secondary)
                            .test_support(),
                        )
                    });
                (("smart-add-reveal", id), d)
            }
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(self.form_reveal(reveal, content, self.smart.scroll.clone()))
            .when(!row.error.is_empty(), |d| {
                d.child(
                    settings::text(("smart-node-error", id), row.error.clone())
                        .text_size(caption)
                        .text_color(self.tokens.danger)
                        .test_support(),
                )
            })
            .when(!row.note.is_empty(), |d| {
                d.child(
                    settings::text(("smart-node-note", id), row.note.clone())
                        .text_size(caption)
                        .text_color(self.tokens.secondary)
                        .test_support(),
                )
            });
        let row_id = if matches!(row.kind, RowKind::Add { .. }) {
            ("smart-add-row", id)
        } else {
            ("smart-node", id)
        };
        div()
            .id(row_id)
            .flex()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .children((0..row.depth).map(|_| {
                        div()
                            .w(px(16.))
                            .flex_shrink_0()
                            .border_l_1()
                            .border_color(self.tokens.divider)
                    })),
            )
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_smart_editor(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(e) = self.smart.editor.clone() else {
            return div().into_any_element();
        };
        self.take_tree_focus(w, cx);
        let generation = self.page.as_ref().map_or(0, |p| p.generation);
        let edit = |field: &str, index: usize, value: String| {
            UiCommand::SmartEdit(field.into(), index, value, generation)
        };
        let assist = |action| {
            UiCommand::SmartAssist(smart_assist::Command::from_view(&e, action), generation)
        };
        let open = e.assistant.as_ref().is_some_and(|v| v.open);
        let scroll = self.smart.scroll.clone();
        let (name_seq, limit_seq) = e
            .tree
            .as_ref()
            .map_or((0, 0), |t| (t.name_seq, t.limit_seq));
        let enabled = e.tree.is_some();
        let name = self.tree_input(
            ("name", 0, 0),
            &e.name,
            name_seq,
            "Smart playlist name".into(),
            enabled,
            w,
            cx,
        );
        let mut panel = div().flex().flex_col().gap_3().max_w(px(768.)).p_6().child(
            settings::text(
                "smart-title",
                if e.existing {
                    "Edit smart playlist"
                } else {
                    "New smart playlist"
                },
            )
            .text_size(px(self.tokens.title)),
        );
        if let Some(v) = &e.assistant {
            if !v.open {
                let label = if e.existing {
                    "Refine with AI"
                } else {
                    "Generate with AI"
                };
                let button = self.smart_button(
                    "smart-ai-open",
                    label,
                    assist(AssistantAction::Open),
                    true,
                    cx,
                );
                panel = panel.child(self.form_reveal("smart-ai-launch", button, scroll.clone()));
            } else {
                panel = panel.child(settings::text(
                    "smart-ai-destination",
                    format!(
                        "Interpret sends your prompt and the rule schema to {}.",
                        v.destination
                    ),
                ));
                if !v.reviewing {
                    let prompt = self.tree_input(
                        ("prompt", 0, 0),
                        &v.prompt,
                        v.prompt_seq,
                        "Smart playlist prompt".into(),
                        true,
                        w,
                        cx,
                    );
                    panel = panel
                        .child(settings::text(
                            "smart-ai-prompt-label",
                            "Describe your playlist or change",
                        ))
                        .child(self.form_reveal("smart-ai-prompt", prompt, scroll.clone()));
                }
                for (id, label, checked, action) in [
                    (
                        "smart-ai-names",
                        "Share up to 32 unique indexed playlist names with temporary aliases",
                        v.names,
                        AssistantAction::Names(!v.names),
                    ),
                    (
                        "smart-ai-rules",
                        "Share current rule tree, values, sort and limit",
                        v.rules,
                        AssistantAction::Rules(!v.rules),
                    ),
                ] {
                    let toggle = self
                        .smart_button(id, label, assist(action), true, cx)
                        .selected(checked)
                        .toggled(checked);
                    panel = panel.child(self.form_reveal((id, 0usize), toggle, scroll.clone()));
                }
                if !v.disclosure.is_empty() {
                    panel = panel.child(settings::text(
                        "smart-ai-sharing",
                        format!("Optional data: {}", v.disclosure),
                    ));
                }
                if !v.reviewing {
                    let button = self.smart_button(
                        "smart-ai-interpret",
                        "Interpret",
                        assist(AssistantAction::Interpret),
                        !v.busy && !v.prompt.trim().is_empty(),
                        cx,
                    );
                    panel =
                        panel.child(self.form_reveal("smart-ai-submit", button, scroll.clone()));
                }
                if !v.message.is_empty() {
                    panel = panel.child(live(
                        settings::text("smart-ai-message", v.message.clone()).role(Role::Status),
                        false,
                    ));
                }
                if v.reviewing {
                    panel = panel
                        .child(settings::text(
                            "smart-ai-before",
                            format!("Before\n{}", v.before),
                        ))
                        .child(settings::text(
                            "smart-ai-after",
                            format!("Proposed\n{}", v.after),
                        ));
                }
            }
        }
        panel = panel
            .child(settings::text("smart-name-label", "Name"))
            .child(self.form_reveal("smart-name", name, scroll.clone()));
        if let Some(tree) = &e.tree {
            let mut rules = div()
                .id("smart-tree")
                .flex()
                .flex_col()
                .gap_2()
                .child(settings::text("smart-rules-label", "Rules"));
            for row in &tree.rows {
                rules = rules.child(self.tree_row(
                    row,
                    &e.playlists,
                    (generation, tree.instance),
                    w,
                    cx,
                ));
            }
            panel = panel.child(rules);
        }
        let sorts = [
            "Random",
            "Most played",
            "Least played",
            "Recently played",
            "Title A–Z",
            "Duration ascending",
            "Duration descending",
        ];
        let limit = self.tree_input(
            ("limit", 0, 0),
            &e.limit,
            limit_seq,
            "Limit songs".into(),
            enabled,
            w,
            cx,
        );
        panel = panel
            .child(settings::text("smart-sort-label", "Sort"))
            .child(
                self.form_reveal(
                    "smart-sort",
                    self.local_choice(
                        "smart-sort-choice",
                        "Smart playlist sort",
                        sorts.iter().map(|s| (*s).into()).collect(),
                        e.sort,
                        (0..sorts.len())
                            .map(|i| {
                                if e.tree.is_some() {
                                    tree_command(Op::Sort(i), generation, instance(&e))
                                } else {
                                    edit("sort", 0, i.to_string())
                                }
                            })
                            .collect(),
                        false,
                        cx,
                    ),
                    scroll.clone(),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(settings::text("smart-limit-label", "Limit to"))
                    .child(div().flex_1().min_w_0().child(self.form_reveal(
                        "smart-limit",
                        limit,
                        scroll.clone(),
                    )))
                    .child(settings::text("smart-limit-suffix", "songs")),
            )
            .when(!e.error.is_empty(), |d| {
                d.child(live(
                    settings::text("smart-validation", e.error.clone()).role(Role::Alert),
                    true,
                ))
            })
            .child(live(
                settings::text("smart-preview", e.preview.clone())
                    .role(Role::Status)
                    .text_size(px(self.tokens.caption))
                    .text_color(self.tokens.secondary),
                false,
            ))
            .child(
                self.form_reveal(
                    "smart-actions",
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .when(open, |d| {
                            let v = e.assistant.as_ref().expect("open assistant");
                            d.when(v.reviewing, |d| {
                                d.child(
                                    self.smart_button(
                                        "smart-ai-apply",
                                        "Apply proposed rules",
                                        assist(AssistantAction::Apply),
                                        v.ready,
                                        cx,
                                    )
                                    .primary(),
                                )
                            })
                            .child(self.smart_button(
                                "smart-ai-cancel",
                                "Cancel AI proposal",
                                assist(AssistantAction::Cancel),
                                true,
                                cx,
                            ))
                        })
                        .when(!open, |d| {
                            d.child({
                                let save = self
                                    .smart_button(
                                        "smart-save",
                                        "Save smart playlist",
                                        if e.tree.is_some() {
                                            assist(AssistantAction::Save)
                                        } else {
                                            UiCommand::SmartSave(generation)
                                        },
                                        e.can_save,
                                        cx,
                                    )
                                    .primary();
                                // A rules error says why Save is off, like the Add buttons do.
                                if !e.can_save && !e.error.is_empty() {
                                    save.accessibility_label(format!(
                                        "Save smart playlist — unavailable: {}",
                                        e.error
                                    ))
                                    .tooltip(e.error.clone())
                                } else {
                                    save
                                }
                            })
                            .child(self.smart_button(
                                "smart-cancel",
                                "Cancel smart playlist editing",
                                if e.tree.is_some() {
                                    assist(AssistantAction::Close)
                                } else {
                                    UiCommand::SmartCancel(generation)
                                },
                                true,
                                cx,
                            ))
                        })
                        .when(!open && e.existing, |d| {
                            d.child(self.smart_button(
                                "smart-delete",
                                "Delete smart playlist…",
                                if e.tree.is_some() {
                                    assist(AssistantAction::Delete)
                                } else {
                                    edit("delete", 0, String::new())
                                },
                                true,
                                cx,
                            ))
                        }),
                    scroll.clone(),
                ),
            );
        div()
            .id("smart-editor")
            .track_focus(&self.content_focus)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(panel)
            .into_any_element()
    }
}
