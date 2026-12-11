//! Removes secrets from text before it reaches a log or an error message.
//! Keep the patterns in sync with `bridge/src/redact.mjs`.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(cookie|set-cookie|authorization)(["']?\s*[:=]\s*)[^\r\n]+"#).unwrap()
});
static SAPISIDHASH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)SAPISIDHASH\s+\S+").unwrap());
static COOKIE_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b((?:__Secure-|__Host-)[0-9A-Za-z_-]+|SAPISID|APISID|HSID|SSID|SID|SIDCC|LOGIN_INFO|VISITOR_INFO1_LIVE|VISITOR_PRIVACY_METADATA|YSC|PREF)=[^;\s,]+",
    )
    .unwrap()
});
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(po_?token|pot|visitor_?data|account_?id|data_?sync_?id)("?\s*[:=]\s*"?)[^\s",;&}]+"#).unwrap()
});
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s"'<>]+"#).unwrap());

/// Returns `input` with cookies, auth headers, PO tokens and URL queries removed.
pub fn redact(input: &str) -> Cow<'_, str> {
    let out = Cow::Borrowed(input);
    let out = replace(out, &HEADER, |c| format!("{}{}[redacted]", &c[1], &c[2]));
    let out = replace(out, &SAPISIDHASH, |_| "SAPISIDHASH [redacted]".to_owned());
    let out = replace(out, &COOKIE_PAIR, |c| format!("{}=[redacted]", &c[1]));
    let out = replace(out, &TOKEN, |c| format!("{}{}[redacted]", &c[1], &c[2]));
    replace(out, &URL, |c| shorten_url(&c[0]))
}

fn replace<'a>(text: Cow<'a, str>, re: &Regex, f: impl Fn(&Captures) -> String) -> Cow<'a, str> {
    let replaced = match re.replace_all(&text, |c: &Captures| f(c)) {
        Cow::Borrowed(_) => None,
        Cow::Owned(s) => Some(s),
    };
    match replaced {
        Some(s) => Cow::Owned(s),
        None => text,
    }
}

fn shorten_url(raw: &str) -> String {
    let Ok(url) = url::Url::parse(raw) else {
        return "[url]".to_owned();
    };
    let host = url.host_str().unwrap_or("?");
    let itag = url
        .query_pairs()
        .find(|(k, _)| k == "itag")
        .map(|(_, v)| v.into_owned());
    // googlevideo paths can carry signed parameters, so only the host survives.
    let base = if host.ends_with("googlevideo.com") {
        format!("{}://{host}/…", url.scheme())
    } else {
        format!("{}://{host}{}", url.scheme(), url.path())
    };
    match itag {
        Some(itag) => format!("{base} itag={itag}"),
        None => base,
    }
}
#[cfg(test)]
mod tests {
    use super::redact;
    use std::borrow::Cow;

    #[test]
    fn strips_cookie_header_lines() {
        let out = redact("request Cookie: SAPISID=fake-sapisid; SID=fake-sid\nnext line");
        assert!(
            !out.contains("fake-sapisid") && !out.contains("fake-sid"),
            "{out}"
        );
        assert!(out.contains("next line"));
    }

    #[test]
    fn strips_quoted_header_values() {
        let input = r#"{"Cookie":"custom=fake-cookie; SAPISID=fake-sapisid"}"#;
        let out = redact(input);
        assert!(
            !out.contains("fake-cookie") && !out.contains("fake-sapisid"),
            "{out}"
        );
        for header in ["Cookie", "Set-Cookie", "Authorization"] {
            for quote in ['"', '\''] {
                let input = format!(
                    "{{{quote}{header}{quote}: {quote}custom=fake-secret; other=fake-other{quote}}}"
                );
                let out = redact(&input);
                assert!(
                    !out.contains("fake-secret") && !out.contains("fake-other"),
                    "{out}"
                );
                assert!(out.contains("[redacted]"), "{out}");
            }
        }
    }

    #[test]
    fn strips_cookie_pairs_in_free_text() {
        let out = redact("sent SAPISID=fake-sapisid and __Secure-3PSIDTS=fake-sidts ok");
        assert!(
            !out.contains("fake-sapisid") && !out.contains("fake-sidts"),
            "{out}"
        );
        assert!(out.contains("SAPISID=[redacted]"));
        assert!(out.ends_with(" ok"));
    }

    #[test]
    fn strips_sapisidhash() {
        let out = redact("auth SAPISIDHASH 1700000000_fake-hash done");
        assert!(!out.contains("fake-hash"), "{out}");
    }

    #[test]
    fn strips_sapisidhash_case_insensitively() {
        for scheme in ["sapisidhash", "SaPiSiDhAsH"] {
            let input = format!("auth {scheme} 1700000000_fake-hash done");
            let out = redact(&input);
            assert!(!out.contains("fake-hash"), "{out}");
            assert!(out.ends_with(" done"), "{out}");
        }
    }

    #[test]
    fn shortens_googlevideo_urls_to_host_and_itag() {
        let out = redact(
            "GET https://rr3---sn-fake.googlevideo.com/videoplayback?expire=1&itag=774&sig=fake-secret&pot=fake-token failed",
        );
        assert!(out.contains("rr3---sn-fake.googlevideo.com"), "{out}");
        assert!(out.contains("itag=774"), "{out}");
        assert!(
            !out.contains("fake-secret") && !out.contains("fake-token"),
            "{out}"
        );
        assert!(out.ends_with(" failed"));
    }

    #[test]
    fn shortens_urls_with_case_insensitive_schemes() {
        for scheme in ["HTTPS", "HtTpS", "HTTP", "HtTp"] {
            let input = format!(
                "GET {scheme}://rr3---sn-fake.googlevideo.com/videoplayback?itag=774&sig=fake-signature failed"
            );
            let out = redact(&input);
            assert!(out.contains("rr3---sn-fake.googlevideo.com"), "{out}");
            assert!(out.contains("itag=774"), "{out}");
            assert!(
                !out.contains("videoplayback") && !out.contains("fake-signature"),
                "{out}"
            );
            assert!(!out.contains('?') && !out.contains("sig="), "{out}");
            assert!(out.ends_with(" failed"), "{out}");
        }
    }

    #[test]
    fn keeps_path_but_drops_query_for_other_urls() {
        let out = redact(
            "POST https://music.youtube.com/youtubei/v1/player?key=fake-key&prettyPrint=false",
        );
        assert!(
            out.contains("https://music.youtube.com/youtubei/v1/player"),
            "{out}"
        );
        assert!(!out.contains("key=fake-key"), "{out}");
    }

    #[test]
    fn strips_po_tokens_and_visitor_data() {
        let out = redact(
            r#"{"poToken":"MnQ-fake-secret","visitorData":"fake-visitor"} po_token=fake-raw"#,
        );
        assert!(
            !out.contains("MnQ-fake-secret")
                && !out.contains("fake-visitor")
                && !out.contains("fake-raw"),
            "{out}"
        );
    }

    #[test]
    fn strips_all_datasync_spellings() {
        for key in ["DATASYNC_ID", "datasyncId", "data_sync_id"] {
            for value in ["abc123XYZ||fakePage", "123456789"] {
                let input = format!(r#"{{"{key}":"{value}"}} {key}={value}"#);
                assert!(!redact(&input).contains(value));
            }
        }
    }

    #[test]
    fn plain_text_is_borrowed_unchanged() {
        assert!(matches!(
            redact("track 4D7u5KF7SP8 started"),
            Cow::Borrowed(_)
        ));
    }
}
