use super::*;
use ytm_player::{DiscoverySignals, ShuffleMode};

type Scope = (Option<u64>, String);
#[derive(Default)]
pub(super) struct State {
    scope: Option<Scope>,
    generation: u64,
    task: Option<tokio::task::AbortHandle>,
    last: Option<tokio::time::Instant>,
    dirty: bool,
    scheduled: bool,
    pub(super) has_signals: bool,
}
pub(super) enum Event {
    Due {
        generation: u64,
        scope: Scope,
    },
    Read {
        generation: u64,
        scope: Scope,
        result: Result<DiscoverySignals, String>,
    },
}

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    fn discovery_scope(&self) -> Option<Scope> {
        if self.busy_account
            || !self.health.signed_in
            || !self.settings.listening_history
            || self.settings.shuffle_mode != ShuffleMode::Discovery
        {
            return None;
        }
        let status = self.history.as_ref()?.status().borrow().clone();
        let account = status
            .account
            .filter(|a| ytm_core::history::library::valid_account(a))?;
        status.available.then_some((status.session, account))
    }

    /// Also called before UI commands: an unread scope watch must not leak old signals
    /// into a shuffle action. FIFO player commands clear them before that action.
    pub(super) fn discovery_sync(&mut self) {
        let scope = self.discovery_scope();
        if scope == self.discovery.scope {
            return;
        }
        if let Some(task) = self.discovery.task.take() {
            task.abort();
        }
        self.discovery = State {
            generation: self.discovery.generation.wrapping_add(1),
            scope,
            ..Default::default()
        };
        self.player
            .send(Command::SetDiscoverySignals(Arc::default()));
        self.push_settings();
        if self.discovery.scope.is_some() {
            self.discovery_read();
        }
    }

    pub(super) fn discovery_changed(&mut self) {
        let old = self.discovery.generation;
        self.discovery_sync();
        if self.discovery.scope.is_none() || old != self.discovery.generation {
            return;
        }
        self.discovery.dirty = true;
        self.discovery_schedule();
    }

    fn discovery_schedule(&mut self) {
        // Dirty survives concurrent reads and all history/smart/stats writes.
        if !self.discovery.dirty || self.discovery.scheduled || self.discovery.task.is_some() {
            return;
        }
        let Some(scope) = self.discovery.scope.clone() else {
            return;
        };
        self.discovery.scheduled = true;
        let generation = self.discovery.generation;
        let deadline = self
            .discovery
            .last
            .unwrap_or_else(tokio::time::Instant::now)
            + Duration::from_secs(10);
        self.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            Internal::Discovery(Event::Due { generation, scope })
        });
    }

    fn discovery_read(&mut self) {
        let Some(scope) = self.discovery.scope.clone() else {
            return;
        };
        let Some(port) = self.history.clone() else {
            return;
        };
        self.discovery.dirty = false;
        self.discovery.scheduled = false;
        self.discovery.last = Some(tokio::time::Instant::now());
        let generation = self.discovery.generation;
        let tx = self.internal.clone();
        self.discovery.task = Some(self.tasks.spawn(async move {
            let result = port.discovery_read(scope.0, scope.1.clone()).await;
            let _ = tx.send(Internal::Discovery(Event::Read {
                generation,
                scope,
                result,
            }));
        }));
    }

    pub(super) fn discovery_event(&mut self, event: Event) {
        self.discovery_sync();
        let (generation, scope) = match &event {
            Event::Due { generation, scope }
            | Event::Read {
                generation, scope, ..
            } => (*generation, scope),
        };
        if generation != self.discovery.generation || Some(scope) != self.discovery.scope.as_ref() {
            return;
        }
        match event {
            Event::Due { .. } => self.discovery_read(),
            Event::Read { result, .. } => {
                self.discovery.task = None;
                let signals = Arc::new(result.unwrap_or_default());
                self.discovery.has_signals = !signals.is_empty();
                self.player.send(Command::SetDiscoverySignals(signals));
                self.push_settings();
                self.discovery_schedule();
            }
        }
    }
}
