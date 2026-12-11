//! Where the app keeps user data.

use std::io;
use std::path::{Path, PathBuf};

const APP_DIR: &str = "ytm-revamped";

#[derive(Debug, Clone)]
pub struct AppPaths {
    /// Roaming: `%APPDATA%\ytm-revamped` (session, config).
    pub config_dir: PathBuf,
    /// Local: `%LOCALAPPDATA%\ytm-revamped` (logs, caches, temporary login profiles).
    pub data_dir: PathBuf,
}

impl AppPaths {
    pub fn from_env() -> io::Result<Self> {
        let var = |name: &str| {
            std::env::var_os(name).map(PathBuf::from).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("{name} is not set"))
            })
        };
        Ok(Self {
            config_dir: var("APPDATA")?.join(APP_DIR),
            data_dir: var("LOCALAPPDATA")?.join(APP_DIR),
        })
    }

    /// Test layout rooted in a temporary directory.
    pub fn under(root: &Path) -> Self {
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
        }
    }

    pub fn session_file(&self) -> PathBuf {
        self.config_dir.join("session.bin")
    }

    pub fn lastfm_session_file(&self) -> PathBuf {
        self.config_dir.join("lastfm.bin")
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn image_cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache").join("img")
    }

    /// Downloaded, signature-checked update installers (crates/app-runtime/src/updates.rs).
    pub fn updates_dir(&self) -> PathBuf {
        self.data_dir.join("updates")
    }

    pub fn database_file(&self) -> PathBuf {
        self.data_dir.join("ytm.db")
    }

    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("history.db")
    }

    pub fn log_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }

    pub fn login_profiles_dir(&self) -> PathBuf {
        self.data_dir.join("login")
    }
}

/// Bundled executables and scripts.
#[derive(Debug, Clone)]
pub struct Resources {
    pub node: PathBuf,
    pub bridge_script: PathBuf,
    pub libmpv: PathBuf,
    pub ytdlp: PathBuf,
}

impl Resources {
    /// Packaged layout (everything next to the exe) first, then the repo's dev layout.
    pub fn locate(exe_dir: &Path, dev_root: Option<&Path>) -> io::Result<Self> {
        let packaged = Self {
            node: exe_dir.join("node.exe"),
            bridge_script: exe_dir.join("bridge.mjs"),
            libmpv: exe_dir.join("libmpv-2.dll"),
            ytdlp: exe_dir.join("yt-dlp.exe"),
        };
        if packaged.missing().is_empty() {
            return Ok(packaged);
        }
        let candidate = match dev_root {
            Some(root) => Self {
                node: root.join("vendor/node/node.exe"),
                bridge_script: root.join("bridge/dist/bridge.mjs"),
                libmpv: root.join("vendor/mpv/libmpv-2.dll"),
                ytdlp: root.join("vendor/yt-dlp/yt-dlp.exe"),
            },
            None => packaged,
        };
        let missing = candidate.missing();
        if missing.is_empty() {
            return Ok(candidate);
        }
        let names: Vec<String> = missing.iter().map(|p| p.display().to_string()).collect();
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("missing bundled files: {}", names.join(", ")),
        ))
    }

    fn missing(&self) -> Vec<&Path> {
        [&self.node, &self.bridge_script, &self.libmpv, &self.ytdlp]
            .into_iter()
            .filter(|p| !p.is_file())
            .map(PathBuf::as_path)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{AppPaths, Resources};
    use std::path::Path;

    #[test]
    fn config_and_image_cache_paths() {
        let p = AppPaths::under(std::path::Path::new("root"));
        assert_eq!(
            p.config_file(),
            std::path::Path::new("root/config/config.toml")
        );
        assert_eq!(
            p.image_cache_dir(),
            std::path::Path::new("root/data/cache/img")
        );
    }

    #[test]
    fn layout_under_root() {
        let p = AppPaths::under(Path::new("C:/t"));
        assert_eq!(p.session_file(), Path::new("C:/t/config/session.bin"));
        assert_eq!(p.lastfm_session_file(), Path::new("C:/t/config/lastfm.bin"));
        assert_eq!(p.database_file(), Path::new("C:/t/data/ytm.db"));
        assert_eq!(p.log_dir(), Path::new("C:/t/data/logs"));
        assert_eq!(p.login_profiles_dir(), Path::new("C:/t/data/login"));
    }

    fn touch(p: &std::path::Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    }

    #[test]
    fn resources_prefer_packaged_layout() {
        let d = tempfile::tempdir().unwrap();
        for f in ["node.exe", "bridge.mjs", "libmpv-2.dll", "yt-dlp.exe"] {
            touch(&d.path().join(f));
        }
        let r = Resources::locate(d.path(), Some(std::path::Path::new("C:/nope"))).unwrap();
        assert_eq!(r.node, d.path().join("node.exe"));
    }

    #[test]
    fn resources_fall_back_to_dev_layout() {
        let exe = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        for f in [
            "vendor/node/node.exe",
            "bridge/dist/bridge.mjs",
            "vendor/mpv/libmpv-2.dll",
            "vendor/yt-dlp/yt-dlp.exe",
        ] {
            touch(&root.path().join(f));
        }
        let r = Resources::locate(exe.path(), Some(root.path())).unwrap();
        assert_eq!(r.bridge_script, root.path().join("bridge/dist/bridge.mjs"));
    }

    #[test]
    fn resources_error_names_missing_files() {
        let exe = tempfile::tempdir().unwrap();
        let err = Resources::locate(exe.path(), None).unwrap_err().to_string();
        assert!(
            err.contains("node.exe") && err.contains("libmpv-2.dll"),
            "{err}"
        );
    }

    #[test]
    fn resources_reject_directories_and_report_incomplete_dev_layout() {
        let exe = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        for f in ["node.exe", "bridge.mjs", "libmpv-2.dll", "yt-dlp.exe"] {
            std::fs::create_dir(exe.path().join(f)).unwrap();
        }
        touch(&root.path().join("vendor/node/node.exe"));
        let error = Resources::locate(exe.path(), Some(root.path())).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        let message = error.to_string();
        assert!(message.contains("bridge/dist/bridge.mjs"));
        assert!(message.contains("vendor/mpv/libmpv-2.dll"));
        assert!(message.contains("vendor/yt-dlp/yt-dlp.exe"));
        assert!(!message.contains("node.exe"));
    }
}
