use super::top_bar::TITLE_BAR;
use super::*;
use gpui_kit::component::{Icon, Sizable, button::Button as KitButton};
use ytm_player::{ShuffleMode, SleepTimer};

pub(super) const WIDTH: f32 = 320.;
/// Square cover (owner override of the earlier round 280 px cover).
pub(super) const COVER: f32 = 224.;

/// Below the desktop minimum (e.g. high DPI), the Now playing button opens the full player.
pub(super) fn column_width(w: &Window) -> f32 {
    if w.viewport_size().width < px(800.) {
        0.
    } else {
        WIDTH
    }
}

/// Main-area padding `(left, right, top)`: mockup `24px 72px 0 40px`, tighter when narrow.
pub(super) fn page_inset(w: &Window) -> (f32, f32, f32) {
    if f32::from(w.viewport_size().width) - column_width(w) >= 1000. {
        (40., 72., 24.)
    } else {
        (24., 24., 16.)
    }
}

impl View {
    pub(super) fn repeat_label(&self) -> &'static str {
        match self.now.repeat {
            ytm_player::Repeat::Off => "Repeat off",
            ytm_player::Repeat::One => "Repeat one",
            ytm_player::Repeat::All => "Repeat all",
        }
    }

    pub(super) fn shuffle_label(&self) -> &'static str {
        if self.now.shuffle {
            "Shuffle on"
        } else {
            "Shuffle off"
        }
    }

    pub(super) fn now_playing_column(
        &self,
        failed: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if column_width(w) == 0. {
            return Button::element("expand", "Now playing")
                .accessibility_label("Open Now Playing")
                .track_focus(&self.expand_focus)
                .h(px(40.))
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(|s, _, w, cx| s.open_now(w, cx)))
                .into_any_element();
        }
        let t = &self.tokens;
        let image = |url: Option<&str>, size| {
            url.and_then(|url| {
                self.artwork
                    .image(url, crate::artwork::pixels(size, w.scale_factor()))
            })
        };
        let cover = (f32::from(w.viewport_size().height) - TITLE_BAR - 440.).clamp(120., COVER);
        let title = if self.now.has_track {
            self.now.title.as_str()
        } else {
            "Nothing playing"
        };
        let credit = [&*self.now.subtitle, &*self.now.album]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let next = self.queue.first();
        let next_title = next.map_or("Queue is empty".to_owned(), |row| {
            if row.subtitle.is_empty() {
                row.title.clone()
            } else {
                format!("{} · {}", row.title, row.subtitle)
            }
        });
        let preset = self
            .studio
            .as_ref()
            .map(|s| s.settings.selected_preset.as_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| "EQ".to_owned(), |name| format!("EQ · {name}"));
        let source = self.now.source;
        let focus = t.focus;
        let hover = t.hover;
        let (like_known, like_pending) = self.current_like();
        let liked = like_known == Some(true);
        div()
            .id("now-playing-column")
            .test_support()
            .role(Role::Group)
            .aria_label("Now playing")
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .px(px(24.))
            .pt(px(18.))
            .pb(px(20.))
            .gap(px(12.))
            .bg(t.surface)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(28.))
                    .gap_2()
                    .flex_shrink_0()
                    .text_size(px(t.caption))
                    .text_color(t.secondary)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .gap_1()
                            .when(!source.is_empty(), |d| {
                                d.child("Playing from")
                                    .child(div().truncate().text_color(t.text).child(source))
                            })
                            .when(source.is_empty(), |d| d.child("Now playing")),
                    )
                    .child(
                        Button::element("player-eq", preset.clone())
                            .accessibility_label(format!("Open Audio Studio, {preset}"))
                            .h(px(28.))
                            .max_w(px(150.))
                            .px(px(12.))
                            .text_size(px(t.caption))
                            .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.send(UiCommand::NavKey("audio-studio".into()), cx)
                            })),
                    ),
            )
            .child(
                gpui_kit::base::Button::new("expand")
                    .track_focus(&self.expand_focus)
                    .accessibility_label("Open Now Playing")
                    .disabled(failed)
                    .size(px(cover))
                    .flex_shrink_0()
                    .self_center()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgba(0xffffff1a))
                    .bg(t.elevated)
                    .focus_visible(move |s| s.border_color(focus))
                    .child(crate::components::artwork_rounded(
                        image(self.now.thumbnail.as_deref(), COVER),
                        cover - 2.,
                        t,
                        11.,
                    ))
                    .on_click(cx.listener(|s, _, w, cx| s.open_now(w, cx))),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font_family("Segoe UI Variable Display")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.body * 18. / 14.))
                                    .child(title.to_owned()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(t.label))
                                    .text_color(t.secondary)
                                    .child(credit),
                            ),
                    )
                    .child(
                        crate::components::LikeButton::element(
                            "like",
                            like_known,
                            like_pending,
                            if self.now.has_track {
                                self.current_like_label()
                            } else {
                                "Like — no track playing"
                            },
                            t,
                        )
                        .size(px(36.))
                        .rounded_full()
                        // Liked: soft accent fill; not liked: neutral soft fill (Components artboard).
                        .bg(if liked {
                            t.accent.opacity(0.16)
                        } else {
                            crate::theme::SOFT.opacity(0.85)
                        })
                        .disabled(!self.now.has_track)
                        .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                        .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::LikeCurrent, cx))),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .flex_shrink_0()
                    .text_size(px(t.caption))
                    .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.now.elapsed.clone()),
                    )
                    .child(div().flex_1().min_w_0().child(self.seek.clone()))
                    .child(div().text_color(t.secondary).child(self.now.total.clone())),
            )
            .child(self.column_transport(failed, cx))
            .child(self.column_volume(failed, cx))
            .child(self.playback_options(failed, cx))
            .child(div().flex_1())
            .child(
                gpui_kit::base::Button::new("queue")
                    .accessibility_label(format!("Up next, {next_title}. Toggle queue"))
                    .when(!failed && next.is_some(), |b| {
                        b.aria_description(self.queue_summary.clone())
                    })
                    .selected(self.queue_open)
                    .disabled(failed)
                    .when(failed, |b| b.aria_description(DISABLED_REASON))
                    .w_full()
                    .h(px(52.))
                    .flex_shrink_0()
                    .rounded(px(14.))
                    .pl(px(8.))
                    .pr(px(16.))
                    .gap_3()
                    .border_2()
                    .border_color(if self.queue_open {
                        t.accent
                    } else {
                        transparent_black()
                    })
                    .bg(t.elevated)
                    .hover(move |d| d.bg(hover))
                    .focus_visible(move |d| d.border_color(focus))
                    .child(crate::components::artwork_rounded(
                        image(next.and_then(|r| r.thumbnail.as_deref()), 36.),
                        36.,
                        t,
                        6.,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .line_height(relative(1.35))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(t.caption))
                                    .text_color(t.secondary)
                                    .child(if next.is_some() {
                                        format!("Up next · {}", self.queue_summary)
                                    } else {
                                        "Up next".to_owned()
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(t.label))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(next_title),
                            ),
                    )
                    .child(Icon::new(IconName::ListMusic).text_color(t.secondary))
                    .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::ToggleQueue, cx))),
            )
            .into_any_element()
    }

    /// Shuffle 36 · Previous 40 · Play/Pause 48 · Next 40 · Repeat 36, one row (mockup).
    fn column_transport(&self, failed: bool, cx: &mut Context<Self>) -> Div {
        let t = &self.tokens;
        let shuffle = self.now.shuffle;
        let repeat = self.now.repeat != Default::default();
        div()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .child(
                IconButton::element("shuffle", IconName::Shuffle, self.shuffle_label())
                    .size(px(36.))
                    .rounded_full()
                    .toggled(shuffle)
                    .text_color(if shuffle { t.accent } else { t.secondary })
                    .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                    .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::ToggleShuffle, cx))),
            )
            .children(self.playback_buttons(48., failed, cx))
            .child(
                IconButton::element(
                    "repeat",
                    if self.now.repeat == ytm_player::Repeat::One {
                        IconName::Repeat1
                    } else {
                        IconName::Repeat
                    },
                    self.repeat_label(),
                )
                .size(px(36.))
                .rounded_full()
                .toggled(repeat)
                .text_color(if repeat { t.accent } else { t.secondary })
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::CycleRepeat, cx))),
            )
    }

    /// Mute toggle and the volume slider, inline under the transport.
    fn column_volume(&self, failed: bool, cx: &mut Context<Self>) -> Div {
        let muted = self.now.muted || self.now.volume == 0.;
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .flex_shrink_0()
            .child(
                IconButton::element(
                    "player-volume",
                    if muted {
                        IconName::VolumeX
                    } else {
                        IconName::Volume2
                    },
                    // The label names what a press does: toggle the real mute, not the level.
                    if self.now.muted { "Unmute" } else { "Mute" },
                )
                .size(px(32.))
                .rounded_full()
                .track_focus(&self.volume_button)
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.send(
                        UiCommand::Shortcut(ytm_app_runtime::shortcuts::Action::Mute),
                        cx,
                    )
                })),
            )
            .child(div().flex_1().min_w_0().child(self.volume.clone()))
    }

    pub(super) fn playback_buttons(
        &self,
        play_size: f32,
        failed: bool,
        cx: &mut Context<Self>,
    ) -> [KitButton; 3] {
        let (text, on_accent) = (self.tokens.text, self.tokens.on_accent);
        [
            ("prev", IconName::SkipBack, "Previous", UiCommand::Previous),
            (
                "pause",
                if self.now.playing {
                    IconName::Pause
                } else {
                    IconName::Play
                },
                if self.now.playing { "Pause" } else { "Play" },
                UiCommand::TogglePause,
            ),
            ("next", IconName::SkipForward, "Next", UiCommand::Next),
        ]
        .map(|(id, icon, label, cmd)| {
            IconButton::element(id, icon, label)
                .rounded_full()
                .size(px(40.))
                // The accent disc needs its contrast-checked on-accent glyph (VR-R1-005).
                .text_color(if id == "pause" { on_accent } else { text })
                .icon(Icon::new(icon).with_size(px(20.)))
                .when(id == "pause", |b| b.primary().size(px(play_size)))
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(move |s, _, _, cx| s.send(cmd.clone(), cx)))
        })
    }

    /// "Playback options" opens a column-wide panel above it (replaces the "…" popup):
    /// shuffle, repeat, sleep, track fades, Equalizer → Audio Studio and the mini player.
    fn playback_options(&self, failed: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = &self.tokens;
        let open = self.playback_options && !failed;
        let this = cx.entity().downgrade();
        let button = crate::components::disclosure(
            Button::element(
                "player-options",
                match self.now.sleep {
                    SleepTimer::Off => "Playback options".to_owned(),
                    SleepTimer::Minutes(m) => format!("Playback options · Sleep {m} min"),
                    SleepTimer::EndOfTrack(_) => "Playback options · Sleep at end".to_owned(),
                },
            )
            .track_focus(&self.more_button)
            .w_full()
            .h(px(34.))
            .when(open, |b| b.bg(crate::theme::SOFT_HOVER))
            .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
            .icon(Icon::new(IconName::SlidersHorizontal).with_size(px(16.)))
            .child(
                Icon::new(if open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .with_size(px(14.))
                .text_color(t.secondary),
            )
            .on_click(cx.listener(|s, _, w, cx| s.toggle_playback_options(w, cx))),
            open,
            move |expanded, w, cx| {
                let _ = this.update(cx, |s, cx| {
                    if s.playback_options != expanded {
                        s.toggle_playback_options(w, cx)
                    }
                });
            },
        );
        let mut wrap = div()
            .id("player-options-wrap")
            .w_full()
            .relative()
            .flex_shrink_0()
            .child(button);
        if open {
            // The panel floats above the wrap, outside its bounds: a press inside the panel is
            // "outside" the wrap, so it is excluded explicitly.
            let panel = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
            let record = panel.clone();
            wrap = wrap
                .on_mouse_down_out(cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    if !panel.get().contains(&e.position) {
                        s.playback_options = false;
                        cx.notify();
                    }
                }))
                .child(
                    self.playback_options_panel(cx).child(
                        canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    ),
                );
        }
        wrap
    }

    pub(super) fn toggle_playback_options(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.failed.is_some() {
            return;
        }
        self.playback_options = !self.playback_options;
        if self.playback_options {
            self.options_focus.focus(w, cx);
        }
        cx.notify();
    }

    /// Esc inside the panel: close it and return focus to its button.
    pub(super) fn close_playback_options(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.playback_options {
            return false;
        }
        self.playback_options = false;
        self.more_button.clone().focus(w, cx);
        cx.notify();
        true
    }

    fn playback_options_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = &self.tokens;
        let mode = Some(
            self.settings
                .as_ref()
                .map(|s| s.shuffle_mode)
                .unwrap_or_default(),
        );
        let shuffle = self.now.shuffle;
        let mut shuffles = crate::components::segmented().w_full();
        for (i, (label, target)) in [
            ("Off", None),
            ("Random", Some(ShuffleMode::Random)),
            ("Balanced", Some(ShuffleMode::Balanced)),
            ("Discovery", Some(ShuffleMode::Discovery)),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = match target {
                None => !shuffle,
                Some(m) => shuffle && mode == Some(m),
            };
            shuffles = shuffles.child(
                crate::components::segment(("options-shuffle", i), label, selected, t)
                    .flex_1()
                    .px(px(4.))
                    .when(i == 0, |b| b.track_focus(&self.options_focus))
                    .accessibility_label(format!("Shuffle: {label}"))
                    // Absolute commands only: the snapshot may lag queued clicks.
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(m) = target {
                            s.send(UiCommand::ShuffleMode(m), cx);
                        }
                        s.send(UiCommand::SetShuffle(target.is_some()), cx);
                    })),
            );
        }
        let mut repeats = crate::components::segmented().w_full();
        for (i, (label, target)) in [
            ("Off", ytm_player::Repeat::Off),
            ("All", ytm_player::Repeat::All),
            ("One", ytm_player::Repeat::One),
        ]
        .into_iter()
        .enumerate()
        {
            repeats = repeats.child(
                crate::components::segment(
                    ("options-repeat", i),
                    label,
                    self.now.repeat == target,
                    t,
                )
                .flex_1()
                .accessibility_label(format!("Repeat: {label}"))
                .on_click(cx.listener(move |s, _, _, cx| s.send(UiCommand::SetRepeat(target), cx))),
            );
        }
        let mut sleep = crate::components::segmented().w_full();
        for (i, (label, target)) in [
            ("Off", Some(SleepTimer::Off)),
            ("15", Some(SleepTimer::Minutes(15))),
            ("30", Some(SleepTimer::Minutes(30))),
            ("45", Some(SleepTimer::Minutes(45))),
            ("60", Some(SleepTimer::Minutes(60))),
            ("End", self.now.entry.map(SleepTimer::EndOfTrack)),
        ]
        .into_iter()
        .enumerate()
        {
            let name = match target {
                Some(SleepTimer::Off) => "Cancel sleep timer".to_owned(),
                Some(SleepTimer::Minutes(m)) => format!("Sleep timer, pause after {m} minutes"),
                _ => "Sleep timer, pause at end of current track".to_owned(),
            };
            sleep = sleep.child(
                crate::components::segment(
                    ("options-sleep", i),
                    label,
                    target == Some(self.now.sleep),
                    t,
                )
                .flex_1()
                .px(px(3.))
                .accessibility_label(name.clone())
                .tooltip(name)
                .disabled(target.is_none())
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(timer) = target {
                        s.send(UiCommand::SetSleepTimer(timer), cx);
                    }
                })),
            );
        }
        let fade = self.now.track_fade;
        let preset = self
            .studio
            .as_ref()
            .map(|s| s.settings.selected_preset.clone())
            .unwrap_or_default();
        let row = |id: &'static str, icon: IconName, label: &'static str| {
            Button::element(id, label)
                .w_full()
                .h(px(40.))
                .rounded(px(12.))
                .px(px(12.))
                .bg(crate::theme::SOFT.opacity(0.7))
                .font_weight(FontWeight::NORMAL)
                .justify_start()
                .icon(Icon::new(icon).with_size(px(16.)).text_color(t.secondary))
        };
        let caption = |text: &'static str| {
            div()
                .text_size(px(t.caption))
                .text_color(t.secondary)
                .child(text)
        };
        let ring = BoxShadow {
            inset: false,
            color: t.divider,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
        };
        let drop = BoxShadow {
            inset: false,
            color: hsla(0., 0., 0., 0.45),
            offset: point(px(0.), px(16.)),
            blur_radius: px(40.),
            spread_radius: px(0.),
        };
        div()
            .id("playback-options")
            .role(Role::Dialog)
            .aria_label("Playback options")
            .occlude()
            .absolute()
            .left(px(-8.))
            .right(px(-8.))
            .bottom(px(42.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(16.))
            .bg(t.elevated)
            .shadow(vec![ring, drop])
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(caption("Shuffle"))
                    .child(shuffles),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(caption("Repeat"))
                    .child(repeats),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(caption("Sleep timer · minutes or track end"))
                    .child(sleep),
            )
            .child(
                Button::element("options-track-fade", "Fade between tracks")
                    .w_full()
                    .h(px(36.))
                    .justify_start()
                    .toggled(fade)
                    .tooltip("Fade out, then in, on automatic track changes")
                    .child(div().flex_1())
                    .child(crate::components::switch(fade, t))
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.send(UiCommand::SetTrackFade(!fade), cx)),
                    ),
            )
            .child(div().h(px(1.)).bg(t.divider))
            .child(
                row("options-equalizer", IconName::SlidersVertical, "Equalizer")
                    .accessibility_label(if preset.is_empty() {
                        "Equalizer, open Audio Studio".to_owned()
                    } else {
                        format!("Equalizer, {preset}, open Audio Studio")
                    })
                    .child(div().flex_1())
                    .when(!preset.is_empty(), |b| {
                        b.child(div().text_color(t.secondary).child(preset.clone()))
                    })
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .with_size(px(14.))
                            .text_color(t.secondary),
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.playback_options = false;
                        s.send(UiCommand::NavKey("audio-studio".into()), cx)
                    })),
            )
            .child(
                row(
                    "options-mini",
                    IconName::PictureInPicture2,
                    "Open mini player",
                )
                .child(div().flex_1())
                .on_click(cx.listener(|s, _, _, cx| {
                    s.playback_options = false;
                    s.send(UiCommand::ToggleMiniPlayer, cx)
                })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{regressions::setup, settings::tests::click};
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;

    #[gpui_kit::test]
    fn up_next_and_playback_menu_use_the_shared_commands(cx: &mut TestAppContext) {
        let (view, cx, commands, _rt) = setup(cx);
        cx.simulate_resize(size(px(1360.), px(820.)));
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Queue {
                        generation: 1,
                        rows: vec![QueueRowView {
                            title: "Next fixture".into(),
                            subtitle: String::new(),
                            duration_s: None,
                            thumbnail: None,
                            current: false,
                            suggested: false,
                            dj: false,
                        }],
                    },
                    cx,
                );
            })
        });
        cx.update(|w, _| {
            let queue = find(w, &[], &"queue".into()).unwrap();
            assert_eq!(queue.label(), Some("Up next, Next fixture. Toggle queue"));
            // 320 px column with 24 px sides; the square cover is capped at 224 px.
            assert_eq!(queue.bounds().size, size(px(272.), px(52.)));
            assert_eq!(
                find(w, &[], &"expand".into()).unwrap().bounds().size,
                size(px(224.), px(224.))
            );
            assert_eq!(
                find(w, &[], &"pause".into()).unwrap().bounds().size,
                size(px(48.), px(48.))
            );
            assert!(find(w, &[], &"player-more".into()).is_none());
            assert!(find(w, &[], &("options-shuffle", 0usize).into()).is_none());
        });
        click(cx, "queue");
        assert_eq!(commands.pop(), Some(UiCommand::ToggleQueue));
        click(cx, "player-eq");
        assert_eq!(
            commands.pop(),
            Some(UiCommand::NavKey("audio-studio".into()))
        );
        // The options panel replaces the old "…" popup.
        click(cx, "player-options");
        cx.update(|w, cx| {
            let s = view.read(cx);
            assert!(s.playback_options);
            assert!(find(w, &[], &("options-shuffle", 0usize).into()).is_some());
            assert!(s.options_focus.is_focused(w), "panel takes focus");
        });
        // Selections are absolute: quick repeats before the snapshot updates (still Off/Off
        // here) must not overshoot (VR-R1-002).
        for _ in 0..2 {
            click(cx, ("options-shuffle", 2usize));
            assert_eq!(
                commands.pop(),
                Some(UiCommand::ShuffleMode(ShuffleMode::Balanced))
            );
            assert_eq!(commands.pop(), Some(UiCommand::SetShuffle(true)));
        }
        click(cx, ("options-shuffle", 0usize));
        assert_eq!(commands.pop(), Some(UiCommand::SetShuffle(false)));
        for _ in 0..2 {
            click(cx, ("options-repeat", 2usize));
            assert_eq!(
                commands.pop(),
                Some(UiCommand::SetRepeat(ytm_player::Repeat::One))
            );
        }
        click(cx, ("options-repeat", 0usize));
        assert_eq!(
            commands.pop(),
            Some(UiCommand::SetRepeat(ytm_player::Repeat::Off))
        );
        cx.update(|w, _| {
            let timer = find(w, &[], &("options-sleep", 1usize).into()).unwrap();
            assert_eq!(timer.label(), Some("Sleep timer, pause after 15 minutes"));
        });
        for (i, minutes) in [15, 30, 45, 60].into_iter().enumerate() {
            click(cx, ("options-sleep", i + 1));
            assert_eq!(
                commands.pop(),
                Some(UiCommand::SetSleepTimer(SleepTimer::Minutes(minutes)))
            );
        }
        click(cx, ("options-sleep", 0usize));
        assert_eq!(
            commands.pop(),
            Some(UiCommand::SetSleepTimer(SleepTimer::Off))
        );
        click(cx, "options-track-fade");
        assert_eq!(commands.pop(), Some(UiCommand::SetTrackFade(true)));
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.now.entry = Some(42);
                s.now.track_fade = true;
                cx.notify();
            })
        });
        click(cx, ("options-sleep", 5usize));
        assert_eq!(
            commands.pop(),
            Some(UiCommand::SetSleepTimer(SleepTimer::EndOfTrack(42)))
        );
        click(cx, "options-track-fade");
        assert_eq!(commands.pop(), Some(UiCommand::SetTrackFade(false)));
        assert_eq!(commands.pop(), None);
        // Esc closes the panel and returns focus to its button.
        cx.update(|w, cx| view.update(cx, |s, cx| assert!(s.close_playback_options(w, cx))));
        cx.update(|w, cx| {
            assert!(!view.read(cx).playback_options);
            assert!(view.read(cx).more_button.is_focused(w));
        });
        for (id, command) in [
            (
                "options-equalizer",
                UiCommand::NavKey("audio-studio".into()),
            ),
            ("options-mini", UiCommand::ToggleMiniPlayer),
        ] {
            click(cx, "player-options");
            click(cx, id);
            assert_eq!(commands.pop(), Some(command));
            cx.update(|_, cx| assert!(!view.read(cx).playback_options, "{id} closes"));
        }
    }
}
