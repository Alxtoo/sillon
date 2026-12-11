//! DPAPI-encrypted Last.fm account session, separate from the YouTube session.

use serde::{Deserialize, Serialize};
use std::{
    fmt,
    io::{self, Write},
    path::{Path, PathBuf},
};
use ytm_core::session::dpapi;

const PURPOSE: &[u8] = b"ytm-revamped/lastfm/v1";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastfmSession {
    pub name: String,
    pub key: String,
    pub api_key: String,
}

impl fmt::Debug for LastfmSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LastfmSession")
            .field("name", &self.name)
            .field("key", &"<redacted>")
            .field("api_key", &self.api_key)
            .finish()
    }
}

pub struct SessionFile {
    path: PathBuf,
}

impl SessionFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load(&self) -> io::Result<Option<LastfmSession>> {
        self.discard_pending();
        if self.disconnect_pending()? {
            if remove_if_present(&self.path).is_ok() {
                remove_if_present(&self.marker())?;
            }
            return Ok(None);
        }
        let cipher = match std::fs::read(&self.path) {
            Ok(cipher) => cipher,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let session = dpapi::unprotect_for(PURPOSE, &cipher)
            .ok()
            .and_then(|plain| serde_json::from_slice::<LastfmSession>(&plain).ok())
            .filter(|s| {
                !s.name.trim().is_empty()
                    && !s.key.trim().is_empty()
                    && !s.api_key.trim().is_empty()
            });
        if session.is_none() {
            tracing::warn!("Last.fm session could not be decoded; connect again");
        }
        Ok(session)
    }

    pub fn save(&self, session: &LastfmSession) -> io::Result<()> {
        self.write_pending(session)?;
        let result = self.promote();
        self.discard_pending();
        result
    }

    pub(crate) fn write_pending(&self, session: &LastfmSession) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let plain = serde_json::to_vec(session)?;
        let cipher = dpapi::protect_for(PURPOSE, &plain)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&cipher)?;
        temp.as_file().sync_all()?;
        temp.persist(self.pending()).map_err(|e| e.error)?;
        Ok(())
    }

    pub(crate) fn promote(&self) -> io::Result<()> {
        std::fs::rename(self.pending(), &self.path)?;
        remove_if_present(&self.marker())
    }

    pub(crate) fn discard_pending(&self) {
        let _ = remove_if_present(&self.pending());
    }

    fn pending(&self) -> PathBuf {
        let mut path = self.path.as_os_str().to_owned();
        path.push(".pending");
        path.into()
    }

    pub fn clear(&self) -> io::Result<()> {
        self.discard_pending();
        if let Err(error) = remove_if_present(&self.path) {
            let mut tombstone = self.path.as_os_str().to_owned();
            tombstone.push(format!(".disconnected-{}", ytm_core::now_unix()));
            if !self.path.is_file() || std::fs::rename(&self.path, tombstone).is_err() {
                // A Windows share lock can block both removal and rename.
                std::fs::File::create(self.marker())?.sync_all()?;
            }
            return Err(error);
        }
        remove_if_present(&self.marker())
    }

    fn marker(&self) -> PathBuf {
        let mut path = self.path.as_os_str().to_owned();
        path.push(".disconnect");
        path.into()
    }

    pub(crate) fn disconnect_pending(&self) -> io::Result<bool> {
        self.marker().try_exists()
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> LastfmSession {
        LastfmSession {
            name: "fake-user".into(),
            key: "fake-session-key".into(),
            api_key: "fake-api-key".into(),
        }
    }

    #[test]
    fn session_file_round_trip_replace_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config/lastfm.bin");
        let file = SessionFile::new(path.clone());
        file.clear().unwrap();
        assert_eq!(file.load().unwrap(), None);
        file.save(&session()).unwrap();
        assert_eq!(file.load().unwrap(), Some(session()));
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes
                .windows(b"fake-session-key".len())
                .any(|w| w == b"fake-session-key")
        );
        assert!(dpapi::unprotect(&bytes).is_err());
        let next = LastfmSession {
            key: "fake-new-key".into(),
            ..session()
        };
        file.save(&next).unwrap();
        assert_eq!(SessionFile::new(path).load().unwrap(), Some(next));
        assert_eq!(
            std::fs::read_dir(dir.path().join("config"))
                .unwrap()
                .count(),
            1
        );
        file.clear().unwrap();
        file.clear().unwrap();
        assert_eq!(file.load().unwrap(), None);
    }

    #[test]
    fn corrupt_undecryptable_and_malformed_files_are_absent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lastfm.bin");
        let file = SessionFile::new(path.clone());
        for bytes in [
            b"fake-corrupt-secret".to_vec(),
            dpapi::protect(b"fake-wrong-purpose").unwrap(),
            dpapi::protect_for(PURPOSE, b"fake-invalid-json").unwrap(),
            dpapi::protect_for(
                PURPOSE,
                br#"{"name":"fake-user","key":42,"api_key":"fake-api-key"}"#,
            )
            .unwrap(),
            dpapi::protect_for(
                PURPOSE,
                br#"{"name":"fake-user","key":"","api_key":"fake-api-key"}"#,
            )
            .unwrap(),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(file.load().unwrap(), None);
        }
    }

    #[test]
    fn filesystem_errors_propagate_and_failed_save_cleans_tempfile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lastfm.bin");
        std::fs::create_dir(&path).unwrap();
        let file = SessionFile::new(path);
        assert!(file.load().is_err());
        assert!(file.save(&session()).is_err());
        assert!(file.clear().is_err());
        assert!(file.disconnect_pending().unwrap());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn new_connection_removes_disconnect_marker() {
        let dir = tempfile::tempdir().unwrap();
        let file = SessionFile::new(dir.path().join("lastfm.bin"));
        std::fs::write(file.marker(), []).unwrap();
        file.write_pending(&session()).unwrap();
        assert!(file.disconnect_pending().unwrap());
        assert!(!file.path.exists());
        file.promote().unwrap();
        assert!(!file.pending().exists());
        assert!(!file.disconnect_pending().unwrap());
        assert_eq!(file.load().unwrap(), Some(session()));
    }

    #[test]
    fn startup_ignores_and_deletes_unpromoted_session() {
        let dir = tempfile::tempdir().unwrap();
        let file = SessionFile::new(dir.path().join("lastfm.bin"));
        file.write_pending(&session()).unwrap();
        assert!(file.pending().exists());
        assert!(!file.path.exists());
        let bytes = std::fs::read(file.pending()).unwrap();
        assert!(dpapi::unprotect(&bytes).is_err());
        assert!(
            !bytes
                .windows(b"fake-session-key".len())
                .any(|w| w == b"fake-session-key")
        );
        assert_eq!(file.load().unwrap(), None);
        assert!(!file.pending().exists());
        file.save(&session()).unwrap();
        let next = LastfmSession {
            name: "fake-other-user".into(),
            ..session()
        };
        file.write_pending(&next).unwrap();
        assert_eq!(file.load().unwrap(), Some(session()));
        assert!(!file.pending().exists());
    }

    #[cfg(windows)]
    #[test]
    fn failed_marker_write_still_reports_clear_failure() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = SessionFile::new(dir.path().join("lastfm.bin"));
        file.save(&session()).unwrap();
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file.path)
            .unwrap();
        std::fs::create_dir(file.marker()).unwrap();
        assert!(file.clear().is_err());
        assert!(file.load().unwrap().is_none());
    }

    #[test]
    fn corrupt_session_warning_has_no_file_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lastfm.bin");
        std::fs::write(&path, b"fake-private-corrupt-contents").unwrap();
        let logged = super::super::test_logs::capture(|| {
            assert!(SessionFile::new(path).load().unwrap().is_none());
        });
        assert!(logged.contains("Last.fm session could not be decoded"));
        assert!(!logged.contains("fake-private-corrupt-contents"));
    }
}
