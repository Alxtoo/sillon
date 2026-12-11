use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::manifest::Capability;
use crate::protocol::Event;
use tokio::sync::Notify;

#[derive(Default)]
pub struct Events {
    queue: Mutex<VecDeque<QueuedEvent>>,
    notify: Notify,
    drops: AtomicU64,
}
#[derive(Clone)]
pub struct QueuedEvent {
    pub generation: u64,
    pub event: Event,
}
impl Events {
    pub fn push(&self, event: QueuedEvent) {
        let mut queue = self.queue.lock().unwrap();
        if queue.len() == 256 {
            if let Some(i) = queue
                .iter()
                .position(|e| e.event.capability == Capability::Position)
            {
                queue.remove(i);
            } else if event.event.capability == Capability::Position {
                self.drops.fetch_add(1, Ordering::Relaxed);
                return;
            } else {
                queue.pop_front();
            }
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
        queue.push_back(event);
        drop(queue);
        self.notify.notify_one();
    }
    pub async fn pop(&self) -> QueuedEvent {
        loop {
            let notified = self.notify.notified();
            if let Some(e) = self.queue.lock().unwrap().pop_front() {
                return e;
            }
            notified.await;
        }
    }
    pub fn drops(&self) -> u64 {
        self.drops.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(capability: Capability, n: usize) -> QueuedEvent {
        QueuedEvent {
            generation: 1,
            event: Event {
                capability,
                method: "test",
                params: n.into(),
            },
        }
    }
    #[tokio::test]
    async fn bounded_queue_drops_oldest_position_before_other_events() {
        let q = Events::default();
        q.push(event(Capability::Track, 0));
        q.push(event(Capability::Position, 1));
        for n in 2..256 {
            q.push(event(Capability::Track, n));
        }
        q.push(event(Capability::Playback, 256));
        assert_eq!(q.drops(), 1);
        assert_eq!(q.pop().await.event.params, 0);
        assert_eq!(q.pop().await.event.params, 2);
        assert_eq!(q.queue.lock().unwrap().len(), 254);
        for n in 0..3 {
            q.push(event(Capability::Position, n));
        }
        assert_eq!(q.drops(), 2);
        assert_eq!(q.queue.lock().unwrap().len(), 256);
    }
}
