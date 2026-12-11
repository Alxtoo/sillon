//! Exclusive data-directory ownership and same-user window activation.

use std::cell::UnsafeCell;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, GENERIC_WRITE, HANDLE, HLOCAL,
    LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_MODE,
    OPEN_EXISTING, PIPE_ACCESS_INBOUND, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, ResetEvent, SetEvent, WaitForMultipleObjects,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::{PCWSTR, PWSTR};

const ACTIVATE: &[u8] = b"activate\n";
const READ_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct PipeName(String);

impl PipeName {
    pub fn for_data_dir(data_dir: &Path) -> io::Result<Self> {
        let mut session = 0;
        // SAFETY: the current process exists and session is a writable output.
        unsafe {
            ProcessIdToSessionId(std::process::id(), &mut session)?;
        }
        Ok(Self::in_session(data_dir, session))
    }

    fn in_session(data_dir: &Path, session: u32) -> Self {
        let hash = data_dir
            .to_string_lossy()
            .to_lowercase()
            .bytes()
            .fold(0xcbf29ce484222325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
            });
        Self(format!(r"\\.\pipe\ytm-revamped-{hash:016x}-{session}"))
    }
}

pub struct Timeouts {
    pub connect: Duration,
    pub wait_for_exit: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_millis(200),
            wait_for_exit: Duration::from_secs(90),
        }
    }
}

pub enum Instance {
    Primary(PrimaryGuard),
    AlreadyRunning,
    TimedOut,
}

pub struct PrimaryGuard {
    // Kept open until after the activation thread and all app services stop.
    _lock: File,
    pipe: PipeName,
    server: Option<Server>,
}

struct Server {
    stop: Arc<OwnedHandle>,
    thread: JoinHandle<()>,
}

impl PrimaryGuard {
    /// The callback runs on the pipe thread and must only enqueue UI work.
    pub fn serve(&mut self, on_activate: impl Fn() + Send + 'static) -> io::Result<()> {
        self.serve_inner(
            on_activate,
            #[cfg(test)]
            None,
        )
    }

    fn serve_inner(
        &mut self,
        on_activate: impl Fn() + Send + 'static,
        #[cfg(test)] observed: Option<std::sync::mpsc::Sender<ServerEvent>>,
    ) -> io::Result<()> {
        if self.server.is_some() {
            return Ok(());
        }
        let pipe = create_pipe(&self.pipe)?;
        let stop = Arc::new(event()?);
        let io_event = event()?;
        let worker_stop = stop.clone();
        let name = self.pipe.clone();
        let thread = thread::Builder::new()
            .name("activation".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut pipe = pipe;
                    loop {
                        match serve_loop(
                            &pipe,
                            &worker_stop,
                            &io_event,
                            &on_activate,
                            #[cfg(test)]
                            observed.clone(),
                        ) {
                            Ok(()) => return Ok::<(), io::Error>(()),
                            Err(e) => tracing::warn!(kind = ?e.kind(), "activation server failed; retrying"),
                        }
                        drop(pipe);
                        // SAFETY: a stop-aware backoff uses the worker's live stop event.
                        if unsafe { WaitForSingleObject(raw(&worker_stop), 1000) } == WAIT_OBJECT_0 {
                            return Ok(());
                        }
                        pipe = create_pipe(&name)?;
                    }
                }));
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => tracing::warn!(kind = ?e.kind(), "activation server stopped"),
                    Err(_) => tracing::warn!("activation server panicked"),
                }
            })?;
        self.server = Some(Server { stop, thread });
        Ok(())
    }

    pub fn stop_serving(&mut self) {
        if let Some(server) = self.server.take() {
            // SAFETY: the event remains owned until the worker has joined.
            if unsafe { SetEvent(raw(&server.stop)) }.is_err() {
                tracing::warn!("could not signal activation server stop");
            }
            if server.thread.join().is_err() {
                tracing::warn!("activation server thread failed");
            }
        }
    }
}

impl Drop for PrimaryGuard {
    fn drop(&mut self) {
        self.stop_serving();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Run,
    Exit,
    FailClosed,
}

pub fn startup_decision(result: &io::Result<Instance>) -> Decision {
    match result {
        Ok(Instance::Primary(_)) => Decision::Run,
        Ok(Instance::AlreadyRunning | Instance::TimedOut) => Decision::Exit,
        Err(_) => Decision::FailClosed,
    }
}

pub fn acquire(lock_path: &Path, pipe: &PipeName, timeouts: Timeouts) -> io::Result<Instance> {
    acquire_inner(lock_path, pipe, timeouts, || {})
}

fn acquire_inner(
    lock_path: &Path,
    pipe: &PipeName,
    timeouts: Timeouts,
    mut on_retry: impl FnMut(),
) -> io::Result<Instance> {
    let deadline = Instant::now() + timeouts.wait_for_exit;
    loop {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(lock_path)
        {
            Ok(lock) => {
                return Ok(Instance::Primary(PrimaryGuard {
                    _lock: lock,
                    pipe: pipe.clone(),
                    server: None,
                }));
            }
            Err(e) if e.raw_os_error() == Some(32) => {}
            Err(e) => return Err(e),
        }
        on_retry();
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(Instance::TimedOut);
        }
        if activate(pipe, timeouts.connect.min(remaining)).unwrap_or(false) {
            return Ok(Instance::AlreadyRunning);
        }
        // WaitNamedPipe returns immediately for a missing pipe (or a rejected peer).
        thread::sleep(
            Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: callers pass a successful, uniquely owned Win32 handle.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: unnamed manual-reset event, no borrowed security attributes.
    Ok(owned(unsafe { CreateEventW(None, true, false, None)? }))
}

struct LocalAllocation(HLOCAL);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: these allocations are returned by SID/SDDL conversion APIs.
        unsafe {
            let _ = LocalFree(Some(self.0));
        }
    }
}

fn user_sid(process: HANDLE) -> io::Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: process is a live handle; token is a writable output.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
    }
    let token = owned(token);
    let mut size = 0;
    // SAFETY: null buffer requests the required size only.
    unsafe {
        let _ = GetTokenInformation(raw(&token), TokenUser, None, 0, &mut size);
    }
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    // usize storage gives TOKEN_USER and its SID the required alignment.
    let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: aligned storage has at least size bytes and lives through SID conversion.
    unsafe {
        GetTokenInformation(
            raw(&token),
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut sid = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
        let _allocation = LocalAllocation(HLOCAL(sid.0.cast()));
        sid.to_string().map_err(io::Error::other)
    }
}

fn create_pipe(name: &PipeName) -> io::Result<OwnedHandle> {
    // SAFETY: GetCurrentProcess returns a valid pseudo-handle; it is not closed.
    let sid = user_sid(unsafe { GetCurrentProcess() })?;
    let sddl = wide(&format!("D:P(A;;GA;;;{sid})"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: terminated SDDL and valid output; allocation is retained through pipe creation.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
    }
    let _allocation = LocalAllocation(HLOCAL(descriptor.0));
    let security = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let name = wide(&name.0);
    // SAFETY: name and security descriptor remain live for this call; success transfers ownership.
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64,
            64,
            0,
            Some(&security),
        )
    };
    if pipe.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(owned(pipe))
}

fn milliseconds(duration: Duration) -> u32 {
    duration.as_millis().clamp(1, u128::from(INFINITE - 1)) as u32
}

/// On every path, outstanding I/O is completed before the caller reuses its buffers.
///
/// # Safety
/// The pipe, event, raw OVERLAPPED and I/O buffer must remain valid until this returns.
/// Windows may write the OVERLAPPED and read buffer; neither may have live Rust references.
unsafe fn complete(
    pipe: HANDLE,
    started: windows::core::Result<()>,
    overlapped: *mut OVERLAPPED,
    event: HANDLE,
    stop: Option<HANDLE>,
    timeout: u32,
) -> io::Result<u32> {
    if let Err(e) = started {
        if e.code() != ERROR_IO_PENDING.to_hresult() {
            return Err(e.into());
        }
        let handles = [stop.unwrap_or(event), event];
        let handles = if stop.is_some() {
            &handles[..]
        } else {
            &handles[1..]
        };
        // SAFETY: all handles and the OVERLAPPED storage live until completion below.
        let wait = unsafe { WaitForMultipleObjects(handles, false, timeout) };
        let completed = WAIT_OBJECT_0.0 + u32::from(stop.is_some());
        if wait.0 != completed {
            let error = if wait == WAIT_TIMEOUT {
                io::Error::from(io::ErrorKind::TimedOut)
            } else if stop.is_some() && wait == WAIT_OBJECT_0 {
                io::Error::from(io::ErrorKind::Interrupted)
            } else {
                io::Error::last_os_error()
            };
            // SAFETY: caller keeps storage live and unborrowed; cancel then wait before reuse/drop.
            unsafe {
                let _ = CancelIoEx(pipe, Some(overlapped));
                let mut transferred = 0;
                let _ = GetOverlappedResult(pipe, overlapped, &mut transferred, true);
            }
            return Err(error);
        }
    }
    let mut transferred = 0;
    // SAFETY: the operation completed synchronously or its event has been signaled.
    unsafe {
        GetOverlappedResult(pipe, overlapped, &mut transferred, false)?;
    }
    Ok(transferred)
}

fn activate(name: &PipeName, timeout: Duration) -> io::Result<bool> {
    // SAFETY: the pseudo-handle always refers to our process and is not closed.
    let our_sid = user_sid(unsafe { GetCurrentProcess() })?;
    activate_for_user(name, timeout, &our_sid)
}

fn activate_for_user(name: &PipeName, timeout: Duration, our_sid: &str) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    let name = wide(&name.0);
    // SAFETY: terminated pipe name, bounded wait.
    if !unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), milliseconds(timeout)) }.as_bool() {
        return Ok(false);
    }
    // SAFETY: terminated name, no inherited security; the opened handle is owned below.
    let pipe = owned(unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )?
    });
    let mut pid = 0;
    // SAFETY: pipe is connected; pid is a writable output and process handles remain owned.
    let same_user = unsafe {
        GetNamedPipeServerProcessId(raw(&pipe), &mut pid)?;
        let process = owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        user_sid(raw(&process))? == our_sid
    };
    if !same_user {
        return Ok(false);
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Ok(false);
    }
    // SAFETY: the pipe server's process was verified to belong to our user above.
    unsafe {
        let _ = AllowSetForegroundWindow(pid);
    }
    let event = event()?;
    let overlapped = Box::new(UnsafeCell::new(OVERLAPPED {
        hEvent: raw(&event),
        ..Default::default()
    }));
    // SAFETY: Windows only reads static ACTIVATE; the heap OVERLAPPED is accessed only
    // through its raw pointer until complete has completed or cancelled and drained the write.
    unsafe {
        let started = WriteFile(raw(&pipe), Some(ACTIVATE), None, Some(overlapped.get()));
        Ok(complete(
            raw(&pipe),
            started,
            overlapped.get(),
            raw(&event),
            None,
            milliseconds(remaining),
        )? == ACTIVATE.len() as u32)
    }
}

fn stopped(stop: HANDLE) -> bool {
    // SAFETY: stop is a live manual-reset event owned by the server.
    unsafe { WaitForSingleObject(stop, 0) == WAIT_OBJECT_0 }
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
enum ServerEvent {
    Connecting,
    Connected,
    ReadPending,
    Chunk(usize),
    Disconnected,
}

fn serve_loop(
    pipe: &OwnedHandle,
    stop: &OwnedHandle,
    event: &OwnedHandle,
    on_activate: impl Fn(),
    #[cfg(test)] observed: Option<std::sync::mpsc::Sender<ServerEvent>>,
) -> io::Result<()> {
    // The windows wrapper borrows a slice; overlapped reads need an unborrowed raw buffer.
    windows::core::link!("kernel32.dll" "system" fn ReadFile(
        hfile: HANDLE, lpbuffer: *mut u8, nnumberofbytestoread: u32,
        lpnumberofbytesread: *mut u32, lpoverlapped: *mut OVERLAPPED,
    ) -> windows::core::BOOL);
    #[cfg(test)]
    let notify = |state| {
        if let Some(tx) = &observed {
            let _ = tx.send(state);
        }
    };
    while !stopped(raw(stop)) {
        // SAFETY: previous operations are complete before the event is reused.
        unsafe {
            ResetEvent(raw(event))?;
        }
        let overlapped = Box::new(UnsafeCell::new(OVERLAPPED {
            hEvent: raw(event),
            ..Default::default()
        }));
        // SAFETY: the heap OVERLAPPED stays live, accessed only through raw pointers
        // until complete drains the connect; already-connected errors have no pending I/O.
        let connect = unsafe { ConnectNamedPipe(raw(pipe), Some(overlapped.get())) };
        #[cfg(test)]
        notify(ServerEvent::Connecting);
        let already_connected = connect.as_ref().is_err_and(|e| {
            e.code() == ERROR_PIPE_CONNECTED.to_hresult() || e.code() == ERROR_NO_DATA.to_hresult()
        });
        // ERROR_NO_DATA can still have a buffered command from an already-closed client.
        if !already_connected
            // SAFETY: pipe/event and unborrowed heap OVERLAPPED remain live through the drain.
            && let Err(e) = unsafe {
                complete(raw(pipe), connect, overlapped.get(), raw(event), Some(raw(stop)), INFINITE)
            }
        {
            if stopped(raw(stop)) {
                break;
            }
            return Err(e);
        }
        #[cfg(test)]
        notify(ServerEvent::Connected);
        let deadline = Instant::now() + READ_TIMEOUT;
        let bytes = Box::new(UnsafeCell::new([0u8; 16]));
        let mut len = 0;
        while !stopped(raw(stop)) && Instant::now() < deadline {
            // SAFETY: no I/O remains pending when we reset the event and OVERLAPPED.
            unsafe {
                ResetEvent(raw(event))?;
            }
            let overlapped = Box::new(UnsafeCell::new(OVERLAPPED {
                hEvent: raw(event),
                ..Default::default()
            }));
            // SAFETY: len is within the 16-byte allocation. Both heap allocations stay
            // live and unborrowed until complete finishes or cancels and drains the read.
            let read = unsafe {
                ReadFile(
                    raw(pipe),
                    bytes.get().cast::<u8>().add(len),
                    (16 - len) as u32,
                    std::ptr::null_mut(),
                    overlapped.get(),
                )
                .ok()
            };
            #[cfg(test)]
            if read
                .as_ref()
                .is_err_and(|e| e.code() == ERROR_IO_PENDING.to_hresult())
            {
                notify(ServerEvent::ReadPending);
            }
            // SAFETY: pipe/event and unborrowed heap allocations remain live through the drain.
            let result = unsafe {
                complete(
                    raw(pipe),
                    read,
                    overlapped.get(),
                    raw(event),
                    Some(raw(stop)),
                    milliseconds(deadline.saturating_duration_since(Instant::now())),
                )
            };
            let Ok(count) = result else {
                break;
            };
            if count == 0 {
                break;
            }
            len += count as usize;
            #[cfg(test)]
            notify(ServerEvent::Chunk(len));
            // SAFETY: the read is complete and len counts initialized bytes within the allocation.
            let received = unsafe { std::slice::from_raw_parts(bytes.get().cast::<u8>(), len) };
            if Instant::now() >= deadline || !ACTIVATE.starts_with(received) {
                break;
            }
            if len == ACTIVATE.len() {
                if !stopped(raw(stop)) {
                    on_activate();
                }
                break;
            }
        }
        // SAFETY: all pending reads have completed or were cancelled and drained.
        unsafe {
            let _ = DisconnectNamedPipe(raw(pipe));
        }
        #[cfg(test)]
        notify(ServerEvent::Disconnected);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver};

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, PipeName) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("instance.lock");
        let pipe = PipeName(format!(
            r"\\.\pipe\ytm-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        (dir, path, pipe)
    }

    fn fast() -> Timeouts {
        Timeouts {
            connect: Duration::from_millis(200),
            wait_for_exit: Duration::from_secs(3),
        }
    }

    #[test]
    fn uncontended_lock_and_release_allow_a_new_primary() {
        let (_dir, path, pipe) = fixture();
        let first = acquire(&path, &pipe, fast()).unwrap();
        assert_eq!(startup_decision(&Ok(first)), Decision::Run);
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::Primary(_))
        ));
    }

    #[test]
    fn startup_errors_fail_closed() {
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::NotFound,
            io::ErrorKind::Other,
        ] {
            assert_eq!(startup_decision(&Err(kind.into())), Decision::FailClosed);
        }
    }

    #[test]
    fn activation_and_timeout_exit_without_starting_services() {
        assert_eq!(
            startup_decision(&Ok(Instance::AlreadyRunning)),
            Decision::Exit
        );
        assert_eq!(startup_decision(&Ok(Instance::TimedOut)), Decision::Exit);
    }

    fn primary(path: &Path, pipe: &PipeName) -> PrimaryGuard {
        let Instance::Primary(guard) = acquire(path, pipe, fast()).unwrap() else {
            panic!("expected primary");
        };
        guard
    }

    fn serve(guard: &mut PrimaryGuard) -> (Receiver<()>, Receiver<ServerEvent>) {
        let (activated, activations) = mpsc::channel();
        let (observed, events) = mpsc::channel();
        guard
            .serve_inner(
                move || {
                    let _ = activated.send(());
                },
                Some(observed),
            )
            .unwrap();
        expect_event(&events, ServerEvent::Connecting);
        (activations, events)
    }

    fn expect_event(events: &Receiver<ServerEvent>, wanted: ServerEvent) {
        loop {
            if events.recv_timeout(Duration::from_secs(5)).unwrap() == wanted {
                return;
            }
        }
    }

    fn client(pipe: &PipeName) -> File {
        let name = wide(&pipe.0);
        // SAFETY: synthetic, unique test pipe name; returned synchronous handle belongs to File.
        unsafe {
            assert!(WaitNamedPipeW(PCWSTR(name.as_ptr()), 3000).as_bool());
            let handle = CreateFileW(
                PCWSTR(name.as_ptr()),
                GENERIC_WRITE.0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
            .unwrap();
            File::from_raw_handle(handle.0)
        }
    }

    fn stop_and_join(mut guard: PrimaryGuard) {
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || {
            guard.stop_serving();
            guard.stop_serving();
            tx.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("server must unblock without a client write");
        thread.join().unwrap();
    }

    #[test]
    fn second_acquire_activates_the_primary() {
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, _) = serve(&mut guard);
        let second = thread::spawn(move || acquire(&path, &pipe, fast()).unwrap())
            .join()
            .unwrap();
        assert!(matches!(second, Instance::AlreadyRunning));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn delayed_listener_startup_still_delivers_activation() {
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (tx, retries) = mpsc::channel();
        let waiter = thread::spawn(move || {
            acquire_inner(&path, &pipe, fast(), || {
                let _ = tx.send(());
            })
            .unwrap()
        });
        retries.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        // Delay availability, not ordering: each notification proves another actual lock retry.
        while start.elapsed() < Duration::from_millis(500) {
            retries.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let (activated, _) = serve(&mut guard);
        assert!(matches!(waiter.join().unwrap(), Instance::AlreadyRunning));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn shutdown_waiter_takes_lock_and_a_third_contender_only_activates() {
        let (_dir, path, pipe) = fixture();
        let mut first = primary(&path, &pipe);
        first.serve(|| {}).unwrap();
        first.stop_serving();
        let (entered, waiting) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let waiter_path = path.clone();
        let waiter_pipe = pipe.clone();
        let waiter = thread::spawn(move || {
            let mut first_retry = true;
            acquire_inner(&waiter_path, &waiter_pipe, fast(), || {
                if first_retry {
                    first_retry = false;
                    entered.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(5)).unwrap();
                }
            })
            .unwrap()
        });
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&path)
                .unwrap_err()
                .raw_os_error(),
            Some(32)
        );
        drop(first);
        release.send(()).unwrap();
        let Instance::Primary(mut replacement) = waiter.join().unwrap() else {
            panic!("waiter must acquire released lock");
        };
        let (activated, _) = serve(&mut replacement);
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::AlreadyRunning)
        ));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn timeout_keeps_the_primary_lock_and_bad_paths_fail_closed() {
        let (dir, path, pipe) = fixture();
        let _guard = primary(&path, &pipe);
        assert!(matches!(
            acquire(
                &path,
                &pipe,
                Timeouts {
                    wait_for_exit: Duration::ZERO,
                    ..fast()
                }
            ),
            Ok(Instance::TimedOut)
        ));
        for path in [
            dir.path().to_owned(),
            dir.path().join("missing/instance.lock"),
        ] {
            let result = acquire(&path, &pipe, fast());
            assert_eq!(startup_decision(&result), Decision::FailClosed);
            assert_ne!(result.err().unwrap().raw_os_error(), Some(32));
        }
    }

    #[test]
    fn silent_client_expires_and_server_accepts_the_next_activation() {
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, events) = serve(&mut guard);
        let _silent = client(&pipe);
        expect_event(&events, ServerEvent::ReadPending);
        expect_event(&events, ServerEvent::Disconnected);
        assert!(activated.try_recv().is_err());
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::AlreadyRunning)
        ));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
        stop_and_join(guard);
    }

    #[test]
    fn fragmented_activation_is_accepted_after_the_complete_command_only() {
        use std::io::Write;
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, events) = serve(&mut guard);
        let mut client = client(&pipe);
        client.write_all(b"act").unwrap();
        expect_event(&events, ServerEvent::Chunk(3));
        expect_event(&events, ServerEvent::ReadPending);
        assert!(activated.try_recv().is_err());
        client.write_all(b"ivate\n").unwrap();
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
        expect_event(&events, ServerEvent::Disconnected);
        assert!(activated.try_recv().is_err());
    }

    #[test]
    fn a_fragment_arriving_after_the_read_deadline_is_ignored() {
        use std::io::Write;
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, events) = serve(&mut guard);
        let mut late = client(&pipe);
        late.write_all(b"act").unwrap();
        expect_event(&events, ServerEvent::Chunk(3));
        expect_event(&events, ServerEvent::Disconnected);
        assert!(late.write_all(b"ivate\n").is_err());
        assert!(activated.try_recv().is_err());
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::AlreadyRunning)
        ));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn invalid_bytes_are_ignored_and_the_server_keeps_serving() {
        use std::io::Write;
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, events) = serve(&mut guard);
        for invalid in [
            b"hello".as_slice(),
            b"\xff\xfe\n",
            b"activate\nextra",
            b"ACTIVATE\n",
        ] {
            expect_next_client(&events, &pipe, invalid);
            assert!(activated.try_recv().is_err());
        }
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::AlreadyRunning)
        ));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();

        fn expect_next_client(events: &Receiver<ServerEvent>, pipe: &PipeName, bytes: &[u8]) {
            client(pipe).write_all(bytes).unwrap();
            expect_event(events, ServerEvent::Disconnected);
            expect_event(events, ServerEvent::Connecting);
        }
    }

    #[test]
    fn stop_before_any_client_cancels_the_pending_connect() {
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let _ = serve(&mut guard);
        stop_and_join(guard);
        let _replacement = primary(&path, &pipe);
    }

    #[test]
    fn stop_during_a_read_cancels_without_waiting_for_the_client() {
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, events) = serve(&mut guard);
        let _silent = client(&pipe);
        expect_event(&events, ServerEvent::ReadPending);
        stop_and_join(guard);
        assert!(activated.try_recv().is_err());
    }

    #[test]
    fn repeated_stop_during_connect_and_read_drains_before_reuse() {
        let (_dir, path, pipe) = fixture();
        for _ in 0..50 {
            let mut guard = primary(&path, &pipe);
            let _ = serve(&mut guard);
            stop_and_join(guard);

            let mut guard = primary(&path, &pipe);
            let (activated, events) = serve(&mut guard);
            let silent = client(&pipe);
            expect_event(&events, ServerEvent::ReadPending);
            stop_and_join(guard);
            assert!(activated.try_recv().is_err());
            drop(silent);
        }
        let mut replacement = primary(&path, &pipe);
        let (activated, _) = serve(&mut replacement);
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::AlreadyRunning)
        ));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn squatted_pipe_cannot_replace_data_directory_exclusivity() {
        let (_dir, path, pipe) = fixture();
        let _squatter = create_pipe(&pipe).unwrap();
        let mut guard = primary(&path, &pipe);
        assert!(
            guard
                .serve(|| panic!("squatted pipe must not serve"))
                .is_err()
        );
        assert!(matches!(
            acquire(
                &path,
                &pipe,
                Timeouts {
                    wait_for_exit: Duration::ZERO,
                    ..fast()
                }
            ),
            Ok(Instance::TimedOut)
        ));
        drop(guard);
        let _replacement = primary(&path, &pipe);
    }

    #[test]
    fn pipe_names_separate_data_directories_and_sessions_and_fold_case() {
        let dir = tempfile::tempdir().unwrap();
        let profile_one = ytm_core::paths::AppPaths::under(&dir.path().join("one"));
        let profile_two = ytm_core::paths::AppPaths::under(&dir.path().join("two"));
        let live = ytm_core::paths::AppPaths::from_env().unwrap();
        let profile_identity = PipeName::for_data_dir(&profile_one.data_dir).unwrap().0;
        assert_ne!(
            profile_identity,
            PipeName::for_data_dir(&profile_two.data_dir).unwrap().0
        );
        assert_ne!(
            profile_identity,
            PipeName::for_data_dir(&live.data_dir).unwrap().0
        );
        let one = PipeName::in_session(Path::new(r"C:\Fake\data"), 1);
        let case = PipeName::in_session(Path::new(r"c:\fake\DATA"), 1);
        assert_eq!(one.0, case.0);
        assert_ne!(one.0, PipeName::in_session(Path::new(r"C:\Fake\data"), 2).0);
        assert_ne!(
            one.0,
            PipeName::in_session(Path::new(r"C:\Fake\other"), 1).0
        );
        let suffix = one.0.strip_prefix(r"\\.\pipe\ytm-revamped-").unwrap();
        assert_eq!(suffix.split('-').next().unwrap().len(), 16);
        assert_eq!(Timeouts::default().wait_for_exit, Duration::from_secs(90));
    }

    #[test]
    fn different_server_user_is_rejected_without_writing_activation() {
        let (_dir, path, pipe) = fixture();
        let mut guard = primary(&path, &pipe);
        let (activated, events) = serve(&mut guard);
        assert!(!activate_for_user(&pipe, Duration::from_secs(3), "S-1-5-21-0-0-0-1234").unwrap());
        expect_event(&events, ServerEvent::Disconnected);
        assert!(activated.try_recv().is_err());
        assert!(matches!(
            acquire(&path, &pipe, fast()),
            Ok(Instance::AlreadyRunning)
        ));
        activated.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn actual_pipe_dacl_is_protected_and_grants_only_the_current_user() {
        use windows::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSidToSidW,
            GetSecurityInfo, SE_KERNEL_OBJECT,
        };
        use windows::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce, PSID,
        };
        use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
        let (_dir, _path, name) = fixture();
        let pipe = create_pipe(&name).unwrap();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: the owned test pipe is live and all output pointers are writable.
        unsafe {
            GetSecurityInfo(
                raw(&pipe),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&mut dacl),
                None,
                Some(&mut descriptor),
            )
            .ok()
            .unwrap();
            let _descriptor = LocalAllocation(HLOCAL(descriptor.0));
            let mut text = PWSTR::null();
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                None,
            )
            .unwrap();
            let _text = LocalAllocation(HLOCAL(text.0.cast()));
            let sddl = text.to_string().unwrap();
            let sid = user_sid(GetCurrentProcess()).unwrap();
            assert!(sddl.starts_with("D:P(A;;"), "SDDL: {sddl}");
            assert!(!dacl.is_null(), "SDDL: {sddl}");
            assert_eq!((*dacl).AceCount, 1, "SDDL: {sddl}");
            let mut ace = std::ptr::null_mut();
            GetAce(dacl, 0, &mut ace).unwrap();
            // The checked SDDL identifies one non-inheriting ACCESS_ALLOWED_ACE.
            let ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!(ace.Mask, FILE_ALL_ACCESS.0, "SDDL: {sddl}");
            let mut expected_sid = PSID::default();
            ConvertStringSidToSidW(PCWSTR(wide(&sid).as_ptr()), &mut expected_sid).unwrap();
            let _sid = LocalAllocation(HLOCAL(expected_sid.0));
            let actual_sid = PSID((&raw const ace.SidStart).cast_mut().cast());
            assert!(EqualSid(actual_sid, expected_sid).is_ok(), "SDDL: {sddl}");
        }
    }

    #[test]
    fn clients_connecting_before_connect_named_pipe_are_handled() {
        use std::io::Write;
        for (close_before_connect, send_command) in [(false, true), (true, true), (true, false)] {
            let (_dir, _path, name) = fixture();
            let pipe = create_pipe(&name).unwrap();
            let mut early = client(&name);
            if send_command {
                early.write_all(ACTIVATE).unwrap();
            }
            let _early = if close_before_connect {
                drop(early);
                None
            } else {
                Some(early)
            };
            let stop = Arc::new(event().unwrap());
            let worker_stop = stop.clone();
            let (activated, activations) = mpsc::channel();
            let (observed, events) = mpsc::channel();
            let worker = thread::spawn(move || {
                let event = event().unwrap();
                serve_loop(
                    &pipe,
                    &worker_stop,
                    &event,
                    || {
                        let _ = activated.send(());
                    },
                    Some(observed),
                )
                .unwrap();
            });
            if !send_command {
                expect_event(&events, ServerEvent::Disconnected);
                assert!(activations.try_recv().is_err());
                expect_event(&events, ServerEvent::Connecting);
                assert!(activate(&name, Duration::from_secs(3)).unwrap());
            }
            let received = activations.recv_timeout(Duration::from_secs(5));
            // SAFETY: stop remains owned until the server joins.
            unsafe {
                SetEvent(raw(&stop)).unwrap();
            }
            worker.join().unwrap();
            assert!(
                received.is_ok(),
                "{received:?}; events: {:?}",
                events.try_iter().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn process_exit_releases_the_lock_without_running_drop() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let (_dir, path, pipe) = fixture();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "single_instance::tests::lock_holder_child",
                "--ignored",
                "--nocapture",
            ])
            .env("YTM_TEST_INSTANCE_LOCK", &path)
            .env("YTM_TEST_INSTANCE_PIPE", &pipe.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let (ready, rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if line.unwrap() == "lock-held" {
                    ready.send(()).unwrap();
                    break;
                }
            }
        });
        let ready_result = rx.recv_timeout(Duration::from_secs(60));
        let contender = acquire(
            &path,
            &pipe,
            Timeouts {
                wait_for_exit: Duration::ZERO,
                ..fast()
            },
        );
        child.kill().unwrap();
        child.wait().unwrap();
        reader.join().unwrap();
        ready_result.unwrap();
        assert!(matches!(contender, Ok(Instance::TimedOut)));
        let _replacement = primary(&path, &pipe);
    }

    #[test]
    #[ignore = "helper process invoked only by process_exit_releases_the_lock_without_running_drop"]
    fn lock_holder_child() {
        use std::io::{Read, Write};
        let Some(path) = std::env::var_os("YTM_TEST_INSTANCE_LOCK") else {
            return;
        };
        let pipe = PipeName(std::env::var("YTM_TEST_INSTANCE_PIPE").unwrap());
        let _guard = primary(Path::new(&path), &pipe);
        println!("lock-held");
        std::io::stdout().flush().unwrap();
        let _ = std::io::stdin().read(&mut [0u8; 1]);
    }
}
