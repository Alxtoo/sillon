#[tokio::test]
async fn audit_p115g_index_refresh_can_overtake_a_buffered_manual_edit() {
    let (mut m, port, _, event) = start(
        false,
        json!([{"limit":321}]),
        "Cap this playlist at 321",
        false,
        false,
    )
    .await;
    let original = editor(&m);
    let buffered = UiCommand::SmartTree(
        Command {
            instance: original.tree.as_ref().unwrap().instance,
            seq: 88,
            op: Op::Name("Late Night Radio".into()),
        },
        m.generation,
    );

    m.internal(event);
    assert!(editor(&m).assistant.unwrap().reviewing);
    let retired = editor(&m).tree.unwrap().instance;
    let stale_commands = [
        cmd(&m, Action::Cancel),
        cmd(&m, Action::Names(true)),
        cmd(&m, Action::Apply),
        cmd(&m, Action::Save),
        UiCommand::SmartTree(
            Command {
                instance: retired,
                seq: 89,
                op: Op::Name("Retired proposal".into()),
            },
            m.generation,
        ),
    ];
    port.changes.send_modify(|v| *v += 1);
    m.smart_changed();
    assert!(!editor(&m).assistant.unwrap().reviewing);
    m.command(buffered);
    for stale in stale_commands {
        m.command(stale);
    }

    let after = editor(&m);
    assert_eq!(
        after.rules().unwrap().limit,
        original.rules().unwrap().limit
    );
    assert!(port.writes.lock().unwrap().is_empty());
    let view = after.assistant.as_ref().unwrap();
    assert!(view.open && !view.names && !view.reviewing);
    assert_eq!(
        after.name, "Late Night Radio",
        "the watch handler restored the draft before its queued edit arrived"
    );
}

#[tokio::test]
async fn audit_p115g_cancel_clicked_before_preview_cannot_be_dropped_by_preview() {
    let (mut m, port, _, event) = start(
        false,
        json!([{"limit":321}]),
        "Cap this playlist at 321",
        false,
        false,
    )
    .await;
    let original = editor(&m).rules().unwrap();
    m.internal(event);
    assert!(!editor(&m).assistant.unwrap().ready);
    let cancel = cmd(&m, Action::Cancel);
    reviewed(&mut m).await;
    m.command(cancel);
    assert!(port.writes.lock().unwrap().is_empty());
    assert_eq!(
        editor(&m).rules().unwrap(),
        original,
        "Cancel invoked on the same proposal lost to a local preview completion"
    );
}

#[tokio::test]
async fn audit_p115g_save_clicked_after_buffered_manual_text_must_write_that_text() {
    let (mut m, port) = opened(true, nested()).await;
    m.settings.dj_prompts = config("http://127.0.0.1:0/v1".into());
    send(&mut m, Op::Name("Earlier edit".into()), 50);
    let save_visible = cmd(&m, Action::Save);
    send(&mut m, Op::Name("Late Night Radio".into()), 51);
    m.command(save_visible);

    let saved = tokio::time::timeout(Duration::from_millis(800), async {
        loop {
            if let Some(write) = port.writes.lock().unwrap().first() {
                break write.clone();
            }
            step(&mut m).await;
        }
    })
    .await;
    assert!(
        matches!(saved, Ok(Write::Save { id:Some(id), rules }) if id == "local-id" && rules.name == "Late Night Radio"),
        "enabled provider added a revision fence to ordinary Save, even with the assistant closed"
    );
}

#[tokio::test]
async fn audit_p115g_interpret_click_ordered_after_prompt_edit() {
    let (mut m, _) = opened(true, nested()).await;
    let (url, rx, server) = mock(
        "200 OK",
        "",
        envelope(r#"{"version":1,"edits":[{"limit":32}]}"#),
        Duration::ZERO,
    );
    m.settings.dj_prompts = config(url);
    send(&mut m, Op::Name("Audit draft".into()), 57);
    m.command(cmd(&m, Action::Open));
    prompt(&mut m, "Keep the limit at 30");
    let click = cmd(&m, Action::Interpret);
    prompt(&mut m, "Keep the limit at 32");
    m.command(click);
    assert!(
        editor(&m).assistant.unwrap().busy,
        "the queued prompt edit discarded the explicit Interpret click instead of starting it"
    );
    let _ = reply(&mut m).await;
    let wire = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    server.join().unwrap();
    let body: Value = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert!(body["messages"][1]["content"] == "Keep the limit at 32");
}

#[tokio::test]
async fn audit_p115g_changed_options_must_be_disclosed_before_post() {
    use std::sync::mpsc::TryRecvError;
    let (mut m, _) = opened(true, nested()).await;
    let (url, rx, server) = mock(
        "200 OK",
        "",
        envelope(r#"{"version":1,"edits":[{"limit":13}]}"#),
        Duration::ZERO,
    );
    m.settings.dj_prompts = config(url);
    send(&mut m, Op::Name("Audit draft".into()), 57);
    m.command(cmd(&m, Action::Open));
    m.command(cmd(&m, Action::Names(true)));
    prompt(&mut m, "Set the limit to 13");
    let shown = editor(&m).assistant.unwrap();
    assert!(shown.disclosure.contains("Road trip"));
    let clicked_from_shown = cmd(&m, Action::Interpret);

    let next_preview = loop {
        let e = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        if matches!(
            e,
            Internal::Smart(smart_model::Event::Read { preview: true, .. })
        ) {
            break e;
        }
        m.internal(e);
    };
    let mut changed_preview = next_preview;
    if let Internal::Smart(smart_model::Event::Read {
        result: Ok(data), ..
    }) = &mut changed_preview
    {
        data.playlists = vec![("PLroad".into(), "Sunday record shopping".into())];
    } else {
        panic!("expected a successful local read");
    }
    m.internal(changed_preview);
    assert!(
        editor(&m)
            .assistant
            .unwrap()
            .disclosure
            .contains("Sunday record shopping")
    );
    m.command(clicked_from_shown);
    let shown = editor(&m).assistant.unwrap();
    assert!(!shown.busy && shown.message.contains("try again"));
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    m.command(cmd(&m, Action::Interpret));
    let _ = reply(&mut m).await;
    let wire = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    server.join().unwrap();
    let body: Value = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert!(body["messages"][1]["content"] == shown.disclosure);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn audit_retire_control_ignores_old_review_commands_after_cancel_and_apply() {
    for accept in [false, true] {
        let (mut m, port, _, event) = start(
            false,
            json!([{"limit":321}]),
            "Cap at 321 tracks",
            false,
            false,
        )
        .await;
        let original = editor(&m).rules().unwrap();
        m.internal(event);
        reviewed(&mut m).await;
        let shown = editor(&m);
        let review = shown.assistant.as_ref().unwrap();
        let instance = shown.tree.as_ref().unwrap().instance;
        let old_tree = UiCommand::SmartTree(
            Command {
                instance,
                seq: 901,
                op: Op::Name("Retired edit".into()),
            },
            m.generation,
        );
        let old_prompt = UiCommand::SmartPrompt(
            smart_assist::Prompt {
                instance,
                seq: review.prompt_seq + 9,
                text: "Retired prompt".into(),
            },
            m.generation,
        );
        let old_save = cmd(&m, Action::Save);
        let old_apply = cmd(&m, Action::Apply);
        let old_cancel = cmd(&m, Action::Cancel);
        m.command(if accept {
            old_apply.clone()
        } else {
            old_cancel.clone()
        });
        let expected = if accept {
            shown.rules().unwrap()
        } else {
            original
        };
        assert_ne!(editor(&m).tree.as_ref().unwrap().instance, instance);
        for command in [old_tree, old_prompt, old_save, old_apply, old_cancel] {
            m.command(command);
            assert_eq!(editor(&m).rules().unwrap(), expected);
            assert!(!editor(&m).assistant.unwrap().open);
        }
        assert!(port.writes.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn close_and_delete_follow_fifo_edits_and_reopened_editors_reject_old_commands() {
    for action in [Action::Close, Action::Delete] {
        let (mut m, port) = opened(true, nested()).await;
        m.settings.dj_prompts = config("http://127.0.0.1:0/v1".into());
        send(&mut m, Op::Name("Before".into()), 1);
        let save = cmd(&m, Action::Save);
        let click = cmd(&m, action.clone());
        send(&mut m, Op::Name("After".into()), 2);
        m.command(click);
        assert_eq!(m.page.route, Route::SmartPlaylist("local-id".into()));
        while !matches!(m.page.freshness, Freshness::Fresh) {
            step(&mut m).await;
        }
        assert_eq!(m.page.sections.iter().any(|s| matches!(s, Section::Header(h) if h.actions.contains(&HeaderAction::SmartConfirmDelete))), action == Action::Delete);
        m.command(save.clone());
        reopen(&mut m).await;
        m.command(save);
        assert_eq!(editor(&m).name, nested().name);
        assert!(port.writes.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn consent_and_destination_changes_require_a_fresh_interpret() {
    let (mut m, port) = opened(true, nested()).await;
    m.settings.dj_prompts = config("http://127.0.0.1:0/v1".into());
    send(&mut m, Op::Name("Local draft".into()), 1);
    m.command(cmd(&m, Action::Open));
    prompt(&mut m, "Keep 13 songs");
    let grant = cmd(&m, Action::Rules(true));
    m.command(grant.clone());
    let interpret = cmd(&m, Action::Interpret);
    send(&mut m, Op::Limit("80".into()), 2);
    m.command(interpret);
    assert!(!editor(&m).assistant.unwrap().busy);
    let share = cmd(&m, Action::Interpret);
    m.command(cmd(&m, Action::Rules(false)));
    m.command(grant);
    m.command(share);
    let v = editor(&m).assistant.unwrap();
    assert!(!v.rules && !v.busy && v.message.contains("try again"));
    let old_destination = cmd(&m, Action::Interpret);
    // No intervening publication: dispatch must still compare the current destination.
    m.settings.dj_prompts.base_url = "http://127.0.0.1:0/other".into();
    m.command(old_destination);
    let v = editor(&m).assistant.unwrap();
    assert!(v.destination.contains("/other/") && !v.busy && v.message.contains("try again"));
    assert!(port.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn toggles_survive_fifo_prompt_input_and_a_reply_overtaking_the_click() {
    let (mut m, port, _, event) = start(
        false,
        json!([{"limit":321}]),
        "Keep 321 songs",
        false,
        false,
    )
    .await;
    let queued = cmd(&m, Action::Names(true));
    m.internal(event);
    reviewed(&mut m).await;
    m.command(queued);
    let view = editor(&m).assistant.unwrap();
    assert!(view.names && !view.reviewing && view.disclosure.contains("Road trip"));
    let rule_toggle = cmd(&m, Action::Rules(true));
    prompt(&mut m, "Keep 80 songs");
    m.command(rule_toggle);
    let view = editor(&m).assistant.unwrap();
    assert!(view.rules && view.names && !view.busy);
    assert!(port.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_closed_or_replaced_form_cannot_grant_consent_submit_or_save() {
    for replace in [false, true] {
        let (mut m, port) = opened(true, nested()).await;
        m.settings.dj_prompts = config("http://127.0.0.1:0/v1".into());
        send(&mut m, Op::Name("Local draft".into()), 1);
        let old_save = cmd(&m, Action::Save);
        m.command(cmd(&m, Action::Open));
        prompt(&mut m, "Keep 12 songs");
        let old_grant = cmd(&m, Action::Names(true));
        let old_submit = cmd(&m, Action::Interpret);
        if replace {
            m.command(UiCommand::Retry);
            while editor(&m).tree.is_none() {
                step(&mut m).await;
            }
        } else {
            m.command(cmd(&m, Action::Cancel));
        }
        m.command(old_save);
        assert_eq!(m.mutations, 0);
        m.command(cmd(&m, Action::Open));
        prompt(&mut m, "Keep 30 songs");
        m.command(old_grant);
        m.command(old_submit);
        let v = editor(&m).assistant.unwrap();
        assert!(v.open && !v.names && !v.busy && v.prompt == "Keep 30 songs");
        assert!(port.writes.lock().unwrap().is_empty());
    }
}
