use super::*;
use crate::smart_dj::{Request, ResultView};
use std::sync::atomic::{AtomicBool, Ordering};
use ytm_core::dj::{Knobs, Planned, Skipped, UNKNOWN_DURATION_S, estimated_seconds};
type Scope = (Option<u64>, String);
pub const DURATIONS: [usize; 5] = [0, 15, 30, 45, 60];

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub on: bool,
    pub ready: bool,
    pub busy: bool,
    pub error: bool,
    pub needs_index: bool,
    pub play_now: bool,
    pub minutes: usize,
    pub estimate: String,
    pub can_start: bool,
    pub status: String,
    pub note: String,
    pub knobs: Knobs,
    pub sources: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub source: usize,
    pub preview: Vec<Planned>,
    pub locked: Vec<bool>,
    pub revision: u64,
}
#[derive(Default)]
pub(super) struct State {
    pub(super) scope: Option<Scope>,
    pub on: bool,
    minutes: usize,
    finite_queued: bool,
    generation: u64,
    revision: u64,
    rendered: Option<View>,
    pub(super) task: Option<tokio::task::AbortHandle>,
    cancel: Arc<AtomicBool>,
    last: Option<tokio::time::Instant>,
    pub(super) dirty: bool,
    scheduled: bool,
    source: Option<String>,
    pub(super) sources: Vec<(String, String)>,
    pub(super) tags: Vec<(String, String)>,
    seed: u64,
    preview: Vec<Planned>,
    next_request: u64,
    pending: Option<(u64, u64, Scope, bool, bool)>,
    play_now_due: bool,
    // Preview reservations survive refresh/rejection, but end on successful acceptance.
    locked: std::collections::BTreeMap<usize, Planned>,
    locks_moved: bool,
    removed_settings: usize,
    removed_failed: usize,
    excluded: HashSet<String>,
    queue: Option<ytm_player::QueueView>,
    tail: Vec<String>,
    connected: bool,
    pub(super) built: bool,
    error: Option<String>,
    topup_due: bool,
    append_rejections: u8,
    preview_due: bool,
}
pub(super) enum Event {
    Due {
        generation: u64,
        scope: Scope,
    },
    Read {
        generation: u64,
        scope: Scope,
        topup: bool,
        play_now: bool,
        result: Result<ResultView, String>,
    },
}
impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    pub(super) fn dj_leave(&mut self, route: &Route) {
        if *route != Route::SmartDj {
            self.prompt_cancel();
            self.dj_prompt_clear_text();
        }
        if *route != Route::SmartDj && !self.dj.on {
            self.dj_cancel();
            self.dj.preview_due = false;
        }
    }
    pub(super) fn dj_shutdown(&mut self) {
        self.dj.on = false;
        self.dj.play_now_due = false;
        // Closing the app must not turn saved DJ picks into user items like explicit Stop.
        self.dj.connected = false;
        self.dj_cancel();
    }
    fn dj_scope(&self) -> Option<Scope> {
        if self.busy_account || !self.health.signed_in || self.health.session_expired {
            return None;
        }
        let s = self.history.as_ref()?.status().borrow().clone();
        let account = s
            .account
            .filter(|a| ytm_core::history::library::valid_account(a))?;
        s.available.then_some((s.session, account))
    }
    fn dj_cancel(&mut self) {
        self.dj.cancel.store(true, Ordering::Relaxed);
        if let Some(task) = self.dj.task.take() {
            task.abort();
        }
        self.dj.generation = self.dj.generation.wrapping_add(1);
        self.dj.scheduled = false;
        self.dj.pending = None;
        if self.dj.connected {
            self.player.send(Command::SetDj {
                on: self.dj.on,
                generation: self.dj.generation,
            });
        }
    }
    pub(super) fn dj_sync(&mut self) {
        let scope = self.dj_scope();
        if scope == self.dj.scope {
            return;
        }
        self.prompt_cancel();
        self.dj_prompt_clear_text();
        self.dj.on = false;
        self.dj_cancel();
        let source = scope
            .as_ref()
            .and_then(|(_, account)| self.settings.dj_sources.get(account))
            .cloned();
        self.dj = State {
            source,
            scope,
            generation: self.dj.generation,
            revision: self.dj.revision,
            next_request: self.dj.next_request,
            queue: self.dj.queue.take(),
            ..Default::default()
        };
        if self.page.route == Route::SmartDj {
            self.dj.preview_due = true;
            self.dj_drive();
        }
        self.dj_render();
    }
    pub(super) fn open_dj(&mut self, route: &Route) -> bool {
        if *route != Route::SmartDj {
            return false;
        }
        self.seq += 1;
        self.page = PageState::loading(Route::SmartDj);
        self.page.title = "Smart DJ".into();
        self.page.freshness = Freshness::Fresh;
        self.dj_sync();
        self.render_page();
        if self.dj.task.is_none() {
            self.dj.preview_due = true;
        }
        self.dj.error = None;
        self.dj_drive();
        self.dj_render();
        true
    }
    pub(super) fn dj_action(&mut self, action: &str, value: usize, revision: u64) {
        self.dj_sync();
        if self.page.route != Route::SmartDj || revision != self.dj.revision {
            return;
        }
        match action {
            "settings" => {
                self.open(Route::Settings, Open::Push);
                self.ui.send(UiUpdate::RevealHistorySettings);
                return;
            }
            "duration" => {
                if !DURATIONS.contains(&value)
                    || self.dj.minutes == value
                    || self.dj.pending.is_some()
                {
                    return;
                }
                self.dj_cancel();
                self.dj.minutes = value;
                self.dj.play_now_due = false;
                self.dj.preview.clear();
                self.dj.preview_due = true;
                self.dj.topup_due = self.dj.on && value == 0;
            }
            "play-now" => {
                if !self.dj.on
                    || !self.dj.built
                    || self.dj.scope.is_none()
                    || self.dj.task.is_some()
                    || self.dj.pending.is_some()
                    || self.dj_non_dj_upcoming() == 0
                    || (self.dj.minutes != 0 && !self.dj_can_take_over())
                {
                    return;
                }
                self.dj_cancel();
                self.dj.append_rejections = 0;
                if self.dj.minutes == 0 {
                    self.dj.play_now_due = true;
                } else {
                    self.dj_append_preview(true);
                }
            }
            "toggle" => {
                if !self.dj.on && !self.dj_can_launch() {
                    return;
                }
                self.dj.connected = true;
                self.dj.on = !self.dj.on;
                self.dj.play_now_due = false;
                self.dj_cancel();
                self.dj.topup_due = self.dj.on && self.dj.minutes == 0;
                if self.dj.on && self.dj.minutes != 0 {
                    self.dj_append_preview(false);
                } else {
                    self.dj.preview_due = self.dj.preview.is_empty();
                }
            }
            "lock" => {
                if self.dj.task.is_some() || self.dj.pending.is_some() {
                    return;
                }
                if let Some(p) = self.dj.preview.get(value) {
                    if let Some(slot) = self.dj.locked.iter().find_map(|(slot, locked)| {
                        (locked.track.video_id == p.track.video_id).then_some(*slot)
                    }) {
                        self.dj.locked.remove(&slot);
                    } else {
                        self.dj.locked.insert(value, p.clone());
                    }
                }
                // Fence any already-delivered completion before replanning this reservation.
                self.dj_cancel();
                self.dj.preview_due = true;
                if self.dj.locked.is_empty() {
                    self.dj.locks_moved = false;
                }
            }
            "reject" => {
                if let Some(p) = self.dj.preview.get(value) {
                    self.dj.excluded.insert(p.track.video_id.clone());
                    self.dj
                        .locked
                        .retain(|_, locked| locked.track.video_id != p.track.video_id);
                }
                self.dj_cancel();
                self.dj.preview_due = true;
            }
            "accept" => {
                if !self.dj.built
                    || self.dj.scope.is_none()
                    || self.dj.task.is_some()
                    || self.dj.pending.is_some()
                    || (self.dj.minutes != 0
                        && (self.dj.preview.is_empty() || self.dj.error.is_some()))
                {
                    return;
                }
                self.dj.connected = true;
                self.dj_cancel();
                self.dj.play_now_due = false;
                self.dj_append_preview(false);
            }
            "refresh" | "retry" => {
                self.dj_cancel();
                self.dj.seed = self.dj.seed.wrapping_add(1);
                self.dj.preview_due = true;
                self.dj.topup_due = self.dj.on;
            }
            "source" => {
                if value > self.dj.sources.len() + 1 {
                    return;
                }
                self.settings.dj.tag_pool = value == self.dj.sources.len() + 1;
                self.dj.source = value
                    .checked_sub(1)
                    .and_then(|i| self.dj.sources.get(i))
                    .map(|s| s.0.clone());
                if self.settings.dj.tag_pool
                    && self.settings.dj.pool_tags.is_empty()
                    && let Some((key, _)) = self.dj.tags.first()
                {
                    self.settings.dj.pool_tags.push(key.clone());
                }
                self.dj_save_source();
                self.save_settings_now();
                self.dj_cancel();
                self.dj.preview_due = true;
                self.dj.topup_due = self.dj.on;
            }
            "pool-tag" | "prefer-tag" => {
                if self.dj.scope.is_none() || !self.dj.built {
                    return;
                }
                let Some((key, _)) = self.dj.tags.get(value) else {
                    return;
                };
                let selected = if action == "pool-tag" {
                    &mut self.settings.dj.pool_tags
                } else {
                    &mut self.settings.dj.preferred_tags
                };
                if selected.contains(key) {
                    if action == "pool-tag" && selected.len() == 1 {
                        return;
                    }
                    selected.retain(|tag| tag != key);
                } else if selected.len() < 3 {
                    selected.push(key.clone());
                } else {
                    return;
                }
                self.dj_save_source();
                self.save_settings_now();
                self.dj_cancel();
                self.dj.preview_due = true;
                self.dj.topup_due = self.dj.on;
            }
            "discovery" | "spacing" | "skipped" | "liked" | "ramp" => {
                match action {
                    "ramp" => {
                        self.settings.dj.second_half_discovery =
                            value.checked_sub(1).map(|v| v.min(4) as u8)
                    }
                    "discovery" => self.settings.dj.discovery = value.min(4) as u8,
                    "spacing" => self.settings.dj.spacing = [2, 4, 8][value.min(2)],
                    "skipped" => {
                        self.settings.dj.skipped =
                            [Skipped::Include, Skipped::Fewer, Skipped::Exclude][value.min(2)]
                    }
                    _ => self.settings.dj.prefer_liked = value == 1,
                }
                self.dj_save_source();
                self.save_settings_now();
                self.dj_cancel();
                self.dj.preview_due = true;
                self.dj.topup_due = self.dj.on;
            }
            _ => return,
        }
        if self.dj.preview_due {
            self.dj.finite_queued = false;
        }
        self.dj.error = None;
        self.dj_drive();
        self.dj_render();
    }
    fn dj_save_source(&mut self) {
        if let Some((_, account)) = &self.dj.scope {
            if let Some(id) = &self.dj.source {
                self.settings.dj_sources.insert(account.clone(), id.clone());
            } else {
                self.settings.dj_sources.remove(account);
            }
        }
    }
    pub(super) fn dj_apply_prompt(&mut self, knobs: Knobs, source: Option<String>) {
        self.settings.dj = knobs;
        self.dj.source = source;
        self.dj_save_source();
        self.save_settings_now();
        self.dj_cancel();
        self.dj.finite_queued = false;
        self.dj.preview_due = true;
        self.dj.topup_due = self.dj.on;
        self.dj.error = None;
        self.dj_drive();
        self.dj_render();
    }
    fn dj_can_launch(&self) -> bool {
        self.dj.built
            && self.dj.scope.is_some()
            && (self.dj.minutes == 0
                || (self.dj.task.is_none()
                    && self.dj.pending.is_none()
                    && self.dj.error.is_none()
                    && (!self.dj.preview.is_empty() || self.dj_queued_tracks().next().is_some())))
    }
    fn dj_queued_tracks(&self) -> impl Iterator<Item = &ytm_core::models::Track> {
        self.dj
            .queue
            .iter()
            .flat_map(|q| q.items.iter().skip(q.current.unwrap_or(0)))
            .filter(|item| item.dj)
            .map(|item| &item.track)
    }
    fn dj_can_take_over(&self) -> bool {
        self.dj_can_launch()
            && (!self.dj.preview.is_empty()
                || self.dj.queue.as_ref().is_some_and(|q| {
                    q.items
                        .iter()
                        .skip(q.current.map_or(0, |i| i + 1))
                        .any(|item| item.dj)
                }))
    }
    fn dj_append_preview(&mut self, play_now: bool) {
        let tracks = self.dj.preview.iter().map(|p| p.track.clone()).collect();
        self.dj_append(tracks, true, play_now);
        // Keep the visible preview and its locks until a correlated outcome arrives.
        self.dj.preview_due = false;
    }
    fn dj_append(&mut self, tracks: Vec<ytm_core::models::Track>, accepting: bool, play_now: bool) {
        self.dj.next_request = self.dj.next_request.wrapping_add(1);
        let request_id = self.dj.next_request;
        let generation = self.dj.generation;
        self.dj.pending = Some((
            request_id,
            generation,
            self.dj.scope.clone().unwrap(),
            accepting,
            play_now,
        ));
        let (expected, mut current) = self.dj_queue_identity();
        // SetDj(true) starts the first idle queue item before processing this launch.
        if self.dj.on && self.dj.minutes != 0 && current.is_none() && !expected.is_empty() {
            current = Some(0);
        }
        self.player.send(Command::AppendDj {
            request_id,
            play_now,
            expected,
            current,
            tracks,
            generation,
        });
    }
    fn dj_release_queued(&mut self) {
        if let Some(queue) = &self.dj.queue {
            self.dj.locked.retain(|_, p| {
                !queue
                    .items
                    .iter()
                    .any(|i| i.track.video_id == p.track.video_id)
            });
        }
    }
    fn dj_queue_identity(&self) -> (Vec<u64>, Option<usize>) {
        self.dj.queue.as_ref().map_or((vec![], None), |q| {
            (q.items.iter().map(|i| i.entry).collect(), q.current)
        })
    }
    fn dj_low(&self) -> bool {
        self.dj.queue.as_ref().is_none_or(|q| {
            q.items
                .iter()
                .skip(q.current.map_or(0, |c| c + 1))
                .filter(|i| i.dj)
                .count()
                <= 3
        })
    }
    fn dj_non_dj_upcoming(&self) -> usize {
        self.dj.queue.as_ref().map_or(0, |q| {
            q.items
                .iter()
                .skip(q.current.map_or(0, |c| c + 1))
                .filter(|i| !i.dj)
                .count()
        })
    }
    /// Returns whether an append outcome passed the request, generation and scope fences.
    pub(super) fn dj_playback(&mut self, event: &PlaybackEvent) -> bool {
        self.dj_sync();
        match event {
            PlaybackEvent::DjAppended {
                request_id,
                generation,
                accepted,
                queue,
            } => {
                let Some((pending_id, pending_generation, scope, accepting, play_now)) =
                    &self.dj.pending
                else {
                    return false;
                };
                if request_id != pending_id
                    || generation != pending_generation
                    || *generation != self.dj.generation
                    || Some(scope) != self.dj.scope.as_ref()
                {
                    return false;
                }
                if *accepted && *accepting {
                    self.dj.finite_queued = self.dj.minutes != 0;
                    self.dj.locked.clear();
                    self.dj.preview.clear();
                }
                if *accepted && *play_now {
                    self.dj.play_now_due = false;
                    self.toast("Queue replaced");
                }
                self.dj.pending = None;
                if !accepted && self.dj.minutes != 0 {
                    self.toast("The queue changed. Review the timed mix and try again.");
                }
                self.dj.queue = Some(queue.clone());
                self.dj_release_queued();
                self.dj.preview_due = self.page.route == Route::SmartDj;
                self.dj.append_rejections = if *accepted {
                    0
                } else {
                    self.dj.append_rejections.saturating_add(1)
                };
                self.dj.topup_due = self.dj.on && self.dj_low();
            }
            PlaybackEvent::QueueChanged(q) => {
                if self.dj.queue.as_ref() == Some(q) {
                    return false;
                }
                self.dj.append_rejections = 0;
                self.dj.queue = Some(q.clone());
                self.dj_release_queued();
                if self.dj.task.is_some() {
                    self.dj_cancel();
                }
                self.dj.topup_due = self.dj.on && self.dj_low();
                self.dj.preview_due = self.page.route == Route::SmartDj;
            }
            PlaybackEvent::TrackChanged(Some(i)) => {
                self.dj.excluded.insert(i.track.video_id.clone());
                self.dj
                    .locked
                    .retain(|_, p| p.track.video_id != i.track.video_id);
                self.dj
                    .tail
                    .push(ytm_core::dj::artist_key(&i.track).unwrap_or_default());
                if self.dj.tail.len() > 8 {
                    self.dj.tail.remove(0);
                }
                if self.dj.task.is_some() {
                    self.dj_cancel();
                }
                // Re-arm a top-up the cancel above may have aborted (QueueChanged precedes this).
                self.dj.topup_due = self.dj.on && self.dj_low();
                self.dj.preview_due = self.page.route == Route::SmartDj;
            }
            PlaybackEvent::Notice(ytm_player::Notice::Skipped { video_id, .. }) => {
                self.dj.excluded.insert(video_id.clone());
                let before = self.dj.locked.len();
                self.dj.locked.retain(|_, p| p.track.video_id != *video_id);
                self.dj.removed_failed += before - self.dj.locked.len();
                self.dj_cancel();
                self.dj.preview_due = true;
                self.dj.topup_due = self.dj.on;
            }
            _ => return false,
        }
        if self.dj_non_dj_upcoming() == 0 {
            self.dj.play_now_due = false;
        }
        self.dj_drive();
        self.dj_render();
        matches!(event, PlaybackEvent::DjAppended { .. })
    }
    pub(super) fn dj_changed(&mut self) {
        self.prompt_cancel();
        self.dj_sync();
        self.dj.dirty = true;
        self.dj_schedule();
        self.dj_render();
    }
    pub(super) fn dj_history_changed(&mut self) {
        self.dj_cancel();
        if !self.settings.listening_history {
            for p in &mut self.dj.preview {
                p.reason = "From your library".into();
            }
        }
        self.dj.preview_due = self.page.route == Route::SmartDj;
        self.dj.topup_due = self.dj.on;
        self.dj.error = None;
        self.dj_drive();
        self.dj_render();
    }
    fn dj_schedule(&mut self) {
        if !self.dj.dirty
            || self.dj.scheduled
            || self.dj.task.is_some()
            || (!self.dj.on && self.page.route != Route::SmartDj)
        {
            return;
        }
        let Some(scope) = self.dj.scope.clone() else {
            return;
        };
        self.dj.scheduled = true;
        let generation = self.dj.generation;
        let deadline =
            self.dj.last.unwrap_or_else(tokio::time::Instant::now) + Duration::from_secs(10);
        self.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            Internal::Dj(Event::Due { generation, scope })
        });
    }
    fn dj_drive(&mut self) {
        if self.dj.task.is_some() || self.dj.pending.is_some() || self.dj.error.is_some() {
            return;
        }
        let Some(scope) = self.dj.scope.clone() else {
            return;
        };
        if self.dj.minutes != 0 {
            self.dj.topup_due = false;
            self.dj.play_now_due = false;
            if self.dj.finite_queued {
                self.dj.preview_due = false;
            }
        }
        let play_now = self.dj.on
            && self.dj.play_now_due
            && self.dj.append_rejections < 3
            && self.dj_non_dj_upcoming() > 0;
        let topup = !play_now
            && self.dj.on
            && self.dj.topup_due
            && self.dj.append_rejections < 3
            && self.dj_low();
        if !play_now && !topup && !self.dj.preview_due {
            self.dj_schedule();
            return;
        }
        if topup {
            self.dj.topup_due = false;
        } else {
            self.dj.preview_due = false;
        }
        let Some(port) = self.history.clone() else {
            return;
        };
        let mut excluded = self.dj.excluded.clone();
        let mut tail = self.dj.tail.clone();
        if let Some(q) = &self.dj.queue {
            let retained =
                |index: usize, dj: bool| !play_now || q.current.is_some_and(|c| index <= c) || dj;
            excluded.extend(
                q.items
                    .iter()
                    .enumerate()
                    .filter(|(index, item)| retained(*index, item.dj))
                    .map(|(_, item)| item.track.video_id.clone()),
            );
            if q.current.and_then(|c| q.items.get(c)).is_some_and(|i| {
                tail.last() == Some(&ytm_core::dj::artist_key(&i.track).unwrap_or_default())
            }) {
                tail.pop();
            }
            tail.extend(
                q.items
                    .iter()
                    .enumerate()
                    .skip(q.current.unwrap_or(0))
                    .filter(|(index, item)| retained(*index, item.dj))
                    .map(|(_, item)| ytm_core::dj::artist_key(&item.track).unwrap_or_default()),
            );
        }
        if topup {
            excluded.extend(self.dj.locked.values().map(|p| p.track.video_id.clone()));
        }
        let locked = if topup {
            Default::default()
        } else {
            self.dj.locked.clone()
        };
        self.dj.cancel = Arc::new(AtomicBool::new(false));
        let request = Request {
            source: self.dj.source.clone(),
            knobs: self.settings.dj.clone(),
            seed: self.dj.seed,
            tail,
            excluded,
            locked,
            n: if topup { 10 } else { 20 },
            target_s: (self.dj.minutes != 0).then(|| {
                self.dj_queued_tracks()
                    .fold(self.dj.minutes as u32 * 60, |s, track| {
                        s.saturating_sub(estimated_seconds(track.duration_s))
                    })
            }),
            history_enabled: self.settings.listening_history,
            cancel: self.dj.cancel.clone(),
        };
        self.dj.last = Some(tokio::time::Instant::now());
        self.dj.dirty = false;
        let generation = self.dj.generation;
        let tx = self.internal.clone();
        self.dj.task = Some(self.tasks.spawn(async move {
            let cancel = request.cancel.clone();
            let result = match tokio::time::timeout(
                Duration::from_secs(30),
                port.dj_read(scope.0, scope.1.clone(), request),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => {
                    cancel.store(true, Ordering::Relaxed);
                    Err("Smart DJ planning timed out. Retry.".into())
                }
            };
            let _ = tx.send(Internal::Dj(Event::Read {
                generation,
                scope,
                topup,
                play_now,
                result,
            }));
        }));
    }
    pub(super) fn dj_event(&mut self, event: Event) {
        self.dj_sync();
        let (generation, scope) = match &event {
            Event::Due { generation, scope }
            | Event::Read {
                generation, scope, ..
            } => (*generation, scope),
        };
        if generation != self.dj.generation || Some(scope) != self.dj.scope.as_ref() {
            return;
        }
        match event {
            Event::Due { .. } => {
                self.dj.scheduled = false;
                // Consume this watch notification even when planning must wait for a trigger.
                self.dj.dirty = false;
                self.dj.preview_due = self.page.route == Route::SmartDj;
                self.dj.topup_due = self.dj.on;
                self.dj_drive();
            }
            Event::Read {
                topup,
                play_now,
                result,
                ..
            } => {
                self.dj.task = None;
                match result {
                    Ok(r) => {
                        self.dj.built = r.built;
                        self.dj.sources = r.sources;
                        self.dj.tags = r.tags;
                        if self.settings.dj != r.knobs {
                            self.settings.dj = r.knobs;
                            self.save_settings_now();
                        }
                        if !r.built {
                            self.dj.on = false;
                            self.dj.play_now_due = false;
                            self.dj_cancel();
                            self.dj.removed_settings += self.dj.locked.len();
                            self.dj.locked.clear();
                            self.dj.preview.clear();
                            self.dj.preview_due = false;
                        } else if topup || play_now {
                            if play_now || !r.plan.is_empty() {
                                self.dj_append(
                                    r.plan.into_iter().map(|p| p.track).collect(),
                                    play_now,
                                    play_now,
                                );
                                self.dj_render();
                                return;
                            }
                        } else {
                            let old = std::mem::take(&mut self.dj.locked);
                            for (slot, p) in r.plan.iter().enumerate() {
                                if let Some(reserved) = old.iter().find_map(|(reserved, locked)| {
                                    (locked.track.video_id == p.track.video_id).then_some(*reserved)
                                }) {
                                    self.dj.locks_moved |= slot < reserved;
                                    self.dj.locked.insert(slot, p.clone());
                                }
                            }
                            self.dj.removed_settings += old.len() - self.dj.locked.len();
                            self.dj.preview = r.plan;
                        }
                    }
                    Err(e) => {
                        self.dj.error = Some(e);
                    }
                }
                self.dj_drive();
                self.dj_schedule();
            }
        }
        self.dj_render();
    }
    fn dj_render(&mut self) {
        self.prompt_render();
        if self.dj.locked.is_empty() {
            self.dj.locks_moved = false;
        }
        let source = if self.settings.dj.tag_pool {
            self.dj.sources.len() + 1
        } else {
            self.dj
                .source
                .as_ref()
                .and_then(|id| self.dj.sources.iter().position(|s| &s.0 == id))
                .map_or(0, |i| i + 1)
        };
        let mut sources = vec!["Whole library".into()];
        sources.extend(self.dj.sources.iter().map(|s| s.1.clone()));
        sources.push("Playlists tagged …".into());
        let pending_account = self.busy_account
            || self.history.as_ref().is_some_and(|p| {
                p.status()
                    .borrow()
                    .account
                    .as_ref()
                    .is_some_and(|a| a.starts_with("pending:"))
            });
        let needs_index = self.health.signed_in
            && !pending_account
            && (self.dj.scope.is_none()
                || (!self.dj.built && self.dj.task.is_none() && self.dj.error.is_none()));
        let upcoming = self.dj_non_dj_upcoming();
        let status = if !self.health.signed_in {
            "Sign in to use Smart DJ".into()
        } else if self.dj.scope.is_none() {
            if pending_account {
                "Waiting to identify your account…".into()
            } else {
                "Smart DJ needs your library index. Turn on listening history in Settings.".into()
            }
        } else if let Some(e) = &self.dj.error {
            e.clone()
        } else if self.dj.on && upcoming > 0 {
            format!(
                "DJ songs start after {}",
                super::snapshot_model::count(upcoming, "queued song", "queued songs")
            )
        } else if self.dj.task.is_some() {
            "Planning…".into()
        } else if !self.dj.built {
            "Smart DJ needs your library index. Turn on listening history in Settings.".into()
        } else {
            format!(
                "{} · planning from {}",
                if self.dj.on { "On" } else { "Off" },
                sources[source]
            )
        };
        let mut note = if self.settings.listening_history {
            String::new()
        } else {
            "Listening history improves picks. ".into()
        };
        if self.dj.minutes == 0
            && self.dj.built
            && self.dj.task.is_none()
            && self.dj.preview.len() < 20
        {
            let n = self.dj.preview.len();
            let prefix = if self.dj.locks_moved {
                "Some locked songs moved up — only"
            } else {
                "Only"
            };
            note.push_str(&format!(
                "{prefix} {n} {} these settings. ",
                if n == 1 { "song fits" } else { "songs fit" }
            ));
        }
        for (count, singular, plural) in [
            (
                self.dj.removed_settings,
                "it no longer fits these settings",
                "they no longer fit these settings",
            ),
            (
                self.dj.removed_failed,
                "it couldn't be played",
                "they couldn't be played",
            ),
        ] {
            if count == 1 {
                note.push_str(&format!("A locked song was removed: {singular}. "));
            } else if count > 1 {
                note.push_str(&format!("{count} locked songs were removed: {plural}. "));
            }
        }
        note.push_str("Shuffle keeps your songs ahead of DJ picks. Stopping keeps queued songs.");
        let estimate = if self.dj.minutes == 0
            || !self.dj.built
            || self.dj.task.is_some()
            || self.dj.error.is_some()
        {
            String::new()
        } else {
            let queued = self.dj_queued_tracks().count();
            let mut unknown = 0;
            let total: u64 = self
                .dj_queued_tracks()
                .chain(self.dj.preview.iter().map(|p| &p.track))
                .map(|track| {
                    if track.duration_s.unwrap_or_default() == 0 {
                        unknown += 1;
                    }
                    u64::from(estimated_seconds(track.duration_s))
                })
                .sum();
            let mut text = format!(
                "Estimated {} min {} sec · {} min target · {queued} already in the DJ queue. Whole songs only. No automatic refills.",
                total / 60,
                total % 60,
                self.dj.minutes
            );
            if unknown > 0 {
                text.push_str(&format!(
                    " Using {} min per song with unknown length ({unknown}).",
                    UNKNOWN_DURATION_S / 60
                ));
            }
            if self.dj.finite_queued {
                text.push_str(" Refresh to plan more.");
            } else if self.dj.locks_moved {
                text.push_str(" Some locked songs moved up.");
            }
            text
        };
        let mut view = View {
            on: self.dj.on,
            ready: self.dj.built && self.dj.scope.is_some(),
            busy: self.dj.task.is_some() || self.dj.pending.is_some(),
            error: self.dj.error.is_some(),
            needs_index,
            play_now: self.dj.on
                && upcoming > 0
                && (self.dj.minutes == 0 || self.dj_can_take_over()),
            minutes: self.dj.minutes,
            estimate,
            can_start: self.dj_can_launch(),
            status,
            note,
            knobs: self.settings.dj.clone(),
            sources,
            tags: self.dj.tags.clone(),
            source,
            locked: self
                .dj
                .preview
                .iter()
                .map(|p| {
                    self.dj
                        .locked
                        .values()
                        .any(|locked| locked.track.video_id == p.track.video_id)
                })
                .collect(),
            preview: self.dj.preview.clone(),
            revision: self.dj.revision,
        };
        if self.dj.rendered.as_ref() == Some(&view) {
            return;
        }
        self.dj.revision = self.dj.revision.wrapping_add(1);
        view.revision = self.dj.revision;
        self.dj.rendered = Some(view.clone());
        self.ui.send(UiUpdate::Dj(view));
    }
}
