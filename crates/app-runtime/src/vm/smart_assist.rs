use super::*;
use crate::{
    ai,
    smart_ai::{self, Aliases},
};
use tokio::sync::watch;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Open,
    Names(bool),
    Rules(bool),
    Interpret,
    Apply,
    Cancel,
    Save,
    Close,
    Delete,
}
#[derive(Clone, PartialEq)]
pub struct Prompt {
    pub instance: u64,
    pub seq: u64,
    pub text: String,
}
impl std::fmt::Debug for Prompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SmartPlaylistPrompt")
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    instance: u64,
    revision: u64,
    action: Action,
}

#[derive(Clone, Default, PartialEq)]
pub struct View {
    pub open: bool,
    pub names: bool,
    pub rules: bool,
    pub busy: bool,
    pub reviewing: bool,
    pub ready: bool,
    /// Changes with request lifetime, consent or the displayed submission details.
    pub revision: u64,
    /// Apply additionally identifies the proposal edit and local evaluation on screen.
    pub review_revision: u64,
    pub original_instance: Option<u64>,
    pub prompt: String,
    pub prompt_seq: u64,
    pub destination: String,
    pub disclosure: String,
    pub message: String,
    pub before: String,
    pub after: String,
}
impl Command {
    pub fn from_view(editor: &Editor, action: Action) -> Self {
        Self {
            instance: editor.tree.as_ref().map_or(0, |t| t.instance),
            revision: editor.assistant.as_ref().map_or(0, |v| match action {
                Action::Apply => v.review_revision,
                _ => v.revision,
            }),
            action,
        }
    }
}
impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmartPlaylistAssistant")
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub(super) struct Library {
    changes: watch::Receiver<u64>,
    index: watch::Receiver<crate::library_index::Status>,
    history: watch::Receiver<crate::listening_history::Status>,
}
impl Library {
    pub(super) fn snapshot(port: &dyn crate::vm::ports::ListeningHistoryPort) -> Self {
        let mut lib = Self {
            changes: port.changes(),
            index: port.library_status(),
            history: port.status(),
        };
        lib.changes.borrow_and_update();
        lib.index.borrow_and_update();
        lib.history.borrow_and_update();
        lib
    }
    fn current(&self) -> bool {
        matches!(self.changes.has_changed(), Ok(false))
            && matches!(self.index.has_changed(), Ok(false))
            && matches!(self.history.has_changed(), Ok(false))
    }
}
struct Fence {
    form_revision: u64,
    request_revision: u64,
    config: ai::Settings,
    epoch: u64,
    scope: Scope,
    visit: u64,
    route: Route,
    instance: u64,
    draft_revision: u64,
    library: Library,
    aliases: Aliases,
    names: bool,
    rules: bool,
    history_enabled: bool,
}
#[derive(Default)]
pub(super) struct Assistant {
    pub(super) view: View,
    task: Option<tokio::task::AbortHandle>,
    fence: Option<Fence>,
    original: Option<Editor>,
    pub(super) read_library: Option<Library>,
    indexed: Option<Library>,
    // Compared locally before Interpret; only the revision travels back in a button command.
    disclosed: Option<(ai::Settings, Aliases, String)>,
}
impl Drop for Assistant {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

fn describe(e: &Editor) -> String {
    let sorts = [
        "Random",
        "Most played",
        "Least played",
        "Recently played",
        "Title A–Z",
        "Duration ascending",
        "Duration descending",
    ];
    let mut text = format!(
        "{} · {} · {}",
        e.name,
        sorts.get(e.sort).unwrap_or(&"Unknown sort"),
        if e.limit.is_empty() {
            "No limit".to_string()
        } else {
            format!("Limit {}", e.limit)
        }
    );
    if let Some(t) = &e.tree {
        for row in &t.rows {
            if !matches!(&row.kind, crate::vm::smart_tree::RowKind::Add { .. }) {
                text.push_str(&format!("\n{}{}", "  ".repeat(row.depth), row.label));
            }
        }
    }
    text
}

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    fn assistant_instance(&self) -> u64 {
        self.smart
            .editor
            .as_ref()
            .and_then(|e| e.tree.as_ref())
            .map_or(0, |t| t.instance)
    }
    fn assistant_current(&self) -> bool {
        self.smart.assist.fence.as_ref().is_some_and(|f| {
            self.smart_active()
                && self.epoch == f.epoch
                && self.seq == f.visit
                && self.page.route == f.route
                && self.smart_scope().as_ref() == Some(&f.scope)
                && self.assistant_instance() == f.instance
                && self.smart.revision == f.draft_revision
                && self.settings.dj_prompts == f.config
                && self.settings.listening_history == f.history_enabled
                && f.library.current()
                && f.names == self.smart.assist.view.names
                && f.rules == self.smart.assist.view.rules
                && self.smart.editor.as_ref().is_some_and(|e| {
                    Aliases::new(&e.playlists, f.names, &f.config.api_key) == f.aliases
                })
        })
    }
    pub(super) fn assistant_view(&mut self) -> Option<Box<View>> {
        if !self.smart.tree || self.assistant_instance() == 0 || !self.settings.dj_prompts.enabled {
            return None;
        }
        let endpoint = self.settings.dj_prompts.endpoint().ok()?;
        let mut view = self.smart.assist.view.clone();
        view.destination = format!("{} · {}", endpoint, self.settings.dj_prompts.model.trim());
        if view.open && !view.reviewing {
            let editor = self.smart.editor.as_ref()?;
            let key = &self.settings.dj_prompts.api_key;
            let aliases = Aliases::new(&editor.playlists, view.names, key);
            if (view.names || view.rules)
                && let Ok(draft) = editor.rules()
            {
                view.disclosure = match aliases.context(&draft, &editor.playlists, view.rules, key)
                {
                    Ok(Some(context)) => {
                        serde_json::to_string(&context).expect("serializable context")
                    }
                    Ok(None) => "No eligible names.".into(),
                    Err(_) => "Too large to send. Reduce optional sharing.".into(),
                };
            }
            if !view.busy {
                let disclosed = (
                    self.settings.dj_prompts.clone(),
                    aliases,
                    view.disclosure.clone(),
                );
                if self.smart.assist.disclosed.as_ref() != Some(&disclosed) {
                    self.smart.assist.disclosed = Some(disclosed);
                    self.bump_assist();
                    view.revision = self.smart.assist.view.revision;
                }
            }
        }
        if let Some(original) = &self.smart.assist.original {
            view.original_instance = original.tree.as_ref().map(|t| t.instance);
            view.before = describe(original);
            view.after = describe(self.smart.editor.as_ref()?);
            view.ready &= self.assistant_current();
        }
        Some(Box::new(view))
    }
    fn bump_assist(&mut self) {
        self.smart.assist.view.revision = self.smart.assist.view.revision.wrapping_add(1);
    }
    fn retire_assist(&mut self) {
        if let Some(task) = self.smart.assist.task.take() {
            task.abort();
        }
        self.smart.assist.fence = None;
        self.smart.assist.view.busy = false;
        self.smart.assist.view.reviewing = false;
        self.smart.assist.view.ready = false;
        self.bump_assist();
    }
    pub(super) fn assistant_cancel(&mut self, message: &str) {
        self.retire_assist();
        if let Some(mut original) = self.smart.assist.original.take() {
            // Automatic retirement returns to this same draft, including its queued edits.
            if self
                .smart
                .editor
                .as_ref()
                .is_some_and(|p| p.playlists != original.playlists)
            {
                // The fresh index described the proposal's catalog. Refresh the restored one.
                self.smart.assist.indexed = None;
            }
            original.preview = "Evaluating…".into();
            self.smart.editor = Some(original);
            self.schedule_preview();
        }
        self.smart.assist.view.message = message.into();
    }
    pub(super) fn assistant_check(&mut self) -> bool {
        if self.smart.assist.fence.is_some() && !self.assistant_current() {
            self.assistant_cancel(
                "The draft, account, library or settings changed. Interpret again.",
            );
            self.push_smart_editor();
            return false;
        }
        true
    }
    pub(super) fn assistant_indexed(&mut self) {
        self.smart.assist.indexed = self.smart.assist.read_library.take();
    }
    pub(super) fn assistant_preview(&mut self, has_matches_result: bool) {
        if self.smart.assist.original.is_some() {
            self.smart.assist.view.ready = has_matches_result && self.assistant_current();
            self.smart.assist.view.review_revision =
                self.smart.assist.view.review_revision.wrapping_add(1);
        }
    }
    pub(super) fn assistant_edited(&mut self) {
        self.smart.revision = self.smart.revision.wrapping_add(1);
        if self.smart.assist.original.is_some() {
            if let Some(f) = &mut self.smart.assist.fence {
                f.draft_revision = self.smart.revision;
            }
            self.assistant_preview(false);
        } else if self.smart.assist.view.busy {
            self.assistant_cancel("Your draft changed. Interpret again.");
        }
    }

    pub(in crate::vm::model) fn assistant_command(&mut self, c: Command) {
        tracing::debug!(target: "smart_playlist_ui", action = ?c.action, same_editor = self.assistant_instance() == c.instance, "editor action");
        if self.smart.writing
            || c.instance == 0
            || !self.smart_active()
            || !matches!(self.page.route, Route::SmartPlaylistEdit(_))
        {
            return;
        }
        self.assistant_check();
        // A click can arrive just after Interpret starts, or its reply installs the proposal.
        let request_control = matches!(
            c.action,
            Action::Cancel | Action::Names(_) | Action::Rules(_)
        ) && self.smart.assist.fence.as_ref().is_some_and(|f| {
            (c.revision == f.form_revision || c.revision == f.request_revision)
                && (self.assistant_original_instance() == Some(c.instance)
                    || (self.smart.assist.view.busy && c.instance == f.instance))
        });
        if self.assistant_instance() != c.instance && !request_control {
            return;
        }
        let open = self.smart.assist.view.open;
        match c.action {
            Action::Save if !open => {
                self.smart_save();
                return;
            }
            Action::Close if !open => {
                self.smart_cancel();
                return;
            }
            Action::Delete if !open => {
                self.smart_edit("delete", 0, String::new());
                return;
            }
            _ if !self.settings.dj_prompts.enabled
                || self.settings.dj_prompts.endpoint().is_err() =>
            {
                return;
            }
            Action::Open if !open => {
                self.smart.assist.view.open = true;
                self.bump_assist();
            }
            Action::Cancel if open => {
                self.assistant_cancel("");
                self.close_assistant();
            }
            Action::Names(value) | Action::Rules(value) if open => {
                if !request_control && !self.assistant_shown(c.revision) {
                    return;
                }
                self.assistant_cancel("");
                if matches!(c.action, Action::Names(_)) {
                    self.smart.assist.view.names = value;
                } else {
                    self.smart.assist.view.rules = value;
                }
            }
            Action::Interpret
                if open && self.smart.assist.original.is_none() && !self.smart.assist.view.busy =>
            {
                if !self.assistant_shown(c.revision) {
                    return;
                }
                self.assistant_submit()
            }
            Action::Apply if open && self.smart.assist.original.is_some() => {
                if !self.smart.assist.view.ready
                    || c.revision != self.smart.assist.view.review_revision
                {
                    self.smart.assist.view.message =
                        "Review the updated local preview before applying.".into();
                    self.push_smart_editor();
                    return;
                }
                if self
                    .smart
                    .editor
                    .as_ref()
                    .is_none_or(|e| e.rules().is_err())
                {
                    return;
                }
                self.smart.assist.original = None;
                self.retire_assist();
                self.close_assistant();
            }
            _ => return,
        }
        self.push_smart_editor();
    }
    pub(super) fn close_assistant(&mut self) {
        self.smart.assist.disclosed = None;
        self.smart.assist.view = View::default();
        // A closed form can never grant a later request or Save through its old callbacks.
        if let Some(t) = self.smart.editor.as_mut().and_then(|e| e.tree.as_mut()) {
            t.renew_instance();
        }
    }
    fn assistant_shown(&mut self, revision: u64) -> bool {
        if self
            .assistant_view()
            .is_some_and(|view| view.revision == revision)
        {
            return true;
        }
        self.smart.assist.view.message =
            "Review the current provider and sharing details, then try again.".into();
        self.push_smart_editor();
        false
    }
    pub(in crate::vm::model) fn assistant_prompt(&mut self, instance: u64, seq: u64, text: String) {
        if !self.smart_active() {
            return;
        }
        self.assistant_check();
        if self.assistant_original_instance() == Some(instance)
            && text != self.smart.assist.view.prompt
            && seq > self.smart.assist.view.prompt_seq
            && text.chars().count() <= 500
        {
            self.assistant_cancel("Your draft changed. Interpret again.");
        }
        let v = &self.smart.assist.view;
        if self.assistant_instance() != instance
            || !v.open
            || v.reviewing
            || seq <= v.prompt_seq
            || text.chars().count() > 500
        {
            return;
        }
        if text != v.prompt {
            if v.busy {
                self.retire_assist();
            }
            self.smart.assist.view.prompt = text;
            self.smart.assist.view.message.clear();
        }
        self.smart.assist.view.prompt_seq = seq;
        self.push_smart_editor();
    }
    fn assistant_submit(&mut self) {
        let form_revision = self.smart.assist.view.revision;
        self.retire_assist();
        let Some(editor) = self.smart.editor.as_ref() else {
            return;
        };
        let Ok(draft) = editor.rules() else {
            self.smart.assist.view.message = "Finish the invalid manual edit first.".into();
            return;
        };
        let Some(library) = self.smart.assist.indexed.clone().filter(|l| l.current()) else {
            self.smart.assist.view.message =
                "Waiting for a current local library preview. Try Interpret again.".into();
            self.schedule_preview();
            return;
        };
        let v = &self.smart.assist.view;
        let prompt = v.prompt.clone();
        let Some(requested_names) = smart_ai::prompt_names(&prompt) else {
            self.smart.assist.view.message = smart_ai::UNSUPPORTED.into();
            return;
        };
        let aliases = Aliases::new(
            &editor.playlists,
            v.names,
            &self.settings.dj_prompts.api_key,
        );
        let Ok(context) = aliases.context(
            &draft,
            &editor.playlists,
            v.rules,
            &self.settings.dj_prompts.api_key,
        ) else {
            self.smart.assist.view.message =
                "The optional context exceeds 8 KiB. Turn off rule or name sharing and try again."
                    .into();
            return;
        };
        let local_playlists = editor.playlists.clone();
        let config = self.settings.dj_prompts.clone();
        let revision = v.revision;
        self.smart.assist.fence = Some(Fence {
            form_revision,
            request_revision: revision,
            epoch: self.epoch,
            scope: self.smart.scope.clone().expect("active editor"),
            visit: self.seq,
            route: self.page.route.clone(),
            instance: self.assistant_instance(),
            draft_revision: self.smart.revision,
            library,
            config: config.clone(),
            aliases: aliases.clone(),
            names: v.names,
            rules: v.rules,
            history_enabled: self.settings.listening_history,
        });
        self.smart.assist.view.busy = true;
        self.smart.assist.view.message = "Interpreting…".into();
        let tx = self.internal.clone();
        let service = self.ai.clone();
        let instance = self.assistant_instance();
        self.smart.assist.task = Some(self.tasks.spawn(async move {
            let result = service
                .request_schema_context(
                    &config,
                    smart_ai::task(),
                    &prompt,
                    context,
                    |r: smart_ai::Reply| {
                        r.propose(draft, &aliases, &requested_names, &local_playlists)
                    },
                )
                .await;
            let _ = tx.send(Internal::Smart(Event::Assistant {
                instance,
                revision,
                result,
            }));
        }));
    }
    pub(super) fn assistant_response(
        &mut self,
        instance: u64,
        revision: u64,
        result: Result<Option<SmartPlaylist>, ai::Error>,
    ) {
        if self.assistant_instance() != instance
            || self.smart.assist.view.revision != revision
            || !self.smart.assist.view.busy
            || !self.smart_active()
            || !self.assistant_check()
        {
            return;
        }
        self.smart.assist.task = None;
        self.smart.assist.view.busy = false;
        self.bump_assist();
        if let Ok(Some(rules)) = result {
            let Some(original) = self.smart.editor.take() else {
                return;
            };
            let mut proposed = Editor::new(&rules, original.playlists.clone());
            proposed.enable_tree(&rules.root);
            proposed.existing = original.existing;
            self.smart.assist.original = Some(original);
            self.smart.editor = Some(proposed);
            let instance = self.assistant_instance();
            self.smart
                .assist
                .fence
                .as_mut()
                .expect("current request")
                .instance = instance;
            self.smart.assist.view.reviewing = true;
            self.smart.assist.view.message =
                "Review and edit the proposed rules, then check the local matches.".into();
            self.validate_editor();
            self.schedule_preview();
            return;
        }
        self.smart.assist.fence = None;
        let message = match result {
            Ok(_) => smart_ai::UNSUPPORTED,
            Err(ai::Error::Invalid) => {
                "The provider returned invalid rules, changed an unrequested setting, or omitted a requested name or alternative. Check whether the requested conditions conflict with your existing draft."
            }
            Err(ai::Error::Busy) => "Another AI request is in progress.",
            Err(e) => e.message(),
        };
        self.smart.assist.view.message = message.into();
        self.push_smart_editor();
    }
    pub(super) fn queued_tree_edit(&mut self, command: &crate::vm::smart_tree::Command) -> bool {
        if self.assistant_original_instance() != Some(command.instance) {
            return false;
        }
        let original = self
            .smart
            .assist
            .original
            .as_mut()
            .expect("original instance");
        let revision = original.tree.as_ref().map(|t| t.revision);
        original.tree_command(command.clone());
        if original.tree.as_ref().map(|t| t.revision) != revision {
            self.assistant_cancel("Your draft changed. Interpret again.");
            self.assistant_edited();
            self.validate_editor();
            self.schedule_preview();
        }
        true
    }
    pub(super) fn assistant_original_instance(&self) -> Option<u64> {
        self.smart
            .assist
            .original
            .as_ref()?
            .tree
            .as_ref()
            .map(|t| t.instance)
    }
}
