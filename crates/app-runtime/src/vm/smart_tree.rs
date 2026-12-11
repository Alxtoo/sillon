//! Nested AND/OR rule tree for the GPUI Smart Playlist editor (first slice of the nested-rules work).
//!
//! Node ids are issued by one editor instance, in pre-order from 1, and never reused or
//! persisted. Every operation names the node it acts on, and a move also names the place the
//! frame showed; an operation whose target is gone or has changed does nothing. Each tree has a
//! process-unique `instance`; a command carries the instance it was built for, and one from any
//! other instance (an editor replaced by Retry, reopened or reloaded) does nothing, because node
//! ids restart at 1 in every instance. The view only mirrors `rows` and sends these operations
//! back.
use crate::vm::smart_editor::{ConditionForm, Editor, FIELDS};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use ytm_core::smart::{
    Group, MAX_CONDITIONS, MAX_DEPTH, MAX_GROUP_ITEMS, Mode, Node, SmartPlaylist,
};

/// Longest text a condition value, the name or the limit may hold (core's text bound).
pub const TEXT_MAX: usize = 200;

/// A position inside a group: the group's node id and the index among its items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub parent: u64,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Append a default condition to the group.
    AddCondition {
        group: u64,
    },
    /// Append a group of the other mode, holding one default condition.
    AddGroup {
        group: u64,
    },
    /// Remove a condition, or a group with everything in it. The top-level group stays.
    Remove {
        node: u64,
    },
    Mode {
        group: u64,
        mode: Mode,
    },
    Field {
        node: u64,
        field: usize,
    },
    /// Applies only while the node still has `field`.
    Operator {
        node: u64,
        field: usize,
        op: usize,
    },
    /// Applies only while the node still has `field`.
    Value {
        node: u64,
        field: usize,
        value: String,
    },
    /// Applies only while the node is still at `from` and `to` is still one of its moves.
    Move {
        node: u64,
        from: Place,
        to: Place,
    },
    Name(String),
    Limit(String),
    Sort(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub op: Op,
    /// Client sequence; text edits report the latest applied one per input.
    pub seq: u64,
    /// The [`Tree::instance`] the command was built for.
    pub instance: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusKind {
    Added,
    /// The node that took a removed node's place, or its group.
    Neighbour,
    Moved,
}

/// Where focus goes after the structural operation with sequence `seq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus {
    pub seq: u64,
    pub node: u64,
    pub kind: FocusKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Group {
        mode: Mode,
        /// Pre-order group number; the top-level group is 1.
        number: usize,
        items: usize,
    },
    Condition {
        form: ConditionForm,
        /// Latest applied `Value` sequence for this node.
        value_seq: u64,
    },
    /// The group's add controls, after its items; `Some` is the reason it is disabled.
    Add {
        condition: Option<String>,
        group: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The node's id; an `Add` row carries its group's id.
    pub id: u64,
    /// Indentation level: the top-level group is 0.
    pub depth: usize,
    /// Accessible description with the node's position and content.
    pub label: String,
    /// Why this node blocks Save, if it does.
    pub error: String,
    /// What an empty group matches.
    pub note: String,
    pub removable: bool,
    /// Moves available now, each with the operation that performs it.
    pub moves: Vec<(String, Op)>,
    pub kind: RowKind,
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: u64,
    value_seq: u64,
    kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Group { mode: Mode, items: Vec<Item> },
    Condition(ConditionForm),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tree {
    /// This editor instance, unique in the process and never 0. A new one starts for every
    /// editor the runtime opens, so the view can tell a replacement from an update.
    pub instance: u64,
    pub(crate) revision: u64,
    root: Item,
    next: u64,
    pub name_seq: u64,
    pub limit_seq: u64,
    pub focus: Option<Focus>,
    pub rows: Vec<Row>,
    /// The first node error, located; Save stays disabled while it is set.
    pub error: Option<String>,
    pub conditions: usize,
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::All => "All of",
        Mode::Any => "Any of",
    }
}

fn items(item: &Item) -> &[Item] {
    match &item.kind {
        Kind::Group { items, .. } => items,
        Kind::Condition(_) => &[],
    }
}

/// Group levels in this subtree: 0 for a condition.
fn height(item: &Item) -> usize {
    match &item.kind {
        Kind::Group { items, .. } => 1 + items.iter().map(height).max().unwrap_or(0),
        Kind::Condition(_) => 0,
    }
}

fn count(item: &Item) -> usize {
    match &item.kind {
        Kind::Group { items, .. } => items.iter().map(count).sum(),
        Kind::Condition(_) => 1,
    }
}

fn find(item: &Item, id: u64, path: &mut Vec<usize>) -> bool {
    if item.id == id {
        return true;
    }
    for (i, child) in items(item).iter().enumerate() {
        path.push(i);
        if find(child, id, path) {
            return true;
        }
        path.pop();
    }
    false
}

fn export(item: &Item) -> Result<Node, String> {
    Ok(match &item.kind {
        Kind::Group { mode, items } => Node::Group(Group {
            mode: *mode,
            items: items.iter().map(export).collect::<Result<_, _>>()?,
        }),
        Kind::Condition(form) => Node::Condition(form.condition()?),
    })
}

fn summary(form: &ConditionForm, playlists: &[(String, String)]) -> String {
    let operators = form.operators();
    let value = match form.kind() {
        "none" => String::new(),
        "playlist" => playlists
            .iter()
            .find(|p| p.0 == form.value)
            .map_or_else(|| "an unindexed playlist".into(), |p| p.1.clone()),
        _ if form.value.trim().is_empty() => "(empty)".into(),
        _ => form.value.clone(),
    };
    [
        FIELDS.get(form.field).copied().unwrap_or(""),
        operators.get(form.op).map_or("", String::as_str),
        &value,
    ]
    .join(" ")
    .trim_end()
    .to_owned()
}

/// The checks the flat editor and core apply to one condition, in the flat editor's order.
fn condition_error(form: &ConditionForm, playlists: &[(String, String)]) -> String {
    if form.field == 1 && !playlists.iter().any(|(id, _)| id == &form.value) {
        return "Choose an indexed playlist".into();
    }
    match form.condition() {
        Err(error) => error,
        Ok(c) => SmartPlaylist {
            root: Group {
                mode: Mode::All,
                items: vec![Node::Condition(c)],
            },
            ..Default::default()
        }
        .normalized()
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default(),
    }
}

static INSTANCES: AtomicU64 = AtomicU64::new(0);
impl Tree {
    pub(crate) fn renew_instance(&mut self) {
        self.instance = INSTANCES.fetch_add(1, Ordering::Relaxed) + 1;
    }
    pub fn new(root: &Group, playlists: &[(String, String)]) -> Self {
        let mut tree = Self {
            instance: INSTANCES.fetch_add(1, Ordering::Relaxed) + 1,
            revision: 0,
            root: Item {
                id: 0,
                value_seq: 0,
                kind: Kind::Group {
                    mode: Mode::All,
                    items: vec![],
                },
            },
            next: 0,
            name_seq: 0,
            limit_seq: 0,
            focus: None,
            rows: vec![],
            error: None,
            conditions: 0,
        };
        tree.root = tree.import(&Node::Group(root.clone()));
        tree.refresh(playlists);
        tree
    }

    fn issue(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn import(&mut self, node: &Node) -> Item {
        let id = self.issue();
        let kind = match node {
            Node::Group(g) => Kind::Group {
                mode: g.mode,
                items: g.items.iter().map(|n| self.import(n)).collect(),
            },
            Node::Condition(c) => Kind::Condition(ConditionForm::from_condition(c)),
        };
        Item {
            id,
            value_seq: 0,
            kind,
        }
    }

    /// The rules this tree stands for, or the first node error.
    pub fn group(&self) -> Result<Group, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match export(&self.root)? {
            Node::Group(g) => Ok(g),
            Node::Condition(_) => unreachable!("the root is a group"),
        }
    }

    fn path(&self, id: u64) -> Option<Vec<usize>> {
        let mut path = vec![];
        find(&self.root, id, &mut path).then_some(path)
    }

    fn at(&self, path: &[usize]) -> &Item {
        path.iter().fold(&self.root, |item, &i| &items(item)[i])
    }

    fn at_mut(&mut self, path: &[usize]) -> &mut Item {
        let mut item = &mut self.root;
        for &i in path {
            let Kind::Group { items, .. } = &mut item.kind else {
                unreachable!("paths only pass through groups")
            };
            item = &mut items[i];
        }
        item
    }

    fn group_items(&mut self, path: &[usize]) -> &mut Vec<Item> {
        match &mut self.at_mut(path).kind {
            Kind::Group { items, .. } => items,
            Kind::Condition(_) => unreachable!("checked to be a group"),
        }
    }

    fn group_path(&self, id: u64) -> Option<Vec<usize>> {
        self.path(id)
            .filter(|p| matches!(self.at(p).kind, Kind::Group { .. }))
    }

    fn condition_mut(&mut self, id: u64) -> Option<(&mut ConditionForm, &mut u64)> {
        let path = self.path(id)?;
        let item = self.at_mut(&path);
        match &mut item.kind {
            Kind::Condition(form) => Some((form, &mut item.value_seq)),
            Kind::Group { .. } => None,
        }
    }

    /// Why a condition or a group can't be added to the group at `path` (`None` = allowed).
    fn add_reasons(&self, path: &[usize]) -> (Option<String>, Option<String>) {
        let full = items(self.at(path)).len() >= MAX_GROUP_ITEMS;
        let conditions = (self.conditions >= MAX_CONDITIONS)
            .then(|| format!("A smart playlist can have at most {MAX_CONDITIONS} conditions"));
        let full = full.then(|| format!("A group can hold at most {MAX_GROUP_ITEMS} items"));
        let condition = conditions.clone().or_else(|| full.clone());
        // A new group is one level below this one and starts with one condition.
        let group = (path.len() + 1 >= MAX_DEPTH)
            .then(|| format!("Groups can nest at most {MAX_DEPTH} levels deep"))
            .or(conditions)
            .or(full);
        (condition, group)
    }

    /// The moves available to the (non-root) node at `path`, with their labels.
    fn moves(&self, path: &[usize], numbers: &HashMap<u64, usize>) -> Vec<(String, Place)> {
        let Some((&index, parent_path)) = path.split_last() else {
            return vec![];
        };
        let parent = self.at(parent_path);
        let siblings = items(parent);
        let height = height(&siblings[index]);
        // A group at depth d takes the node one level below it: its deepest group is d + height.
        let fits = |group: &Item, depth: usize| {
            matches!(&group.kind, Kind::Group { items, .. } if items.len() < MAX_GROUP_ITEMS)
                && depth + height <= MAX_DEPTH
        };
        let number = |item: &Item| numbers.get(&item.id).copied().unwrap_or(0);
        let mut moves = vec![];
        if index > 0 {
            moves.push((
                "Move up".into(),
                Place {
                    parent: parent.id,
                    index: index - 1,
                },
            ));
        }
        if index + 1 < siblings.len() {
            moves.push((
                "Move down".into(),
                Place {
                    parent: parent.id,
                    index: index + 1,
                },
            ));
        }
        let child_depth = parent_path.len() + 2;
        if let Some(group) = siblings[..index]
            .iter()
            .rev()
            .find(|s| matches!(s.kind, Kind::Group { .. }))
            && fits(group, child_depth)
        {
            moves.push((
                format!("Move into group {} (above)", number(group)),
                Place {
                    parent: group.id,
                    index: items(group).len(),
                },
            ));
        }
        if let Some(group) = siblings[index + 1..]
            .iter()
            .find(|s| matches!(s.kind, Kind::Group { .. }))
            && fits(group, child_depth)
        {
            moves.push((
                format!("Move into group {} (below)", number(group)),
                Place {
                    parent: group.id,
                    index: 0,
                },
            ));
        }
        if let Some((&parent_index, grand_path)) = parent_path.split_last() {
            let grand = self.at(grand_path);
            if fits(grand, grand_path.len() + 1) {
                moves.push((
                    format!("Move out to group {}", number(grand)),
                    Place {
                        parent: grand.id,
                        index: parent_index + 1,
                    },
                ));
            }
        }
        moves
    }

    fn numbers(&self) -> HashMap<u64, usize> {
        fn walk(item: &Item, out: &mut HashMap<u64, usize>) {
            if let Kind::Group { items, .. } = &item.kind {
                let n = out.len() + 1;
                out.insert(item.id, n);
                for child in items {
                    walk(child, out);
                }
            }
        }
        let mut out = HashMap::new();
        walk(&self.root, &mut out);
        out
    }

    /// Recompute rows, labels, errors and limits after any change.
    pub(crate) fn refresh(&mut self, playlists: &[(String, String)]) {
        self.conditions = count(&self.root);
        let numbers = self.numbers();
        let mut rows = vec![];
        self.error = None;
        self.walk(&mut vec![], &numbers, playlists, &mut rows);
        self.rows = rows;
    }

    fn walk(
        &mut self,
        path: &mut Vec<usize>,
        numbers: &HashMap<u64, usize>,
        playlists: &[(String, String)],
        rows: &mut Vec<Row>,
    ) {
        let item = self.at(path).clone();
        let position = path.split_last().map(|(&i, parent)| {
            let parent = self.at(parent);
            format!(
                "{} of {} in group {}",
                i + 1,
                items(parent).len(),
                numbers[&parent.id]
            )
        });
        let moves = self
            .moves(path, numbers)
            .into_iter()
            .map(|(label, to)| {
                let (&index, parent) = path.split_last().expect("moves need a parent");
                let from = Place {
                    parent: self.at(parent).id,
                    index,
                };
                (
                    label,
                    Op::Move {
                        node: item.id,
                        from,
                        to,
                    },
                )
            })
            .collect();
        match &item.kind {
            Kind::Group { mode, items } => {
                let number = numbers[&item.id];
                let mut label = format!("Group {number}");
                if path.is_empty() {
                    label.push_str(" (top level)");
                }
                label.push_str(&format!(
                    ", {}, {} item{}",
                    mode_name(*mode),
                    items.len(),
                    if items.len() == 1 { "" } else { "s" }
                ));
                if let Some(position) = &position {
                    label.push_str(&format!(", item {position}"));
                }
                let (error, note) = match (items.is_empty(), mode) {
                    // The flat editor's rule, kept for the top level only: core accepts an
                    // empty Any of group anywhere, so stored nested ones stay saveable.
                    (true, Mode::Any) if path.is_empty() => (
                        "An empty Any of group matches no songs. Add a condition.".into(),
                        String::new(),
                    ),
                    (true, Mode::Any) => (
                        String::new(),
                        "Empty Any of group: matches no songs.".into(),
                    ),
                    (true, Mode::All) if path.is_empty() => (
                        String::new(),
                        "No rules: every indexed song matches.".into(),
                    ),
                    (true, Mode::All) => (
                        String::new(),
                        "Empty All of group: matches every song.".into(),
                    ),
                    _ => (String::new(), String::new()),
                };
                if !error.is_empty() && self.error.is_none() {
                    self.error = Some(format!("Group {number}: {error}"));
                }
                rows.push(Row {
                    id: item.id,
                    depth: path.len(),
                    label,
                    error,
                    note,
                    removable: !path.is_empty(),
                    moves,
                    kind: RowKind::Group {
                        mode: *mode,
                        number,
                        items: items.len(),
                    },
                });
                for i in 0..items.len() {
                    path.push(i);
                    self.walk(path, numbers, playlists, rows);
                    path.pop();
                }
                let (condition, group) = self.add_reasons(path);
                rows.push(Row {
                    id: item.id,
                    depth: path.len() + 1,
                    label: format!("Add to group {number}"),
                    error: String::new(),
                    note: String::new(),
                    removable: false,
                    moves: vec![],
                    kind: RowKind::Add { condition, group },
                });
            }
            Kind::Condition(form) => {
                let position = position.expect("conditions have a parent");
                let error = condition_error(form, playlists);
                if !error.is_empty() && self.error.is_none() {
                    self.error = Some(format!("Condition {position}: {error}"));
                }
                rows.push(Row {
                    id: item.id,
                    depth: path.len(),
                    label: format!("Condition {position}: {}", summary(form, playlists)),
                    error,
                    note: String::new(),
                    removable: true,
                    moves,
                    kind: RowKind::Condition {
                        form: form.clone(),
                        value_seq: item.value_seq,
                    },
                });
            }
        }
    }

    pub(crate) fn apply(&mut self, op: Op, seq: u64, playlists: &[(String, String)]) {
        match op {
            Op::AddCondition { group } => {
                if let Some(path) = self.group_path(group)
                    && self.add_reasons(&path).0.is_none()
                {
                    let id = self.issue();
                    self.group_items(&path).push(Item {
                        id,
                        value_seq: 0,
                        kind: Kind::Condition(ConditionForm::default()),
                    });
                    self.focus(seq, id, FocusKind::Added);
                }
            }
            Op::AddGroup { group } => {
                if let Some(path) = self.group_path(group)
                    && self.add_reasons(&path).1.is_none()
                {
                    let Kind::Group { mode, .. } = self.at(&path).kind else {
                        unreachable!()
                    };
                    let (id, child) = (self.issue(), self.issue());
                    self.group_items(&path).push(Item {
                        id,
                        value_seq: 0,
                        kind: Kind::Group {
                            mode: if mode == Mode::All {
                                Mode::Any
                            } else {
                                Mode::All
                            },
                            items: vec![Item {
                                id: child,
                                value_seq: 0,
                                kind: Kind::Condition(ConditionForm::default()),
                            }],
                        },
                    });
                    self.focus(seq, id, FocusKind::Added);
                }
            }
            Op::Remove { node } => {
                if let Some(path) = self.path(node)
                    && let Some((&index, parent)) = path.split_last()
                {
                    let parent_id = self.at(parent).id;
                    let siblings = self.group_items(parent);
                    siblings.remove(index);
                    let neighbour = siblings
                        .get(index)
                        .or_else(|| index.checked_sub(1).and_then(|i| siblings.get(i)))
                        .map_or(parent_id, |s| s.id);
                    self.focus(seq, neighbour, FocusKind::Neighbour);
                }
            }
            Op::Mode { group, mode } => {
                if let Some(path) = self.group_path(group)
                    && let Kind::Group { mode: m, .. } = &mut self.at_mut(&path).kind
                    && *m != mode
                {
                    *m = mode;
                    self.revision += 1;
                }
            }
            Op::Field { node, field } => {
                if field < FIELDS.len()
                    && let Some((form, _)) = self.condition_mut(node)
                    && form.field != field
                {
                    form.set_field(field, playlists);
                    self.revision += 1;
                }
            }
            Op::Operator { node, field, op } => {
                if let Some((form, _)) = self.condition_mut(node)
                    && form.field == field
                    && op < form.operators().len()
                    && form.op != op
                {
                    form.op = op;
                    self.revision += 1;
                }
            }
            Op::Value { node, field, value } => {
                if value.chars().count() <= TEXT_MAX
                    && let Some((form, value_seq)) = self.condition_mut(node)
                    && form.field == field
                {
                    let changed = form.value != value;
                    form.value = value;
                    *value_seq = (*value_seq).max(seq);
                    self.revision += u64::from(changed);
                }
            }
            Op::Move { node, from, to } => {
                let numbers = self.numbers();
                if let Some(path) = self.path(node)
                    && let Some((&index, parent)) = path.split_last()
                    && self.at(parent).id == from.parent
                    && index == from.index
                    && self.moves(&path, &numbers).iter().any(|(_, p)| *p == to)
                {
                    let item = self.group_items(parent).remove(index);
                    let target = self
                        .group_path(to.parent)
                        .expect("a move target is a group");
                    let target = self.group_items(&target);
                    target.insert(to.index.min(target.len()), item);
                    self.focus(seq, node, FocusKind::Moved);
                }
            }
            // The editor owns playlist metadata.
            Op::Name(_) | Op::Limit(_) | Op::Sort(_) => {}
        }
        self.refresh(playlists);
    }

    fn focus(&mut self, seq: u64, node: u64, kind: FocusKind) {
        self.revision += 1;
        self.focus = Some(Focus { seq, node, kind });
    }
}

impl Editor {
    /// Turn on the tree editor for these stored rules (GPUI only).
    pub fn enable_tree(&mut self, root: &Group) {
        self.tree = Some(Tree::new(root, &self.playlists));
    }

    /// Returns false when the command belongs to a missing or retired editor.
    pub fn tree_command(&mut self, command: Command) -> bool {
        let Some(tree) = self
            .tree
            .as_mut()
            .filter(|t| t.instance == command.instance)
        else {
            return false;
        };
        match command.op {
            Op::Name(text) if text.chars().count() <= TEXT_MAX => {
                tree.revision += u64::from(self.name != text);
                self.name = text;
                tree.name_seq = tree.name_seq.max(command.seq);
            }
            Op::Limit(text) if text.chars().count() <= TEXT_MAX => {
                tree.revision += u64::from(self.limit != text);
                self.limit = text;
                tree.limit_seq = tree.limit_seq.max(command.seq);
            }
            Op::Sort(index) if index < crate::vm::smart_editor::SORTS.len() => {
                tree.revision += u64::from(self.sort != index);
                self.sort = index;
            }
            Op::Name(_) | Op::Limit(_) | Op::Sort(_) => {}
            op => tree.apply(op, command.seq, &self.playlists),
        }
        true
    }
}

#[cfg(test)]
#[path = "smart_tree_unit_tests.rs"]
mod tests;
