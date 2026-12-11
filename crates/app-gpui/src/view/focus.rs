use super::*;

impl View {
    pub(super) fn consent_mounted(&self, w: &Window) -> bool {
        self.extensions.confirmation.is_some()
            && self.settings_category == 7
            && self
                .page
                .as_ref()
                .is_some_and(|p| p.kind == ytm_app_runtime::vm::model::PageKind::Settings)
            && self.root_focus.contains(&self.extension_consent_focus, w)
    }

    pub(super) fn reconcile_focus(&mut self, w: &Window, cx: &mut Context<Self>) {
        // The old frame still identifies the owner even if its popup entity was dropped.
        self.focus_restore = self
            .focus_scopes
            .iter()
            .find(|(scope, _)| w.focused(cx).is_none() || scope.contains_focused(w, cx))
            .map(|(_, owner)| owner.clone());
        self.focus_scopes.clear();
        if let Some(popup) = &self.popup {
            let popup = popup.read(cx);
            self.focus_scopes
                .push((popup.focus.clone(), popup.restore.clone()));
        }
        self.focus_scopes.extend([
            (self.studio_focus.clone(), self.now_focus.clone()),
            (self.now_focus.clone(), self.expand_focus.clone()),
            (
                self.settings_focus.clone(),
                self.settings_tabs[self.settings_category].clone(),
            ),
        ]);
    }

    /// P114D-R4-001: `on_focus_lost` fires only on a transition into an empty focus
    /// path. Check again after every completed frame, unless focus moved meanwhile
    /// (a user move or a synchronous menu that the next frame will mount).
    pub(super) fn enforce_mounted_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(focused) = w.focused(cx) else {
            return;
        };
        cx.defer_in(w, move |s, w, cx| {
            if w.focused(cx).as_ref() == Some(&focused) {
                s.restore_mounted_focus(w, cx);
            }
        });
    }

    pub(super) fn restore_mounted_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        // GPUI calls on_focus_lost after swapping in the completed dispatch tree.
        if self.root_focus.contains_focused(w, cx) {
            return;
        }
        let owner = self
            .focus_restore
            .iter()
            .chain([
                &self.now_focus,
                &self.settings_tabs[self.settings_category],
                &self.content_focus,
                &self.root_focus,
            ])
            .find(|owner| self.root_focus.contains(owner, w))
            .expect("the app root is always mounted");
        owner.focus(w, cx);
        cx.notify();
    }
}
