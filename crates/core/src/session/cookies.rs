//! YouTube cookies: Netscape `cookies.txt` import/export and `Cookie` header building.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Lowercase host without a leading dot; scope is carried separately.
    pub domain: String,
    /// Required on the wire; false restricts the cookie to the exact host.
    pub include_subdomains: bool,
    pub path: String,
    /// Unix seconds; `None` for session cookies.
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
}

impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cookie")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .field("value", &"[redacted]")
            .finish()
    }
}

impl Cookie {
    fn is_safe(&self) -> bool {
        !self.name.is_empty()
            && self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            && !self
                .value
                .bytes()
                .any(|b| b.is_ascii_control() || b == b';')
            && !self
                .domain
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
            && !self.path.bytes().any(|b| b.is_ascii_control())
    }

    fn is_live(&self, now: i64) -> bool {
        self.expires.is_none_or(|t| t > now)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CookieError {
    #[error("no unexpired YouTube cookies found")]
    NoYoutubeCookies,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
}

impl fmt::Debug for CookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CookieJar({} cookies)", self.cookies.len())
    }
}

impl<'de> Deserialize<'de> for CookieJar {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<Cookie>::deserialize(deserializer).map(Self::new)
    }
}

pub fn domain_matches(cookie_domain: &str, host: &str) -> bool {
    let d = cookie_domain.trim_start_matches('.');
    host == d || host.strip_suffix(d).is_some_and(|rest| rest.ends_with('.'))
}

fn is_youtube_domain(domain: &str) -> bool {
    let d = domain.trim_start_matches('.');
    d == "youtube.com" || d.ends_with(".youtube.com")
}

impl CookieJar {
    /// Normalizes domains and drops non-YouTube or unsafe cookies.
    /// Later cookies replace earlier ones with the same name, domain and path.
    pub fn new(cookies: Vec<Cookie>) -> Self {
        let mut out: Vec<Cookie> = Vec::with_capacity(cookies.len());
        for mut c in cookies {
            c.domain = c.domain.trim_start_matches('.').to_ascii_lowercase();
            if !is_youtube_domain(&c.domain) || !c.is_safe() {
                continue;
            }
            match out
                .iter_mut()
                .find(|o| o.name == c.name && o.domain == c.domain && o.path == c.path)
            {
                Some(existing) => *existing = c,
                None => out.push(c),
            }
        }
        Self { cookies: out }
    }

    pub fn cookies(&self) -> &[Cookie] {
        &self.cookies
    }

    /// Parses a Netscape cookies.txt, keeping only live YouTube cookies.
    pub fn parse_netscape(text: &str, now: i64) -> Result<Self, CookieError> {
        let mut cookies = Vec::new();
        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            let (http_only, line) = match line.strip_prefix("#HttpOnly_") {
                Some(rest) => (true, rest),
                None if line.starts_with('#') || line.trim().is_empty() => continue,
                None => (false, line),
            };
            let fields: Vec<&str> = line.split('\t').collect();
            let [domain, subdomains, path, secure, expires, name, value] = fields[..] else {
                continue;
            };
            if !["TRUE", "FALSE"]
                .iter()
                .any(|v| subdomains.eq_ignore_ascii_case(v))
                || !["TRUE", "FALSE"]
                    .iter()
                    .any(|v| secure.eq_ignore_ascii_case(v))
            {
                continue;
            }
            let expires = match expires.parse::<i64>() {
                Ok(0) => None,
                Err(_) => continue,
                Ok(t) => Some(t),
            };
            let cookie = Cookie {
                name: name.to_owned(),
                value: value.to_owned(),
                domain: domain.trim_start_matches('.').to_ascii_lowercase(),
                include_subdomains: subdomains.eq_ignore_ascii_case("TRUE"),
                path: path.to_owned(),
                expires,
                secure: secure.eq_ignore_ascii_case("TRUE"),
                http_only,
            };
            if is_youtube_domain(&cookie.domain) && cookie.is_live(now) && cookie.is_safe() {
                cookies.push(cookie);
            }
        }
        if cookies.is_empty() {
            return Err(CookieError::NoYoutubeCookies);
        }
        Ok(Self::new(cookies))
    }

    /// Writes the jar as a Netscape cookies.txt (used only for the yt-dlp fallback's temp file).
    pub fn to_netscape(&self) -> String {
        let mut out = String::from("# Netscape HTTP Cookie File\n");
        for c in &self.cookies {
            let prefix = if c.http_only { "#HttpOnly_" } else { "" };
            let sub = if c.include_subdomains {
                "TRUE"
            } else {
                "FALSE"
            };
            let dot = if c.include_subdomains { "." } else { "" };
            let secure = if c.secure { "TRUE" } else { "FALSE" };
            out.push_str(&format!(
                "{prefix}{dot}{}\t{sub}\t{}\t{secure}\t{}\t{}\t{}\n",
                c.domain,
                c.path,
                c.expires.unwrap_or(0),
                c.name,
                c.value
            ));
        }
        out
    }

    /// `Cookie` header value for a request to `host`.
    pub fn header_for(&self, host: &str, now: i64) -> String {
        let host = host.to_ascii_lowercase();
        self.cookies
            .iter()
            .filter(|c| {
                c.is_live(now)
                    && if c.include_subdomains {
                        domain_matches(&c.domain, &host)
                    } else {
                        c.domain == host
                    }
            })
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// True when the jar holds the cookie YouTube uses to sign authenticated requests.
    pub fn is_signed_in(&self, now: i64) -> bool {
        self.cookies.iter().any(|c| {
            c.is_live(now)
                && (c.name == "SAPISID" && !c.value.is_empty() && is_youtube_domain(&c.domain))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000;
    const FUTURE: i64 = 1_900_000_000;

    fn sample() -> String {
        [
            "# Netscape HTTP Cookie File",
            "",
            &format!(".youtube.com\tTRUE\t/\tTRUE\t{FUTURE}\tSAPISID\tfake-sapisid"),
            &format!("#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t{FUTURE}\t__Secure-3PSID\tfake-psid=="),
            &format!(".youtube.com\tTRUE\t/\tFALSE\t{FUTURE}\tVISITOR_PRIVACY_METADATA\tfake-metadata%3D%3D"),
            ".youtube.com\tTRUE\t/\tTRUE\t1000\tOLD\texpired",
            "music.youtube.com\tFALSE\t/\tTRUE\t0\tSESSIONONLY\tv1",
            &format!(".google.com\tTRUE\t/\tTRUE\t{FUTURE}\tSID\tgoogle-only"),
        ]
        .join("\r\n")
    }

    #[test]
    fn parses_real_world_netscape_quirks() {
        let jar = CookieJar::parse_netscape(&sample(), NOW).unwrap();
        let names: Vec<_> = jar.cookies().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "SAPISID",
                "__Secure-3PSID",
                "VISITOR_PRIVACY_METADATA",
                "SESSIONONLY"
            ]
        );
        let psid = &jar.cookies()[1];
        assert_eq!(psid.value, "fake-psid==");
        assert!(psid.http_only && psid.secure);
        assert_eq!(jar.cookies()[3].expires, None);
    }

    #[test]
    fn header_contains_matching_unexpired_cookies() {
        let jar = CookieJar::parse_netscape(&sample(), NOW).unwrap();
        assert_eq!(
            jar.header_for("music.youtube.com", NOW),
            "SAPISID=fake-sapisid; __Secure-3PSID=fake-psid==; VISITOR_PRIVACY_METADATA=fake-metadata%3D%3D; SESSIONONLY=v1"
        );
        assert_eq!(
            jar.header_for("www.youtube.com", NOW)
                .matches("SESSIONONLY")
                .count(),
            0
        );
        assert_eq!(jar.header_for("example.com", NOW), "");
        assert_eq!(
            jar.header_for("music.youtube.com", FUTURE),
            "SESSIONONLY=v1"
        );
    }

    #[test]
    fn signed_in_requires_youtube_sapisid() {
        let jar = CookieJar::parse_netscape(&sample(), NOW).unwrap();
        assert!(jar.is_signed_in(NOW));
        let anon = CookieJar::new(vec![Cookie {
            name: "YSC".into(),
            value: "x".into(),
            domain: "youtube.com".into(),
            include_subdomains: true,
            path: "/".into(),
            expires: None,
            secure: true,
            http_only: true,
        }]);
        assert!(!anon.is_signed_in(NOW));
    }

    #[test]
    fn netscape_round_trip() {
        let jar = CookieJar::parse_netscape(&sample(), NOW).unwrap();
        let again = CookieJar::parse_netscape(&jar.to_netscape(), NOW).unwrap();
        assert_eq!(jar, again);
    }

    #[test]
    fn new_dedups_by_name_domain_path_last_wins() {
        let mk = |v: &str| Cookie {
            name: "A".into(),
            value: v.into(),
            domain: "youtube.com".into(),
            include_subdomains: true,
            path: "/".into(),
            expires: None,
            secure: false,
            http_only: false,
        };
        let jar = CookieJar::new(vec![mk("1"), mk("2")]);
        assert_eq!(jar.cookies().len(), 1);
        assert_eq!(jar.cookies()[0].value, "2");
    }

    #[test]
    fn rejects_file_without_youtube_cookies() {
        let text = format!(".google.com\tTRUE\t/\tTRUE\t{FUTURE}\tSID\tx");
        assert!(matches!(
            CookieJar::parse_netscape(&text, NOW),
            Err(CookieError::NoYoutubeCookies)
        ));
    }

    #[test]
    fn debug_never_prints_values() {
        let jar = CookieJar::parse_netscape(&sample(), NOW).unwrap();
        let dbg = format!("{jar:?} {:?}", jar.cookies()[0]);
        assert!(!dbg.contains("fake-sapisid"), "{dbg}");
    }

    #[test]
    fn serializes_as_bridge_wire_format() {
        let jar = CookieJar::parse_netscape(&sample(), NOW).unwrap();
        let v = serde_json::to_value(&jar).unwrap();
        assert!(v.is_array());
        assert_eq!(v[0]["http_only"], false);
        assert_eq!(v[1]["http_only"], true);
        assert_eq!(v[3]["expires"], serde_json::Value::Null);
    }

    #[test]
    fn scope_survives_normalization_wire_and_netscape() {
        let input = "youtube.com\tTRUE\t/\tTRUE\t0\tDOMAIN\tfake-domain\n.youtube.com\tFALSE\t/\tTRUE\t0\tHOST\tfake-host";
        let jar = CookieJar::parse_netscape(input, NOW).unwrap();
        assert!(jar.cookies().iter().all(|c| c.domain == "youtube.com"));
        assert!(jar.cookies()[0].include_subdomains);
        assert!(!jar.cookies()[1].include_subdomains);
        assert_eq!(
            jar.header_for("youtube.com", NOW),
            "DOMAIN=fake-domain; HOST=fake-host"
        );
        assert_eq!(
            jar.header_for("a.music.youtube.com", NOW),
            "DOMAIN=fake-domain"
        );
        assert_eq!(
            jar.header_for("MUSIC.YOUTUBE.COM", NOW),
            "DOMAIN=fake-domain"
        );
        assert_eq!(jar.header_for("notyoutube.com", NOW), "");
        assert_eq!(jar.header_for("youtube.com.evil.example", NOW), "");
        let wire = serde_json::to_value(&jar).unwrap();
        assert_eq!(wire[0]["include_subdomains"], true);
        assert_eq!(wire[1]["include_subdomains"], false);
        assert_eq!(
            serde_json::from_value::<CookieJar>(wire.clone()).unwrap(),
            jar
        );
        let mut missing = wire;
        missing[0]
            .as_object_mut()
            .unwrap()
            .remove("include_subdomains");
        assert!(serde_json::from_value::<CookieJar>(missing).is_err());
        let formatted = jar.to_netscape();
        assert!(formatted.contains(".youtube.com\tTRUE"));
        assert!(formatted.contains("\nyoutube.com\tFALSE"));
        assert_eq!(CookieJar::parse_netscape(&formatted, NOW).unwrap(), jar);
    }

    #[test]
    fn sign_in_rejects_alternative_expired_empty_and_foreign_cookies() {
        let base = CookieJar::parse_netscape(&sample(), NOW).unwrap().cookies()[0].clone();
        for (name, domain, expires, value) in [
            ("__Secure-3PAPISID", "youtube.com", None, "fake-alt"),
            ("SAPISID", "google.com", None, "fake-google"),
            ("SAPISID", "notyoutube.com", None, "fake-other"),
            ("SAPISID", "youtube.com.evil.example", None, "fake-other"),
            ("SAPISID", "youtube.com", Some(NOW), "fake-expired"),
            ("SAPISID", "youtube.com", None, ""),
        ] {
            let jar = CookieJar::new(vec![Cookie {
                name: name.into(),
                domain: domain.into(),
                expires,
                value: value.into(),
                ..base.clone()
            }]);
            assert!(!jar.is_signed_in(NOW));
        }
        assert_eq!(
            CookieJar::new(vec![Cookie {
                domain: "google.com".into(),
                ..base
            }])
            .cookies()
            .len(),
            0
        );
    }

    #[test]
    fn malformed_input_cannot_inject_headers_or_become_a_session_cookie() {
        for line in [
            "youtube.com\tTRUE\t/\tTRUE\tinvalid\tSAPISID\tfake",
            "youtube.com\tINVALID\t/\tTRUE\t0\tSAPISID\tfake",
            "youtube.com\tTRUE\t/\tINVALID\t0\tSAPISID\tfake",
            "youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake; injected=fake",
            "youtube.com\tTRUE\t/\tTRUE\t0\tBAD=NAME\tfake",
        ] {
            assert!(CookieJar::parse_netscape(line, NOW).is_err());
        }
    }

    #[test]
    fn wire_input_uses_the_same_normalization_and_safety_rules() {
        let base = CookieJar::parse_netscape(&sample(), NOW).unwrap().cookies()[0].clone();
        let cookies = vec![
            Cookie {
                domain: ".YouTube.COM".into(),
                ..base.clone()
            },
            Cookie {
                value: "fake-last".into(),
                include_subdomains: false,
                ..base.clone()
            },
            Cookie {
                domain: "google.com".into(),
                ..base.clone()
            },
            Cookie {
                value: "fake\r\nInjected: fake".into(),
                ..base
            },
        ];
        let jar: CookieJar =
            serde_json::from_value(serde_json::to_value(cookies).unwrap()).unwrap();
        assert_eq!(jar.cookies().len(), 1);
        assert_eq!(jar.cookies()[0].domain, "youtube.com");
        assert_eq!(jar.header_for("youtube.com", NOW), "SAPISID=fake-last");
        assert!(jar.header_for("music.youtube.com", NOW).is_empty());
    }
}
