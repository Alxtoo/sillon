//! Read-only stream widget server compatible with Pear Desktop's Amuse plugin
//! (docs/local-apis.md §1). Minimal HTTP/1.x: one request per connection.

use super::{publish, run_switch};
use crate::{
    ArtworkUrl, IntegrationConfig, IntegrationStatus, LocalApiProblem, LocalApiStatus,
    hub::{Snapshot, Status},
    smtc,
};
use serde_json::{Value, json};
use socket2::{Domain, Socket, Type};
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::JoinSet,
    time::{Duration, Instant, timeout},
};

pub const PORT: u16 = 9863;
const HEAD_LIMIT: usize = 8 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CONNECTIONS: usize = 32;

fn field(s: &mut IntegrationStatus) -> &mut LocalApiStatus {
    &mut s.widget_server
}

pub fn valid_video_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

/// `m:ss`, or `h:mm:ss` from one hour.
pub fn human(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The Amuse `/query` body; the empty query when there is no titled track.
pub fn body(s: &Snapshot, now: Instant, artwork: &ArtworkUrl) -> Value {
    let track = s.track.as_deref().filter(|t| !t.title.trim().is_empty());
    let has_song = track.is_some();
    let position = if has_song { s.position_now(now) } else { 0.0 };
    let duration = track.and(s.duration_s.filter(|d| d.is_finite() && *d > 0.0));
    let whole_position = position.floor() as u64;
    let whole_duration = duration.map_or(0, |d| d.round() as u64);
    let human = |secs| if has_song { human(secs) } else { String::new() };
    let id = track
        .map(|t| t.video_id.as_str())
        .filter(|id| valid_video_id(id))
        .unwrap_or("");
    json!({
        "player": {
            "hasSong": has_song,
            "isPaused": !has_song
                || !matches!(s.status, Status::Playing | Status::Loading | Status::Buffering),
            "volumePercent": if has_song { s.volume.map_or(0, |v| v.round() as u64) } else { 0 },
            "seekbarCurrentPosition": whole_position,
            "seekbarCurrentPositionHuman": human(whole_position),
            "statePercent": duration.map_or(0.0, |d| (position / d).clamp(0.0, 1.0)),
            "likeStatus": "INDIFFERENT",
            "repeatType": "NONE",
        },
        "track": {
            "author": track.map_or("", |t| t.artist.as_str()),
            "title": track.map_or("", |t| t.title.as_str()),
            "album": track.and_then(|t| t.album.as_deref()).unwrap_or(""),
            "cover": track.and_then(|t| smtc::cover(t, artwork)).unwrap_or_default(),
            "duration": whole_duration,
            "durationHuman": human(whole_duration),
            "url": if id.is_empty() {
                String::new()
            } else {
                format!("https://music.youtube.com/watch?v={id}")
            },
            "id": id,
            "isVideo": false,
            "isAdvertisement": false,
            "inLibrary": false,
        },
    })
}

/// The full reply to a request head, or `None` to close without replying.
fn respond(head: &[u8], json: impl FnOnce() -> Vec<u8>) -> Option<Vec<u8>> {
    let line = head.split(|&b| b == b'\n').next()?;
    let line = std::str::from_utf8(line).ok()?.trim_end_matches('\r');
    let mut parts = line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
        return None;
    }
    let path = target.split('?').next().unwrap_or_default();
    let (status, content_type, body) = match method {
        "OPTIONS" => ("204 No Content", None, Vec::new()),
        "GET" | "HEAD" => match path {
            "/query" | "/api" => ("200 OK", Some("application/json; charset=utf-8"), json()),
            "/" => (
                "200 OK",
                Some("text/plain; charset=utf-8"),
                b"Sillon stream widget server (Amuse compatible). Read-only: GET /query\n".to_vec(),
            ),
            _ => ("404 Not Found", None, Vec::new()),
        },
        _ => ("405 Method Not Allowed", None, Vec::new()),
    };
    let mut reply = format!("HTTP/1.1 {status}\r\n");
    if let Some(content_type) = content_type {
        reply += &format!("Content-Type: {content_type}\r\n");
    }
    reply += "Access-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n";
    if status.starts_with("405") {
        reply += "Allow: GET, HEAD, OPTIONS\r\n";
    }
    if method == "OPTIONS" {
        // RFC 9110 forbids Content-Length on 204.
        reply += "Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Allow-Private-Network: true\r\nAccess-Control-Max-Age: 600\r\n";
    } else {
        reply += &format!("Content-Length: {}\r\n", body.len());
    }
    reply += "Connection: close\r\n\r\n";
    let mut reply = reply.into_bytes();
    if method != "HEAD" {
        reply.extend(body);
    }
    Some(reply)
}

fn head_end(buf: &[u8]) -> Option<usize> {
    (0..buf.len()).find_map(|i| {
        let rest = &buf[i..];
        if rest.starts_with(b"\r\n\r\n") {
            Some(i + 4)
        } else if rest.starts_with(b"\n\n") {
            Some(i + 2)
        } else {
            None
        }
    })
}

async fn read_head(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = head_end(&buf[..buf.len().min(HEAD_LIMIT)]) {
            buf.truncate(end);
            return Some(buf);
        }
        if buf.len() >= HEAD_LIMIT {
            return None;
        }
    }
}

async fn handle(
    mut stream: TcpStream,
    snapshots: watch::Receiver<Snapshot>,
    artwork: ArtworkUrl,
    head_timeout: Duration,
) {
    let Ok(Some(head)) = timeout(head_timeout, read_head(&mut stream)).await else {
        return;
    };
    let Some(reply) = respond(&head, || {
        let snapshot = snapshots.borrow().clone();
        body(&snapshot, Instant::now(), &artwork)
            .to_string()
            .into_bytes()
    }) else {
        return;
    };
    let _ = timeout(head_timeout, async {
        stream.write_all(&reply).await?;
        stream.shutdown().await
    })
    .await;
}

pub(crate) async fn serve(
    listener: TcpListener,
    snapshots: watch::Receiver<Snapshot>,
    artwork: ArtworkUrl,
    head_timeout: Duration,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    // Dropping the set (switch off, stop) aborts open connections.
    let mut connections = JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        match listener.accept().await {
            Ok((stream, _)) => {
                // Over the cap: the stream is dropped, closing the connection at once.
                let Ok(permit) = permits.clone().try_acquire_owned() else {
                    continue;
                };
                let (snapshots, artwork) = (snapshots.clone(), artwork.clone());
                connections.spawn(async move {
                    handle(stream, snapshots, artwork, head_timeout).await;
                    drop(permit);
                });
            }
            Err(error) => {
                tracing::debug!(kind = ?error.kind(), "stream widget accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

fn problem(error: &io::Error) -> LocalApiProblem {
    // Windows reports a port held with SO_EXCLUSIVEADDRUSE as access denied.
    match error.kind() {
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied => LocalApiProblem::InUse,
        _ => LocalApiProblem::Unavailable,
    }
}

/// Windows lets us bind 127.0.0.1 while another app (Pear Desktop listens on `::`) holds
/// the port on a wildcard address, which would then still get Amuse's requests. Probe
/// `0.0.0.0`, v6-only `[::]` and dual-stack `[::]` (Node's default, which Windows reports
/// only to another dual-stack bind) with binds that never listen; each probe is dropped at once.
fn wildcard_in_use(port: u16) -> Option<io::Error> {
    let v4 = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    let v6 = SocketAddr::from((Ipv6Addr::UNSPECIFIED, port));
    [(v4, None), (v6, Some(true)), (v6, Some(false))]
        .into_iter()
        .find_map(|(addr, only_v6)| {
            // Other errors (no IPv6 on this PC) are left to the real bind.
            let socket = Socket::new(Domain::for_address(addr), Type::STREAM, None).ok()?;
            if let Some(only_v6) = only_v6 {
                socket.set_only_v6(only_v6).ok()?;
            }
            socket
                .bind(&addr.into())
                .err()
                .filter(|error| problem(error) == LocalApiProblem::InUse)
        })
}

pub(crate) async fn supervise(
    config: watch::Receiver<IntegrationConfig>,
    stop: watch::Receiver<bool>,
    status: watch::Sender<IntegrationStatus>,
    snapshots: watch::Receiver<Snapshot>,
    artwork: ArtworkUrl,
    addr: SocketAddr,
) {
    run_switch(
        config,
        |c| c.widget_server,
        stop,
        || {
            let (status, snapshots, artwork) = (status.clone(), snapshots.clone(), artwork.clone());
            async move {
                let bound = match wildcard_in_use(addr.port()) {
                    Some(error) => Err(error),
                    None => TcpListener::bind(addr).await,
                };
                match bound {
                    Ok(listener) => {
                        publish(&status, field, LocalApiStatus::Listening);
                        tracing::info!(port = addr.port(), "stream widget server listening");
                        serve(listener, snapshots, artwork, HEAD_TIMEOUT).await;
                    }
                    Err(error) => {
                        tracing::warn!(port = addr.port(), kind = ?error.kind(), code = ?error.raw_os_error(), "stream widget server could not start");
                        publish(&status, field, LocalApiStatus::Failed(problem(&error)));
                    }
                }
            }
        },
        || {
            publish(&status, field, LocalApiStatus::Off);
            tracing::info!("stream widget server stopped");
            std::future::ready(())
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::TrackMeta;

    fn artwork() -> ArtworkUrl {
        Arc::new(|url, size| Some(format!("{url}=s{size}")))
    }

    fn snapshot(now: Instant) -> Snapshot {
        Snapshot {
            track: Some(Arc::new(TrackMeta {
                video_id: "fake_Id-1".into(),
                title: "Fake song".into(),
                artist: "Artist A, Artist B".into(),
                primary_artist: Some("Artist A".into()),
                album: Some("Fake album".into()),
                duration_s: Some(198.0),
                thumbnail: Some("https://example.invalid/art".into()),
            })),
            play: 1,
            status: Status::Paused,
            position_s: 83.7,
            position_at: now,
            duration_s: Some(198.4),
            seeks: 0,
            positions: 1,
            volume: Some(59.6),
            muted: false,
        }
    }

    fn empty() -> Value {
        json!({
            "player": {
                "hasSong": false, "isPaused": true, "volumePercent": 0,
                "seekbarCurrentPosition": 0, "seekbarCurrentPositionHuman": "",
                "statePercent": 0.0, "likeStatus": "INDIFFERENT", "repeatType": "NONE",
            },
            "track": {
                "author": "", "title": "", "album": "", "cover": "", "duration": 0,
                "durationHuman": "", "url": "", "id": "", "isVideo": false,
                "isAdvertisement": false, "inLibrary": false,
            },
        })
    }

    #[test]
    fn full_track_body_matches_the_amuse_contract() {
        let now = Instant::now();
        let s = snapshot(now);
        assert_eq!(
            body(&s, now, &artwork()),
            json!({
                "player": {
                    "hasSong": true, "isPaused": true, "volumePercent": 60,
                    "seekbarCurrentPosition": 83, "seekbarCurrentPositionHuman": "1:23",
                    "statePercent": 83.7 / 198.4, "likeStatus": "INDIFFERENT",
                    "repeatType": "NONE",
                },
                "track": {
                    "author": "Artist A, Artist B", "title": "Fake song", "album": "Fake album",
                    "cover": "https://example.invalid/art=s300", "duration": 198,
                    "durationHuman": "3:18",
                    "url": "https://music.youtube.com/watch?v=fake_Id-1", "id": "fake_Id-1",
                    "isVideo": false, "isAdvertisement": false, "inLibrary": false,
                },
            })
        );
    }

    #[test]
    fn missing_or_untitled_track_is_the_empty_query() {
        let now = Instant::now();
        let mut s = snapshot(now);
        let mut untitled = (*s.track.clone().unwrap()).clone();
        untitled.title = "  ".into();
        s.track = Some(Arc::new(untitled));
        assert_eq!(body(&s, now, &artwork()), empty());
        s.track = None;
        assert_eq!(body(&s, now, &artwork()), empty());
    }

    #[test]
    fn human_time_formats() {
        for (secs, text) in [
            (0, "0:00"),
            (9, "0:09"),
            (83, "1:23"),
            (599, "9:59"),
            (3599, "59:59"),
            (3600, "1:00:00"),
            (3725, "1:02:05"),
            (36_000, "10:00:00"),
        ] {
            assert_eq!(human(secs), text);
        }
    }

    #[test]
    fn state_percent_clamps_and_is_zero_without_duration() {
        let now = Instant::now();
        let mut s = snapshot(now);
        s.status = Status::Playing;
        s.position_s = 500.0;
        s.duration_s = None;
        let b = body(&s, now, &artwork());
        assert_eq!(b["player"]["statePercent"], 0.0);
        assert_eq!(b["track"]["duration"], 0);
        assert_eq!(b["track"]["durationHuman"], "0:00");
        assert_eq!(b["player"]["seekbarCurrentPosition"], 500);
        s.duration_s = Some(f64::NAN);
        assert_eq!(body(&s, now, &artwork())["player"]["statePercent"], 0.0);
        s.duration_s = Some(100.0);
        // position_now caps at the duration, so the fraction stays within 0..=1.
        assert_eq!(body(&s, now, &artwork())["player"]["statePercent"], 1.0);
        s.position_s = 0.0;
        assert_eq!(body(&s, now, &artwork())["player"]["statePercent"], 0.0);
    }

    #[test]
    fn is_paused_follows_status() {
        let now = Instant::now();
        let mut s = snapshot(now);
        for (status, paused) in [
            (Status::Playing, false),
            (Status::Loading, false),
            (Status::Buffering, false),
            (Status::Paused, true),
            (Status::Stopped, true),
        ] {
            s.status = status;
            assert_eq!(
                body(&s, now, &artwork())["player"]["isPaused"],
                paused,
                "{status:?}"
            );
        }
    }

    #[test]
    fn video_id_validation_gates_url_and_id() {
        for (id, ok) in [
            ("a", true),
            ("AZaz09_-", true),
            (&"x".repeat(64), true),
            ("", false),
            (&"x".repeat(65), false),
            ("bad id", false),
            ("a/b", false),
            ("é", false),
            ("a?b=c", false),
        ] {
            assert_eq!(valid_video_id(id), ok, "{id}");
            let now = Instant::now();
            let mut s = snapshot(now);
            let mut track = (*s.track.clone().unwrap()).clone();
            track.video_id = id.to_string();
            s.track = Some(Arc::new(track));
            let b = body(&s, now, &artwork());
            assert_eq!(b["track"]["id"], if ok { id } else { "" });
            assert_eq!(b["track"]["url"].as_str().unwrap().is_empty(), !ok);
        }
    }

    #[test]
    fn cover_uses_the_media_controls_rule() {
        let now = Instant::now();
        let mut s = snapshot(now);
        let cover =
            |s: &Snapshot, artwork: &ArtworkUrl| body(s, now, artwork)["track"]["cover"].clone();
        assert_eq!(cover(&s, &artwork()), "https://example.invalid/art=s300");
        let insecure: ArtworkUrl = Arc::new(|_, _| Some("http://example.invalid/x".into()));
        assert_eq!(cover(&s, &insecure), "");
        let none: ArtworkUrl = Arc::new(|_, _| None);
        assert_eq!(cover(&s, &none), "");
        let mut track = (*s.track.clone().unwrap()).clone();
        track.thumbnail = Some("http://example.invalid/art".into());
        s.track = Some(Arc::new(track));
        assert_eq!(cover(&s, &artwork()), "");
    }

    async fn server(head_timeout: Duration) -> (SocketAddr, watch::Sender<Snapshot>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = watch::channel(snapshot(Instant::now()));
        tokio::spawn(serve(listener, rx, artwork(), head_timeout));
        (addr, tx)
    }

    async fn exchange(addr: SocketAddr, request: &[u8]) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request).await.unwrap();
        let mut reply = Vec::new();
        timeout(Duration::from_secs(5), stream.read_to_end(&mut reply))
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(reply).unwrap()
    }

    fn split(reply: &str) -> (Vec<&str>, &str) {
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (head.split("\r\n").collect(), body)
    }

    const COMMON: [&str; 4] = [
        "Access-Control-Allow-Origin: *",
        "Cache-Control: no-store",
        "X-Content-Type-Options: nosniff",
        "Connection: close",
    ];

    #[tokio::test]
    async fn http_get_head_options_and_errors() {
        let (addr, _tx) = server(HEAD_TIMEOUT).await;
        for path in ["/query", "/api", "/query?x=1"] {
            let reply = exchange(
                addr,
                format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
            )
            .await;
            let (head, body) = split(&reply);
            assert_eq!(head[0], "HTTP/1.1 200 OK");
            assert!(head.contains(&"Content-Type: application/json; charset=utf-8"));
            assert!(head.contains(&format!("Content-Length: {}", body.len()).as_str()));
            for header in COMMON {
                assert!(head.contains(&header), "{header}");
            }
            let json: Value = serde_json::from_str(body).unwrap();
            assert_eq!(json["track"]["title"], "Fake song");
            assert_eq!(json["player"]["volumePercent"], 60);
        }
        let get = exchange(addr, b"GET /query HTTP/1.0\n\n").await;
        let head = exchange(addr, b"HEAD /query HTTP/1.1\r\n\r\n").await;
        let (get_head, get_body) = split(&get);
        let (head_head, head_body) = split(&head);
        assert!(!get_body.is_empty() && head_body.is_empty());
        assert_eq!(get_head, head_head);

        let root = exchange(addr, b"GET / HTTP/1.1\r\n\r\n").await;
        let (head, body) = split(&root);
        assert_eq!(head[0], "HTTP/1.1 200 OK");
        assert!(head.contains(&"Content-Type: text/plain; charset=utf-8"));
        assert!(body.contains("Read-only"));

        let preflight = exchange(
            addr,
            b"OPTIONS /query HTTP/1.1\r\nOrigin: https://example.invalid\r\nAccess-Control-Request-Private-Network: true\r\n\r\n",
        )
        .await;
        let (head, body) = split(&preflight);
        assert_eq!(head[0], "HTTP/1.1 204 No Content");
        assert!(body.is_empty());
        for header in COMMON.into_iter().chain([
            "Access-Control-Allow-Methods: GET, HEAD, OPTIONS",
            "Access-Control-Allow-Headers: Content-Type",
            "Access-Control-Allow-Private-Network: true",
            "Access-Control-Max-Age: 600",
        ]) {
            assert!(head.contains(&header), "{header}");
        }
        assert!(!head.iter().any(|h| h.starts_with("Content-Length")));

        for (request, status) in [
            (&b"GET /nope HTTP/1.1\r\n\r\n"[..], "HTTP/1.1 404 Not Found"),
            (
                b"POST /query HTTP/1.1\r\nContent-Length: 0\r\n\r\n",
                "HTTP/1.1 405 Method Not Allowed",
            ),
            (
                b"DELETE / HTTP/1.1\r\n\r\n",
                "HTTP/1.1 405 Method Not Allowed",
            ),
        ] {
            let reply = exchange(addr, request).await;
            let (head, body) = split(&reply);
            assert_eq!(head[0], status);
            assert!(body.is_empty());
            assert!(head.contains(&"Content-Length: 0"));
            assert_eq!(
                head.contains(&"Allow: GET, HEAD, OPTIONS"),
                status.contains("405")
            );
            for header in COMMON {
                assert!(head.contains(&header), "{header}");
            }
            assert!(!head.iter().any(|h| h.starts_with("Content-Type")));
        }
        for malformed in [
            &b"GET /query\r\n\r\n"[..],
            b"GET /query SPDY/3\r\n\r\n",
            b"GET /query HTTP/1.2\r\n\r\n",
            b"GET /query HTTP/1.10\r\n\r\n",
            b"GET /query HTTP/1.\r\n\r\n",
            b"\r\n\r\n",
        ] {
            assert_eq!(exchange(addr, malformed).await, "");
        }
    }

    #[tokio::test]
    async fn oversize_head_is_closed_without_reply() {
        let (addr, _tx) = server(HEAD_TIMEOUT).await;
        let mut request = b"GET /query HTTP/1.1\r\nX-Fill: ".to_vec();
        request.resize(HEAD_LIMIT + 16, b'a');
        request.extend_from_slice(b"\r\n\r\n");
        let mut stream = TcpStream::connect(addr).await.unwrap();
        // The server may reset once it stops reading; only the absence of a reply matters.
        let _ = stream.write_all(&request).await;
        let mut reply = Vec::new();
        let _ = timeout(Duration::from_secs(5), stream.read_to_end(&mut reply))
            .await
            .unwrap();
        assert!(reply.is_empty());
        // A head just under the cap is still served.
        let mut request = b"GET /query HTTP/1.1\r\nX-Fill: ".to_vec();
        request.resize(HEAD_LIMIT - 4, b'a');
        request.extend_from_slice(b"\r\n\r\n");
        assert!(
            exchange(addr, &request)
                .await
                .starts_with("HTTP/1.1 200 OK")
        );
    }

    #[tokio::test]
    async fn slow_head_is_closed_after_the_timeout() {
        let (addr, _tx) = server(Duration::from_millis(200)).await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(b"GET /query HTTP/1.1\r\n").await.unwrap();
        let start = std::time::Instant::now();
        let mut reply = Vec::new();
        let _ = timeout(Duration::from_secs(5), stream.read_to_end(&mut reply))
            .await
            .unwrap();
        assert!(reply.is_empty());
        assert!(start.elapsed() >= Duration::from_millis(150));
    }

    #[tokio::test]
    async fn connections_over_the_cap_are_closed_at_once() {
        let (addr, _tx) = server(HEAD_TIMEOUT).await;
        let mut idle = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            idle.push(TcpStream::connect(addr).await.unwrap());
        }
        // Each idle connection holds a slot until its head deadline.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut extra = TcpStream::connect(addr).await.unwrap();
        let _ = extra.write_all(b"GET /query HTTP/1.1\r\n\r\n").await;
        let mut reply = Vec::new();
        let start = std::time::Instant::now();
        let _ = timeout(Duration::from_secs(5), extra.read_to_end(&mut reply))
            .await
            .unwrap();
        assert!(reply.is_empty());
        assert!(start.elapsed() < HEAD_TIMEOUT);
        drop(idle);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            exchange(addr, b"GET /query HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 200 OK")
        );
    }

    #[tokio::test]
    async fn switch_binds_reports_and_releases_the_port() {
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = probe.local_addr().unwrap();
        let (config, config_rx) = watch::channel(IntegrationConfig::default());
        let (_stop, stop_rx) = watch::channel(false);
        let (status, mut status_rx) = watch::channel(IntegrationStatus::default());
        let (_snapshots, snapshots_rx) = watch::channel(snapshot(Instant::now()));
        let task = tokio::spawn(supervise(
            config_rx,
            stop_rx,
            status,
            snapshots_rx,
            artwork(),
            addr,
        ));
        let on = IntegrationConfig {
            widget_server: true,
            ..Default::default()
        };
        // The port is held by another program.
        config.send_replace(on.clone());
        status_rx
            .wait_for(|s| s.widget_server == LocalApiStatus::Failed(LocalApiProblem::InUse))
            .await
            .unwrap();
        config.send_replace(IntegrationConfig::default());
        status_rx
            .wait_for(|s| s.widget_server == LocalApiStatus::Off)
            .await
            .unwrap();
        drop(probe);
        config.send_replace(on.clone());
        status_rx
            .wait_for(|s| s.widget_server == LocalApiStatus::Listening)
            .await
            .unwrap();
        assert!(
            exchange(addr, b"GET /api HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 200 OK")
        );
        config.send_replace(IntegrationConfig::default());
        status_rx
            .wait_for(|s| s.widget_server == LocalApiStatus::Off)
            .await
            .unwrap();
        // Nothing listens once switched off.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(addr).await.is_ok() {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Connections closed by the last session do not hold the port against the probes.
        config.send_replace(on);
        status_rx
            .wait_for(|s| s.widget_server == LocalApiStatus::Listening)
            .await
            .unwrap();
        task.abort();
    }

    async fn start_status(addr: SocketAddr) -> LocalApiStatus {
        let (config, config_rx) = watch::channel(IntegrationConfig {
            widget_server: true,
            ..Default::default()
        });
        let (_stop, stop_rx) = watch::channel(false);
        let (status, mut status_rx) = watch::channel(IntegrationStatus::default());
        let (_snapshots, snapshots_rx) = watch::channel(snapshot(Instant::now()));
        let task = tokio::spawn(supervise(
            config_rx,
            stop_rx,
            status,
            snapshots_rx,
            artwork(),
            addr,
        ));
        let state = status_rx
            .wait_for(|s| s.widget_server != LocalApiStatus::Off)
            .await
            .unwrap()
            .widget_server;
        task.abort();
        drop(config);
        state
    }

    #[tokio::test]
    async fn a_wildcard_listener_on_the_port_is_reported_in_use() {
        let v4 = TcpListener::bind("0.0.0.0:0").await.unwrap();
        let port = v4.local_addr().unwrap().port();
        let loopback = SocketAddr::from(([127, 0, 0, 1], port));
        assert_eq!(
            start_status(loopback).await,
            LocalApiStatus::Failed(LocalApiProblem::InUse)
        );
        drop(v4);
        // IPv6 may be unavailable on a test machine; only then is this case skipped.
        if let Ok(v6) = TcpListener::bind("[::]:0").await {
            let port = v6.local_addr().unwrap().port();
            assert_eq!(
                start_status(SocketAddr::from(([127, 0, 0, 1], port))).await,
                LocalApiStatus::Failed(LocalApiProblem::InUse)
            );
        }
        // A free port is still served after the probes.
        assert_eq!(start_status(loopback).await, LocalApiStatus::Listening);
    }

    #[tokio::test]
    async fn a_dual_stack_wildcard_listener_is_reported_in_use() {
        // How Node (Pear Desktop) listens on `::`; skipped only without IPv6.
        let socket = Socket::new(Domain::IPV6, Type::STREAM, None).unwrap();
        socket.set_only_v6(false).unwrap();
        if socket
            .bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)).into())
            .is_err()
        {
            return;
        }
        socket.listen(8).unwrap();
        let port = socket.local_addr().unwrap().as_socket().unwrap().port();
        assert_eq!(
            start_status(SocketAddr::from(([127, 0, 0, 1], port))).await,
            LocalApiStatus::Failed(LocalApiProblem::InUse)
        );
        drop(socket);
    }
}
