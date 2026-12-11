//! Product transient surfaces use Kit buttons and its native focus trap.
use crate::theme::Tokens;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    base::{FocusTrapElement, TestSupportExt},
    *,
};

pub fn like_label(liked: Option<bool>) -> &'static str {
    match liked {
        Some(true) => "Remove from liked songs",
        Some(false) => "Add to liked songs",
        None => "Like / unlike",
    }
}

/// Leading icon and group break for a menu label (redesign r2 menus).
fn menu_icon(label: &str) -> (Option<IconName>, bool) {
    match label {
        "Play" => (Some(IconName::Play), false),
        "Play next" => (Some(IconName::ListStart), false),
        "Add to queue" => (Some(IconName::ListPlus), false),
        "Start radio" => (Some(IconName::Radio), false),
        "Add to liked songs" | "Remove from liked songs" | "Like / unlike" => {
            (Some(IconName::Heart), true)
        }
        "Add to playlist…" => (Some(IconName::SquarePlus), false),
        "Remove from playlist" => (Some(IconName::ListX), false),
        "Pin to sidebar" => (Some(IconName::Pin), false),
        "Unpin from sidebar" => (Some(IconName::PinOff), false),
        "Go to album" => (Some(IconName::Disc), true),
        "Go to artist" => (Some(IconName::User), false),
        "Account settings" => (Some(IconName::Settings), false),
        "Sign out" => (Some(IconName::LogOut), false),
        "Back" => (Some(IconName::ChevronLeft), false),
        "Forward" => (Some(IconName::ChevronRight), false),
        _ => (None, false),
    }
}

pub struct Popup {
    pub focus: FocusHandle,
    pub input: Option<Entity<gpui_kit::component::input::InputState>>,
    /// Toggle states for the leading checkable menu choices.
    pub checked: Vec<bool>,
    pub volume: Option<Entity<super::slider::Slider>>,
    pub note: String,
    /// Second header line under the title (menus only).
    pub subtitle: String,
    pub input_submit: Option<usize>,
    pub keep_open: bool,
    pub input_disabled: bool,
    pub disabled_choices: Vec<usize>,
    pub anchor: Option<Point<Pixels>>,
    pub(crate) restore: FocusHandle,
    choices: Vec<(String, FocusHandle)>,
    choice_keys: Vec<(String, String)>,
    title: String,
    modal: bool,
    tokens: Tokens,
    scroll: ScrollHandle,
    last_focused: Option<FocusHandle>,
}
pub struct Dismiss(pub Option<usize>);
impl EventEmitter<Dismiss> for Popup {}
impl Popup {
    pub fn new(
        title: &str,
        labels: &[&str],
        modal: bool,
        restore: FocusHandle,
        tokens: Tokens,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let choices: Vec<_> = labels
            .iter()
            .map(|s| ((*s).to_owned(), cx.focus_handle().tab_stop(true)))
            .collect();
        choices[0].1.focus(w, cx);
        Self {
            input: None,
            volume: None,
            checked: Vec::new(),
            note: String::new(),
            subtitle: String::new(),
            input_submit: None,
            keep_open: false,
            input_disabled: false,
            disabled_choices: Vec::new(),
            focus: cx.focus_handle(),
            anchor: None,
            restore,
            choices,
            choice_keys: labels
                .iter()
                .enumerate()
                .map(|(i, _)| ("index".into(), i.to_string()))
                .collect(),
            title: title.into(),
            modal,
            tokens,
            scroll: ScrollHandle::new(),
            last_focused: None,
        }
    }
    pub fn lost_focus(&self, w: &Window, cx: &App) -> bool {
        !self.modal
            && !self.focus.contains_focused(w, cx)
            && !self.choices.iter().any(|(_, focus)| focus.is_focused(w))
            && !self
                .volume
                .as_ref()
                .is_some_and(|s| s.focus_handle(cx).is_focused(w))
    }
    pub fn update_choice(&mut self, index: usize, label: &str, cx: &mut Context<Self>) {
        if self.choices[index].0 != label {
            self.choices[index].0 = label.into();
            cx.notify();
        }
    }
    pub fn sync_choices(
        &mut self,
        actions: &[(String, &'static str, String)],
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut old: Vec<_> = std::mem::take(&mut self.choice_keys)
            .into_iter()
            .zip(std::mem::take(&mut self.choices))
            .collect();
        let keys: Vec<_> = actions
            .iter()
            .map(|(_, action, id)| ((*action).to_owned(), id.clone()))
            .collect();
        let removed_focus = old
            .iter()
            .any(|(key, (_, focus))| focus.is_focused(w) && !keys.contains(key));
        self.choices = actions
            .iter()
            .zip(&keys)
            .map(|((label, _, _), key)| {
                let focus = old
                    .iter()
                    .position(|(old_key, _)| old_key == key)
                    .map(|i| old.remove(i).1.1)
                    .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
                (label.clone(), focus)
            })
            .collect();
        self.choice_keys = keys;
        if removed_focus && let Some((_, focus)) = self.choices.first() {
            focus.focus(w, cx);
        }
    }
    pub fn focus_choice(&self, index: usize, w: &mut Window, cx: &mut App) {
        if let Some((_, focus)) = self.choices.get(index) {
            focus.focus(w, cx);
        }
    }
    pub fn sync_toggle_labels(
        &mut self,
        liked: Option<bool>,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        for (label, _) in &mut self.choices {
            let next = match label.as_str() {
                "Pin to sidebar" | "Unpin from sidebar" => {
                    if pinned {
                        "Unpin from sidebar"
                    } else {
                        "Pin to sidebar"
                    }
                }
                "Add to liked songs" | "Remove from liked songs" | "Like / unlike" => {
                    like_label(liked)
                }
                _ => continue,
            };
            if label != next {
                *label = next.into();
                cx.notify();
            }
        }
    }
    fn dismiss(&mut self, choice: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        if choice.is_some_and(|i| self.disabled_choices.contains(&i)) {
            return;
        }
        let invalid_title = choice.is_some()
            && choice == self.input_submit
            && self.input.as_ref().is_some_and(|input| {
                let value = input.read(cx).value();
                value.trim().is_empty() || value.trim().encode_utf16().count() > 150
            });
        // Keep the editor's focus while the runtime reports title validation.
        if !self.keep_open && !invalid_title {
            self.restore.focus(w, cx);
        }
        cx.emit(Dismiss(choice));
    }
}
impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = window.focused(cx);
        let reveal = focused != self.last_focused;
        self.last_focused = focused;
        // Plain menus are compact (236 px, 30 px items); dialogs, inputs and volume keep room.
        let menu = !self.modal && self.input.is_none() && self.volume.is_none();
        let any_icon = menu && self.choices.iter().any(|(l, _)| menu_icon(l).0.is_some());
        // Child index in the scrolled surface: header, menu divider, note, input/volume, then
        // choices with a divider before each new group (must mirror the children below).
        let before_choices = 1
            + usize::from(menu)
            + usize::from(!self.note.is_empty())
            + usize::from(self.input.is_some())
            + usize::from(self.volume.is_some());
        let index = self
            .choices
            .iter()
            .position(|(_, f)| f.is_focused(window))
            .map(|i| {
                let dividers = (1..=i)
                    .filter(|&j| any_icon && menu_icon(&self.choices[j].0).1)
                    .count();
                before_choices + dividers + i
            })
            .or_else(|| {
                self.input
                    .as_ref()
                    .filter(|i| i.focus_handle(cx).is_focused(window))
                    .map(|_| 1 + usize::from(!self.note.is_empty()))
            });
        if reveal && let Some(index) = index {
            self.scroll.scroll_to_item(index);
        }
        let t = &self.tokens;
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
        let mut surface = div()
            .occlude()
            .w(px(if menu {
                236. * t.label / 13.
            } else if self.volume.is_some() {
                220.
            } else {
                340.
            }))
            .p(px(if menu { 6. } else { 14. }))
            .flex()
            .flex_col()
            .gap(px(if menu { 0. } else { 8. }))
            .rounded(px(if menu { 14. } else { 16. }))
            .bg(t.elevated)
            .text_color(t.text)
            .text_size(px(t.label))
            .shadow(vec![ring, drop])
            .child(
                div()
                    .flex()
                    .flex_col()
                    .when(menu, |d| d.px(px(10.)).pt(px(8.)).pb(px(10.)))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(!menu, |d| d.text_size(px(t.section * 15. / 18.)))
                            .child(self.title.clone()),
                    )
                    .when(!self.subtitle.is_empty(), |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(t.caption))
                                .text_color(t.secondary)
                                .child(self.subtitle.clone()),
                        )
                    }),
            )
            .when(menu, |d| {
                d.child(div().h(px(1.)).mx(px(4.)).mb(px(4.)).bg(t.divider))
            });
        surface = surface.max_h(window.viewport_size().height - px(24.));
        if !self.note.is_empty() {
            surface = surface.child(crate::components::live::live(
                div()
                    .id("popup-note")
                    .role(Role::Status)
                    .aria_label(self.note.clone())
                    .when(menu, |d| d.px(px(10.)).py(px(4.)))
                    .text_color(t.secondary)
                    .child(self.note.clone()),
                false,
            ));
        }
        if let Some(input) = &self.input {
            surface = surface
                .child(gpui_kit::component::input::Input::new(input).disabled(self.input_disabled));
        }
        if let Some(volume) = &self.volume {
            surface = surface.child(volume.clone());
        }
        for (i, (label, focus)) in self.choices.iter().enumerate() {
            let (icon, group) = if any_icon {
                menu_icon(label)
            } else {
                (None, false)
            };
            let liked = label == "Remove from liked songs";
            let danger = label == "Sign out";
            let (hover, focus_color) = (crate::theme::SOFT, t.focus);
            if group && i > 0 {
                surface = surface.child(div().h(px(1.)).m(px(4.)).flex_shrink_0().bg(t.divider));
            }
            surface =
                surface.child(
                    gpui_kit::base::Button::new(("popup-choice", i))
                        .role(if self.modal {
                            Role::Button
                        } else {
                            Role::MenuItem
                        })
                        .when_some(self.checked.get(i), |b, &checked| {
                            b.role(Role::MenuItemCheckBox).aria_toggled(if checked {
                                accesskit::Toggled::True
                            } else {
                                accesskit::Toggled::False
                            })
                        })
                        .track_focus(focus)
                        .disabled(self.disabled_choices.contains(&i))
                        .accessibility_label(label.clone())
                        .w_full()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(10.))
                        .h(px(if menu {
                            (t.label * 1.4 + 12.).max(30.)
                        } else if self.volume.is_some() || !self.checked.is_empty() {
                            t.control.max(40.)
                        } else {
                            t.control
                        }))
                        .rounded(px(if menu { 8. } else { 12. }))
                        .when(!menu, |b| b.bg(crate::theme::SOFT.opacity(0.7)))
                        .text_color(if danger { t.danger } else { t.text })
                        .border_2()
                        .border_color(transparent_black())
                        .hover(move |s| s.bg(hover))
                        .focus_visible(move |s| s.border_color(focus_color).bg(hover))
                        .when(any_icon, |b| {
                            b.child(div().size(px(16.)).flex_shrink_0().when_some(
                                icon,
                                |d, icon| {
                                    d.child(if liked {
                                        Icon::empty()
                                            .data(crate::components::HEART_FILLED)
                                            .with_size(px(16.))
                                            .text_color(t.accent)
                                    } else {
                                        Icon::new(icon).with_size(px(16.)).text_color(if danger {
                                            t.danger
                                        } else {
                                            t.secondary
                                        })
                                    })
                                },
                            ))
                        })
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .when(self.checked.get(i) == Some(&true), |b| {
                            b.child(
                                Icon::new(IconName::Check)
                                    .with_size(px(14.))
                                    .text_color(t.accent),
                            )
                        })
                        .on_click(cx.listener(move |s, _, w, cx| s.dismiss(Some(i), w, cx))),
                );
        }
        let surface = surface
            .id("popup-surface")
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .test_support();
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("product-popup")
                    .w(window.viewport_size().width)
                    .h(window.viewport_size().height)
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .role(if self.modal || self.volume.is_some() {
                        Role::Dialog
                    } else {
                        Role::Menu
                    })
                    .aria_label(self.title.clone())
                    .track_focus(&self.focus)
                    .capture_action(cx.listener(
                        |s, _: &gpui_kit::component::input::Escape, w, cx| {
                            if !s.input.as_ref().is_some_and(|i| {
                                i.update(cx, |i, cx| i.marked_text_range(w, cx).is_some())
                            }) {
                                s.dismiss(None, w, cx);
                            }
                            cx.stop_propagation();
                        },
                    ))
                    .capture_action(cx.listener(
                        |s, _: &gpui_kit::component::input::Enter, w, cx| {
                            if let Some(input) = &s.input
                                && s.input_submit.is_some()
                                && input.focus_handle(cx).is_focused(w)
                            {
                                if !input.update(cx, |i, cx| i.marked_text_range(w, cx).is_some()) {
                                    s.dismiss(s.input_submit, w, cx);
                                }
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                        if s.input
                            .as_ref()
                            .is_some_and(|i| i.focus_handle(cx).is_focused(w))
                        {
                            return;
                        }
                        if e.keystroke.key == "tab"
                            && let Some(volume) = &s.volume
                        {
                            let range = volume.focus_handle(cx);
                            if range.is_focused(w) {
                                s.focus_choice(0, w, cx);
                            } else {
                                range.focus(w, cx);
                            }
                            cx.stop_propagation();
                            return;
                        }
                        if e.keystroke.key != "escape"
                            && s.volume
                                .as_ref()
                                .is_some_and(|v| v.focus_handle(cx).is_focused(w))
                        {
                            return;
                        }
                        let current = s
                            .choices
                            .iter()
                            .position(|(_, f)| f.is_focused(w))
                            .unwrap_or(0);
                        let next = match e.keystroke.key.as_str() {
                            "escape" => {
                                s.dismiss(None, w, cx);
                                cx.stop_propagation();
                                return;
                            }
                            "down" => (current + 1) % s.choices.len(),
                            "up" => (current + s.choices.len() - 1) % s.choices.len(),
                            "home" => 0,
                            "end" => s.choices.len() - 1,
                            _ => return,
                        };
                        s.choices[next].1.focus(w, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            // Menus float without a scrim; dialogs dim the window.
                            .when(!menu, |d| d.bg(rgba(0x00000080)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|s, _, w, cx| {
                                    s.dismiss(None, w, cx);
                                    cx.stop_propagation();
                                }),
                            ),
                    )
                    .child(if let Some(position) = self.anchor {
                        anchored()
                            .position(position)
                            .snap_to_window_with_margin(px(8.))
                            .child(surface)
                            .into_any_element()
                    } else {
                        surface.into_any_element()
                    })
                    .focus_trap("product-popup-trap", &self.focus),
            ),
        )
        .with_priority(20)
    }
}
