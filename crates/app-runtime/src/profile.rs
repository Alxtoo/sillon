//! Explicit developer profiles. No environment override and no credential copying.
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};
use ytm_core::paths::AppPaths;

#[derive(Debug)]
pub struct Options {
    pub profile: Option<PathBuf>,
    pub args: Vec<OsString>,
}
impl Options {
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> io::Result<Self> {
        let mut result = Self {
            profile: None,
            args: Vec::new(),
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--profile" {
                if result.profile.is_some() {
                    return Err(invalid("--profile may be supplied only once"));
                }
                let path = args
                    .next()
                    .ok_or_else(|| invalid("--profile requires an absolute directory"))?;
                result.profile = Some(validate(Path::new(&path), &AppPaths::from_env()?)?);
            } else {
                result.args.push(arg);
            }
        }
        Ok(result)
    }
    pub fn paths(&self) -> io::Result<AppPaths> {
        match &self.profile {
            Some(root) => Ok(AppPaths::under(root)),
            None => AppPaths::from_env(),
        }
    }
    pub fn sign_in(&self) -> io::Result<bool> {
        match self.args.as_slice() {
            [] => Ok(false),
            [arg] if arg == "--sign-in" => Ok(true),
            _ => Err(invalid(
                "Usage: [--profile <absolute directory>] [--sign-in]",
            )),
        }
    }
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Explicit test exports stay within an already validated isolated profile.
pub fn validate_export_directory(
    path: &Path,
    profile: &Path,
) -> io::Result<crate::export_directory::ExportDirectory> {
    let profile = validate(profile, &AppPaths::from_env()?)?;
    if !path.is_absolute() || !path.is_dir() {
        return Err(invalid(
            "--export-dir requires an existing absolute directory",
        ));
    }
    let root = path.canonicalize()?;
    let directory = crate::export_directory::ExportDirectory::lock(root.clone())?;
    let paths = AppPaths::under(&profile);
    if !root.starts_with(&paths.data_dir) && !root.starts_with(&paths.config_dir) {
        return Err(invalid(
            "--export-dir must be inside the isolated profile data or config directory",
        ));
    }
    let mut pending = vec![root.clone()];
    let mut seen = std::collections::HashSet::new();
    while let Some(path) = pending.pop() {
        let path = path.canonicalize()?;
        if !path.starts_with(&root) {
            return Err(invalid(
                "export links must remain inside the export directory",
            ));
        }
        if !seen.insert(path.clone()) {
            continue;
        }
        if path.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
        } else if hard_link_count(&path)?.is_some_and(|n| n > 1) {
            return Err(invalid("export files must not be hard links"));
        }
    }
    Ok(directory)
}

// Resolve existing ancestors as well as lexical aliases, without creating anything.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut ancestor = absolute.as_path();
    let mut tail = Vec::new();
    loop {
        match ancestor.canonicalize() {
            Ok(mut root) => {
                for part in tail.iter().rev() {
                    root.push(part);
                }
                return Ok(root);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                tail.push(
                    ancestor
                        .file_name()
                        .ok_or_else(|| invalid("invalid profile path"))?
                        .to_os_string(),
                );
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| invalid("invalid profile path"))?;
            }
            Err(e) => return Err(e),
        }
    }
}
fn folded(path: &Path) -> String {
    path.to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_lowercase()
}
fn validate(path: &Path, live: &AppPaths) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(invalid("--profile must be an absolute directory"));
    }
    let root = resolved(path)?;
    let live_roots = [resolved(&live.data_dir)?, resolved(&live.config_dir)?];
    let exclude_live = |path: &Path| {
        let candidate = folded(path);
        if live_roots.iter().any(|live| {
            let live = folded(live);
            candidate == live || candidate.starts_with(&(live + "\\"))
        }) {
            return Err(invalid(
                "--profile must not use the default live data or config directory",
            ));
        }
        Ok(())
    };
    exclude_live(&root)?;
    // Case folding is only conservative for the live check above. Identity and
    // containment compare canonical paths exactly: Rust's Unicode lowercasing
    // merges names NTFS keeps distinct, such as `K` and the Kelvin sign U+212A
    // (audit finding P112A-R4-001).
    let private = |path: &Path| {
        exclude_live(path)?;
        if path == root || !path.starts_with(&root) {
            return Err(invalid(
                "profile paths must remain inside the profile directory",
            ));
        }
        Ok(())
    };
    // Every path the app uses lives under `data` and `config`. Walk every existing
    // entry there, before any caller opens logs, locks or services, rather than
    // trusting a list of known files:
    // - a symlink or junction must resolve to an existing private target, which
    //   is then checked in turn;
    // - a file with more than one link may be the same file object as live
    //   storage, so it is rejected.
    let paths = AppPaths::under(&root);
    let mut pending = vec![paths.data_dir, paths.config_dir];
    let mut seen = std::collections::HashSet::new();
    while let Some(path) = pending.pop() {
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if meta.file_type().is_symlink() {
            // A dangling link would let the app create its target outside the profile.
            let target = path.canonicalize().map_err(|_| {
                invalid("profile links must resolve to existing paths inside the profile directory")
            })?;
            private(&target)?;
            pending.push(target);
        } else if seen.insert(path.clone()) {
            // Exact keys never merge distinct objects. A cycle always passes
            // through a link, whose canonical target repeats exactly, so the walk
            // terminates; at worst a directory is walked twice.
            if meta.is_dir() {
                for entry in std::fs::read_dir(&path)? {
                    pending.push(entry?.path());
                }
            } else if hard_link_count(&path)?.is_some_and(|links| links > 1) {
                return Err(invalid(
                    "profile files must not be hard links to other files",
                ));
            }
        }
    }
    Ok(root)
}
/// Link count of an existing file without reading it; `None` when it does not exist.
#[cfg(windows)]
fn hard_link_count(path: &Path) -> io::Result<Option<u32>> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };
    let file = match std::fs::OpenOptions::new().access_mode(0).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` owns a valid handle for the duration of the call, and
    // `info` is a valid, writable out-pointer.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(io::Error::other)?;
    Ok(Some(info.nNumberOfLinks))
}
#[cfg(not(windows))]
fn hard_link_count(path: &Path) -> io::Result<Option<u32>> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(u32::try_from(meta.nlink()).unwrap_or(u32::MAX))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
pub fn sign_in_args(profile: Option<&Path>) -> Vec<OsString> {
    let mut args = vec![OsString::from("--sign-in")];
    if let Some(profile) = profile {
        args.extend([OsString::from("--profile"), profile.as_os_str().to_owned()]);
    }
    args
}
/// Private cookie scratch directory for explicit profiles; default releases keep OS TEMP.
pub fn cookie_temp_root(paths: &AppPaths) -> io::Result<Option<PathBuf>> {
    let live = AppPaths::from_env()?;
    if paths.data_dir == live.data_dir && paths.config_dir == live.config_dir {
        return Ok(None);
    }
    let root = paths.data_dir.join("temp");
    std::fs::create_dir_all(&root)?;
    Ok(Some(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(target.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    #[cfg(windows)]
    #[test]
    fn rejects_in_root_junctions_to_synthetic_live_storage() {
        for child in [
            "data",
            "config",
            "data/logs",
            "data/cache",
            "data/cache/img",
            "data/login",
            "data/temp",
            "config/extensions",
        ] {
            for live_child in ["data", "config"] {
                let dir = tempfile::tempdir().unwrap();
                let live = AppPaths::under(&dir.path().join("fake-live"));
                let target = dir.path().join("fake-live").join(live_child);
                std::fs::create_dir_all(&target).unwrap();
                junction(&dir.path().join(child), &target);
                let error = validate(dir.path(), &live).unwrap_err();
                assert!(error.to_string().contains("default live"), "{error}");
                assert_eq!(std::fs::read_dir(target).unwrap().count(), 0);
            }
        }
    }
    #[cfg(windows)]
    #[test]
    fn resolves_chained_aliases_and_accepts_isolated_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(&dir.path().join("fake-live"));
        std::fs::create_dir_all(&live.data_dir).unwrap();
        junction(&dir.path().join("alias"), &live.data_dir);
        junction(&dir.path().join("data/cache"), &dir.path().join("alias"));
        assert!(
            validate(dir.path(), &live)
                .unwrap_err()
                .to_string()
                .contains("default live")
        );

        let isolated = dir.path().join("isolated");
        std::fs::create_dir_all(isolated.join("private-cache")).unwrap();
        junction(
            &isolated.join("data/cache"),
            &isolated.join("private-cache"),
        );
        assert_eq!(
            validate(&isolated, &live).unwrap(),
            isolated.canonicalize().unwrap()
        );
        assert!(validate(&dir.path().join("new-profile"), &live).is_ok());
    }
    #[test]
    fn rejects_pre_existing_hard_links_and_keeps_live_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(&dir.path().join("fake-live"));
        std::fs::create_dir_all(&live.data_dir).unwrap();
        let live_db = live.database_file();
        std::fs::write(&live_db, b"synthetic-live").unwrap();
        let profile = dir.path().join("profile");
        let paths = AppPaths::under(&profile);
        // Known files and ones no list names: rolling logs, lock and marker
        // sidecars, cache entries.
        for leaf in [
            paths.database_file(),
            paths.history_file(),
            PathBuf::from(format!("{}-wal", paths.database_file().display())),
            paths.session_file(),
            paths.config_file(),
            paths.log_dir().join("ytm-revamped.2026-11-03.log"),
            paths.log_dir().join("ytm-revamped.2099-01-01.log"),
            paths.config_dir.join("session.bin.lock"),
            paths.config_dir.join("lastfm.bin.disconnect"),
            paths.image_cache_dir().join("ab").join("artwork"),
            paths.config_dir.join("extensions").join("x").join("state"),
        ] {
            std::fs::create_dir_all(leaf.parent().unwrap()).unwrap();
            std::fs::hard_link(&live_db, &leaf).unwrap();
            let error = validate(&profile, &live).unwrap_err();
            assert!(error.to_string().contains("hard links"), "{error}");
            std::fs::remove_file(&leaf).unwrap();
        }
        assert_eq!(std::fs::read(&live_db).unwrap(), b"synthetic-live");

        // An ordinary single-link file in the profile is still accepted.
        std::fs::write(paths.database_file(), b"own").unwrap();
        assert!(validate(&profile, &live).is_ok());
    }
    #[cfg(windows)]
    #[test]
    fn checks_targets_of_private_aliases_too() {
        // `data/cache` is a junction to a private in-root directory that holds a
        // hard link to live storage: the target is checked as well.
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(&dir.path().join("fake-live"));
        std::fs::create_dir_all(&live.data_dir).unwrap();
        std::fs::write(live.database_file(), b"synthetic-live").unwrap();
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("private")).unwrap();
        junction(&profile.join("data/cache"), &profile.join("private"));
        std::fs::hard_link(live.database_file(), profile.join("private/entry")).unwrap();
        let error = validate(&profile, &live).unwrap_err();
        assert!(error.to_string().contains("hard links"), "{error}");
        std::fs::remove_file(profile.join("private/entry")).unwrap();
        assert!(validate(&profile, &live).is_ok());
        assert_eq!(
            std::fs::read(live.database_file()).unwrap(),
            b"synthetic-live"
        );
    }
    #[cfg(windows)]
    #[test]
    fn rejects_file_symlinks_to_live_storage_and_dangling_links() {
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(&dir.path().join("fake-live"));
        std::fs::create_dir_all(&live.data_dir).unwrap();
        let live_wal = live.data_dir.join("history.db-wal");
        std::fs::write(&live_wal, b"synthetic-live").unwrap();
        let profile = dir.path().join("profile");
        let paths = AppPaths::under(&profile);
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let link = paths.data_dir.join("history.db-wal");
        match std::os::windows::fs::symlink_file(&live_wal, &link) {
            Ok(()) => {}
            // Creating symlinks needs Developer Mode or elevation.
            Err(e) if e.raw_os_error() == Some(1314) => {
                eprintln!("skipped: file symlinks need SeCreateSymbolicLinkPrivilege");
                return;
            }
            Err(e) => panic!("{e}"),
        }
        let error = validate(&profile, &live).unwrap_err();
        assert!(error.to_string().contains("default live"), "{error}");
        std::fs::remove_file(&link).unwrap();
        std::os::windows::fs::symlink_file(live.data_dir.join("missing.db-shm"), &link).unwrap();
        let error = validate(&profile, &live).unwrap_err();
        assert!(error.to_string().contains("existing paths"), "{error}");
        std::fs::remove_file(&link).unwrap();
        assert!(validate(&profile, &live).is_ok());
        assert_eq!(std::fs::read(&live_wal).unwrap(), b"synthetic-live");
    }
    #[cfg(windows)]
    #[test]
    fn unicode_case_twins_are_distinct_directories() {
        // P112A-R4-001: `K` and the Kelvin sign both lowercase to `k`, but NTFS
        // keeps them apart. Walking the safe twin must not skip the unsafe one.
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(&dir.path().join("fake-live"));
        std::fs::create_dir_all(&live.data_dir).unwrap();
        std::fs::write(live.database_file(), b"synthetic-live").unwrap();
        let profile = dir.path().join("profile");
        let safe = profile.join("private").join("K");
        let unsafe_twin = profile.join("private").join("\u{212A}");
        std::fs::create_dir_all(&safe).unwrap();
        std::fs::create_dir_all(&unsafe_twin).unwrap();
        assert_ne!(
            safe.canonicalize().unwrap(),
            unsafe_twin.canonicalize().unwrap()
        );
        std::fs::hard_link(
            live.database_file(),
            unsafe_twin.join("ytm-revamped.2026-11-03.log"),
        )
        .unwrap();
        junction(&profile.join("config/extensions"), &safe);
        junction(&profile.join("data/logs"), &unsafe_twin);
        let error = validate(&profile, &live).unwrap_err();
        assert!(error.to_string().contains("hard links"), "{error}");
        assert_eq!(
            std::fs::read(live.database_file()).unwrap(),
            b"synthetic-live"
        );

        // Containment is exact too: a twin of the root's own name is a sibling
        // outside the profile, not the profile itself.
        let root = dir.path().join("pk");
        let twin = dir.path().join("p\u{212A}");
        std::fs::create_dir_all(twin.join("inner")).unwrap();
        junction(&root.join("data"), &twin.join("inner"));
        let error = validate(&root, &live).unwrap_err();
        assert!(error.to_string().contains("inside the profile"), "{error}");
    }
    #[cfg(windows)]
    #[test]
    fn rejects_dangling_junctions() {
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(&dir.path().join("fake-live"));
        let target = dir.path().join("fake-live").join("data");
        std::fs::create_dir_all(&target).unwrap();
        let profile = dir.path().join("profile");
        junction(&profile.join("data/logs"), &target);
        std::fs::remove_dir(&target).unwrap();
        let error = validate(&profile, &live).unwrap_err();
        assert!(error.to_string().contains("existing paths"), "{error}");
    }
    #[test]
    fn defaults_are_unchanged_and_sign_in_survives() {
        let options = Options::parse([OsString::from("--sign-in")]).unwrap();
        let live = AppPaths::from_env().unwrap();
        assert!(options.sign_in().unwrap());
        assert_eq!(options.paths().unwrap().data_dir, live.data_dir);
        assert_eq!(options.paths().unwrap().config_dir, live.config_dir);
    }
    #[test]
    fn explicit_profile_roots_all_paths_and_child_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let options = Options::parse(sign_in_args(Some(dir.path()))).unwrap();
        assert!(options.sign_in().unwrap());
        let root = options.profile.as_ref().unwrap();
        let paths = options.paths().unwrap();
        for path in [
            paths.session_file(),
            paths.lastfm_session_file(),
            paths.config_file(),
            paths.database_file(),
            paths.history_file(),
            paths.image_cache_dir(),
            paths.log_dir(),
            paths.login_profiles_dir(),
            paths.config_dir.join("extensions"),
            paths.data_dir.join("instance.lock"),
        ] {
            assert!(path.starts_with(root));
        }
    }
    #[test]
    fn rejects_relative_live_and_duplicate_options() {
        let dir = tempfile::tempdir().unwrap();
        let live = AppPaths::under(dir.path());
        assert!(validate(Path::new("relative"), &live).is_err());
        assert!(validate(&live.data_dir, &live).is_err());
        assert!(validate(&live.config_dir, &live).is_err());
        assert!(validate(&live.data_dir.join("nested"), &live).is_err());
        assert!(Options::parse(["--profile".into()]).is_err());
        let mut args = sign_in_args(Some(dir.path()));
        args.extend(["--profile".into(), dir.path().as_os_str().to_owned()]);
        assert!(Options::parse(args).is_err());
    }
}

#[cfg(test)]
mod export_directory_tests {
    use super::*;
    #[test]
    fn export_directory_requires_existing_private_directory_and_rejects_hard_links() {
        let root = tempfile::tempdir().unwrap();
        let export = root.path().join("data/exports");
        assert!(validate_export_directory(&export, root.path()).is_err());
        std::fs::create_dir_all(&export).unwrap();
        assert_eq!(
            validate_export_directory(&export, root.path())
                .unwrap()
                .path(),
            export.canonicalize().unwrap()
        );
        let outside = tempfile::tempdir().unwrap();
        assert!(validate_export_directory(outside.path(), root.path()).is_err());
        std::fs::write(outside.path().join("original"), "synthetic").unwrap();
        std::fs::hard_link(outside.path().join("original"), export.join("alias")).unwrap();
        assert!(validate_export_directory(&export, root.path()).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn export_directory_rejects_escaping_junction() {
        let root = tempfile::tempdir().unwrap();
        let export = root.path().join("data/exports");
        let sibling = root.path().join("data/sibling");
        std::fs::create_dir_all(&export).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(export.join("escape").to_string_lossy().replace('/', "\\"))
            .arg(sibling.to_string_lossy().replace('/', "\\"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(validate_export_directory(&export, root.path()).is_err());
    }
}
