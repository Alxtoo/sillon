//! Explicit-capability, out-of-process extensions. No account or filesystem API.
pub mod manifest;
mod process;
pub mod protocol;
pub mod queue;
mod runner;

use manifest::{Capability, Consent, Discovered, Preferences};
use protocol::{Backend, Event, Snapshot};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub status: String,
    pub enabled: bool,
    pub valid: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub id: String,
    pub text: String,
    /// Issued fresh for every consent the host creates, never reused within the process.
    /// `Action::Confirm` must carry it.
    pub serial: u64,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub rows: Vec<Row>,
    pub preferences: Preferences,
    pub confirmation: Option<Confirmation>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Rescan,
    Toggle(String, bool),
    /// Grants only the pending consent with this `Confirmation::serial`; otherwise does nothing.
    Confirm(u64),
    /// Dismisses whatever consent is pending (the safe direction, so it needs no identity).
    Cancel,
}

static CONSENT_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone, Copy)]
struct Session {
    generation: u64,
    ready: bool,
}
impl Session {
    fn accepts(self, generation: u64) -> bool {
        self.ready && self.generation == generation
    }
}

pub struct Host {
    actions: mpsc::Sender<Action>,
    events: Arc<queue::Events>,
    snapshot: Arc<Mutex<Snapshot>>,
    session: watch::Sender<Session>,
    state: watch::Receiver<State>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}
impl Host {
    /// `ready` is false until both the main window is shown and the session is ready.
    pub fn start(
        root: PathBuf,
        node: PathBuf,
        preferences: Preferences,
        backend: Arc<dyn Backend>,
        ready: bool,
    ) -> Self {
        let (session, readiness) = watch::channel(Session {
            generation: 0,
            ready,
        });
        let (actions, commands) = mpsc::channel(32);
        let events = Arc::new(queue::Events::default());
        let received = events.clone();
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let (state, view) = watch::channel(State {
            preferences,
            ..Default::default()
        });
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(
            Manager {
                root,
                node,
                backend,
                ready: readiness,
                commands,
                received,
                state,
                stopped,
                snapshot: snapshot.clone(),
                discovered: Vec::new(),
                workers: BTreeMap::new(),
                failures: BTreeMap::new(),
                budgets: BTreeMap::new(),
                epoch: 0,
            }
            .run(),
        );
        Self {
            actions,
            events,
            snapshot,
            session,
            state: view,
            stop,
            task: Mutex::new(Some(task)),
        }
    }
    pub fn action(&self, action: Action) -> bool {
        self.actions.try_send(action).is_ok()
    }
    pub fn state(&self) -> watch::Receiver<State> {
        self.state.clone()
    }
    /// The session adapter owns this view and clears it before suspending readiness.
    pub fn snapshot(&self, snapshot: Snapshot) {
        *self.snapshot.lock().unwrap() = snapshot;
    }
    /// Invalidates queued events synchronously, even while the manager awaits shutdown.
    pub fn set_ready(&self, ready: bool) {
        self.session.send_modify(|session| {
            session.generation += 1;
            session.ready = ready;
        });
    }
    /// Never waits for a child or for the manager.
    pub fn event(&self, event: Event) {
        let session = self.session.borrow();
        if session.ready {
            self.events.push(queue::QueuedEvent {
                generation: session.generation,
                event,
            });
        }
    }
    pub async fn finish(&self) {
        self.stop.send_replace(true);
        let task = self.task.lock().unwrap().take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.stop.send_replace(true);
        if let Some(task) = self.task.get_mut().unwrap().take() {
            task.abort();
        }
    }
}

struct Worker {
    generation: u64,
    session_generation: u64,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    queue: Arc<queue::Events>,
    caps: std::collections::BTreeSet<Capability>,
    last_position: Option<Instant>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}
struct FailureBudget {
    manifest: manifest::Validated,
    history: VecDeque<Instant>,
    next_start: Option<Instant>,
    disabled: bool,
    kind: &'static str,
}
impl FailureBudget {
    fn new(manifest: manifest::Validated) -> Self {
        Self {
            manifest,
            history: VecDeque::new(),
            next_start: None,
            disabled: false,
            kind: "",
        }
    }
    fn record(&mut self, kind: &'static str) -> bool {
        let now = Instant::now();
        while self
            .history
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(600))
        {
            self.history.pop_front();
        }
        self.history.push_back(now);
        self.kind = kind;
        self.disabled = self.history.len() >= 3 || kind == "manifest_changed";
        self.next_start =
            Some(now + Duration::from_secs([1, 5, 30][(self.history.len() - 1).min(2)]));
        self.disabled
    }
}
struct Manager {
    root: PathBuf,
    node: PathBuf,
    backend: Arc<dyn Backend>,
    ready: watch::Receiver<Session>,
    commands: mpsc::Receiver<Action>,
    received: Arc<queue::Events>,
    state: watch::Sender<State>,
    stopped: watch::Receiver<bool>,
    snapshot: Arc<Mutex<Snapshot>>,
    discovered: Vec<Discovered>,
    workers: BTreeMap<String, Worker>,
    failures: BTreeMap<String, String>,
    budgets: BTreeMap<String, Arc<Mutex<FailureBudget>>>,
    epoch: u64,
}

impl Manager {
    async fn stop_workers(&mut self) {
        self.epoch += 1;
        let mut workers = std::mem::take(&mut self.workers);
        for worker in workers.values() {
            worker.stop.send_replace(true);
        }
        for worker in workers.values_mut() {
            let _ = (&mut worker.task).await;
        }
    }
    async fn scan(&mut self) {
        self.stop_workers().await;
        self.failures
            .retain(|_, status| status.starts_with("Failed:"));
        self.epoch += 1;
        let root = self.root.clone();
        self.discovered = tokio::task::spawn_blocking(move || manifest::scan(&root))
            .await
            .unwrap_or_default();
        self.state.send_modify(|s| {
            manifest::reconcile(&mut s.preferences, &self.discovered);
            for d in &self.discovered {
                if let Some(budget) = self.budgets.get(&d.id)
                    && d.result
                        .as_ref()
                        .is_ok_and(|v| *v != budget.lock().unwrap().manifest)
                    && let Some(consent) = s.preferences.get_mut(&d.id)
                {
                    consent.enabled = false;
                }
            }
            s.confirmation = None;
        });
    }
    fn publish(&self) {
        self.state.send_modify(|s| {
            s.rows = self
                .discovered
                .iter()
                .map(|d| match &d.result {
                    Ok(v) => {
                        let enabled = s.preferences.get(&d.id).is_some_and(|p| p.enabled);
                        Row {
                            id: d.id.clone(),
                            name: v.manifest.name.clone(),
                            version: v.manifest.version.clone(),
                            description: v.manifest.description.clone(),
                            enabled,
                            valid: true,
                            status: self.failures.get(&d.id).cloned().unwrap_or_else(|| {
                                if enabled {
                                    "Waiting for session".into()
                                } else {
                                    "Disabled".into()
                                }
                            }),
                        }
                    }
                    Err(reason) => Row {
                        id: d.id.clone(),
                        name: d.id.clone(),
                        version: String::new(),
                        description: String::new(),
                        status: format!("Invalid: {reason}"),
                        enabled: false,
                        valid: false,
                    },
                })
                .collect();
        });
    }
    fn start_workers(&mut self, updates: &mpsc::Sender<(u64, String, &'static str, bool)>) {
        // A worker may finish while scan/suspension awaits its shutdown. Its queued
        // UI update can become stale, but the disable decision must never be lost.
        let mut changed = false;
        for (id, budget) in &self.budgets {
            let budget = budget.lock().unwrap();
            if budget.disabled {
                let status = format!("Failed: {}", budget.kind);
                changed |= self.failures.get(id) != Some(&status);
                self.failures.insert(id.clone(), status);
                changed |= self.state.send_if_modified(|s| {
                    if let Some(c) = s.preferences.get_mut(id)
                        && c.enabled
                    {
                        c.enabled = false;
                        return true;
                    }
                    false
                });
            }
        }
        if changed {
            self.publish();
        }
        let session = *self.ready.borrow();
        if !session.ready || self.ready.has_changed().unwrap_or(true) {
            return;
        }
        for d in &self.discovered {
            let Ok(extension) = &d.result else { continue };
            let enabled =
                self.state.borrow().preferences.get(&d.id).is_some_and(|c| {
                    c.enabled && c.capabilities == extension.manifest.capabilities
                });
            if !enabled || self.workers.contains_key(&d.id) {
                continue;
            }
            let queue = Arc::new(queue::Events::default());
            let config = runner::Config {
                extension: extension.clone(),
                node: self.node.clone(),
                data: self.root.with_file_name("extensions-data"),
                backend: self.backend.clone(),
                snapshot: self.snapshot.clone(),
                events: queue.clone(),
                session: self.ready.clone(),
                generation: session.generation,
            };
            let (stop, mut stopped) = watch::channel(false);
            let updates = updates.clone();
            let id = d.id.clone();
            self.epoch += 1;
            let epoch = self.epoch;
            let budget = self
                .budgets
                .entry(id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(FailureBudget::new(extension.clone()))))
                .clone();
            let task = tokio::spawn(async move {
                loop {
                    if *stopped.borrow() || !config.session.borrow().accepts(config.generation) {
                        return;
                    }
                    let (disabled, deadline) = {
                        let budget = budget.lock().unwrap();
                        (budget.disabled, budget.next_start)
                    };
                    if disabled {
                        return;
                    }
                    if let Some(deadline) = deadline {
                        tokio::select! {
                            _ = stopped.changed() => return,
                            _ = tokio::time::sleep_until(deadline) => {},
                        }
                    }
                    if *stopped.borrow() || !config.session.borrow().accepts(config.generation) {
                        return;
                    }
                    let result = runner::run(&config, &mut stopped, || {
                        tracing::info!(target: "ytm_extensions", outcome = "started");
                        let _ = updates.try_send((epoch, id.clone(), "Running", false));
                    })
                    .await;
                    if result.is_ok() {
                        return;
                    }
                    let kind = result.unwrap_err();
                    // Only internal outcome kinds, never the extension's stderr or payloads.
                    tracing::info!(target: "ytm_extensions", outcome = %format_args!("failed:{kind}"));
                    let disabled = budget.lock().unwrap().record(kind);
                    let _ = updates.try_send((epoch, id.clone(), kind, disabled));
                    if disabled {
                        tracing::info!(target: "ytm_extensions", outcome = "disabled");
                        return;
                    }
                }
            });
            self.workers.insert(
                d.id.clone(),
                Worker {
                    generation: epoch,
                    session_generation: session.generation,
                    stop,
                    task,
                    queue,
                    caps: extension.manifest.capabilities.clone(),
                    last_position: None,
                },
            );
        }
    }
    async fn action(&mut self, action: Action) {
        match action {
            Action::Rescan => self.scan().await,
            Action::Cancel => {
                self.state.send_modify(|s| s.confirmation = None);
            }
            Action::Toggle(id, false) => {
                if let Some(mut worker) = self.workers.remove(&id) {
                    worker.stop.send_replace(true);
                    let _ = (&mut worker.task).await;
                }
                self.failures.remove(&id);
                self.state.send_modify(|s| {
                    if let Some(p) = s.preferences.get_mut(&id) {
                        p.enabled = false;
                    }
                    s.confirmation = None;
                });
                tracing::info!(target: "ytm_extensions", outcome = "disabled");
            }
            Action::Toggle(id, true) => {
                if let Some(v) = self
                    .discovered
                    .iter()
                    .find(|d| d.id == id)
                    .and_then(|d| d.result.as_ref().ok())
                {
                    let capabilities = v
                        .manifest
                        .capabilities
                        .iter()
                        .map(|c| c.description())
                        .collect::<Vec<_>>()
                        .join("; ");
                    let text = format!(
                        "Extensions are separate programs that run on your PC. Only enable ones you trust. {} will be able to: {}.",
                        v.manifest.name,
                        if capabilities.is_empty() {
                            "run without app permissions"
                        } else {
                            &capabilities
                        }
                    );
                    let serial = CONSENT_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.state
                        .send_modify(|s| s.confirmation = Some(Confirmation { id, text, serial }));
                }
            }
            Action::Confirm(serial) => {
                let confirmation = self.state.borrow().confirmation.clone();
                // A stale identity changes nothing; the run loop republishes so the frontend
                // re-syncs. Every scan clears the consent, so a matching identity also means
                // `discovered` (and the capabilities granted below) are those it displayed.
                if confirmation.as_ref().is_none_or(|c| c.serial != serial) {
                    return;
                }
                if let Some(c) = confirmation {
                    let expected = self
                        .discovered
                        .iter()
                        .find(|d| d.id == c.id)
                        .and_then(|d| d.result.as_ref().ok())
                        .cloned();
                    if let Some(expected) = expected {
                        let folder = expected.folder.clone();
                        let checked =
                            tokio::task::spawn_blocking(move || manifest::validate(&folder)).await;
                        if matches!(checked, Ok(Ok(ref v)) if *v == expected) {
                            // Confirmation while already enabled is not recovery.
                            let was_disabled = !self
                                .state
                                .borrow()
                                .preferences
                                .get(&c.id)
                                .is_some_and(|p| p.enabled);
                            if was_disabled {
                                if let Some(mut worker) = self.workers.remove(&c.id) {
                                    worker.stop.send_replace(true);
                                    let _ = (&mut worker.task).await;
                                }
                                self.budgets.remove(&c.id);
                                self.failures.remove(&c.id);
                            }
                            self.state.send_modify(|s| {
                                s.preferences.insert(
                                    c.id,
                                    Consent {
                                        enabled: true,
                                        capabilities: expected.manifest.capabilities,
                                    },
                                );
                            });
                        } else {
                            self.scan().await;
                        }
                    }
                }
                self.state.send_modify(|s| s.confirmation = None);
            }
        }
    }
    async fn run(mut self) {
        let (updates, mut updated) = mpsc::channel(64);
        self.scan().await;
        self.publish();
        self.start_workers(&updates);
        loop {
            tokio::select! {
                biased;
                _ = self.stopped.changed() => break,
                ready = self.ready.changed() => {
                    if ready.is_err() { break; }
                    self.ready.borrow_and_update();
                    // A false/true cycle may coalesce while shutdown or rescan awaits.
                    self.stop_workers().await;
                    self.failures.retain(|_, s| s.starts_with("Failed:"));
                    self.publish();
                },
                Some(action) = self.commands.recv() => { self.action(action).await; self.publish(); },
                Some((epoch, id, kind, disable)) = updated.recv() => {
                    if !self.workers.get(&id).is_some_and(|w| w.generation == epoch) { continue; }
                    self.failures.insert(id.clone(), if kind == "Running" { kind.into() } else { format!("Failed: {kind}") });
                    if disable {
                        self.workers.remove(&id);
                        self.state.send_modify(|s| { if let Some(c) = s.preferences.get_mut(&id) { c.enabled = false; } });
                    }
                    self.publish();
                },
                event = self.received.pop() => {
                    let session = self.ready.borrow();
                    if !session.accepts(event.generation) { continue; }
                    let now = Instant::now();
                    for worker in self.workers.values_mut() {
                        if worker.session_generation != event.generation || !worker.caps.contains(&event.event.capability) { continue; }
                        if event.event.capability == Capability::Position {
                            if worker.last_position.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1)) { continue; }
                            worker.last_position = Some(now);
                        }
                        worker.queue.push(event.clone());
                    }
                },
            }
            self.start_workers(&updates);
        }
        self.stop_workers().await;
    }
}
