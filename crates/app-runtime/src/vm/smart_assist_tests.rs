#[cfg(test)]
mod playlist_ai {
    use super::*;
    use crate::{
        dj_prompts::tests::{config, envelope, mock},
        vm::model::smart_assist::{self, Action},
    };
    use serde_json::{Value, json};

    mod ordering {
        use super::*;
        include!("smart_assist_ordering_tests.rs");
    }

    fn cmd(m: &Model, action: Action) -> UiCommand {
        let e = editor(m);
        UiCommand::SmartAssist(smart_assist::Command::from_view(&e, action), m.generation)
    }
    fn prompt(m: &mut Model, text: &str) {
        let e = editor(m);
        m.command(UiCommand::SmartPrompt(
            smart_assist::Prompt {
                instance: e.tree.unwrap().instance,
                seq: e.assistant.unwrap().prompt_seq + 1,
                text: text.into(),
            },
            m.generation,
        ));
    }
    async fn reply(m: &mut Model) -> Internal {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let e = m.internal_rx.recv().await.unwrap();
                if matches!(e, Internal::Smart(smart_model::Event::Assistant { .. })) {
                    return e;
                }
                m.internal(e);
            }
        })
        .await
        .unwrap()
    }
    async fn reviewed(m: &mut Model) {
        while !editor(m).assistant.unwrap().ready {
            step(m).await;
        }
    }
    async fn start(
        create: bool,
        edits: Value,
        text: &str,
        names: bool,
        rules: bool,
    ) -> (Model, Arc<Local>, Value, Internal) {
        let (mut m, port) = opened(true, nested()).await;
        let (url, rx, server) = mock(
            "200 OK",
            "",
            envelope(&json!({"version":1,"edits":edits}).to_string()),
            Duration::ZERO,
        );
        m.settings.dj_prompts = config(url);
        m.settings.dj_prompts.send_tag_names = true;
        if create {
            m.open(Route::SmartPlaylistEdit(None), Open::Push);
            step(&mut m).await;
        } else {
            send(&mut m, Op::Name("Unsaved draft".into()), 1);
        }
        m.command(cmd(&m, Action::Open));
        if names {
            m.command(cmd(&m, Action::Names(true)));
        }
        if rules {
            m.command(cmd(&m, Action::Rules(true)));
        }
        prompt(&mut m, text);
        m.command(cmd(&m, Action::Interpret));
        let event = reply(&mut m).await;
        let wire = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        let body = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
        (m, port, body, event)
    }
    #[tokio::test]
    async fn valid_provider_reply_that_omits_the_named_artist_keeps_the_draft() {
        let (mut m, port, _, reply) = start(
            true,
            json!([{"require":{"liked":true}}]),
            r#"Liked songs by either "Alice" or "Energy"."#,
            false,
            false,
        )
        .await;
        let before = editor(&m).rules().unwrap();
        m.internal(reply);
        let after = editor(&m);
        assert_eq!(after.rules().unwrap(), before);
        let assist = after.assistant.unwrap();
        assert!(assist.open && !assist.reviewing && !assist.busy);
        assert!(assist.message.contains("omitted a requested name"));
        assert!(port.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn named_alternatives_require_both_requested_artists() {
        let (mut create, create_port, _, partial) = start(
            true,
            json!([{"require":{"artist_is":"Energy"}}]),
            r#"Songs by either "Alice" or "Energy"."#,
            false,
            false,
        )
        .await;
        let original = editor(&create).rules().unwrap();
        create.internal(partial);
        let after = editor(&create);
        assert_eq!(after.rules().unwrap(), original);
        assert!(!after.assistant.unwrap().reviewing);
        assert!(create_port.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn explicit_playlist_rename_changes_only_the_draft_name() {
        let (mut refine, refine_port, _, rename) = start(
            false,
            json!([{"name":"High Energy"}]),
            r#"Set the playlist name to "High Energy"."#,
            false,
            false,
        )
        .await;
        let original = editor(&refine).rules().unwrap();
        refine.internal(rename);
        let proposed = editor(&refine);
        assert!(proposed.assistant.as_ref().unwrap().reviewing);
        let updated = proposed.rules().unwrap();
        assert_eq!(updated.name, "High Energy");
        assert_eq!(updated.root, original.root);
        assert_eq!(
            (updated.sort, updated.limit),
            (original.sort, original.limit)
        );
        refine.command(cmd(&refine, Action::Cancel));
        assert_eq!(editor(&refine).rules().unwrap(), original);
        assert!(refine_port.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn unrequested_sort_and_limit_on_rename_leave_the_current_draft_intact() {
        let (mut m, port, _, response) = start(
            false,
            json!([{"name":"High Energy"},{"sort":"least_played"},{"limit":25}]),
            r#"Set the playlist name to "High Energy". Keep existing rules, sort, and limit."#,
            false,
            false,
        )
        .await;
        let original = editor(&m).rules().unwrap();
        m.internal(response);
        let after = editor(&m);
        assert_eq!(after.rules().unwrap(), original);
        assert!(!after.assistant.unwrap().reviewing);
        assert!(port.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn inclusive_artist_review_rejects_a_reply_that_excludes_collaborations() {
        let prompt = r#"Add an OR group for these two artists: "Alice" and "Energy"."#;
        let requested = json!({"require":{"any":[{"artist_is":"Alice"},{"artist_is":"Energy"}]}});
        let exclusive =
            json!({"require":{"any":[{"artist_is_not":"Alice"},{"artist_is_not":"Energy"}]}});
        for (edits, accepted) in [
            (json!([requested]), true),
            (json!([requested, exclusive]), false),
        ] {
            let (mut m, port, _, response) = start(true, edits, prompt, false, false).await;
            let before = editor(&m).rules().unwrap();
            m.internal(response);
            let e = editor(&m);
            assert_eq!(e.assistant.as_ref().unwrap().reviewing, accepted);
            if !accepted {
                assert_eq!(e.rules().unwrap(), before);
            }
            assert!(port.writes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn rename_can_prohibit_sort_changes_and_preserve_the_existing_liked_rule() {
        let prompt = r#"Set the playlist name to "High Energy". Keep the existing liked rule. Do not change the sort to random."#;
        let rename = json!({"name":"High Energy"});
        for (edits, accepted) in [
            (json!([rename]), true),
            (json!([rename, {"sort":"random"}]), false),
            (json!([rename, {"require":{"liked":false}}]), false),
        ] {
            let (mut m, port, _, response) = start(false, edits, prompt, false, false).await;
            let mut expected = editor(&m).rules().unwrap();
            m.internal(response);
            let e = editor(&m);
            assert_eq!(e.assistant.as_ref().unwrap().reviewing, accepted);
            if accepted {
                expected.name = "High Energy".into();
            }
            assert_eq!(e.rules().unwrap(), expected);
            assert!(port.writes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn duration_and_limit_must_both_reach_refine_review() {
        let prompt = "Limit to 100 and keep tracks under 5 min.";
        let cap = json!({"limit":100});
        for (edits, accepted) in [
            (json!([cap, {"require":{"shorter_than_seconds":300}}]), true),
            (json!([cap]), false),
            (json!([cap, {"require":{"longer_than_seconds":300}}]), false),
        ] {
            let (mut m, port, _, response) = start(false, edits, prompt, false, false).await;
            let before = editor(&m).rules().unwrap();
            m.internal(response);
            let e = editor(&m);
            assert_eq!(e.assistant.as_ref().unwrap().reviewing, accepted);
            if accepted {
                let proposed = e.rules().unwrap();
                assert_eq!(proposed.limit, Some(100));
                assert!(proposed.root.items.starts_with(&before.root.items));
                assert!(matches!(
                    proposed.root.items.last(),
                    Some(Node::Condition(Condition::Duration {
                        op: ytm_core::smart::DurationOp::ShorterThan,
                        seconds: 300
                    }))
                ));
            } else {
                assert_eq!(e.rules().unwrap(), before);
            }
            assert!(port.writes.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn create_and_refine_user_stories_preview_apply_then_save() {
        for create in [true, false] {
            let edits = if create {
                json!([{"require":{"liked":true}},{"require":{"not_played_within_days":30}},{"require":{"skips_at_most":2}},{"sort":"least_played"},{"limit":50}])
            } else {
                json!([{"require":{"any":[{"artist_is":"A"},{"artist_is":"B"}]}},{"limit":100}])
            };
            let text = if create {
                "Liked tracks not played in the last 30 days, fewer than 3 skips, least played, limit 50."
            } else {
                r#"Keep my conditions, add an OR group for artists: "A" and "B". Change the limit to 100."#
            };
            let (mut m, port, body, response) = start(create, edits, text, false, false).await;
            assert_eq!(body["messages"].as_array().unwrap().len(), 2);
            assert_eq!(body["messages"][1], json!({"role":"user","content":text}));
            assert!(
                !body.to_string().contains("PLroad") && !body.to_string().contains("Unsaved draft")
            );
            let before = editor(&m).rules().unwrap();
            // Complete the original draft's ordinary preview while the HTTP reply is waiting.
            while editor(&m).preview.starts_with("Evaluating") {
                step(&mut m).await;
            }
            m.internal(response);
            assert!(editor(&m).assistant.as_ref().unwrap().reviewing);
            let early = cmd(&m, Action::Apply);
            m.command(early.clone());
            assert!(editor(&m).assistant.unwrap().reviewing);
            reviewed(&mut m).await;
            let e = editor(&m);
            assert!(
                e.preview.contains("Partial library index")
                    && e.preview.contains("No recorded listening-history")
            );
            let r = e.rules().unwrap();
            if create {
                assert_eq!(r.sort, Sort::LeastPlayed);
                assert_eq!(r.limit, Some(50));
                assert!(e.preview.starts_with("1 songs match"));
            } else {
                assert_eq!(r.name, before.name);
                assert_eq!(r.sort, before.sort);
                assert_eq!(r.limit, Some(100));
                assert!(r.root.items.starts_with(&before.root.items));
                assert!(
                    matches!(r.root.items.last(),Some(Node::Group(g)) if g.mode==Mode::Any && g.items.len()==2)
                );
            }
            let stale = cmd(&m, Action::Apply);
            send(&mut m, Op::Limit("37".into()), 21);
            m.command(stale.clone());
            reviewed(&mut m).await;
            m.command(stale);
            assert!(editor(&m).assistant.unwrap().reviewing);
            m.command(UiCommand::SmartSave(m.generation));
            assert!(port.writes.lock().unwrap().is_empty());
            let expected = editor(&m).rules().unwrap();
            m.command(cmd(&m, Action::Apply));
            assert!(!editor(&m).assistant.unwrap().open && port.writes.lock().unwrap().is_empty());
            m.command(cmd(&m, Action::Save));
            while port.writes.lock().unwrap().is_empty() {
                step(&mut m).await;
            }
            assert!(
                matches!(&port.writes.lock().unwrap()[0],Write::Save{id,rules} if (if create{id.is_none()}else{id.as_deref()==Some("local-id")}) && *rules==expected)
            );
        }
    }
    #[tokio::test]
    async fn optional_context_separate_from_full_prompt_and_cancel_restores_manual_draft() {
        for (names, rules) in [(true, false), (false, true), (true, true)] {
            let text = "é".repeat(500);
            let (mut m, port, body, response) = start(
                false,
                json!([{"require":{"title_contains":"No local match"}}]),
                &text,
                names,
                rules,
            )
            .await;
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[2]["content"], text);
            let context: Value =
                serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
            assert_eq!(context.get("indexed_playlist_names").is_some(), names);
            assert_eq!(context.get("existing_rules").is_some(), rules);
            if names {
                assert_eq!(
                    context["indexed_playlist_names"],
                    json!([["p1", "Road trip"]])
                );
            }
            for private in [
                "PLroad",
                "Unsaved draft",
                "00000000001",
                "local-id",
                &"a".repeat(64),
            ] {
                assert!(!body.to_string().contains(private));
            }
            let original = editor(&m).rules().unwrap();
            m.internal(response);
            reviewed(&mut m).await;
            assert!(editor(&m).preview.contains("0 songs match"));
            send(&mut m, Op::Name("Edited proposal".into()), 19);
            m.command(cmd(&m, Action::Cancel));
            assert_eq!(editor(&m).rules().unwrap(), original);
            assert!(port.writes.lock().unwrap().is_empty());
        }
    }
    #[tokio::test]
    async fn fallback_and_provider_failures_preserve_original_and_allow_manual_save() {
        use crate::dj_prompts::tests::mock_replies;
        let http = |status: &str, body: String| {
            format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        for (status, contents, fallback) in [
            (
                "200 OK",
                r#"{"version":1,"edits":[{"require":{"in_playlist":"p9"}}]}"#,
                true,
            ),
            (
                "200 OK",
                r#"{"version":1,"edits":[{"unsupported":"vocabulary"}]}"#,
                false,
            ),
            ("200 OK", "not JSON", false),
            ("429 Too Many Requests", "", false),
        ] {
            let mut replies = vec![];
            if fallback {
                replies.push(http(
                    "400 Bad Request",
                    r#"{"error":{"param":"response_format","message":"unsupported"}}"#.into(),
                ));
            }
            replies.push(http(status, envelope(contents)));
            let (url, requests, server) = mock_replies(replies, Duration::ZERO);
            let (mut m, port) = opened(true, nested()).await;
            m.settings.dj_prompts = config(url);
            send(&mut m, Op::Name("Earlier manual work".into()), 1);
            let original = editor(&m).rules().unwrap();
            m.command(cmd(&m, Action::Open));
            prompt(&mut m, "Local test");
            m.command(cmd(&m, Action::Interpret));
            let result = reply(&mut m).await;
            m.internal(result);
            server.join().unwrap();
            let posts: Vec<Value> = requests
                .into_iter()
                .map(|s| serde_json::from_str(s.split_once("\r\n\r\n").unwrap().1).unwrap())
                .collect();
            if fallback {
                assert_eq!(posts.len(), 2);
                assert_eq!(posts[0]["messages"], posts[1]["messages"]);
                assert!(posts[1].get("response_format").is_none());
            }
            let e = editor(&m);
            let v = e.assistant.as_ref().unwrap();
            assert!(!v.message.is_empty() && !v.reviewing && !v.ready && !v.busy);
            assert_eq!(e.rules().unwrap(), original);
            assert!(port.writes.lock().unwrap().is_empty());
            m.command(cmd(&m, Action::Cancel));
            assert!(editor(&m).can_save);
        }
    }
    #[tokio::test]
    async fn queued_sort_and_manual_edit_survive_reply_and_index_invalidation() {
        for reply_first in [false, true] {
            let (mut m, port, _, event) =
                start(false, json!([{"limit":321}]), "Limit to 321.", false, false).await;
            let original = editor(&m).tree.unwrap().instance;
            let sort = UiCommand::SmartTree(
                Command {
                    instance: original,
                    seq: 88,
                    op: Op::Sort(5),
                },
                m.generation,
            );
            if reply_first {
                m.internal(event);
                m.command(sort);
            } else {
                port.changes.send_modify(|v| *v += 1);
                m.command(sort);
                m.internal(event);
            }
            assert_eq!(editor(&m).sort, 5);
            assert_eq!(editor(&m).rules().unwrap().limit, nested().limit);
            assert!(!editor(&m).assistant.unwrap().reviewing);
        }
    }
    #[tokio::test]
    async fn old_preview_and_changed_local_alias_map_cannot_authorize_apply() {
        let (mut m, port, _, response) = start(
            false,
            json!([{"require":{"in_playlist":"p1"}}]),
            "Use Road trip",
            true,
            false,
        )
        .await;
        m.internal(response);
        let preview = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(
                event,
                Internal::Smart(smart_model::Event::Read { preview: true, .. })
            ) {
                break event;
            }
            m.internal(event);
        };
        send(&mut m, Op::Limit("42".into()), 40);
        m.internal(preview);
        assert!(!editor(&m).assistant.unwrap().ready);
        let mut current = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(
                event,
                Internal::Smart(smart_model::Event::Read { preview: true, .. })
            ) {
                break event;
            }
            m.internal(event);
        };
        if let Internal::Smart(smart_model::Event::Read {
            result: Ok(data), ..
        }) = &mut current
        {
            data.playlists = vec![("PLdifferent".into(), "Road trip".into())];
        }
        m.internal(current);
        assert!(!editor(&m).assistant.unwrap().reviewing);
        assert_eq!(editor(&m).rules().unwrap().limit, nested().limit);
        m.command(cmd(&m, Action::Interpret));
        let v = editor(&m).assistant.unwrap();
        assert!(!v.busy && v.message.contains("current local library preview"));
        assert!(port.writes.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn stale_completion_and_displayed_apply_are_fenced() {
        for displayed in [false, true] {
            for change in [
                "config",
                "consent",
                "account",
                "index",
                "library",
                "cancel",
                "replacement",
                "navigation",
                "prompt",
                "manual",
            ] {
                let (mut m, port, _, response) =
                    start(false, json!([{"limit":321}]), "Limit to 321.", false, false).await;
                let mut event = Some(response);
                let original = editor(&m);
                if displayed {
                    m.internal(event.take().unwrap());
                    reviewed(&mut m).await;
                }
                let apply = cmd(&m, Action::Apply);
                match change {
                    "config" => m.settings.dj_prompts.model = "Changed".into(),
                    "consent" => m.command(cmd(&m, Action::Names(true))),
                    "account" => {
                        port.status.send_modify(|s| s.session = Some(2));
                        m.smart_changed();
                    }
                    "library" => port.changes.send_modify(|v| *v += 1),
                    "index" => port.index.send_modify(|v| v.refreshing = true),
                    "cancel" => m.command(cmd(&m, Action::Cancel)),
                    "replacement" => {
                        m.command(UiCommand::Retry);
                    }
                    "navigation" => m.open(Route::Home, Open::Push),
                    "prompt" => m.command(UiCommand::SmartPrompt(
                        smart_assist::Prompt {
                            instance: original.tree.as_ref().unwrap().instance,
                            seq: 12,
                            text: "New prompt".into(),
                        },
                        m.generation,
                    )),
                    "manual" => m.command(UiCommand::SmartTree(
                        Command {
                            instance: original.tree.as_ref().unwrap().instance,
                            seq: 99,
                            op: Op::Name("Manual wins".into()),
                        },
                        m.generation,
                    )),
                    _ => unreachable!(),
                }
                if let Some(event) = event {
                    m.internal(event);
                }
                m.command(apply);
                let e = editor(&m);
                if matches!(m.page.route, Route::SmartPlaylistEdit(_)) && e.tree.is_some() {
                    assert_ne!(
                        e.rules().unwrap().limit,
                        Some(321),
                        "{change} displayed={displayed}"
                    );
                    if change == "manual" {
                        assert_eq!(e.name, "Manual wins");
                    }
                }
                assert!(port.writes.lock().unwrap().is_empty());
            }
        }
    }
}
