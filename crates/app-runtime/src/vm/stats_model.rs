use super::*;
use ytm_core::history::stats::Stats;
type Scope = (Option<u64>, String);
pub(super) struct State {
    scope: Option<Scope>,
    token: u64,
    task: Option<tokio::task::AbortHandle>,
    result: Option<Stats>,
    period: usize,
    last: Option<tokio::time::Instant>,
    due: bool,
    exporting: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            scope: None,
            token: 0,
            task: None,
            result: None,
            period: 1,
            last: None,
            due: false,
            exporting: false,
        }
    }
}
pub(super) enum Event {
    Due {
        token: u64,
        scope: Scope,
    },
    Read {
        token: u64,
        scope: Scope,
        result: Result<Box<Stats>, String>,
    },
    Export {
        epoch: u64,
        scope: Scope,
        result: Result<String, String>,
    },
}
impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    fn stats_scope(&self) -> Option<Scope> {
        if self.busy_account || !self.health.signed_in {
            return None;
        }
        let s = self.history.as_ref()?.status().borrow().clone();
        let a = s
            .account
            .filter(|a| ytm_core::history::library::valid_account(a))?;
        s.available.then_some((s.session, a))
    }
    pub(super) fn stats_active(&self) -> bool {
        self.stats.scope.is_some() && self.stats.scope == self.stats_scope()
    }
    pub(super) fn stats_invalidate(&mut self) {
        self.stats.token = self.stats.token.wrapping_add(1);
        self.stats.due = false;
        if let Some(task) = self.stats.task.take() {
            task.abort();
        }
    }
    pub(super) fn open_stats(&mut self, route: &Route) -> bool {
        if *route != Route::Stats {
            return false;
        }
        self.stats_invalidate();
        self.seq += 1;
        if self.stats.scope != self.stats_scope() {
            self.stats.exporting = false;
        }
        self.stats.scope = self.stats_scope();
        self.stats.result = None;
        self.page = PageState::loading(Route::Stats);
        self.page.title = "Stats".into();
        self.page.sections = vec![Section::Stats];
        if self.stats.scope.is_none() {
            self.page.freshness = Freshness::Fresh;
            let text = if !self.health.signed_in {
                "Sign in to see your stats"
            } else if self.history.as_ref().is_some_and(|p| {
                p.status()
                    .borrow()
                    .account
                    .as_ref()
                    .is_some_and(|a| a.starts_with("pending:"))
            }) {
                "Waiting to identify your account…"
            } else {
                "Listening stats are unavailable for this run"
            };
            self.page.sections.push(Section::Status(text.into()));
        }
        self.stats_render();
        if self.stats.scope.is_some() {
            self.stats_read();
        }
        true
    }
    fn stats_read(&mut self) {
        let Some(scope) = self.stats_scope() else {
            return;
        };
        let Some(port) = self.history.clone() else {
            return;
        };
        self.stats_invalidate();
        let token = self.stats.token;
        let tx = self.internal.clone();
        self.stats.last = Some(tokio::time::Instant::now());
        self.stats.task = Some(self.tasks.spawn(async move {
            let result = port
                .stats_read(scope.0, scope.1.clone())
                .await
                .map(Box::new);
            let _ = tx.send(Internal::Stats(Event::Read {
                token,
                scope,
                result,
            }));
        }));
    }
    pub(super) fn stats_changed(&mut self) {
        if self.page.route != Route::Stats {
            return;
        }
        if self.stats.scope != self.stats_scope() || self.stats_scope().is_none() {
            self.open_stats(&Route::Stats);
            return;
        }
        if self.stats.due || self.stats.scope.is_none() {
            return;
        }
        self.stats.due = true;
        let token = self.stats.token;
        let scope = self.stats.scope.clone().unwrap();
        let deadline =
            self.stats.last.unwrap_or_else(tokio::time::Instant::now) + Duration::from_secs(10);
        self.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            Internal::Stats(Event::Due { token, scope })
        });
    }
    pub(super) fn stats_event(&mut self, event: Event) {
        match event {
            Event::Due { token, scope }
                if token == self.stats.token
                    && Some(&scope) == self.stats_scope().as_ref()
                    && self.page.route == Route::Stats =>
            {
                self.stats_read();
            }
            Event::Read {
                token,
                scope,
                result,
            } if token == self.stats.token
                && Some(&scope) == self.stats_scope().as_ref()
                && self.page.route == Route::Stats =>
            {
                self.stats.task = None;
                match result {
                    Ok(s) => {
                        self.stats.result = Some(*s);
                        self.page.freshness = Freshness::Fresh;
                    }
                    Err(e) => {
                        self.stats.result = None;
                        self.page.sections = vec![Section::Stats];
                        self.page.freshness = Freshness::Failed(e);
                    }
                }
                self.stats_render();
            }
            Event::Export {
                epoch,
                scope,
                result,
            } if epoch == self.epoch && Some(&scope) == self.stats_scope().as_ref() => {
                self.stats.exporting = false;
                self.toast(result.unwrap_or_else(|e| e));
                if self.page.route == Route::Stats {
                    self.stats_render();
                }
            }
            _ => {}
        }
    }
    pub(super) fn stats_period(&mut self, period: usize) {
        if self.page.route == Route::Stats && period < 6 && self.stats.scope == self.stats_scope() {
            // Another period is an explicit filter change: a new visit. Choosing the shown one
            // again changes nothing.
            if period != self.stats.period {
                self.new_visit();
            }
            self.stats.period = period;
            self.stats_render();
        }
    }
    pub(super) fn stats_export(&mut self) {
        if self.stats.exporting {
            return;
        }
        let Some(scope) = self.stats_scope() else {
            self.toast("Listening stats export is unavailable until your account is identified.");
            return;
        };
        let Some(port) = self.history.clone() else {
            return;
        };
        self.stats.exporting = true;
        let epoch = self.epoch;
        // Export has its own task: it must never abort or invalidate a dirty read.
        self.spawn(async move {
            let result = port.stats_export(scope.0, scope.1.clone()).await;
            Internal::Stats(Event::Export {
                epoch,
                scope,
                result,
            })
        });
        if self.page.route == Route::Stats {
            self.stats_render();
        }
    }
    fn stats_render(&mut self) {
        use crate::vm::stats_view::{View, quantity, time};
        let can_export = self.stats_active() && !self.stats.exporting;
        let mut view = if let Some(s) = &self.stats.result {
            let p = s.period(self.stats.period);
            self.page.sections = vec![Section::Stats];
            if s.recording_since.is_some() {
                self.page.sections.push(Section::Title {
                    text: "Top songs".into(),
                    more: None,
                });
                self.page.sections.push(Section::Rows {
                    rows: p
                        .tracks
                        .iter()
                        .map(|t| {
                            let mut r = Row::from_track(&t.track);
                            r.subtitle = format!(
                                "{} · {}",
                                t.track.artist_line(),
                                quantity(t.count.plays, "play", "plays")
                            );
                            r
                        })
                        .collect(),
                    list: true,
                });
                self.page.sections.push(Section::Title {
                    text: "Top artists".into(),
                    more: None,
                });
                for a in &p.artists {
                    let subtitle = format!(
                        "{} · {}",
                        quantity(a.count.plays, "play", "plays"),
                        time(a.count.seconds)
                    );
                    if let Some(id) = a.id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
                        self.page.sections.push(Section::Rows {
                            rows: vec![Row {
                                kind: crate::vm::rows::RowKind::Artist,
                                id: id.to_owned(),
                                title: a.name.clone(),
                                subtitle,
                                duration: String::new(),
                                thumbnail: None,
                                track: None,
                                set_video_id: None,
                                album_id: None,
                                artist_id: Some(id.to_owned()),
                            }],
                            list: false,
                        });
                    } else {
                        self.page
                            .sections
                            .push(Section::Status(format!("{} · {subtitle}", a.name)));
                    }
                }
            }
            View::from_stats(s, self.stats.period, can_export)
        } else {
            View {
                period: self.stats.period,
                can_export,
                error: matches!(self.page.freshness, Freshness::Failed(_)),
                ..Default::default()
            }
        };
        if !self.settings.listening_history {
            view.notes
                .push("Listening history is off — new plays aren't being recorded".into());
        }
        self.ui.send(UiUpdate::Stats(view));
        self.render_page();
    }
}
