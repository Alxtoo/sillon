use super::*;
use crate::components::live::live;
use ytm_app_runtime::vm::pages::HeaderAction;

/// How long a newly opened page's first rows may wait, hidden, for their artwork.
const STAGE_DEADLINE: std::time::Duration = std::time::Duration::from_millis(120);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub id: String,
    pub members: Vec<String>,
    pub rows: std::ops::Range<usize>,
    pub cards: bool,
    pub columns: usize,
}
#[derive(Clone, Default)]
pub(super) struct Bookmark {
    settings: Option<(usize, Point<Pixels>)>,
    mix_scroll: std::collections::HashMap<String, gpui_kit::base::VirtualListScrollHandle>,
    focus_cards: bool,
    selected: Option<identity::Position>,
    card: Option<identity::Position>,
    anchor: Option<identity::Position>,
    offset: Pixels,
}
impl View {
    pub(crate) fn navigation(
        &mut self,
        visit: u64,
        movement: ytm_app_runtime::vm::ports::Navigation,
    ) {
        self.history_move = Some((visit, movement));
    }
    pub(super) fn visit_history(&mut self, visit: u64) {
        use ytm_app_runtime::vm::ports::Navigation;
        let movement = self
            .history_move
            .take()
            .filter(|(v, _)| *v == visit)
            .map(|(_, m)| m);
        if self.page.is_none() {
            return;
        }
        if self.filter_transition && movement.is_none() {
            self.filter_transition = false;
            if self.filter_restore {
                self.restore = self.filter_bookmark.take();
                self.filter_restore = false;
            }
            return;
        }
        // Visits also change for filters; only runtime navigation changes history.
        let Some(movement) = movement else {
            return;
        };
        self.filter_bookmark = None;
        let current = self.bookmark();
        self.restore = match movement {
            Navigation::Back => {
                self.history_forward.push(current);
                self.history_back.pop()
            }
            Navigation::Forward => {
                self.history_back.push(current);
                self.history_forward.pop()
            }
            Navigation::Replace => None,
            Navigation::Push => {
                self.history_back.push(current);
                self.history_forward.clear();
                None
            }
        };
        if self.history_back.len() > 50 {
            self.history_back.remove(0);
        }
        if self.history_forward.len() > 50 {
            self.history_forward.remove(0);
        }
        self.popup = None;
        self.focus_cards = false;
    }
    pub(super) fn bookmark(&self) -> Bookmark {
        let top = self.scroll.logical_scroll_top();
        self.restore.clone().unwrap_or_else(|| Bookmark {
            mix_scroll: self.mix_scroll.clone(),
            settings: self
                .page
                .as_ref()
                .filter(|p| p.kind == ytm_app_runtime::vm::model::PageKind::Settings)
                .map(|_| (self.settings_category, self.settings_scroll.offset())),
            focus_cards: self.focus_cards,
            selected: identity::Position::capture(&self.items, self.selected),
            card: identity::Position::capture(&self.cards, self.card_selected),
            anchor: self.layout.get(top.item_ix).and_then(|entry| {
                identity::Position::capture(
                    if entry.cards {
                        &self.cards
                    } else {
                        &self.items
                    },
                    entry.rows.start,
                )
            }),
            offset: top.offset_in_item,
        })
    }
    pub(super) fn restore_bookmark(&mut self) {
        let Some(saved) = self.restore.take() else {
            return;
        };
        self.focus_cards = saved.focus_cards;
        if self.is_home() {
            self.mix_scroll = saved.mix_scroll;
        }
        self.pending_focus = true;
        if let Some((category, offset)) = saved.settings {
            self.settings_category = category;
            self.settings_scroll.set_offset(offset);
        }
        self.selected = saved
            .selected
            .as_ref()
            .and_then(|position| position.resolve(&self.items))
            .unwrap_or(usize::MAX);
        self.card_selected = saved
            .card
            .as_ref()
            .and_then(|position| position.resolve(&self.cards))
            .unwrap_or(usize::MAX);
        let anchor = saved.anchor.as_ref().and_then(|position| {
            let items = if position.cards {
                &self.cards
            } else {
                &self.items
            };
            position.resolve(items).map(|index| &items[index].id)
        });
        if let Some(i) =
            anchor.and_then(|id| self.layout.iter().position(|e| e.members.contains(id)))
        {
            self.scroll.scroll_to(ListOffset {
                item_ix: i,
                offset_in_item: saved.offset,
            });
        } else {
            self.scroll.scroll_to(ListOffset::default());
        }
    }
    pub(crate) fn pagination_progress(
        &mut self,
        generation: u64,
        loading: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .page
            .as_ref()
            .is_some_and(|p| p.generation == generation)
            && self.failed.is_none()
        {
            self.loading_more = loading;
            cx.notify();
        }
    }
    pub(super) fn rebuild_layout(&mut self, same_visit: bool) {
        let top = self.scroll.logical_scroll_top();
        let anchor = self.layout.get(top.item_ix).map(|e| e.id.clone());
        let home = self.is_home();
        let mut entries = Vec::new();
        for (items, cards) in [(&self.items, false), (&self.cards, true)] {
            let mut first = 0;
            for shelf in items.chunk_by(|a, b| {
                if cards {
                    a.source == b.source
                } else {
                    home && a.track && b.track && a.section == b.section && a.source + 1 == b.source
                }
            }) {
                let columns = match (cards, home) {
                    (true, true) => shelf.len(),
                    (true, false) => self.card_columns.max(1),
                    (false, true) => self.pick_columns.min(shelf.len()),
                    (false, false) => 1,
                };
                for band in shelf.chunks(columns) {
                    entries.push((
                        band[0].source,
                        Entry {
                            id: band[0].id.clone(),
                            members: band.iter().map(|i| i.id.clone()).collect(),
                            rows: first..first + band.len(),
                            cards,
                            columns,
                        },
                    ));
                    first += band.len();
                }
            }
        }
        entries.sort_by_key(|(source, _)| *source);
        let next: Vec<_> = entries.into_iter().map(|(_, e)| e).collect();
        self.mix_scroll
            .retain(|id, _| home && same_visit && next.iter().any(|e| e.cards && &e.id == id));
        if !same_visit {
            self.scroll.reset(next.len());
        } else if self.layout != next {
            // Preserve measured prefix and the native fractional offset on appends.
            let prefix = self
                .layout
                .iter()
                .zip(&next)
                .take_while(|(a, b)| a == b)
                .count();
            self.scroll
                .splice(prefix..self.layout.len(), next.len() - prefix);
            let index = anchor
                .and_then(|id| next.iter().position(|e| e.members.contains(&id)))
                .unwrap_or(top.item_ix.min(next.len().saturating_sub(1)));
            self.scroll.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: top.offset_in_item,
            });
        }
        self.scroll
            .clone()
            .with_uniform_item_height(px(self.tokens.row));
        self.layout = next;
    }
    pub(super) fn page_width(&self, w: &Window) -> f32 {
        f32::from(w.viewport_size().width)
            - super::now_playing_column::column_width(w)
            - {
                let (left, right, _) = super::now_playing_column::page_inset(w);
                left + right
            }
            - if self.queue_open {
                super::queue::WIDTH
            } else {
                0.
            }
    }
    fn header_art_size(&self, w: &Window) -> f32 {
        if self.page_width(w) < 560. { 56. } else { 144. }
    }
    pub(super) fn prepare_browse(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let width = self.page_width(w);
        let pick_columns = ((width + home::PICK_GAP) / (260. + home::PICK_GAP))
            .floor()
            .max(1.) as usize;
        let previous_height = self.card_height;
        let columns = if self.is_library() {
            let gap = library::GAP;
            let minimum = self.tokens.card + 8.;
            let columns = ((width + gap) / (minimum + gap)).floor().max(1.) as usize;
            let columns = columns.min(self.cards.len().max(1));
            self.card_width = ((width - gap * (columns - 1) as f32) / columns as f32).max(1.);
            self.card_height = library::card_height(self.card_width, &self.tokens) + gap;
            columns
        } else {
            let width = width - 24.;
            let columns = (width / self.tokens.card).floor().max(1.) as usize;
            self.card_width = if self.is_home() {
                self.tokens.card + 8.
            } else {
                ((width - 8. * (columns - 1) as f32) / columns as f32)
                    .min(self.tokens.card)
                    .max(80.)
            };
            self.card_height = AlbumCard::height(&self.tokens) + 8.;
            columns
        };
        if columns != self.card_columns || pick_columns != self.pick_columns {
            self.card_columns = columns;
            self.pick_columns = pick_columns;
            self.rebuild_layout(true);
            self.scroll.remeasure();
        } else if previous_height != self.card_height {
            self.scroll.remeasure();
        }
        // Also supports fixture-built views; production updates rebuild before rendering.
        if self.page.is_none() {
            self.rebuild_layout(true);
        }
        if self.pending_focus
            && !self.filter.label.is_empty()
            && self.filter_input.focus_handle(cx).is_focused(w)
        {
            self.pending_focus = false;
        }
        if self.pending_focus {
            let library_grid = self.page.as_ref().is_some_and(|p| {
                matches!(
                    p.kind,
                    PageKind::Library(
                        LibraryTab::Playlists
                            | LibraryTab::Albums
                            | LibraryTab::Artists
                            | LibraryTab::Smart
                    )
                )
            });
            if self
                .page
                .as_ref()
                .is_some_and(|p| p.kind == ytm_app_runtime::vm::model::PageKind::Settings)
            {
                self.settings_tabs[self.settings_category]
                    .clone()
                    .focus(w, cx);
            } else if library_grid || self.focus_cards && !self.cards.is_empty() {
                self.card_focus.clone().focus(w, cx);
            } else {
                self.content_focus.clone().focus(w, cx);
            }
            self.pending_focus = false;
        }
        if self.card_focus.is_focused(w) {
            self.focus_cards = true;
        }
        if self.content_focus.is_focused(w) {
            self.focus_cards = false;
        }
        self.wanted_artwork.clear();
        self.shelf_prefetch.clear();
        // Collect browse and queue interests after layout, once per frame.
        let entity = cx.entity().downgrade();
        Window::defer(w, cx, move |w, cx| {
            let _ = entity.update(cx, |s, cx| {
                let mut wanted = Vec::new();
                for (url, size) in [
                    (s.now.thumbnail.as_ref(), super::now_playing_column::COVER),
                    (s.queue.first().and_then(|row| row.thumbnail.as_ref()), 40.),
                ] {
                    if let Some(url) = url {
                        wanted.push((url.clone(), crate::artwork::pixels(size, w.scale_factor())));
                    }
                }
                wanted.extend(
                    s.wanted_artwork
                        .iter()
                        .filter(|(_, size)| *size != 0)
                        .cloned(),
                );
                // Prefetch a screenful above and below, after the painted rows in priority.
                for (range, cards) in [(s.visible.clone(), false), (s.card_visible.clone(), true)] {
                    let len = if cards { s.cards.len() } else { s.items.len() };
                    let before = range.start.saturating_sub(range.len())..range.start;
                    let after = range.end..(range.end + range.len()).min(len);
                    wanted.extend(after.chain(before).filter_map(|i| s.art_key(i, cards, w)));
                }
                wanted.extend(s.shelf_prefetch.iter().cloned());
                s.artwork.retain(&wanted, w, cx);
                // Loading measurements: painted rows still showing their placeholder tile, and
                // loaded ones still fading in over it.
                let (mut missing, mut fading) = (0, 0);
                let fade = s.tokens.motion[2];
                for (url, size) in s.wanted_artwork.iter().filter(|(_, size)| *size != 0) {
                    match s.artwork.image(url, *size) {
                        None => missing += 1,
                        Some(image) => {
                            fading += usize::from(
                                crate::artwork::arrived(&image)
                                    .is_some_and(|at| at.elapsed() < fade),
                            )
                        }
                    }
                }
                tracing::debug!(
                    missing,
                    fading,
                    painted = s.wanted_artwork.len(),
                    offset = -f32::from(s.scroll.scroll_px_offset_for_scrollbar().y),
                    staged = s.staged.is_some(),
                    "GPUI artwork placeholders"
                );
                if let Some(visit) = s.staged.as_ref().map(|(visit, _)| *visit) {
                    // The staged viewport's own artwork only; queue thumbnails share the
                    // retention budget but do not hold these rows (LS-R3-006).
                    let painted: Vec<_> = (s.visible.clone().map(|i| (i, false)))
                        .chain(s.card_visible.clone().map(|i| (i, true)))
                        .filter_map(|(i, cards)| s.art_key(i, cards, w))
                        .filter(|(_, size)| *size != 0)
                        .collect();
                    if !painted.is_empty()
                        && painted
                            .iter()
                            .all(|(url, size)| s.artwork.settled(url, *size))
                    {
                        s.reveal_staged(visit, cx);
                    }
                }
            });
        });

        self.visible = 0..0;
        self.card_visible = 0..0;
        self.row_bounds.borrow_mut().clear();
        self.card_bounds.borrow_mut().clear();
    }
    /// LS-R2-002: a newly opened page's first rows stay hidden until the artwork they paint
    /// has settled (loaded or failed) or `STAGE_DEADLINE` passes, then appear together.
    /// Continuations and later scrolling are not staged.
    pub(super) fn stage_first_rows(&mut self, visit: u64, cx: &mut Context<Self>) {
        let deadline = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STAGE_DEADLINE).await;
            let _ = this.update(cx, |s, cx| s.reveal_staged(visit, cx));
        });
        self.staged = Some((visit, deadline));
    }

    fn reveal_staged(&mut self, visit: u64, cx: &mut Context<Self>) {
        if self.staged.as_ref().is_some_and(|(v, _)| *v == visit) {
            self.staged = None;
            cx.notify();
        }
    }

    pub(super) fn reveal_selection(&mut self, cards: bool) {
        let selected = if cards {
            self.card_selected
        } else {
            self.selected
        };
        if let Some(index) = self
            .layout
            .iter()
            .position(|e| e.cards == cards && e.rows.contains(&selected))
        {
            self.scroll.scroll_to_reveal_item(index);
            if cards && self.is_home() {
                let entry = &self.layout[index];
                self.mix_scroll
                    .entry(entry.id.clone())
                    .or_insert_with(gpui_kit::base::VirtualListScrollHandle::new)
                    .scroll_to_item(selected - entry.rows.start, ScrollStrategy::Top);
            }
        }
    }
    pub(super) fn card_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.card_focus.is_focused(w) || self.staged.is_some() {
            return;
        }
        if self.card_selected == usize::MAX
            && matches!(e.keystroke.key.as_str(), "up" | "down" | "left" | "right")
        {
            self.card_selected = 0;
        }
        if e.keystroke.key == "menu" || e.keystroke.key == "f10" && e.keystroke.modifiers.shift {
            self.keyboard_page_menu(true, w, cx);
            cx.stop_propagation();
            return;
        }
        match e.keystroke.key.as_str() {
            "n" if e.keystroke.modifiers.control => {
                if let Some(page) = self
                    .page
                    .as_ref()
                    .filter(|p| p.kind == PageKind::Library(LibraryTab::Albums))
                    && let Some((row, card)) =
                        self.cards.get(self.card_selected).and_then(|i| i.target)
                {
                    self.send(
                        UiCommand::Menu {
                            generation: page.generation,
                            row,
                            card,
                            action: "play-next".into(),
                        },
                        cx,
                    );
                }
            }
            key @ ("up" | "down") if self.is_home() => {
                if let Some(next) =
                    self.home_vertical_neighbor(self.card_selected, true, key == "down")
                {
                    self.card_selected = next;
                }
            }
            "up" => self.card_selected = self.card_selected.saturating_sub(self.card_columns),
            "down" => {
                self.card_selected =
                    (self.card_selected + self.card_columns).min(self.cards.len().saturating_sub(1))
            }
            "left" => self.card_selected = self.card_selected.saturating_sub(1),
            "right" => {
                self.card_selected =
                    (self.card_selected + 1).min(self.cards.len().saturating_sub(1))
            }
            "enter" | "space" => {
                if let Some(command) = self
                    .cards
                    .get(self.card_selected)
                    .filter(|i| !i.unavailable)
                    .and_then(|i| i.card_command(self.page.as_ref().map_or(0, |p| p.generation)))
                {
                    self.send(command, cx);
                }
            }
            _ => return,
        }
        self.reveal_selection(true);
        cx.notify();
        cx.stop_propagation();
    }
    pub(super) fn request_more(&mut self, _cx: &mut Context<Self>) {
        let Some(page) = &self.page else {
            return;
        };
        let key = (page.generation, page.rows.len());
        if page.rows.is_empty() || self.pagination == Some(key) || self.failed.is_some() {
            return;
        }
        if self
            .commands
            .send(UiCommand::NearEnd(page.generation))
            .is_ok()
        {
            self.pagination = Some(key);
        }
    }
    pub(super) fn render_entry(
        &mut self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = self.layout[index].clone();
        if index + 3 >= self.layout.len() {
            self.request_more(cx);
        }
        if self.is_home() && entry.cards {
            return self.home_card_shelf(&entry, cx);
        }
        let visible = if entry.cards {
            &mut self.card_visible
        } else {
            &mut self.visible
        };
        if visible.start == visible.end {
            *visible = entry.rows.clone();
        } else {
            visible.start = visible.start.min(entry.rows.start);
            visible.end = visible.end.max(entry.rows.end);
        }
        for i in entry.rows.clone() {
            if let Some(key) = self.art_key(i, entry.cards, w) {
                self.wanted_artwork.push(key);
            }
        }
        if self.staged.is_some() {
            // LS-R3-001: while the first screen waits for its artwork (requested above), it is
            // an inert placeholder of the same height: nothing hidden can be clicked, focused or
            // reached through UI Automation.
            return div()
                .h(px(self.entry_height(&entry)))
                .w_full()
                .into_any_element();
        }
        tracing::debug!(
            start = self.visible.start,
            end = self.visible.end,
            total = self.items.len(),
            "GPUI viewport"
        );
        if entry.cards {
            self.render_card_band(entry.rows, w, cx)
        } else if self.is_home() && self.items[entry.rows.start].track {
            div()
                .w_full()
                .grid()
                .grid_cols(entry.columns as u16)
                .gap_x(px(home::PICK_GAP))
                .children(entry.rows.map(|i| self.render_track(i, w, cx)))
                .into_any_element()
        } else {
            self.render_track(entry.rows.start, w, cx)
        }
    }
    /// The explicit height every browse entry is laid out with, header decorations included.
    pub(super) fn entry_height(&self, e: &Entry) -> f32 {
        if e.cards {
            return self.card_height;
        }
        let item = &self.items[e.rows.start];
        if item.header.is_some() {
            self.page_header_height()
        } else if self.is_home() && item.track {
            self.tokens.row + 8.
        } else if self.is_home() && !item.status {
            self.home_title_height(item.source)
        } else {
            self.tokens.row
        }
    }
    /// The artwork request of row (or card) `i`, as painted.
    pub(super) fn art_key(&self, i: usize, cards: bool, w: &Window) -> Option<(String, u32)> {
        let item = if cards { &self.cards } else { &self.items }.get(i)?;
        let url = item
            .thumbnail
            .as_ref()
            .filter(|_| item.library_icon.is_none())?;
        let size = if cards {
            self.card_art_size()
        } else if item.header.is_some() {
            self.header_art_size(w)
        } else {
            self.track_art_size()
        };
        Some((url.clone(), crate::artwork::pixels(size, w.scale_factor())))
    }
    fn card_art_size(&self) -> f32 {
        if self.is_home() {
            self.card_width
        } else {
            (self.card_width - if self.is_library() { 4. } else { 12. }).max(1.)
        }
    }

    fn render_card_band(
        &mut self,
        range: std::ops::Range<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .h(px(self.card_height))
            .flex()
            .when(self.is_library(), |d| {
                d.gap(px(library::GAP)).pb(px(library::GAP))
            })
            .when(!self.is_library(), |d| d.gap_2().px_3().pb_2())
            .children(range.map(|index| self.render_card(index, w, cx)))
            .into_any_element()
    }

    pub(super) fn render_card(&self, index: usize, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut tokens = self.tokens.clone();
        tokens.card = self.card_width;
        let home = self.is_home();
        let generation = self.page.as_ref().map_or(0, |p| p.generation);
        let library = self.is_library();
        let item = &self.cards[index];
        let Some(command) = item.card_command(generation) else {
            return div();
        };
        let image = item
            .thumbnail
            .as_deref()
            .filter(|_| item.library_icon.is_none())
            .and_then(|u| {
                self.artwork.image(
                    u,
                    crate::artwork::pixels(self.card_art_size(), w.scale_factor()),
                )
            });
        let measured = self.card_bounds.clone();
        let button = if library {
            library::card(item, image, &tokens)
        } else {
            AlbumCard::element(
                SharedString::from(format!("album:{}", item.id)),
                &item.label,
                &item.subtitle,
                image,
                home,
                &tokens,
            )
        };
        let album_actions = self
            .page
            .as_ref()
            .is_some_and(|p| p.kind == PageKind::Library(LibraryTab::Albums))
            && item.has_menu;
        let show_menu = item.target.is_some() && (self.organisation.visible || album_actions);
        div()
            .relative()
            .child(
                button
                    .relative()
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                measured.borrow_mut().insert(index, bounds);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .flex_shrink_0()
                    .focusable(library)
                    .tab_stop(false)
                    .disabled(self.failed.is_some() || item.unavailable)
                    .when(item.unavailable, |b| {
                        b.aria_description(
                            "Unavailable playlist. Use its actions to remove it from this folder.",
                        )
                    })
                    .when(
                        self.card_selected == index
                            && self.card_focus.is_focused(w)
                            && w.last_input_was_keyboard(),
                        |b| {
                            if home {
                                b.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(16.))
                                        .border_2()
                                        .border_color(tokens.focus),
                                )
                            } else {
                                b.border_color(tokens.focus)
                            }
                        },
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            s.row_menu(index, true, w, cx);
                            if let Some(popup) = &s.popup {
                                popup.update(cx, |p, _| p.anchor = Some(e.position));
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.card_selected = index;
                        s.card_focus.clone().focus(w, cx);
                        s.send(command.clone(), cx);
                    })),
            )
            .when(show_menu, |d| {
                d.child(
                    IconButton::element(
                        SharedString::from(format!("card-menu:{}", item.id)),
                        IconName::Ellipsis,
                        format!("Actions for {}", item.label),
                    )
                    .when(library, |b| b.size(px(40.)))
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .tab_stop(false)
                    .disabled(self.failed.is_some())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.row_menu(index, true, w, cx);
                        cx.stop_propagation();
                    })),
                )
            })
    }
    pub(super) fn page_header_height(&self) -> f32 {
        if self.cards.is_empty()
            && self.items.iter().all(|i| i.header.is_some())
            && self
                .page
                .as_ref()
                .is_some_and(|p| p.status_kind != "loading")
            && !self.loading_more
        {
            224.
        } else {
            176.
        }
    }
    fn render_page_decoration(
        &self,
        index: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.items[index];
        let generation = self.page.as_ref().map_or(0, |p| p.generation);
        if item.stats {
            return self.render_stats(cx);
        }
        if let Some((labels, selected)) = &item.compare {
            return self.render_snapshot_compare(labels, *selected, generation, cx);
        }
        if let Some(header) = &item.header {
            let art_size = self.header_art_size(w);
            let compact = art_size == 56.;
            let empty = self.page_header_height() == 224.;
            let image = header.thumbnail.as_deref().and_then(|u| {
                self.artwork
                    .image(u, crate::artwork::pixels(art_size, w.scale_factor()))
            });
            let mut actions = div().flex().flex_wrap().gap_2();
            for (i, action) in header.actions.iter().enumerate() {
                let folder_action = matches!(
                    action,
                    HeaderAction::FolderRename
                        | HeaderAction::FolderPin
                        | HeaderAction::FolderUnpin
                        | HeaderAction::FolderDelete
                );
                let supported = matches!(
                    action,
                    HeaderAction::Play
                        | HeaderAction::Shuffle
                        | HeaderAction::Radio
                        | HeaderAction::Pin
                        | HeaderAction::Unpin
                        | HeaderAction::SnapshotHistory
                        | HeaderAction::SnapshotSave
                        | HeaderAction::SnapshotSaveNow
                        | HeaderAction::SnapshotPlay
                        | HeaderAction::SnapshotAdd
                        | HeaderAction::SnapshotExport
                        | HeaderAction::SnapshotDelete
                        | HeaderAction::SnapshotConfirmDelete
                        | HeaderAction::SnapshotCancelDelete
                        | HeaderAction::SnapshotRetry
                        | HeaderAction::SnapshotReadRetry
                        | HeaderAction::SmartNew
                        | HeaderAction::SmartEdit
                        | HeaderAction::SmartAdd
                        | HeaderAction::SmartExport
                        | HeaderAction::SmartDelete
                        | HeaderAction::SmartConfirmDelete
                        | HeaderAction::SmartCancelDelete
                        | HeaderAction::FolderRename
                        | HeaderAction::FolderPin
                        | HeaderAction::FolderUnpin
                        | HeaderAction::FolderDelete
                );
                // Mockup: Play and Shuffle are labelled pills with icons; the page tools are
                // round icon buttons named by their action.
                let tool = match action {
                    HeaderAction::Pin => Some(IconName::Pin),
                    HeaderAction::Unpin => Some(IconName::PinOff),
                    HeaderAction::SnapshotHistory => Some(IconName::Clock),
                    HeaderAction::SnapshotSave => Some(IconName::Camera),
                    _ => None,
                };
                let button = match tool {
                    Some(icon) => IconButton::element(("header-action", i), icon, action.label())
                        .size(px(32.))
                        .rounded_full()
                        .bg(crate::theme::SOFT),
                    None => Button::element(("header-action", i), action.label()).when_some(
                        match action {
                            HeaderAction::Play => Some(IconName::Play),
                            HeaderAction::Shuffle => Some(IconName::Shuffle),
                            _ => None,
                        },
                        |b, icon| b.icon(gpui_kit::component::Icon::new(icon)),
                    ),
                };
                actions = actions.child(
                    button
                        .when(*action == HeaderAction::Play, |b| b.primary())
                        .disabled(
                            !supported
                                || self.failed.is_some()
                                || (folder_action && !self.organisation.enabled),
                        )
                        .when(!supported, |b| {
                            b.tooltip("Arrives with Smart playlists (P11.5c)")
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.organisation_opener = w.focused(cx);
                            s.send(UiCommand::HeaderAction(i, generation), cx)
                        })),
                );
            }
            return div()
                .relative()
                .h(px(self.page_header_height()))
                .p_4()
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(artwork(image, art_size, &self.tokens, header.round))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .id("browse-header")
                                        .role(Role::Heading)
                                        .aria_label(header.title.clone())
                                        .aria_value(header.title.clone())
                                        .h(px(40.))
                                        .font_family("Segoe UI Variable Display")
                                        .text_size(px(if compact {
                                            self.tokens.title
                                        } else {
                                            26.
                                        }))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(header.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_color(self.tokens.secondary)
                                        .truncate()
                                        .child(header.subtitle.clone()),
                                ),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(84.))
                        .left(px(if compact { 16. } else { 176. }))
                        .right(px(16.))
                        .child(
                            div()
                                .text_color(self.tokens.secondary)
                                .text_size(px(self.tokens.caption))
                                .h(px(32.))
                                .overflow_hidden()
                                .child(header.detail.clone()),
                        )
                        .child(actions),
                )
                .when(empty, |d| {
                    d.child(live(
                        div()
                            .id("page-empty")
                            .test_support()
                            .absolute()
                            .top(px(184.))
                            .left(px(16.))
                            .role(Role::Status)
                            .aria_label("No items to show.")
                            .aria_value("No items to show.")
                            .text_color(self.tokens.secondary)
                            .child("No items to show."),
                        false,
                    ))
                })
                .into_any_element();
        }
        let source = item.source;
        if self.is_home() && !item.status {
            return self.home_shelf_title(item, generation, cx);
        }
        let failure = self
            .page
            .as_ref()
            .is_some_and(|p| p.status_kind == "failed");
        let label = div()
            .id(SharedString::from(item.id.clone()))
            .role(if item.status {
                if failure { Role::Alert } else { Role::Status }
            } else {
                Role::Heading
            })
            .aria_label(item.label.clone())
            .aria_value(item.label.clone())
            .text_size(px(self.tokens.section))
            .child(item.label.clone());
        let label = if item.status {
            live(label, failure).into_any_element()
        } else {
            label.into_any_element()
        };
        div()
            .h(px(self.tokens.row))
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .child(label)
            .when(item.more, |d| {
                d.child(
                    Button::element(SharedString::from(format!("more:{}", item.id)), "See all")
                        .disabled(self.failed.is_some())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.send(UiCommand::SeeAll(source, generation), cx)
                        })),
                )
            })
            .into_any_element()
    }
    pub(super) fn page_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div().flex().flex_col().gap_2().px_4().flex_shrink_0();
        if let Some(page) = &self.page {
            let generation = page.generation;
            if !self.is_library() {
                let mut chips = div().flex().flex_wrap().gap_2();
                for (i, label) in page.chips.iter().enumerate() {
                    chips = chips.child(
                        Button::element(("page-chip", i), label.clone())
                            .selected(page.chip_index == i)
                            .disabled(self.failed.is_some())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.send(UiCommand::Chip(i, generation), cx)
                            })),
                    );
                }
                body = body.child(chips);
            }
            if self.loading_more {
                body = body.child(live(
                    div()
                        .id("loading-more")
                        .role(Role::Status)
                        .aria_label("Loading more…")
                        .aria_value("Loading more…")
                        .child("Loading more…"),
                    false,
                ));
            }
            if !page.status.is_empty() && self.failed.is_none() {
                body = body.child(live(
                    div()
                        .id("page-status")
                        .test_support()
                        .role(if page.status_kind == "failed" {
                            Role::Alert
                        } else {
                            Role::Status
                        })
                        .aria_label(page.status.clone())
                        .aria_value(page.status.clone())
                        .text_color(if page.status_kind == "failed" {
                            self.tokens.danger
                        } else {
                            self.tokens.secondary
                        })
                        .child(page.status.clone().test_text(page.status.clone())),
                    page.status_kind == "failed",
                ));
            }
        }
        body.into_any_element()
    }
    fn render_track(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.items.clone();
        let tokens = self.tokens.clone();
        let entity = cx.entity().downgrade();
        let scale = window.scale_factor();
        let selected = self.selected;
        let focus = self.content_focus.clone();
        let row_bounds = self.row_bounds.clone();
        let now_id = self.now.video_id.clone();
        let generation = self.page.as_ref().map_or(0, |p| p.generation);
        let failed = self.failed.is_some();
        let item = &rows[index];
        let pick = self.is_home() && item.track;
        let image = item.thumbnail.as_deref().and_then(|url| {
            self.artwork
                .image(url, crate::artwork::pixels(self.track_art_size(), scale))
        });
        let bounds = row_bounds.clone();
        let mut row = div()
            .relative()
            .child(
                canvas(
                    move |b, _, _| {
                        bounds.borrow_mut().insert(index, b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .h(px(if pick { tokens.row + 8. } else { tokens.row }))
            .w_full()
            .flex()
            .items_center()
            .min_w_0();
        if let Some((row_index, card)) = item.target {
            let local = self.page.as_ref().is_some_and(|p| {
                matches!(
                    p.kind,
                    ytm_app_runtime::vm::model::PageKind::Stats
                        | ytm_app_runtime::vm::model::PageKind::SmartPage
                )
            });
            let playing = !now_id.is_empty() && item.video_id == now_id;
            let keyboard_selected =
                selected == index && focus.is_focused(window) && window.last_input_was_keyboard();
            // Liked rows always show the filled heart; others only on hover or keyboard focus.
            let known = self.liked.get(&item.video_id).copied();
            let like = (item.track && !local).then(|| {
                let like = entity.clone();
                // The label mirrors the runtime's effective like knowledge; between a reset and
                // its owned-value replay the state is unknown, so the wording stays neutral
                // rather than guessing an action toggle_like may not perform (P114B-R4-001).
                crate::components::LikeButton::element(
                    SharedString::from(format!("row-like:{}", item.id)),
                    known,
                    self.like_pending.contains(&item.video_id),
                    format!(
                        "{}: {}",
                        crate::components::like_button_name(known),
                        item.label
                    ),
                    &tokens,
                )
                .size(px(32.))
                .tab_stop(false)
                .disabled(failed)
                .on_click(move |_, _, cx| {
                    let _ = like.update(cx, |s, cx| {
                        s.send(
                            UiCommand::Menu {
                                generation,
                                row: row_index,
                                card,
                                action: "like".into(),
                            },
                            cx,
                        )
                    });
                })
            });
            let track = item.track;
            let play = entity.clone();
            let invoke = entity.clone();
            let menu = entity.clone();
            row = row.on_mouse_down(MouseButton::Right, move |e, w, cx| {
                let _ = menu.update(cx, |s, cx| {
                    s.open_track_menu(index, w, cx);
                    if let Some(popup) = &s.popup {
                        popup.update(cx, |p, _| p.anchor = Some(e.position));
                    }
                });
                cx.stop_propagation();
            });
            let track_button = if pick {
                let artist = self
                    .page
                    .as_ref()
                    .and_then(|p| match p.rows.get(row_index)? {
                        FlatRow::Row { row, .. } => row.track.as_ref().map(|t| t.artist_line()),
                        _ => None,
                    });
                TrackRow::element(
                    SharedString::from(format!("track:{}", item.id)),
                    &item.label,
                    artist.as_deref().unwrap_or(&item.subtitle),
                    &item.duration,
                    image,
                    playing,
                    selected == index,
                    item.unavailable,
                    true,
                    &tokens,
                )
                .accessibility_label(format!("{}  {}", item.label, item.subtitle))
            } else {
                let artist = if item.track {
                    &item.artist
                } else {
                    &item.subtitle
                };
                // The album column needs room; narrow pages keep it in the subtitle. Stats rows
                // keep their whole subtitle: it carries the play count.
                let stats = self
                    .page
                    .as_ref()
                    .is_some_and(|p| p.kind == ytm_app_runtime::vm::model::PageKind::Stats);
                let album = (item.track && !stats && self.page_width(window) >= 640.)
                    .then_some(item.album.as_str());
                TrackRow::list(
                    SharedString::from(format!("track:{}", item.id)),
                    item.number,
                    &item.label,
                    if album.is_none() {
                        &item.subtitle
                    } else {
                        artist
                    },
                    album,
                    &item.duration,
                    image,
                    playing,
                    selected == index,
                    item.unavailable,
                    &tokens,
                )
            }
            .flex_1()
            .min_w_0()
            .focusable(false)
            .when(keyboard_selected, |b| b.border_color(tokens.focus))
            .when(failed, |b| {
                b.disabled(true)
                    .opacity(0.4)
                    .aria_description(DISABLED_REASON)
            })
            .when(!failed && !item.unavailable, |b| {
                b.on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                    let _ = invoke.update(cx, |this, cx| {
                        this.content_focus.clone().focus(window, cx);
                        this.selected = index;
                        this.send(
                            UiCommand::Activate {
                                generation,
                                row: row_index,
                                card,
                            },
                            cx,
                        );
                    });
                })
            })
            .when(!failed && item.has_menu, |b| {
                b.aria_description("Actions: right click, or press Shift+F10 or the Menu key")
                    .on_a11y_action(AccessibleAction::ShowContextMenu, move |_, w, cx| {
                        let _ = entity.update(cx, |s, cx| s.row_menu(index, false, w, cx));
                    })
            })
            .on_click(move |event, window, cx| {
                let _ = play.update(cx, |this, cx| {
                    this.content_focus.clone().focus(window, cx);
                    this.selected = index;
                    cx.notify();
                    if track && !event.is_keyboard() && event.click_count() != 2 {
                        return;
                    }
                    this.send(
                        UiCommand::Activate {
                            generation,
                            row: row_index,
                            card,
                        },
                        cx,
                    )
                });
            });
            let show_like = known == Some(true) || keyboard_selected;
            let group = SharedString::from(if pick { "home-pick" } else { "track-row" });
            row = row
                .group(group.clone())
                .child(track_button)
                .when_some(like, |d, like| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            // List: over the like slot (pr 20 + duration 56 + gap 14); pick: at the end.
                            .right(px(if pick { 4. } else { 90. }))
                            .when(!show_like, |d| {
                                d.opacity(0.).group_hover(group, |s| s.opacity(1.))
                            })
                            .child(like),
                    )
                });
        } else {
            return self.render_page_decoration(index, window, cx);
        }
        row.into_any_element()
    }
}
#[cfg(test)]
mod tests {
    #[gpui_kit::test]
    fn fix_round2_refreshed_selection_and_anchor_survive_back_forward_two_steps(
        cx: &mut TestAppContext,
    ) {
        use ytm_app_runtime::vm::ports::Navigation as N;
        let (v, cx, cmd, _rt) = setup(cx);
        // Keep the anchor scrollable when complete key pairs trigger native layout.
        let before = [vec!["dup", "other", "dup"], vec!["tail"; 40]].concat();
        let after = [vec!["other", "dup"], vec!["tail"; 40]].concat();
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                for visit in 1..=3 {
                    s.navigation(visit, N::Push);
                    s.apply(UiUpdate::Page(page(visit, visit * 2, &before)), cx);
                    s.selected = 2;
                    s.content_focus.focus(w, cx);
                    s.apply(UiUpdate::Page(page(visit, visit * 2 + 1, &after)), cx);
                    s.scroll.scroll_to(ListOffset {
                        item_ix: 1,
                        offset_in_item: px(10. + visit as f32),
                    });
                }
            })
        });
        for (visit, movement, origin) in [
            (4, N::Back, 2),
            (5, N::Back, 1),
            (6, N::Forward, 2),
            (7, N::Forward, 3),
        ] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.navigation(visit, movement);
                    s.apply(UiUpdate::Page(page(visit, visit + 10, &after)), cx);
                    assert_eq!(s.items[s.selected].video_id, "dup");
                    let top = s.scroll.logical_scroll_top();
                    assert_eq!(top.item_ix, 1);
                    assert_eq!(top.offset_in_item, px(10. + origin as f32));
                })
            });
            while cmd.pop().is_some() {}
            cx.simulate_keystrokes("enter");
            assert_eq!(
                cmd.pop(),
                Some(UiCommand::Activate {
                    generation: visit + 10,
                    row: 1,
                    card: None
                })
            );
        }
    }

    #[gpui_kit::test]
    fn fix_round2_history_semantic_identity_nearest_song_and_missing_anchor(
        cx: &mut TestAppContext,
    ) {
        use ytm_app_runtime::vm::ports::Navigation as N;
        let (v, cx, cmd, _rt) = setup(cx);
        for (ids, exact_set, expected) in [
            (vec!["dup", "other", "dup"], true, Some(0)),
            (vec!["dup", "other", "dup"], false, Some(2)),
            (vec!["other", "dup"], false, Some(1)),
            (vec!["other", "unrelated"], false, None),
        ] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.page = None;
                    let mut before = page(1, 1, &["dup", "other", "dup"]);
                    if let FlatRow::Row { row, .. } = &mut before.rows[2] {
                        row.set_video_id = Some("durable-set".into());
                    }
                    s.apply(UiUpdate::Page(before), cx);
                    s.selected = 2;
                    s.content_focus.focus(w, cx);
                    s.scroll.scroll_to(ListOffset {
                        item_ix: 2,
                        offset_in_item: px(17.),
                    });
                    s.navigation(2, N::Push);
                    s.apply(UiUpdate::Page(page(2, 2, &["destination"])), cx);
                    let mut after = page(3, 3, &ids);
                    if exact_set && let FlatRow::Row { row, .. } = &mut after.rows[0] {
                        row.set_video_id = Some("durable-set".into());
                    }
                    s.navigation(3, N::Back);
                    s.apply(UiUpdate::Page(after), cx);
                    assert_eq!(
                        s.items.get(s.selected).map(|i| i.video_id.as_str()),
                        expected.map(|_| "dup")
                    );
                    let top = s.scroll.logical_scroll_top();
                    assert_eq!(top.item_ix, expected.unwrap_or(0));
                    assert_eq!(
                        top.offset_in_item,
                        if expected.is_some() { px(17.) } else { px(0.) }
                    );
                })
            });
            while cmd.pop().is_some() {}
            cx.simulate_keystrokes("enter");
            assert_eq!(
                cmd.pop(),
                expected.map(|row| UiCommand::Activate {
                    generation: 3,
                    row,
                    card: None
                })
            );
        }
    }

    #[gpui_kit::test]
    fn fix_round1_cancelled_progress_clears_before_reload_page(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 9, &["a"])), cx);
                s.pagination_progress(9, true, cx);
                assert!(s.loading_more);
                s.pagination_progress(9, false, cx);
                s.apply(
                    UiUpdate::Status {
                        generation: 9,
                        text: "Updating…".into(),
                        kind: "loading",
                    },
                    cx,
                );
                assert!(!s.loading_more);
                assert_eq!(s.page.as_ref().unwrap().status, "Updating…");
                s.apply(UiUpdate::Page(page(2, 10, &["b"])), cx);
                s.pagination_progress(10, true, cx);
                s.pagination_progress(9, false, cx);
                assert!(s.loading_more);
                s.account_changed(1, cx);
                assert!(!s.loading_more);
            })
        });
    }
    #[gpui_kit::test]
    fn fix_round1_duplicate_removal_reorder_append_and_absence_never_activate_another_song(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        for (old, selected, new, expected) in [
            (vec!["dup", "dup", "dup"], 1, vec!["dup", "dup"], Some(1)),
            (vec!["dup", "x", "dup"], 0, vec!["x", "dup"], Some(1)),
            (vec!["dup", "x", "dup"], 2, vec!["dup", "dup", "x"], Some(1)),
            (vec!["dup", "x", "dup"], 2, vec!["x"], None),
        ] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.page = None;
                    s.apply(UiUpdate::Page(page(1, 1, &old)), cx);
                    s.selected = selected;
                    s.content_focus.focus(w, cx);
                    s.apply(UiUpdate::Page(page(1, 2, &new)), cx);
                    assert_eq!(s.items.get(s.selected).map(|i| i.source), expected);
                })
            });
            while cmd.pop().is_some() {}
            cx.simulate_keystrokes("enter");
            assert_eq!(
                cmd.pop(),
                expected.map(|row| UiCommand::Activate {
                    generation: 2,
                    row,
                    card: None
                })
            );
        }
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.page = None;
                s.apply(UiUpdate::Page(page(1, 1, &["dup", "dup"])), cx);
                s.selected = 1;
                let key = s.items[1].id.clone();
                s.apply(
                    UiUpdate::Append {
                        generation: 1,
                        rows: page(1, 1, &["dup"]).rows,
                        liked: Default::default(),
                    },
                    cx,
                );
                assert_eq!(s.items[1].id, key);
                let mut p = page(1, 2, &["dup", "dup"]);
                for (n, r) in p.rows.iter_mut().enumerate() {
                    if let FlatRow::Row { row, .. } = r {
                        row.set_video_id = Some(format!("set{n}"));
                    }
                }
                s.apply(UiUpdate::Page(p.clone()), cx);
                s.selected = 1;
                p.generation = 3;
                p.rows.reverse();
                s.apply(UiUpdate::Page(p), cx);
                assert_eq!(s.selected, 0);
                assert_eq!(s.items[0].target, Some((0, None)));
            })
        });
    }

    #[gpui_kit::test]
    fn fix_round1_acknowledged_history_bursts_mixed_moves_and_push_restore_each_bookmark(
        cx: &mut TestAppContext,
    ) {
        use ytm_app_runtime::vm::ports::Navigation as N;
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                for (n, ids) in [["a0", "a1"], ["b0", "b1"], ["c0", "c1"], ["d0", "d1"]]
                    .iter()
                    .enumerate()
                {
                    s.navigation(n as u64 + 1, N::Push);
                    s.apply(UiUpdate::Page(page(n as u64 + 1, n as u64 + 1, ids)), cx);
                    s.selected = 1;
                    s.scroll.scroll_to(ListOffset {
                        item_ix: 1,
                        offset_in_item: px(7. + n as f32),
                    });
                }
                for c in [
                    UiCommand::Back,
                    UiCommand::Back,
                    UiCommand::Back,
                    UiCommand::Forward,
                    UiCommand::Forward,
                    UiCommand::Back,
                    UiCommand::NavKey("home".into()),
                    UiCommand::Back,
                ] {
                    s.send(c, cx);
                }
                let mut visit = 4;
                for (movement, ids, offset) in [
                    (N::Back, ["c0", "c1"], 9.),
                    (N::Back, ["b0", "b1"], 8.),
                    (N::Back, ["a0", "a1"], 7.),
                    (N::Forward, ["b0", "b1"], 8.),
                    (N::Forward, ["c0", "c1"], 9.),
                    (N::Back, ["b0", "b1"], 8.),
                    (N::Push, ["e0", "e1"], 0.),
                    (N::Back, ["b0", "b1"], 8.),
                ] {
                    visit += 1;
                    s.navigation(visit, movement);
                    s.apply(UiUpdate::Page(page(visit, visit, &ids)), cx);
                    if movement != N::Push {
                        assert_eq!(s.selected, 1);
                        assert_eq!(
                            s.scroll.logical_scroll_top(),
                            ListOffset {
                                item_ix: 1,
                                offset_in_item: px(offset)
                            }
                        );
                    }
                }
                assert_eq!((s.history_back.len(), s.history_forward.len()), (1, 1));
            })
        });
        assert_eq!((0..8).filter_map(|_| cmd.pop()).count(), 8);
    }
    use super::super::regressions::setup;
    use super::{FlatRow, ListOffset, PageView, UiCommand, UiUpdate, px};
    use gpui_kit::{Modifiers, TestAppContext};
    use ytm_app_runtime::vm::{
        model::PageKind,
        rows::{Row, RowKind},
    };
    fn row(id: &str) -> Row {
        Row {
            kind: RowKind::Song,
            id: id.into(),
            title: id.into(),
            subtitle: String::new(),
            duration: String::new(),
            thumbnail: None,
            track: None,
            set_video_id: None,
            album_id: None,
            artist_id: None,
        }
    }
    fn page(visit: u64, generation: u64, ids: &[&str]) -> PageView {
        PageView {
            visit,
            generation,
            update_in_place: false,
            ready: false,
            kind: PageKind::Page,
            title: "Page".into(),
            provisional_title: String::new(),
            status: String::new(),
            status_kind: "",
            show_heading: true,
            chips: vec![],
            chip_index: 0,
            rows: ids
                .iter()
                .enumerate()
                .map(|(i, id)| FlatRow::Row {
                    row: row(id),
                    section: 0,
                    index: i,
                })
                .collect(),
            liked: Default::default(),
            pinned: Default::default(),
            removable: false,
            playing: None,
        }
    }
    #[gpui_kit::test]
    fn focused_row_refresh_and_append_keep_identity_and_command_target(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["a", "b", "c"])), cx);
                s.selected = 1;
                s.content_focus.focus(w, cx);
            })
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Append {
                        generation: 1,
                        liked: Default::default(),
                        rows: page(1, 1, &["d"]).rows,
                    },
                    cx,
                );
                assert_eq!(s.items[s.selected].label, "b");
                s.apply(UiUpdate::Page(page(1, 2, &["x", "a", "b", "c", "d"])), cx);
                assert_eq!(s.selected, 2);
            })
        });
        while cmd.pop().is_some() {}
        cx.simulate_keystrokes("enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Activate {
                generation: 2,
                row: 2,
                card: None
            })
        );
        cx.update(|w, cx| assert!(v.read(cx).content_focus.is_focused(w)));
    }
    #[gpui_kit::test]
    fn native_anchor_preserves_fraction_and_resets_only_for_new_visit(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["a", "b", "c"])), cx);
                s.scroll.scroll_to(ListOffset {
                    item_ix: 1,
                    offset_in_item: px(9.),
                });
                s.apply(UiUpdate::Page(page(1, 2, &["x", "a", "b", "c"])), cx);
                assert_eq!(
                    s.scroll.logical_scroll_top(),
                    ListOffset {
                        item_ix: 2,
                        offset_in_item: px(9.)
                    }
                );
                s.apply(
                    UiUpdate::Append {
                        generation: 2,
                        liked: Default::default(),
                        rows: page(1, 2, &["d"]).rows,
                    },
                    cx,
                );
                assert_eq!(
                    s.scroll.logical_scroll_top(),
                    ListOffset {
                        item_ix: 2,
                        offset_in_item: px(9.)
                    }
                );
                s.apply(UiUpdate::Page(page(2, 3, &["a", "b", "c"])), cx);
                assert_eq!(
                    s.scroll.logical_scroll_top(),
                    ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.)
                    }
                );
            })
        });
    }
    #[gpui_kit::test]
    fn provisional_title_and_status_survive_retry_until_real_header(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &[]);
                p.title.clear();
                p.ready = false;
                p.provisional_title = "Cold album".into();
                p.status = "Loading…".into();
                p.status_kind = "loading";
                s.apply(UiUpdate::Page(p.clone()), cx);
                assert_eq!(s.title, "Cold album");
                s.send(UiCommand::Retry, cx);
                p.generation += 1;
                s.apply(UiUpdate::Page(p), cx);
                assert_eq!(s.title, "Cold album");
            })
        });
        assert_eq!(cmd.pop(), Some(UiCommand::Retry));
        cx.update(|w, _| {
            let node = gpui_kit::base::test_support::find(w, &[], &"page-status".into()).unwrap();
            assert_eq!(node.label(), Some("Loading…"));
        });
    }
    #[gpui_kit::test]
    fn ordered_shelves_keep_original_targets_and_see_all(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &[]);
                let mut album = row("album");
                album.kind = RowKind::Album;
                p.rows = vec![
                    FlatRow::Title {
                        text: "First shelf".into(),
                        more: true,
                        section: 0,
                    },
                    FlatRow::Cards {
                        cards: vec![album.clone()],
                        section: 1,
                    },
                    FlatRow::Title {
                        text: "Tracks".into(),
                        more: false,
                        section: 2,
                    },
                    FlatRow::Row {
                        row: row("song"),
                        section: 3,
                        index: 0,
                    },
                    FlatRow::Title {
                        text: "Second shelf".into(),
                        more: false,
                        section: 4,
                    },
                    FlatRow::Cards {
                        cards: vec![album],
                        section: 5,
                    },
                ];
                s.apply(UiUpdate::Page(p), cx);
                assert_eq!(
                    s.layout.iter().map(|e| e.cards).collect::<Vec<_>>(),
                    vec![false, true, false, false, false, true]
                );
                assert_eq!(s.cards[1].target, Some((5, Some(0))));
                assert!(s.items[0].more);
                assert_ne!(s.cards[0].id, s.cards[1].id);
            })
        });
    }
    #[gpui_kit::test]
    fn pagination_is_bounded_generation_fenced_and_clears_progress(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 4, &["a"])), cx);
                for _ in 0..200 {
                    s.request_more(cx);
                }
                s.pagination_progress(4, true, cx);
                assert!(s.loading_more);
                s.pagination_progress(3, false, cx);
                assert!(s.loading_more);
                s.pagination_progress(4, false, cx);
                assert!(!s.loading_more);
            })
        });
        assert_eq!(cmd.pop(), Some(UiCommand::NearEnd(4)));
        assert_eq!(cmd.pop(), None);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Append {
                        generation: 3,
                        rows: page(1, 1, &["bad"]).rows,
                        liked: Default::default(),
                    },
                    cx,
                );
                assert_eq!(s.items.len(), 1);
                s.apply(
                    UiUpdate::Append {
                        generation: 4,
                        rows: page(1, 1, &["b"]).rows,
                        liked: Default::default(),
                    },
                    cx,
                );
                s.request_more(cx);
            })
        });
        assert_eq!(cmd.pop(), Some(UiCommand::NearEnd(4)));
        assert_eq!(cmd.pop(), None);
    }
    #[gpui_kit::test]
    fn history_restores_origin_selection_across_loading_page(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["a", "b"])), cx);
                s.selected = 1;
                s.navigation(2, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Page(page(2, 2, &["other"])), cx);
                s.send(UiCommand::Back, cx);
                s.navigation(3, ytm_app_runtime::vm::ports::Navigation::Back);
                let mut loading = page(3, 3, &[]);
                loading.ready = false;
                s.apply(UiUpdate::Page(loading), cx);
                s.apply(UiUpdate::Page(page(3, 4, &["a", "b"])), cx);
                assert_eq!(s.items[s.selected].label, "b");
            })
        });
        assert_eq!(cmd.pop(), Some(UiCommand::Back));
        while cmd.pop().is_some() {}
        cx.update(|w, cx| {
            assert!(v.read(cx).content_focus.is_focused(w));
            v.update(cx, |s, cx| {
                s.forward = true;
                s.back = true;
                cx.notify();
            });
        });
        cx.simulate_keystrokes("alt-right");
        assert_eq!(cmd.pop(), Some(UiCommand::Forward));
    }
    #[gpui_kit::test]
    fn states_are_named_and_pin_header_and_chip_commands_are_runtime_owned(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        for (kind, text) in [
            ("failed", "Request failed"),
            ("offline", "Offline"),
            ("empty", "Nothing here yet"),
            ("loading", "Loading…"),
        ] {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    let mut p = page(1, 1, &[]);
                    p.status = text.into();
                    p.status_kind = kind;
                    p.chips = vec!["Playlists".into(), "Songs".into()];
                    s.apply(UiUpdate::Page(p), cx);
                })
            });
            cx.update(|w, _| {
                let node =
                    gpui_kit::base::test_support::find(w, &[], &"page-status".into()).unwrap();
                assert_eq!(node.label(), Some(text));
            });
        }
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Pinned(vec![ytm_app_runtime::settings::Pinned {
                        id: "PLtest".into(),
                        title: "Test pin".into(),
                        thumbnail: None,
                    }]),
                    cx,
                )
            })
        });
        super::super::settings::tests::click(cx, "top-bar-menu");
        super::super::settings::tests::click(cx, ("popup-choice", 0usize));
        assert_eq!(cmd.pop(), Some(UiCommand::OpenPinned(0)));
        let bounds = cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &("page-chip", 1usize).into())
                .unwrap()
                .bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
        assert_eq!(cmd.pop(), Some(UiCommand::Chip(1, 1)));
    }
    #[gpui_kit::test]
    fn same_visit_keeps_uploaded_artwork_and_new_visit_releases_it(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        let image = cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 1, &["a", "b"]);
                for (i, r) in p.rows.iter_mut().enumerate() {
                    if let FlatRow::Row { row, .. } = r {
                        row.thumbnail = Some(format!("invalid:art{i}"));
                    }
                }
                s.apply(UiUpdate::Page(p.clone()), cx);
                let size = crate::artwork::pixels(s.tokens.row - 12., w.scale_factor());
                let image = s.artwork.seed("invalid:art0", size);
                s.artwork.seed("invalid:art1", size);
                p.generation = 2;
                s.apply(UiUpdate::Page(p), cx);
                image
            })
        });
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let size = crate::artwork::pixels(s.tokens.row - 12., w.scale_factor());
                assert!(std::sync::Arc::ptr_eq(
                    &image,
                    &s.artwork.image("invalid:art0", size).unwrap()
                ));
                assert!(s.artwork.image("invalid:art1", size).is_some());
                s.apply(UiUpdate::Page(page(2, 3, &["other"])), cx);
                assert!(s.artwork.image("invalid:art0", size).is_none());
            })
        });
    }
    /// LS-R1-008: a long home shelf requests the artwork of its next screenful of cards
    /// (after the painted ones), not only the cards it paints.
    #[gpui_kit::test]
    fn home_shelf_prefetches_its_next_screenful(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        // A never-driven runtime: requests stay pending, so no completion wakes the
        // deterministic executor from another thread.
        let idle = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let images = std::sync::Arc::new(ytm_app_runtime::images::Images::new(
            ytm_app_runtime::images::HttpFetch::new(),
            None,
        ));
        let (artwork, _) = crate::artwork::Artwork::new(images, idle.handle().clone());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.artwork = artwork;
                let mut p = page(1, 1, &[]);
                p.kind = PageKind::Home;
                p.rows = vec![FlatRow::Cards {
                    cards: (0..80)
                        .map(|i| {
                            let mut card = row(&format!("card{i}"));
                            card.thumbnail = Some(format!("invalid:card{i}"));
                            card
                        })
                        .collect(),
                    section: 0,
                }];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            let s = v.read(cx);
            let pixels = crate::artwork::pixels(s.card_width, w.scale_factor());
            let has = |i: usize| s.artwork.has(&format!("invalid:card{i}"), pixels);
            let painted = (0..80).take_while(|&i| has(i)).count();
            assert!(painted > 0 && painted < 80, "{painted}");
            let shown = s.wanted_artwork.len();
            // Without prefetch only the painted cards (and their overscan) are requested.
            assert!(
                shown > 0 && painted >= shown + shown / 2,
                "{painted} vs {shown}"
            );
            assert!(!has(79), "only a bounded neighbourhood");
        });
    }
    /// LS-R2-002: a newly opened page's first rows stay hidden until the artwork they paint
    /// has settled, then appear together; failing that, a short deadline reveals them. A
    /// same-visit refresh is not staged.
    #[gpui_kit::test]
    fn first_rows_wait_for_their_artwork_or_a_deadline(cx: &mut TestAppContext) {
        let (v, cx, _cmd, _rt) = setup(cx);
        // A never-driven runtime: fetches stay pending until the test settles them.
        let idle = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let images = std::sync::Arc::new(ytm_app_runtime::images::Images::new(
            ytm_app_runtime::images::HttpFetch::new(),
            None,
        ));
        let (artwork, _) = crate::artwork::Artwork::new(images, idle.handle().clone());
        let with_art = |visit: u64, generation: u64| {
            let mut p = page(visit, generation, &[]);
            p.rows = (0..60)
                .map(|i| {
                    let mut r = row(&format!("song{i}"));
                    r.thumbnail = Some(format!("invalid:song{i}"));
                    FlatRow::Row {
                        row: r,
                        section: 0,
                        index: i,
                    }
                })
                .collect();
            p
        };
        let staged = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| v.read(cx).staged.as_ref().map(|(visit, _)| *visit))
        };
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.artwork = artwork;
                s.apply(UiUpdate::Page(page(2, 1, &[])), cx);
                s.apply(UiUpdate::Page(with_art(2, 2)), cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(staged(cx), Some(2), "hidden while its artwork loads");
        let painted = cx.update(|_, cx| {
            let s = v.read(cx);
            s.wanted_artwork
                .iter()
                .filter(|(_, size)| *size != 0)
                .cloned()
                .collect::<Vec<_>>()
        });
        assert!(
            !painted.is_empty(),
            "its rows laid out and asked for artwork"
        );
        // Seeded entries stand for settled fetches, loaded or failed alike.
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                for (url, size) in &painted {
                    s.artwork.seed(url, *size);
                }
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(staged(cx), None, "revealed together");
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(with_art(2, 3)), cx)));
        assert_eq!(staged(cx), None, "a same-visit refresh is not staged");
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(with_art(3, 4)), cx)));
        cx.run_until_parked();
        assert_eq!(staged(cx), Some(3));
        cx.executor().advance_clock(super::STAGE_DEADLINE);
        cx.run_until_parked();
        assert_eq!(
            staged(cx),
            None,
            "the deadline reveals rows whose artwork is late"
        );
    }
    /// LS-R3-001/005/006: Library → Liked stages its first screen too. While staged, its rows
    /// are inert placeholders (nothing reaches UI Automation, Enter activates nothing), and
    /// an unrelated queue thumbnail still loading does not hold them; once their own artwork
    /// settles they appear and work.
    #[gpui_kit::test]
    fn staged_liked_rows_are_inert_and_ignore_queue_artwork(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let idle = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let images = std::sync::Arc::new(ytm_app_runtime::images::Images::new(
            ytm_app_runtime::images::HttpFetch::new(),
            None,
        ));
        let (artwork, _) = crate::artwork::Artwork::new(images, idle.handle().clone());
        let mut liked = page(2, 2, &[]);
        liked.kind = PageKind::Library(ytm_app_runtime::vm::nav::LibraryTab::Liked);
        liked.rows = (0..60)
            .map(|i| {
                let mut r = row(&format!("likedsong{i}"));
                r.thumbnail = Some(format!("invalid:song{i}"));
                FlatRow::Row {
                    row: r,
                    section: 0,
                    index: i,
                }
            })
            .collect();
        let staged = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|_, cx| v.read(cx).staged.as_ref().map(|(visit, _)| *visit))
        };
        let tree = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|w, cx| w.draw(cx).clear(cx));
            cx.update(|w, _| w.debug_a11y_tree_json().expect("accessibility tree"))
        };
        cx.update(|w, _| w.simulate_a11y_activation());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.artwork = artwork;
                s.queue_identity(s.account_epoch, 1, vec![1]);
                s.apply(
                    UiUpdate::Queue {
                        generation: 1,
                        rows: vec![ytm_app_runtime::vm::player::QueueRowView {
                            title: "Queued".into(),
                            subtitle: String::new(),
                            duration_s: None,
                            thumbnail: Some("invalid:queued".into()),
                            current: false,
                            suggested: false,
                            dj: false,
                        }],
                    },
                    cx,
                );
                s.apply(UiUpdate::QueueOpen(true), cx);
                s.apply(UiUpdate::Page(page(2, 1, &[])), cx);
                s.apply(UiUpdate::Page(liked), cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(staged(cx), Some(2), "Library → Liked is staged");
        assert!(
            !tree(cx).contains("likedsong0"),
            "no hidden row reaches UI Automation"
        );
        while cmd.pop().is_some() {}
        cx.simulate_keystrokes("enter");
        assert_eq!(cmd.pop(), None, "Enter activates nothing while hidden");
        let (own, queued) = cx.update(|w, cx| {
            let s = v.read(cx);
            let own: Vec<_> = s
                .visible
                .clone()
                .filter_map(|i| s.art_key(i, false, w))
                .collect();
            let queued = s
                .wanted_artwork
                .iter()
                .any(|(url, _)| url == "invalid:queued");
            (own, queued)
        });
        assert!(!own.is_empty() && queued, "both asked for artwork");
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                for (url, size) in &own {
                    s.artwork.seed(url, *size);
                }
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(
            staged(cx),
            None,
            "the pending queue thumbnail does not hold it"
        );
        assert!(tree(cx).contains("likedsong0"), "revealed rows are exposed");
        cx.simulate_keystrokes("enter");
        assert!(
            matches!(cmd.pop(), Some(UiCommand::Activate { generation: 2, .. })),
            "and operable"
        );
    }
    #[gpui_kit::test]
    fn grid_anchor_follows_member_when_insertion_changes_band_first(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.card_columns = 2;
                let mut p = page(1, 1, &[]);
                p.rows = vec![FlatRow::Cards {
                    cards: ["a", "b", "c", "d", "e", "f"]
                        .into_iter()
                        .map(row)
                        .collect(),
                    section: 0,
                }];
                s.apply(UiUpdate::Page(p.clone()), cx);
                s.scroll.scroll_to(ListOffset {
                    item_ix: 2,
                    offset_in_item: px(13.),
                });
                if let FlatRow::Cards { cards, .. } = &mut p.rows[0] {
                    cards.insert(0, row("x"));
                }
                p.generation = 2;
                s.apply(UiUpdate::Page(p), cx);
                let top = s.scroll.logical_scroll_top();
                assert_eq!(top.offset_in_item, px(13.));
                assert!(
                    s.layout[top.item_ix]
                        .members
                        .iter()
                        .any(|id| id.starts_with("song:e"))
                );
            })
        });
    }
    #[gpui_kit::test]
    fn deleted_anchor_clamps_and_new_visit_resets_native_state(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["a", "b", "c"])), cx);
                s.scroll.scroll_to(ListOffset {
                    item_ix: 2,
                    offset_in_item: px(8.),
                });
                s.apply(UiUpdate::Page(page(1, 2, &["a"])), cx);
                assert_eq!(
                    s.scroll.logical_scroll_top(),
                    ListOffset {
                        item_ix: 0,
                        offset_in_item: px(8.)
                    }
                );
                s.apply(UiUpdate::Page(page(2, 3, &["a"])), cx);
                assert_eq!(
                    s.scroll.logical_scroll_top(),
                    ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.)
                    }
                );
            })
        });
    }
    #[gpui_kit::test]
    fn header_pin_dispatches_exact_index_and_generation(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut p = page(1, 9, &[]);
                p.rows = vec![FlatRow::Header(ytm_app_runtime::vm::pages::Header {
                    title: "Playlist".into(),
                    subtitle: "Metadata".into(),
                    detail: "Description".into(),
                    thumbnail: None,
                    round: false,
                    actions: vec![
                        super::HeaderAction::Play,
                        super::HeaderAction::Shuffle,
                        super::HeaderAction::Pin,
                    ],
                })];
                s.apply(UiUpdate::Page(p), cx);
            })
        });
        cx.update(|w, _| {
            assert_eq!(
                gpui_kit::base::test_support::find(w, &[], &"page-empty".into())
                    .unwrap()
                    .label(),
                Some("No items to show.")
            );
        });
        while cmd.pop().is_some() {}
        let bounds = cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &("header-action", 2usize).into())
                .unwrap()
                .bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
        assert_eq!(cmd.pop(), Some(UiCommand::HeaderAction(2, 9)));
    }
    #[gpui_kit::test]
    fn fix_round1_audit_burst_back_retains_origin_selection(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["a0", "a1"])), cx);
                s.selected = 1;
                s.navigation(2, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Page(page(2, 2, &["b0", "b1"])), cx);
                s.selected = 1;
                s.navigation(3, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Page(page(3, 3, &["c0", "c1"])), cx);
                s.selected = 1;
                s.send(UiCommand::Back, cx);
                s.send(UiCommand::Back, cx);
                assert_eq!(cmd.pop(), Some(UiCommand::Back));
                assert_eq!(cmd.pop(), Some(UiCommand::Back));
                s.navigation(4, ytm_app_runtime::vm::ports::Navigation::Back);
                s.apply(UiUpdate::Page(page(4, 4, &["b0", "b1"])), cx);
                assert_eq!(s.items[s.selected].label, "b1");
                s.navigation(5, ytm_app_runtime::vm::ports::Navigation::Back);
                s.apply(UiUpdate::Page(page(5, 5, &["a0", "a1"])), cx);
                assert_eq!(
                    s.items[s.selected].label, "a1",
                    "second Back must restore origin selection"
                );
            })
        });
    }

    #[gpui_kit::test]
    fn fix_round1_audit_duplicate_removed_before_focus_retains_remaining_track(
        cx: &mut TestAppContext,
    ) {
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                let mut before = page(1, 1, &["duplicate", "other", "duplicate"]);
                if let FlatRow::Row { row, .. } = &mut before.rows[2] {
                    row.title = "Retained duplicate".into();
                }
                s.apply(UiUpdate::Page(before), cx);
                s.selected = 2;
                s.content_focus.focus(w, cx);
                let mut after = page(1, 2, &["other", "duplicate"]);
                if let FlatRow::Row { row, .. } = &mut after.rows[1] {
                    row.title = "Retained duplicate".into();
                }
                s.apply(UiUpdate::Page(after), cx);
                println!("Selected after refresh: {}", s.items[s.selected].label);
            })
        });
        while cmd.pop().is_some() {}
        cx.simulate_keystrokes("enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Activate {
                generation: 2,
                row: 1,
                card: None
            }),
            "Enter must activate the retained duplicate at row 1"
        );
    }
    #[gpui_kit::test]
    fn fix_round1_audit_history_anchor_finds_member_after_reflow(cx: &mut TestAppContext) {
        let (v, cx, _, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut cards = page(1, 1, &[]);
                cards.rows = vec![FlatRow::Cards {
                    cards: ["a", "b", "c", "d", "e", "f"]
                        .into_iter()
                        .map(row)
                        .collect(),
                    section: 0,
                }];
                s.card_columns = 2;
                s.apply(UiUpdate::Page(cards.clone()), cx);
                s.focus_cards = true;
                s.card_selected = 4;
                s.scroll.scroll_to(ListOffset {
                    item_ix: 2,
                    offset_in_item: px(13.),
                });
                s.navigation(2, ytm_app_runtime::vm::ports::Navigation::Push);
                s.apply(UiUpdate::Page(page(2, 2, &["other"])), cx);
                s.card_columns = 3;
                s.send(UiCommand::Back, cx);
                cards.visit = 3;
                cards.generation = 3;
                s.navigation(3, ytm_app_runtime::vm::ports::Navigation::Back);
                s.apply(UiUpdate::Page(cards), cx);
                assert_eq!(s.cards[s.card_selected].label, "e");
                let top = s.scroll.logical_scroll_top();
                assert_eq!(top.offset_in_item, px(13.));
                assert!(
                    s.layout[top.item_ix]
                        .members
                        .iter()
                        .any(|id| id.starts_with("song:e")),
                    "history anchor e must be in the restored visible band"
                );
            })
        });
    }
    #[gpui_kit::test]
    fn audit_r2_refreshed_duplicate_history_never_selects_another_song(cx: &mut TestAppContext) {
        use ytm_app_runtime::vm::ports::Navigation as N;
        let (v, cx, cmd, _rt) = setup(cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(1, 1, &["dup", "other", "dup"])), cx);
                s.selected = 2;
                s.content_focus.focus(w, cx);
                s.apply(UiUpdate::Page(page(1, 2, &["other", "dup"])), cx);
                assert_eq!(s.items[s.selected].video_id, "dup");
                println!(
                    "selected before navigation: {} {}",
                    s.items[s.selected].label, s.items[s.selected].id
                );
                s.navigation(2, N::Push);
                s.apply(UiUpdate::Page(page(2, 3, &["destination"])), cx);
                s.navigation(3, N::Back);
                s.apply(UiUpdate::Page(page(3, 4, &["other", "dup"])), cx);
                println!(
                    "selected after Back: {} {}",
                    s.items[s.selected].label, s.items[s.selected].id
                );
            })
        });
        while cmd.pop().is_some() {}
        cx.simulate_keystrokes("enter");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Activate {
                generation: 4,
                row: 1,
                card: None
            }),
            "Back must restore the selected duplicate, not select another song"
        );
    }

    #[gpui_kit::test]
    fn audit_r2_mixed_set_ids_removal_reorder_and_menu_targets(cx: &mut TestAppContext) {
        let (v, cx, cmd, _rt) = setup(cx);
        let cases = [
            (
                vec![
                    ("dup", None),
                    ("other", None),
                    ("dup", Some("set-a")),
                    ("dup", None),
                    ("dup", Some("set-b")),
                ],
                4,
                vec![
                    ("dup", Some("set-b")),
                    ("other", None),
                    ("dup", None),
                    ("dup", Some("set-a")),
                ],
            ),
            (
                vec![
                    ("dup", None),
                    ("other", None),
                    ("dup", Some("set-a")),
                    ("dup", None),
                ],
                2,
                vec![("other", None), ("dup", None)],
            ),
            (
                vec![("dup", None), ("other", None), ("dup", None)],
                2,
                vec![("other", None)],
            ),
        ];
        for (old, selected, new) in cases {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.page = None;
                    let mut p = page(1, 1, &old.iter().map(|(id, _)| *id).collect::<Vec<_>>());
                    for (row, (_, set)) in p.rows.iter_mut().zip(&old) {
                        if let FlatRow::Row { row, .. } = row {
                            row.set_video_id = set.map(str::to_owned);
                        }
                    }
                    s.apply(UiUpdate::Page(p), cx);
                    s.selected = selected;
                    s.content_focus.focus(w, cx);
                    let mut p = page(1, 2, &new.iter().map(|(id, _)| *id).collect::<Vec<_>>());
                    for (row, (_, set)) in p.rows.iter_mut().zip(&new) {
                        if let FlatRow::Row { row, .. } = row {
                            row.set_video_id = set.map(str::to_owned);
                        }
                    }
                    s.apply(UiUpdate::Page(p), cx);
                    if let Some(item) = s.items.get(s.selected) {
                        assert_eq!(item.video_id, "dup");
                    }
                })
            });
            while cmd.pop().is_some() {}
            cx.simulate_keystrokes("enter");
            let expected = cx.update(|_, cx| {
                v.read(cx)
                    .items
                    .get(v.read(cx).selected)
                    .and_then(|i| i.target)
            });
            assert_eq!(
                cmd.pop(),
                expected.map(|(row, card)| UiCommand::Activate {
                    generation: 2,
                    row,
                    card
                })
            );
            cx.simulate_keystrokes("ctrl-n");
            assert_eq!(
                cmd.pop(),
                expected.map(|(row, card)| UiCommand::Menu {
                    generation: 2,
                    row,
                    card,
                    action: "play-next".into()
                })
            );
        }
    }

    #[gpui_kit::test]
    fn audit_r2_loading_bursts_reload_and_account_acknowledgments(cx: &mut TestAppContext) {
        use ytm_app_runtime::vm::ports::Navigation as N;
        let (v, cx, _, _rt) = setup(cx);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                for (n, ids) in [["a0", "a1"], ["b0", "b1"], ["c0", "c1"]]
                    .iter()
                    .enumerate()
                {
                    s.navigation(n as u64 + 1, N::Push);
                    s.apply(UiUpdate::Page(page(n as u64 + 1, n as u64 + 1, ids)), cx);
                    s.selected = 1;
                    s.scroll.scroll_to(ListOffset {
                        item_ix: 1,
                        offset_in_item: px(10. + n as f32),
                    });
                }
                s.navigation(4, N::Back);
                s.apply(UiUpdate::Page(page(4, 4, &[])), cx);
                s.navigation(5, N::Back);
                s.apply(UiUpdate::Page(page(5, 5, &[])), cx);
                s.apply(UiUpdate::Page(page(5, 6, &["a0", "a1"])), cx);
                assert_eq!(s.items[s.selected].label, "a1");
                assert_eq!(s.scroll.logical_scroll_top().offset_in_item, px(10.));
                s.apply(UiUpdate::Page(page(5, 7, &["a0", "a1"])), cx);
                assert_eq!(s.history_back.len(), 0);
                s.navigation(6, N::Forward);
                s.apply(UiUpdate::Page(page(6, 8, &[])), cx);
                s.apply(UiUpdate::Page(page(6, 9, &["b0", "b1"])), cx);
                assert_eq!(s.items[s.selected].label, "b1");
                assert_eq!(s.scroll.logical_scroll_top().offset_in_item, px(11.));
                s.account_changed(1, cx);
                s.apply(UiUpdate::Page(page(7, 10, &["new-account"])), cx);
                assert!(s.history_back.is_empty());
                assert!(s.history_forward.is_empty());
                assert!(s.restore.is_none());
            })
        });
    }
}
