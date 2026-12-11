//! Product controls reuse Kit interaction, accessibility, input and tooltip behavior.
pub mod live;
pub mod popup;
pub mod slider;
use crate::theme::Tokens;
use gpui_kit::assets::IconName;
use gpui_kit::base::Selectable;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    component::{
        Icon, Sizable,
        button::{Button as KitButton, ButtonVariants},
    },
    *,
};
use std::sync::Arc;

pub struct Button;
impl Button {
    /// Borderless pill on a soft white fill, 13 px / 500 label (redesign r2 button kit).
    /// `.primary()` turns it into the accent action; `quiet` and `destructive` below.
    pub fn element(id: impl Into<ElementId>, name: impl Into<SharedString>) -> KitButton {
        KitButton::new(id)
            .label(name)
            .secondary()
            .rounded_full()
            .h(px(32.))
            .px(px(14.))
            .text_size(px(crate::theme::label_px()))
            .font_weight(FontWeight::MEDIUM)
    }
}
/// Track of a segmented control: soft fill, 3 px inset, fully rounded.
pub fn segmented() -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .p(px(3.))
        .gap(px(2.))
        .rounded_full()
        .bg(crate::theme::SOFT)
}
/// One segment: the selected one is a light pill with a dark label. Toggle state is exposed.
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    t: &Tokens,
) -> KitButton {
    KitButton::new(id)
        .label(label)
        .ghost()
        .toggled(selected)
        // Kit's selected path keeps the light fill under hover and focus; `toggled` is only a11y metadata.
        .selected(selected)
        .rounded_full()
        .h(px(30.))
        .px(px(14.))
        .text_size(px(t.caption))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if selected { t.background } else { t.secondary })
        .when(selected, |b| b.bg(t.text))
}
/// Visual switch (40 × 22) for a toggle button's trailing edge; the button carries the state.
pub fn switch(on: bool, t: &Tokens) -> Div {
    div()
        .w(px(40.))
        .h(px(22.))
        .flex_shrink_0()
        .rounded_full()
        .relative()
        .bg(if on { t.accent } else { t.selected })
        .child(
            div()
                .absolute()
                .top(px(3.))
                .when(on, |d| d.right(px(3.)))
                .when(!on, |d| d.left(px(3.)))
                .size(px(16.))
                .rounded_full()
                .bg(if on { t.on_accent } else { t.secondary }),
        )
}
pub struct IconButton;
impl IconButton {
    // A name is mandatory, even when the visible child is only an icon.
    pub fn element(
        id: impl Into<ElementId>,
        icon: IconName,
        name: impl Into<SharedString>,
    ) -> KitButton {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "icon buttons require an accessible name"
        );
        KitButton::new(id)
            .icon(Icon::new(icon))
            .accessibility_label(name.clone())
            .tooltip(name)
            .ghost()
    }
}
/// Lucide `heart` filled; the Kit catalog has only the outline.
pub(crate) const HEART_FILLED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5"/></svg>"#;
pub struct LikeButton;
impl LikeButton {
    /// Liked: filled heart in the accent. Not liked or unknown: muted outline. A known state is
    /// a pressed/unpressed toggle with a stable name ("Like"); unknown is a plain button with
    /// neutral wording. `pending`: the click waits on the runtime's status lookup.
    pub fn element(
        id: impl Into<SharedString>,
        known: Option<bool>,
        pending: bool,
        name: impl Into<SharedString>,
        t: &Tokens,
    ) -> KitButton {
        let id = id.into();
        let liked = known == Some(true);
        let icon = if liked {
            Icon::empty().data(HEART_FILLED).text_color(t.accent)
        } else {
            Icon::new(IconName::Heart).text_color(t.secondary)
        };
        let button = IconButton::element(id.clone(), IconName::Heart, name)
            .icon(icon)
            .loading(pending)
            // Tests find the painted state: `liked-heart:<id>` or `heart:<id>`.
            .debug_selector(move || format!("{}heart:{id}", if liked { "liked-" } else { "" }));
        match known {
            Some(liked) => button.toggled(liked),
            None => button,
        }
    }
}
/// The Like button's accessible name: stable while the state is known (the toggle state says
/// liked or not), neutral while it is not.
pub fn like_button_name(known: Option<bool>) -> &'static str {
    if known.is_some() {
        "Like"
    } else {
        popup::like_label(None)
    }
}
// Kit buttons forward interactivity but do not expose StatefulInteractiveElement.
struct AccessibleControl<E>(E);
impl<E: InteractiveElement> InteractiveElement for AccessibleControl<E> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}
impl<E: InteractiveElement> StatefulInteractiveElement for AccessibleControl<E> {}

/// Deliver UIA Invoke to the button even when a scroll panel clips its center.
pub fn accessible_click<E: InteractiveElement>(
    element: E,
    activate: impl Fn(&mut Window, &mut App) + 'static,
) -> E {
    AccessibleControl(element)
        .on_a11y_action(AccessibleAction::Click, move |_, w, cx| activate(w, cx))
        .0
}

/// A disclosure control: publishes expanded state plus UIA Expand/Collapse, as Slint's
/// accessible-expandable/expanded/action-expand do. `set` receives the requested state.
pub fn disclosure<E: InteractiveElement>(
    element: E,
    expanded: bool,
    set: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> E {
    let collapse = set.clone();
    AccessibleControl(element)
        .aria_expanded(expanded)
        .on_a11y_action(AccessibleAction::Expand, move |_, w, cx| set(true, w, cx))
        .on_a11y_action(AccessibleAction::Collapse, move |_, w, cx| {
            collapse(false, w, cx)
        })
        .0
}
pub fn artwork(image: Option<Arc<RenderImage>>, size: f32, t: &Tokens, round: bool) -> Div {
    let radius = if round { size / 2. } else { t.radius[0] };
    artwork_tile(image, size, t, radius)
}
/// Square art with its own corner radius (cover 12, row art 6).
pub fn artwork_rounded(image: Option<Arc<RenderImage>>, size: f32, t: &Tokens, radius: f32) -> Div {
    artwork_tile(image, size, t, radius)
}
fn artwork_tile(image: Option<Arc<RenderImage>>, size: f32, t: &Tokens, radius: f32) -> Div {
    div()
        .size(px(size))
        .flex_shrink_0()
        .rounded(px(radius))
        .overflow_hidden()
        .bg(t.elevated)
        .when_some(image, |d, i| {
            // A thumbnail that just arrived fades in over its placeholder; a cached one, or
            // any under reduced motion, appears at once.
            let fade = t.motion[2];
            let fresh = !fade.is_zero()
                && crate::artwork::arrived(&i).is_some_and(|at| at.elapsed() < fade);
            let id = i.id.0;
            let tile = img(i)
                .size_full()
                .rounded(px(radius))
                .object_fit(ObjectFit::Cover);
            if fresh {
                d.child(
                    tile.with_animation(("artwork-fade", id), Animation::new(fade), |e, v| {
                        e.opacity(v)
                    }),
                )
            } else {
                d.child(tile)
            }
        })
}
pub struct TrackRow;
impl TrackRow {
    #[allow(clippy::too_many_arguments)]
    pub fn element(
        id: impl Into<ElementId>,
        title: &str,
        subtitle: &str,
        duration: &str,
        image: Option<Arc<RenderImage>>,
        playing: bool,
        selected: bool,
        unavailable: bool,
        pick: bool,
        t: &Tokens,
    ) -> gpui_kit::base::Button {
        let focus = t.focus;
        let hover = t.hover;
        let pressed = t.pressed;
        gpui_kit::base::Button::new(id)
            .accessibility_label(format!("{title}  {subtitle}"))
            .aria_value(format!(
                "{duration}{}",
                if playing { "; playing" } else { "" }
            ))
            .disabled(unavailable)
            .selected(selected)
            .h(px(if pick { t.row + 8. } else { t.row }))
            .w_full()
            .px(px(t.spacing[2]))
            .gap(px(t.spacing[2]))
            .rounded(px(t.radius[1]))
            .when(pick, |b| b.rounded_full().pl(px(6.)).pr(px(10.)))
            .border_2()
            .border_color(gpui_kit::transparent_black())
            .bg(if playing || (!pick && selected) {
                t.selected
            } else {
                t.background
            })
            .text_color(if unavailable { t.disabled } else { t.text })
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .focus_visible(move |s| s.border_color(focus))
            .child(if pick {
                artwork(image, t.row - 8., t, true)
            } else {
                artwork_rounded(image, t.row - 12., t, 6.)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.body))
                            .when(pick, |d| d.font_weight(FontWeight::MEDIUM))
                            .text_color(if unavailable {
                                t.disabled
                            } else if playing {
                                t.accent_on_selected
                            } else {
                                t.text
                            })
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.caption))
                            .text_color(if unavailable { t.disabled } else { t.secondary })
                            .child(subtitle.to_string()),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(t.caption))
                    .text_color(if unavailable { t.disabled } else { t.secondary })
                    .child(duration.to_string()),
            )
    }
}
impl TrackRow {
    /// Track list row (Main artboard): # · art 32 r6 · title/artist · album · like slot ·
    /// duration, 44 px, radius 10. The like button is overlaid on its slot by the caller,
    /// because a button cannot contain another button.
    #[allow(clippy::too_many_arguments)]
    pub fn list(
        id: impl Into<ElementId>,
        number: usize,
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration: &str,
        image: Option<Arc<RenderImage>>,
        playing: bool,
        selected: bool,
        unavailable: bool,
        t: &Tokens,
    ) -> gpui_kit::base::Button {
        let (focus, hover, pressed) = (t.focus, t.hover, t.pressed);
        let muted = if unavailable { t.disabled } else { t.secondary };
        let tnum = FontFeatures(Arc::new(vec![("tnum".into(), 1)]));
        gpui_kit::base::Button::new(id)
            .accessibility_label(format!("{title}  {artist}"))
            .aria_value(format!(
                "{duration}{}",
                if playing { "; playing" } else { "" }
            ))
            .disabled(unavailable)
            .selected(selected)
            .h(px(t.row))
            .w_full()
            .pl(px(8.))
            .pr(px(20.))
            .gap(px(14.))
            .rounded(px(10.))
            .border_2()
            .border_color(transparent_black())
            .bg(if playing || selected {
                t.selected
            } else {
                transparent_black()
            })
            .text_color(if unavailable { t.disabled } else { t.text })
            .hover(move |b| b.bg(hover))
            .active(move |b| b.bg(pressed))
            .focus_visible(move |b| b.border_color(focus))
            .child(
                div()
                    .w(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_size(px(t.label))
                    .font_features(tnum.clone())
                    .text_color(if playing { t.accent_on_selected } else { muted })
                    .child(if playing {
                        Icon::new(IconName::Play)
                            .with_size(px(14.))
                            .into_any_element()
                    } else {
                        number.to_string().into_any_element()
                    }),
            )
            .child(artwork_rounded(image, 32., t, 6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.body))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if unavailable {
                                t.disabled
                            } else if playing {
                                t.accent_on_selected
                            } else {
                                t.text
                            })
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.caption))
                            .text_color(muted)
                            .child(artist.to_string()),
                    ),
            )
            .when_some(album, |b, album| {
                b.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(t.label))
                        .text_color(muted)
                        .child(album.to_string()),
                )
            })
            .child(div().w(px(40.)).flex_shrink_0())
            .child(
                div()
                    .w(px(56.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(t.caption))
                    .font_features(tnum)
                    .text_color(muted)
                    .child(duration.to_string()),
            )
    }
}
pub struct AlbumCard;
impl AlbumCard {
    pub fn height(t: &Tokens) -> f32 {
        t.card + 1.4 * (t.body + t.caption) + 12.
    }
    pub fn element(
        id: impl Into<ElementId>,
        title: &str,
        subtitle: &str,
        image: Option<Arc<RenderImage>>,
        mix: bool,
        t: &Tokens,
    ) -> gpui_kit::base::Button {
        let focus = t.focus;
        let hover = t.hover;
        let pressed = t.pressed;
        gpui_kit::base::Button::new(id)
            .accessibility_label(format!("{title}  {subtitle}"))
            .w(px(t.card))
            .h(px(Self::height(t)))
            .p_1()
            .flex_col()
            .gap_2()
            .border_2()
            .border_color(transparent_black())
            .rounded(px(t.radius[1]))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(pressed))
            .focus_visible(move |s| s.border_color(focus))
            .when(mix, |b| b.p_0().border_0().gap_0().items_start())
            .child(if mix {
                artwork_tile(image, t.card, t, 16.)
            } else {
                artwork(image, t.card - 12., t, false)
            })
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(t.body))
                    .when(mix, |d| d.mt(px(10.)).font_weight(FontWeight::MEDIUM))
                    .line_height(relative(1.4))
                    .child(title.to_string()),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(t.caption))
                    .line_height(relative(1.4))
                    .text_color(t.secondary)
                    .child(subtitle.to_string()),
            )
    }
}
#[cfg(test)]
mod tests {
    use gpui_kit::{
        AssetSource,
        assets::{AllAssets, IconName},
    };
    #[test]
    fn packaged_catalog_contains_product_icons() {
        for icon in [
            IconName::House,
            IconName::Library,
            IconName::List,
            IconName::LogIn,
            IconName::LogOut,
            IconName::SkipBack,
            IconName::SkipForward,
            IconName::Shuffle,
            IconName::Repeat,
            IconName::Repeat1,
            IconName::ListPlus,
        ] {
            assert!(AllAssets.load(icon.path().as_ref()).unwrap().is_some());
        }
    }
    /// The selected segment takes Kit's selected path, which skips the hover/active
    /// overrides, so selected+focused keeps the light fill under the focus ring.
    #[test]
    fn selected_segment_uses_kit_selected_style() {
        use gpui_kit::base::Selectable;
        let t = crate::theme::Tokens::resolve(&Default::default(), false);
        assert!(super::segment("s", "All time", true, &t).is_selected());
        assert!(!super::segment("s", "Week", false, &t).is_selected());
    }
}
