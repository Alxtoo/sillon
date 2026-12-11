mod organisation_tests {
    include!("continuity_probe.rs");
    use super::*;
    use crate::{
        listening_history::ListeningHistory,
        vm::{organisation as org, rows::RowKind},
    };
    use ytm_core::history::{HistoryDb, organisation::Snapshot};
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;
    struct Local {
        status: watch::Sender<crate::listening_history::Status>,
        changes: watch::Sender<u64>,
        snapshot: Mutex<Snapshot>,
        read_gate: Mutex<Option<oneshot::Receiver<()>>>,
        write_gate: Mutex<Option<oneshot::Receiver<()>>>,
        reads: std::sync::atomic::AtomicUsize,
        fail_read: std::sync::atomic::AtomicBool,
    }
    impl Local {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                status: watch::channel(crate::listening_history::Status {
                    session: Some(1),
                    account: Some("a".repeat(64)),
                    available: true,
                    text: "Ready".into(),
                })
                .0,
                changes: watch::channel(0).0,
                snapshot: Mutex::new(Snapshot {
                    folders: vec![ytm_core::history::organisation::Folder {
                        id: "folder".into(),
                        name: "Original".into(),
                        pinned: false,
                        position: 0,
                    }],
                    ..Default::default()
                }),
                read_gate: Mutex::new(None),
                write_gate: Mutex::new(None),
                reads: Default::default(),
                fail_read: Default::default(),
            })
        }
    }
    impl crate::vm::ports::ListeningHistoryPort for Local {
        fn configure_index(&self, _: bool) {}
        fn refresh_index(&self) {}
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            watch::channel(Default::default()).1
        }
        fn status(&self) -> watch::Receiver<crate::listening_history::Status> {
            self.status.subscribe()
        }
        fn changes(&self) -> watch::Receiver<u64> {
            self.changes.subscribe()
        }
        fn action(
            &self,
            _: Option<u64>,
            _: String,
            _: crate::listening_history::Action,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async {})
        }
        fn organisation_read(
            &self,
            _: Option<u64>,
            _: String,
        ) -> crate::smart_playlists::Job<'_, Snapshot> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let snapshot = self.snapshot.lock().unwrap().clone();
            let gate = self.read_gate.lock().unwrap().take();
            let fail = self.fail_read.swap(false, Ordering::SeqCst);
            Box::pin(async move {
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                if fail {
                    Err("Synthetic read failure. Retry.".into())
                } else {
                    Ok(snapshot)
                }
            })
        }
        fn organisation_write(
            &self,
            _: Option<u64>,
            _: String,
            _: ytm_core::history::organisation::Write,
        ) -> crate::smart_playlists::Job<'_, String> {
            let gate = self.write_gate.lock().unwrap().take();
            Box::pin(async move {
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                Err("Synthetic write failure. Retry.".into())
            })
        }
    }
    async fn drain_actor() {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    }
    fn latest(ui: &FakeUi) -> PageView {
        ui.all()
            .into_iter()
            .rev()
            .find_map(|u| {
                if let UiUpdate::Page(p) = u {
                    Some(p)
                } else {
                    None
                }
            })
            .unwrap()
    }
    #[tokio::test(start_paused = true)]
    async fn actual_watch_subscription_survives_pending_and_failed_writes() {
        for before in [true, false] {
            let (mut m, tx) = model_for_test();
            let port = Local::new();
            m.history = Some(port.clone());
            let ui = m.ui.clone();
            let task = tokio::spawn(m.run());
            drain_actor().await;
            tx.send(UiCommand::Open(Route::PlaylistFolder("folder".into())))
                .unwrap();
            drain_actor().await;
            assert_eq!(latest(&ui).title, "Original");
            let visit = ui
                .all()
                .into_iter()
                .rev()
                .find_map(|u| {
                    if let UiUpdate::Filter(v) = u {
                        Some(v.visit)
                    } else {
                        None
                    }
                })
                .unwrap();
            if before {
                port.snapshot.lock().unwrap().folders[0].name = "Changed".into();
                port.changes.send_modify(|v| *v += 1);
                drain_actor().await;
            }
            tokio::time::advance(Duration::from_secs(1)).await;
            let (release, gate) = oneshot::channel();
            *port.write_gate.lock().unwrap() = Some(gate);
            tx.send(UiCommand::Organisation(
                "new-folder".into(),
                "".into(),
                "".into(),
                visit,
            ))
            .unwrap();
            tx.send(UiCommand::Organisation(
                "value".into(),
                "".into(),
                "Attempt".into(),
                visit,
            ))
            .unwrap();
            tx.send(UiCommand::Organisation(
                "submit".into(),
                "".into(),
                "".into(),
                visit,
            ))
            .unwrap();
            drain_actor().await;
            if !before {
                port.snapshot.lock().unwrap().folders[0].name = "Changed".into();
                port.changes.send_modify(|v| *v += 1);
                drain_actor().await;
            }
            tokio::time::advance(Duration::from_secs(8)).await;
            drain_actor().await;
            assert_eq!(latest(&ui).title, "Original");
            tokio::time::advance(Duration::from_secs(1)).await;
            drain_actor().await;
            assert_eq!(latest(&ui).title, "Changed");
            assert!(port.reads.load(Ordering::SeqCst) >= 2);
            release.send(()).unwrap();
            drain_actor().await;
            assert!(ui.all().iter().any(|u| matches!(u,UiUpdate::Organisation(v) if v.dialog.as_ref().is_some_and(|d| d.error.contains("Synthetic write failure")))));
            drop(tx);
            task.await.unwrap();
        }
    }
    #[tokio::test(start_paused = true)]
    async fn late_read_from_previous_account_cannot_replace_current_scope() {
        let (mut m, tx) = model_for_test();
        let port = Local::new();
        m.history = Some(port.clone());
        let ui = m.ui.clone();
        let (release, gate) = oneshot::channel();
        *port.read_gate.lock().unwrap() = Some(gate);
        let task = tokio::spawn(m.run());
        drain_actor().await;
        tx.send(UiCommand::Open(Route::PlaylistFolder("folder".into())))
            .unwrap();
        drain_actor().await;
        assert_eq!(port.reads.load(Ordering::SeqCst), 1);
        port.snapshot.lock().unwrap().folders[0].name = "Other account".into();
        port.status.send_modify(|s| {
            s.session = Some(2);
            s.account = Some("b".repeat(64));
        });
        drain_actor().await;
        assert_eq!(latest(&ui).title, "Other account");
        release.send(()).unwrap();
        drain_actor().await;
        assert_eq!(latest(&ui).title, "Other account");
        drop(tx);
        task.await.unwrap();
    }
    fn view(m: &Model) -> org::View {
        m.ui.all()
            .into_iter()
            .rev()
            .find_map(|u| {
                if let UiUpdate::Organisation(v) = u {
                    Some(v)
                } else {
                    None
                }
            })
            .unwrap()
    }
    fn command(m: &mut Model, action: &str, id: &str, value: &str) {
        m.command(UiCommand::Organisation(
            action.into(),
            id.into(),
            value.into(),
            m.seq,
        ));
    }
    fn filter(m: &mut Model, text: &str) {
        m.filter_edited(text);
        if let Some(task) = m.filter.debounce.take() {
            task.abort();
        }
        m.filter_due(m.filter.edit);
    }
    fn captured_editor_command(m: &Model, action: &str, id: &str) -> UiCommand {
        UiCommand::OrganisationEditor {
            action: action.into(), id: id.into(), value: String::new(), visit: m.seq,
            epoch: m.epoch, revision: view(m).dialog.unwrap().revision,
        }
    }
    #[tokio::test]
    async fn queued_organisation_confirmation_cannot_delete_replacement_target() {
        for reopen_same_target in [false, true] {
            let (dir, history, mut m) = setup().await;
            for name in ["Folder A", "Folder B"] {
                command(&mut m, "new-folder", "", "");
                command(&mut m, "value", "", name);
                save(&mut m).await;
            }
            let before = snapshot(&dir.path().join("history.db"));
            let folder = |i: usize| org::card(before.folders[i].id.clone(), before.folders[i].name.clone(), String::new(), None, RowKind::Folder);
            m.organisation_menu("folder-delete", &folder(0));
            let queued = captured_editor_command(&m, "submit", "");
            if reopen_same_target { command(&mut m, "cancel", "", ""); }
            m.organisation_menu("folder-delete", &folder(usize::from(!reopen_same_target)));
            m.command(queued);
            assert_eq!(m.mutations, 0, "queued confirmation must not accept another editor, including a reopened target");
            assert_eq!(snapshot(&dir.path().join("history.db")).folders, before.folders);
            let current = captured_editor_command(&m, "submit", "");
            m.command(current);
            assert_eq!(m.mutations, 1, "current confirmation still works");
            while m.mutations != 0 { step(&mut m).await; }
            let after = snapshot(&dir.path().join("history.db"));
            assert_eq!(after.folders.len(), 1);
            assert_eq!(after.folders[0].id, before.folders[usize::from(reopen_same_target)].id);
            assert!(history.finish().await);
        }
    }
    #[tokio::test]
    async fn slint_parity_membership_removal_is_immediate_but_gpui_queued_targets_are_fenced() {
        for boundary in 0..5 {
            let (dir, history, mut m) = setup().await;
            command(&mut m, "new-folder", "", "");
            command(&mut m, "value", "", "Local");
            save(&mut m).await;
            let folder = snapshot(&dir.path().join("history.db")).folders[0].id.clone();
            for id in ["PLa", "PLz"] {
                m.organisation_menu("folder-move", &row(id, id));
                command(&mut m, "choose", &folder, "");
                while m.mutations != 0 { step(&mut m).await; }
                settle(&mut m).await;
            }
            m.organisation_menu("folder-move", &row("PLa", "Alpha"));
            let queued = captured_editor_command(&m, "choose", "remove");
            let revision = view(&m).dialog.unwrap().revision;
            match boundary {
                0 => { m.organisation_menu("folder-move", &row("PLz", "Zulu")); }
                1 => { m.seq += 1; }
                2 => { m.epoch += 1; }
                3 => {
                    command(&mut m, "cancel", "", "");
                    m.organisation_menu("folder-move", &row("PLa", "Alpha"));
                }
                _ => {
                    // Scope replacement must not recycle an editor revision within an epoch.
                    history.scope(Some(2)).await;
                    history.resolve(2, "a".repeat(64)).await;
                    m.organisation_sync();
                    m.render_page();
                    settle(&mut m).await;
                    m.organisation_menu("folder-move", &row("PLa", "Alpha"));
                    assert!(view(&m).dialog.unwrap().revision > revision);
                }
            }
            m.command(queued);
            assert_eq!(m.mutations, 0, "stale removal boundary {boundary}");
            assert_eq!(snapshot(&dir.path().join("history.db")).members.len(), 2);
            // Slint parity: the existing command immediately removes membership only.
            command(&mut m, "choose", "remove", "");
            assert_eq!(m.mutations, 1);
            while m.mutations != 0 { step(&mut m).await; }
            assert_eq!(snapshot(&dir.path().join("history.db")).members.len(), 1);
            assert_eq!(snapshot(&dir.path().join("history.db")).folders.len(), 1);
            assert!(history.finish().await);
        }
    }
    #[tokio::test]
    async fn organisation_mutations_observe_both_completion_orders_and_errors() {
        for organisation_first in [false, true] {
            for fail in [false, true] {
                let (_dir, history, mut m) = setup().await;
                m.ui.1.lock().unwrap().clear();
                command(&mut m, "new-folder", "", "");
                command(&mut m, "value", "", if fail { "" } else { "Observed" });
                command(&mut m, "submit", "", "");
                m.toggle_like("aaaaaaaaaaa");
                let mut wrote = None;
                let mut liked = None;
                while wrote.is_none() || liked.is_none() {
                    let event = tokio::time::timeout(Duration::from_secs(10), m.internal_rx.recv()).await.unwrap().unwrap();
                    match event {
                        Internal::Organisation(organisation_model::Event::Wrote { .. }) => wrote = Some(event),
                        Internal::LikeDone { .. } => liked = Some(event),
                        other => m.internal(other),
                    }
                }
                let (first, second) = if organisation_first { (wrote, liked) } else { (liked, wrote) };
                m.internal(first.unwrap());
                assert_eq!(m.mutations, 1);
                m.internal(second.unwrap());
                assert_eq!(m.mutations, 0);
                let counts: Vec<_> = m.ui.1.lock().unwrap().iter().filter_map(|r| match r {
                    Recorded::Mutations(_, n) => Some(*n), _ => None,
                }).collect();
                assert_eq!(counts, [1, 2, 1, 0], "first={organisation_first}, fail={fail}");
                assert_eq!(view(&m).dialog.is_some(), fail);
                assert!(history.finish().await);
            }
        }
    }
    #[tokio::test]
    async fn organisation_observes_retirement_after_cancel_navigation_or_account_fence() {
        for boundary in 0..4 {
            let (_dir, history, mut m) = setup().await;
            command(&mut m, "new-folder", "", "");
            command(&mut m, "value", "", "Observed");
            m.ui.1.lock().unwrap().clear();
            if boundary == 0 {
                command(&mut m, "cancel", "", "");
                assert_eq!(m.mutations, 0);
                assert!(!m.ui.1.lock().unwrap().iter().any(|r| matches!(r, Recorded::Mutations(..))));
            } else {
                command(&mut m, "submit", "", "");
                match boundary {
                    1 => command(&mut m, "cancel", "", ""),
                    2 => m.open(Route::Settings, Open::Push),
                    _ => m.epoch += 1,
                }
                while m.mutations != 0 { step(&mut m).await; }
                let counts: Vec<_> = m.ui.1.lock().unwrap().iter().filter_map(|r| match r {
                    Recorded::Mutations(_, n) => Some(*n), _ => None,
                }).collect();
                assert_eq!(counts, [1, 0], "boundary={boundary}");
            }
            assert!(history.finish().await);
        }
    }
    async fn step(m: &mut Model) {
        let event = tokio::time::timeout(Duration::from_secs(10), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        m.internal(event);
    }
    async fn settle(m: &mut Model) {
        for _ in 0..20 {
            if view(m).enabled {
                return;
            }
            step(m).await;
        }
        panic!("organisation did not settle");
    }
    async fn save(m: &mut Model) {
        command(m, "submit", "", "");
        // A write is followed by a fenced read. Wait for both, not a timer.
        step(m).await;
        step(m).await;
        settle(m).await;
    }
    fn snapshot(path: &std::path::Path) -> Snapshot {
        HistoryDb::open_read_only(path)
            .unwrap()
            .organisation_snapshot(&"a".repeat(64))
            .unwrap()
    }
    fn row(id: &str, title: &str) -> Row {
        org::card(
            id.into(),
            title.into(),
            "Playlist · Synthetic owner".into(),
            None,
            RowKind::Playlist,
        )
    }
    async fn setup() -> (tempfile::TempDir, Arc<ListeningHistory>, Model) {
        let dir = tempfile::tempdir().unwrap();
        let history = ListeningHistory::start(dir.path().join("history.db"));
        history.scope(Some(1)).await;
        history.resolve(1, "a".repeat(64)).await;
        let (mut m, _) = model_for_test();
        m.history = Some(history.clone());
        m.health.signed_in = true;
        m.page = PageState {
            freshness: Freshness::Fresh,
            sections: vec![Section::Cards(vec![
                row("PLz", "Zulu mix"),
                row("PLa", "Alpha mix"),
            ])],
            ..PageState::loading(Route::Library(LibraryTab::Playlists))
        };
        m.render_page();
        settle(&mut m).await;
        (dir, history, m)
    }
    #[tokio::test]
    async fn o55_1_status_only_reports_filters_loading_needed_by_folders_or_problems() {
        let (_dir, history, mut m) = setup().await;
        assert!(m.filter_view(&m.flat()).status.is_empty());
        m.page.cursor = Some("next".into());
        assert!(m.filter_view(&m.flat()).status.is_empty());
        m.page.freshness = Freshness::Loading;
        assert!(m.filter_view(&m.flat()).status.is_empty());
        m.page.freshness = Freshness::Fresh;
        m.page.cursor = None;
        filter(&mut m, "Alpha");
        assert_eq!(m.filter_view(&m.flat()).status, "1 of 2 playlists");
        filter(&mut m, "");
        command(&mut m, "tag", "absent", "");
        assert_eq!(m.filter_view(&m.flat()).status, "0 of 2 playlists");
        command(&mut m, "clear-filter", "", "");
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        assert!(m.filter_view(&m.flat()).status.is_empty());
        m.page.cursor = Some("next".into());
        assert_eq!(m.filter_view(&m.flat()).status, "2 playlists loaded so far");
        m.filter.failed = true;
        assert!(
            m.filter_view(&m.flat())
                .status
                .contains("rest couldn't be loaded")
        );
        assert!(m.filter_view(&m.flat()).retry);
        m.filter.failed = false;
        m.page.incomplete = true;
        assert!(
            m.filter_view(&m.flat())
                .status
                .contains("rest couldn't be loaded")
        );
        assert!(history.finish().await);
    }

    #[tokio::test]
    async fn o55_4_confirmed_folder_delete_returns_to_playlists_but_stale_links_stay_local() {
        let (dir, history, mut m) = setup().await;
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        let id = snapshot(&dir.path().join("history.db")).folders[0]
            .id
            .clone();
        m.command(UiCommand::Open(Route::PlaylistFolder(id.clone())));
        m.organisation_header(HeaderAction::FolderDelete);
        assert_eq!(view(&m).dialog.unwrap().kind, "delete");
        command(&mut m, "cancel", "", "");
        assert_eq!(m.page.route, Route::PlaylistFolder(id.clone()));
        assert!(!snapshot(&dir.path().join("history.db")).folders.is_empty());
        m.organisation_header(HeaderAction::FolderDelete);
        save(&mut m).await;
        assert_eq!(m.page.route, Route::Library(LibraryTab::Playlists));
        assert_eq!(m.nav.current(), &Route::Library(LibraryTab::Playlists));
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(text)) if text == "Folder deleted"))
        );
        for _ in 0..20 {
            if !view(&m).artwork.contains_key(&id) {
                break;
            }
            step(&mut m).await;
        }
        assert!(!view(&m).artwork.contains_key(&id));
        assert!(snapshot(&dir.path().join("history.db")).folders.is_empty());
        m.command(UiCommand::Open(Route::PlaylistFolder(id.clone())));
        assert_eq!(m.page.route, Route::PlaylistFolder(id));
        assert!(m.page.sections.iter().any(
            |s| matches!(s, Section::Status(text) if text == "This folder no longer exists.")
        ));
        assert!(history.finish().await);
    }

    #[tokio::test]
    async fn o55_4_delete_completion_keeps_a_new_route_and_failure_keeps_the_folder() {
        let (dir, history, mut m) = setup().await;
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        let id = snapshot(&dir.path().join("history.db")).folders[0]
            .id
            .clone();
        m.command(UiCommand::Open(Route::PlaylistFolder(id)));
        m.organisation_header(HeaderAction::FolderDelete);
        command(&mut m, "submit", "", "");
        m.command(UiCommand::Open(Route::Settings));
        step(&mut m).await;
        assert_eq!(m.page.route, Route::Settings);
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(text)) if text == "Folder deleted"))
        );
        assert!(history.finish().await);

        let (mut m, _) = model_for_test();
        m.history = Some(Local::new());
        m.health.signed_in = true;
        let route = Route::PlaylistFolder("folder".into());
        m.command(UiCommand::Open(route.clone()));
        settle(&mut m).await;
        m.organisation_header(HeaderAction::FolderDelete);
        command(&mut m, "submit", "", "");
        step(&mut m).await;
        assert_eq!(m.page.route, route);
        assert!(
            view(&m)
                .dialog
                .unwrap()
                .error
                .contains("Synthetic write failure")
        );
        assert!(
            !m.ui
                .all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(text)) if text == "Folder deleted"))
        );
    }

    #[tokio::test]
    async fn folder_crud_move_tag_filter_sort_and_no_remote_mutations() {
        let (dir, history, mut m) = setup().await;
        let path = dir.path().join("history.db");
        for name in ["Workout", "Rest"] {
            command(&mut m, "new-folder", "", "");
            command(&mut m, "value", "", name);
            save(&mut m).await;
        }
        let folders = snapshot(&path).folders;
        let workout = folders[0].id.clone();
        let rest = folders[1].id.clone();
        let folder_row = org::card(
            workout.clone(),
            "Workout".into(),
            "".into(),
            None,
            RowKind::Folder,
        );
        m.organisation_menu("folder-rename", &folder_row);
        command(&mut m, "value", "", "Exercise");
        save(&mut m).await;
        m.organisation_menu("folder-pin", &folder_row);
        step(&mut m).await;
        step(&mut m).await;
        assert!(snapshot(&path).folders[0].pinned);
        m.organisation_menu("folder-pin", &folder_row);
        step(&mut m).await;
        step(&mut m).await;
        m.organisation_menu("folder-down", &folder_row);
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(snapshot(&path).folders[0].id, rest);
        m.organisation_menu("folder-up", &folder_row);
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(snapshot(&path).folders[0].id, workout);
        let playlist = row("PLz", "Zulu mix");
        m.organisation_menu("folder-move", &playlist);
        command(&mut m, "choose", &workout, "");
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(snapshot(&path).members[0].folder_id, workout);
        for tag in ["Summer", "Running"] {
            m.organisation_menu("tags-edit", &playlist);
            command(&mut m, "value", "", tag);
            command(&mut m, "add-tag", "", "");
            save(&mut m).await;
        }
        assert_eq!(snapshot(&path).tags["PLz"], vec!["Running", "Summer"]);
        m.organisation_menu("tags-edit", &row("PLa", "Alpha mix"));
        command(&mut m, "value", "", "Summer");
        save(&mut m).await;
        command(&mut m, "tag", "summer", "");
        command(&mut m, "tag", "running", "");
        filter(&mut m, "mix synthetic");
        let projected = m.flat();
        assert!(
            projected
                .iter()
                .any(|r| matches!(r,FlatRow::Title {text,..} if text == "Matching playlists"))
        );
        assert!(
            !projected
                .iter()
                .any(|r| matches!(r,FlatRow::Title {text,..} if text == "Folders"))
        );
        let cards: Vec<_> = projected
            .iter()
            .filter_map(|r| {
                if let FlatRow::Cards { cards, .. } = r {
                    Some(cards)
                } else {
                    None
                }
            })
            .flatten()
            .collect();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id, "PLz");
        assert!(cards[0].subtitle.contains("In: Exercise"));
        command(&mut m, "save-filter", "", "");
        command(&mut m, "value", "", "Training");
        save(&mut m).await;
        let saved = snapshot(&path).filters[0].id.clone();
        command(&mut m, "rename-filter", &saved, "");
        command(&mut m, "value", "", "Warm up");
        save(&mut m).await;
        command(&mut m, "tag", "summer", "");
        command(&mut m, "tag", "running", "");
        filter(&mut m, "");
        command(&mut m, "apply", &saved, "");
        assert!(
            view(&m)
                .chips
                .iter()
                .filter(|c| !c.saved)
                .all(|c| c.selected)
        );
        assert_eq!(m.filter.text, "mix synthetic");
        command(&mut m, "delete-filter", &saved, "");
        step(&mut m).await;
        step(&mut m).await;
        assert!(snapshot(&path).filters.is_empty());
        command(&mut m, "tag", "summer", "");
        command(&mut m, "tag", "running", "");
        filter(&mut m, "mix");
        for (sort, first) in [("0", "PLz"), ("1", "PLa"), ("2", "PLz")] {
            command(&mut m, "sort", "", sort);
            assert!(m.flat().iter().any(|r| matches!(r,FlatRow::Cards {cards,..} if cards.first().is_some_and(|c| c.id == first))));
        }
        m.organisation_menu("folder-move", &playlist);
        command(&mut m, "choose", &rest, "");
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(snapshot(&path).members.len(), 1);
        assert_eq!(snapshot(&path).members[0].folder_id, rest);
        m.organisation_menu("folder-move", &playlist);
        command(&mut m, "choose", "remove", "");
        step(&mut m).await;
        step(&mut m).await;
        assert!(snapshot(&path).members.is_empty());
        m.organisation_menu("folder-delete", &folder_row);
        assert_eq!(snapshot(&path).folders.len(), 2);
        command(&mut m, "cancel", "", "");
        assert_eq!(snapshot(&path).folders.len(), 2);
        m.organisation_menu("folder-delete", &folder_row);
        save(&mut m).await;
        assert_eq!(snapshot(&path).folders.len(), 1);
        assert!(
            m.browse.calls().is_empty(),
            "local actions must never send remote mutations"
        );
        assert!(m.player.commands.lock().unwrap().is_empty());
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn local_folder_missing_only_after_complete_and_rename_refresh() {
        let (dir, history, mut m) = setup().await;
        let path = dir.path().join("history.db");
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        let id = snapshot(&path).folders[0].id.clone();
        m.organisation_menu("folder-move", &row("PLz", "Zulu mix"));
        command(&mut m, "choose", &id, "");
        step(&mut m).await;
        step(&mut m).await;
        // Each incomplete state is independently insufficient evidence of disappearance.
        for (freshness, incomplete) in [
            (Freshness::Fresh, true),
            (Freshness::Failed("Synthetic failure".into()), false),
            (Freshness::Offline { fetched_at: None }, false),
        ] {
            m.page = PageState {
                freshness,
                incomplete,
                sections: vec![Section::Cards(vec![row("PLa", "Alpha mix")])],
                ..PageState::loading(Route::Library(LibraryTab::Playlists))
            };
            m.render_page();
            m.command(UiCommand::Open(Route::PlaylistFolder(id.clone())));
            assert!(m.page.sections.iter().any(|s| matches!(s,Section::Cards(cards) if cards[0].title == "Zulu mix" && cards[0].kind == RowKind::Playlist)));
        }
        m.page = PageState {
            freshness: Freshness::Fresh,
            sections: vec![Section::Cards(vec![row("PLz", "Renamed")])],
            ..PageState::loading(Route::Library(LibraryTab::Playlists))
        };
        m.render_page();
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(snapshot(&path).members[0].title, "Renamed");
        m.page.sections = vec![Section::Cards(vec![])];
        m.render_page();
        m.command(UiCommand::Open(Route::PlaylistFolder(id.clone())));
        assert!(m.page.sections.iter().any(|s| matches!(s,Section::Cards(cards) if cards[0].title == "Unavailable · Renamed" && cards[0].kind == RowKind::UnavailablePlaylist)));
        assert_eq!(snapshot(&path).members.len(), 1);
        assert!(
            m.browse.calls().is_empty(),
            "opening a local folder does not browse"
        );
        m.load(Route::Library(LibraryTab::Playlists));
        m.command(UiCommand::Open(Route::PlaylistFolder(id)));
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Cards(cards) if cards[0].kind == RowKind::Playlist)),
            "an in-flight reload invalidates prior disappearance evidence"
        );
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn signed_out_pending_errors_retry_and_stale_commands() {
        let (mut m, _) = model_for_test();
        m.page = PageState::loading(Route::Library(LibraryTab::Playlists));
        m.render_page();
        assert_eq!(view(&m).status, "Sign in to organise playlists");
        command(&mut m, "new-folder", "", "");
        assert!(view(&m).dialog.is_none());
        let dir = tempfile::tempdir().unwrap();
        let history = ListeningHistory::start(dir.path().join("history.db"));
        history.scope(Some(1)).await;
        m.history = Some(history.clone());
        m.health.signed_in = true;
        m.render_page();
        assert_eq!(view(&m).status, "Waiting to identify your account…");
        assert!(!view(&m).enabled);
        history.resolve(1, "a".repeat(64)).await;
        m.render_page();
        settle(&mut m).await;
        command(&mut m, "new-folder", "", "");
        save(&mut m).await;
        assert!(!view(&m).dialog.unwrap().error.is_empty());
        command(&mut m, "value", "", "Valid");
        save(&mut m).await;
        let old = m.seq;
        m.command(UiCommand::Open(Route::PlaylistFolder("missing".into())));
        m.command(UiCommand::Organisation(
            "new-folder".into(),
            "".into(),
            "".into(),
            old,
        ));
        assert!(view(&m).dialog.is_none());
        history.scope(Some(2)).await;
        m.organisation_changed();
        assert!(!view(&m).enabled);
        assert!(view(&m).chips.is_empty());
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn folders_trigger_bounded_loading_and_partial_status() {
        let (dir, history, mut m) = setup().await;
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        assert_eq!(snapshot(&dir.path().join("history.db")).folders.len(), 1);
        m.page.cursor = Some("synthetic-next".into());
        let gate = m.browse.gated("more:synthetic-next", || Ok(home("unused")));
        m.render_page();
        tokio::task::yield_now().await;
        assert!(m.browse.calls().iter().any(|s| s == "more:synthetic-next"));
        drop(gate);
        m.cancel_filter_load();
        m.filter.failed = true;
        m.render_page();
        assert!(
            m.filter_view(&m.flat())
                .status
                .contains("rest couldn't be loaded")
        );
        assert!(m.filter_view(&m.flat()).retry);
        m.filter.failed = false;
        m.page.requested = None;
        m.filter.pages = filter::MAX_PAGES;
        m.render_page();
        assert!(m.filter.capped);
        assert!(!m.filter_view(&m.flat()).retry);
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn read_error_has_retry_and_new_folder_from_move_keeps_the_target() {
        let (mut m, _) = model_for_test();
        let local = Local::new();
        local.fail_read.store(true, Ordering::SeqCst);
        m.history = Some(local);
        m.health.signed_in = true;
        m.command(UiCommand::Open(Route::PlaylistFolder("folder".into())));
        step(&mut m).await;
        assert!(view(&m).status.contains("Synthetic read failure"));
        assert!(matches!(m.page.freshness, Freshness::Failed(_)));
        command(&mut m, "retry", "", "");
        step(&mut m).await;
        assert_eq!(m.page.title, "Original");
        assert!(m.page.sections.iter().any(
            |s| matches!(s, Section::Status(text) if text == "No playlists in this folder yet.")
        ));
        let (dir, history, mut m) = setup().await;
        m.organisation_menu("folder-move", &row("PLz", "Zulu mix"));
        command(&mut m, "choose", "new", "");
        command(&mut m, "value", "", "Created while moving");
        command(&mut m, "submit", "", "");
        command(&mut m, "cancel", "", "");
        for _ in 0..2 {
            step(&mut m).await;
        }
        let stored = snapshot(&dir.path().join("history.db"));
        assert_eq!(stored.folders[0].name, "Created while moving");
        assert_eq!(stored.members[0].playlist_id, "PLz");
        assert_eq!(stored.members[0].folder_id, stored.folders[0].id);
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn duplicate_rows_cannot_bypass_the_auto_load_row_cap() {
        let (mut m, _) = model_for_test();
        m.page = PageState {
            freshness: Freshness::Fresh,
            cursor: Some("cursor".into()),
            sections: vec![Section::Cards(vec![
                row("duplicate", "Same");
                filter::MAX_ROWS - 1
            ])],
            ..PageState::loading(Route::Library(LibraryTab::Playlists))
        };
        let item = ytm_core::browse::Item::Playlist(ytm_core::browse::PlaylistSummary {
            id: "duplicate".into(),
            title: "Same".into(),
            author: None,
            item_count: None,
            thumbnail: None,
        });
        m.filter_more(
            "cursor".into(),
            Ok(MorePage {
                entries: vec![],
                items: vec![item; 10],
                shelves: vec![],
                cursor: Some("next".into()),
            }),
        );
        assert!(m.page.incomplete && m.filter.capped);
        assert_eq!(
            m.page
                .sections
                .iter()
                .map(|s| match s {
                    Section::Cards(rows) | Section::Rows { rows, .. } => rows.len(),
                    _ => 0,
                })
                .sum::<usize>(),
            filter::MAX_ROWS
        );
        m.near_end();
        assert!(m.filter.task.is_none());
        assert!(
            m.filter_view(&m.flat())
                .status
                .contains("rest couldn't be loaded")
        );
    }
    #[tokio::test]
    async fn review55_removing_last_assignment_keeps_active_tag_clearable() {
        let (_dir, history, mut m) = setup().await;
        let playlist = row("PLz", "Zulu mix");
        m.organisation_menu("tags-edit", &playlist);
        command(&mut m, "value", "", "Summer");
        save(&mut m).await;
        command(&mut m, "tag", "summer", "");
        assert!(
            view(&m)
                .chips
                .iter()
                .any(|c| c.id == "summer" && c.selected)
        );
        m.organisation_menu("tags-edit", &playlist);
        command(&mut m, "remove-tag", "Summer", "");
        save(&mut m).await;
        assert!(view(&m).active);
        assert!(
            view(&m)
                .chips
                .iter()
                .any(|c| c.id == "summer" && c.selected),
            "an active tag must remain visible so it can be toggled off"
        );
        command(&mut m, "tag", "summer", "");
        assert!(!view(&m).active);
        assert!(history.finish().await);
    }

    #[tokio::test]
    async fn review55_expired_library_cursor_recovers_by_reloading() {
        let (mut m, _) = model_for_test();
        m.page = PageState {
            freshness: Freshness::Fresh,
            sections: vec![Section::Cards(vec![row("PLz", "Zulu mix")])],
            cursor: Some("expired".into()),
            ..PageState::loading(Route::Library(LibraryTab::Playlists))
        };
        m.browse
            .reply("more:expired", || Err(BrowseError::CursorExpired));
        m.browse.reply("page:library:playlists", || {
            Ok(PageData::List(ItemList {
                items: vec![],
                cursor: None,
            }))
        });
        m.near_end();
        step(&mut m).await;
        assert!(matches!(m.page.freshness, Freshness::Loading));
        assert_eq!(m.page.cursor, None);
        m.command(UiCommand::FilterRetry(m.seq));
        step(&mut m).await;
        assert_eq!(m.browse.calls(), ["more:expired", "page:library:playlists"]);
        assert!(matches!(m.page.freshness, Freshness::Fresh));
        assert!(!m.filter.failed);
    }

    #[tokio::test]
    async fn review55_rejected_thumbnail_does_not_schedule_endless_refreshes() {
        let (dir, history, mut m) = setup().await;
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        let folder_id = snapshot(&dir.path().join("history.db")).folders[0]
            .id
            .clone();
        let mut playlist = row("PLz", "Zulu mix");
        playlist.thumbnail = Some(format!(
            "https://i.ytimg.com/vi/fake/default.jpg?synthetic={}",
            "a".repeat(2100)
        ));
        assert!(
            ytm_core::thumbnail::sized_url(playlist.thumbnail.as_deref().unwrap(), 256, 256)
                .is_some()
        );
        m.page.sections = vec![Section::Cards(vec![playlist.clone()])];
        m.organisation_menu("folder-move", &playlist);
        command(&mut m, "choose", &folder_id, "");
        for cycle in 0..4 {
            step(&mut m).await;
            step(&mut m).await;
            eprintln!(
                "metadata cycle {cycle}: enabled={}, generation={}",
                view(&m).enabled,
                m.generation
            );
            if view(&m).enabled {
                break;
            }
        }
        let enabled = view(&m).enabled;
        assert_eq!(
            snapshot(&dir.path().join("history.db")).members[0].thumbnail,
            None
        );
        assert!(
            enabled,
            "after a read/write cycle the rejected thumbnail must settle rather than scheduling the same refresh again"
        );
        for _ in 0..4 {
            m.organisation_sync();
            assert!(view(&m).enabled);
        }
        assert!(
            m.internal_rx.try_recv().is_err(),
            "settled metadata must not enqueue a refresh completion"
        );
        assert!(history.finish().await);
    }

    #[tokio::test]
    async fn plain_playlist_paging_is_manual_and_retry_requests_the_failed_cursor() {
        let (mut m, _) = model_for_test();
        m.page = PageState {
            freshness: Freshness::Fresh,
            sections: vec![Section::Cards(vec![row("PLz", "Zulu mix")])],
            cursor: Some("first".into()),
            ..PageState::loading(Route::Library(LibraryTab::Playlists))
        };
        m.browse
            .reply("more:first", || Err(BrowseError::Bridge(BridgeError::Down)));
        m.browse.reply("more:first", || {
            Ok(PageData::More(MorePage {
                entries: vec![],
                shelves: vec![],
                items: vec![Item::Playlist(ytm_core::browse::PlaylistSummary {
                    id: "PLa".into(),
                    title: "Alpha".into(),
                    author: None,
                    item_count: None,
                    thumbnail: None,
                })],
                cursor: Some("second".into()),
            }))
        });
        m.browse.reply("more:second", || {
            Ok(PageData::More(MorePage {
                entries: vec![],
                shelves: vec![],
                items: vec![],
                cursor: None,
            }))
        });
        m.render_page();
        assert!(!m.organisation_auto_load());
        assert!(m.filter.task.is_none());
        m.command(UiCommand::NearEnd(m.generation));
        m.command(UiCommand::NearEnd(m.generation));
        step(&mut m).await;
        assert!(m.filter_view(&m.flat()).retry);
        m.command(UiCommand::NearEnd(m.generation));
        assert_eq!(m.browse.calls(), ["more:first"]);
        m.command(UiCommand::FilterRetry(m.seq));
        assert!(m.filter.task.is_some(), "manual Retry must start a request");
        step(&mut m).await;
        assert!(!m.filter_view(&m.flat()).retry);
        assert_eq!(org::playlists(&m.page.sections).len(), 2);
        assert_eq!(m.page.cursor.as_deref(), Some("second"));
        assert!(
            m.filter.task.is_none(),
            "plain paging must not auto-complete"
        );
        m.command(UiCommand::NearEnd(m.generation));
        step(&mut m).await;
        assert_eq!(m.page.cursor, None);
        assert_eq!(
            m.browse.calls(),
            ["more:first", "more:first", "more:second"]
        );
    }

    #[tokio::test]
    async fn saved_filter_with_absent_tag_stays_visible_and_clear_resets_text_and_tags() {
        let (dir, history, mut m) = setup().await;
        let playlist = row("PLz", "Zulu mix");
        m.organisation_menu("tags-edit", &playlist);
        command(&mut m, "value", "", "Summer");
        save(&mut m).await;
        command(&mut m, "tag", "summer", "");
        filter(&mut m, "Zulu");
        command(&mut m, "save-filter", "", "");
        command(&mut m, "value", "", "Summer mixes");
        save(&mut m).await;
        let id = snapshot(&dir.path().join("history.db")).filters[0]
            .id
            .clone();
        command(&mut m, "clear-filter", "", "");
        assert!(!view(&m).active);
        m.organisation_menu("tags-edit", &playlist);
        command(&mut m, "remove-tag", "Summer", "");
        save(&mut m).await;
        command(&mut m, "apply", &id, "");
        assert!(
            view(&m)
                .chips
                .iter()
                .any(|c| c.id == "summer" && c.selected)
        );
        assert!(view(&m).active);
        command(&mut m, "clear-filter", "", "");
        assert!(!view(&m).active);
        assert!(m.filter.text.is_empty() && m.filter.query.is_empty());
        assert!(view(&m).chips.iter().all(|c| !c.selected));
        assert!(
            m.flat()
                .iter()
                .any(|r| matches!(r, FlatRow::Cards { cards, .. } if cards.len() == 2))
        );
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn organisation_actions_and_their_completion_keep_the_visit() {
        let (_dir, history, mut m) = setup().await;
        let visit = latest(&m.ui).visit;
        let from = m.ui.pages().len();
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        save(&mut m).await;
        command(&mut m, "cancel", "", "");
        let pages = m.ui.pages().split_off(from);
        assert!(pages.len() >= 4, "{}", pages.len());
        let visits: Vec<u64> = pages.iter().map(|p| p.visit).collect();
        assert!(visits.iter().all(|v| *v == visit), "{visit}: {visits:?}");
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn tag_and_sort_choices_start_a_visit() {
        let (_dir, history, mut m) = setup().await;
        for (action, id, value) in [
            ("sort", "", "1"),
            ("tag", "absent", ""),
            ("clear-filter", "", ""),
        ] {
            let before = latest(&m.ui).visit;
            command(&mut m, action, id, value);
            assert!(latest(&m.ui).visit > before, "{action}");
        }
        assert!(history.finish().await);
    }
    #[tokio::test]
    async fn late_organisation_results_for_a_page_left_do_not_render() {
        let (dir, history, mut m) = setup().await;
        command(&mut m, "new-folder", "", "");
        command(&mut m, "value", "", "Local");
        command(&mut m, "submit", "", "");
        m.open(Route::Settings, Open::Push);
        let rendered = m.ui.pages().len();
        // The write's completion, then the read it starts, arrive after the user has left.
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(m.page.route, Route::Settings);
        assert_eq!(m.ui.pages().len(), rendered, "a late result rendered");
        assert_eq!(snapshot(&dir.path().join("history.db")).folders.len(), 1);
        assert!(history.finish().await);
    }
}
