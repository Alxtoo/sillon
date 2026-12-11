//! `session.bin`: the cookie jar as JSON, encrypted with DPAPI, written atomically.

use std::io::{self, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{CookieJar, dpapi};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct SessionFile {
    version: u32,
    #[serde(default)]
    session_id: u64,
    cookies: CookieJar,
}

pub struct SessionStore {
    path: PathBuf,
}

impl SessionStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn save(&self, jar: &CookieJar) -> io::Result<u64> {
        use windows::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        let _lock = self.lock()?;
        let mut bytes = [0; 8];
        let session_id = loop {
            unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
                .ok()
                .map_err(io::Error::other)?;
            let id = u64::from_ne_bytes(bytes);
            if id != 0 {
                break id;
            }
        };
        self.write(session_id, jar)?;
        Ok(session_id)
    }

    /// A stale process cannot recreate a signed-out session or replace a newer login.
    pub fn save_if_current(&self, session_id: u64, jar: &CookieJar) -> io::Result<bool> {
        let _lock = self.lock()?;
        if !matches!(self.load_with_id()?, Some((id, _)) if id == session_id) {
            tracing::info!("session was signed out or replaced; skipping cookie save");
            return Ok(false);
        }
        self.write(session_id, jar)?;
        Ok(true)
    }

    fn lock(&self) -> io::Result<std::fs::File> {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        // Keep this sidecar: unlinking it would let different processes lock different files.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("bin.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    fn write(&self, session_id: u64, jar: &CookieJar) -> io::Result<()> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        std::fs::create_dir_all(parent)?;
        let json = serde_json::to_vec(&SessionFile {
            version: VERSION,
            session_id,
            cookies: jar.clone(),
        })?;
        let cipher = dpapi::protect(&json)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&cipher)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn load(&self) -> io::Result<Option<CookieJar>> {
        Ok(self.load_with_id()?.map(|(_, jar)| jar))
    }

    pub fn load_with_id(&self) -> io::Result<Option<(u64, CookieJar)>> {
        let cipher = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let json = dpapi::unprotect(&cipher)?;
        let file: SessionFile = serde_json::from_slice(&json)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if file.version != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported session file version",
            ));
        }
        Ok(Some((file.session_id, file.cookies)))
    }

    pub fn clear(&self) -> io::Result<()> {
        let _lock = self.lock()?;
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SessionStore;
    use crate::session::{Cookie, CookieJar};

    fn jar() -> CookieJar {
        CookieJar::new(vec![Cookie {
            name: "SAPISID".into(),
            value: "fake-secret-value".into(),
            domain: "youtube.com".into(),
            include_subdomains: true,
            path: "/".into(),
            expires: Some(1_900_000_000),
            secure: true,
            http_only: false,
        }])
    }

    #[test]
    fn session_identity_guards_delayed_writers_and_rotations() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("session.bin"));
        let writer = SessionStore::new(dir.path().join("session.bin"));
        store.save(&jar()).unwrap();
        let (old_id, _) = writer.load_with_id().unwrap().unwrap();
        assert_ne!(old_id, 0);
        let rotated = CookieJar::default();
        assert!(writer.save_if_current(old_id, &rotated).unwrap());
        assert_eq!(
            store.load_with_id().unwrap(),
            Some((old_id, rotated.clone()))
        );
        store.clear().unwrap();
        assert!(!writer.save_if_current(old_id, &jar()).unwrap());
        assert!(store.load().unwrap().is_none());
        store.save(&jar()).unwrap();
        let (new_id, _) = store.load_with_id().unwrap().unwrap();
        assert_ne!(new_id, 0);
        assert_ne!(new_id, old_id);
        assert!(!writer.save_if_current(old_id, &rotated).unwrap());
        assert_eq!(store.load_with_id().unwrap(), Some((new_id, jar())));
    }

    #[test]
    fn legacy_session_defaults_to_zero_and_can_rotate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.bin");
        let json =
            serde_json::to_vec(&serde_json::json!({"version": 1, "cookies": jar()})).unwrap();
        std::fs::write(&path, super::dpapi::protect(&json).unwrap()).unwrap();
        let store = SessionStore::new(path);
        assert_eq!(store.load_with_id().unwrap(), Some((0, jar())));
        assert!(store.save_if_current(0, &CookieJar::default()).unwrap());
        assert_eq!(
            store.load_with_id().unwrap(),
            Some((0, CookieJar::default()))
        );
    }

    #[test]
    fn round_trips_and_encrypts_at_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("cfg").join("session.bin"));
        store.save(&jar()).unwrap();
        let raw = std::fs::read(dir.path().join("cfg").join("session.bin")).unwrap();
        assert!(!raw.windows(17).any(|w| w == b"fake-secret-value"));
        assert_eq!(store.load().unwrap(), Some(jar()));
    }

    #[test]
    fn missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            SessionStore::new(dir.path().join("session.bin"))
                .load()
                .unwrap(),
            None
        );
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.bin");
        std::fs::write(&path, b"not dpapi").unwrap();
        assert!(SessionStore::new(path).load().is_err());
    }

    #[test]
    fn clear_removes_the_file_and_tolerates_absence() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("session.bin"));
        store.save(&jar()).unwrap();
        store.clear().unwrap();
        store.clear().unwrap();
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn overwrite_replaces_existing_session_and_preserves_scope() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("session.bin"));
        store.save(&jar()).unwrap();
        let mut cookie = jar().cookies()[0].clone();
        cookie.include_subdomains = false;
        cookie.value = "fake-replacement".into();
        let replacement = CookieJar::new(vec![cookie]);
        store.save(&replacement).unwrap();
        assert_eq!(store.load().unwrap(), Some(replacement));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(dir.path().join("session.bin.lock").exists());
    }

    #[test]
    fn failed_replacement_preserves_original_and_cleans_temp_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.bin");
        let store = SessionStore::new(path.clone());
        store.save(&jar()).unwrap();
        let before = std::fs::read(&path).unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(store.save(&CookieJar::default()).is_err());
        drop(lock);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(store.load().unwrap(), Some(jar()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(dir.path().join("session.bin.lock").exists());
    }

    #[test]
    fn rejects_encrypted_unsupported_version_and_invalid_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.bin");
        let store = SessionStore::new(path.clone());
        for json in [b"{\"version\":2,\"cookies\":[]}".as_slice(), b"not json"] {
            std::fs::write(&path, super::dpapi::protect(json).unwrap()).unwrap();
            assert_eq!(
                store.load().unwrap_err().kind(),
                std::io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn save_returns_the_new_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("session.bin"));
        let jar =
            CookieJar::parse_netscape("youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake-a", 1).unwrap();
        let id = store.save(&jar).unwrap();
        assert_eq!(store.load_with_id().unwrap().unwrap().0, id);
        assert_ne!(store.save(&jar).unwrap(), id);
    }
}
