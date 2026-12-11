fn prompt_view(m: &Model) -> dj_prompt_model::View {
    m.ui.all().into_iter().rev().find_map(|u| match u { UiUpdate::DjPrompt(v) => Some(v), _ => None }).unwrap()
}
fn prompt_action(m: &mut Model, action: &str, text: &str) {
    m.command(UiCommand::DjPrompt(dj_prompt_model::Command {
        action: action.into(), text: text.into(), revision: prompt_view(m).revision,
    }));
}
async fn prompt_result(m: &mut Model) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = m.internal_rx.recv().await.unwrap();
            let done = matches!(event, Internal::DjPrompt(_));
            m.internal(event);
            if done { break; }
        }
    }).await.unwrap();
}
fn prompt_config(url: String) -> crate::dj_prompts::Settings {
    crate::dj_prompts::Settings { enabled: true, base_url: url, model: "fixture-model".into(), api_key: "fake-api-key".into(), ..Default::default() }
}

#[tokio::test]
async fn dj_submit_and_retry_use_the_application_schema_requests_slot() {
    use crate::ai::{Error, SchemaTask};
    use crate::dj_prompts::tests::{VALID, envelope, mock};
    let (mut model, _commands, _player) = setup();
    model.open(Route::SmartDj, Open::Push);
    step(&mut model).await;
    let (url, requests, server) = mock("200 OK", "", envelope("{}"), Duration::from_secs(1));
    let settings = prompt_config(url);
    let ai = model.ai.clone();
    let active = tokio::spawn(async move {
        let task = SchemaTask {
            name: "fixture", instruction: "Return an empty JSON object.",
            schema: serde_json::json!({"type":"object", "properties":{}, "additionalProperties":false}),
        };
        ai.request_schema(&settings, task, "fixture", |v: std::collections::BTreeMap<String, String>| {
            v.is_empty().then_some(()).ok_or(Error::Invalid)
        }).await
    });
    tokio::task::spawn_blocking(move || requests.recv_timeout(Duration::from_secs(2)).unwrap()).await.unwrap();
    let (url, requests, dj_server) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
    model.settings.dj_prompts = prompt_config(url);
    prompt_action(&mut model, "edit", "fixture");
    prompt_action(&mut model, "submit", "");
    prompt_result(&mut model).await;
    assert_eq!(prompt_view(&model).error, Error::Busy.message());
    active.abort();
    assert!(active.await.unwrap_err().is_cancelled());
    prompt_action(&mut model, "retry", "");
    prompt_result(&mut model).await;
    assert!(!prompt_view(&model).summary.is_empty());
    dj_server.join().unwrap();
    assert_eq!(requests.into_iter().count(), 1);
    server.join().unwrap();
}

#[tokio::test]
async fn gpui_existing_edit_protocol_fences_queued_submit_and_late_response_before_manual_knobs() {
    use crate::dj_prompts::tests::{mock, envelope, VALID};
    for response_first in [false, true] {
        let (mut m, _tx, _p) = setup();
        m.open(Route::SmartDj, Open::Push); step(&mut m).await;
        let (url, rx, thread) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
        m.settings.dj_prompts = prompt_config(url); m.prompt_render();
        prompt_action(&mut m, "edit", "Synthetic prompt");
        let displayed = prompt_view(&m).revision;
        prompt_action(&mut m, "submit", "");
        let event = tokio::time::timeout(Duration::from_secs(3), m.internal_rx.recv()).await.unwrap().unwrap();
        rx.recv_timeout(Duration::from_secs(1)).unwrap(); thread.join().unwrap();
        let event = if response_first { m.internal(event); None } else { Some(event) };
        m.command(UiCommand::DjPrompt(dj_prompt_model::Command { action: "edit".into(), text: "Synthetic prompt".into(), revision: displayed }));
        m.command(UiCommand::Dj("discovery".into(), 1, latest(&m).revision));
        if let Some(event) = event { m.internal(event); }
        prompt_action(&mut m, "apply", "");
        assert_eq!(m.settings.dj.discovery, 1);
        assert!(prompt_view(&m).summary.is_empty());
        assert!(!prompt_view(&m).busy);
    }
}

#[tokio::test]
async fn prompts_explain_readiness_until_library_index_is_ready() {
    let (mut m, _tx, history) = setup();
    m.history = None;
    m.settings.dj_prompts = prompt_config("http://127.0.0.1:1234/v1".into());
    m.open(Route::SmartDj, Open::Push);
    prompt_action(&mut m, "edit", "More discoveries");
    let view = prompt_view(&m);
    assert!(view.visible);
    assert!(!view.ready);
    assert_eq!(view.readiness_note, "Interpret is available once your library index is ready.");
    prompt_action(&mut m, "submit", "");
    assert!(!prompt_view(&m).busy);
    m.history = Some(history);
    m.dj_sync();
    step(&mut m).await;
    let view = prompt_view(&m);
    assert!(view.ready);
    assert!(view.readiness_note.is_empty());
}

#[tokio::test]
async fn prompts_default_hidden_confirm_cancel_apply_and_persist() {
    use crate::dj_prompts::tests::{mock, envelope, VALID};
    let (mut m, _tx, _p) = setup();
    m.open(Route::SmartDj, Open::Push); step(&mut m).await;
    assert!(!prompt_view(&m).visible);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); listener.set_nonblocking(true).unwrap();
    m.settings.dj_prompts = prompt_config(format!("http://{}/v1", listener.local_addr().unwrap()));
    m.settings.dj_prompts.enabled = false;
    m.prompt_render(); prompt_action(&mut m, "edit", "hello"); prompt_action(&mut m, "submit", "");
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    let initial = m.settings.dj.clone();
    for apply in [false, true] {
        let (url, rx, thread) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
        m.settings.dj_prompts = prompt_config(url); m.prompt_render();
        assert!(prompt_view(&m).visible); assert!(prompt_view(&m).note.contains("to 127.0.0.1"));
        assert!(!format!("{:?}", prompt_view(&m)).contains("fake-api-key"));
        prompt_action(&mut m, "edit", "More discoveries in the second half");
        prompt_action(&mut m, "submit", ""); assert!(prompt_view(&m).busy);
        prompt_result(&mut m).await; rx.recv_timeout(Duration::from_secs(1)).unwrap(); thread.join().unwrap();
        assert_eq!(m.settings.dj, initial); assert!(prompt_view(&m).summary.contains("Discovery 3/4"));
        if apply {
            let dir = tempfile::tempdir_in(".").unwrap(); let path = dir.path().join("config.toml"); m.settings_path = Some(path.clone());
            prompt_action(&mut m, "apply", "");
            assert_eq!(m.settings.dj.discovery, 3); assert_eq!(m.settings.dj.second_half_discovery, Some(4));
            assert_eq!(Settings::load(&path).dj, m.settings.dj);
            assert_eq!(Settings::load(&path).dj_prompts.api_key, "fake-api-key");
            m.settings_path = None;
        } else {
            prompt_action(&mut m, "cancel", ""); assert_eq!(m.settings.dj, initial);
        }
        assert!(prompt_view(&m).summary.is_empty());
    }
}

#[tokio::test]
async fn prompts_errors_retry_and_fences_for_scope_consent_navigation_and_edits() {
    use crate::dj_prompts::tests::{mock, envelope, VALID};
    for fence in ["scope", "consent", "navigation", "edit", "library", "disabled"] {
        let (mut m, _tx, p) = setup();
        m.open(Route::SmartDj, Open::Push); step(&mut m).await;
        let initial = m.settings.dj.clone();
        let (url, rx, thread) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
        m.settings.dj_prompts = prompt_config(url); m.prompt_render();
        prompt_action(&mut m, "edit", "hello"); prompt_action(&mut m, "submit", "");
        // Hold a completed response, then invalidate before the VM consumes it.
        let event = tokio::time::timeout(Duration::from_secs(3), m.internal_rx.recv()).await.unwrap().unwrap();
        rx.recv_timeout(Duration::from_secs(1)).unwrap(); thread.join().unwrap();
        match fence {
            "scope" => { p.status.send_modify(|s| s.account = Some("b".repeat(64))); m.dj_sync(); }
            "consent" | "disabled" => {
                m.open(Route::Settings, Open::Push);
                prompt_action(&mut m, if fence == "consent" { "names" } else { "enabled" }, if fence == "consent" { "true" } else { "false" });
            }
            "navigation" => m.open(Route::Settings, Open::Push),
            "edit" => prompt_action(&mut m, "edit", "different prompt"),
            "library" => m.dj_changed(),
            _ => unreachable!(),
        }
        m.internal(event); prompt_action(&mut m, "apply", "");
        assert_eq!(m.settings.dj, initial); assert!(prompt_view(&m).summary.is_empty());
    }
    let (mut m, _tx, _p) = setup(); m.open(Route::SmartDj, Open::Push); step(&mut m).await;
    let (url, rx, thread) = mock("429 Too Many Requests", "", "fake-api-key".into(), Duration::ZERO);
    m.settings.dj_prompts = prompt_config(url); m.prompt_render();
    prompt_action(&mut m, "edit", "hello"); prompt_action(&mut m, "submit", ""); prompt_result(&mut m).await;
    rx.recv_timeout(Duration::from_secs(1)).unwrap(); thread.join().unwrap();
    assert_eq!(prompt_view(&m).error, crate::dj_prompts::Error::RateLimited.message());
    let (url, rx, thread) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
    m.settings.dj_prompts.base_url = url;
    prompt_action(&mut m, "retry", ""); prompt_result(&mut m).await;
    rx.recv_timeout(Duration::from_secs(1)).unwrap(); thread.join().unwrap();
    assert!(prompt_view(&m).error.is_empty()); assert!(!prompt_view(&m).summary.is_empty());
}

#[tokio::test]
async fn prompts_smart_source_is_account_scoped_and_duplicate_names_are_excluded() {
    use crate::dj_prompts::tests::{mock, envelope, VALID};
    let (mut m, _tx, p) = setup(); m.open(Route::SmartDj, Open::Push); step(&mut m).await;
    m.dj.sources = vec![("local-only-id".into(), "Synthetic smart".into()), ("duplicate-1".into(), "Duplicate".into()), ("duplicate-2".into(), "Duplicate".into())];
    m.dj.tags = vec![("workout".into(), "Workout".into())];
    let mut answer: serde_json::Value = serde_json::from_str(VALID).unwrap();
    answer["pool"] = serde_json::json!({"kind":"smart_playlist","name":"Synthetic smart"});
    let (url, rx, thread) = mock("200 OK", "", envelope(&answer.to_string()), Duration::ZERO);
    m.settings.dj_prompts = prompt_config(url); m.settings.dj_prompts.send_tag_names = true; m.prompt_render();
    assert!(prompt_view(&m).note.contains("smart playlist names"));
    prompt_action(&mut m, "edit", "hello"); prompt_action(&mut m, "submit", ""); prompt_result(&mut m).await;
    let wire = rx.recv_timeout(Duration::from_secs(1)).unwrap(); thread.join().unwrap();
    for denied in ["local-only-id", "duplicate-1", "Duplicate", &"a".repeat(64)] { assert!(!wire.contains(denied)); }
    assert!(wire.contains("Workout")); assert!(wire.contains("Synthetic smart"));
    prompt_action(&mut m, "apply", "");
    assert_eq!(m.settings.dj_sources.get(&"a".repeat(64)).map(String::as_str), Some("local-only-id"));
    p.status.send_modify(|s| s.account = Some("b".repeat(64))); m.dj_sync();
    assert_eq!(latest(&m).source, 0);
    assert!(!m.settings.dj_sources.contains_key(&"b".repeat(64)));
}

#[tokio::test]
async fn prompt_view_reports_each_inputs_applied_edit_sequence_with_its_value() {
    let (mut m, _tx, _p) = setup();
    m.settings.dj_prompts = prompt_config("http://127.0.0.1:1234/v1".into());
    m.open(Route::SmartDj, Open::Push); step(&mut m).await;
    let cmd = |action: &str, text: &str, revision| UiCommand::DjPrompt(dj_prompt_model::Command { action: action.into(), text: text.into(), revision });
    m.ui.0.lock().unwrap().clear();
    m.command(cmd("edit", &"x".repeat(502), 7));
    let bounded = "x".repeat(dj_prompt_model::TEXT_MAX);
    let views: Vec<_> = m.ui.all().into_iter().filter_map(|u| match u { UiUpdate::DjPrompt(v) => Some(v), _ => None }).collect();
    assert!(views.len() >= 2, "a cancel render precedes the edit's render");
    // A sequence is never reported with an older value: the cancel render keeps both old.
    assert!(views.iter().all(|v| (v.edit_seq == 7) == (v.text == bounded)));
    assert_eq!(views.last().unwrap().edit_seq, 7);
    m.command(cmd("edit", "older sender", 3));
    assert_eq!((prompt_view(&m).edit_seq, prompt_view(&m).text.as_str()), (7, "older sender"), "monotonic");
    m.open(Route::Settings, Open::Push);
    m.command(cmd("model", &"y".repeat(201), 9));
    m.command(cmd("url", "http://127.0.0.1:1/v1", 10));
    let v = prompt_view(&m);
    assert_eq!((v.edit_seq, v.model_seq, v.url_seq), (7, 9, 10));
    assert_eq!(v.model, "y".repeat(dj_prompt_model::MODEL_MAX));
    m.command(cmd("edit", "off the DJ page", 11));
    assert_eq!(prompt_view(&m).edit_seq, 7, "an edit the runtime did not apply is not reported");
}

/// A real session-expiry trace for frontend tests: the prompt view and page before any edit, the
/// updates `commands` produce, then those of a SignedOut notice on the same visit.
pub async fn prompt_expiry_trace(commands: Vec<dj_prompt_model::Command>) -> (dj_prompt_model::View, PageView, Vec<UiUpdate>, Vec<UiUpdate>) {
    let (mut m, _tx, _p) = setup();
    m.settings.dj_prompts = prompt_config("http://127.0.0.1:1234/v1".into());
    m.open(Route::SmartDj, Open::Push);
    step(&mut m).await;
    let initial = prompt_view(&m);
    let page = m.ui.all().into_iter().rev().find_map(|u| match u { UiUpdate::Page(p) => Some(p), _ => None }).unwrap();
    m.ui.0.lock().unwrap().clear();
    for command in commands { m.command(UiCommand::DjPrompt(command)); }
    let edits = m.ui.all();
    m.ui.0.lock().unwrap().clear();
    m.playback(PlaybackEvent::Notice(ytm_player::Notice::SignedOut));
    let expiry = m.ui.all();
    assert!(prompt_view(&m).text.is_empty(), "session expiry clears the prompt");
    assert!(expiry.iter().filter_map(|u| match u { UiUpdate::Page(p) => Some(p), _ => None }).all(|p| p.visit == page.visit));
    (initial, page, edits, expiry)
}
