//! A single focusable/accessibility node owns pointer, keyboard and UIA commits.
use crate::theme::Tokens;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const WAVEFORM_BAR_COUNT: usize = 40;

fn waveform_bars(progress: f32) -> impl Iterator<Item = (f32, bool)> {
    (0..WAVEFORM_BAR_COUNT).map(move |index| {
        let phase = index as f32 * 2.7;
        let amplitude = (phase * 0.37).sin() * (phase * 0.113 + 1.2).sin();
        let height = 5. + (amplitude.abs() * 36.).round();
        let played = (index as f32 / WAVEFORM_BAR_COUNT as f32) < progress;
        (height, played)
    })
}

pub struct Slider {
    pub focus: FocusHandle,
    name: &'static str,
    value: f32,
    step: f32,
    minimum: f32,
    maximum: f32,
    orientation: Orientation,
    dragging: bool,
    disabled: bool,
    bounds: Bounds<Pixels>,
    tokens: Tokens,
    waveform: bool,
    height: f32,
    /// Extra state for assistive technology, e.g. "Muted".
    note: Option<&'static str>,
}
#[derive(Clone, Copy)]
pub struct Commit(pub f32);
impl EventEmitter<Commit> for Slider {}
impl Slider {
    pub fn new(name: &'static str, step: f32, tokens: Tokens, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            name,
            value: 0.,
            step,
            minimum: 0.,
            maximum: 100.,
            orientation: Orientation::Horizontal,
            dragging: false,
            disabled: false,
            bounds: Bounds::default(),
            tokens,
            waveform: false,
            height: 28.,
            note: None,
        }
    }
    pub fn range(mut self, minimum: f32, maximum: f32) -> Self {
        assert!(minimum.is_finite() && maximum.is_finite() && maximum > minimum);
        self.minimum = minimum;
        self.maximum = maximum;
        self
    }
    /// Render the seek waveform using the same slider interactions.
    pub fn waveform(mut self) -> Self {
        self.height = 44.;
        self.waveform = true;
        self
    }
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
    pub fn vertical(mut self) -> Self {
        self.orientation = Orientation::Vertical;
        self
    }
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            self.dragging = false;
            cx.notify();
        }
    }
    pub fn set_note(&mut self, note: Option<&'static str>, cx: &mut Context<Self>) {
        if self.note != note {
            self.note = note;
            cx.notify();
        }
    }
    /// A live range end (track duration); never commits.
    pub fn set_maximum(&mut self, maximum: f32, cx: &mut Context<Self>) {
        let maximum = if maximum.is_finite() { maximum } else { 0. }.max(self.minimum + 1.);
        if self.maximum != maximum {
            self.maximum = maximum;
            self.value = self.value.min(maximum);
            cx.notify();
        }
    }
    pub fn sync(&mut self, value: f32, tokens: &Tokens, cx: &mut Context<Self>) {
        let value = if value.is_finite() {
            value.clamp(self.minimum, self.maximum)
        } else {
            0.
        };
        if self.tokens != *tokens || (!self.dragging && self.value != value) {
            self.tokens = tokens.clone();
            if !self.dragging {
                self.value = value;
            }
            cx.notify();
        }
    }
    fn commit(&mut self, value: f32, cx: &mut Context<Self>) {
        if self.disabled || !value.is_finite() {
            return;
        }
        self.value = value.clamp(self.minimum, self.maximum);
        cx.emit(Commit(self.value));
        cx.notify();
    }
    fn pointer(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (offset, length) = match self.orientation {
            Orientation::Horizontal => (position.x - self.bounds.left(), self.bounds.size.width),
            Orientation::Vertical => (self.bounds.bottom() - position.y, self.bounds.size.height),
        };
        if length > px(0.) {
            self.value = ((self.minimum + offset / length * (self.maximum - self.minimum))
                / self.step)
                .round()
                * self.step;
            self.value = self.value.clamp(self.minimum, self.maximum);
            cx.notify();
        }
    }
    fn release(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.dragging {
            self.pointer(position, cx);
            self.dragging = false;
            self.commit(self.value, cx);
        }
    }
}
impl Focusable for Slider {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for Slider {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.tokens;
        let focus = t.focus;
        let hover = t.hover;
        let pressed = t.pressed;
        let entity = cx.entity().downgrade();
        let vertical = self.orientation == Orientation::Vertical;
        let fraction = (self.value - self.minimum) / (self.maximum - self.minimum);
        let control = gpui_kit::base::Button::new("range")
            .disabled(self.disabled)
            .when(vertical, |d| d.aria_description("Gain in decibels"))
            .when_some(self.note, |d, note| d.aria_description(note))
            .when(self.disabled, |d| {
                d.opacity(0.4)
                    .aria_description(crate::view::DISABLED_REASON)
            })
            .track_focus(&self.focus.clone().tab_stop(!self.disabled))
            .role(Role::Slider)
            .aria_label(self.name)
            .aria_numeric_value(f64::from(self.value))
            .aria_min_numeric_value(f64::from(self.minimum))
            .aria_max_numeric_value(f64::from(self.maximum))
            .aria_numeric_value_step(f64::from(self.step))
            .aria_orientation(self.orientation)
            .map(|d| {
                if vertical {
                    d.w(px(44.)).h(px(184.))
                } else {
                    d.w_full().h(px(self.height))
                }
            })
            .relative()
            .border_2()
            .border_color(transparent_black())
            .rounded(px(t.radius[0]))
            .focus_visible(move |s| s.border_color(focus))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |s, _| {
                            s.bounds = if vertical {
                                bounds
                            } else {
                                bounds.dilate(px(2.))
                            };
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(self.waveform, |d| {
                d.child(
                    div()
                        .flex()
                        .size_full()
                        .items_center()
                        .justify_between()
                        .children(waveform_bars(fraction).map(|(height, played)| {
                            div().w(px(3.)).h(px(height)).rounded(px(2.)).bg(if played {
                                t.accent
                            } else {
                                t.unplayed
                            })
                        })),
                )
            })
            .when(vertical, |d| {
                let zero = (0. - self.minimum) / (self.maximum - self.minimum);
                d.child(
                    div()
                        .relative()
                        .w(px(4.))
                        .h_full()
                        .rounded_full()
                        .bg(t.divider)
                        .child(
                            div()
                                .absolute()
                                .bottom(relative(zero))
                                .left(px(-6.))
                                .mb(px(-1.))
                                .w(px(16.))
                                .h(px(2.))
                                .bg(t.unplayed),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(relative(zero.min(fraction)))
                                .w_full()
                                .h(relative((fraction - zero).abs()))
                                .bg(t.accent),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(relative(fraction))
                                .left(px(-6.))
                                .mb(px(-8.))
                                .size(px(16.))
                                .rounded_full()
                                .bg(t.text),
                        ),
                )
            })
            .when(!vertical && !self.waveform, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(self.height / 2. - 4.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(t.divider)
                        .child(
                            div()
                                .h_full()
                                .w(relative(fraction))
                                .bg(t.accent)
                                .rounded_full(),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(fraction))
                        .ml(px(-5.))
                        .top(px(self.height / 2. - 8.))
                        .size(px(12.))
                        .rounded_full()
                        .bg(t.accent),
                )
            })
            .when(!self.disabled, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseDownEvent, w, cx| {
                        if s.disabled {
                            return;
                        }
                        s.focus.focus(w, cx);
                        s.dragging = true;
                        s.pointer(e.position, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| {
                    if s.dragging {
                        s.pointer(e.position, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseUpEvent, _, cx| s.release(e.position, cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|s, e: &MouseUpEvent, _, cx| s.release(e.position, cx)),
                )
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.modifiers.control
                        || e.keystroke.modifiers.alt
                        || e.keystroke.modifiers.platform
                    {
                        return;
                    }
                    let value = match e.keystroke.key.as_str() {
                        "left" | "down" => s.value - s.step,
                        "right" | "up" => s.value + s.step,
                        "pageup" => s.value + 10.,
                        "pagedown" => s.value - 10.,
                        "home" => s.minimum,
                        "end" => s.maximum,
                        _ => return,
                    };
                    s.commit(value, cx);
                    cx.stop_propagation();
                }))
                .on_a11y_action(AccessibleAction::Increment, {
                    let e = cx.entity();
                    move |_, _, cx| e.update(cx, |s, cx| s.commit(s.value + s.step, cx))
                })
                .on_a11y_action(AccessibleAction::Decrement, {
                    let e = cx.entity();
                    move |_, _, cx| e.update(cx, |s, cx| s.commit(s.value - s.step, cx))
                })
                .on_a11y_action(AccessibleAction::SetValue, {
                    let e = cx.entity();
                    move |data, _, cx| {
                        if let Some(accesskit::ActionData::NumericValue(v)) = data {
                            e.update(cx, |s, cx| s.commit(*v as f32, cx));
                        }
                    }
                })
            });
        if vertical {
            let label = if self.value == 0. {
                "0".into()
            } else {
                format!("{:+}", self.value)
            };
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .text_size(px(t.caption))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if self.value == 0. {
                            t.secondary
                        } else {
                            t.text
                        })
                        .child(label),
                )
                .child(control)
                .into_any_element()
        } else {
            control.into_any_element()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Slider, Tokens, waveform_bars};
    use gpui_kit::TestAppContext;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn waveform_heights_match_mockup() {
        let heights: Vec<_> = waveform_bars(0.).map(|(height, _)| height).collect();
        assert_eq!(heights.len(), 40);
        assert!(heights.iter().all(|height| (5. ..=41.).contains(height)));
        assert_eq!(&heights[..3], &[5., 35., 37.]);
        assert_eq!(heights[11], 41.);
        assert_eq!(heights[39], 22.);
    }

    #[test]
    fn waveform_colors_use_strict_progress_boundary() {
        for (progress, played_count) in [
            (0., 0),
            (f32::EPSILON, 1),
            (0.5, 20),
            (0.5 + f32::EPSILON, 21),
            (39. / 40., 39),
            (1., 40),
        ] {
            for (index, (_, played)) in waveform_bars(progress).enumerate() {
                assert_eq!(
                    played,
                    index < played_count,
                    "progress {progress}, bar {index}"
                );
            }
        }
    }

    #[gpui_kit::test]
    fn vertical_preamp_uses_y_and_commits_half_db_on_release(cx: &mut TestAppContext) {
        use gpui_kit::{
            Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point, px,
        };
        cx.update(gpui_kit::init);
        let tokens = Tokens::resolve(&Default::default(), false);
        let (slider, cx) = cx.add_window_view(|_, cx| {
            Slider::new("Preamp", 0.5, tokens.clone(), cx)
                .range(-12., 6.)
                .vertical()
        });
        let commits = Rc::new(RefCell::new(Vec::new()));
        let recorded = commits.clone();
        let bounds = cx.update(|w, cx| {
            cx.subscribe(&slider, move |_, c, _| recorded.borrow_mut().push(c.0))
                .detach();
            w.draw(cx).clear(cx);
            slider.read(cx).bounds
        });
        assert_eq!(bounds.size.height, px(180.));
        let position = |y: f32| point(bounds.center().x, bounds.top() + px(y));
        for (y, expected) in [(0., 6.), (55., 0.5), (60., 0.), (90., -3.), (181., -12.)] {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: bounds.center(),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            });
            cx.simulate_event(MouseMoveEvent {
                position: position(y),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            });
            slider.update(cx, |s, cx| s.sync(3., &tokens, cx));
            assert!(commits.borrow().is_empty());
            cx.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position: position(y),
                modifiers: Modifiers::default(),
                click_count: 1,
            });
            assert_eq!(
                commits.borrow_mut().drain(..).collect::<Vec<_>>(),
                [expected]
            );
        }
        cx.simulate_keystrokes("up down end");
        assert_eq!(*commits.borrow(), [-11.5, -12., 6.]);
    }

    #[gpui_kit::test]
    fn pointer_drag_commits_only_on_release(cx: &mut TestAppContext) {
        use gpui_kit::{
            Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point, px,
        };
        cx.update(gpui_kit::init);
        let tokens = Tokens::resolve(&Default::default(), false);
        let (slider, cx) =
            cx.add_window_view(|_, cx| Slider::new("Volume", 1., tokens.clone(), cx));
        let commits = Rc::new(RefCell::new(Vec::new()));
        let recorded = commits.clone();
        cx.update(|w, cx| {
            cx.subscribe(&slider, move |_, c, _| recorded.borrow_mut().push(c.0))
                .detach();
            w.draw(cx).clear(cx);
        });
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(20.), px(12.)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: point(px(60.), px(12.)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        assert!(commits.borrow().is_empty());
        slider.update(cx, |s, cx| {
            let value = s.value;
            s.sync(99., &tokens, cx);
            assert_eq!(s.value, value);
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(60.), px(12.)),
            modifiers: Modifiers::default(),
            click_count: 1,
        });
        assert_eq!(commits.borrow().len(), 1);
        cx.simulate_keystrokes("end right home left");
        assert_eq!(&commits.borrow()[1..], &[100., 100., 0., 0.]);
    }
    #[gpui_kit::test]
    fn keyboard_commits_once_and_model_sync_never_commits(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let tokens = Tokens::resolve(&Default::default(), false);
        let (slider, cx) =
            cx.add_window_view(|_, cx| Slider::new("Seek", 1., tokens.clone(), cx).waveform());
        let commits = Rc::new(RefCell::new(Vec::new()));
        let recorded = commits.clone();
        cx.update(|w, cx| {
            cx.subscribe(&slider, move |_, c, _| recorded.borrow_mut().push(c.0))
                .detach();
            slider.read(cx).focus.clone().focus(w, cx);
        });
        slider.update(cx, |s, cx| s.sync(50., &tokens, cx));
        assert!(commits.borrow().is_empty());
        cx.simulate_keystrokes("right left up down pageup pagedown home end");
        assert_eq!(
            *commits.borrow(),
            vec![51., 50., 51., 50., 60., 50., 0., 100.]
        );
        slider.update(cx, |s, cx| {
            s.sync(20., &tokens, cx);
            s.sync(21., &tokens, cx);
        });
        assert_eq!(commits.borrow().len(), 8);
    }
}
