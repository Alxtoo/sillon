//! Pure Last.fm protocol helpers. Encoded bodies and authentication URLs are secret.

use std::fmt::{self, Write};

use md5::{Digest, Md5};
use serde_json::Value;
use ytm_core::db::QueuedScrobble;

use super::session::LastfmSession;
use crate::{LastfmCredentials, hub::TrackMeta};

pub const API_ROOT: &str = "https://ws.audioscrobbler.com/2.0/";
pub const AUTH_PAGE: &str = "https://www.last.fm/api/auth/";
pub const MAX_BATCH: usize = 50;
pub const MAX_AGE_S: i64 = 14 * 24 * 3600;

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Body(String);

impl Body {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<body {} bytes>", self.0.len())
    }
}

pub struct SignedForm(Vec<(String, String)>);

impl SignedForm {
    /// Contains credentials and a signature; never log the returned string.
    pub fn encode(&self) -> String {
        encode_form(&self.0)
    }
}

impl fmt::Debug for SignedForm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

pub fn api_sig(params: &[(String, String)], secret: &str) -> String {
    let mut sorted: Vec<_> = params
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "format" | "callback"))
        .collect();
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut digest = Md5::new();
    for (key, value) in sorted {
        digest.update(key.as_bytes());
        digest.update(value.as_bytes());
    }
    digest.update(secret.as_bytes());
    let mut hex = String::with_capacity(32);
    for byte in digest.finalize() {
        write!(&mut hex, "{byte:02x}").expect("writing to String");
    }
    hex
}

pub fn signed_form(
    method: &str,
    mut params: Vec<(String, String)>,
    creds: &LastfmCredentials,
    sk: Option<&str>,
) -> SignedForm {
    params.retain(|(k, _)| {
        !matches!(
            k.as_str(),
            "method" | "api_key" | "sk" | "api_sig" | "format"
        )
    });
    params.push(("method".into(), method.into()));
    params.push(("api_key".into(), creds.api_key.clone()));
    if let Some(sk) = sk {
        params.push(("sk".into(), sk.into()));
    }
    let signature = api_sig(&params, &creds.api_secret);
    params.push(("api_sig".into(), signature));
    params.push(("format".into(), "json".into()));
    SignedForm(params)
}

pub fn encode_form(form: &[(String, String)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(form.iter().map(|(k, v)| (k, v)))
        .finish()
}

/// The returned URL contains a token; never log it.
pub fn auth_url(api_key: &str, token: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("api_key", api_key)
        .append_pair("token", token)
        .finish();
    format!("{AUTH_PAGE}?{query}")
}

pub fn now_playing_params(t: &TrackMeta) -> Vec<(String, String)> {
    let mut params = vec![
        (
            "artist".into(),
            t.primary_artist.clone().unwrap_or_default(),
        ),
        ("track".into(), t.title.clone()),
    ];
    if let Some(album) = &t.album {
        params.push(("album".into(), album.clone()));
    }
    if let Some(duration) = t
        .duration_s
        .filter(|d| d.is_finite() && *d >= 1.0 && *d < i64::MAX as f64)
    {
        params.push(("duration".into(), (duration as i64).to_string()));
    }
    params
}

pub fn scrobble_params(batch: &[QueuedScrobble]) -> Vec<(String, String)> {
    let mut params = Vec::new();
    for (i, s) in batch.iter().enumerate() {
        params.push((format!("artist[{i}]"), s.artist.clone()));
        params.push((format!("track[{i}]"), s.track.clone()));
        params.push((format!("timestamp[{i}]"), s.timestamp.to_string()));
        if let Some(album) = &s.album {
            params.push((format!("album[{i}]"), album.clone()));
        }
        if let Some(duration) = s.duration_s {
            params.push((format!("duration[{i}]"), duration.to_string()));
        }
    }
    params
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok(Body),
    Retry,
    SessionInvalid,
    BadCredentials,
    BadParameters,
    TokenNotAuthorized,
    TokenExpired,
}

pub fn classify(http_status: Option<u16>, body: Option<&str>) -> Outcome {
    let (Some(status), Some(body)) = (http_status, body) else {
        return Outcome::Retry;
    };
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Outcome::Retry;
    };
    if let Some(error) = value.get("error") {
        return match error.as_u64() {
            Some(9) => Outcome::SessionInvalid,
            Some(10 | 13 | 26) => Outcome::BadCredentials,
            Some(6) => Outcome::BadParameters,
            Some(14) => Outcome::TokenNotAuthorized,
            Some(4 | 15) => Outcome::TokenExpired,
            _ => Outcome::Retry,
        };
    }
    if (200..300).contains(&status) {
        Outcome::Ok(Body(body.into()))
    } else {
        Outcome::Retry
    }
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.trim().is_empty())
}

pub fn parse_token(body: &str) -> Option<Token> {
    let value: Value = serde_json::from_str(body).ok()?;
    Some(Token(nonempty(value.get("token")?)?.into()))
}

pub fn parse_session(body: &str, api_key: &str) -> Option<LastfmSession> {
    let value: Value = serde_json::from_str(body).ok()?;
    let session = value.get("session")?;
    Some(LastfmSession {
        name: nonempty(session.get("name")?)?.into(),
        key: nonempty(session.get("key")?)?.into(),
        api_key: api_key.into(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ack {
    pub accepted: usize,
    pub ignored: usize,
}

pub fn parse_scrobble_ack(body: &str, batch_len: usize) -> Option<Ack> {
    if batch_len == 0 {
        return None;
    }
    let value: Value = serde_json::from_str(body).ok()?;
    let scrobbles = value.get("scrobbles")?;
    let attr = scrobbles.get("@attr")?;
    let count = |key: &str| -> Option<usize> {
        let value = attr.get(key)?;
        let n = match value {
            Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
                s.parse::<u64>().ok()?
            }
            _ => value.as_u64()?,
        };
        usize::try_from(n).ok()
    };
    let ack = Ack {
        accepted: count("accepted")?,
        ignored: count("ignored")?,
    };
    if ack.accepted.checked_add(ack.ignored)? != batch_len {
        return None;
    }
    let items = scrobbles.get("scrobble")?;
    let valid = if batch_len == 1 {
        items.is_object()
    } else {
        items
            .as_array()
            .is_some_and(|items| items.len() == batch_len)
    };
    valid.then_some(ack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
        values
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn creds() -> LastfmCredentials {
        LastfmCredentials {
            api_key: "fake-api-key".into(),
            api_secret: "fake-api-secret".into(),
        }
    }

    #[test]
    fn api_sig_matches_reference_vectors() {
        assert_eq!(
            api_sig(
                &pairs(&[
                    ("method", "auth.getToken"),
                    ("api_key", "k"),
                    ("format", "json")
                ]),
                "s"
            ),
            "fcb68e4c03131d77e8851e889687a441"
        );
        assert_eq!(
            api_sig(
                &pairs(&[
                    ("method", "track.scrobble"),
                    ("api_key", "k"),
                    ("sk", "SK"),
                    ("artist[0]", "Beyoncé"),
                    ("track[0]", "Formation"),
                    ("timestamp[0]", "1767225600"),
                    ("album[0]", "Lemonade"),
                    ("format", "json")
                ]),
                "s"
            ),
            "fd6ad544b61dd45382a4012c77633fc9"
        );
        let a = pairs(&[
            ("z", "é"),
            ("a", "fake"),
            ("callback", "excluded"),
            ("format", "xml"),
        ]);
        assert_eq!(
            api_sig(&a, "fake-secret"),
            api_sig(&pairs(&[("a", "fake"), ("z", "é")]), "fake-secret")
        );
    }

    #[test]
    fn classification_is_fail_closed() {
        for (code, expected) in [
            (9, Outcome::SessionInvalid),
            (10, Outcome::BadCredentials),
            (13, Outcome::BadCredentials),
            (26, Outcome::BadCredentials),
            (6, Outcome::BadParameters),
            (14, Outcome::TokenNotAuthorized),
            (4, Outcome::TokenExpired),
            (15, Outcome::TokenExpired),
            (8, Outcome::Retry),
            (11, Outcome::Retry),
            (16, Outcome::Retry),
            (29, Outcome::Retry),
            (999, Outcome::Retry),
        ] {
            for status in [200, 400, 503] {
                assert_eq!(
                    classify(Some(status), Some(&json!({"error":code}).to_string())),
                    expected
                );
            }
        }
        for status in [None, Some(199), Some(302), Some(400), Some(503)] {
            assert_eq!(classify(status, Some("{}")), Outcome::Retry);
        }
        for body in [
            None,
            Some("bad json"),
            Some(r#"{"error":"9"}"#),
            Some(r#"{"error":null}"#),
            Some(r#"{"error":9.5}"#),
        ] {
            assert_eq!(classify(Some(200), body), Outcome::Retry);
        }
        assert_eq!(classify(None, Some(r#"{"error":9}"#)), Outcome::Retry);
        assert!(matches!(
            classify(Some(200), Some(r#"{"scrobbles":{}}"#)),
            Outcome::Ok(_)
        ));
    }

    #[test]
    fn signed_forms_and_auth_urls_encode_and_own_reserved_fields() {
        for sk in [None, Some("fake-session-key")] {
            let form = signed_form(
                "auth.getToken",
                pairs(&[
                    ("method", "wrong"),
                    ("api_sig", "fake-old-sig"),
                    ("format", "xml"),
                    ("api_key", "wrong"),
                    ("sk", "wrong"),
                    ("token", "fake-token +&é"),
                ]),
                &creds(),
                sk,
            );
            let encoded = form.encode();
            let decoded: Vec<_> = url::form_urlencoded::parse(encoded.as_bytes())
                .into_owned()
                .collect();
            for name in ["method", "api_key", "api_sig", "format"] {
                assert_eq!(decoded.iter().filter(|(k, _)| k == name).count(), 1);
            }
            assert!(decoded.contains(&("method".into(), "auth.getToken".into())));
            assert!(decoded.contains(&("format".into(), "json".into())));
            assert!(decoded.contains(&("token".into(), "fake-token +&é".into())));
            assert_eq!(
                decoded
                    .iter()
                    .find(|(k, _)| k == "sk")
                    .map(|(_, v)| v.as_str()),
                sk
            );
            let signature = decoded
                .iter()
                .find(|(k, _)| k == "api_sig")
                .unwrap()
                .1
                .clone();
            let unsigned: Vec<_> = decoded
                .into_iter()
                .filter(|(k, _)| k != "api_sig")
                .collect();
            assert_eq!(signature, api_sig(&unsigned, &creds().api_secret));
        }
        let auth = url::Url::parse(&auth_url("fake-key +&é", "fake-token?=+#")).unwrap();
        assert!(auth.as_str().starts_with(AUTH_PAGE));
        assert_eq!(
            auth.query_pairs().into_owned().collect::<Vec<_>>(),
            pairs(&[("api_key", "fake-key +&é"), ("token", "fake-token?=+#")])
        );
    }

    fn queued() -> QueuedScrobble {
        QueuedScrobble {
            id: 1,
            owner: "fake-owner".into(),
            video_id: "fake-video".into(),
            artist: "Fake artist".into(),
            track: "Fake track".into(),
            album: None,
            duration_s: None,
            timestamp: 123,
        }
    }

    #[test]
    fn metadata_forms_have_indexed_optional_fields() {
        let a = queued();
        let b = QueuedScrobble {
            album: Some("Fake album".into()),
            duration_s: Some(123),
            timestamp: 456,
            ..queued()
        };
        assert_eq!(
            scrobble_params(&[a, b]),
            pairs(&[
                ("artist[0]", "Fake artist"),
                ("track[0]", "Fake track"),
                ("timestamp[0]", "123"),
                ("artist[1]", "Fake artist"),
                ("track[1]", "Fake track"),
                ("timestamp[1]", "456"),
                ("album[1]", "Fake album"),
                ("duration[1]", "123")
            ])
        );
        let mut t = TrackMeta {
            video_id: "fake-video".into(),
            title: "Fake track".into(),
            artist: "Combined artists".into(),
            primary_artist: Some("Fake primary".into()),
            album: Some("Fake album".into()),
            duration_s: Some(123.9),
            thumbnail: None,
        };
        assert_eq!(
            now_playing_params(&t),
            pairs(&[
                ("artist", "Fake primary"),
                ("track", "Fake track"),
                ("album", "Fake album"),
                ("duration", "123")
            ])
        );
        t.album = None;
        t.primary_artist = None;
        for duration in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(-1.0),
            Some(0.0),
        ] {
            t.duration_s = duration;
            assert_eq!(
                now_playing_params(&t),
                pairs(&[("artist", ""), ("track", "Fake track")])
            );
        }
    }

    fn ack(
        items: serde_json::Value,
        accepted: serde_json::Value,
        ignored: serde_json::Value,
    ) -> String {
        json!({"scrobbles":{"@attr":{"accepted":accepted,"ignored":ignored},"scrobble":items}})
            .to_string()
    }

    #[test]
    fn acknowledgements_require_complete_shape_and_counts() {
        let item = json!({"artist":{"#text":"Fake artist","corrected":"0"}, "track":{"#text":"Fake track","corrected":"0"},
            "album":{"#text":"Fake album","corrected":"0"}, "timestamp":"123", "ignoredMessage":{"code":"0","#text":""}});
        let mut ignored = item.clone();
        ignored["timestamp"] = json!("124");
        ignored["ignoredMessage"] = json!({"code":"3", "#text":"Timestamp too old"});
        assert_eq!(
            parse_scrobble_ack(&ack(item.clone(), json!("1"), json!(0)), 1),
            Some(Ack {
                accepted: 1,
                ignored: 0
            })
        );
        assert_eq!(
            parse_scrobble_ack(
                &ack(json!([item.clone(), ignored]), json!(1), json!("1")),
                2
            ),
            Some(Ack {
                accepted: 1,
                ignored: 1
            })
        );
        for bad in [
            "{".into(),
            "{}".into(),
            ack(item.clone(), json!(2), json!(0)),
            ack(json!([item.clone()]), json!(1), json!(0)),
            ack(item.clone(), json!(-1), json!(2)),
            ack(item.clone(), json!(1.5), json!(0)),
            ack(item.clone(), json!(null), json!(0)),
            ack(item.clone(), json!(u64::MAX), json!(1)),
        ] {
            assert!(parse_scrobble_ack(&bad, 1).is_none());
        }
        assert!(parse_scrobble_ack(&ack(json!([item.clone()]), json!(2), json!(0)), 2).is_none());
        assert!(parse_scrobble_ack(&ack(item, json!(2), json!(0)), 2).is_none());
        assert!(parse_scrobble_ack(&ack(json!([]), json!(0), json!(0)), 0).is_none());
    }

    #[test]
    fn auth_parsers_require_nonempty_typed_fields_and_redact_debug() {
        let token = parse_token(r#"{"token":"fake-token"}"#).unwrap();
        assert_eq!(token.as_str(), "fake-token");
        let session = parse_session(
            r#"{"session":{"name":"fake-user","key":"fake-session-key","subscriber":0}}"#,
            "fake-api-key",
        )
        .unwrap();
        assert_eq!(session.name, "fake-user");
        assert_eq!(session.api_key, "fake-api-key");
        for bad in ["bad", "{}", r#"{"token":5}"#, r#"{"token":""}"#] {
            assert!(parse_token(bad).is_none());
        }
        for bad in [
            "bad",
            "{}",
            r#"{"session":{"name":"fake-user"}}"#,
            r#"{"session":{"name":"fake-user","key":5}}"#,
            r#"{"session":{"name":"","key":"fake-key"}}"#,
            r#"{"session":{"name":"fake-user","key":""}}"#,
        ] {
            assert!(parse_session(bad, "fake-api-key").is_none());
        }
        let body = classify(Some(200), Some(r#"{"token":"fake-token"}"#));
        let form = signed_form(
            "auth.getSession",
            pairs(&[("token", "fake-token")]),
            &creds(),
            Some("fake-session-key"),
        );
        let debug = format!("{token:?} {session:?} {body:?} {form:?} {:?}", creds());
        for secret in ["fake-token", "fake-session-key", "fake-api-secret"] {
            assert!(!debug.contains(secret));
        }
        let fields: Vec<_> = url::form_urlencoded::parse(form.encode().as_bytes())
            .into_owned()
            .collect();
        assert!(!debug.contains(&fields.iter().find(|(k, _)| k == "api_sig").unwrap().1));
        assert!(debug.contains("fake-user"));
        assert!(debug.contains("<body 22 bytes>"));
    }

    #[test]
    fn tracing_captures_method_but_no_response_or_form_secrets() {
        let token = parse_token(r#"{"token":"fake-token"}"#).unwrap();
        let outcome = classify(
            Some(200),
            Some(r#"{"session":{"name":"fake-user","key":"fake-session-key"}}"#),
        );
        let form = signed_form(
            "auth.getSession",
            pairs(&[("token", "fake-token")]),
            &creds(),
            Some("fake-session-key"),
        );
        let encoded = form.encode();
        let fields: Vec<_> = url::form_urlencoded::parse(encoded.as_bytes())
            .into_owned()
            .collect();
        let signature = &fields.iter().find(|(k, _)| k == "api_sig").unwrap().1;
        let logged = super::super::test_logs::capture(|| {
            tracing::debug!(method = "auth.getSession", ?outcome);
            // Exercise accidental Debug fields too: these wrappers must remain safe.
            tracing::debug!(?token, ?form, credentials = ?creds());
        });
        assert!(logged.contains("auth.getSession"));
        for secret in [
            "fake-token",
            "fake-session-key",
            "fake-api-secret",
            signature.as_str(),
        ] {
            assert!(!logged.contains(secret));
        }
    }
}
