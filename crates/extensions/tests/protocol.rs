use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Mutex;
use ytm_extensions::manifest::Capability;
use ytm_extensions::protocol::*;

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<Command>>,
    hang: bool,
}
impl Backend for Fake {
    fn command(&self, command: Command) -> Job<'_, Result<(), ()>> {
        Box::pin(async move {
            if self.hang {
                std::future::pending::<()>().await;
            }
            self.calls.lock().unwrap().push(command);
            Ok(())
        })
    }
}
fn request(method: &str, params: Value) -> Request {
    parse(
        serde_json::to_string(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .unwrap()
            .as_bytes(),
    )
    .unwrap()
}
#[tokio::test]
async fn every_method_is_gated_and_commands_are_typed() {
    let backend = Fake::default();
    let methods = [
        ("now_playing.get", json!({}), None),
        ("queue.get", json!({}), None),
        ("playback.play", json!({}), Some(Command::Play)),
        ("playback.pause", json!({}), Some(Command::Pause)),
        ("playback.next", json!({}), Some(Command::Next)),
        ("playback.previous", json!({}), Some(Command::Previous)),
        (
            "playback.seek",
            json!({"position_s":3.5}),
            Some(Command::Seek(3.5)),
        ),
        (
            "queue.add",
            json!({"video_ids":["fake_ID-001"],"next":true}),
            Some(Command::Add {
                video_ids: vec!["fake_ID-001".into()],
                next: true,
            }),
        ),
    ];
    let snapshot = Snapshot::default();
    for (method, params, expected) in methods {
        let (reply, timeout) = dispatch(
            request(method, params.clone()),
            &BTreeSet::new(),
            &snapshot,
            &backend,
        )
        .await;
        assert_eq!(reply["error"]["code"], -32003);
        assert!(!timeout);
        let cap = required(method).unwrap();
        let (reply, _) =
            dispatch(request(method, params), &[cap].into(), &snapshot, &backend).await;
        assert!(reply.get("result").is_some(), "{reply}");
        if let Some(expected) = expected {
            assert_eq!(backend.calls.lock().unwrap().pop(), Some(expected));
        }
    }
    assert!(backend.calls.lock().unwrap().is_empty());
}
#[tokio::test]
async fn params_unknown_methods_and_bounded_queue() {
    let backend = Fake::default();
    let all = [
        Capability::Track,
        Capability::ReadQueue,
        Capability::ControlQueue,
        Capability::ControlPlayback,
    ]
    .into();
    for (method, params) in [
        ("playback.seek", json!({"position_s":-1})),
        ("playback.seek", json!({"position_s":"1"})),
        ("playback.seek", json!({"position_s":1,"extra":true})),
        ("playback.play", json!({"extra":true})),
        ("now_playing.get", json!([])),
        ("queue.get", json!(null)),
        ("queue.add", json!({"video_ids":[],"next":false})),
        (
            "queue.add",
            json!({"video_ids":vec!["fake_ID-001";51],"next":false}),
        ),
        ("queue.add", json!({"video_ids":["bad"],"next":false})),
        ("queue.add", json!({"video_ids":["fake_ID-001"]})),
        (
            "queue.add",
            json!({"video_ids":["fake_ID-001"],"next":false,"playlist_id":"fake"}),
        ),
    ] {
        assert_eq!(
            dispatch(
                request(method, params),
                &all,
                &Snapshot::default(),
                &backend
            )
            .await
            .0["error"]["code"],
            -32602,
            "{method}"
        );
    }
    for method in [
        "playlist.add",
        "file.read",
        "network.get",
        "account.id",
        "stream.resolve",
        "unknown",
    ] {
        assert_eq!(
            dispatch(
                request(method, json!({})),
                &all,
                &Snapshot::default(),
                &backend
            )
            .await
            .0["error"]["code"],
            -32601
        );
    }
    let snapshot = Snapshot {
        track: None,
        queue: vec![
            QueueItem {
                video_id: "fake_ID-001".into(),
                title: "x".repeat(300),
                artists: vec![],
                current: false
            };
            1000
        ],
    };
    let reply = dispatch(request("queue.get", json!({})), &all, &snapshot, &backend)
        .await
        .0;
    assert!(reply["result"].as_array().unwrap().len() <= 500);
    assert!(serde_json::to_vec(&reply).unwrap().len() < MAX_LINE);
    assert!(backend.calls.lock().unwrap().is_empty());
}
#[tokio::test(start_paused = true)]
async fn request_timeout_cancels_and_sliding_rate_limit_has_exact_boundary() {
    let backend = Fake {
        hang: true,
        ..Default::default()
    };
    let before = tokio::time::Instant::now();
    let (reply, timed_out) = dispatch(
        request("playback.play", json!({})),
        &[Capability::ControlPlayback].into(),
        &Snapshot::default(),
        &backend,
    )
    .await;
    assert!(timed_out);
    assert_eq!(reply["error"]["code"], -32001);
    assert_eq!(
        tokio::time::Instant::now() - before,
        std::time::Duration::from_secs(2)
    );
    assert!(backend.calls.lock().unwrap().is_empty());
    let mut rate = RateLimit::default();
    for _ in 0..20 {
        assert!(rate.allow(before));
    }
    assert!(!rate.allow(before));
    assert!(!rate.allow(before + std::time::Duration::from_millis(999)));
    assert!(rate.allow(before + std::time::Duration::from_secs(1)));
}
#[tokio::test]
async fn malformed_json_and_line_limits_are_bounded_errors() {
    for bad in [
        "{",
        "[]",
        "null",
        r#"{"jsonrpc":"1.0","id":1,"method":"queue.get"}"#,
        r#"{"jsonrpc":"2.0","method":"queue.get"}"#,
    ] {
        assert!(parse(bad.as_bytes()).is_err());
    }
    let valid = vec![b' '; MAX_LINE - 1]
        .into_iter()
        .chain(*b"\n")
        .collect::<Vec<_>>();
    assert_eq!(line(&mut &valid[..]).await.unwrap().len(), MAX_LINE);
    let large = vec![b'x'; MAX_LINE + 1];
    assert_eq!(line(&mut &large[..]).await.unwrap_err(), "line_limit");
}
