//! P11.6e regressions for the tracked interaction limits.
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, TestAppContext, Window, div, px,
};
use std::{cell::Cell, rc::Rc};

/// A button whose centre is clipped by its scrolling parent, like a settings row at
/// the viewport edge (P115D-OBS-001) or a clipped category tab (P115D-R1-005).
struct Clipped(Rc<Cell<u32>>);
impl Render for Clipped {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.0.clone();
        div().size_full().child(
            div()
                .id("clip")
                .h(px(100.))
                .w(px(200.))
                .overflow_hidden()
                .child(div().h(px(80.)).flex_shrink_0())
                .child(
                    div()
                        .id("clipped-button")
                        .role(accesskit::Role::Button)
                        .aria_label("Clipped")
                        .h(px(60.))
                        .w(px(200.))
                        .flex_shrink_0()
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                ),
        )
    }
}

fn node_id(json: &str, element: &str) -> Option<u64> {
    fn walk(v: &serde_json::Value, element: &str) -> Option<u64> {
        match v {
            serde_json::Value::Object(map) => {
                if map
                    .get("element_id")
                    .and_then(|e| e.as_str())
                    .is_some_and(|e| e.contains(element))
                {
                    return map.get("accesskit_id")?.as_str()?.parse().ok();
                }
                map.values().find_map(|v| walk(v, element))
            }
            serde_json::Value::Array(items) => items.iter().find_map(|v| walk(v, element)),
            _ => None,
        }
    }
    walk(&serde_json::from_str(json).ok()?, element)
}

#[gpui_kit::test]
fn p116e_uia_click_reaches_a_control_with_a_clipped_centre(cx: &mut TestAppContext) {
    let clicks = Rc::new(Cell::new(0));
    let (_view, cx) = cx.add_window_view({
        let clicks = clicks.clone();
        |_, _| Clipped(clicks)
    });
    cx.update(|w, cx| {
        w.simulate_a11y_activation();
        w.draw(cx).clear(cx);
    });
    let node = cx.update(|w, _| {
        let json = w.debug_a11y_tree_json().expect("accessibility tree");
        node_id(&json, "clipped-button").expect("clipped button node")
    });
    cx.update(|w, cx| {
        w.simulate_a11y_action(
            accesskit::ActionRequest {
                action: accesskit::Action::Click,
                target_tree: accesskit::TreeId::ROOT,
                target_node: accesskit::NodeId(node),
                data: None,
            },
            cx,
        )
    });
    assert_eq!(
        clicks.get(),
        1,
        "UIA Invoke/Toggle must reach the visible part of a clipped control"
    );
}
