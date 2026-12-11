use super::BridgeHandle;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentitySource {
    Datasync,
}
impl IdentitySource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Datasync => "datasync",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityFailure {
    NoIdentity,
    Ambiguous(u64),
    RequestFailed,
    SessionChanged,
}
impl IdentityFailure {
    pub fn outcome(self) -> String {
        match self {
            Self::NoIdentity => "no_identity".into(),
            Self::Ambiguous(count) => format!("ambiguous{{{count}}}"),
            Self::RequestFailed => "request_failed".into(),
            Self::SessionChanged => "session_changed".into(),
        }
    }
}
// Deliberately no Debug: the successful ID must never enter a diagnostic.
pub struct AccountIdentity {
    pub id: Result<String, IdentityFailure>,
    pub source: IdentitySource,
}
impl AccountIdentity {
    pub fn request_failed() -> Self {
        Self {
            id: Err(IdentityFailure::RequestFailed),
            source: IdentitySource::Datasync,
        }
    }
    fn decode(value: Value) -> Self {
        // Manual decoding prevents serde errors from echoing response values.
        let source = match value["source"].as_str() {
            Some("datasync") => IdentitySource::Datasync,
            _ => return Self::request_failed(),
        };
        let id = match value["outcome"].as_str() {
            Some("resolved") => value["account_id"]
                .as_str()
                .filter(|s| {
                    let valid = |part: &str| {
                        (6..=64).contains(&part.len())
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    };
                    s.split_once("||")
                        .is_some_and(|(user, page)| valid(user) && (page.is_empty() || valid(page)))
                })
                .map(str::to_owned)
                .ok_or(IdentityFailure::RequestFailed),
            Some("session_changed") => Err(IdentityFailure::SessionChanged),
            Some("no_identity") => Err(IdentityFailure::NoIdentity),
            Some("ambiguous") => Err(value["count"]
                .as_u64()
                .filter(|n| *n > 1)
                .map(IdentityFailure::Ambiguous)
                .unwrap_or(IdentityFailure::RequestFailed)),
            _ => Err(IdentityFailure::RequestFailed),
        };
        Self { id, source }
    }
}
impl BridgeHandle {
    /// Sensitive: hash the successful ID immediately; diagnostics use only the typed result.
    pub async fn account_id(&self) -> AccountIdentity {
        match self
            // The authenticated fetch has a 15-second deadline.
            .call::<Value>("account.id", json!({}), std::time::Duration::from_secs(20))
            .await
        {
            Ok(value) => AccountIdentity::decode(value),
            Err(_) => AccountIdentity::request_failed(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_decoding_is_typed_and_never_echoes_response_data() {
        let secret = "abc123XYZ||fakePage".to_owned();
        for (outcome, expected) in [
            ("no_identity", IdentityFailure::NoIdentity),
            ("ambiguous", IdentityFailure::Ambiguous(2)),
            ("request_failed", IdentityFailure::RequestFailed),
            ("session_changed", IdentityFailure::SessionChanged),
        ] {
            let result = AccountIdentity::decode(
                json!({"source":"datasync", "outcome":outcome,"count":2,"account_id":secret,"message":secret}),
            );
            assert_eq!(result.id, Err(expected));
            assert!(!expected.outcome().contains(&secret));
        }
        let valid = AccountIdentity::decode(
            json!({"source":"datasync","outcome":"resolved","account_id":secret}),
        );
        assert_eq!(valid.id.unwrap(), secret);
        for value in [
            json!({"source":secret}),
            json!({"source":"datasync","outcome":"resolved","account_id":"bad"}),
            json!({"source":"datasync","outcome":"ambiguous","count":secret}),
        ] {
            assert_eq!(
                AccountIdentity::decode(value).id,
                Err(IdentityFailure::RequestFailed)
            );
        }
    }

    #[test]
    fn datasync_shape_is_strict_at_the_rust_boundary() {
        for id in [
            "abc123XYZ||".to_owned(),
            "abc123XYZ||fakePage".into(),
            format!("{}||{}", "a".repeat(64), "b".repeat(64)),
        ] {
            assert_eq!(
                AccountIdentity::decode(
                    json!({"source":"datasync", "outcome":"resolved", "account_id":id})
                )
                .id
                .unwrap(),
                id
            );
        }
        for id in [
            "||only".to_owned(),
            "short||".into(),
            "abc123XYZ||short".into(),
            "abc123XYZ||bad!page".into(),
            format!("{}||", "a".repeat(65)),
            format!("abc123XYZ||{}", "b".repeat(65)),
            "abc123XYZ||fakePage||".into(),
        ] {
            assert_eq!(
                AccountIdentity::decode(
                    json!({"source":"datasync", "outcome":"resolved", "account_id":id})
                )
                .id,
                Err(IdentityFailure::RequestFailed)
            );
        }
    }
}
