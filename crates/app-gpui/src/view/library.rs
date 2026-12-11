use super::*;
use gpui_kit::component::Icon;

pub(super) const GAP: f32 = 24.;
// Keep focus and the scroll anchor when the provider supplies the Liked songs card.
pub(super) const LIKED_KEY: &str = "playlist:LM";

impl Item {
    pub(super) fn card_command(&self, generation: u64) -> Option<UiCommand> {
        match self.target {
            Some((row, card)) => Some(UiCommand::Activate {
                generation,
                row,
                card,
            }),
            None if self.library_icon == Some(IconName::Heart) => {
                Some(UiCommand::Chip(LibraryTab::Liked.index(), generation))
            }
            None => None,
        }
    }
}

impl View {
    pub(super) fn is_library(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PageKind::Library(_)))
    }

    pub(super) fn focus_filter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_library() {
            self.library_tools_open = true;
            cx.notify();
        }
        self.filter_input.focus_handle(cx).focus(w, cx);
    }

    pub(super) fn library_header(&self, cx: &mut Context<Self>) -> Div {
        let t = &self.tokens;
        let page = self.page.as_ref().unwrap();
        let generation = page.generation;
        let failed = self.failed.is_some();
        let mut heading = div().flex().items_center().gap_2().child(
            div()
                .id("page-heading")
                .role(Role::Heading)
                .aria_label("Library")
                .aria_value("Library")
                .flex_1()
                .font_family("Segoe UI Variable Display")
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(t.title))
                .child("Library"),
        );
        if !self.filter.label.is_empty() || self.organisation.visible {
            let expanded = self.library_tools_open;
            let entity = cx.entity().downgrade();
            let toggle = IconButton::element(
                "library-tools",
                IconName::SlidersHorizontal,
                "Library filters and tools",
            )
            .size(px(40.))
            .selected(expanded)
            .on_click(cx.listener(move |s, _, _, cx| {
                s.library_tools_open = !expanded;
                cx.notify();
            }));
            heading = heading.child(crate::components::disclosure(
                toggle,
                expanded,
                move |open, _, cx| {
                    let _ = entity.update(cx, |s, cx| {
                        s.library_tools_open = open;
                        cx.notify();
                    });
                },
            ));
        }
        let mut tabs = div().flex().flex_wrap().gap(px(t.spacing[1]));
        for (i, label) in page.chips.iter().enumerate() {
            let active = page.chip_index == i;
            let focus = t.focus;
            let caption = match LibraryTab::from_index(i) {
                Some(LibraryTab::Liked) => "Liked",
                Some(LibraryTab::Smart) => "Smart",
                _ => label,
            };
            tabs = tabs.child(
                gpui_kit::base::Button::new(("page-chip", i))
                    .accessibility_label(label.clone())
                    .aria_toggled(if active {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .disabled(failed)
                    .min_h(px(40.))
                    .rounded_full()
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(move |s| s.border_color(focus))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .min_h(px(t.control))
                            .px(px(t.spacing[3]))
                            .rounded_full()
                            .bg(if active { t.text } else { t.elevated })
                            .text_color(if active { t.background } else { t.text })
                            .text_size(px(t.body * 13. / 14.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(caption.to_owned()),
                    )
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.send(UiCommand::Chip(i, generation), cx)),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(t.spacing[3]))
            .pb(px(GAP))
            .child(heading)
            .child(tabs)
    }
}

pub(super) fn card_height(width: f32, t: &Tokens) -> f32 {
    width + 10. + (t.body * 1.4).ceil() + (t.caption * 1.4).ceil()
}

pub(super) fn card(
    item: &Item,
    image: Option<Arc<RenderImage>>,
    t: &Tokens,
) -> gpui_kit::base::Button {
    let art_size = (t.card - 4.).max(1.);
    let cover = div()
        .size(px(art_size))
        .rounded(px(16.))
        .overflow_hidden()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(t.elevated)
        .when_some(item.library_icon, |d, icon| {
            d.child(
                Icon::new(icon)
                    .size(px(40f32.min(art_size)))
                    .text_color(t.accent),
            )
        })
        .when_some(image, |d, img_data| {
            d.child(
                img(img_data)
                    .size_full()
                    .rounded(px(16.))
                    .object_fit(ObjectFit::Cover),
            )
        });
    let (focus, hover) = (t.focus, t.hover);
    gpui_kit::base::Button::new(SharedString::from(format!("album:{}", item.id)))
        .accessibility_label(format!("{}  {}", item.label, item.subtitle))
        .w(px(t.card))
        .h(px(card_height(t.card, t)))
        .flex_col()
        .gap(px(10.))
        .rounded(px(16.))
        .border_2()
        .border_color(transparent_black())
        .hover(move |d| d.bg(hover))
        .focus_visible(move |d| d.border_color(focus))
        .child(cover)
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(t.body))
                        .line_height(relative(1.4))
                        .font_weight(FontWeight::MEDIUM)
                        .child(item.label.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(t.caption))
                        .line_height(relative(1.4))
                        .text_color(t.secondary)
                        .child(item.subtitle.clone()),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{
        regressions::{full_key, setup},
        search_actions::tests::page,
    };
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    use ytm_app_runtime::vm::{organisation, rows::RowKind};

    fn playlists() -> PageView {
        let mut p = page(1, 17, &[]);
        p.kind = PageKind::Library(LibraryTab::Playlists);
        p.chips = LibraryTab::ALL.map(|t| t.label().to_owned()).into();
        let card =
            |id: &str, kind| organisation::card(id.into(), id.into(), String::new(), None, kind);
        p.rows = vec![
            FlatRow::Title {
                section: 0,
                text: "Folders".into(),
                more: false,
            },
            FlatRow::Cards {
                section: 1,
                cards: vec![card("Focus", RowKind::Folder)],
            },
            FlatRow::Title {
                section: 2,
                text: "Playlists".into(),
                more: false,
            },
            FlatRow::Cards {
                section: 3,
                cards: (0..8)
                    .map(|i| card(&format!("PL{i}"), RowKind::Playlist))
                    .collect(),
            },
        ];
        p
    }

    #[gpui_kit::test]
    fn library_reflows_and_activates_original_model_targets(cx: &mut TestAppContext) {
        let (v, cx, commands, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.signed_in = true;
                s.apply(
                    UiUpdate::Filter(ytm_app_runtime::vm::filter::View {
                        label: "Filter playlists",
                        visit: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                s.apply(UiUpdate::Page(playlists()), cx);
            })
        });
        for (width, columns) in [(1280., 5), (900., 3)] {
            cx.simulate_resize(size(px(width), px(820.)));
            cx.update(|w, cx| {
                let s = v.read(cx);
                assert_eq!(s.card_columns, columns);
                let first = s.card_bounds.borrow()[&0];
                let second = s.card_bounds.borrow()[&1];
                let next = s.card_bounds.borrow()[&columns];
                assert_eq!(first.top(), second.top());
                assert!(second.left() - first.right() >= px(24.));
                assert!(next.top() - first.bottom() >= px(24.));
                for (i, tab) in LibraryTab::ALL.iter().enumerate() {
                    let node = find(w, &[], &("page-chip", i).into()).unwrap();
                    assert_eq!(node.label(), Some(tab.label()));
                    assert!(node.bounds().size.height >= px(40.));
                }
            });
        }
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.card_selected = 0;
                s.card_focus.focus(w, cx);
            })
        });
        while commands.pop().is_some() {}
        full_key(cx, "enter");
        assert_eq!(
            commands.pop(),
            Some(UiCommand::Chip(LibraryTab::Liked.index(), 17))
        );
        // Down moves one row of cards: three columns at 900 px.
        full_key(cx, "down");
        full_key(cx, "enter");
        assert_eq!(
            commands.pop(),
            Some(UiCommand::Activate {
                generation: 17,
                row: 3,
                card: Some(1)
            })
        );
        full_key(cx, "ctrl-f");
        cx.update(|w, cx| {
            let s = v.read(cx);
            assert!(s.library_tools_open && s.filter_input.focus_handle(cx).is_focused(w));
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut albums = page(2, 18, &["first", "second"]);
                albums.kind = PageKind::Library(LibraryTab::Albums);
                for entry in &mut albums.rows {
                    if let FlatRow::Row { row, .. } = entry {
                        row.kind = RowKind::Album;
                    }
                }
                s.navigation(2, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Filter(Default::default()), cx);
                s.apply(UiUpdate::Page(albums), cx);
            })
        });
        cx.update(|w, cx| assert!(v.read(cx).card_focus.is_focused(w)));
        while commands.pop().is_some() {}
        full_key(cx, "right");
        full_key(cx, "ctrl-n");
        assert_eq!(
            commands.pop(),
            Some(UiCommand::Menu {
                generation: 18,
                row: 1,
                card: None,
                action: "play-next".into()
            })
        );
    }

    #[test]
    fn library_uses_provider_likes_and_preserves_filters_and_album_targets() {
        let mut p = playlists();
        let shortcut = items(&p, false).remove(0);
        assert!(
            items(&p, true)
                .iter()
                .all(|i| i.library_icon != Some(IconName::Heart))
        );
        let FlatRow::Cards { cards, .. } = &mut p.rows[3] else {
            unreachable!()
        };
        cards[0].id = "VLLM".into();
        let cards = items(&p, false);
        let hearts: Vec<_> = cards
            .iter()
            .filter(|i| i.library_icon == Some(IconName::Heart))
            .collect();
        assert_eq!(hearts.len(), 1);
        assert_eq!(hearts[0].id, shortcut.id);
        assert_eq!(hearts[0].target, Some((3, Some(0))));
        assert_eq!(cards[0].library_icon, Some(IconName::Folder));

        let mut p = page(2, 18, &["first", "second"]);
        p.kind = PageKind::Library(LibraryTab::Albums);
        for row in &mut p.rows {
            if let FlatRow::Row { row, .. } = row {
                row.kind = RowKind::Album;
            }
        }
        let albums = items(&p, false);
        assert!(albums.iter().all(|i| i.card && i.source == 0));
        assert_eq!(albums[1].target, Some((1, None)));
    }
}
