//! Preserve the existing element's layout/interaction and add AccessKit live semantics.
use gpui_kit::*;

pub fn live<E: Element>(element: E, failure: bool) -> Live<E> {
    Live {
        element,
        live: if failure {
            accesskit::Live::Assertive
        } else {
            accesskit::Live::Polite
        },
    }
}
pub struct Live<E> {
    element: E,
    live: accesskit::Live,
}
impl<E: Element> IntoElement for Live<E> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl<E: Element> Element for Live<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;
    fn id(&self) -> Option<ElementId> {
        self.element.id()
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.element.source_location()
    }
    fn a11y_role(&self) -> Option<Role> {
        self.element.a11y_role()
    }
    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        self.element.write_a11y_info(node);
        node.set_live(self.live);
    }
    fn a11y_synthetic_children(
        &mut self,
        state: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        self.element.a11y_synthetic_children(state, builder);
    }
    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.element.request_layout(id, inspector, w, cx)
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        w: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.element.prepaint(id, inspector, bounds, state, w, cx)
    }
    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        paint: &mut Self::PrepaintState,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.element
            .paint(id, inspector, bounds, layout, paint, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn fix_round1_status_and_failure_have_explicit_live_semantics() {
        for failure in [false, true] {
            let element = live(
                div().id("status").role(Role::Status).aria_label("Loading"),
                failure,
            );
            let mut node = accesskit::Node::new(element.a11y_role().unwrap());
            element.write_a11y_info(&mut node);
            assert_eq!(
                node.live(),
                Some(if failure {
                    accesskit::Live::Assertive
                } else {
                    accesskit::Live::Polite
                })
            );
            assert_eq!(node.label(), Some("Loading"));
        }
    }
}
