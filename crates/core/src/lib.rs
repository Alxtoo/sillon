//! Shared domain types, session handling and the bridge client.

pub mod bridge;
pub mod browse;
pub mod browse_service;
pub mod db;
pub mod history;
pub mod logging;
pub mod models;
pub mod page_cache;
pub mod paths;
pub mod playlist_diff;
pub mod redact;
pub mod session;
pub mod smart;
pub mod thumbnail;

/// Current Unix time in seconds.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn now_unix_is_after_2026() {
        assert!(super::now_unix() > 1_767_225_600);
    }
}

pub mod discovery;
pub mod dj;
