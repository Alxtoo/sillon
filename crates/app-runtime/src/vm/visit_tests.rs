mod visit_tests {
    //! The page visit contract (`PageView::visit`): only real navigation starts a visit; every
    //! other render of the page keeps it, so a frontend can apply it in place.
    use super::*;
    use crate::vm::{organisation as org, rows::RowKind};
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;

    async fn step(m: &mut Model) {
        let event = tokio::time::timeout(Duration::from_secs(5), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        m.internal(event);
    }
    /// The page renders sent since `from` renders had been sent.
    fn renders(m: &Model, from: usize) -> Vec<PageView> {
        m.ui.pages().split_off(from)
    }
    fn sent(m: &Model) -> usize {
        m.ui.pages().len()
    }
    fn last(m: &Model) -> PageView {
        m.ui.pages().pop().unwrap()
    }
    /// Every render since `from` exists and belongs to visit `visit`.
    fn same_visit(m: &Model, from: usize, visit: u64) -> Vec<PageView> {
        let pages = renders(m, from);
        assert!(!pages.is_empty(), "no render");
        let visits: Vec<u64> = pages.iter().map(|p| p.visit).collect();
        assert!(
            visits.iter().all(|v| *v == visit),
            "renders left visit {visit}: {visits:?}"
        );
        pages
    }
    fn songs(cursor: Option<&str>) -> PageData {
        PageData::List(ItemList {
            items: vec![Item::Song(track("ccccccccccc"))],
            cursor: cursor.map(Into::into),
        })
    }

    #[tokio::test]
    async fn fresh_response_after_a_cached_copy_keeps_the_visit() {
        let (mut m, _tx) = model_for_test();
        m.browse.cache(PageRequest::Home, home("Old shelf"));
        m.browse.reply("page:home", || Ok(home("New shelf")));
        let from = sent(&m);
        m.open(Route::Home, Open::Push);
        let visit = last(&m).visit;
        assert_eq!(last(&m).status, "Updating…");
        step(&mut m).await;
        let pages = same_visit(&m, from, visit);
        assert!(titles(pages.last().unwrap()).contains(&"New shelf".into()));
    }

    #[tokio::test]
    async fn fresh_response_after_a_remembered_page_keeps_the_visit() {
        let (mut m, _tx) = model_for_test();
        m.browse.reply("page:home", || Ok(home("First")));
        m.browse
            .reply("page:album:MPREa", || Ok(album("MPREa", "Album A")));
        m.browse.reply("page:home", || Ok(home("Second")));
        m.open(Route::Home, Open::Push);
        step(&mut m).await;
        let home_visit = last(&m).visit;
        m.open(Route::Album("MPREa".into()), Open::Push);
        step(&mut m).await;
        let album_visit = last(&m).visit;
        assert!(album_visit > home_visit);
        let from = sent(&m);
        m.open(Route::Home, Open::Push);
        let visit = last(&m).visit;
        assert!(visit > album_visit, "returning is navigation");
        assert!(titles(&last(&m)).contains(&"First".into()), "remembered");
        step(&mut m).await;
        let pages = same_visit(&m, from, visit);
        assert!(titles(pages.last().unwrap()).contains(&"Second".into()));
    }

    #[tokio::test]
    async fn a_failed_refresh_keeps_the_visit() {
        let (mut m, _tx) = model_for_test();
        m.browse.cache(PageRequest::Home, home("Saved shelf"));
        m.browse
            .reply("page:home", || Err(BrowseError::Decode("synthetic".into())));
        let from = sent(&m);
        m.open(Route::Home, Open::Push);
        let visit = last(&m).visit;
        step(&mut m).await;
        let pages = same_visit(&m, from, visit);
        let failed = pages.last().unwrap();
        assert!(titles(failed).contains(&"Saved shelf".into()));
        assert!(failed.status.starts_with("Saved"), "{}", failed.status);
    }

    #[tokio::test]
    async fn an_expired_cursor_reload_keeps_the_visit() {
        let (mut m, _tx) = model_for_test();
        m.browse
            .reply("page:library:songs", || Ok(songs(Some("c1"))));
        m.browse
            .reply("more:c1", || Err(BrowseError::CursorExpired));
        m.browse.reply("page:library:songs", || Ok(songs(None)));
        m.open(Route::Library(LibraryTab::Songs), Open::Push);
        step(&mut m).await;
        let visit = last(&m).visit;
        let from = sent(&m);
        m.command(UiCommand::NearEnd(m.generation));
        step(&mut m).await; // the expired continuation: the page reloads
        step(&mut m).await; // its fresh first page
        assert_eq!(
            m.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:library:songs")
                .count(),
            2
        );
        let pages = same_visit(&m, from, visit);
        assert_eq!(pages.last().unwrap().status, "");
    }

    #[tokio::test]
    async fn an_expired_see_all_list_reopening_its_origin_is_navigation() {
        let (mut m, _tx) = model_for_test();
        m.browse.reply("page:home", || Ok(home("H")));
        m.browse
            .reply("more:expired", || Err(BrowseError::CursorExpired));
        m.browse.reply("page:home", || Ok(home("Reloaded origin")));
        m.open(Route::Home, Open::Push);
        step(&mut m).await;
        let more = actions::more_route(
            &ShelfMore::Cursor {
                cursor: "expired".into(),
            },
            "List",
            None,
            &Route::Home,
        )
        .unwrap();
        m.open(more, Open::Push);
        let list_visit = last(&m).visit;
        step(&mut m).await;
        assert_eq!(m.page.route, Route::Home);
        assert!(last(&m).visit > list_visit);
    }

    #[tokio::test]
    async fn real_navigation_starts_a_visit_and_a_reload_does_not() {
        let (mut m, _tx) = model_for_test();
        m.browse.reply("page:home", || Ok(home("H")));
        m.browse
            .reply("page:album:MPREa", || Ok(album("MPREa", "Album A")));
        m.open(Route::Home, Open::Push);
        step(&mut m).await;
        let mut visit = last(&m).visit;
        let mut moved = |m: &Model, what: &str| {
            let now = last(m).visit;
            assert!(now > visit, "{what} did not start a visit");
            visit = now;
        };
        m.command(UiCommand::Open(Route::Album("MPREa".into())));
        moved(&m, "a new route");
        step(&mut m).await;
        m.command(UiCommand::Back);
        moved(&m, "back");
        m.command(UiCommand::Forward);
        moved(&m, "forward");
        m.command(UiCommand::NavKey("library".into()));
        moved(&m, "library");
        m.command(UiCommand::Chip(LibraryTab::Albums.index(), m.generation));
        assert_eq!(m.page.route, Route::Library(LibraryTab::Albums));
        moved(&m, "a library tab");
        m.command(UiCommand::Open(Route::Search {
            query: "q".into(),
            filter: None,
        }));
        moved(&m, "a search");
        m.command(UiCommand::Chip(1, m.generation));
        moved(&m, "a search tab");
        let from = sent(&m);
        m.command(UiCommand::Retry);
        same_visit(&m, from, visit);
    }

    /// The page updates (renders and status lines) sent since `from` updates had been sent.
    fn page_updates(m: &Model, from: usize) -> Vec<UiUpdate> {
        m.ui.all()
            .split_off(from)
            .into_iter()
            .filter(|u| {
                matches!(
                    u,
                    UiUpdate::Page(_) | UiUpdate::Status { .. } | UiUpdate::Append { .. }
                )
            })
            .collect()
    }

    #[tokio::test]
    async fn reclicking_the_current_nav_item_reloads_within_the_visit() {
        let (mut m, _tx) = model_for_test();
        m.browse.reply("page:home", || Ok(home("First")));
        m.browse.reply("page:home", || Ok(home("Second")));
        m.command(UiCommand::NavKey("home".into()));
        step(&mut m).await;
        let visit = last(&m).visit;
        let from = sent(&m);
        m.command(UiCommand::NavKey("home".into()));
        step(&mut m).await;
        assert_eq!(
            m.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:home")
                .count(),
            2,
            "re-clicking reloads"
        );
        let pages = same_visit(&m, from, visit);
        assert!(titles(pages.last().unwrap()).contains(&"Second".into()));

        // A nav item that does start a visit announces it with its first update.
        let from = m.ui.all().len();
        m.command(UiCommand::NavKey("library".into()));
        match page_updates(&m, from).first() {
            Some(UiUpdate::Page(p)) => assert!(p.visit > visit),
            other => panic!("the new visit was not announced first: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_retry_keeps_the_provisional_title_until_the_data_arrives() {
        let (mut m, _tx) = model_for_test();
        m.browse
            .reply("page:playlist:PLpinned", || Err(BrowseError::Decode("synthetic".into())));
        m.browse
            .reply("page:playlist:PLpinned", || Ok(playlist("PLpinned", &[])));
        m.settings.pinned.push(crate::settings::Pinned {
            id: "PLpinned".into(),
            title: "Pinned title".into(),
            thumbnail: None,
        });
        m.command(UiCommand::OpenPinned(0));
        let visit = last(&m).visit;
        step(&mut m).await;
        let failed = last(&m);
        assert_eq!(failed.status_kind, "failed");
        assert_eq!(failed.provisional_title, "Pinned title");
        m.command(UiCommand::Retry);
        let retrying = last(&m);
        assert_eq!(retrying.visit, visit);
        assert_eq!(retrying.title, "");
        assert_eq!(retrying.provisional_title, "Pinned title");
        step(&mut m).await;
        let loaded = last(&m);
        assert_eq!(loaded.visit, visit);
        assert!(!loaded.title.is_empty());
        assert_eq!(loaded.provisional_title, "");
    }

    #[tokio::test]
    async fn an_account_switch_drops_the_previous_accounts_provisional_title() {
        let (mut m, _tx) = model_for_test();
        // The previous account's failed Home load still shows the heading it was opened with.
        m.page = PageState {
            freshness: Freshness::Failed(String::new()),
            provisional_title: "Old account heading".into(),
            ..PageState::loading(Route::Home)
        };
        // A card title remembered for a route that has not loaded yet.
        let album = Route::Album("MPREa".into());
        m.provisional = Some((album.clone(), "Old account title".into()));
        m.after_account_change();
        assert_eq!(m.page.route, Route::Home);
        assert_eq!(
            last(&m).provisional_title,
            pages::provisional_title(&Route::Home)
        );
        m.command(UiCommand::Open(album));
        assert_eq!(last(&m).provisional_title, "");
    }

    #[tokio::test]
    async fn pins_keep_the_visit() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        m.settings_path = Some(dir.path().join("config.toml"));
        m.page = PageState::loading(Route::Playlist("VLPLsynthetic".into()));
        m.page_result(m.seq, m.page.route.clone(), Ok(playlist("PLsynthetic", &[])));
        let visit = last(&m).visit;
        let from = sent(&m);
        let Some(Section::Header(header)) = m.page.sections.first() else {
            panic!("header")
        };
        let pin = header
            .actions
            .iter()
            .position(|a| *a == HeaderAction::Pin)
            .unwrap();
        m.command(UiCommand::HeaderAction(pin, m.generation));
        let mut row = Row::from_track(&track("PLrow"));
        row.kind = RowKind::Playlist;
        m.menu(MenuAction::Pin, row, None);
        assert_eq!(m.settings.pinned.len(), 2);
        assert_eq!(same_visit(&m, from, visit).len(), 2);
    }

    #[tokio::test]
    async fn a_cold_load_carries_a_provisional_title_until_its_data_arrives() {
        let (mut m, _tx) = model_for_test();
        m.browse
            .reply("page:album:MPREa", || Ok(album("MPREa", "Real title")));
        m.page = PageState {
            freshness: Freshness::Fresh,
            sections: vec![Section::Rows {
                rows: vec![org::card(
                    "MPREa".into(),
                    "Card title".into(),
                    "Album".into(),
                    None,
                    RowKind::Album,
                )],
                list: false,
            }],
            ..PageState::loading(Route::Home)
        };
        m.render_page();
        m.command(UiCommand::Activate {
            generation: m.generation,
            row: 0,
            card: None,
        });
        assert_eq!(m.page.route, Route::Album("MPREa".into()));
        let loading = last(&m);
        assert_eq!(loading.status, "Loading…");
        assert_eq!(loading.title, "");
        assert_eq!(loading.provisional_title, "Card title");
        step(&mut m).await;
        let loaded = last(&m);
        assert_eq!(loaded.visit, loading.visit);
        assert_eq!(loaded.title, "Real title");
        assert_eq!(loaded.provisional_title, "");

        // A route that names itself.
        m.command(UiCommand::Open(Route::Library(LibraryTab::Songs)));
        assert_eq!(last(&m).provisional_title, "Songs");
        // A pinned playlist opened from the sidebar.
        m.settings.pinned.push(crate::settings::Pinned {
            id: "PLpinned".into(),
            title: "Pinned title".into(),
            thumbnail: None,
        });
        m.command(UiCommand::OpenPinned(0));
        assert_eq!(last(&m).provisional_title, "Pinned title");
    }
}
