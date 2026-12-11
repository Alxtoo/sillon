use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

pub(crate) const VALID: &str = r#"{"familiar_discovery":3,"artist_spacing":"high","skipped":"fewer","liked":"prefer","prefer_tags":[],"pool":{"kind":"library"},"ramp":{"second_half_familiar_discovery":4}}"#;
fn allowed() -> Allowed {
    Allowed {
        tags: vec![
            "Workout".into(),
            "Quiet".into(),
            "Third".into(),
            "Fourth".into(),
        ],
        smart_playlists: vec!["Synthetic smart".into()],
    }
}
fn fixture() -> Value {
    serde_json::from_str(VALID).unwrap()
}

#[test]
fn schema_fields_bounds_unknowns_and_prose() {
    let a = allowed();
    let k = parse(VALID, &a).unwrap().validate(&a).unwrap();
    assert_eq!(
        (k.discovery, k.spacing, k.second_half_discovery),
        (3, 8, Some(4))
    );
    assert!(k.prefer_liked);
    assert_eq!(k.skipped, Skipped::Fewer);
    for (field, bad) in [
        ("familiar_discovery", json!(-1)),
        ("familiar_discovery", json!(5)),
        ("familiar_discovery", json!(1.5)),
        ("familiar_discovery", json!("3")),
        ("artist_spacing", json!("extreme")),
        ("skipped", json!("never")),
        ("liked", json!(true)),
        ("prefer_tags", json!(["Unknown"])),
        ("prefer_tags", json!(["Workout", "Workout"])),
        (
            "prefer_tags",
            json!(["Workout", "Quiet", "Third", "Fourth"]),
        ),
        ("pool", json!({"kind":"library","name":"secret"})),
        ("pool", json!({"kind":"tags","tags":[]})),
        ("pool", json!({"kind":"tags","tags":["Unknown"]})),
        ("pool", json!({"kind":"smart_playlist","name":"Unknown"})),
        ("pool", json!({"kind":"unknown"})),
        ("ramp", json!({"second_half_familiar_discovery":5})),
        ("ramp", json!({"second_half_familiar_discovery":-1})),
        (
            "ramp",
            json!({"second_half_familiar_discovery":2,"energy":3}),
        ),
        ("ramp", json!({})),
        ("energy", json!(3)),
    ] {
        let mut value = fixture();
        value[field] = bad;
        assert!(parse(&value.to_string(), &a).is_err(), "{field}");
    }
    for field in fixture().as_object().unwrap().keys() {
        let mut value = fixture();
        value.as_object_mut().unwrap().remove(field);
        assert!(parse(&value.to_string(), &a).is_err(), "missing {field}");
    }
    assert!(
        parse(
            &VALID.replace(
                "\"second_half_familiar_discovery\":4",
                "\"second_half_familiar_discovery\":4,\"second_half_familiar_discovery\":2"
            ),
            &a
        )
        .is_err()
    );
    for content in [
        "not JSON".to_owned(),
        "{broken}".into(),
        format!("{{}} {VALID}"),
        VALID.replace(
            "\"familiar_discovery\":3",
            "\"familiar_discovery\":3,\"familiar_discovery\":2",
        ),
    ] {
        assert!(parse(&content, &a).is_err());
    }
    assert!(parse(&format!("Here you go:\n```json\n{VALID}\n```"), &a).is_ok());
    assert!(matches!(
        parse(&"x".repeat(MAX_RESPONSE + 1), &a),
        Err(Error::Oversize)
    ));
    for spacing in ["low", "medium", "high"] {
        for skipped in ["include", "fewer", "exclude"] {
            for liked in ["neutral", "prefer"] {
                for n in 0..=4 {
                    let mut value = fixture();
                    value["artist_spacing"] = json!(spacing);
                    value["skipped"] = json!(skipped);
                    value["liked"] = json!(liked);
                    value["familiar_discovery"] = json!(n);
                    value["ramp"] = Value::Null;
                    assert!(parse(&value.to_string(), &a).is_ok());
                }
            }
        }
    }
    let mut value = fixture();
    value["prefer_tags"] = json!(["Workout"]);
    value["pool"] = json!({"kind":"tags","tags":["Quiet"]});
    let k = parse(&value.to_string(), &a).unwrap().validate(&a).unwrap();
    assert_eq!(k.preferred_tags, ["workout"]);
    assert_eq!(k.pool_tags, ["quiet"]);
    assert!(k.tag_pool);
    value["pool"] = json!({"kind":"smart_playlist","name":"Synthetic smart"});
    assert!(parse(&value.to_string(), &a).is_ok());
    let mut duplicate = a.clone();
    duplicate.smart_playlists.push("Synthetic smart".into());
    assert!(parse(&value.to_string(), &duplicate).is_err());
}

#[test]
fn endpoint_validation_and_request_allowlist() {
    let mut config = Settings {
        model: "fixture-model".into(),
        ..Default::default()
    };
    for base in [
        "http://localhost:1234/v1",
        "http://127.0.0.1:1234/v1/",
        "http://[::1]:1234/v1",
        "https://example.invalid/v1",
    ] {
        config.base_url = base.into();
        assert!(
            config
                .endpoint()
                .unwrap()
                .path()
                .ends_with("/v1/chat/completions")
        );
    }
    for base in [
        "http://example.invalid/v1",
        "http://localhost.example.invalid/v1",
        "file:///v1",
        "https://user:fake-key@example.invalid/v1",
        "https://example.invalid/v1?key=fake",
        "https://example.invalid/v1#x",
    ] {
        config.base_url = base.into();
        assert!(config.endpoint().is_err());
    }
    let body = request_body("fixture-model", "More discoveries", &Allowed::default()).unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/dj-prompt-request.json")).unwrap();
    assert_eq!(body, expected);
    let object = body.as_object().unwrap();
    assert_eq!(
        object.keys().map(String::as_str).collect::<Vec<_>>(),
        ["max_tokens", "messages", "model", "response_format"]
    );
    assert_eq!(body["max_tokens"], 1024);
    assert_eq!(body["model"], "fixture-model");
    assert_eq!(body["response_format"], json!({"type":"json_object"}));
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(
        body["messages"][1],
        json!({"role":"user","content":"More discoveries"})
    );
    let text = body.to_string();
    for forbidden in [
        "Fixture Track",
        "Fixture Artist",
        "fake-account-id",
        "fake-playlist-id",
        "fake-session-key",
        "fake-api-key",
        "private-history",
        "C:/private",
        "Workout",
        "Synthetic smart",
    ] {
        assert!(!text.contains(forbidden));
    }
    let consented = request_body("fixture-model", "More discoveries", &allowed()).unwrap();
    let system = consented["messages"][0]["content"].as_str().unwrap();
    let schema: Value = serde_json::from_str(system.split_once('\n').unwrap().1).unwrap();
    assert_eq!(
        schema["properties"]["prefer_tags"]["items"]["enum"][0],
        "Workout"
    );
    for text in ["", "   ", &"x".repeat(501)] {
        assert!(request_body("fixture-model", text, &Allowed::default()).is_err());
    }
    assert!(request_body("fixture-model", &"é".repeat(500), &Allowed::default()).is_ok());
}

/// Bounded loopback mock: never resolves or connects to an external host.
pub(crate) fn mock(
    status: &str,
    headers: &str,
    body: String,
    delay: Duration,
) -> (String, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    );
    mock_replies(vec![response], delay)
}
pub(crate) fn mock_replies(
    responses: Vec<String>,
    delay: Duration,
) -> (String, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        for response in responses {
            let start = std::time::Instant::now();
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "mock was never contacted"
                );
                std::thread::sleep(Duration::from_millis(2));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut buffer = [0; 4096];
                let n = stream.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buffer[..n]);
                if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if bytes.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            tx.send(String::from_utf8(bytes).unwrap()).unwrap();
            std::thread::sleep(delay);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (url, rx, handle)
}
pub(crate) fn envelope(content: &str) -> String {
    json!({"choices":[{"message":{"content":content}}]}).to_string()
}
pub(crate) fn config(url: String) -> Settings {
    Settings {
        enabled: true,
        base_url: url,
        model: "fixture-model".into(),
        api_key: "fake-api-key".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn loopback_success_privacy_and_disabled_no_request() {
    for consent in [false, true] {
        let (url, rx, thread) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
        let mut config = config(url);
        config.send_tag_names = consent;
        let result = Service::default()
            .interpret(&config, "More discoveries", &allowed())
            .await;
        assert!(result.is_ok());
        let wire = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        thread.join().unwrap();
        let (headers, body) = wire.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(headers.contains("authorization: Bearer fake-api-key"));
        assert!(!headers.to_lowercase().contains("cookie:"));
        assert!(!headers.to_lowercase().contains("user-agent:"));
        assert!(!body.contains("fake-api-key"));
        assert_eq!(body.contains("Workout"), consent);
        assert_eq!(body.contains("Synthetic smart"), consent);
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap()["max_tokens"],
            1024
        );
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut config = config(format!("http://{}/v1", listener.local_addr().unwrap()));
    config.enabled = false;
    assert!(matches!(
        Service::default()
            .interpret(&config, "hello", &allowed())
            .await,
        Err(Error::Disabled)
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn key_config_roundtrip_and_redaction() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[dj_prompts]\napi_key = '  fake-api-key  '\nenabled = false\n",
    )
    .unwrap();
    let mut settings = crate::settings::Settings::load(&path);
    assert_eq!(settings.dj_prompts.api_key, "fake-api-key");
    assert!(!format!("{settings:?}").contains("fake-api-key"));
    settings.volume = 27.;
    settings.save(&path).unwrap();
    assert_eq!(
        crate::settings::Settings::load(&path).dj_prompts.api_key,
        "fake-api-key"
    );
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("fake-api-key")
    );
    assert!(!crate::settings::Settings::default().dj_prompts.enabled);
}

#[derive(Clone, Default)]
pub(crate) struct Capture(pub(crate) Arc<Mutex<String>>);
impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Visitor<'a>(&'a mut String);
        impl tracing::field::Visit for Visitor<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                use std::fmt::Write;
                write!(self.0, "{}={value:?};", field.name()).unwrap();
            }
        }
        event.record(&mut Visitor(&mut self.0.lock().unwrap()));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
#[test]
fn logs_contain_outcome_only_not_key_prompt_response_or_url_path() {
    let capture = Capture::default();
    let logs = capture.0.clone();
    tracing::subscriber::with_default(capture, || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (url, rx, thread) = mock(
                "200 OK",
                "",
                envelope("private-response-canary"),
                Duration::ZERO,
            );
            let settings = config(format!("{url}/private-path-canary"));
            assert!(matches!(
                Service::default()
                    .interpret(&settings, "private-prompt-canary", &Allowed::default())
                    .await,
                Err(Error::Invalid)
            ));
            rx.recv_timeout(Duration::from_secs(1)).unwrap();
            thread.join().unwrap();
        });
    });
    let logs = logs.lock().unwrap();
    assert!(logs.contains("Invalid"));
    for denied in [
        "fake-api-key",
        "private-prompt-canary",
        "private-response-canary",
        "private-path-canary",
        "chat/completions",
    ] {
        assert!(!logs.contains(denied));
    }
}

#[test]
fn malformed_optional_preferences_do_not_erase_the_config_key() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "dj_sources = 17\n[dj_prompts]\napi_key = 'fake-api-key'\nenabled = 'invalid'\nmodel = []\nsend_tag_names = 17\n").unwrap();
    let settings = crate::settings::Settings::load(&path);
    assert!(!settings.dj_prompts.enabled);
    assert_eq!(settings.dj_prompts.api_key, "fake-api-key");
    settings.save(&path).unwrap();
    assert_eq!(
        crate::settings::Settings::load(&path).dj_prompts.api_key,
        "fake-api-key"
    );
}

#[tokio::test]
async fn legacy_config_and_actual_dj_post_match_the_golden_request() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let legacy = "[dj_prompts]\nenabled = true\nbase_url = 'http://localhost:12345/v1'\nmodel = 'fixture-model'\nsend_tag_names = false\napi_key = '  fake-api-key  '\n";
    std::fs::write(&path, legacy).unwrap();
    let settings = crate::settings::Settings::load(&path);
    settings.save(&path).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    let table: toml::Value = toml::from_str(&saved).unwrap();
    let mut expected: toml::Value = toml::from_str(legacy).unwrap();
    expected["dj_prompts"]["api_key"] = "fake-api-key".into();
    assert_eq!(table["dj_prompts"], expected["dj_prompts"]);

    let (url, rx, server) = mock("200 OK", "", envelope(VALID), Duration::ZERO);
    let mut config = crate::settings::Settings::load(&path).dj_prompts;
    config.base_url = url;
    Service::default()
        .interpret(&config, "More discoveries", &allowed())
        .await
        .unwrap();
    let wire = rx.recv().unwrap();
    server.join().unwrap();
    let (headers, body) = wire.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(headers.contains("authorization: Bearer fake-api-key"));
    let mut golden: Value =
        serde_json::from_str(include_str!("../tests/fixtures/dj-prompt-request.json")).unwrap();
    golden.sort_all_objects();
    assert_eq!(body, golden.to_string());
    println!(
        "synthetic DJ POST body SHA256 {:x}; serialized legacy config SHA256 {:x}",
        Sha256::digest(body),
        Sha256::digest(saved)
    );
}
