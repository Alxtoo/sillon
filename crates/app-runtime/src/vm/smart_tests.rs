mod smart_tests {
    use super::*;
    use crate::{
        listening_history::Status,
        smart_playlists::{Job, Read, ReadResult, Write},
        vm::ports::ListeningHistoryPort,
    };
    use ytm_core::{
        history::{
            library::{IndexedTrack, Metadata},
            smart::Definition,
        },
        smart::*,
    };
    struct Local {
        status: watch::Sender<Status>,
        defs: Mutex<Vec<Definition>>,
        reads: Mutex<Vec<Read>>,
        writes: Mutex<Vec<Write>>,
        changes: watch::Sender<u64>,
        write_gate: Mutex<Option<oneshot::Receiver<Result<(), String>>>>,
        quality: Mutex<Quality>,
    }
    impl Local {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                status: watch::channel(Status {
                    session: Some(1),
                    account: Some("a".repeat(64)),
                    text: "Ready".into(),
                    available: true,
                })
                .0,
                defs: Mutex::new(vec![]),
                reads: Mutex::new(vec![]),
                writes: Mutex::new(vec![]),
                changes: watch::channel(0).0,
                write_gate: Mutex::new(None),
                quality: Mutex::new(Quality::default()),
            })
        }
    }
    impl ListeningHistoryPort for Local {
        fn changes(&self) -> watch::Receiver<u64> {
            self.changes.subscribe()
        }
        fn configure_index(&self, _: bool) {}
        fn refresh_index(&self) {}
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            watch::channel(Default::default()).1
        }
        fn status(&self) -> watch::Receiver<Status> {
            self.status.subscribe()
        }
        fn action(
            &self,
            _: Option<u64>,
            _: String,
            _: crate::listening_history::Action,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async {})
        }
        fn smart_read(
            &self,
            _: Option<u64>,
            _: String,
            request: Read,
            enabled: bool,
            seed: u64,
        ) -> Job<'_, ReadResult> {
            self.reads.lock().unwrap().push(request.clone());
            Box::pin(async move {
                let defs = self.defs.lock().unwrap().clone();
                let rules = match request {
                    Read::List => None,
                    Read::Preview(r) => Some(r),
                    Read::Editor(None) => Some(SmartPlaylist::default()),
                    Read::Editor(Some(id)) | Read::Open(id) => Some(
                        defs.iter()
                            .find(|d| d.id == id)
                            .unwrap()
                            .rules
                            .clone()
                            .unwrap(),
                    ),
                };
                let mut song = track("00000000001");
                song.title = format!("Revision {}", *self.changes.borrow());
                song.artists = vec![
                    ytm_core::models::ArtistRef {
                        name: "First artist".into(),
                        id: None,
                    },
                    ytm_core::models::ArtistRef {
                        name: "Guest artist".into(),
                        id: None,
                    },
                ];
                song.thumbnail = Some("https://i.ytimg.com/vi/00000000001/default.jpg".into());
                let rows = vec![IndexedTrack {
                    metadata: Metadata::from_track(&song).unwrap(),
                    liked: true,
                    in_library_songs: true,
                    playlists: vec![],
                }];
                let evaluation = rules.as_ref().map(|r| {
                    evaluate(
                        &rows,
                        &HashMap::new(),
                        r,
                        100,
                        seed,
                        Quality {
                            history_enabled: enabled,
                            ..self.quality.lock().unwrap().clone()
                        },
                    )
                    .unwrap()
                });
                Ok(ReadResult {
                    definitions: defs,
                    rules,
                    evaluation,
                    built: false,
                    ..Default::default()
                })
            })
        }
        fn smart_write(&self, _: Option<u64>, _: String, request: Write) -> Job<'_, String> {
            self.writes.lock().unwrap().push(request.clone());
            let gate = self.write_gate.lock().unwrap().take();
            Box::pin(async move {
                if let Some(gate) = gate {
                    gate.await.unwrap()?;
                }
                match request {
                    Write::Save { id, rules } => {
                        let mut defs = self.defs.lock().unwrap();
                        let id = id.unwrap_or_else(|| "local-id".into());
                        defs.retain(|d| d.id != id);
                        defs.push(Definition {
                            id: id.clone(),
                            name: rules.name.clone(),
                            rules: Ok(rules),
                        });
                        Ok(id)
                    }
                    Write::Delete(id) => {
                        self.defs.lock().unwrap().retain(|d| d.id != id);
                        Ok(id)
                    }
                    Write::Export { .. } => Ok("synthetic.json".into()),
                }
            })
        }
    }
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;
    async fn step(m: &mut Model) {
        let message = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        m.internal(message);
    }
    fn edit(m: &mut Model, field: &str, index: usize, value: &str) {
        m.command(UiCommand::SmartEdit(
            field.into(),
            index,
            value.into(),
            m.generation,
        ));
    }
    fn action(m: &mut Model, action: HeaderAction) {
        let Section::Header(h) = &m.page.sections[0] else {
            panic!()
        };
        let index = h.actions.iter().position(|a| *a == action).unwrap();
        m.command(UiCommand::HeaderAction(index, m.generation));
    }
    fn editor(m: &Model) -> crate::vm::smart_editor::Editor {
        m.ui.all()
            .into_iter()
            .rev()
            .find_map(|u| {
                if let UiUpdate::SmartEditor(e) = u {
                    Some(e)
                } else {
                    None
                }
            })
            .unwrap()
    }
    #[tokio::test]
    async fn smart_mutations_observe_save_delete_export_errors_overlap_and_fences() {
        for kind in ["save", "delete", "export"] {
            for boundary in ["success", "error", "cancel", "navigation", "epoch"] {
                for smart_first in [false, true] {
                    if boundary == "epoch" && smart_first {
                        continue;
                    }
                    let (mut m, _tx) = model_for_test();
                    m.health.signed_in = true;
                    let port = Local::new();
                    port.defs.lock().unwrap().push(Definition { id: "local-id".into(), name: "Synthetic".into(), rules: Ok(SmartPlaylist::default()) });
                    m.history = Some(port.clone());
                    m.open(if kind == "save" { Route::SmartPlaylistEdit(Some("local-id".into())) } else { Route::SmartPlaylist("local-id".into()) }, Open::Push);
                    step(&mut m).await;
                    m.ui.1.lock().unwrap().clear();
                    if kind == "delete" {
                        action(&mut m, HeaderAction::SmartDelete);
                        action(&mut m, HeaderAction::SmartCancelDelete);
                        assert_eq!(m.mutations, 0);
                        assert!(!m.ui.1.lock().unwrap().iter().any(|r| matches!(r, Recorded::Mutations(..))));
                        action(&mut m, HeaderAction::SmartDelete);
                    }
                    let (release, gate) = oneshot::channel();
                    *port.write_gate.lock().unwrap() = Some(gate);
                    match kind {
                        "save" => m.command(UiCommand::SmartSave(m.generation)),
                        "delete" => action(&mut m, HeaderAction::SmartConfirmDelete),
                        _ => action(&mut m, HeaderAction::SmartExport),
                    }
                    assert_eq!(m.mutations, 1);
                    m.toggle_like("aaaaaaaaaaa");
                    release.send(if boundary == "error" { Err("Synthetic failure".into()) } else { Ok(()) }).unwrap();
                    let (mut wrote, mut liked) = (None, None);
                    while wrote.is_none() || liked.is_none() {
                        let event = tokio::time::timeout(Duration::from_secs(3), m.internal_rx.recv()).await.unwrap().unwrap();
                        match event {
                            Internal::Smart(smart_model::Event::Wrote { .. }) => wrote = Some(event),
                            Internal::LikeDone { .. } => liked = Some(event),
                            other => m.internal(other),
                        }
                    }
                    match boundary {
                        "cancel" if kind == "save" => m.command(UiCommand::SmartCancel(m.generation)),
                        "cancel" if kind == "delete" => action(&mut m, HeaderAction::SmartCancelDelete),
                        "navigation" => m.open(Route::Settings, Open::Push),
                        _ => {},
                    }
                    let (first, second) = if smart_first { (wrote, liked) } else { (liked, wrote) };
                    m.internal(first.unwrap());
                    assert_eq!(m.mutations, 1, "{kind} {boundary} smart_first={smart_first}");
                    // Account transitions normally wait for all writes; inject a stale smart
                    // completion only after the overlapping like has retired.
                    if boundary == "epoch" { m.epoch += 1; }
                    m.internal(second.unwrap());
                    assert_eq!(m.mutations, 0);
                    let counts: Vec<_> = m.ui.1.lock().unwrap().iter().filter_map(|r| match r { Recorded::Mutations(_, n) => Some(*n), _ => None }).collect();
                    assert_eq!(counts, [1,2,1,0], "{kind} {boundary} smart_first={smart_first}");
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn smart_create_edit_preview_playback_delete_never_mutates_remote() {
        let (mut m, _tx) = model_for_test();
        m.health.signed_in = true;
        let port = Local::new();
        m.history = Some(port.clone());
        m.command(UiCommand::Open(Route::Library(LibraryTab::Smart)));
        step(&mut m).await;
        assert!(
            m.page
                .sections
                .iter()
                .any(|s| matches!(s,Section::Status(t) if t.starts_with("Create a smart")))
        );
        action(&mut m, HeaderAction::SmartNew);
        step(&mut m).await;
        assert_eq!(m.page.title, "New smart playlist");
        edit(&mut m, "name", 0, "Favorites");
        edit(&mut m, "add", 0, "");
        tokio::time::advance(Duration::from_millis(299)).await;
        tokio::task::yield_now().await;
        assert!(
            !port
                .reads
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, Read::Preview(_)))
        );
        tokio::time::advance(Duration::from_millis(301)).await;
        while !editor(&m).preview.contains("1 songs match") {
            step(&mut m).await;
        }
        m.command(UiCommand::SmartSave(m.generation));
        while !matches!(m.page.route, Route::SmartPlaylist(_)) {
            step(&mut m).await;
        }
        step(&mut m).await;
        action(&mut m, HeaderAction::Play);
        action(&mut m, HeaderAction::Shuffle);
        action(&mut m, HeaderAction::SmartAdd);
        let commands = m.player.commands.lock().unwrap().clone();
        assert!(
            commands
                .iter()
                .any(|c| c.starts_with("PlayNow") && c.contains("00000000001"))
        );
        assert!(commands.iter().any(|c| c == "SetShuffle(true)"));
        assert!(
            commands
                .iter()
                .any(|c| c.starts_with("Add(") && c.contains("00000000001"))
        );
        drop(commands);
        let row = Row::from_track(&track("00000000001"));
        for a in [
            MenuAction::Like,
            MenuAction::AddToPlaylist,
            MenuAction::RemoveFromPlaylist,
        ] {
            m.menu(a, row.clone(), None);
        }
        assert!(m.browse.calls().is_empty());
        action(&mut m, HeaderAction::SmartEdit);
        step(&mut m).await;
        assert_eq!(editor(&m).name, "Favorites");
        assert_eq!(m.page.title, "Edit smart playlist");
        edit(&mut m, "name", 0, "Renamed");
        edit(&mut m, "field", 0, "4");
        edit(&mut m, "value", 0, "Revision");
        let previews = port
            .reads
            .lock()
            .unwrap()
            .iter()
            .filter(|r| matches!(r, Read::Preview(_)))
            .count();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(299)).await;
        assert_eq!(
            port.reads
                .lock()
                .unwrap()
                .iter()
                .filter(|r| matches!(r, Read::Preview(_)))
                .count(),
            previews
        );
        tokio::time::advance(Duration::from_millis(1)).await;
        while !editor(&m).preview.contains("1 songs match") {
            step(&mut m).await;
        }
        assert!(
            editor(&m)
                .preview
                .contains("Revision 0 · First artist, Guest artist · Title contains 'revision'")
        );
        m.command(UiCommand::SmartSave(m.generation));
        while !matches!(m.page.route, Route::SmartPlaylist(_)) {
            step(&mut m).await;
        }
        step(&mut m).await;
        assert_eq!(m.page.title, "Renamed");
        assert_eq!(
            port.defs.lock().unwrap()[0]
                .rules
                .as_ref()
                .unwrap()
                .root
                .items,
            vec![Node::Condition(Condition::Title {
                op: TitleOp::Contains,
                text: "Revision".into()
            })]
        );
        action(&mut m, HeaderAction::SmartDelete);
        assert_eq!(port.defs.lock().unwrap().len(), 1);
        action(&mut m, HeaderAction::SmartCancelDelete);
        action(&mut m, HeaderAction::SmartDelete);
        action(&mut m, HeaderAction::SmartConfirmDelete);
        while !matches!(m.page.route, Route::Library(LibraryTab::Smart)) {
            step(&mut m).await;
        }
        assert!(port.defs.lock().unwrap().is_empty());
        assert!(m.browse.calls().is_empty());
    }
    #[tokio::test(start_paused = true)]
    async fn smart_scope_states_stale_results_and_ten_second_debounce() {
        let (mut m, _tx) = model_for_test();
        let port = Local::new();
        m.history = Some(port.clone());
        m.command(UiCommand::Open(Route::Library(LibraryTab::Smart)));
        assert!(matches!(&m.page.sections[0],Section::Status(t) if t.contains("Sign in")));
        assert!(port.reads.lock().unwrap().is_empty());
        m.health.signed_in = true;
        port.status
            .send_modify(|s| s.account = Some("pending:1".into()));
        m.command(UiCommand::Open(Route::Library(LibraryTab::Smart)));
        assert!(matches!(&m.page.sections[0],Section::Status(t) if t.contains("Waiting")));
        port.status
            .send_modify(|s| s.account = Some("a".repeat(64)));
        m.smart_changed();
        step(&mut m).await;
        let count = port.reads.lock().unwrap().len();
        for _ in 0..5 {
            m.smart_changed();
        }
        tokio::time::advance(Duration::from_secs(9)).await;
        tokio::task::yield_now().await;
        assert_eq!(port.reads.lock().unwrap().len(), count);
        tokio::time::advance(Duration::from_secs(1)).await;
        step(&mut m).await;
        step(&mut m).await;
        assert_eq!(port.reads.lock().unwrap().len(), count + 1);
        m.command(UiCommand::Open(Route::SmartPlaylistEdit(None)));
        tokio::task::yield_now().await;
        let late = m.internal_rx.recv().await.unwrap();
        port.status
            .send_modify(|s| s.account = Some("b".repeat(64)));
        m.smart_changed();
        let before = m.ui.all();
        m.internal(late);
        assert_eq!(m.ui.all(), before);
        assert_eq!(editor(&m).preview, "Loading…");
    }
    #[tokio::test(start_paused = true)]
    async fn a_new_evaluation_discards_an_older_completion_in_the_same_scope() {
        let (mut m, _tx) = model_for_test();
        m.health.signed_in = true;
        let port = Local::new();
        m.history = Some(port);
        m.command(UiCommand::Open(Route::Library(LibraryTab::Smart)));
        let older = m.internal_rx.recv().await.unwrap();
        m.smart_changed();
        tokio::time::advance(Duration::from_secs(10)).await;
        step(&mut m).await;
        step(&mut m).await;
        let updates = m.ui.all();
        m.internal(older);
        assert_eq!(m.ui.all(), updates);
    }

    #[tokio::test]
    async fn smart_page_shows_artists_artwork_and_data_notes_once() {
        let (mut m, _tx) = model_for_test();
        m.health.signed_in = true;
        let port = Local::new();
        port.defs.lock().unwrap().push(Definition {
            id: "local-id".into(),
            name: "Saved".into(),
            rules: Ok(SmartPlaylist::default()),
        });
        *port.quality.lock().unwrap() = Quality {
            index_partial_sources: 2,
            recording_since: Some(100),
            ..Default::default()
        };
        m.history = Some(port.clone());
        m.command(UiCommand::Open(Route::SmartPlaylist("local-id".into())));
        step(&mut m).await;
        let Section::Header(h) = &m.page.sections[0] else {
            panic!()
        };
        assert_eq!(h.subtitle, "1 songs");
        assert_eq!(
            h.thumbnail.as_deref(),
            Some("https://i.ytimg.com/vi/00000000001/default.jpg")
        );
        let warnings: Vec<_> = m
            .page
            .sections
            .iter()
            .filter_map(|s| match s {
                Section::Warning(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(warnings.len(), 3);
        assert!(warnings[0].contains("2 sources incomplete"));
        assert!(warnings[1].starts_with("Play counts since "));
        assert!(warnings[2].starts_with("Listening history is off"));
        assert!(m.page.sections.iter().any(|s| matches!(s, Section::Rows { rows, .. } if rows[0].subtitle == "First artist, Guest artist · All indexed songs")));
        *port.quality.lock().unwrap() = Quality {
            index_complete: true,
            ..Default::default()
        };
        m.settings.listening_history = true;
        m.command(UiCommand::Open(Route::SmartPlaylist("local-id".into())));
        step(&mut m).await;
        assert!(
            !m.page
                .sections
                .iter()
                .any(|s| matches!(s, Section::Warning(_)))
        );
    }

    async fn settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }
    fn current_page(ui: &FakeUi) -> PageView {
        ui.all()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::Page(p) => Some(p),
                _ => None,
            })
            .unwrap()
    }
    fn send_action(tx: &mpsc::UnboundedSender<UiCommand>, ui: &FakeUi, action: HeaderAction) {
        let page = current_page(ui);
        let FlatRow::Header(h) = &page.rows[0] else {
            panic!()
        };
        let index = h.actions.iter().position(|a| *a == action).unwrap();
        tx.send(UiCommand::HeaderAction(index, page.generation))
            .unwrap();
    }
    // Port of the reviewer's actor probe: notifications enter through run()'s watch subscription.
    async fn watch_refresh_across_write(kind: &str, change_before: bool, fail: bool) {
        let (mut m, tx) = model_for_test();
        m.settings.listening_history = true;
        let port = Local::new();
        port.defs.lock().unwrap().push(Definition {
            id: "local-id".into(),
            name: "Saved".into(),
            rules: Ok(SmartPlaylist {
                name: "Saved".into(),
                ..Default::default()
            }),
        });
        m.history = Some(port.clone());
        let ui = m.ui.clone();
        let job = tokio::spawn(m.run());
        settle().await;
        tx.send(UiCommand::Open(Route::SmartPlaylist("local-id".into())))
            .unwrap();
        settle().await;
        assert!(
            current_page(&ui)
                .rows
                .iter()
                .any(|r| matches!(r, FlatRow::Row { row, .. } if row.title == "Revision 0"))
        );
        if kind == "save" {
            send_action(&tx, &ui, HeaderAction::SmartEdit);
            settle().await;
            tokio::time::advance(Duration::from_millis(300)).await;
            settle().await;
        }
        let before = port.reads.lock().unwrap().len();
        if change_before {
            port.changes.send_modify(|v| *v += 1);
            settle().await;
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        let (release, gate) = oneshot::channel();
        let mut release = Some(release);
        *port.write_gate.lock().unwrap() = Some(gate);
        match kind {
            "export" => send_action(&tx, &ui, HeaderAction::SmartExport),
            "delete" => {
                send_action(&tx, &ui, HeaderAction::SmartDelete);
                settle().await;
                send_action(&tx, &ui, HeaderAction::SmartConfirmDelete);
            }
            "save" => tx
                .send(UiCommand::SmartSave(current_page(&ui).generation))
                .unwrap(),
            _ => unreachable!(),
        }
        settle().await;
        assert_eq!(port.writes.lock().unwrap().len(), 1);
        if !change_before {
            port.changes.send_modify(|v| *v += 1);
            settle().await;
        }
        if kind == "export" && !fail {
            release.take().unwrap().send(Ok(())).unwrap();
            settle().await;
        }
        tokio::time::advance(Duration::from_secs(8)).await;
        settle().await;
        assert_eq!(port.reads.lock().unwrap().len(), before);
        tokio::time::advance(Duration::from_secs(1)).await;
        settle().await;
        assert_eq!(
            port.reads.lock().unwrap().len(),
            before + 1,
            "{kind}: refresh lost while writing"
        );
        if kind == "save" {
            assert!(
                ui.all()
                    .iter()
                    .rev()
                    .find_map(|u| match u {
                        UiUpdate::SmartEditor(e) => Some(&e.preview),
                        _ => None,
                    })
                    .unwrap()
                    .contains("Revision 1")
            );
        } else {
            assert!(
                current_page(&ui)
                    .rows
                    .iter()
                    .any(|r| matches!(r, FlatRow::Row { row, .. } if row.title == "Revision 1"))
            );
        }
        if let Some(release) = release {
            release
                .send(if fail {
                    Err("Synthetic write failure".into())
                } else {
                    Ok(())
                })
                .unwrap();
        }
        settle().await;
        if fail {
            // A subsequent change must also survive the failed completion.
            port.changes.send_modify(|v| *v += 1);
            settle().await;
            tokio::time::advance(Duration::from_secs(10)).await;
            settle().await;
            assert_eq!(port.reads.lock().unwrap().len(), before + 2);
        }
        drop(tx);
        job.await.unwrap();
    }
    #[tokio::test(start_paused = true)]
    async fn exporting_must_not_cancel_a_pending_history_reevaluation() {
        watch_refresh_across_write("export", true, false).await;
    }
    #[tokio::test(start_paused = true)]
    async fn watch_changes_survive_every_write_and_failed_completion() {
        for kind in ["export", "save", "delete"] {
            for before in [false, true] {
                for fail in [false, true] {
                    watch_refresh_across_write(kind, before, fail).await;
                }
            }
        }
    }
    #[tokio::test(start_paused = true)]
    async fn smart_refreshes_and_delete_confirmation_keep_the_visit() {
        let (mut m, _tx) = model_for_test();
        m.health.signed_in = true;
        let port = Local::new();
        port.defs.lock().unwrap().push(Definition {
            id: "local-id".into(),
            name: "Saved".into(),
            rules: Ok(SmartPlaylist::default()),
        });
        m.history = Some(port.clone());
        m.command(UiCommand::Open(Route::SmartPlaylist("local-id".into())));
        step(&mut m).await;
        let visit = current_page(&m.ui).visit;
        let from = m.ui.pages().len();
        m.smart_changed();
        tokio::time::advance(Duration::from_secs(10)).await;
        step(&mut m).await;
        step(&mut m).await;
        let refreshed = m.ui.pages().len();
        assert!(refreshed > from, "no derived refresh");
        action(&mut m, HeaderAction::SmartDelete);
        action(&mut m, HeaderAction::SmartCancelDelete);
        let pages = m.ui.pages().split_off(from);
        assert_eq!(pages.len(), refreshed - from + 2);
        assert!(pages.iter().all(|p| p.visit == visit));
    }
}
