//! LS-R2-003: explicit scroll requests cancel eased wheel distance even when they resolve to
//! the current offset, and List tail re-engagement or scrollbar take-over drop it too.
use gpui_kit::{
    Context, FollowMode, InteractiveElement as _, IntoElement, ListAlignment, ListOffset,
    ListState, ParentElement as _, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, TestAppContext, VisualTestContext, Window, div,
    list, point, px, size,
};

const ROWS: usize = 50;
const ROW: f32 = 50.;

fn notch(cx: &mut VisualTestContext, lines: f32) {
    cx.simulate_event(ScrollEvent {
        position: point(px(50.), px(100.)),
        delta: ScrollDelta::Lines(point(0., lines)),
        ..Default::default()
    });
}

/// Runs enough frames for any pending ease to settle. The ease reads the real clock, and the
/// test window serves a next-frame callback only every few simulated frames.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..80 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        redraw(cx);
    }
}

fn redraw(cx: &mut VisualTestContext) {
    cx.simulate_frame();
    cx.run_until_parked();
}

struct Rows(ScrollHandle);

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("rows")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.0)
            .children((0..ROWS).map(|i| div().id(i).h(px(ROW)).w_full()))
    }
}

#[gpui_kit::test]
fn same_offset_div_reveal_cancels_the_wheel(cx: &mut TestAppContext) {
    let handle = ScrollHandle::new();
    let view_handle = handle.clone();
    let (_, cx) = cx.add_window_view(|_, _| Rows(view_handle));
    cx.simulate_resize(size(px(100.), px(200.)));
    redraw(cx);
    notch(cx, -3.);
    settle(cx);
    let eased = handle.offset();
    assert!(
        eased.y < px(-40.),
        "control: a notch eases down ({eased:?})"
    );

    // A reveal that resolves to where the scroller already is still owns it.
    notch(cx, -3.);
    handle.set_offset(eased);
    settle(cx);
    assert_eq!(handle.offset(), eased);

    // So does a reveal of an already visible child.
    notch(cx, -3.);
    handle.scroll_to_item(2);
    settle(cx);
    assert_eq!(handle.offset(), eased);
}

struct Feed(ListState);

impl Render for Feed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        list(self.0.clone(), |_, _, _| {
            div().h(px(ROW)).w_full().into_any_element()
        })
        .size_full()
    }
}

#[gpui_kit::test]
fn list_tail_follow_and_scrollbar_take_over_cancel_the_wheel(cx: &mut TestAppContext) {
    let state = ListState::new(ROWS, ListAlignment::Top, px(0.)).measure_all();
    let view_state = state.clone();
    let (_, cx) = cx.add_window_view(|_, _| Feed(view_state));
    cx.simulate_resize(size(px(100.), px(200.)));
    redraw(cx);
    state.scroll_to(ListOffset {
        item_ix: 20,
        offset_in_item: px(0.),
    });
    redraw(cx);
    notch(cx, 3.);
    settle(cx);
    let eased = state.logical_scroll_top();
    assert!(
        eased.item_ix == 18 && (eased.offset_in_item - px(40.)).abs() < px(0.01),
        "control: a 60 px notch eases up ({eased:?})"
    );

    // Re-engaging the tail moves to the end; queued upward distance must not pull it away.
    notch(cx, 3.);
    state.set_follow_mode(FollowMode::Tail);
    settle(cx);
    let tail = state.logical_scroll_top();
    assert_eq!(tail.item_ix, ROWS, "still anchored at the tail ({tail:?})");
    assert_eq!(tail.offset_in_item, px(0.));

    // The scrollbar takes the list over from the wheel as soon as the drag starts.
    state.set_follow_mode(FollowMode::Normal);
    state.scroll_to(ListOffset {
        item_ix: 20,
        offset_in_item: px(0.),
    });
    redraw(cx);
    notch(cx, 3.);
    state.scrollbar_drag_started();
    settle(cx);
    state.scrollbar_drag_ended();
    let held = state.logical_scroll_top();
    assert_eq!((held.item_ix, held.offset_in_item), (20, px(0.)));
}

/// LS-R3-007: with Windows set to one screen per notch, a notch scrolls one viewport, eased,
/// on both a div scroller and a List, instead of a near-unbounded line distance.
#[gpui_kit::test]
fn a_page_notch_scrolls_one_viewport(cx: &mut TestAppContext) {
    let page = |cx: &mut VisualTestContext| {
        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Pages(point(0., -1.)),
            ..Default::default()
        })
    };
    let handle = ScrollHandle::new();
    let view_handle = handle.clone();
    let (_, window) = cx.add_window_view(|_, _| Rows(view_handle));
    window.simulate_resize(size(px(100.), px(200.)));
    redraw(window);
    page(window);
    settle(window);
    assert!(
        (handle.offset().y + px(200.)).abs() < px(0.01),
        "{:?}",
        handle.offset()
    );

    let state = ListState::new(ROWS, ListAlignment::Top, px(0.)).measure_all();
    let view_state = state.clone();
    let (_, window) = cx.add_window_view(|_, _| Feed(view_state));
    window.simulate_resize(size(px(100.), px(200.)));
    redraw(window);
    page(window);
    settle(window);
    let top = state.logical_scroll_top();
    assert!(
        (px(top.item_ix as f32 * ROW) + top.offset_in_item - px(200.)).abs() < px(0.01),
        "one 200 px page ({top:?})"
    );
}
