//! The explicit export override owns its directory identity until the service stops.
use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    fs::OpenOptionsExt,
    io::AsRawHandle,
};
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_NORMALIZED, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
        GetFinalPathNameByHandleW,
    },
};

#[derive(Clone, Debug)]
pub struct ExportDirectory {
    path: PathBuf,
    // Pin every ancestor, too: a leaf handle alone need not prevent ancestor renames.
    directories: Arc<Vec<File>>,
}
impl ExportDirectory {
    pub(crate) fn lock(path: PathBuf) -> io::Result<Self> {
        let mut directories = Vec::new();
        for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let directory = std::fs::OpenOptions::new()
                .read(true)
                // No delete sharing: Windows cannot rename or replace any ancestor.
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(ancestor)?;
            if !directory.metadata()?.is_dir() || final_path(&directory)? != ancestor {
                return Err(io::Error::other("export directory identity changed"));
            }
            directories.push(directory);
        }
        Ok(Self {
            path,
            directories: Arc::new(directories),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn write<T>(
        &self,
        base: &str,
        extension: &str,
        write: impl FnOnce(&mut dyn Write) -> anyhow::Result<T>,
    ) -> anyhow::Result<(String, T)> {
        use windows::Win32::{
            Foundation::{GENERIC_READ, GENERIC_WRITE},
            Storage::FileSystem::{
                DELETE, FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
            },
        };
        // Serialize before creating a name that another process could hard-link.
        let mut buffer = Vec::new();
        let result = write(&mut buffer)?;
        let mut temp = tempfile::Builder::new().make_in(&self.path, |path| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .access_mode(GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0)
                .share_mode(0)
                .open(path)
        })?;
        let outcome = (|| {
            #[cfg(test)]
            tests::write_hook(temp.as_file(), false);
            self.verify_file(temp.as_file())?;
            temp.as_file_mut().write_all(&buffer)?;
            #[cfg(test)]
            tests::write_hook(temp.as_file(), true);
            temp.as_file().sync_all()?;
            self.verify_file(temp.as_file())?;
            for n in 0u64.. {
                let name = if n == 0 {
                    format!("{base}.{extension}")
                } else {
                    format!("{base}-{n}.{extension}")
                };
                let name_wide: Vec<u16> = self.path.join(&name).as_os_str().encode_wide().collect();
                let bytes = std::mem::size_of::<FILE_RENAME_INFO>() + name_wide.len() * 2;
                // u64 storage keeps the variable-length Windows structure aligned on both targets.
                let mut buffer = vec![0u64; bytes.div_ceil(8)];
                // Recheck on every collision retry, immediately before publication.
                self.verify_file(temp.as_file())?;
                // SAFETY: zeroed, aligned storage contains the header and the full UTF-16 filename;
                // both file/directory handles are alive throughout this synchronous call.
                let renamed = unsafe {
                    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
                    (*info).FileNameLength = (name_wide.len() * 2) as u32;
                    std::ptr::copy_nonoverlapping(
                        name_wide.as_ptr(),
                        (*info).FileName.as_mut_ptr(),
                        name_wide.len(),
                    );
                    SetFileInformationByHandle(
                        HANDLE(temp.as_file().as_raw_handle()),
                        FileRenameInfo,
                        info.cast(),
                        bytes as u32,
                    )
                };
                match renamed {
                    Ok(()) => {
                        // The handle, rather than a reopened pathname, is the publication authority.
                        self.verify_file(temp.as_file())?;

                        return Ok((name, result));
                    }
                    Err(error) if matches!(error.code().0 as u32 & 0xffff, 80 | 183) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            unreachable!()
        })();
        temp.disable_cleanup(true);
        if outcome.is_err() {
            // All hard links share the data: removing our name alone leaves leaked bytes.
            let wiped = temp
                .as_file()
                .set_len(0)
                .and_then(|()| temp.as_file().sync_all());
            let removed = delete_file(temp.as_file());
            wiped?;
            removed?;
        }
        outcome
    }

    pub(crate) fn verify_file(&self, file: &File) -> io::Result<()> {
        let directory = self.directories.last().expect("absolute directory");
        let current = final_path(directory)?;
        if current != self.path || final_path(file)?.parent() != Some(current.as_path()) {
            return Err(io::Error::other("export file escaped its directory"));
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the owned file handle and initialized output remain alive for the call.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::other)?;
        if info.nNumberOfLinks != 1 {
            return Err(io::Error::other("export file gained another link"));
        }
        Ok(())
    }
}

fn delete_file(file: &File) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: valid owned handle with DELETE access and a correctly sized initialized structure.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    }
    .map_err(io::Error::other)
}

fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the borrowed file owns the handle and buffer is writable for its full length.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(file.as_raw_handle()),
            &mut buffer,
            FILE_NAME_NORMALIZED,
        )
    } as usize;
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    if length >= buffer.len() {
        return Err(io::Error::other("export path too long"));
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..length]).into())
}

pub(crate) enum Destination {
    Default(PathBuf),
    Isolated(ExportDirectory),
}
impl Destination {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Default(p) => p,
            Self::Isolated(d) => d.path(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type WriteHook = Box<dyn FnMut(&File, bool)>;
    thread_local! {
        static WRITE_HOOK: std::cell::RefCell<Option<WriteHook>> = const { std::cell::RefCell::new(None) };
    }
    pub(super) fn write_hook(file: &File, written: bool) {
        WRITE_HOOK.with_borrow_mut(|hook| {
            if let Some(hook) = hook {
                hook(file, written);
            }
        });
    }

    fn serialization_alias(fail: bool) {
        let root = tempfile::tempdir().unwrap();
        let inside = root.path().join("exports");
        std::fs::create_dir(&inside).unwrap();
        let alias = root.path().join("outside.json");
        let directory = ExportDirectory::lock(inside.canonicalize().unwrap()).unwrap();
        let result = directory.write("synthetic", "json", |file| {
            // The audited writer exposes its temp throughout serialization.
            if let Some(temp) = std::fs::read_dir(&inside)?.next() {
                std::fs::hard_link(temp?.path(), &alias)?;
            }
            std::io::Write::write_all(file, b"synthetic guarded bytes")?;
            anyhow::ensure!(!fail, "synthetic serialization failure");
            Ok(())
        });
        assert_eq!(result.is_err(), fail);
        assert_eq!(std::fs::metadata(&alias).map(|m| m.len()).unwrap_or(0), 0);
        assert_eq!(
            std::fs::read_dir(&inside).unwrap().count(),
            usize::from(!fail)
        );
    }
    #[test]
    fn serialization_hard_link_success_has_no_outside_bytes() {
        serialization_alias(false);
    }
    #[test]
    fn serialization_hard_link_failure_has_no_outside_bytes() {
        serialization_alias(true);
    }
    fn disk_alias(after_write: bool) {
        let root = tempfile::tempdir().unwrap();
        let inside = root.path().join("exports");
        std::fs::create_dir(&inside).unwrap();
        let alias = root.path().join("outside.json");
        let linked = alias.clone();
        let directory = ExportDirectory::lock(inside.canonicalize().unwrap()).unwrap();
        WRITE_HOOK.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move |file, written| {
                if written == after_write {
                    std::fs::hard_link(final_path(file).unwrap(), &linked).unwrap();
                    assert_eq!(
                        std::fs::rename(final_path(file).unwrap(), linked.with_extension("moved"))
                            .unwrap_err()
                            .raw_os_error(),
                        Some(32)
                    );
                }
            }));
        });
        let result = directory.write("synthetic", "json", |file| {
            std::io::Write::write_all(file, b"synthetic guarded bytes")?;
            Ok(())
        });
        WRITE_HOOK.with_borrow_mut(|hook| *hook = None);
        assert!(result.is_err(), "a linked temporary file must fail closed");
        assert_eq!(std::fs::metadata(alias).unwrap().len(), 0);
        assert_eq!(std::fs::read_dir(inside).unwrap().count(), 0);
    }
    #[test]
    fn hard_link_before_write_fails_closed() {
        disk_alias(false);
    }
    #[test]
    fn hard_link_during_write_fails_closed() {
        disk_alias(true);
    }
    #[test]
    fn default_and_override_export_bytes_match() {
        let root = tempfile::tempdir().unwrap();
        let isolated = Destination::Isolated(
            ExportDirectory::lock(root.path().canonicalize().unwrap()).unwrap(),
        );
        let default = Destination::Default(root.path().to_owned());
        let value = serde_json::json!({"z": [1, 2], "a": "synthetic"});
        let a = crate::listening_history::export_named_to(&default, &value, "default").unwrap();
        let b = crate::listening_history::export_named_to(&isolated, &value, "isolated").unwrap();
        assert_eq!(
            std::fs::read(root.path().join(a)).unwrap(),
            std::fs::read(root.path().join(b)).unwrap()
        );
        for (destination, base) in [(&default, "default"), (&isolated, "isolated")] {
            let (name, count) =
                crate::listening_history::export_stream(destination, base, "csv", |file| {
                    let mut writer = std::io::BufWriter::new(file);
                    std::io::Write::write_all(&mut writer, b"title,count\nsynthetic,2\n")?;
                    std::io::Write::flush(&mut writer)?;
                    Ok(2)
                })
                .unwrap();
            assert_eq!(count, 2);
            assert_eq!(
                std::fs::read(root.path().join(name)).unwrap(),
                b"title,count\nsynthetic,2\n"
            );
        }
    }
    #[test]
    fn guarded_export_preserves_collision_and_bytes() {
        let root = tempfile::tempdir().unwrap();
        let directory = ExportDirectory::lock(root.path().canonicalize().unwrap()).unwrap();
        let destination = Destination::Isolated(directory);
        let value = serde_json::json!({"synthetic": true});
        let name =
            crate::listening_history::export_named_to(&destination, &value, "fixture").unwrap();
        assert_eq!(name, "fixture.json");
        assert_eq!(
            crate::listening_history::export_named_to(&destination, &value, "fixture").unwrap(),
            "fixture-1.json"
        );
        assert_eq!(
            std::fs::read(root.path().join(name)).unwrap(),
            b"{\n  \"synthetic\": true\n}\n"
        );
    }
    #[test]
    fn guarded_export_blocks_swaps_during_write_and_cleans_failure() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("parent/exports");
        std::fs::create_dir_all(&path).unwrap();
        let directory = ExportDirectory::lock(path.canonicalize().unwrap()).unwrap();
        let result = directory.write("fixture", "json", |file| {
            for target in [&path, path.parent().unwrap()] {
                assert_eq!(
                    std::fs::rename(target, target.with_file_name("moved"))
                        .unwrap_err()
                        .raw_os_error(),
                    Some(32)
                );
            }
            assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
            std::io::Write::write_all(file, b"synthetic")?;
            Err::<(), _>(anyhow::anyhow!("synthetic write failure"))
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    }
}
