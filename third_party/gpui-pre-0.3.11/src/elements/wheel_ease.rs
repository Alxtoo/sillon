//! Local patch (Sillon): eases mouse-wheel notches over a few frames instead of
//! jumping. Precise (pixel) deltas and reduced motion keep the immediate 1:1 behavior.
//!
//! Ownership: eased distance belongs to the wheel only while nothing else moves the scroller.
//! Explicit scroll requests on a div `ScrollHandle` or `UniformListScrollHandle` cancel at once,
//! even when they resolve to the current offset. Div scrollers also record where each eased step
//! left the offset (`mark`); an offset found anywhere else (layout clamping) cancels the
//! backlog. `List` re-anchors its logical offset during layout, so it passes a constant mark
//! and its explicit scroll setters, reset and honoured autoscroll requests cancel instead.
//! Precise or reduced-motion input cancels either. A notch against the backlog's direction
//! replaces it rather than subtracting from it.
use crate::{App, Pixels, Point, ScrollDelta, Size, Window, point, px};
use scheduler::Instant;
use std::{cell::RefCell, rc::Rc};

/// Exponential ease-out time constant: a notch is 95% applied after 120 ms and settles by
/// about 170 ms.
const TAU_SECS: f32 = 0.04;
/// Below this remaining distance the rest is applied at once.
const SETTLE: Pixels = px(1.);
/// Longest elapsed time one step may use (two 60 Hz frames, so a 30 Hz display is not slowed):
/// after a stalled frame the ease resumes where it was instead of applying the whole backlog at
/// once (LS-R2-001).
const MAX_DT_SECS: f32 = 1. / 30.;
/// Largest distance one step may move per axis (two notches), so a backlog queued during a
/// stall still plays out over several frames.
const MAX_STEP: f32 = 120.;
/// The backlog never exceeds this many viewports per axis (at least two steps), so no input
/// (a `WHEEL_PAGESCROLL` sentinel, a flood of notches) can queue a long run of scrolling, and
/// `pending - step` always shrinks in single precision (LS-R3-007).
const MAX_BACKLOG_VIEWPORTS: f32 = 3.;

/// Distance still to scroll, the time of the last applied step (`None` while idle), where the
/// last step left the scroller, and the frame chain that owns the backlog.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WheelEase {
    pending: Point<Pixels>,
    last: Option<Instant>,
    mark: Point<Pixels>,
    chain: u64,
}

impl WheelEase {
    /// Adds a notch for a scroller now at `at` whose viewport is `viewport`. Returns the frame
    /// chain to start when idle.
    fn add(
        &mut self,
        delta: Point<Pixels>,
        now: Instant,
        at: Point<Pixels>,
        viewport: Size<Pixels>,
    ) -> Option<u64> {
        if self.last.is_some() && at != self.mark {
            // Something else moved the scroller since the last eased step.
            self.cancel();
        }
        // A reversed notch replaces the opposing backlog so the list turns at once; the sum is
        // bounded by a few viewports.
        let join = |pending: Pixels, delta: Pixels, extent: Pixels| {
            let delta = if f32::from(delta).is_finite() { f32::from(delta) } else { 0. };
            let pending = f32::from(pending);
            let sum = if pending * delta < 0. { delta } else { pending + delta };
            let limit = (f32::from(extent) * MAX_BACKLOG_VIEWPORTS).max(2. * MAX_STEP);
            px(sum.clamp(-limit, limit))
        };
        self.pending = point(
            join(self.pending.x, delta.x, viewport.width),
            join(self.pending.y, delta.y, viewport.height),
        );
        self.mark = at;
        if self.last.is_some() {
            return None;
        }
        self.last = Some(now);
        self.chain += 1;
        Some(self.chain)
    }

    /// Drops the backlog; a queued frame of the old chain then does nothing.
    pub(crate) fn cancel(&mut self) {
        self.pending = Point::default();
        self.last = None;
    }

    /// The part of the pending distance to apply at `now`; idle again once it settles.
    fn step(&mut self, now: Instant) -> Point<Pixels> {
        let elapsed = self
            .last
            .map_or(0., |last| (now - last).as_secs_f32())
            .min(MAX_DT_SECS);
        self.last = Some(now);
        let k = 1. - (-elapsed / TAU_SECS).exp();
        let bound = |pending: Pixels| px((f32::from(pending) * k).clamp(-MAX_STEP, MAX_STEP));
        let mut step = point(bound(self.pending.x), bound(self.pending.y));
        if (self.pending.x - step.x).abs() < SETTLE && (self.pending.y - step.y).abs() < SETTLE {
            step = self.pending;
            self.last = None;
        }
        self.pending = point(self.pending.x - step.x, self.pending.y - step.y);
        step
    }
}

/// Whether a scroll event is a wheel notch to ease: whole-line or page deltas, unless motion is
/// reduced.
pub(crate) fn eases(delta: &ScrollDelta, cx: &App) -> bool {
    // shortcut: Windows reports precision touchpads as fractional lines, which stay 1:1; one that
    // sends a whole line is eased too. Upgrade by tagging non-WHEEL_DELTA messages on Windows.
    let notch = match delta {
        ScrollDelta::Lines(lines) => lines.x.fract() == 0. && lines.y.fract() == 0.,
        ScrollDelta::Pages(_) => true,
        ScrollDelta::Pixels(_) => false,
    };
    notch && !cx.reduce_motion()
}

/// Moves the scroller by a step if it is still at the given mark, reading its current geometry;
/// returns where it is left, or `None` when it was elsewhere or the step moved nothing.
type Apply =
    Rc<dyn Fn(Point<Pixels>, Point<Pixels>, &mut Window, &mut App) -> Option<Point<Pixels>>>;

/// Adds `delta` to the distance pending on the scroller that `ease` selects inside `owner`,
/// which is now at `at` and shows `viewport`. Frames are requested only while distance is pending.
pub(crate) fn queue<T: 'static>(
    owner: Rc<RefCell<T>>,
    ease: fn(&mut T) -> &mut WheelEase,
    delta: Point<Pixels>,
    at: Point<Pixels>,
    viewport: Size<Pixels>,
    window: &Window,
    apply: impl Fn(Point<Pixels>, Point<Pixels>, &mut Window, &mut App) -> Option<Point<Pixels>>
    + 'static,
) {
    let chain = ease(&mut owner.borrow_mut()).add(delta, Instant::now(), at, viewport);
    if let Some(chain) = chain {
        frame(owner, ease, chain, Rc::new(apply), window);
    }
}

fn frame<T: 'static>(
    owner: Rc<RefCell<T>>,
    ease: fn(&mut T) -> &mut WheelEase,
    chain: u64,
    apply: Apply,
    window: &Window,
) {
    window.on_next_frame(move |window, cx| {
        let (step, mark) = {
            let mut state = owner.borrow_mut();
            let state = ease(&mut state);
            if state.chain != chain || state.last.is_none() {
                return; // cancelled, or a newer chain owns the backlog
            }
            (state.step(Instant::now()), state.mark)
        };
        let moved = apply(step, mark, window, cx);
        let mut state = owner.borrow_mut();
        let state = ease(&mut state);
        if state.chain != chain {
            return;
        }
        match moved {
            Some(at) => state.mark = at,
            None => state.cancel(),
        }
        if state.last.is_some() {
            frame(owner.clone(), ease, chain, apply, window);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const AT: Point<Pixels> = Point {
        x: px(0.),
        y: px(0.),
    };
    const VIEW: Size<Pixels> = Size {
        width: px(800.),
        height: px(900.),
    };

    fn notch(y: f32) -> Point<Pixels> {
        point(px(0.), px(y))
    }

    #[test]
    fn a_notch_eases_out_and_settles_exactly() {
        let start = Instant::now();
        let mut ease = WheelEase::default();
        assert_eq!(ease.add(notch(-60.), start, AT, VIEW), Some(1));
        assert_eq!(
            ease.add(notch(-60.), start, AT, VIEW),
            None,
            "a second notch joins the first"
        );
        let mut total = px(0.);
        let mut steps = Vec::new();
        for frame in 1..=40 {
            let step = ease.step(start + Duration::from_millis(frame * 8));
            total += step.y;
            steps.push(step.y);
            if ease.last.is_none() {
                break;
            }
        }
        // Single-precision steps may round by a few millionths of a pixel (LS-R1-009).
        assert!((total - px(-120.)).abs() < px(0.01), "{total:?}");
        assert!(steps.len() > 8 && steps.len() <= 30, "spread over frames: {steps:?}");
        let (head, last) = steps.split_at(steps.len() - 1);
        assert!(head.windows(2).all(|w| w[0].abs() >= w[1].abs()), "ease-out: {steps:?}");
        assert!(last[0].abs() <= px(1.5));
        assert!(ease.last.is_none() && ease.pending == point(px(0.), px(0.)));
    }

    /// LS-R1-004: after two quick notches down, the first notch up turns the list at once.
    #[test]
    fn a_reversed_notch_replaces_the_backlog() {
        let start = Instant::now();
        let mut ease = WheelEase::default();
        ease.add(notch(-60.), start, AT, VIEW);
        ease.add(notch(-60.), start, AT, VIEW);
        let first = ease.step(start + Duration::from_millis(8));
        assert!(first.y < px(0.));
        assert_eq!(ease.add(notch(60.), start, AT, VIEW), None, "same chain");
        assert_eq!(ease.pending, notch(60.));
        assert!(ease.step(start + Duration::from_millis(16)).y > px(0.));
        // A notch in the backlog's own direction still accumulates.
        ease.add(notch(60.), start, AT, VIEW);
        assert!(ease.pending.y > px(60.));
    }

    /// LS-R1-004: a scroller moved by anything else (keyboard reveal, scrollbar, page reset)
    /// drops the queued distance; the next notch starts a new chain from the new position.
    #[test]
    fn an_explicit_scroll_cancels_the_backlog() {
        let start = Instant::now();
        let mut ease = WheelEase::default();
        assert_eq!(ease.add(notch(-60.), start, AT, VIEW), Some(1));
        ease.step(start + Duration::from_millis(8));
        ease.mark = notch(-10.);
        let moved = notch(-500.);
        assert_eq!(ease.add(notch(-60.), start, moved, VIEW), Some(2), "a new chain");
        assert_eq!(ease.pending, notch(-60.), "only the new notch is pending");
        assert_eq!(ease.mark, moved);
        // Explicit setters cancel directly; the old chain's queued frame then does nothing.
        ease.cancel();
        assert!(ease.last.is_none() && ease.pending == Point::default());
        assert_eq!(ease.add(notch(60.), start, moved, VIEW), Some(3));
    }

    /// LS-R2-001: a 375 ms stall with notches queued during it resumes the ease, bounded per
    /// frame, instead of applying the whole backlog in one step; nothing is lost.
    #[test]
    fn a_long_gap_resumes_the_ease_instead_of_jumping() {
        let start = Instant::now();
        let mut ease = WheelEase::default();
        ease.add(notch(-60.), start, AT, VIEW);
        let mut total = ease.step(start + Duration::from_millis(8)).y;
        // The frame stalls; 20 more notches arrive meanwhile and must not touch the clock.
        for i in 1..=20 {
            assert_eq!(
                ease.add(notch(-60.), start + Duration::from_millis(8 + i * 18), AT, VIEW),
                None
            );
        }
        let queued = -1260. - f32::from(total);
        let mut steps = Vec::new();
        let mut now = start + Duration::from_millis(383);
        for _ in 0..200 {
            let step = ease.step(now);
            total += step.y;
            steps.push(f32::from(step.y));
            if ease.last.is_none() {
                break;
            }
            now += Duration::from_millis(16);
        }
        assert!(ease.last.is_none(), "settles: {steps:?}");
        assert!((total - px(-1260.)).abs() < px(0.01), "{total:?}");
        assert!(
            steps.iter().all(|s| s.abs() <= MAX_STEP),
            "bounded per frame: {steps:?}"
        );
        assert!(steps[0].abs() < queued.abs() / 2., "first step after the gap: {steps:?}");
        assert!(steps.len() > 10, "spread over frames: {steps:?}");
    }

    /// Runs `ease` at 60 Hz until it settles; returns the steps (at most `limit` frames).
    fn drain(ease: &mut WheelEase, start: Instant, limit: usize) -> Vec<f32> {
        let mut steps = Vec::new();
        for frame in 1..=limit as u64 {
            steps.push(f32::from(ease.step(start + Duration::from_millis(frame * 16)).y));
            if ease.last.is_none() {
                break;
            }
        }
        steps
    }

    /// LS-R3-007: with Windows set to scroll one screen at a time, a notch is one viewport page,
    /// eased and settled like any other notch.
    #[test]
    fn a_page_notch_scrolls_one_viewport() {
        let page = ScrollDelta::Pages(point(0., -1.)).pixel_delta_in(px(20.), VIEW);
        assert_eq!(page, notch(-900.));
        let start = Instant::now();
        let mut ease = WheelEase::default();
        assert_eq!(ease.add(page, start, AT, VIEW), Some(1));
        let steps = drain(&mut ease, start, 100);
        assert!(ease.last.is_none(), "settles: {steps:?}");
        let total: f32 = steps.iter().sum();
        assert!((total + 900.).abs() < 0.01, "{total}");
        assert!(steps.iter().all(|s| s.abs() <= MAX_STEP), "{steps:?}");
    }

    /// LS-R3-007: the old reading of the `WHEEL_PAGESCROLL` sentinel (`UINT_MAX` lines × 20 px,
    /// 8.6e10 px) and non-finite input queue at most a few viewports, which drain completely:
    /// subtracting a capped step always shrinks the backlog.
    #[test]
    fn an_oversized_notch_is_bounded_and_drains() {
        let sentinel = ScrollDelta::Lines(point(0., -(u32::MAX as f32))).pixel_delta(px(20.));
        let start = Instant::now();
        let mut ease = WheelEase::default();
        ease.add(sentinel, start, AT, VIEW);
        let limit = 900. * MAX_BACKLOG_VIEWPORTS;
        assert_eq!(ease.pending, notch(-limit));
        ease.add(notch(f32::NEG_INFINITY), start, AT, VIEW);
        ease.add(notch(f32::NAN), start, AT, VIEW);
        assert_eq!(ease.pending, notch(-limit), "non-finite deltas add nothing");
        let steps = drain(&mut ease, start, 200);
        assert!(ease.last.is_none(), "settles: {} steps", steps.len());
        assert!(steps.len() < 60, "bounded run: {} steps", steps.len());
        let total: f32 = steps.iter().sum();
        assert!((total + limit).abs() < 0.01, "{total}");
        // A tiny viewport still allows two full steps.
        let mut ease = WheelEase::default();
        ease.add(sentinel, start, AT, Size::default());
        assert_eq!(ease.pending, notch(-2. * MAX_STEP));
    }
}
