// Offline VM scenarios shared with frontend continuity tests.
pub trait ContinuityUi {
    fn apply(&mut self, updates: Vec<UiUpdate>);
    fn scroll(&mut self, generation: u64) -> Vec<UiCommand>;
    fn retained(&self);
    fn reset(&self);
    fn renamed(&self);
}
pub async fn continuation(filtered: bool, folders: bool, probe: &mut impl ContinuityUi) {
    let (mut m, _tx) = model_for_test();
    if folders {
        m.history = Some(Local::new());
        m.health.signed_in = true;
    }
    m.page = PageState {
        freshness: Freshness::Fresh,
        sections: vec![Section::Cards(
            (0..40)
                .map(|i| row(&format!("PL{i}"), &format!("Playlist {i:02}")))
                .collect(),
        )],
        ..PageState::loading(Route::Library(LibraryTab::Playlists))
    };
    m.render_page();
    if folders {
        step(&mut m).await;
    }
    if filtered {
        filter(&mut m, "Playlist");
    }
    probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
    m.page.cursor = Some("first".into());
    m.browse.reply("more:first", || {
        Ok(PageData::More(MorePage {
            items: (40..80)
                .map(|i| {
                    Item::Playlist(ytm_core::browse::PlaylistSummary {
                        id: format!("PL{i}"),
                        title: format!("Playlist {i:02}"),
                        author: Some("Synthetic owner".into()),
                        item_count: None,
                        thumbnail: None,
                    })
                })
                .collect(),
            cursor: Some("second".into()),
            ..Default::default()
        }))
    });
    let hold_second = m
        .browse
        .gated("more:second", || Ok(PageData::More(MorePage::default())));
    let commands = probe.scroll(m.generation);
    assert!(
        !commands.is_empty(),
        "the grid must reach the VM paging callback"
    );
    for command in commands {
        m.command(command);
    }
    if filtered || folders {
        m.filter_pump();
    }
    step(&mut m).await;
    assert_eq!(org::playlists(&m.page.sections).len(), 80);
    assert_eq!(m.page.cursor.as_deref(), Some("second"));
    probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
    probe.retained();
    if filtered || folders {
        hold_second.send(()).unwrap();
        step(&mut m).await;
        probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
        probe.retained();
    }
    // A genuine filter, sort, or route change still starts the new view at its beginning.
    if filtered {
        filter(&mut m, "Owner");
        probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
        probe.reset();
    } else if folders {
        command(&mut m, "sort", "", "1");
        probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
        probe.reset();
    } else {
        m.command(UiCommand::Open(Route::Library(LibraryTab::Albums)));
        probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
        assert!(m.flat().is_empty());
    }
    m.tasks.abort_all();
}

pub async fn background_refresh(probe: &mut impl ContinuityUi) {
    let (mut m, _tx) = model_for_test();
    let port = Local::new();
    port.snapshot.lock().unwrap().members = (0..40)
        .map(|i| ytm_core::history::organisation::Member {
            playlist_id: format!("PL{i}"),
            folder_id: "folder".into(),
            title: format!("Playlist {i:02}"),
            thumbnail: None,
        })
        .collect();
    m.history = Some(port.clone());
    m.health.signed_in = true;
    m.command(UiCommand::Open(Route::PlaylistFolder("folder".into())));
    step(&mut m).await;
    probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
    probe.scroll(m.generation);
    port.snapshot.lock().unwrap().members[0].title = "Renamed playlist".into();
    m.organisation_changed();
    tokio::time::advance(Duration::from_secs(11)).await;
    step(&mut m).await;
    step(&mut m).await;
    probe.apply(std::mem::take(&mut *m.ui.0.lock().unwrap()));
    probe.renamed();
    probe.retained();
    assert!(
        m.browse.calls().is_empty(),
        "folder pages have no remote continuation"
    );
}

#[cfg(test)]
mod contracts {
    use super::*;

    #[derive(Default)]
    struct Probe {
        page: Option<PageView>,
        visit: u64,
    }

    impl Probe {
        fn cards(&self) -> impl Iterator<Item = &crate::vm::rows::Row> {
            self.page
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .flat_map(|row| match row {
                    FlatRow::Cards { cards, .. } => cards.as_slice(),
                    _ => &[],
                })
        }
    }

    impl ContinuityUi for Probe {
        fn apply(&mut self, updates: Vec<UiUpdate>) {
            for update in updates {
                match update {
                    UiUpdate::Page(page) => self.page = Some(page),
                    UiUpdate::Append {
                        generation, rows, ..
                    } => {
                        let page = self.page.as_mut().unwrap();
                        assert_eq!(page.generation, generation);
                        page.rows.extend(rows);
                    }
                    _ => {}
                }
            }
        }

        fn scroll(&mut self, generation: u64) -> Vec<UiCommand> {
            let page = self.page.as_ref().unwrap();
            assert_eq!(page.generation, generation);
            self.visit = page.visit;
            assert!(self.cards().any(|row| row.id == "PL39"));
            vec![UiCommand::NearEnd(generation)]
        }

        fn retained(&self) {
            assert_eq!(self.page.as_ref().unwrap().visit, self.visit);
            assert!(self.cards().any(|row| row.id == "PL39"));
        }

        fn reset(&self) {
            assert!(self.page.as_ref().unwrap().visit > self.visit);
        }

        fn renamed(&self) {
            assert!(self.cards().any(|row| row.title == "Renamed playlist"));
        }
    }

    #[tokio::test]
    async fn r55_6_plain_continuation_keeps_visible_playlist() {
        continuation(false, false, &mut Probe::default()).await;
    }

    #[tokio::test]
    async fn r55_6_filtered_auto_load_keeps_visible_playlist() {
        continuation(true, false, &mut Probe::default()).await;
    }

    #[tokio::test]
    async fn r55_6_folder_triggered_auto_load_keeps_visible_playlist() {
        continuation(false, true, &mut Probe::default()).await;
    }

    #[tokio::test(start_paused = true)]
    async fn r55_6_folder_background_refresh_keeps_visible_playlist() {
        background_refresh(&mut Probe::default()).await;
    }
}
