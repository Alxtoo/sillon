use super::*;
use crate::dj_prompts::{
    Allowed,
    tests::{Capture, VALID, config, envelope, mock, mock_replies},
};
use std::{net::TcpListener, sync::Arc};

#[tokio::test]
async fn loopback_failures_size_deadline_and_redirect() {
    let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
    redirect.set_nonblocking(true).unwrap();
    let location = format!(
        "Location: http://localhost:{}/stolen\r\n",
        redirect.local_addr().unwrap().port()
    );
    for (status, headers, body, delay, expected) in [
        (
            "429 Too Many Requests",
            "",
            "private-provider-error".into(),
            Duration::ZERO,
            Error::RateLimited,
        ),
        (
            "500 Server Error",
            "",
            "private-provider-error".into(),
            Duration::ZERO,
            Error::Provider,
        ),
        (
            "302 Found",
            location.as_str(),
            String::new(),
            Duration::ZERO,
            Error::Redirect,
        ),
        (
            "200 OK",
            "",
            "x".repeat(MAX_RESPONSE + 1),
            Duration::ZERO,
            Error::Oversize,
        ),
        (
            "200 OK",
            "",
            "not json".into(),
            Duration::ZERO,
            Error::Invalid,
        ),
        (
            "200 OK",
            "",
            envelope(VALID),
            Duration::from_millis(400),
            Error::Timeout,
        ),
    ] {
        let (url, rx, thread) = mock(status, headers, body, delay);
        let service = Service {
            timeout: Duration::from_millis(200),
            ..Default::default()
        };
        let result = service
            .interpret(&config(url), "hello", &Allowed::default())
            .await;
        assert_eq!(result.err(), Some(expected));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        thread.join().unwrap();
    }
    assert_eq!(
        redirect.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn one_in_flight_and_cancellation_releases_permit() {
    let (url, rx, thread) = mock("200 OK", "", envelope(VALID), Duration::from_millis(300));
    let service = Arc::new(Service::default());
    let settings = config(url);
    let s = service.clone();
    let c = settings.clone();
    let task = tokio::spawn(async move { s.interpret(&c, "hello", &Allowed::default()).await });
    tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(2)).unwrap())
        .await
        .unwrap();
    assert!(matches!(
        service
            .interpret(&settings, "hello", &Allowed::default())
            .await,
        Err(Error::Busy)
    ));
    task.abort();
    let _ = task.await;
    assert!(service.busy.try_acquire().is_ok());
    thread.join().unwrap();
}

#[tokio::test(start_paused = true)]
async fn rolling_budget_survives_failures_and_reopens_at_sixty_seconds() {
    let service = Service::default();
    for _ in 0..10 {
        service.budget().unwrap();
    }
    assert_eq!(service.budget(), Err(Error::Budget));
    tokio::time::advance(Duration::from_secs(59)).await;
    assert_eq!(service.budget(), Err(Error::Budget));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(service.budget(), Ok(()));
}

#[tokio::test]
async fn format_fallback_is_once_and_counts_both_attempts() {
    let unsupported = r#"{"error":{"param":"response_format","message":"unsupported"}}"#;
    for succeeds in [true, false] {
        let second = if succeeds {
            reply("200 OK", &envelope(&format!("Prose: {VALID}")))
        } else {
            reply("400 Bad Request", unsupported)
        };
        let (url, rx, thread) = mock_replies(
            vec![reply("400 Bad Request", unsupported), second],
            Duration::ZERO,
        );
        let service = Service::default();
        let result = service
            .interpret(&config(url), "hello", &Allowed::default())
            .await;
        assert_eq!(result.is_ok(), succeeds);
        let first = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let second = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        thread.join().unwrap();
        let body = |wire: &str| {
            serde_json::from_str::<Value>(wire.split_once("\r\n\r\n").unwrap().1).unwrap()
        };
        let mut expected = body(&first);
        assert_eq!(expected["max_tokens"], 1024);
        assert_eq!(body(&second)["max_tokens"], 1024);
        assert!(
            expected
                .as_object_mut()
                .unwrap()
                .remove("response_format")
                .is_some()
        );
        assert_eq!(body(&second), expected);
        assert_eq!(service.starts.lock().unwrap().len(), 2);
    }
    let (url, rx, thread) = mock("400 Bad Request", "", unsupported.into(), Duration::ZERO);
    let service = Service::default();
    for _ in 0..9 {
        service.budget().unwrap();
    }
    assert!(matches!(
        service
            .interpret(&config(url), "hello", &Allowed::default())
            .await,
        Err(Error::Budget)
    ));
    rx.recv_timeout(Duration::from_secs(1)).unwrap();
    thread.join().unwrap();
}

#[tokio::test]
async fn streaming_oversize_is_bounded_without_content_length() {
    let body = "x".repeat(MAX_RESPONSE / 2);
    let chunk = format!("{:x}\r\n{body}\r\n", body.len());
    let response = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{}0\r\n\r\n",
        chunk.repeat(3)
    );
    let (url, rx, thread) = mock_replies(vec![response], Duration::ZERO);
    assert!(matches!(
        Service::default()
            .interpret(&config(url), "hello", &Allowed::default())
            .await,
        Err(Error::Oversize)
    ));
    rx.recv_timeout(Duration::from_secs(1)).unwrap();
    thread.join().unwrap();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    depth: u8,
}

fn task() -> SchemaTask {
    SchemaTask {
        name: "synthetic_tree",
        instruction: "Return one JSON object describing the synthetic tree.",
        schema: json!({"type":"object","properties":{"depth":{"type":"integer","minimum":1,"maximum":3}},
            "required":["depth"],"additionalProperties":false}),
    }
}
fn depth(p: Proposal) -> Result<u8, Error> {
    (1..=3)
        .contains(&p.depth)
        .then_some(p.depth)
        .ok_or(Error::Invalid)
}
fn reply(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
const UNSUPPORTED: &str =
    r#"{"error":{"param":"response_format","message":"This model does not support json_schema"}}"#;

#[tokio::test]
async fn schema_negotiation_preserves_the_exact_payload_and_validation() {
    for fallback in [false, true] {
        for (content, expected) in [
            (r#"{"depth":2}"#, Ok(2)),
            (r#"{"depth":4}"#, Err(Error::Invalid)),
            (r#"{"depth":2,"extra":0}"#, Err(Error::Invalid)),
            (r#"{"depth":2,"depth":1}"#, Err(Error::Invalid)),
            (r#"prose {"depth":2}"#, Err(Error::Invalid)),
            (r#"{"depth":2} trailing"#, Err(Error::Invalid)),
        ] {
            let mut replies = Vec::new();
            if fallback {
                replies.push(reply("422 Unprocessable Entity", UNSUPPORTED));
            }
            replies.push(reply("200 OK", &envelope(content)));
            let (url, rx, server) = mock_replies(replies, Duration::ZERO);
            let mut config = config(url);
            config.send_tag_names = true;
            config.api_key.clear();
            let result = Service::default()
                .request_schema(&config, task(), "Invented prompt", depth)
                .await;
            assert_eq!(result, expected);
            server.join().unwrap();
            let mut bodies = rx.into_iter().map(|wire| {
                let (headers, body) = wire.split_once("\r\n\r\n").unwrap();
                assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1"));
                assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
                serde_json::from_str::<Value>(body).unwrap()
            });
            let mut first = bodies.next().unwrap();
            let mut schema = task().schema;
            schema.sort_all_objects();
            let format = json!({"type":"json_schema","json_schema":{"name":"synthetic_tree","strict":true,"schema":schema}});
            assert_eq!(
                first.as_object_mut().unwrap().remove("response_format"),
                Some(format)
            );
            assert_eq!(
                first,
                json!({"model":"fixture-model","max_tokens":4096,
                "messages":[{"role":"system","content":format!("{}\n{schema}",task().instruction)},
                {"role":"user","content":"Invented prompt"}]})
            );
            assert_eq!(bodies.next(), fallback.then_some(first));
            assert!(bodies.next().is_none());
        }
    }
}

#[tokio::test]
async fn schema_fallback_is_limited_to_explicit_unsupported_format() {
    for (status, body, expected) in [
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format","message":"invalid schema"}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format","message":"unsupported keyword oneOf"}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format","code":"invalid_request_error","message":"Invalid schema: a keyword in response_format is not supported."}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format","code":"unsupported_value","message":"Invalid schema: keyword 'minimum' in the count field is not supported."}}"#,
            Error::Provider,
        ),
        (
            "422 Unprocessable Entity",
            r#"{"error":{"param":"response_format","code":"unsupported_parameter","message":"Invalid schema: keyword 'maximum' in the count field is not supported."}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format.type","code":"unsupported_value","message":"'response_format.type' : value is not one of the allowed values ['text','json_schema']"}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"type":"invalid_json_schema","param":"response_format","code":"unsupported_parameter","message":"Unsupported parameter: 'response_format'."}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format","code":"unsupported_value","message":{"keyword":"minimum"}}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"","code":"unsupported_parameter","message":"Unsupported"}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":["response_format","json_schema","schema"],"message":"This model does not support json_schema."}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"message":"Model validation does not support json_schema."}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"param":"model","message":"unsupported"}}"#,
            Error::Provider,
        ),
        ("500 Server Error", UNSUPPORTED, Error::Provider),
        (
            "400 Bad Request",
            r#"{"error":{"param":"response_format.json_schema.schema","message":"unsupported response_format"}}"#,
            Error::Provider,
        ),
        (
            "400 Bad Request",
            r#"{"error":{"message":"unsupported response_format.json_schema.schema.properties"}}"#,
            Error::Provider,
        ),
        ("429 Too Many Requests", UNSUPPORTED, Error::RateLimited),
        ("307 Temporary Redirect", UNSUPPORTED, Error::Redirect),
        ("200 OK", "not an envelope", Error::Invalid),
        (
            "200 OK",
            r#"{"choices":[{"message":{"content":null}}]}"#,
            Error::Invalid,
        ),
    ] {
        let (url, rx, server) = mock(status, "", body.to_owned(), Duration::ZERO);
        let service = Service::default();
        assert_eq!(
            service
                .request_schema(&config(url), task(), "hello", depth)
                .await,
            Err(expected)
        );
        server.join().unwrap();
        assert_eq!(rx.into_iter().count(), 1);
        assert_eq!(service.starts.lock().unwrap().len(), 1);
    }
    let rejected = reply("400 Bad Request", UNSUPPORTED);
    let (url, rx, server) = mock_replies(vec![rejected.clone(), rejected], Duration::ZERO);
    assert_eq!(
        Service::default()
            .request_schema(&config(url), task(), "hello", depth)
            .await,
        Err(Error::Provider)
    );
    server.join().unwrap();
    assert_eq!(rx.into_iter().count(), 2);
}

#[tokio::test]
async fn explicit_model_format_rejection_allows_one_schema_fallback() {
    for message in [
        "This model does not support the json_schema response format.",
        "Model 'audit-model' does not support json_schema.",
        "Model fixture-model does not support json_schema.",
        "The json_schema response format is unsupported by model 'test-2.1'.",
        "Unsupported parameter: 'response_format'.",
        "'response_format.type' : value is not one of the allowed values ['text','json_object']",
        "This response_format type is unavailable now",
    ] {
        expect_schema_fallback(json!({"error":{"type":"invalid_request_error","message":message}}))
            .await;
    }
    for (param, code) in [
        ("response_format", "unsupported_parameter"),
        ("response_format.type", "unsupported_value"),
    ] {
        expect_schema_fallback(json!({"error":{"param":param,"code":code}})).await;
    }
    let message = "Invalid parameter: 'response_format' of type 'json_schema' is not supported with this model. Learn more about supported models at the Structured Outputs guide: https://example.invalid/guide";
    for param in [Value::Null, json!(""), json!("  ")] {
        expect_schema_fallback(json!({"error":{
            "type":"invalid_request_error","param":param,"code":null,"message":message
        }}))
        .await;
    }
}

async fn expect_schema_fallback(error: Value) {
    let (url, rx, server) = mock_replies(
        vec![
            reply("400 Bad Request", &error.to_string()),
            reply("200 OK", &envelope(r#"{"depth":2}"#)),
        ],
        Duration::ZERO,
    );
    assert_eq!(
        Service::default()
            .request_schema(&config(url), task(), "hello", depth)
            .await,
        Ok(2),
        "{error}"
    );
    server.join().unwrap();
    let bodies: Vec<Value> = rx
        .into_iter()
        .map(|wire| serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap())
        .collect();
    assert_eq!(bodies.len(), 2);
    let mut first = bodies[0].clone();
    assert_eq!(first["response_format"]["json_schema"]["strict"], true);
    first.as_object_mut().unwrap().remove("response_format");
    assert_eq!(first, bodies[1]);
}

#[tokio::test]
async fn malformed_dj_key_preserves_legacy_budget_before_any_post() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut settings = config(format!("http://{}/v1", listener.local_addr().unwrap()));
    settings.api_key = "invalid\nheader".into();
    let service = Service::default();
    for _ in 0..10 {
        assert_eq!(
            service
                .interpret(&settings, "hello", &Allowed::default())
                .await
                .err(),
            Some(Error::Configuration)
        );
    }
    for key in ["invalid\nheader", "valid-synthetic-key"] {
        settings.api_key = key.into();
        assert_eq!(
            service
                .interpret(&settings, "hello", &Allowed::default())
                .await
                .err(),
            Some(Error::Budget)
        );
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn schema_and_dj_share_the_slot_and_every_post_including_cancel_and_fallback() {
    let service = Arc::new(Service::default());
    let (url, rx, server) = mock("200 OK", "", envelope("{}"), Duration::from_millis(500));
    let client = service.clone();
    let active = tokio::spawn(async move {
        client
            .request_schema(&config(url), task(), "hello", depth)
            .await
    });
    tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(2)).unwrap())
        .await
        .unwrap();
    let (url, rx, dj_server) =
        mock_replies(vec![reply("200 OK", &envelope(VALID)); 8], Duration::ZERO);
    let settings = config(url);
    assert_eq!(
        service
            .interpret(&settings, "hello", &Allowed::default())
            .await
            .err(),
        Some(Error::Busy)
    );
    active.abort();
    assert!(active.await.unwrap_err().is_cancelled());
    for _ in 0..8 {
        service
            .interpret(&settings, "hello", &Allowed::default())
            .await
            .unwrap();
    }
    dj_server.join().unwrap();
    assert_eq!(rx.into_iter().count(), 8);
    server.join().unwrap();
    let (url, rx, server) = mock(
        "400 Bad Request",
        "",
        UNSUPPORTED.to_owned(),
        Duration::ZERO,
    );
    let settings = config(url);
    assert_eq!(
        service
            .request_schema(&settings, task(), "hello", depth)
            .await,
        Err(Error::Budget)
    );
    server.join().unwrap();
    assert_eq!(rx.into_iter().count(), 1);
    assert_eq!(
        service
            .interpret(&settings, "hello", &Allowed::default())
            .await
            .err(),
        Some(Error::Budget)
    );
}

#[tokio::test]
async fn schema_timeout_spans_both_attempts() {
    let (url, rx, server) = mock_replies(
        vec![
            reply("400 Bad Request", UNSUPPORTED),
            reply("200 OK", &envelope(r#"{"depth":2}"#)),
        ],
        Duration::from_millis(600),
    );
    let service = Service {
        timeout: Duration::from_millis(1000),
        ..Default::default()
    };
    assert_eq!(
        service
            .request_schema(&config(url), task(), "hello", depth)
            .await,
        Err(Error::Timeout)
    );
    server.join().unwrap();
    assert_eq!(rx.into_iter().count(), 2);
}

#[tokio::test]
async fn local_validation_failures_do_not_spend_the_budget() {
    let (url, rx, server) = mock("200 OK", "", envelope(r#"{"depth":3}"#), Duration::ZERO);
    let mut s = config(url);
    let service = Service::default();
    s.enabled = false;
    assert_eq!(
        service.request_schema(&s, task(), "hello", depth).await,
        Err(Error::Disabled)
    );
    s.enabled = true;
    for text in [" ", &"é".repeat(501)] {
        assert_eq!(
            service.request_schema(&s, task(), text, depth).await,
            Err(Error::Prompt)
        );
    }
    s.api_key = "bad\nheader".into();
    assert_eq!(
        service.request_schema(&s, task(), "hello", depth).await,
        Err(Error::Configuration)
    );
    s.api_key.clear();
    assert_eq!(
        service.request_schema(&s, task(), "hello", depth).await,
        Ok(3)
    );
    server.join().unwrap();
    assert_eq!(rx.into_iter().count(), 1);
    assert_eq!(service.starts.lock().unwrap().len(), 1);
}

#[test]
fn schema_diagnostics_hide_request_and_response_even_on_fallback() {
    let capture = Capture::default();
    let logs = capture.0.clone();
    tracing::subscriber::with_default(capture, || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (url, rx, server) = mock_replies(
                vec![
                    reply("422 Unprocessable Entity", UNSUPPORTED),
                    reply("200 OK", &envelope("synthetic-answer-canary")),
                ],
                Duration::ZERO,
            );
            let settings = config(format!("{url}/synthetic-path-canary"));
            assert_eq!(
                Service::default()
                    .request_schema(&settings, task(), "synthetic-prompt-canary", depth)
                    .await,
                Err(Error::Invalid)
            );
            server.join().unwrap();
            assert_eq!(rx.into_iter().count(), 2);
        });
    });
    let logs = logs.lock().unwrap();
    assert!(logs.contains("Invalid"));
    for secret in [
        "fake-api-key",
        "synthetic_tree",
        "does not support json_schema",
        "synthetic-answer-canary",
        "synthetic-path-canary",
        "synthetic-prompt-canary",
        "chat/completions",
    ] {
        assert!(!logs.contains(secret));
    }
}
