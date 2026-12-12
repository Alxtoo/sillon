use super::*;
use crate::components::{accessible_click, live::live};

mod lrc;
#[cfg(test)]
mod tests;

struct Lyrics {
    epoch: u64,
    entry: Option<u64>,
    track: String,
    lines: Vec<lrc::Line>,
    error: Option<&'static str>,
    loading: bool,
}

impl Lyrics {
    fn current(&self, view: &View) -> bool {
        view.failed.is_none()
            && !view.account_blocked
            && self.epoch == view.account_epoch
            && self.entry == view.now.entry
            && view.now.has_track
            && !self.track.is_empty()
            && self.track == view.now.video_id
    }

    fn choose(state: WeakEntity<Self>, view: &View, cx: &mut Context<View>) {
        let Some(session) = state.upgrade() else {
            return;
        };
        if !view.now_open || !session.read(cx).current(view) || session.read(cx).loading {
            return;
        }
        session.update(cx, |s, cx| {
            s.loading = true;
            cx.notify();
        });
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Load .lrc".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = match picker.await {
                Ok(Ok(None)) => None,
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let valid = view.update(cx, |view, cx| {
                        state.upgrade().is_some_and(|s| s.read(cx).current(view))
                    });
                    if !matches!(valid, Ok(true)) {
                        return;
                    }
                    Some(
                        cx.background_spawn(async move { lrc::load(&paths[0]) })
                            .await,
                    )
                }
                _ => Some(Err("Could not open the file picker. Try again.")),
            };
            let _ = view.update(cx, |view, cx| {
                let _ = state.update(cx, |s, cx| {
                    if !s.current(view) {
                        return;
                    }
                    s.loading = false;
                    match result {
                        Some(Ok(lines)) => {
                            s.lines = lines;
                            s.error = None;
                        }
                        Some(Err(message)) => s.error = Some(message),
                        None => {}
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn can_seek(view: &View, seconds: f64) -> bool {
        view.now.entry.is_some()
            && !view.now.loading
            && view.now.duration.is_finite()
            && seconds < view.now.duration
    }

    fn panel(
        &self,
        view: &View,
        state: WeakEntity<Self>,
        cx: &Context<View>,
    ) -> Option<AnyElement> {
        if self.lines.is_empty() && self.error.is_none() {
            return None;
        }
        let t = &view.tokens;
        let mut panel = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(t.radius[1]))
            .bg(t.surface)
            .p_2();
        if let Some(message) = self.error {
            panel = panel.child(live(
                div()
                    .id("lyrics-error")
                    .test_support()
                    .role(Role::Alert)
                    .aria_label(message)
                    .child(message.test_text(message)),
                true,
            ));
        }
        let next = self
            .lines
            .partition_point(|line| line.seconds <= view.now.position);
        for (id, name, index) in [
            ("lyrics-prev", "Previous", next.checked_sub(2)),
            ("lyrics-current", "Current", next.checked_sub(1)),
            ("lyrics-next", "Next", Some(next)),
        ] {
            let Some(index) = index else { continue };
            let Some(line) = self.lines.get(index) else {
                continue;
            };
            let current = id == "lyrics-current";
            let text = if line.text.is_empty() {
                "♪"
            } else {
                &line.text
            };
            let seconds = line.seconds;
            let ms = (seconds * 1000.).round() as u64;
            let mut time = format!("{}:{:02}", ms / 60_000, ms / 1000 % 60);
            if !ms.is_multiple_of(1000) {
                time.push_str(format!(".{:03}", ms % 1000).trim_end_matches('0'));
            }
            let enabled = Self::can_seek(view, seconds);
            let action = if enabled { "Seek to " } else { "" };
            let words = if line.text.is_empty() {
                "Instrumental"
            } else {
                text
            };
            let label = format!("{name} lyric. {action}{time}. {words}");
            let weak_view = cx.weak_entity();
            let state = state.clone();
            let seek = move |_: &mut Window, cx: &mut App| {
                let _ = weak_view.update(cx, |view, cx| {
                    if let Some(session) = state.upgrade() {
                        let s = session.read(cx);
                        if view.now_open
                            && s.current(view)
                            && let Some(entry) = s.entry
                            && Self::can_seek(view, seconds)
                            && s.lines
                                .get(index)
                                .is_some_and(|line| line.seconds == seconds)
                        {
                            view.send(
                                UiCommand::SeekEntry {
                                    epoch: s.epoch,
                                    entry,
                                    seconds,
                                },
                                cx,
                            );
                        }
                    }
                });
            };
            let invoke = seek.clone();
            let hover = t.hover;
            let focus = t.focus;
            let button = gpui_kit::base::Button::new(id)
                .accessibility_label(label)
                .disabled(!enabled)
                .w_full()
                .min_w_0()
                .min_h(px(38.))
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .gap_3()
                .rounded(px(t.radius[0]))
                .border_1()
                .border_color(transparent_black())
                .text_color(if current { t.text } else { t.secondary })
                .when(current, |b| {
                    b.bg(t.selected).font_weight(FontWeight::SEMIBOLD)
                })
                .when(enabled, |b| b.cursor_pointer().hover(move |d| d.bg(hover)))
                .focus_visible(move |d| d.border_color(focus))
                .child(div().text_size(px(t.caption)).flex_shrink_0().child(time))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .line_height(relative(1.3))
                        .text_size(px(if current { t.section } else { t.body }))
                        .child(text.to_owned().test_text(text.to_owned())),
                )
                .on_click(move |_, w, cx| seek(w, cx));
            panel = panel.child(accessible_click(button, invoke));
        }
        Some(panel.into_any_element())
    }
}

impl View {
    // Both render paths visit the same key. Changing tracks drops it, including any pending picker.
    fn lyrics_session(&self, w: &mut Window, cx: &mut Context<Self>) -> Entity<Lyrics> {
        let key = format!(
            "lyrics:{}:{:?}:{}",
            self.account_epoch, self.now.entry, self.now.video_id
        );
        w.use_keyed_state(key, cx, |_, _| Lyrics {
            epoch: self.account_epoch,
            entry: self.now.entry,
            track: self.now.video_id.clone(),
            lines: Vec::new(),
            error: None,
            loading: false,
        })
    }

    pub(in crate::view) fn retain_lyrics(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.now.has_track && !self.account_blocked && self.failed.is_none() {
            self.lyrics_session(w, cx);
        }
    }

    pub(super) fn render_lyrics(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Option<AnyElement>) {
        let session = self.lyrics_session(w, cx);
        let lyrics = session.read(cx);
        let valid = lyrics.current(self);
        let state = session.downgrade();
        let load = Button::element(
            "lyrics-load",
            if lyrics.loading {
                "Loading lyrics…"
            } else {
                "Load lyrics (.lrc)"
            },
        )
        .disabled(!valid || lyrics.loading)
        .on_click(cx.listener(move |view, _, _, cx| Lyrics::choose(state.clone(), view, cx)));
        let mut controls = div().flex().gap_2().child(load);
        if !valid {
            return (controls, None);
        }
        let state = session.downgrade();
        let panel = lyrics.panel(self, state.clone(), cx);
        if panel.is_some() {
            controls = controls.child(
                Button::element("lyrics-clear", "Clear lyrics")
                    .disabled(lyrics.loading)
                    .on_click(cx.listener(move |view, _, w, cx| {
                        let _ = state.update(cx, |s, cx| {
                            if view.now_open && s.current(view) && !s.loading {
                                s.lines.clear();
                                s.error = None;
                                view.now_focus.focus(w, cx);
                                cx.notify();
                            }
                        });
                    })),
            );
        }
        (controls, panel)
    }
}
