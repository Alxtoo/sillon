//! Ordered, bounded transport. A full mailbox backpressures its single model producer.
use std::{
    collections::VecDeque,
    fmt::Write,
    sync::{Condvar, Mutex},
};
use ytm_app_runtime::vm::{model::UiUpdate, ports::UiSink};

pub const MAX_UPDATES: usize = 128;
pub const MAX_BYTES: usize = 256 * 1024 * 1024;
#[derive(Debug, PartialEq)]
pub enum Delivery {
    SettingsSaved(
        bool,
        usize,
        ytm_player::ShuffleMode,
        Option<std::io::ErrorKind>,
    ),
    QueueIdentity(u64, u64, Vec<u64>),
    LikeKnown(u64, String, Option<bool>),
    LikesReset(u64),
    LikePending(u64, String, bool),
    Update(Box<UiUpdate>),
    Account(u64),
    PlaybackReady(u64),
    Pagination(u64, bool),
    Mutations(u64, usize),
    Navigation(u64, ytm_app_runtime::vm::ports::Navigation),
    /// Every command up to this sequence number has been handled by the model (`commands::forward`).
    Processed(u64),
}
pub struct Mailbox {
    state: Mutex<State>,
    space: Condvar,
    wake: async_channel::Sender<()>,
}
#[derive(Default)]
struct State {
    pending: VecDeque<(Delivery, usize)>,
    bytes: usize,
    closed: bool,
    failure: Option<String>,
}

// Count without allocating a formatted copy. Includes a conservative representation allowance.
pub fn payload_cost(value: &impl std::fmt::Debug) -> usize {
    struct Count(usize);
    impl Write for Count {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0 = self.0.saturating_add(s.len());
            Ok(())
        }
    }
    let mut count = Count(0);
    let _ = write!(count, "{value:?}");
    count
        .0
        .saturating_mul(128)
        .saturating_add(std::mem::size_of_val(value))
}
// Coalesce only adjacent values: every intervening update is an ordering barrier.
fn same_key(a: &Delivery, b: &Delivery) -> bool {
    let (Delivery::Update(a), Delivery::Update(b)) = (a, b) else {
        return false;
    };
    match (a.as_ref(), b.as_ref()) {
        (UiUpdate::Position { .. }, UiUpdate::Position { .. }) => true,
        (UiUpdate::Page(a), UiUpdate::Page(b)) => a.visit == b.visit,
        (UiUpdate::Status { generation: a, .. }, UiUpdate::Status { generation: b, .. }) => a == b,
        (UiUpdate::Now(a), UiUpdate::Now(b)) => {
            a.video_id == b.video_id && a.playing == b.playing && a.loading == b.loading
        }
        (UiUpdate::Queue { .. }, UiUpdate::Queue { .. }) => true,
        (UiUpdate::Suggestions { .. }, UiUpdate::Suggestions { .. })
        | (UiUpdate::Shortcuts(..), UiUpdate::Shortcuts(..))
        | (UiUpdate::Organisation(_), UiUpdate::Organisation(_))
        | (UiUpdate::Filter(_), UiUpdate::Filter(_))
        | (UiUpdate::Settings(_), UiUpdate::Settings(_))
        | (UiUpdate::AudioStudio(_), UiUpdate::AudioStudio(_))
        | (UiUpdate::Extensions(_), UiUpdate::Extensions(_))
        | (UiUpdate::SmartEditor(_), UiUpdate::SmartEditor(_))
        | (UiUpdate::Stats(_), UiUpdate::Stats(_))
        | (UiUpdate::Dj(_), UiUpdate::Dj(_))
        | (UiUpdate::DjPrompt(_), UiUpdate::DjPrompt(_))
        | (UiUpdate::Appearance(_), UiUpdate::Appearance(_))
        | (UiUpdate::Pinned(_), UiUpdate::Pinned(_)) => true,
        (UiUpdate::RowLiked { video_id: a, .. }, UiUpdate::RowLiked { video_id: b, .. }) => a == b,
        _ => false,
    }
}
impl Mailbox {
    pub fn new() -> (Self, async_channel::Receiver<()>) {
        let (wake, rx) = async_channel::bounded(1);
        (
            Self {
                state: Mutex::default(),
                space: Condvar::new(),
                wake,
            },
            rx,
        )
    }
    fn push(&self, update: Delivery) {
        let bytes = payload_cost(&update).saturating_add(match &update {
            Delivery::Update(u) => match u.as_ref() {
                UiUpdate::SmartEditor(e) if e.assistant.is_some() => {
                    let v = e.assistant.as_ref().expect("assistant view");
                    [
                        &v.prompt,
                        &v.destination,
                        &v.disclosure,
                        &v.message,
                        &v.before,
                        &v.after,
                    ]
                    .iter()
                    .map(|s| s.len())
                    .sum::<usize>()
                    .saturating_mul(128)
                }
                UiUpdate::DjPrompt(v) => [&v.base_url, &v.model, &v.note, &v.summary, &v.text]
                    .iter()
                    .map(|s| s.len())
                    .sum::<usize>()
                    .saturating_mul(128),
                _ => 0,
            },
            _ => 0,
        });
        let mut state = self.state.lock().unwrap();
        if bytes > MAX_BYTES {
            state.failure =
                Some("A model update exceeded the 256 MiB mailbox payload budget.".into());
            state.closed = true;
            self.space.notify_all();
            let _ = self.wake.try_send(());
            tracing::error!(
                bytes,
                "GPUI mailbox oversized update: explicit transport failure"
            );
            return;
        }
        loop {
            if state.closed {
                return;
            }
            let replacing = state
                .pending
                .back()
                .is_some_and(|(old, _)| same_key(old, &update));
            let reclaimed = if replacing {
                state.pending.back().unwrap().1
            } else {
                0
            };
            if (replacing || state.pending.len() < MAX_UPDATES)
                && state.bytes - reclaimed + bytes <= MAX_BYTES
            {
                if replacing {
                    state.pending.pop_back();
                    state.bytes -= reclaimed;
                }
                state.bytes += bytes;
                state.pending.push_back((update, bytes));
                let _ = self.wake.try_send(());
                return;
            }
            state = self.space.wait(state).unwrap();
        }
    }
    /// The forwarder's barrier. Never blocks: it is a few bytes, and the UI drains independently.
    pub fn processed(&self, seq: u64) {
        let mut state = self.state.lock().unwrap();
        if state.closed {
            return;
        }
        state.pending.push_back((Delivery::Processed(seq), 0));
        let _ = self.wake.try_send(());
    }
    pub fn drain(&self) -> VecDeque<Delivery> {
        let mut state = self.state.lock().unwrap();
        state.bytes = 0;
        let pending = std::mem::take(&mut state.pending)
            .into_iter()
            .map(|(u, _)| u)
            .collect();
        self.space.notify_all();
        pending
    }
    pub fn failure(&self) -> Option<String> {
        self.state.lock().unwrap().failure.clone()
    }
    pub fn close(&self) {
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        state.pending.clear();
        state.bytes = 0;
        self.space.notify_all();
        self.wake.close();
    }
}
impl UiSink for Mailbox {
    fn settings_saved(
        &self,
        settings: &ytm_app_runtime::settings::Settings,
        device_index: usize,
        error: Option<std::io::ErrorKind>,
    ) {
        // Copy only General values; credentials never enter this delivery or its Debug budget.
        self.push(Delivery::SettingsSaved(
            settings.normalization,
            device_index,
            settings.shuffle_mode,
            error,
        ));
    }
    fn observes_queue_identity(&self) -> bool {
        true
    }
    fn queue_identity(&self, epoch: u64, generation: u64, entries: Vec<u64>) {
        self.push(Delivery::QueueIdentity(epoch, generation, entries));
    }
    fn like_known(&self, epoch: u64, id: &str, liked: Option<bool>) {
        self.push(Delivery::LikeKnown(epoch, id.into(), liked));
    }
    fn likes_reset(&self, epoch: u64) {
        self.push(Delivery::LikesReset(epoch));
    }
    fn like_pending(&self, epoch: u64, id: &str, pending: bool) {
        self.push(Delivery::LikePending(epoch, id.into(), pending));
    }
    fn mutations_pending(&self, epoch: u64, count: usize) {
        self.push(Delivery::Mutations(epoch, count));
    }
    fn navigation(&self, visit: u64, movement: ytm_app_runtime::vm::ports::Navigation) {
        self.push(Delivery::Navigation(visit, movement));
    }
    fn pagination(&self, generation: u64, loading: bool) {
        self.push(Delivery::Pagination(generation, loading));
    }
    fn send(&self, update: UiUpdate) {
        // Clone normalizes String/Vec capacities; compact the only hash tables in UiUpdate.
        let mut compact = update.clone();
        drop(update);
        match &mut compact {
            UiUpdate::Page(page) => {
                page.liked.shrink_to_fit();
                page.pinned.shrink_to_fit();
            }
            UiUpdate::Append { liked, .. } => liked.shrink_to_fit(),
            _ => {}
        }
        self.push(Delivery::Update(Box::new(compact)));
    }
    fn fences_playback_metadata(&self) -> bool {
        true
    }
    fn playback_ready(&self, epoch: u64) {
        self.push(Delivery::PlaybackReady(epoch));
    }
    fn account_changed(&self, epoch: u64) {
        self.push(Delivery::Account(epoch));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pos(p: f64) -> UiUpdate {
        UiUpdate::Position {
            position: p,
            elapsed: p.to_string(),
        }
    }
    #[test]
    fn adjacent_snapshots_do_not_cross_events() {
        let (sink, _) = Mailbox::new();
        sink.send(pos(1.));
        sink.send(pos(2.));
        sink.send(UiUpdate::Query("barrier".into()));
        sink.send(pos(3.));
        assert_eq!(
            sink.drain(),
            [pos(2.), UiUpdate::Query("barrier".into()), pos(3.)]
                .into_iter()
                .map(|u| Delivery::Update(Box::new(u)))
                .collect::<VecDeque<_>>()
        );
    }
    #[test]
    fn stalled_ui_backpressures_and_delivers_all_events_in_order() {
        let (sink, _) = Mailbox::new();
        let sink = std::sync::Arc::new(sink);
        let producer = sink.clone();
        let worker = std::thread::spawn(move || {
            for i in 0..1000 {
                producer.send(UiUpdate::Query(i.to_string()));
                producer.send(UiUpdate::Now(ytm_app_runtime::vm::player::NowPlayingView {
                    title: i.to_string(),
                    ..Default::default()
                }));
                producer.send(pos(i as f64));
            }
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let state = sink.state.lock().unwrap();
            assert!(state.bytes <= MAX_BYTES);
            if state.pending.len() == MAX_UPDATES {
                assert!(!worker.is_finished());
                break;
            }
            drop(state);
            assert!(
                std::time::Instant::now() < deadline,
                "producer did not fill mailbox"
            );
            std::thread::yield_now();
        }
        let mut seen = Vec::new();
        while seen.len() < 1000 {
            for update in sink.drain() {
                if let Delivery::Update(u) = update
                    && let UiUpdate::Query(q) = *u
                {
                    seen.push(q);
                }
            }
            std::thread::yield_now();
        }
        worker.join().unwrap();
        assert_eq!(seen, (0..1000).map(|i| i.to_string()).collect::<Vec<_>>());
    }
    #[test]
    fn account_barrier_is_lossless_and_hidden_fields_are_charged() {
        let (sink, _) = Mailbox::new();
        sink.send(pos(1.));
        sink.account_changed(4);
        sink.send(pos(2.));
        assert!(matches!(sink.drain()[1], Delivery::Account(4)));
        let huge = ytm_app_runtime::vm::model::dj_prompt_model::View {
            text: "x".repeat(MAX_BYTES / 128),
            ..Default::default()
        };
        sink.send(UiUpdate::DjPrompt(huge));
        assert!(sink.failure().is_some());
    }
    #[test]
    fn spare_capacity_is_not_retained_in_the_mailbox() {
        let (sink, _) = Mailbox::new();
        let mut text = String::with_capacity(4 * 1024 * 1024);
        text.push('x');
        sink.send(UiUpdate::Query(text));
        let Delivery::Update(update) = sink.drain().pop_front().unwrap() else {
            panic!()
        };
        let UiUpdate::Query(text) = *update else {
            panic!()
        };
        assert_eq!(text.capacity(), 1);
    }
    #[test]
    fn overflow_is_explicit_and_close_releases_blocked_producer() {
        let (sink, _) = Mailbox::new();
        sink.send(UiUpdate::Query("x".repeat(MAX_BYTES / 128)));
        assert!(sink.failure().is_some());
        let (sink, _) = Mailbox::new();
        let sink = std::sync::Arc::new(sink);
        for _ in 0..MAX_UPDATES {
            sink.send(UiUpdate::FilterReset);
        }
        let other = sink.clone();
        let worker = std::thread::spawn(move || other.send(UiUpdate::FilterReset));
        sink.close();
        worker.join().unwrap();
        assert!(sink.drain().is_empty());
    }

    #[test]
    fn like_observations_are_ordering_barriers() {
        let (mailbox, _) = Mailbox::new();
        mailbox.send(pos(1.));
        mailbox.like_known(1, "song", Some(true));
        mailbox.send(pos(2.));
        mailbox.likes_reset(1);
        mailbox.like_known(1, "owned", Some(false));
        mailbox.account_changed(2);
        mailbox.likes_reset(2);
        assert_eq!(
            mailbox.drain(),
            VecDeque::from([
                Delivery::Update(Box::new(pos(1.))),
                Delivery::LikeKnown(1, "song".into(), Some(true)),
                Delivery::Update(Box::new(pos(2.))),
                Delivery::LikesReset(1),
                Delivery::LikeKnown(1, "owned".into(), Some(false)),
                Delivery::Account(2),
                Delivery::LikesReset(2),
            ])
        );
    }
}
