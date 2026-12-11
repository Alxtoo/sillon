use super::*;
use crate::dj_prompts::{Allowed, Error, Interpretation, Pool};

/// Character bounds the runtime applies to accepted DJ prompt settings and prompt text.
pub const URL_MAX: usize = 2048;
pub const MODEL_MAX: usize = 200;
pub const TEXT_MAX: usize = 501;

#[derive(Clone, PartialEq)]
pub struct Command {
    pub action: String,
    pub text: String,
    pub revision: u64,
}
impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DjPromptCommand")
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Default, PartialEq)]
pub struct View {
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub send_names: bool,
    pub key_status: &'static str,
    pub status: &'static str,
    pub visible: bool,
    pub ready: bool,
    pub readiness_note: &'static str,
    pub busy: bool,
    pub note: String,
    pub error: &'static str,
    pub summary: String,
    pub revision: u64,
    pub text: String,
    /// The last client edit sequence (`Command::revision`) applied per text input. The GPUI
    /// frontend reconciles its fields with these; Slint does not read them.
    pub edit_seq: u64,
    pub url_seq: u64,
    pub model_seq: u64,
}
impl std::fmt::Debug for View {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DjPromptView")
            .field("visible", &self.visible)
            .field("busy", &self.busy)
            .finish_non_exhaustive()
    }
}
#[derive(Default)]
pub(super) struct State {
    generation: u64,
    task: Option<tokio::task::AbortHandle>,
    scope: Option<(Option<u64>, String)>,
    allowed: Allowed,
    pending: Option<Interpretation>,
    text: String,
    error: Option<Error>,
    edit_seq: u64,
    url_seq: u64,
    model_seq: u64,
}
pub(super) struct Event {
    generation: u64,
    epoch: u64,
    scope: (Option<u64>, String),
    result: Result<Interpretation, Error>,
}

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    pub(super) fn dj_prompt_clear_text(&mut self) {
        self.dj_prompt.text.clear();
        self.prompt_render();
    }
    fn prompt_allowed(&self) -> Allowed {
        if !self.settings.dj_prompts.send_tag_names {
            return Allowed::default();
        }
        let names: Vec<_> = self.dj.sources.iter().map(|(_, n)| n.clone()).collect();
        Allowed {
            tags: self.dj.tags.iter().map(|(_, n)| n.clone()).collect(),
            // Ambiguous names cannot resolve safely to one account-local definition.
            smart_playlists: names
                .iter()
                .filter(|n| names.iter().filter(|v| v == n).count() == 1)
                .cloned()
                .collect(),
        }
    }
    pub(super) fn prompt_cancel(&mut self) {
        if let Some(task) = self.dj_prompt.task.take() {
            task.abort();
        }
        self.dj_prompt.generation = self.dj_prompt.generation.wrapping_add(1);
        self.dj_prompt.pending = None;
        self.dj_prompt.error = None;
        self.dj_prompt.scope = None;
        self.prompt_render();
    }
    pub(super) fn prompt_action(&mut self, command: Command) {
        let Command {
            action,
            text,
            revision,
        } = command;
        if matches!(action.as_str(), "enabled" | "url" | "model" | "names") {
            if self.page.route != Route::Settings {
                return;
            }
            self.prompt_cancel();
            let config = &mut self.settings.dj_prompts;
            // Each sequence is reported together with the value it produced, after the cancel render.
            match action.as_str() {
                "enabled" => config.enabled = text == "true",
                "url" => {
                    config.base_url = text.chars().take(URL_MAX).collect();
                    self.dj_prompt.url_seq = self.dj_prompt.url_seq.max(revision);
                }
                "model" => {
                    config.model = text.chars().take(MODEL_MAX).collect();
                    self.dj_prompt.model_seq = self.dj_prompt.model_seq.max(revision);
                }
                "names" => config.send_tag_names = text == "true",
                _ => unreachable!(),
            }
            self.save_settings_now();
            self.prompt_render();
            return;
        }
        self.dj_sync();
        if self.page.route != Route::SmartDj
            || (action != "edit" && revision != self.dj_prompt.generation)
        {
            return;
        }
        match action.as_str() {
            "edit" => {
                self.prompt_cancel();
                self.dj_prompt.text = text.chars().take(TEXT_MAX).collect();
                self.dj_prompt.edit_seq = self.dj_prompt.edit_seq.max(revision);
            }
            "cancel" => self.prompt_cancel(),
            "apply" => {
                if self.dj_prompt.scope != self.dj.scope
                    || self.prompt_allowed() != self.dj_prompt.allowed
                    || !self.settings.dj_prompts.enabled
                {
                    self.prompt_cancel();
                    return;
                }
                let Some(pending) = self.dj_prompt.pending.take() else {
                    return;
                };
                let Ok(knobs) = pending.validate(&self.prompt_allowed()) else {
                    self.prompt_cancel();
                    return;
                };
                let source = match &pending.pool {
                    Pool::SmartPlaylist { name } => self
                        .dj
                        .sources
                        .iter()
                        .find(|(_, n)| n == name)
                        .map(|(id, _)| id.clone()),
                    _ => None,
                };
                if matches!(pending.pool, Pool::SmartPlaylist { .. }) && source.is_none() {
                    self.prompt_cancel();
                    return;
                }
                self.prompt_cancel();
                self.dj_apply_prompt(knobs, source);
            }
            "submit" | "retry" => {
                if self.dj_prompt.task.is_some() {
                    return;
                }
                if !self.settings.dj_prompts.enabled {
                    return;
                }
                let Some(scope) = self
                    .dj
                    .scope
                    .clone()
                    .filter(|_| self.dj.built && !self.dj.dirty && self.dj.task.is_none())
                else {
                    return;
                };
                self.prompt_cancel();
                self.dj_prompt.scope = Some(scope.clone());
                self.dj_prompt.allowed = self.prompt_allowed();
                let allowed = self.dj_prompt.allowed.clone();
                let config = self.settings.dj_prompts.clone();
                let prompt = self.dj_prompt.text.clone();
                let service = self.ai.clone();
                let generation = self.dj_prompt.generation;
                let epoch = self.epoch;
                let tx = self.internal.clone();
                self.dj_prompt.task = Some(self.tasks.spawn(async move {
                    let result = service.interpret(&config, &prompt, &allowed).await;
                    let _ = tx.send(Internal::DjPrompt(Event {
                        generation,
                        epoch,
                        scope,
                        result,
                    }));
                }));
            }
            _ => return,
        }
        self.prompt_render();
    }
    pub(super) fn prompt_event(&mut self, event: Event) {
        self.dj_sync();
        if event.generation != self.dj_prompt.generation
            || event.epoch != self.epoch
            || Some(&event.scope) != self.dj.scope.as_ref()
            || self.page.route != Route::SmartDj
            || !self.settings.dj_prompts.enabled
        {
            return;
        }
        self.dj_prompt.task = None;
        if self.prompt_allowed() != self.dj_prompt.allowed {
            self.prompt_cancel();
            return;
        }
        match event.result {
            Ok(value) => self.dj_prompt.pending = Some(value),
            Err(error) => self.dj_prompt.error = Some(error),
        }
        self.prompt_render();
    }
    pub(super) fn prompt_render(&self) {
        let c = &self.settings.dj_prompts;
        let endpoint = c.endpoint().ok();
        let host = endpoint
            .as_ref()
            .and_then(url::Url::host_str)
            .unwrap_or_default();
        let note = format!(
            "Sends your text{} to {host}.",
            if c.send_tag_names {
                ", tag names and smart playlist names"
            } else {
                ""
            }
        );
        let ready =
            self.dj.scope.is_some() && self.dj.built && !self.dj.dirty && self.dj.task.is_none();
        self.ui.send(UiUpdate::DjPrompt(View {
            enabled: c.enabled,
            base_url: c.base_url.clone(),
            model: c.model.clone(),
            send_names: c.send_tag_names,
            key_status: if c.api_key.is_empty() {
                "API key: not set (fine for local servers)"
            } else {
                "API key: set in config.toml"
            },
            status: c.status(),
            visible: c.enabled && endpoint.is_some(),
            ready,
            readiness_note: if ready {
                ""
            } else {
                "Interpret is available once your library index is ready."
            },
            busy: self.dj_prompt.task.is_some(),
            note,
            error: self.dj_prompt.error.map_or("", Error::message),
            summary: self
                .dj_prompt
                .pending
                .as_ref()
                .map(Interpretation::summary)
                .unwrap_or_default(),
            revision: self.dj_prompt.generation,
            text: self.dj_prompt.text.clone(),
            edit_seq: self.dj_prompt.edit_seq,
            url_seq: self.dj_prompt.url_seq,
            model_seq: self.dj_prompt.model_seq,
        }));
    }
}
