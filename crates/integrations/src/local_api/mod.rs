//! Opt-in local endpoints (docs/local-apis.md): the stream widget server and the
//! Toolbelt volume control pipe. Each runs only while its switch is on.

pub mod pipe;
pub mod widget;

use crate::{
    ActionSink, ArtworkUrl, IntegrationConfig, IntegrationStatus, LocalApiStatus, hub::Snapshot,
};
use std::{
    future::Future,
    net::SocketAddr,
    sync::{Arc, OnceLock},
};
use tokio::{
    sync::{Mutex, watch},
    task::{AbortHandle, JoinHandle},
    time::{Duration, timeout},
};

pub(crate) struct Deps {
    pub config: watch::Receiver<IntegrationConfig>,
    pub snapshots: watch::Receiver<Snapshot>,
    pub status: watch::Sender<IntegrationStatus>,
    pub artwork: ArtworkUrl,
    pub actions: Arc<OnceLock<ActionSink>>,
    pub widget_addr: SocketAddr,
    pub pipe_name: String,
}

pub(crate) struct Services {
    stop: watch::Sender<bool>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    aborts: Vec<AbortHandle>,
}

impl Services {
    pub(crate) fn start(deps: Deps) -> Self {
        let (stop, _) = watch::channel(false);
        let tasks = vec![
            tokio::spawn(widget::supervise(
                deps.config.clone(),
                stop.subscribe(),
                deps.status.clone(),
                deps.snapshots.clone(),
                deps.artwork,
                deps.widget_addr,
            )),
            tokio::spawn(pipe::supervise(
                deps.config,
                stop.subscribe(),
                deps.status,
                deps.snapshots,
                deps.actions,
                deps.pipe_name,
            )),
        ];
        Self {
            stop,
            aborts: tasks.iter().map(JoinHandle::abort_handle).collect(),
            tasks: Mutex::new(tasks),
        }
    }

    pub(crate) fn request_stop(&self) {
        self.stop.send_replace(true);
    }

    /// Close listeners and pipes.
    pub(crate) async fn finish(&self) {
        self.request_stop();
        let result = timeout(Duration::from_secs(1), async {
            for task in self.tasks.lock().await.drain(..) {
                if let Err(error) = task.await {
                    tracing::error!(panicked = error.is_panic(), "local API service failed");
                }
            }
        })
        .await;
        if result.is_err() {
            self.abort();
        }
    }

    pub(crate) fn abort(&self) {
        for abort in &self.aborts {
            abort.abort();
        }
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        self.request_stop();
        self.abort();
    }
}

pub(crate) fn publish(
    status: &watch::Sender<IntegrationStatus>,
    field: fn(&mut IntegrationStatus) -> &mut LocalApiStatus,
    value: LocalApiStatus,
) {
    status.send_if_modified(|s| {
        let slot = field(s);
        let changed = *slot != value;
        *slot = value;
        changed
    });
}

/// Runs `serve` while `enabled` holds. A server that ends early (failed to start) keeps
/// its reported status until the switch goes off. `off` runs after the server is dropped
/// because the switch went off, never on stop.
pub(crate) async fn run_switch<Fut: Future<Output = ()>, Off: Future<Output = ()>>(
    mut config: watch::Receiver<IntegrationConfig>,
    enabled: fn(&IntegrationConfig) -> bool,
    mut stop: watch::Receiver<bool>,
    mut serve: impl FnMut() -> Fut,
    mut off: impl FnMut() -> Off,
) {
    loop {
        loop {
            if *stop.borrow_and_update() {
                return;
            }
            if enabled(&config.borrow_and_update()) {
                break;
            }
            tokio::select! {
                changed = config.changed() => if changed.is_err() { return },
                changed = stop.changed() => if changed.is_err() { return },
            }
        }
        let switched_off = {
            let server = serve();
            tokio::pin!(server);
            let mut serving = true;
            loop {
                tokio::select! {
                    () = &mut server, if serving => serving = false,
                    changed = config.changed() => {
                        if changed.is_err() {
                            break false;
                        }
                        if !enabled(&config.borrow_and_update()) {
                            break true;
                        }
                    }
                    changed = stop.changed() => if changed.is_err() || *stop.borrow() { break false },
                }
            }
        };
        if !switched_off {
            return;
        }
        off().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn switch_starts_on_enable_drops_on_disable_and_stop_skips_off() {
        let (config, config_rx) = watch::channel(IntegrationConfig::default());
        let (stop, stop_rx) = watch::channel(false);
        let starts = Arc::new(AtomicUsize::new(0));
        let offs = Arc::new(AtomicUsize::new(0));
        let (alive, mut alive_rx) = watch::channel(0usize);
        let task = tokio::spawn({
            let (starts, offs) = (starts.clone(), offs.clone());
            async move {
                run_switch(
                    config_rx,
                    |c| c.widget_server,
                    stop_rx,
                    || {
                        starts.fetch_add(1, Ordering::SeqCst);
                        let alive = alive.clone();
                        async move {
                            alive.send_modify(|n| *n += 1);
                            // Counts down when the server future is dropped.
                            struct Guard(watch::Sender<usize>);
                            impl Drop for Guard {
                                fn drop(&mut self) {
                                    self.0.send_modify(|n| *n -= 1);
                                }
                            }
                            let _guard = Guard(alive);
                            std::future::pending::<()>().await
                        }
                    },
                    || {
                        offs.fetch_add(1, Ordering::SeqCst);
                        std::future::ready(())
                    },
                )
                .await
            }
        });
        let on = IntegrationConfig {
            widget_server: true,
            ..Default::default()
        };
        config.send_replace(on.clone());
        alive_rx.wait_for(|n| *n == 1).await.unwrap();
        // Unrelated config changes keep the server.
        config.send_replace(IntegrationConfig {
            media_controls: true,
            ..on.clone()
        });
        tokio::task::yield_now().await;
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        config.send_replace(IntegrationConfig::default());
        alive_rx.wait_for(|n| *n == 0).await.unwrap();
        tokio::task::yield_now().await;
        assert_eq!(offs.load(Ordering::SeqCst), 1);
        config.send_replace(on);
        alive_rx.wait_for(|n| *n == 1).await.unwrap();
        stop.send_replace(true);
        task.await.unwrap();
        assert_eq!(*alive_rx.borrow(), 0);
        assert_eq!(offs.load(Ordering::SeqCst), 1);
        assert_eq!(starts.load(Ordering::SeqCst), 2);
    }
}
