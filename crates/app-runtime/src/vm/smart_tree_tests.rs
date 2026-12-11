mod smart_tree_tests {
    //! The nested tree editor through AppModel (GPUI path) and the untouched Slint path.
    use super::*;
    use crate::{
        listening_history::Status,
        smart_playlists::{Job, Read, ReadResult, Write},
        vm::{
            ports::ListeningHistoryPort,
            smart_tree::{Command, Op, Place, RowKind},
        },
    };
    use ytm_core::{
        history::{
            library::{IndexedTrack, Metadata},
            smart::Definition,
        },
        smart::*,
    };
    struct Local {
        index: watch::Sender<crate::library_index::Status>,
        status: watch::Sender<Status>,
        defs: Mutex<Vec<Definition>>,
        reads: Mutex<Vec<Read>>,
        writes: Mutex<Vec<Write>>,
        changes: watch::Sender<u64>,
    }
    impl ListeningHistoryPort for Local {
        fn changes(&self) -> watch::Receiver<u64> {
            self.changes.subscribe()
        }
        fn configure_index(&self, _: bool) {}
        fn refresh_index(&self) {}
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            self.index.subscribe()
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
            _: bool,
            seed: u64,
        ) -> Job<'_, ReadResult> {
            self.reads.lock().unwrap().push(request.clone());
            Box::pin(async move {
                let defs = self.defs.lock().unwrap().clone();
                let rules = match request {
                    Read::List => None,
                    Read::Preview(r) => Some(r),
                    Read::Editor(None) => Some(SmartPlaylist::default()),
                    Read::Editor(Some(id)) | Read::Open(id) => defs
                        .iter()
                        .find(|d| d.id == id)
                        .map(|d| d.rules.clone().unwrap()),
                };
                let rows: Vec<IndexedTrack> = [("00000000001", "A", true), ("00000000002", "B", false)]
                    .iter()
                    .map(|(id, artist, liked)| {
                        let mut song = track(id);
                        song.artists = vec![ytm_core::models::ArtistRef {
                            name: (*artist).into(),
                            id: None,
                        }];
                        IndexedTrack {
                            metadata: Metadata::from_track(&song).unwrap(),
                            liked: *liked,
                            in_library_songs: true,
                            playlists: vec!["PLroad".into()],
                        }
                    })
                    .collect();
                let evaluation = rules.as_ref().map(|r| {
                    evaluate(&rows, &HashMap::new(), r, 100, seed, Quality::default()).unwrap()
                });
                Ok(ReadResult {
                    definitions: defs,
                    rules,
                    evaluation,
                    playlists: vec![("PLroad".into(), "Road trip".into())],
                    ..Default::default()
                })
            })
        }
        fn smart_write(&self, _: Option<u64>, _: String, request: Write) -> Job<'_, String> {
            self.writes.lock().unwrap().push(request.clone());
            Box::pin(async move {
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
                    Write::Delete(id) => Ok(id),
                    Write::Export { .. } => Ok("synthetic.json".into()),
                }
            })
        }
    }
    type Model = AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>;
    include!("smart_assist_tests.rs");
    fn nested() -> SmartPlaylist {
        let artist = |text: &str| {
            Node::Condition(Condition::Artist {
                op: ArtistOp::Is,
                text: text.into(),
            })
        };
        SmartPlaylist {
            name: "Nested".into(),
            root: Group {
                mode: Mode::All,
                items: vec![
                    Node::Condition(Condition::Liked { value: true }),
                    Node::Group(Group {
                        mode: Mode::Any,
                        items: vec![
                            artist("A"),
                            Node::Group(Group {
                                mode: Mode::All,
                                items: vec![
                                    artist("B"),
                                    Node::Condition(Condition::InPlaylist {
                                        playlist_id: "PLroad".into(),
                                        negate: false,
                                    }),
                                ],
                            }),
                        ],
                    }),
                ],
            },
            sort: Sort::MostPlayed,
            limit: Some(25),
            ..Default::default()
        }
    }
    async fn opened(tree: bool, rules: SmartPlaylist) -> (Model, Arc<Local>) {
        let (m, _tx) = model_for_test();
        let mut m = if tree { m.with_smart_tree() } else { m };
        m.health.signed_in = true;
        let port = Arc::new(Local {
            index:watch::channel(Default::default()).0,
            status: watch::channel(Status {
                session: Some(1),
                account: Some("a".repeat(64)),
                text: "Ready".into(),
                available: true,
            })
            .0,
            defs: Mutex::new(vec![Definition {
                id: "local-id".into(),
                name: rules.name.clone(),
                rules: Ok(rules),
            }]),
            reads: Mutex::new(vec![]),
            writes: Mutex::new(vec![]),
            changes: watch::channel(0).0,
        });
        m.history = Some(port.clone());
        m.command(UiCommand::Open(Route::SmartPlaylistEdit(Some(
            "local-id".into(),
        ))));
        step(&mut m).await;
        (m, port)
    }
    async fn step(m: &mut Model) {
        let message = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        m.internal(message);
    }
    fn editor(m: &Model) -> crate::vm::smart_editor::Editor {
        m.ui.all()
            .into_iter()
            .rev()
            .find_map(|u| match u {
                UiUpdate::SmartEditor(e) => Some(e),
                _ => None,
            })
            .unwrap()
    }
    async fn reopen(m: &mut Model) {
        m.command(UiCommand::Open(Route::SmartPlaylistEdit(Some(
            "local-id".into(),
        ))));
        while editor(m).tree.is_none() {
            step(m).await;
        }
    }
    fn send(m: &mut Model, op: Op, seq: u64) {
        let instance = editor(m).tree.map_or(0, |t| t.instance);
        m.command(UiCommand::SmartTree(
            Command { op, seq, instance },
            m.generation,
        ));
    }
    fn row_id(m: &Model, label: &str) -> u64 {
        editor(m)
            .tree
            .unwrap()
            .rows
            .iter()
            .find(|r| r.label.starts_with(label))
            .unwrap_or_else(|| panic!("no row {label}"))
            .id
    }
    async fn save(m: &mut Model, port: &Local) -> SmartPlaylist {
        let writes = port.writes.lock().unwrap().len();
        m.command(UiCommand::SmartSave(m.generation));
        while port.writes.lock().unwrap().len() == writes
            || !matches!(m.page.route, Route::SmartPlaylist(_))
        {
            step(m).await;
        }
        match port.writes.lock().unwrap().last().unwrap() {
            Write::Save { rules, .. } => rules.clone(),
            _ => panic!("not a save"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn slint_path_keeps_the_flat_editor_notice_and_ignores_tree_commands() {
        let (mut m, port) = opened(false, nested()).await;
        let before = editor(&m);
        assert!(before.tree.is_none());
        assert_eq!(before.nested.as_ref(), Some(&nested().root));
        let updates = m.ui.all().len();
        send(&mut m, Op::AddCondition { group: 1 }, 1);
        send(&mut m, Op::Name("Tree".into()), 2);
        // Nothing applies and nothing is published.
        assert_eq!(m.ui.all().len(), updates);
        assert_eq!(editor(&m), before);
        assert_eq!(save(&mut m, &port).await, nested());
    }

    #[tokio::test(start_paused = true)]
    async fn untouched_and_metadata_only_saves_keep_the_nested_tree() {
        let (mut m, port) = opened(true, nested()).await;
        let e = editor(&m);
        let tree = e.tree.as_ref().unwrap();
        assert!(e.can_save && e.error.is_empty() && tree.error.is_none());
        assert_eq!(tree.group().unwrap(), nested().root);
        assert_eq!(save(&mut m, &port).await, nested());
        // Name, limit (tree commands) and sort (the existing command) only.
        reopen(&mut m).await;
        send(&mut m, Op::Name("Renamed".into()), 3);
        send(&mut m, Op::Limit("7".into()), 4);
        m.command(UiCommand::SmartEdit("sort".into(), 0, "0".into(), m.generation));
        let tree = editor(&m).tree.unwrap();
        assert_eq!((tree.name_seq, tree.limit_seq), (3, 4));
        let saved = save(&mut m, &port).await;
        assert_eq!(saved.root, nested().root);
        assert_eq!(
            (saved.name.as_str(), saved.limit, saved.sort),
            ("Renamed", Some(7), Sort::Random)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn nested_edits_preview_save_reopen_and_edit_again() {
        let (mut m, port) = opened(true, nested()).await;
        let visit = m.seq;
        let route = m.page.route.clone();
        let pages = m.ui.pages().len();
        // Add a group to group 2, change its mode, move the liked condition into group 2,
        // remove artist A, and edit B's value.
        let group2 = row_id(&m, "Group 2");
        send(&mut m, Op::AddGroup { group: group2 }, 1);
        let new_group = editor(&m).tree.unwrap().focus.unwrap().node;
        send(
            &mut m,
            Op::Mode {
                group: new_group,
                mode: Mode::Any,
            },
            2,
        );
        let liked = row_id(&m, "Condition 1 of 2 in group 1");
        let into = editor(&m)
            .tree
            .unwrap()
            .rows
            .iter()
            .find(|r| r.id == liked)
            .unwrap()
            .moves
            .iter()
            .find(|(label, _)| label == "Move into group 2 (below)")
            .unwrap()
            .1
            .clone();
        send(&mut m, into, 3);
        let a = row_id(&m, "Condition 2 of 4 in group 2");
        send(&mut m, Op::Remove { node: a }, 4);
        let b = row_id(&m, "Condition 1 of 2 in group 3");
        send(
            &mut m,
            Op::Value {
                node: b,
                field: 3,
                value: "B side".into(),
            },
            5,
        );
        let e = editor(&m);
        assert_eq!(e.preview, "Evaluating…");
        assert!(e.can_save, "{}", e.error);
        // Same destination: no page render, same visit, no navigation.
        assert_eq!(
            (m.seq, &m.page.route, m.ui.pages().len()),
            (visit, &route, pages)
        );
        tokio::time::advance(Duration::from_millis(300)).await;
        while !editor(&m).preview.contains("songs match") {
            step(&mut m).await;
        }
        let expected = Group {
            mode: Mode::All,
            items: vec![Node::Group(Group {
                mode: Mode::Any,
                items: vec![
                    Node::Condition(Condition::Liked { value: true }),
                    Node::Group(Group {
                        mode: Mode::All,
                        items: vec![
                            Node::Condition(Condition::Artist {
                                op: ArtistOp::Is,
                                text: "B side".into(),
                            }),
                            Node::Condition(Condition::InPlaylist {
                                playlist_id: "PLroad".into(),
                                negate: false,
                            }),
                        ],
                    }),
                    Node::Group(Group {
                        mode: Mode::Any,
                        items: vec![Node::Condition(Condition::Liked { value: true })],
                    }),
                ],
            })],
        };
        assert!(port.reads.lock().unwrap().iter().any(
            |r| matches!(r, Read::Preview(rules) if rules.root == expected)
        ));
        assert_eq!(save(&mut m, &port).await.root, expected);
        reopen(&mut m).await;
        let tree = editor(&m).tree.unwrap();
        assert_eq!(tree.group().unwrap(), expected);
        // Ids are issued again for the new editor instance, from 1 in pre-order.
        assert_eq!(tree.rows[0].id, 1);
        let group3 = row_id(&m, "Group 3");
        send(&mut m, Op::Remove { node: group3 }, 1);
        assert_eq!(save(&mut m, &port).await.root.items[0], {
            let Node::Group(mut g) = expected.items[0].clone() else {
                unreachable!()
            };
            g.items.remove(1);
            Node::Group(g)
        });
    }

    #[tokio::test(start_paused = true)]
    async fn a_tree_edit_fences_an_older_preview_and_stale_generations_drop() {
        let (mut m, port) = opened(true, nested()).await;
        // The preview scheduled on open starts after its debounce.
        tokio::time::advance(Duration::from_millis(300)).await;
        step(&mut m).await;
        let older = m.internal_rx.recv().await.unwrap();
        send(&mut m, Op::Mode { group: 1, mode: Mode::Any }, 1);
        let updates = m.ui.all();
        m.internal(older);
        assert_eq!(m.ui.all(), updates, "a stale preview applied to a newer tree");
        assert_eq!(editor(&m).preview, "Evaluating…");
        // A command from an older page generation does nothing to the editor (the existing
        // stale-command toast is all it gets).
        let shown = editor(&m);
        let generation = m.generation;
        m.command(UiCommand::SmartTree(
            Command {
                op: Op::Mode {
                    group: 1,
                    mode: Mode::All,
                },
                seq: 2,
                instance: shown.tree.as_ref().unwrap().instance,
            },
            generation.wrapping_sub(1),
        ));
        assert_eq!(editor(&m), shown);
        assert!(matches!(m.ui.all().last(), Some(UiUpdate::Toast(Some(_)))));
        // A move whose place no longer matches does nothing, and still revalidates.
        send(
            &mut m,
            Op::Move {
                node: 2,
                from: Place {
                    parent: 1,
                    index: 1,
                },
                to: Place {
                    parent: 1,
                    index: 0,
                },
            },
            3,
        );
        assert_eq!(
            editor(&m).tree.unwrap().group().unwrap().items,
            nested().root.items
        );
        // While a save is in flight, tree edits are ignored like every other edit.
        m.command(UiCommand::SmartSave(m.generation));
        let during = editor(&m);
        send(&mut m, Op::AddCondition { group: 1 }, 4);
        assert_eq!(editor(&m).tree, during.tree);
        while !matches!(m.page.route, Route::SmartPlaylist(_)) {
            step(&mut m).await;
        }
        let Some(Write::Save { rules, .. }) = port.writes.lock().unwrap().last().cloned() else {
            panic!()
        };
        assert_eq!(rules.root.mode, Mode::Any);
        assert!(matches!(
            editor(&m).tree.unwrap().rows[0].kind,
            RowKind::Group { mode: Mode::Any, .. }
        ));
    }

    // Fix round 1 (audit P115E-R1-002/003).

    #[tokio::test(start_paused = true)]
    async fn p115e_r1_002_account_changes_keep_the_frontend_tree_capability() {
        for tree in [true, false] {
            let (mut m, _port) = opened(tree, nested()).await;
            assert_eq!(editor(&m).tree.is_some(), tree);
            // A sign-out, a sign-in and an account switch all reset the account state.
            m.internal(Internal::SignedOut(Ok(())));
            m.internal(Internal::SignedIn(Ok(())));
            m.internal(Internal::SignedIn(Ok(())));
            m.command(UiCommand::Open(Route::SmartPlaylistEdit(Some(
                "local-id".into(),
            ))));
            while !editor(&m).existing {
                step(&mut m).await;
            }
            // GPUI keeps its tree editor; Slint's stays off.
            assert_eq!(editor(&m).tree.is_some(), tree);
            if tree {
                assert_eq!(editor(&m).rules().unwrap(), nested().normalized().unwrap());
            } else {
                assert_eq!(editor(&m).nested, Some(nested().root));
            }
        }
    }

    /// A tree command for an earlier editor instance, sent with the current page generation.
    fn stale(m: &mut Model, instance: u64, op: Op) {
        m.command(UiCommand::SmartTree(
            Command {
                op,
                seq: 9000,
                instance,
            },
            m.generation,
        ));
    }
    async fn reloaded(m: &mut Model) {
        while editor(m).tree.is_none() || !editor(m).existing {
            step(m).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn p115e_r1_003_old_editor_instance_commands_never_act_on_a_new_instance() {
        let (mut m, port) = opened(true, nested()).await;
        let first = editor(&m).tree.unwrap().instance;
        // The old instance's ids 1..=6 exist again in every new instance of the same tree.
        let old_ops = || {
            vec![
                Op::Remove { node: 2 },
                Op::Remove { node: 3 },
                Op::Value {
                    node: 4,
                    field: 3,
                    value: "old".into(),
                },
                Op::Move {
                    node: 2,
                    from: Place {
                        parent: 1,
                        index: 0,
                    },
                    to: Place {
                        parent: 1,
                        index: 1,
                    },
                },
                Op::Mode {
                    group: 1,
                    mode: Mode::Any,
                },
                Op::Name("Old name".into()),
                Op::Limit("3".into()),
            ]
        };
        let check = |m: &mut Model, old: u64| {
            let before = editor(m);
            let instance = before.tree.as_ref().unwrap().instance;
            assert_ne!(instance, old);
            let updates = m.ui.all().len();
            for op in old_ops() {
                stale(m, old, op);
            }
            assert_eq!(m.ui.all().len(), updates, "stale commands republished the editor");
            assert_eq!(editor(m), before);
            instance
        };
        // Retry on the same page and visit.
        send(&mut m, Op::Name("Draft".into()), 1);
        let visit = m.visit;
        m.command(UiCommand::Retry);
        reloaded(&mut m).await;
        assert_eq!(m.visit, visit, "Retry reloads within the same visit");
        assert_eq!(editor(&m).name, "Nested", "Retry reloads the stored name");
        let second = check(&mut m, first);
        // Another definition.
        port.defs.lock().unwrap().push(Definition {
            id: "other-id".into(),
            name: "Other".into(),
            rules: Ok(nested()),
        });
        m.command(UiCommand::Open(Route::SmartPlaylistEdit(Some("other-id".into()))));
        reloaded(&mut m).await;
        let third = check(&mut m, second);
        check(&mut m, first);
        // Cancel, then open the editor again.
        m.command(UiCommand::SmartCancel(m.generation));
        m.command(UiCommand::Open(Route::SmartPlaylistEdit(Some("local-id".into()))));
        reloaded(&mut m).await;
        let fourth = check(&mut m, third);
        // The current instance still applies, and Save stores what it holds.
        send(&mut m, Op::Name("Current".into()), 2);
        assert_eq!(editor(&m).name, "Current");
        assert_eq!(editor(&m).tree.unwrap().instance, fourth);
        m.command(UiCommand::SmartSave(m.generation));
        while !matches!(m.page.route, Route::SmartPlaylist(_)) {
            step(&mut m).await;
        }
        let Some(Write::Save { rules, .. }) = port.writes.lock().unwrap().last().cloned() else {
            panic!()
        };
        assert_eq!(
            rules,
            SmartPlaylist {
                name: "Current".into(),
                ..nested()
            }
            .normalized()
            .unwrap()
        );
    }
}
