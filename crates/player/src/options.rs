use ytm_core::models::ResolvedStream;

/// YouTube only turns loud tracks down (spec §5.1).
pub fn normalization_gain_db(loudness_db: Option<f64>, enabled: bool) -> f64 {
    if !enabled {
        return 0.0;
    }
    loudness_db
        .filter(|l| l.is_finite())
        .map_or(0.0, |l| (-l).min(0.0))
}

/// mpv option lists split on commas; `%N%value` quotes a value of N bytes.
fn quoted(key: &str, value: &str) -> String {
    format!("{key}=%{}%{value}", value.len())
}

/// Per-file options for `loadfile`: start offset, request headers and loudness gain.
pub fn per_file_options(stream: &ResolvedStream, start_secs: f64, normalize: bool) -> String {
    let mut opts = Vec::new();
    if start_secs > 0.0 {
        opts.push(format!("start={start_secs:.3}"));
    }
    if let Some(ua) = stream.headers.get("User-Agent") {
        opts.push(quoted("user-agent", ua));
    }
    if let Some(referer) = stream.headers.get("Referer") {
        opts.push(quoted("referrer", referer));
    }
    let gain = normalization_gain_db(stream.loudness_db, normalize);
    if gain < 0. {
        opts.push(quoted("volume-gain", &format!("{gain:.2}")));
    }
    opts.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use ytm_core::models::{ResolvedStream, StreamSourceKind};

    fn stream(headers: &[(&str, &str)], loudness: Option<f64>) -> ResolvedStream {
        ResolvedStream {
            url: "u".into(),
            itag: 774,
            mime: "audio/webm".into(),
            codec: None,
            bitrate: None,
            expires_at: None,
            loudness_db: loudness,
            duration_s: None,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
            source: StreamSourceKind::Bridge,
        }
    }

    #[test]
    fn ignores_cookie_and_authorization_headers() {
        assert_eq!(
            per_file_options(
                &stream(
                    &[
                        ("Cookie", "SAPISID=fake-sapisid"),
                        ("Authorization", "fake-authorization")
                    ],
                    None
                ),
                0.0,
                true
            ),
            ""
        );
    }

    #[test]
    fn quotes_utf8_byte_length() {
        assert_eq!(
            per_file_options(&stream(&[("User-Agent", "\u{e9},ua")], None), 0.0, true),
            "user-agent=%5%\u{e9},ua"
        );
    }

    #[test]
    fn quotes_values_containing_commas() {
        let ua = "Mozilla/5.0 (KHTML, like Gecko) Chrome/130";
        let opts = per_file_options(&stream(&[("User-Agent", ua)], None), 0.0, true);
        assert_eq!(opts, format!("user-agent=%{}%{ua}", ua.len()));
    }

    #[test]
    fn start_referrer_and_gain() {
        let opts = per_file_options(
            &stream(&[("Referer", "https://music.youtube.com/")], Some(4.5)),
            12.5,
            true,
        );
        assert_eq!(
            opts,
            "start=12.500,referrer=%26%https://music.youtube.com/,volume-gain=%5%-4.50"
        );
    }

    #[test]
    fn empty_when_nothing_to_set() {
        assert_eq!(per_file_options(&stream(&[], Some(-3.0)), 0.0, true), "");
    }

    #[test]
    fn gain_only_attenuates_and_respects_toggle() {
        assert_eq!(normalization_gain_db(Some(4.5), true), -4.5);
        assert_eq!(normalization_gain_db(Some(-3.0), true), 0.0);
        assert_eq!(normalization_gain_db(Some(4.5), false), 0.0);
        assert_eq!(normalization_gain_db(None, true), 0.0);
        assert_eq!(normalization_gain_db(Some(f64::INFINITY), true), 0.0);
        assert_eq!(normalization_gain_db(Some(f64::NAN), true), 0.0);
    }

    #[test]
    fn file_options_are_headers_start_and_optional_mixer_gain_only() {
        let stream = stream(
            &[("User-Agent", "SYN,ua"), ("Referer", "SYN,ref")],
            Some(4.5),
        );
        let base = "start=1.250,user-agent=%6%SYN,ua,referrer=%7%SYN,ref";
        assert_eq!(per_file_options(&stream, 1.25, false), base);
        assert_eq!(
            per_file_options(&stream, 1.25, true),
            format!("{base},volume-gain=%5%-4.50")
        );
        assert!(!per_file_options(&stream, 0., true).contains("af="));
    }
}
