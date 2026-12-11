//! Windows-only process containment. The first instruction runs inside the Job.
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::Arc;

use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use crate::manifest::{Validated, no_reparse, validate};

pub struct Job(HANDLE);
// SAFETY: exclusively owns a kernel handle, never borrowed across close.
unsafe impl Send for Job {}
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
impl Job {
    fn new() -> Result<Self, &'static str> {
        // SAFETY: unnamed job; zeroed structure filled with supported limits.
        unsafe {
            let job = Self(CreateJobObjectW(None, None).map_err(|_| "job")?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_PROCESS_MEMORY
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = 4;
            limits.ProcessMemoryLimit = 256 * 1024 * 1024;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            )
            .map_err(|_| "job")?;
            Ok(job)
        }
    }
}

pub struct Child {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    process: Arc<OwnedHandle>,
    wait: Option<tokio::task::JoinHandle<bool>>,
    exited: bool,
}
impl Child {
    pub async fn wait(&mut self) -> Result<(), &'static str> {
        if self.exited {
            return Ok(());
        }
        let wait = self.wait.get_or_insert_with(|| {
            let process = self.process.clone();
            tokio::task::spawn_blocking(move || {
                // SAFETY: this task owns a reference until the wait completes. Job/Child
                // drop terminates the process even if the waiting future is cancelled.
                unsafe {
                    WaitForSingleObject(HANDLE(process.as_raw_handle()), INFINITE) == WAIT_OBJECT_0
                }
            })
        });
        if !wait.await.map_err(|_| "wait")? {
            return Err("wait");
        }
        self.exited = true;
        Ok(())
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: still-owned process handle; also kills a suspended child on setup failure.
        unsafe {
            let _ = TerminateProcess(HANDLE(self.process.as_raw_handle()), 1);
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn node_directory(folder: &Path) -> Result<std::path::PathBuf, &'static str> {
    use std::path::{Component, Prefix};
    let mut parts = folder.components();
    let mut directory = match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::VerbatimDisk(drive) => {
                std::path::PathBuf::from(format!("{}:\\", drive as char))
            }
            Prefix::VerbatimUNC(server, share) => {
                let mut path = OsString::from("\\\\");
                path.push(server);
                path.push("\\");
                path.push(share);
                std::path::PathBuf::from(path)
            }
            _ => return Ok(folder.to_owned()),
        },
        _ => return Ok(folder.to_owned()),
    };
    for part in parts {
        if let Component::Normal(name) = part {
            directory.push(name);
        }
    }
    // DOS spelling must still identify the validated directory (e.g. trailing dots).
    if directory.canonicalize().map_err(|_| "working_directory")? != folder {
        return Err("working_directory");
    }
    Ok(directory)
}
// Quote one argument using the Windows CRT rules, including trailing backslashes.
fn argument(value: &OsStr, command: &mut Vec<u16>) {
    command.push(b'"' as u16);
    let mut slashes = 0;
    for c in value.encode_wide() {
        if c == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        command.extend(std::iter::repeat_n(
            b'\\' as u16,
            if c == b'"' as u16 {
                slashes * 2 + 1
            } else {
                slashes
            },
        ));
        slashes = 0;
        command.push(c);
    }
    command.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    command.push(b'"' as u16);
}

fn pipe(child_reads: bool) -> Result<(OwnedHandle, OwnedHandle), &'static str> {
    // SAFETY: output handles are owned immediately. Only a new duplicate of the
    // child's endpoint is inheritable; no existing parent handle flags are changed.
    unsafe {
        let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
        CreatePipe(&mut read, &mut write, None, 0).map_err(|_| "pipe")?;
        let read = OwnedHandle::from_raw_handle(read.0);
        let write = OwnedHandle::from_raw_handle(write.0);
        let (child, parent) = if child_reads {
            (read, write)
        } else {
            (write, read)
        };
        let mut inherited = HANDLE::default();
        DuplicateHandle(
            GetCurrentProcess(),
            HANDLE(child.as_raw_handle()),
            GetCurrentProcess(),
            &mut inherited,
            0,
            true,
            DUPLICATE_SAME_ACCESS,
        )
        .map_err(|_| "pipe")?;
        Ok((OwnedHandle::from_raw_handle(inherited.0), parent))
    }
}
struct Attributes(Vec<usize>);
impl Attributes {
    fn pointer(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast())
    }
    fn new(handles: &[HANDLE; 3]) -> Result<Self, &'static str> {
        // SAFETY: Windows reports the required size; usize storage provides alignment.
        // Handles and this allocation stay live through CreateProcessW.
        unsafe {
            let mut size = 0;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
            if size == 0 {
                return Err("handle_list");
            }
            let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
            InitializeProcThreadAttributeList(
                Some(LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast())),
                1,
                None,
                &mut size,
            )
            .map_err(|_| "handle_list")?;
            let mut list = Self(storage);
            UpdateProcThreadAttribute(
                list.pointer(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(handles.as_ptr().cast()),
                std::mem::size_of_val(handles),
                None,
                None,
            )
            .map_err(|_| "handle_list")?;
            Ok(list)
        }
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: successfully initialized list, dropped before its backing allocation.
        unsafe {
            DeleteProcThreadAttributeList(self.pointer());
        }
    }
}

pub fn spawn(
    extension: &Validated,
    node: &Path,
    data: &Path,
) -> Result<(Child, Job), &'static str> {
    if validate(&extension.folder).map_err(|_| "manifest_changed")? != *extension {
        return Err("manifest_changed");
    }
    std::fs::create_dir_all(data).map_err(|_| "data_folder")?;
    no_reparse(data).map_err(|_| "data_folder")?;
    let own = data.join(&extension.manifest.id);
    std::fs::create_dir_all(&own).map_err(|_| "data_folder")?;
    no_reparse(&own).map_err(|_| "data_folder")?;
    // A new start owns a fresh diagnostic; never keep a previous child's output.
    match std::fs::remove_file(own.join("last-error.txt")) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("data_folder"),
    }
    let tmp = own.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|_| "data_folder")?;
    no_reparse(&tmp).map_err(|_| "data_folder")?;
    let tmp = tmp.canonicalize().map_err(|_| "data_folder")?;
    let system = std::env::var_os("SystemRoot").ok_or("system_root")?;
    let mut environment = Vec::new();
    for (key, value) in [
        ("PATH", Path::new(&system).join("System32").into_os_string()),
        ("SystemRoot", system),
        ("TEMP", tmp.clone().into_os_string()),
        ("TMP", tmp.into_os_string()),
    ] {
        let mut entry = OsString::from(key);
        entry.push("=");
        entry.push(value);
        environment.extend(wide(&entry));
    }
    environment.push(0);
    let executable = if extension.manifest.node.is_some() {
        node
    } else {
        &extension.executable
    };
    let mut command = Vec::new();
    argument(executable.as_os_str(), &mut command);
    if extension.manifest.node.is_some() {
        command.push(b' ' as u16);
        // Node's main-module resolver mishandles Windows verbatim (\\?\) paths.
        // The validated relative entry resolves against the fixed extension CWD.
        let entry = extension
            .executable
            .strip_prefix(&extension.folder)
            .map_err(|_| "manifest_changed")?;
        argument(Path::new(".").join(entry).as_os_str(), &mut command);
    }
    for arg in &extension.manifest.args {
        command.push(b' ' as u16);
        argument(OsStr::new(arg), &mut command);
    }
    command.push(0);
    let executable = wide(executable.as_os_str());
    let directory = if extension.manifest.node.is_some() {
        // Node 24 realpathSync cannot resolve its entry from a verbatim Windows CWD.
        node_directory(&extension.folder)?
    } else {
        extension.folder.clone()
    };
    let directory = wide(directory.as_os_str());
    let (input, parent_input) = pipe(true)?;
    let (output, parent_output) = pipe(false)?;
    let (error, parent_error) = pipe(false)?;
    let handles = [
        HANDLE(input.as_raw_handle()),
        HANDLE(output.as_raw_handle()),
        HANDLE(error.as_raw_handle()),
    ];
    let mut attributes = Attributes::new(&handles)?;
    let mut startup = STARTUPINFOEXW {
        lpAttributeList: attributes.pointer(),
        ..Default::default()
    };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    let job = Job::new()?;
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: all pointers reference live buffers; exactly the three pipe handles
    // are allowed to inherit. The child cannot execute before Job assignment.
    unsafe {
        CreateProcessW(
            PCWSTR(executable.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW
                | CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT,
            Some(environment.as_ptr().cast()),
            PCWSTR(directory.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        )
        .map_err(|_| "spawn")?;
        let mut child = Child {
            stdin: None,
            stdout: None,
            stderr: None,
            process: Arc::new(OwnedHandle::from_raw_handle(info.hProcess.0)),
            wait: None,
            exited: false,
        };
        let thread = OwnedHandle::from_raw_handle(info.hThread.0);
        AssignProcessToJobObject(job.0, info.hProcess).map_err(|_| "job")?;
        child.stdin = Some(ChildStdin::from_std(parent_input.into()).map_err(|_| "pipe")?);
        child.stdout = Some(ChildStdout::from_std(parent_output.into()).map_err(|_| "pipe")?);
        child.stderr = Some(ChildStderr::from_std(parent_error.into()).map_err(|_| "pipe")?);
        if ResumeThread(HANDLE(thread.as_raw_handle())) == u32::MAX {
            return Err("resume");
        }
        Ok((child, job))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_directory_preserves_the_validated_identity() {
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/extension-fixtures");
        std::fs::create_dir_all(&fixtures).unwrap();
        let dir = tempfile::tempdir_in(fixtures).unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let normal = node_directory(&canonical).unwrap();
        assert!(!normal.as_os_str().to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(normal.canonicalize().unwrap(), canonical);
        // Removing a verbatim prefix must not silently select a different DOS path.
        let unusual = canonical.join("trailing.");
        std::fs::create_dir(&unusual).unwrap();
        assert_eq!(node_directory(&unusual), Err("working_directory"));
        std::fs::remove_dir(unusual).unwrap();
    }
}
