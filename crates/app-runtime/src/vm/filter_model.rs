//! Filter orchestration shares PageState's cursor protocol and the model's epoch/visit fences.
use super::*;
use crate::vm::filter::{self, MAX_PAGES, MAX_ROWS};

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    pub(super) fn reset_filter(&mut self) {
        if self.filter.task.is_some() {
            // Keep the existing return-to-page reload contract when navigation aborts paging.
            self.page.reload_on_return = true;
        }
        self.cancel_filter_load();
        if let Some(task) = self.filter.debounce.take() {
            task.abort();
        }
        let ticket = self.filter.ticket;
        let edit = self.filter.edit + 1;
        self.filter = filter::State {
            ticket,
            edit,
            pages: 1,
            ..Default::default()
        };
        self.ui.send(UiUpdate::FilterReset);
    }

    pub(super) fn finish_more(&mut self) {
        if let Some((_, generation)) = self.more_progress.take() {
            self.ui.pagination(generation, false);
        }
    }

    pub(super) fn cancel_filter_load(&mut self) {
        self.finish_more();
        if self.filter.task.is_some() {
            // Aborted requests may retry the same cursor; failures require explicit Retry.
            self.page.requested = None;
        }
        self.filter.cancel();
    }

    pub(super) fn filter_edited(&mut self, text: &str) {
        if filter::label(&self.page.route).is_empty() {
            return;
        }
        let text = filter::normalize(text);
        if self.filter.text == text {
            return;
        }
        self.filter.text = text;
        self.filter.edit += 1;
        if let Some(task) = self.filter.debounce.take() {
            task.abort();
        }
        if !self.filter.active() {
            self.cancel_filter_load();
            self.filter.query.clear();
            self.filter.matcher = filter::Matcher::default();
            // An explicit filter change shows another list: a new visit.
            self.new_visit();
            self.render_page();
            return;
        }
        let (epoch, edit) = (self.epoch, self.filter.edit);
        let tx = self.internal.clone();
        self.filter.debounce = Some(self.tasks.spawn(async move {
            tokio::time::sleep(search::DEBOUNCE).await;
            let _ = tx.send(Internal::FilterDue { epoch, edit });
        }));
    }

    pub(super) fn filter_due(&mut self, edit: u64) {
        if edit != self.filter.edit || !self.filter.active() {
            return;
        }
        self.filter.debounce = None;
        self.filter.query.clone_from(&self.filter.text);
        self.filter.matcher = filter::Matcher::new(&self.filter.query);
        self.new_visit();
        self.render_page();
    }

    pub(super) fn filter_retry(&mut self) {
        if !(self.filter.active()
            || self.organisation_auto_load()
            || self.page.route == Route::Library(LibraryTab::Playlists))
            || !self.filter.failed
            || self.busy_account
        {
            return;
        }
        self.filter.failed = false;
        self.page.requested = None;
        if !matches!(self.page.freshness, Freshness::Fresh) {
            self.load(self.page.route.clone());
            return;
        }
        self.render_page();
        // Plain Library paging has no automatic pump; Retry still owns one request.
        self.near_end();
    }

    pub(super) fn filter_pump(&mut self) {
        if !(self.filter.active() && !self.filter.query.is_empty() || self.organisation_auto_load())
            || self.filter.task.is_some()
            || self.filter.failed
            || self.filter.capped
            || self.busy_account
            || !matches!(self.page.freshness, Freshness::Fresh)
        {
            return;
        }
        if self.page.cursor.is_none() {
            return;
        }
        if self.page.incomplete || self.filter.pages >= MAX_PAGES || self.filter_count() >= MAX_ROWS
        {
            self.filter.capped = true;
            return;
        }
        let Some(cursor) = self.page.begin_more() else {
            return;
        };
        self.start_more(cursor);
    }

    // Scroll requests share ownership and tickets so filtering can adopt them safely.
    pub(super) fn start_more(&mut self, cursor: String) {
        // Progress is observational only: task, ticket and result acceptance stay as in the
        // base runtime, so a queued same-epoch completion is still accepted (P114A-R3-001).
        self.finish_more();
        self.more_serial += 1;
        let progress = self.more_serial;
        self.more_progress = Some((progress, self.generation));
        self.ui.pagination(self.generation, true);
        let (browse, tx) = (self.browse.clone(), self.internal.clone());
        let (epoch, seq, ticket) = (self.epoch, self.seq, self.filter.ticket);
        self.filter.task = Some(self.tasks.spawn(async move {
            let result = browse.more_page(&cursor).await;
            let _ = tx.send(Internal::More {
                epoch,
                seq,
                ticket,
                progress,
                cursor,
                result,
            });
        }));
    }

    pub(super) fn filter_more(&mut self, cursor: String, result: Result<MorePage, BrowseError>) {
        let playlists = self.page.route == Route::Library(LibraryTab::Playlists);
        match result {
            Ok(mut more) => {
                // A trimmed response stays explicitly partial even after the filter is cleared.
                let mut remaining = MAX_ROWS.saturating_sub(self.filter_count());
                let take = more.entries.len().min(remaining);
                let mut truncated = take < more.entries.len();
                more.entries.truncate(take);
                remaining -= take;
                more.items.retain(|item| {
                    if playlists
                        || matches!(
                            item,
                            ytm_core::browse::Item::Song(_) | ytm_core::browse::Item::Video(_)
                        )
                    {
                        if remaining == 0 {
                            truncated = true;
                            return false;
                        }
                        remaining -= 1;
                    }
                    true
                });
                for shelf in &mut more.shelves {
                    shelf.items.retain(|item| {
                        if playlists
                            || matches!(
                                item,
                                ytm_core::browse::Item::Song(_) | ytm_core::browse::Item::Video(_)
                            )
                        {
                            if remaining == 0 {
                                truncated = true;
                                return false;
                            }
                            remaining -= 1;
                        }
                        true
                    });
                }
                if self.page.end_more(&cursor, Some(&more)).is_some() {
                    self.filter.pages += 1;
                    self.page.incomplete |= truncated;
                    self.filter.capped |= self.page.incomplete;
                    if matches!(&self.page.route, Route::Library(LibraryTab::Liked))
                        || self.page.playlist_id.as_deref() == Some("LM")
                    {
                        self.learn_passive(more.entries.iter().map(|e| e.track.video_id.as_str()));
                    }
                    if self.filter.capped {
                        self.page.reload_on_return = true;
                    }
                }
            }
            Err(_) => {
                self.page.end_more(&cursor, None);
                self.filter.failed = true;
            }
        }
        // More matches (or a failure) within the same visit.
        self.render_page_update(playlists);
    }

    fn filter_count(&self) -> usize {
        if self.page.route == Route::Library(LibraryTab::Playlists) {
            self.page
                .sections
                .iter()
                .map(|s| match s {
                    Section::Cards(rows) | Section::Rows { rows, .. } => rows.len(),
                    _ => 0,
                })
                .sum()
        } else {
            filter::count(&self.page.sections)
        }
    }

    pub(super) fn filter_view(&self, rows: &[FlatRow]) -> filter::View {
        if let Some(view) = self.organisation_filter_view(rows) {
            return view;
        }
        let total = filter::count(&self.page.sections);
        let matched = rows
            .iter()
            .filter(|r| matches!(r, FlatRow::Row { row, .. } if row.track.is_some()))
            .count();
        let partial = self.page.incomplete
            || self.filter.capped
            || self.filter.failed
            || matches!(
                self.page.freshness,
                Freshness::Offline { .. }
                    | Freshness::Failed(_)
                    | Freshness::Cached {
                        refreshing: false,
                        ..
                    }
            );
        let total = filter::format_count(total);
        let status = if !self.filter.active() && !self.page.incomplete {
            String::new()
        } else if partial {
            format!("Showing matches from the first {total} songs. The rest couldn't be loaded.")
        } else if self.page.cursor.is_some()
            || !matches!(self.page.freshness, Freshness::Fresh)
            || self.filter.query != self.filter.text
        {
            format!("Searching… {total} songs loaded so far")
        } else if matched == 0 {
            format!("No songs match \"{}\"", self.filter.query)
        } else {
            format!("{} of {total} songs", filter::format_count(matched))
        };
        filter::View {
            visit: self.seq,
            label: filter::label(&self.page.route),
            status,
            retry: self.filter.active() && self.filter.failed && !self.filter.capped,
            first_row: rows
                .iter()
                .position(|r| matches!(r, FlatRow::Row { row, .. } if row.track.is_some())),
        }
    }
}
