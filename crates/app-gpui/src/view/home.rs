use super::*;
use gpui_kit::base::{VirtualListScrollHandle, h_virtual_list};

pub(super) const PICK_GAP: f32 = 24.;
pub(super) const MIX_GAP: f32 = 20.;

impl View {
    pub(super) fn is_home(&self) -> bool {
        self.page.as_ref().is_some_and(|p| p.kind == PageKind::Home)
    }

    pub(super) fn track_art_size(&self) -> f32 {
        self.tokens.row - if self.is_home() { 8. } else { 12. }
    }

    pub(super) fn home_resume(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (token, seconds) = self.now.resume?;
        if self.account_blocked || self.now.playing || self.now.loading || !self.now.has_track {
            return None;
        }
        let epoch = self.account_epoch;
        let at = ytm_app_runtime::vm::rows::duration_text(Some(seconds as u32));
        let detail = format!("{} · {at}", self.now.title);
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap_3()
                .mb_4()
                .child(
                    Button::element("home-resume", "Resume last session")
                        .accessibility_label(format!(
                            "Resume last session, {} at {at}",
                            self.now.title
                        ))
                        .disabled(self.failed.is_some())
                        .flex_shrink_0()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.send(UiCommand::ResumeSession { epoch, token }, cx)
                        })),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(self.tokens.secondary)
                        .child(detail),
                ),
        )
    }

    pub(super) fn home_dj_strip(&self, cx: &mut Context<Self>) -> Option<Div> {
        let dj = self.dj.view.as_ref().filter(|v| v.on)?;
        let t = &self.tokens;
        let percent = dj::discovery_percent(dj.knobs.discovery);
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(16.))
                .px(px(20.))
                .py(px(14.))
                .mb(px(32.))
                .rounded(px(16.))
                .bg(t.surface)
                .border_1()
                .border_color(t.divider)
                .child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .size(px(48.))
                        .child(dj::discovery_gauge(percent, 19., 4., t)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            settings::text("home-dj-heading", "Smart DJ is steering")
                                .font_family("Segoe UI Variable Display")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(t.body * 16. / 14.)),
                        )
                        .child(
                            settings::text(
                                "home-discovery",
                                format!("New discoveries · {percent}%"),
                            )
                            .text_size(px(t.body * 13. / 14.))
                            .text_color(t.secondary),
                        ),
                )
                .child(
                    Button::element("home-open-dj", "Open")
                        .accessibility_label("Open Smart DJ")
                        .rounded_full()
                        .flex_shrink_0()
                        .h(px(40.))
                        .px(px(16.))
                        .disabled(self.failed.is_some())
                        .on_click(
                            cx.listener(|s, _, _, cx| s.send(UiCommand::NavKey("dj".into()), cx)),
                        ),
                ),
        )
    }

    pub(super) fn home_title_height(&self, source: usize) -> f32 {
        40_f32.max(self.tokens.section * 20. / 18. * 1.4 + 12.) + if source == 0 { 0. } else { 32. }
    }

    pub(super) fn home_shelf_title(
        &self,
        item: &Item,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let source = item.source;
        let next = self.page.as_ref().and_then(|p| p.rows.get(source + 1));
        let mixes = match next {
            Some(FlatRow::Cards { cards, .. }) if !cards.is_empty() => {
                item.label.eq_ignore_ascii_case("Your mixes")
                    || cards
                        .iter()
                        .all(|c| c.kind == ytm_app_runtime::vm::rows::RowKind::Playlist)
            }
            _ => false,
        };
        let t = &self.tokens;
        let link = |id, label| {
            Button::element((id, source), label)
                .ghost()
                .min_h(px(40.))
                .text_color(t.secondary)
                .text_size(px(t.body * 13. / 14.))
                .disabled(self.failed.is_some())
        };
        div()
            .flex()
            .w_full()
            .items_center()
            .gap_2()
            .h(px(self.home_title_height(source)))
            .when(source != 0, |d| d.pt(px(32.)))
            .child(
                div()
                    .id(SharedString::from(item.id.clone()))
                    .role(Role::Heading)
                    .aria_label(item.label.clone())
                    .flex_1()
                    .truncate()
                    .font_family("Segoe UI Variable Display")
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(t.section * 20. / 18.))
                    .child(item.label.clone()),
            )
            .when(item.more, |d| {
                d.child(
                    link("home-more", if mixes { "Open shelf" } else { "See all" })
                        .accessibility_label(format!("Open {}", item.label))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.send(UiCommand::SeeAll(source, generation), cx)
                        })),
                )
            })
            .when(mixes, |d| {
                d.child(
                    link("home-library", "See all")
                        .accessibility_label("See all in Library")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.send(UiCommand::NavKey("library".into()), cx)
                        })),
                )
            })
            .into_any_element()
    }

    pub(super) fn home_card_shelf(
        &mut self,
        entry: &browse::Entry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let first = entry.rows.start;
        let scroll = self
            .mix_scroll
            .entry(entry.id.clone())
            .or_insert_with(VirtualListScrollHandle::new);
        let size = size(px(self.card_width), px(self.card_height));
        let len = entry.rows.len();
        h_virtual_list(
            cx.entity(),
            SharedString::from(format!("mixes:{}", entry.id)),
            std::rc::Rc::new(vec![size; entry.rows.len()]),
            move |s, range, w, cx| {
                let pixels = crate::artwork::pixels(s.card_width, w.scale_factor());
                // Prefetch this shelf's next and previous screenful of cards (LS-R1-008).
                let before = range.start.saturating_sub(range.len())..range.start;
                let after = range.end..(range.end + range.len()).min(len);
                for i in after.chain(before) {
                    if let Some(key) = s.art_key(first + i, true, w) {
                        s.shelf_prefetch.push(key);
                    }
                }
                range
                    .map(|i| {
                        let index = first + i;
                        if let Some(url) = &s.cards[index].thumbnail {
                            s.wanted_artwork.push((url.clone(), pixels));
                        }
                        s.render_card(index, w, cx)
                    })
                    .collect()
            },
        )
        .track_scroll(scroll)
        .gap_x(px(MIX_GAP))
        .w_full()
        .h(px(self.card_height))
        .into_any_element()
    }

    /// Keep the visual column when moving between rows of picks or between card shelves.
    pub(super) fn home_vertical_neighbor(
        &self,
        selected: usize,
        cards: bool,
        down: bool,
    ) -> Option<usize> {
        let selectable = |e: &&browse::Entry| {
            e.cards == cards && (cards || self.items[e.rows.start].target.is_some())
        };
        let band = self
            .layout
            .iter()
            .position(|e| e.cards == cards && e.rows.contains(&selected))?;
        let next = if down {
            self.layout[band + 1..].iter().find(selectable)
        } else {
            self.layout[..band].iter().rev().find(selectable)
        }?;
        Some(next.rows.start + (selected - self.layout[band].rows.start).min(next.rows.len() - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        regressions::setup,
        settings::tests::{click, page},
    };
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;

    #[gpui_kit::test]
    fn home_resume_uses_only_the_restored_session_and_saved_time(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, PageKind::Home)), cx);
                s.now.has_track = true;
                s.now.title = "Fixture".into();
                s.now.position = 2.;
                s.now.resume = Some((11, 92.));
                cx.notify();
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                find(w, &[], &"home-resume".into()).unwrap().label(),
                Some("Resume last session, Fixture at 1:32")
            );
        });
        click(cx, "home-resume");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::ResumeSession {
                epoch: 0,
                token: 11
            })
        );
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.now.playing = true;
                cx.notify();
            })
        });
        cx.update(|w, _| assert!(find(w, &[], &"home-resume".into()).is_none()));
    }
}
