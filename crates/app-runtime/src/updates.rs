//! Self-update from the latest GitHub release (docs/release.md "Updates").
//!
//! The manifest (`latest.json`) is unsigned and untrusted: it is size-capped, strictly typed and
//! may only point at GitHub. The installer it names must carry a minisign (Ed25519) signature by
//! the key in `updates/public_key.txt`, whose trusted comment names the manifest's version, and
//! is verified in memory before it is written to disk as an .exe. Nothing is installed without
//! the user confirming the displayed version in Settings.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use tokio::sync::{mpsc, watch};
use url::Url;

pub const MANIFEST_URL: &str =
    "https://github.com/Alxtoo/sillon/releases/latest/download/latest.json";
pub const RELEASES_URL: &str = "https://github.com/Alxtoo/sillon/releases/latest";
const ALLOWED_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
pub const MAX_MANIFEST: usize = 64 * 1024;
pub const MAX_INSTALLER: usize = 128 * 1024 * 1024;
const MAX_SIGNATURE: usize = 16 * 1024;
const MAX_REDIRECTS: usize = 5;
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const FIRST_CHECK: Duration = Duration::from_secs(15);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// Inno Setup flags for a silent per-user install or upgrade. `/RELAUNCH` is ours (packaging/installer.iss):
/// Setup waits for this app to exit, then starts the new version.
pub const INSTALLER_ARGS: [&str; 4] = ["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/RELAUNCH"];
pub const PUBLIC_KEY_TEXT: &str = include_str!("updates/public_key.txt");
pub const KEY_PLACEHOLDER: &str = "REPLACE-WITH-UPDATE-PUBLIC-KEY";
/// Must match `packaging/installer.iss` AppId.
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{F46CB38E-1E8B-4620-8BE5-406373F4FF44}_is1";
/// Must match `packaging/installer.iss` AppExe.
pub const APP_EXE: &str = "ytm-revamped-gpui.exe";
/// Each install attempt gets a fresh `updates\attempt-<random>` folder; old ones go on start.
const ATTEMPT_PREFIX: &str = "attempt-";
const SETUP_EXE: &str = "sillon-update-setup.exe";
const SETUP_LOG: &str = "sillon-update-setup.log";
/// The version, with a second line "windows" for a handoff from a portable copy.
const HANDOFF_MARKER: &str = "pending-update.txt";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Offline,
    NoRelease,
    Server(u16),
    Redirect,
    Manifest(&'static str),
    TooLarge,
    Signature,
    NoKey,
    Changed,
    Registration,
    AlreadyInstalled,
    Profile,
    OtherInstance,
    Io(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline => write!(
                f,
                "Couldn't reach GitHub. Check your connection and try again."
            ),
            Self::NoRelease => write!(f, "No update has been published yet."),
            Self::Server(code) => write!(f, "GitHub answered with HTTP {code}. Try again later."),
            Self::Redirect => write!(f, "The update download left GitHub, so it was stopped."),
            Self::Manifest(why) => write!(f, "The update information is invalid: {why}."),
            Self::TooLarge => write!(f, "The update is larger than expected, so it was stopped."),
            Self::Signature => write!(
                f,
                "The downloaded update failed its signature check and was discarded."
            ),
            Self::NoKey => write!(
                f,
                "This build cannot verify updates. Download the new version from Releases."
            ),
            Self::Changed => write!(
                f,
                "The available update changed. Check again before installing."
            ),
            Self::Registration => write!(
                f,
                "Could not verify the Windows installation. Check it before installing from Releases."
            ),
            Self::AlreadyInstalled => write!(
                f,
                "The same or a newer version of Sillon is already installed on Windows."
            ),
            Self::Profile => write!(
                f,
                "Updates install only from the default profile. Restart Sillon without --profile, or download the new version from Releases."
            ),
            Self::OtherInstance => write!(
                f,
                "Close the other Sillon window first, then install the update."
            ),
            Self::Io(why) => write!(f, "Could not save or start the update: {why}"),
        }
    }
}

/// `latest.json`. Unknown fields are ignored so later releases can add some.
#[derive(Deserialize)]
struct RawManifest {
    version: String,
    url: String,
    signature: String,
    #[serde(default)]
    notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    pub url: Url,
    /// The installer's minisign signature file (`.minisig`) text.
    pub signature: String,
    pub notes: String,
}

/// https on port 443, no credentials, GitHub release hosts only.
pub fn allowed_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| ALLOWED_HOSTS.contains(&host))
}

/// `previous` counts the URLs already requested, the first one included.
pub fn redirect_allowed(previous: usize, next: &Url) -> bool {
    previous <= MAX_REDIRECTS && allowed_url(next)
}

/// `Ok(None)`: the release is not newer than `current`.
pub fn parse_manifest(bytes: &[u8], current: &Version) -> Result<Option<Manifest>, Error> {
    parse_release(bytes, current, false)
}

fn parse_release(
    bytes: &[u8],
    current: &Version,
    include_current: bool,
) -> Result<Option<Manifest>, Error> {
    if bytes.len() > MAX_MANIFEST {
        return Err(Error::Manifest("it is too large"));
    }
    // serde would also read a positional array into the struct.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(Error::Manifest("it is not a JSON object"));
    }
    let raw: RawManifest = serde_json::from_slice(bytes)
        .map_err(|_| Error::Manifest("it is not the expected JSON"))?;
    let version =
        Version::parse(&raw.version).map_err(|_| Error::Manifest("the version is not semver"))?;
    let url = Url::parse(&raw.url).map_err(|_| Error::Manifest("the download URL is malformed"))?;
    if !allowed_url(&url) {
        return Err(Error::Manifest("the download is not on GitHub"));
    }
    if raw.signature.len() > MAX_SIGNATURE || Signature::decode(&raw.signature).is_err() {
        return Err(Error::Manifest("the signature is malformed"));
    }
    // Precedence ignores build metadata: 0.1.2+repack is not an update to 0.1.2.
    let order = version.cmp_precedence(current);
    Ok(
        (order.is_gt() || (include_current && order.is_eq())).then_some(Manifest {
            version,
            url,
            signature: raw.signature,
            notes: raw.notes,
        }),
    )
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the package version is semver")
}

/// The signed trusted comment binds a signature to one version, so an older signed installer
/// cannot be offered again under a newer manifest version.
pub fn trusted_comment(version: &Version) -> String {
    format!("sillon-update {version}")
}

/// The key line of a minisign `.pub` text: the last line that is not blank, a `#` comment or the
/// untrusted comment. tools/package.ps1 looks for the same line in the built app.
pub fn public_key_line(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("untrusted comment:"))
}

/// Accepts the whole minisign `.pub` file (or only its key line); `#` lines are comments.
/// Only Ed25519 keys: algorithm id `Ed` (0x45 0x64), so the 42-byte base64 starts "RW" followed
/// by one of Q R S T. minisign-verify alone would also accept SLH-DSA ("SL") and "ED" ids.
pub fn public_key(text: &str) -> Result<PublicKey, Error> {
    let line = public_key_line(text).ok_or(Error::NoKey)?;
    if line == KEY_PLACEHOLDER
        || !line.starts_with("RW")
        || !line[2..].starts_with(['Q', 'R', 'S', 'T'])
    {
        return Err(Error::NoKey);
    }
    PublicKey::from_base64(line).map_err(|_| Error::NoKey)
}

pub fn verify(
    key: &PublicKey,
    data: &[u8],
    signature: &str,
    version: &Version,
) -> Result<(), Error> {
    let signature = Signature::decode(signature).map_err(|_| Error::Signature)?;
    if signature.trusted_comment() != trusted_comment(version) {
        return Err(Error::Signature);
    }
    key.verify(data, &signature, false)
        .map_err(|_| Error::Signature)
}

pub fn push_capped(buffer: &mut Vec<u8>, chunk: &[u8], cap: usize) -> Result<(), Error> {
    if buffer.len().saturating_add(chunk.len()) > cap {
        return Err(Error::TooLarge);
    }
    buffer.extend_from_slice(chunk);
    Ok(())
}

/// The update to install must still be the one the user confirmed.
pub fn confirmed<'a>(
    available: Option<&'a Manifest>,
    version: &str,
) -> Result<&'a Manifest, Error> {
    available
        .filter(|m| m.version.to_string() == version)
        .ok_or(Error::Changed)
}

/// Setup upgrades `<registered folder>\ytm-revamped-gpui.exe`; any other file is a portable copy,
/// however its folder name is spelled.
pub fn installed_here(registered: Option<&Path>, exe: &Path) -> bool {
    registered.is_some_and(|dir| {
        !dir.as_os_str().is_empty() && same_file(&dir.join(APP_EXE), exe) == Some(true)
    })
}

/// The same file (volume serial and file index), not just an equal-looking path.
#[cfg(windows)]
fn same_file(a: &Path, b: &Path) -> Option<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let id = |path: &Path| {
        let file = std::fs::File::open(path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle stays open for the call and `info` is a valid out pointer.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        Some((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    };
    Some(id(a)? == id(b)?)
}

#[cfg(not(windows))]
fn same_file(a: &Path, b: &Path) -> Option<bool> {
    Some(a.canonicalize().ok()? == b.canonicalize().ok()?)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Installation {
    portable: bool,
    registered: Option<Version>,
}

impl Installation {
    fn registered(dir: &Path, display_version: &str, exe: &Path) -> Result<Self, Error> {
        if !dir.is_absolute() {
            return Err(Error::Registration);
        }
        let version = Version::parse(display_version).map_err(|_| Error::Registration)?;
        let portable = !same_file(&dir.join(APP_EXE), exe).ok_or(Error::Registration)?;
        // A renamed executable in the install directory still shares the files Setup replaces.
        if portable
            && dir.canonicalize().map_err(|_| Error::Registration)?
                == exe
                    .parent()
                    .ok_or(Error::Registration)?
                    .canonicalize()
                    .map_err(|_| Error::Registration)?
        {
            return Err(Error::Registration);
        }
        Ok(Self {
            portable,
            registered: Some(version),
        })
    }

    fn check(&self, portable: bool, target: &Version) -> Result<(), Error> {
        if self.portable != portable {
            return Err(Error::Changed);
        }
        if self
            .registered
            .as_ref()
            .is_some_and(|v| !target.cmp_precedence(v).is_gt())
        {
            return Err(Error::AlreadyInstalled);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn installation() -> Result<Installation, Error> {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, RRF_RT_REG_SZ, RegGetValueW, RegOpenKeyExW,
    };
    use windows::core::{HSTRING, Owned};
    let exe = std::env::current_exe().map_err(|_| Error::Registration)?;
    let mut key = HKEY::default();
    // SAFETY: key is a valid out pointer. Only an absent key means a first install.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(UNINSTALL_KEY),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(Installation {
            portable: true,
            registered: None,
        });
    }
    status.ok().map_err(|_| Error::Registration)?;
    // SAFETY: we own the key opened above.
    let key = unsafe { Owned::new(key) };
    let read = |name: &str| {
        let mut buffer = [0u16; 1024];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: the buffer outlives the call and size is its length in bytes.
        unsafe {
            RegGetValueW(
                *key,
                None,
                &HSTRING::from(name),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        }
        .ok()
        .map_err(|_| Error::Registration)?;
        let value = buffer[..size as usize / 2]
            .strip_suffix(&[0])
            .ok_or(Error::Registration)?;
        if !size.is_multiple_of(2) || value.contains(&0) {
            return Err(Error::Registration);
        }
        String::from_utf16(value).map_err(|_| Error::Registration)
    };
    Installation::registered(
        Path::new(&read("Inno Setup: App Path")?),
        &read("DisplayVersion")?,
        &exe,
    )
}

#[cfg(not(windows))]
fn installation() -> Result<Installation, Error> {
    Err(Error::Registration)
}

/// Another process with this file name, besides this one. Every copy of the app holds the mutex
/// Setup waits for (packaging/installer.iss), so a silent Setup would give up without a word.
#[cfg(windows)]
fn running_elsewhere(name: &str) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::K32EnumProcesses;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::PWSTR;
    let mut pids = vec![0u32; 8192];
    let mut used = 0u32;
    // SAFETY: the buffer's byte size is passed with it and `used` is a valid out pointer.
    let listed = unsafe { K32EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut used) };
    if !listed.as_bool() {
        // Setup still waits for the mutex; the next-start notice reports a Setup that gave up.
        return false;
    }
    let own = std::process::id();
    pids[..used as usize / 4]
        .iter()
        .filter(|&&pid| pid != 0 && pid != own)
        .any(|&pid| {
            // SAFETY: plain process query; the handle is closed below.
            let Ok(process) =
                (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
            else {
                return false;
            };
            let mut buffer = [0u16; 1024];
            let mut len = buffer.len() as u32;
            // SAFETY: `len` is the buffer's length in characters.
            let named = unsafe {
                QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    PWSTR(buffer.as_mut_ptr()),
                    &mut len,
                )
            }
            .is_ok();
            // SAFETY: the handle came from OpenProcess above.
            let _ = unsafe { CloseHandle(process) };
            named
                && Path::new(&String::from_utf16_lossy(&buffer[..len as usize]))
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
}

#[cfg(not(windows))]
fn running_elsewhere(_name: &str) -> bool {
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// The check_updates setting; the model persists it.
    Enable(bool),
    CheckNow,
    /// Upgrade this installed copy.
    Install(String),
    /// Install or upgrade the Windows copy from a portable one.
    InstallOnWindows(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    pub enabled: bool,
    pub status: String,
    pub available: Option<String>,
    pub busy: bool,
    pub portable: bool,
    /// The installer is running; the app must quit so Setup can replace it.
    pub restarting: bool,
    /// (serial, text): show each new serial once.
    pub notice: Option<(u64, String)>,
}

fn notify(view: &mut View, text: String) {
    let serial = view.notice.as_ref().map_or(1, |(n, _)| n + 1);
    view.notice = Some((serial, text));
}

pub trait UpdatesPort: Send + Sync {
    fn action(&self, action: Action);
    fn state(&self) -> watch::Receiver<View>;
}

pub struct Updater {
    actions: mpsc::UnboundedSender<Action>,
    state: watch::Receiver<View>,
}

impl UpdatesPort for Updater {
    fn action(&self, action: Action) {
        let _ = self.actions.send(action);
    }
    fn state(&self) -> watch::Receiver<View> {
        self.state.clone()
    }
}

impl Updater {
    /// Spawns on the current Tokio runtime. Installers are saved in `dir`. Setup restarts the app
    /// without arguments, so a `--profile` session (`default_profile` false) never runs it.
    pub fn start(enabled: bool, dir: PathBuf, default_profile: bool) -> Self {
        let (actions, receiver) = mpsc::unbounded_channel();
        let (state, view) = watch::channel(View {
            enabled,
            portable: installation().map_or(true, |i| i.portable),
            ..View::default()
        });
        match client() {
            Ok(client) => {
                let env = Live {
                    client,
                    default_profile,
                };
                tokio::spawn(Task::new(env, state, dir, current_version()).run(receiver));
            }
            Err(error) => tracing::warn!(%error, "update client unavailable"),
        }
        Self {
            actions,
            state: view,
        }
    }
}

/// What the update task needs from outside; tests substitute it.
trait Env: Send + Sync + 'static {
    fn manifest(&self) -> impl Future<Output = Result<Vec<u8>, Error>> + Send;
    fn installer(
        &self,
        url: &Url,
        progress: &mut (dyn FnMut(usize, Option<u64>) + Send),
    ) -> impl Future<Output = Result<Vec<u8>, Error>> + Send;
    fn key(&self) -> Result<PublicKey, Error>;
    fn installation(&self) -> Result<Installation, Error>;
    fn default_profile(&self) -> bool;
    fn other_instance(&self) -> bool;
    fn launch(&self, installer: &Path, log: &Path) -> std::io::Result<()>;
}

struct Live {
    client: reqwest::Client,
    default_profile: bool,
}

impl Env for Live {
    async fn manifest(&self) -> Result<Vec<u8>, Error> {
        match get(
            &self.client,
            MANIFEST_URL,
            CHECK_TIMEOUT,
            MAX_MANIFEST,
            |_, _| {},
        )
        .await
        {
            Err(Error::Server(404)) => Err(Error::NoRelease),
            other => other,
        }
    }
    async fn installer(
        &self,
        url: &Url,
        progress: &mut (dyn FnMut(usize, Option<u64>) + Send),
    ) -> Result<Vec<u8>, Error> {
        get(
            &self.client,
            url.as_str(),
            DOWNLOAD_TIMEOUT,
            MAX_INSTALLER,
            progress,
        )
        .await
    }
    fn key(&self) -> Result<PublicKey, Error> {
        public_key(PUBLIC_KEY_TEXT)
    }
    fn installation(&self) -> Result<Installation, Error> {
        installation()
    }
    fn default_profile(&self) -> bool {
        self.default_profile
    }
    fn other_instance(&self) -> bool {
        running_elsewhere(APP_EXE)
    }
    fn launch(&self, installer: &Path, log: &Path) -> std::io::Result<()> {
        std::process::Command::new(installer)
            .args(INSTALLER_ARGS)
            .arg(format!("/LOG={}", log.display()))
            .spawn()
            .map(drop)
    }
}

struct Task<E> {
    env: E,
    state: watch::Sender<View>,
    dir: PathBuf,
    current: Version,
    next: tokio::time::Instant,
    available: Option<Manifest>,
    notified: Vec<Version>,
    /// Commands that arrived during a request, handled after it.
    pending: VecDeque<Action>,
}

impl<E: Env> Task<E> {
    fn new(env: E, state: watch::Sender<View>, dir: PathBuf, current: Version) -> Self {
        Self {
            env,
            state,
            dir,
            current,
            next: tokio::time::Instant::now() + FIRST_CHECK,
            available: None,
            notified: Vec::new(),
            pending: VecDeque::new(),
        }
    }

    async fn run(mut self, mut actions: mpsc::UnboundedReceiver<Action>) {
        self.resume();
        loop {
            let action = match self.pending.pop_front() {
                Some(action) => action,
                None => {
                    let enabled = self.state.borrow().enabled;
                    tokio::select! {
                        // A queued Enable(false) wins over a timer that is due at the same time.
                        biased;
                        action = actions.recv() => match action {
                            Some(action) => action,
                            None => return,
                        },
                        () = tokio::time::sleep_until(self.next), if enabled => {
                            self.next = tokio::time::Instant::now() + CHECK_EVERY;
                            self.check(&mut actions, true).await;
                            continue;
                        }
                    }
                }
            };
            let (version, portable) = match action {
                Action::Enable(on) => {
                    self.state.send_modify(|v| v.enabled = on);
                    continue;
                }
                Action::CheckNow => {
                    self.check(&mut actions, false).await;
                    continue;
                }
                Action::Install(version) => (version, false),
                Action::InstallOnWindows(version) => (version, true),
            };
            match self.install(&mut actions, &version, portable).await {
                // Setup is replacing this app: take no further commands.
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, "update install failed");
                    self.state.send_modify(|v| {
                        v.busy = false;
                        v.status = error.to_string();
                    });
                }
            }
        }
    }

    /// Removes earlier attempt folders and reports an update that Setup did not finish.
    fn resume(&mut self) {
        use std::io::Read;
        let mut setup_running = false;
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(ATTEMPT_PREFIX)
                {
                    // Windows refuses to delete the exe of a Setup that is still running.
                    setup_running |= std::fs::remove_dir_all(entry.path()).is_err();
                }
            }
        }
        if setup_running {
            // The outcome is not known yet: keep the marker for the next start.
            return;
        }
        let marker = self.dir.join(HANDOFF_MARKER);
        let mut text = String::new();
        let read =
            std::fs::File::open(&marker).and_then(|f| f.take(1024).read_to_string(&mut text));
        if read.is_err() {
            return;
        }
        let _ = std::fs::remove_file(&marker);
        let mut lines = text.lines();
        let target = lines.next().and_then(|l| Version::parse(l).ok());
        let windows = lines.next() == Some("windows");
        let log = self.dir.join(SETUP_LOG).display().to_string();
        if let Some(target) = target
            && if windows {
                // The portable copy's version says nothing about the result of Setup.
                self.env
                    .installation()
                    .ok()
                    .and_then(|i| i.registered)
                    .is_none_or(|v| target.cmp_precedence(&v).is_gt())
            } else {
                target.cmp_precedence(&self.current).is_gt()
            }
        {
            let text = format!("The update to Sillon {target} did not complete; see {log}");
            tracing::warn!(%target, %log, "update did not complete");
            self.state.send_modify(|v| {
                v.status = text.clone();
                notify(v, text);
            });
        }
    }

    async fn check(&mut self, actions: &mut mpsc::UnboundedReceiver<Action>, automatic: bool) {
        self.state.send_modify(|v| {
            v.busy = true;
            v.status = "Checking for updates…".into();
        });
        let fetched = request(
            &self.state,
            &mut self.pending,
            actions,
            automatic,
            self.env.manifest(),
        )
        .await;
        let Some(fetched) = fetched else {
            // Automatic checks were turned off while this one ran: drop it.
            self.state.send_modify(|v| {
                v.busy = false;
                v.status.clear();
            });
            return;
        };
        // Startup may have guessed portable. Classify and validate the offer from one read.
        let installation = self.env.installation();
        let was_portable = self.state.borrow().portable;
        let portable = installation.as_ref().map_or(was_portable, |i| i.portable);
        let previous = self.available.take().filter(|_| portable == was_portable);
        let result = fetched.and_then(|bytes| parse_release(&bytes, &self.current, portable));
        let mut notice = None;
        let status = match result {
            // A timer may refresh a manual same-version offer, but never create or replace it.
            Ok(Some(manifest))
                if !automatic
                    || manifest.version.cmp_precedence(&self.current).is_gt()
                    || previous.as_ref() == Some(&manifest) =>
            {
                let text = format!("Sillon {} is available", manifest.version);
                if manifest.version.cmp_precedence(&self.current).is_gt()
                    && !self.notified.contains(&manifest.version)
                {
                    self.notified.push(manifest.version.clone());
                    notice = Some(text.clone());
                }
                // A portable ZIP update may still be useful even when Setup is unavailable.
                let target = match installation {
                    Ok(i) if portable => self.check_target(&i, portable, &manifest.version),
                    Ok(_) => Ok(()),
                    Err(error) => Err(error),
                };
                if let Err(error) = target {
                    error.to_string()
                } else {
                    self.available = Some(manifest);
                    format!("{text}.")
                }
            }
            Ok(_) => "Sillon is up to date.".into(),
            Err(error) => {
                tracing::info!(%error, "update check failed");
                error.to_string()
            }
        };
        let available = self.available.as_ref().map(|m| m.version.to_string());
        self.state.send_modify(|v| {
            v.busy = false;
            v.status = status;
            v.portable = portable;
            v.available = available;
            if let Some(text) = notice {
                notify(v, text);
            }
        });
    }

    fn check_target(
        &self,
        installation: &Installation,
        portable: bool,
        target: &Version,
    ) -> Result<(), Error> {
        if !self.env.default_profile() {
            return Err(Error::Profile);
        }
        installation.check(portable, target)
    }

    fn may_install(&self, portable: bool, target: &Version) -> Result<(), Error> {
        self.check_target(&self.env.installation()?, portable, target)?;
        if self.env.other_instance() {
            return Err(Error::OtherInstance);
        }
        Ok(())
    }

    /// `Ok(true)`: Setup is running.
    async fn install(
        &mut self,
        actions: &mut mpsc::UnboundedReceiver<Action>,
        version: &str,
        portable: bool,
    ) -> Result<bool, Error> {
        let manifest = confirmed(self.available.as_ref(), version)?.clone();
        if self.state.borrow().portable != portable {
            return Err(Error::Changed);
        }
        self.may_install(portable, &manifest.version)?;
        let key = self.env.key()?;
        let label = format!("Downloading Sillon {}…", manifest.version);
        self.state.send_modify(|v| {
            v.busy = true;
            v.status = label.clone();
        });
        let state = self.state.clone();
        let mut shown = None;
        let mut progress = move |got: usize, total: Option<u64>| {
            let percent = total
                .filter(|&t| t > 0)
                .map(|t| (got as u64 * 100 / t).min(100));
            if percent != shown {
                shown = percent;
                state.send_modify(|v| v.status = format!("{label} {}%", percent.unwrap_or(0)));
            }
        };
        let download = self.env.installer(&manifest.url, &mut progress);
        let Some(bytes) = request(&self.state, &mut self.pending, actions, false, download).await
        else {
            // The app is closing.
            self.state.send_modify(|v| v.busy = false);
            return Ok(false);
        };
        let bytes = bytes?;
        verify(&key, &bytes, &manifest.signature, &manifest.version)?;
        let io = |error: std::io::Error| Error::Io(error.to_string());
        let (held, installer) = handoff(&self.dir, &bytes).map_err(io)?;
        self.may_install(portable, &manifest.version)?;
        let log = self.dir.join(SETUP_LOG);
        let marker = self.dir.join(HANDOFF_MARKER);
        let marker_text = if portable {
            format!("{}\nwindows", manifest.version)
        } else {
            manifest.version.to_string()
        };
        std::fs::write(&marker, marker_text).map_err(io)?;
        if let Err(error) = self.env.launch(&installer, &log) {
            let _ = std::fs::remove_file(&marker);
            return Err(io(error));
        }
        drop(held);
        tracing::info!(version = %manifest.version, "update installer started");
        self.state.send_modify(|v| {
            v.status = format!("Restarting to install Sillon {}…", manifest.version);
            v.restarting = true;
        });
        Ok(true)
    }
}

/// Runs one network request while still taking commands: Enable applies at once, and turning
/// checks off abandons an automatic check (`None`, as when the app closes). Other commands wait
/// in `pending`.
async fn request<T>(
    state: &watch::Sender<View>,
    pending: &mut VecDeque<Action>,
    actions: &mut mpsc::UnboundedReceiver<Action>,
    automatic: bool,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            action = actions.recv() => match action {
                Some(Action::Enable(on)) => {
                    state.send_modify(|v| v.enabled = on);
                    if automatic && !on {
                        return None;
                    }
                }
                Some(action) => pending.push_back(action),
                None => return None,
            },
            out = &mut work => return Some(out),
        }
    }
}

/// Writes the verified installer into a new, randomly named folder, then reopens it read-only
/// with read sharing only (no writer, rename or delete) and compares it once more. Keep the
/// handle until Setup has started; Windows cannot start an exe that is open for writing, so the
/// writing handle is closed first.
fn handoff(dir: &Path, bytes: &[u8]) -> std::io::Result<(std::fs::File, PathBuf)> {
    use std::io::{Read, Write};
    std::fs::create_dir_all(dir)?;
    let attempt = tempfile::Builder::new()
        .prefix(ATTEMPT_PREFIX)
        .tempdir_in(dir)?
        .keep();
    let path = attempt.join(SETUP_EXE);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(
        &mut options,
        windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0,
    );
    let mut held = options.open(&path)?;
    let mut saved = Vec::with_capacity(bytes.len());
    held.read_to_end(&mut saved)?;
    if saved != bytes {
        return Err(std::io::Error::other("the saved installer changed on disk"));
    }
    Ok((held, path))
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(CHECK_TIMEOUT)
        .user_agent(concat!("Sillon/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if redirect_allowed(attempt.previous().len(), attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("redirect outside the update allowlist")
            }
        }))
        .build()
}

async fn get(
    client: &reqwest::Client,
    url: &str,
    timeout: Duration,
    cap: usize,
    mut progress: impl FnMut(usize, Option<u64>),
) -> Result<Vec<u8>, Error> {
    let net = |error: reqwest::Error| {
        if error.is_redirect() {
            Error::Redirect
        } else {
            Error::Offline
        }
    };
    let mut response = client.get(url).timeout(timeout).send().await.map_err(net)?;
    if !response.status().is_success() {
        return Err(Error::Server(response.status().as_u16()));
    }
    let total = response.content_length();
    if total.is_some_and(|t| t > cap as u64) {
        return Err(Error::TooLarge);
    }
    let mut bytes = Vec::with_capacity(total.map_or(0, |t| t as usize));
    while let Some(chunk) = response.chunk().await.map_err(net)? {
        push_capped(&mut bytes, &chunk, cap)?;
        progress(bytes.len(), total);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::{Arc, Mutex};

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn keypair() -> (minisign::PublicKey, minisign::SecretKey) {
        let pair = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
            .unwrap();
        (pair.pk, pair.sk)
    }

    fn sign(sk: &minisign::SecretKey, data: &[u8], comment: &str) -> String {
        minisign::sign(None, sk, data, Some(comment), None)
            .unwrap()
            .into_string()
    }

    fn manifest_json(version: &str, url: &str, signature: &str) -> Vec<u8> {
        serde_json::json!({
            "version": version, "url": url, "signature": signature,
            "notes": "n", "pub_date": "2026-12-11T00:00:00Z",
        })
        .to_string()
        .into_bytes()
    }

    const SETUP: &str = "https://github.com/Alxtoo/sillon/releases/download/v0.2.0/ytm-revamped-0.2.0-win-x64-setup.exe";

    fn some_signature() -> String {
        let (_, sk) = keypair();
        sign(&sk, b"x", "sillon-update 0.2.0")
    }

    #[test]
    fn manifest_accepts_a_newer_github_release() {
        let sig = some_signature();
        let m = parse_manifest(&manifest_json("0.2.0", SETUP, &sig), &v("0.1.2"))
            .unwrap()
            .unwrap();
        assert_eq!(m.version, v("0.2.0"));
        assert_eq!(m.url.as_str(), SETUP);
        assert_eq!(m.signature, sig);
        assert_eq!(m.notes, "n");
    }

    #[test]
    fn manifest_rejections() {
        let sig = some_signature();
        let current = v("0.1.2");
        let bad = |bytes: &[u8]| matches!(parse_manifest(bytes, &current), Err(Error::Manifest(_)));
        // serde would otherwise accept the fields by position.
        let array = serde_json::json!(["9.0.0", SETUP, &sig, ""]).to_string();
        assert!(bad(array.as_bytes()));
        assert!(bad(b"not json"));
        assert!(bad(b"{}"));
        assert!(bad(br#"{"version":1,"url":"x","signature":"y"}"#));
        let mut huge = manifest_json("0.2.0", SETUP, &sig);
        huge.resize(MAX_MANIFEST + 1, b' ');
        assert!(bad(&huge));
        for url in [
            "http://github.com/Alxtoo/sillon/a.exe",
            "https://github.com:8443/Alxtoo/sillon/a.exe",
            "https://user@github.com/Alxtoo/sillon/a.exe",
            "https://user:pw@github.com/Alxtoo/sillon/a.exe",
            "https://evil.example/a.exe",
            "https://github.com.evil.example/a.exe",
            "ftp://github.com/a.exe",
            "not a url",
        ] {
            assert!(bad(&manifest_json("0.2.0", url, &sig)), "{url}");
        }
        for version in ["v0.2.0", "0.2", "latest", "", " 0.2.0"] {
            assert!(bad(&manifest_json(version, SETUP, &sig)), "{version}");
        }
        assert!(bad(&manifest_json("0.2.0", SETUP, "not a signature")));
        assert!(bad(&manifest_json(
            "0.2.0",
            SETUP,
            &"A".repeat(MAX_SIGNATURE + 1)
        )));
        // Not newer: offered nothing.
        for version in ["0.1.2", "0.1.1", "0.1.2-rc.1", "0.0.9"] {
            assert_eq!(
                parse_manifest(&manifest_json(version, SETUP, &sig), &current),
                Ok(None)
            );
        }
        // The other two release hosts and an explicit :443 are allowed.
        for url in [
            "https://objects.githubusercontent.com/x",
            "https://release-assets.githubusercontent.com/x",
            "https://github.com:443/x",
            "https://GitHub.com/x",
        ] {
            assert!(
                parse_manifest(&manifest_json("0.2.0", url, &sig), &current)
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn versions_order_pre_releases_before_their_release() {
        let newer = |a: &str, b: &str| v(a) > v(b);
        assert!(newer("0.1.3", "0.1.2"));
        assert!(newer("0.2.0", "0.1.99"));
        assert!(newer("1.0.0", "1.0.0-rc.2"));
        assert!(newer("1.0.0-rc.2", "1.0.0-rc.1"));
        assert!(newer("1.0.0-rc.10", "1.0.0-rc.9"));
        assert!(newer("1.0.0-beta.1", "1.0.0-alpha.9"));
        assert!(!newer("1.0.0-rc.1", "1.0.0"));
        assert!(!newer("0.1.2", "0.1.2"));
        assert_eq!(current_version().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn redirects_stay_on_github_for_five_hops() {
        let ok = Url::parse("https://objects.githubusercontent.com/a").unwrap();
        let bad = Url::parse("https://example.com/a").unwrap();
        let http = Url::parse("http://github.com/a").unwrap();
        for previous in 1..=5 {
            assert!(redirect_allowed(previous, &ok));
        }
        assert!(!redirect_allowed(6, &ok));
        assert!(!redirect_allowed(1, &bad));
        assert!(!redirect_allowed(1, &http));
    }

    #[test]
    fn downloads_are_capped() {
        let mut buffer = Vec::new();
        assert_eq!(push_capped(&mut buffer, &[0; 6], 10), Ok(()));
        assert_eq!(push_capped(&mut buffer, &[0; 4], 10), Ok(()));
        assert_eq!(push_capped(&mut buffer, &[0; 1], 10), Err(Error::TooLarge));
        assert_eq!(buffer.len(), 10);
    }

    #[test]
    fn signatures_bind_key_bytes_and_version() {
        let (pk, sk) = keypair();
        let key = public_key(&pk.to_box().unwrap().into_string()).unwrap();
        let data = b"installer bytes";
        let version = v("0.2.0");
        let good = sign(&sk, data, &trusted_comment(&version));
        assert_eq!(verify(&key, data, &good, &version), Ok(()));
        assert_eq!(
            verify(&key, b"tampered", &good, &version),
            Err(Error::Signature)
        );
        assert_eq!(
            verify(&key, data, &good, &v("0.3.0")),
            Err(Error::Signature)
        );
        let replay = sign(&sk, data, &trusted_comment(&v("0.1.0")));
        assert_eq!(verify(&key, data, &replay, &version), Err(Error::Signature));
        let (_, other) = keypair();
        let foreign = sign(&other, data, &trusted_comment(&version));
        assert_eq!(
            verify(&key, data, &foreign, &version),
            Err(Error::Signature)
        );
        assert_eq!(
            verify(&key, data, "garbage", &version),
            Err(Error::Signature)
        );
        // The bare key line works too.
        assert!(public_key(&pk.to_base64()).is_ok());
    }

    #[test]
    fn shipped_public_key_is_valid_ed25519() {
        assert!(public_key(PUBLIC_KEY_TEXT).is_ok());
        assert_eq!(
            public_key_line(PUBLIC_KEY_TEXT),
            Some("RWQ1ga0XpErn0DD5bUJ56yx6z08qZY/L6eeaTsjplMxyMzluEBrBSlRq")
        );
        assert_eq!(public_key(KEY_PLACEHOLDER).err(), Some(Error::NoKey));
        assert_eq!(public_key("# only comments\n").err(), Some(Error::NoKey));
        assert_eq!(public_key("RWQnotbase64!").err(), Some(Error::NoKey));
    }

    #[test]
    fn only_ed25519_public_keys_are_accepted() {
        // The shipped key with its algorithm id changed: "ED", "SL" (SLH-DSA), "Ee", "ed".
        for line in [
            "RUQ1ga0XpErn0DD5bUJ56yx6z08qZY/L6eeaTsjplMxyMzluEBrBSlRq",
            "U0w1ga0XpErn0DD5bUJ56yx6z08qZY/L6eeaTsjplMxyMzluEBrBSlRq",
            "RWU1ga0XpErn0DD5bUJ56yx6z08qZY/L6eeaTsjplMxyMzluEBrBSlRq",
            "ZWQ1ga0XpErn0DD5bUJ56yx6z08qZY/L6eeaTsjplMxyMzluEBrBSlRq",
        ] {
            assert_eq!(public_key(line).err(), Some(Error::NoKey), "{line}");
        }
        let slh = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::SlhDsa)
            .unwrap();
        assert!(minisign_verify::PublicKey::from_base64(&slh.pk.to_base64()).is_ok());
        assert_eq!(
            public_key(&slh.pk.to_box().unwrap().into_string()).err(),
            Some(Error::NoKey)
        );
        let (pk, _) = keypair();
        assert!(public_key(&pk.to_base64()).is_ok());
    }

    #[test]
    fn build_metadata_alone_is_not_an_update() {
        let sig = some_signature();
        let current = v("0.1.2");
        for version in ["0.1.2+repack", "0.1.2+1"] {
            assert_eq!(
                parse_manifest(&manifest_json(version, SETUP, &sig), &current),
                Ok(None),
                "{version}"
            );
        }
        assert_eq!(
            parse_manifest(&manifest_json("0.1.2", SETUP, &sig), &v("0.1.2+local")),
            Ok(None)
        );
        // A real update keeps its full version, build metadata included, for the dialog and the
        // signed trusted comment.
        let m = parse_manifest(&manifest_json("0.1.3+build.7", SETUP, &sig), &current)
            .unwrap()
            .unwrap();
        assert_eq!(m.version.to_string(), "0.1.3+build.7");
        assert_eq!(trusted_comment(&m.version), "sillon-update 0.1.3+build.7");
        assert_eq!(confirmed(Some(&m), "0.1.3+build.7"), Ok(&m));
        assert_eq!(confirmed(Some(&m), "0.1.3"), Err(Error::Changed));
    }

    #[test]
    fn install_needs_the_confirmed_version() {
        let m = Manifest {
            version: v("0.2.0"),
            url: Url::parse(SETUP).unwrap(),
            signature: String::new(),
            notes: String::new(),
        };
        assert_eq!(confirmed(Some(&m), "0.2.0"), Ok(&m));
        assert_eq!(confirmed(Some(&m), "0.2.1"), Err(Error::Changed));
        assert_eq!(confirmed(None, "0.2.0"), Err(Error::Changed));
        assert_eq!(
            Error::Changed.to_string(),
            "The available update changed. Check again before installing."
        );
    }

    #[test]
    fn only_the_registered_exe_is_an_install() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("Programs").join("Sillon");
        let portable = root.path().join("Downloads").join("ytm-revamped-0.1.2");
        for dir in [&installed, &portable] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(APP_EXE), b"exe").unwrap();
        }
        let exe = installed.join(APP_EXE);
        assert!(
            !Installation::registered(&installed, "0.1.3", &exe)
                .unwrap()
                .portable
        );
        let separate =
            Installation::registered(&installed, "0.1.3", &portable.join(APP_EXE)).unwrap();
        assert!(separate.portable);
        assert_eq!(separate.registered, Some(v("0.1.3")));
        for invalid in ["", "unknown", "0.1", "v0.1.3"] {
            assert_eq!(
                Installation::registered(&installed, invalid, &exe),
                Err(Error::Registration)
            );
        }
        let yes = |registered: &Path, exe: &Path| installed_here(Some(registered), exe);
        assert!(yes(&installed, &exe));
        let spelled = installed
            .to_string_lossy()
            .to_uppercase()
            .replace('\\', "/")
            + "/";
        assert!(yes(Path::new(&spelled), &exe));
        // A copy with the same name elsewhere, or a registered folder name that is merely a
        // prefix or parent, is portable.
        assert!(!yes(&installed, &portable.join(APP_EXE)));
        assert!(!yes(&portable, &exe));
        assert!(!yes(&root.path().join("Programs"), &exe));
        assert!(!yes(Path::new(""), &exe));
        assert!(!installed_here(None, &exe));
        // Same folder, other file name: Setup would not replace this exe.
        let renamed = installed.join("sillon-copy.exe");
        std::fs::copy(&exe, &renamed).unwrap();
        assert!(!yes(&installed, &renamed));
        assert_eq!(
            Installation::registered(&installed, "0.1.3", &renamed),
            Err(Error::Registration)
        );
        // A registered folder without the app is no install either.
        std::fs::remove_file(&exe).unwrap();
        assert!(!yes(&installed, &exe));
        assert_eq!(
            Installation::registered(&installed, "0.1.3", &portable.join(APP_EXE)),
            Err(Error::Registration)
        );
    }

    #[cfg(windows)]
    #[test]
    fn other_processes_are_found_by_file_name_but_not_this_one() {
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_str().unwrap();
        assert!(!running_elsewhere(own));
        assert!(!running_elsewhere("no-such-sillon-process.exe"));
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(running_elsewhere("PING.EXE"));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn the_handoff_is_fresh_held_against_writers_and_still_startable() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = std::fs::read(std::env::var("ComSpec").unwrap()).unwrap();
        let (held, first) = handoff(dir.path(), &cmd).unwrap();
        let (_, second) = handoff(dir.path(), &cmd).unwrap();
        assert_ne!(first.parent(), second.parent());
        for path in [&first, &second] {
            let attempt = path.parent().unwrap();
            assert_eq!(attempt.parent(), Some(dir.path()));
            assert!(
                attempt
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(ATTEMPT_PREFIX)
            );
        }
        assert_eq!(std::fs::read(&first).unwrap(), cmd);
        assert!(
            std::fs::OpenOptions::new()
                .write(true)
                .open(&first)
                .is_err()
        );
        assert!(std::fs::remove_file(&first).is_err());
        assert!(std::fs::rename(&first, dir.path().join("moved.exe")).is_err());
        // Windows still starts the exe while the handle is held.
        let status = std::process::Command::new(&first)
            .args(["/d", "/c", "exit 7"])
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(7));
        drop(held);
        std::fs::remove_file(&first).unwrap();
    }

    /// A scripted Env: counts requests, holds a manifest request open while `manifest` is None.
    #[derive(Default)]
    struct Shared {
        installation: Installation,
        registration_checks: Mutex<VecDeque<Result<Installation, Error>>>,
        custom_profile: bool,
        manifest: Mutex<Option<Vec<u8>>>,
        installer: Vec<u8>,
        key: String,
        manifests: AtomicUsize,
        downloads: AtomicUsize,
        open: AtomicUsize,
        allowed: AtomicUsize,
        checks: AtomicUsize,
        launched: Mutex<Vec<(PathBuf, PathBuf)>>,
    }

    #[derive(Clone)]
    struct Fake(Arc<Shared>);

    struct Open(Arc<Shared>);
    impl Drop for Open {
        fn drop(&mut self) {
            self.0.open.fetch_sub(1, SeqCst);
        }
    }

    impl Env for Fake {
        async fn manifest(&self) -> Result<Vec<u8>, Error> {
            self.0.manifests.fetch_add(1, SeqCst);
            self.0.open.fetch_add(1, SeqCst);
            let _open = Open(self.0.clone());
            let ready = self.0.manifest.lock().unwrap().clone();
            match ready {
                Some(bytes) => Ok(bytes),
                None => std::future::pending().await,
            }
        }
        async fn installer(
            &self,
            _: &Url,
            progress: &mut (dyn FnMut(usize, Option<u64>) + Send),
        ) -> Result<Vec<u8>, Error> {
            self.0.downloads.fetch_add(1, SeqCst);
            progress(self.0.installer.len(), Some(self.0.installer.len() as u64));
            Ok(self.0.installer.clone())
        }
        fn key(&self) -> Result<PublicKey, Error> {
            public_key(&self.0.key)
        }
        fn installation(&self) -> Result<Installation, Error> {
            self.0
                .registration_checks
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(self.0.installation.clone()))
        }
        fn default_profile(&self) -> bool {
            !self.0.custom_profile
        }
        fn other_instance(&self) -> bool {
            self.0.checks.fetch_add(1, SeqCst) >= self.0.allowed.load(SeqCst)
        }
        fn launch(&self, installer: &Path, log: &Path) -> std::io::Result<()> {
            // Still held: nobody can rewrite or remove it between verification and Setup.
            assert!(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(installer)
                    .is_err()
            );
            self.0
                .launched
                .lock()
                .unwrap()
                .push((installer.to_owned(), log.to_owned()));
            Ok(())
        }
    }

    struct Running {
        tx: mpsc::UnboundedSender<Action>,
        view: watch::Receiver<View>,
        task: tokio::task::JoinHandle<()>,
    }

    /// A task whose first automatic check is already due when it first runs, after `queued`.
    fn running(shared: Shared, dir: &Path, enabled: bool, queued: &[Action]) -> (Fake, Running) {
        let fake = Fake(Arc::new(shared));
        let (state, view) = watch::channel(View {
            enabled,
            portable: fake.0.installation.portable,
            ..View::default()
        });
        let mut task = Task::new(fake.clone(), state, dir.to_owned(), v("0.1.2"));
        task.next = tokio::time::Instant::now();
        let (tx, rx) = mpsc::unbounded_channel();
        for action in queued {
            tx.send(action.clone()).unwrap();
        }
        let task = tokio::spawn(task.run(rx));
        (fake, Running { tx, view, task })
    }

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    fn signed_release(version: &str, installer: &[u8]) -> Shared {
        let (pk, sk) = keypair();
        let sig = sign(&sk, installer, &trusted_comment(&v(version)));
        Shared {
            manifest: Mutex::new(Some(manifest_json(version, SETUP, &sig))),
            installer: installer.to_vec(),
            key: pk.to_box().unwrap().into_string(),
            allowed: AtomicUsize::new(usize::MAX),
            ..Shared::default()
        }
    }

    fn portable_release(version: &str, registered: Option<&str>) -> Shared {
        Shared {
            installation: Installation {
                portable: true,
                registered: registered.map(v),
            },
            ..signed_release(version, b"setup bytes")
        }
    }

    #[tokio::test(start_paused = true)]
    async fn check_recovers_from_unknown_registration_and_binds_the_offer_to_the_new_mode() {
        let dir = tempfile::tempdir().unwrap();
        // Startup falls back to portable when it cannot read the registration.
        let shared = portable_release("0.2.0", None);
        shared.registration_checks.lock().unwrap().extend([
            Err(Error::Registration),
            Ok(Installation {
                portable: false,
                registered: Some(v("0.1.2")),
            }),
            Err(Error::Registration),
        ]);
        let (fake, run) = running(shared, dir.path(), false, &[Action::CheckNow]);
        settle().await;
        assert_eq!(run.view.borrow().status, Error::Registration.to_string());
        assert_eq!(run.view.borrow().available, None);

        run.tx.send(Action::CheckNow).unwrap();
        settle().await;
        assert!(!run.view.borrow().portable);
        assert_eq!(run.view.borrow().available.as_deref(), Some("0.2.0"));
        run.tx
            .send(Action::InstallOnWindows("0.2.0".into()))
            .unwrap();
        settle().await;
        assert_eq!(run.view.borrow().status, Error::Changed.to_string());

        run.tx.send(Action::CheckNow).unwrap();
        settle().await;
        assert_eq!(run.view.borrow().status, Error::Registration.to_string());
        assert_eq!(run.view.borrow().available, None);
        run.tx.send(Action::Install("0.2.0".into())).unwrap();
        settle().await;
        assert_eq!(run.view.borrow().status, Error::Changed.to_string());

        run.tx.send(Action::CheckNow).unwrap();
        run.tx.send(Action::Install("0.2.0".into())).unwrap();
        settle().await;
        assert!(run.view.borrow().portable);
        assert_eq!(run.view.borrow().available.as_deref(), Some("0.2.0"));
        assert_eq!(run.view.borrow().status, Error::Changed.to_string());
        assert_eq!(fake.0.downloads.load(SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn due_automatic_check_only_keeps_the_same_manual_windows_offer() {
        let dir = tempfile::tempdir().unwrap();
        // Check now runs just before the startup timer fires.
        let (fake, run) = running(
            portable_release("0.1.2", None),
            dir.path(),
            true,
            &[Action::CheckNow],
        );
        settle().await;
        assert_eq!(fake.0.manifests.load(SeqCst), 2);
        assert_eq!(run.view.borrow().available.as_deref(), Some("0.1.2"));
        assert_eq!(run.view.borrow().notice, None);

        // An automatic refresh cannot substitute a different installer at the same version.
        *fake.0.manifest.lock().unwrap() = Some(manifest_json("0.1.2", SETUP, &some_signature()));
        tokio::time::advance(CHECK_EVERY).await;
        settle().await;
        assert_eq!(fake.0.manifests.load(SeqCst), 3);
        assert_eq!(run.view.borrow().available, None);
        assert_eq!(run.view.borrow().notice, None);
    }

    #[tokio::test(start_paused = true)]
    async fn portable_current_version_requires_manual_check_and_explicit_windows_consent() {
        for registered in [None, Some("0.1.1")] {
            let dir = tempfile::tempdir().unwrap();
            let (fake, run) = running(portable_release("0.1.2", registered), dir.path(), true, &[]);
            settle().await;
            assert_eq!(fake.0.manifests.load(SeqCst), 1);
            assert_eq!(run.view.borrow().available, None);
            assert_eq!(run.view.borrow().notice, None);
            run.tx.send(Action::CheckNow).unwrap();
            settle().await;
            assert_eq!(run.view.borrow().available.as_deref(), Some("0.1.2"));
            assert_eq!(run.view.borrow().notice, None);
            for stale in [
                Action::Install("0.1.2".into()),
                Action::InstallOnWindows("0.1.3".into()),
            ] {
                run.tx.send(stale).unwrap();
                settle().await;
                assert_eq!(run.view.borrow().status, Error::Changed.to_string());
                assert_eq!(fake.0.downloads.load(SeqCst), 0);
            }
            run.tx
                .send(Action::InstallOnWindows("0.1.2".into()))
                .unwrap();
            settle().await;
            assert!(run.view.borrow().restarting && run.task.is_finished());
            assert_eq!(fake.0.downloads.load(SeqCst), 1);
            assert_eq!(fake.0.checks.load(SeqCst), 2);
            let launched = fake.0.launched.lock().unwrap().clone();
            assert_eq!(launched.len(), 1);
            assert_eq!(std::fs::read(&launched[0].0).unwrap(), b"setup bytes");
            // Reopening the same portable version cannot mask a failed install.
            let (_, next) = running(
                portable_release("0.1.2", registered),
                dir.path(),
                false,
                &[],
            );
            settle().await;
            assert!(next.view.borrow().status.contains("did not complete"));
            std::fs::write(dir.path().join(HANDOFF_MARKER), "0.1.2\nwindows").unwrap();
            let (_, next) = running(
                portable_release("0.1.2", Some("0.1.2")),
                dir.path(),
                false,
                &[],
            );
            settle().await;
            assert!(next.view.borrow().notice.is_none());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn portable_offers_never_downgrade_either_copy_or_reuse_a_failed_check() {
        for (latest, registered) in [
            ("0.1.1", None),
            ("0.1.2", Some("0.1.2")),
            ("0.1.2+new", Some("0.1.2+old")),
            ("0.2.0", Some("0.3.0")),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (fake, run) = running(
                portable_release(latest, registered),
                dir.path(),
                false,
                &[Action::CheckNow, Action::InstallOnWindows(latest.into())],
            );
            settle().await;
            assert!(run.view.borrow().available.is_none());
            assert_eq!(fake.0.downloads.load(SeqCst), 0);
        }
        let dir = tempfile::tempdir().unwrap();
        let (fake, run) = running(
            portable_release("0.2.0", Some("0.1.2")),
            dir.path(),
            true,
            &[],
        );
        settle().await;
        assert_eq!(run.view.borrow().available.as_deref(), Some("0.2.0"));
        assert!(run.view.borrow().notice.is_some());
        *fake.0.manifest.lock().unwrap() = Some(b"bad".to_vec());
        run.tx.send(Action::CheckNow).unwrap();
        run.tx
            .send(Action::InstallOnWindows("0.2.0".into()))
            .unwrap();
        settle().await;
        assert_eq!(run.view.borrow().available, None);
        assert_eq!(fake.0.downloads.load(SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn windows_install_rechecks_identity_version_and_safety_before_launch() {
        let actions = [Action::CheckNow, Action::InstallOnWindows("0.2.0".into())];
        for (after, expected) in [
            (
                Ok(Installation {
                    portable: false,
                    registered: Some(v("0.1.2")),
                }),
                Error::Changed,
            ),
            (
                Ok(Installation {
                    portable: true,
                    registered: Some(v("0.3.0")),
                }),
                Error::AlreadyInstalled,
            ),
            (Err(Error::Registration), Error::Registration),
        ] {
            for downloads in [0, 1] {
                let dir = tempfile::tempdir().unwrap();
                let shared = portable_release("0.2.0", None);
                // Allow the offer and optionally the pre-download check, then change registration.
                shared.registration_checks.lock().unwrap().extend(
                    std::iter::repeat_n(Ok(shared.installation.clone()), 1 + downloads)
                        .chain([after.clone()]),
                );
                let (fake, run) = running(shared, dir.path(), false, &actions);
                settle().await;
                assert_eq!(run.view.borrow().status, expected.to_string());
                assert_eq!(fake.0.downloads.load(SeqCst), downloads);
                assert!(fake.0.launched.lock().unwrap().is_empty());
                assert!(!dir.path().join(HANDOFF_MARKER).exists());
            }
        }
        for (shared, downloads, error) in [
            (signed_release("0.2.0", b"setup"), 0, Error::Changed),
            (
                Shared {
                    allowed: AtomicUsize::new(0),
                    ..portable_release("0.2.0", None)
                },
                0,
                Error::OtherInstance,
            ),
            (
                Shared {
                    allowed: AtomicUsize::new(1),
                    ..portable_release("0.2.0", None)
                },
                1,
                Error::OtherInstance,
            ),
            (
                Shared {
                    installer: b"tampered".to_vec(),
                    ..portable_release("0.2.0", None)
                },
                1,
                Error::Signature,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (fake, run) = running(shared, dir.path(), false, &actions);
            settle().await;
            assert_eq!(run.view.borrow().status, error.to_string());
            assert_eq!(fake.0.downloads.load(SeqCst), downloads);
            assert!(fake.0.launched.lock().unwrap().is_empty());
            assert!(!dir.path().join(HANDOFF_MARKER).exists());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn portable_custom_profile_can_check_but_cannot_install() {
        let dir = tempfile::tempdir().unwrap();
        let mut shared = portable_release("0.2.0", None);
        shared.custom_profile = true;
        let (fake, run) = running(shared, dir.path(), false, &[Action::CheckNow]);
        settle().await;
        assert_eq!(run.view.borrow().status, Error::Profile.to_string());
        assert!(run.view.borrow().notice.is_some());
        assert_eq!(run.view.borrow().available, None);
        run.tx
            .send(Action::InstallOnWindows("0.2.0".into()))
            .unwrap();
        settle().await;
        assert_eq!(fake.0.downloads.load(SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_queued_disable_beats_a_due_timer() {
        async fn poll_once(run: std::pin::Pin<&mut impl Future<Output = ()>>) -> bool {
            let mut run = run;
            std::future::poll_fn(|cx| std::task::Poll::Ready(run.as_mut().poll(cx).is_pending()))
                .await
        }
        // Repeated: without the biased selects the check would start about half the time.
        for _ in 0..32 {
            let dir = tempfile::tempdir().unwrap();
            let fake = Fake(Arc::new(Shared::default()));
            let (state, view) = watch::channel(View {
                enabled: true,
                ..View::default()
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let task = Task::new(fake.clone(), state, dir.path().to_owned(), v("0.1.2"));
            let mut run = std::pin::pin!(task.run(rx));
            assert!(poll_once(run.as_mut()).await, "waiting for the first check");
            // The first check comes due while the task is not polled; then Off is persisted and
            // queued. Both are ready at the next poll.
            tokio::time::sleep(FIRST_CHECK * 2).await;
            tx.send(Action::Enable(false)).unwrap();
            for _ in 0..4 {
                assert!(poll_once(run.as_mut()).await);
            }
            assert_eq!(fake.0.manifests.load(SeqCst), 0);
            assert!(!view.borrow().enabled && !view.borrow().busy);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn turning_checks_off_cancels_an_automatic_check() {
        let dir = tempfile::tempdir().unwrap();
        let (fake, run) = running(Shared::default(), dir.path(), true, &[]);
        settle().await;
        assert_eq!(fake.0.manifests.load(SeqCst), 1);
        assert_eq!(fake.0.open.load(SeqCst), 1);
        assert!(run.view.borrow().busy);
        run.tx.send(Action::Enable(false)).unwrap();
        settle().await;
        assert_eq!(fake.0.open.load(SeqCst), 0, "the request was dropped");
        let view = run.view.borrow().clone();
        assert!(!view.enabled && !view.busy && view.status.is_empty());
        tokio::time::advance(CHECK_EVERY * 2).await;
        settle().await;
        assert_eq!(fake.0.manifests.load(SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_manual_check_takes_the_toggle_at_once_and_keeps_running() {
        let dir = tempfile::tempdir().unwrap();
        let (fake, run) = running(Shared::default(), dir.path(), false, &[Action::CheckNow]);
        settle().await;
        assert!(run.view.borrow().busy);
        run.tx.send(Action::Enable(true)).unwrap();
        settle().await;
        assert!(
            run.view.borrow().enabled,
            "the toggle is not held behind the request"
        );
        run.tx.send(Action::Enable(false)).unwrap();
        settle().await;
        assert!(!run.view.borrow().enabled);
        assert!(run.view.borrow().busy);
        assert_eq!(
            fake.0.open.load(SeqCst),
            1,
            "a manual check is not cancelled"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_started_setup_ends_the_updater() {
        let dir = tempfile::tempdir().unwrap();
        let (fake, run) = running(
            signed_release("9.0.0", b"setup bytes"),
            dir.path(),
            false,
            &[
                Action::CheckNow,
                Action::Install("9.0.0".into()),
                Action::CheckNow,
                Action::Install("9.0.0".into()),
            ],
        );
        settle().await;
        let launched = fake.0.launched.lock().unwrap().clone();
        assert_eq!(launched.len(), 1);
        assert_eq!(
            fake.0.manifests.load(SeqCst),
            1,
            "no request after Setup started"
        );
        assert_eq!(fake.0.downloads.load(SeqCst), 1);
        assert!(run.task.is_finished());
        assert!(run.view.borrow().restarting);
        let (installer, log) = &launched[0];
        assert_eq!(std::fs::read(installer).unwrap(), b"setup bytes");
        assert_eq!(installer.parent().unwrap().parent(), Some(dir.path()));
        assert_eq!(log, &dir.path().join(SETUP_LOG));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(HANDOFF_MARKER)).unwrap(),
            "9.0.0"
        );
        assert!(
            run.tx.send(Action::CheckNow).is_err(),
            "commands are closed"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn setup_is_refused_while_another_copy_runs_even_at_the_last_moment() {
        for allowed in [0, 1] {
            let dir = tempfile::tempdir().unwrap();
            let mut shared = signed_release("9.0.0", b"setup bytes");
            shared.allowed = AtomicUsize::new(allowed);
            let (fake, run) = running(
                shared,
                dir.path(),
                false,
                &[Action::CheckNow, Action::Install("9.0.0".into())],
            );
            settle().await;
            assert!(fake.0.launched.lock().unwrap().is_empty());
            assert_eq!(fake.0.downloads.load(SeqCst), allowed);
            assert!(!dir.path().join(HANDOFF_MARKER).exists());
            let view = run.view.borrow().clone();
            assert_eq!(
                view.status,
                "Close the other Sillon window first, then install the update."
            );
            assert!(!view.busy && !view.restarting && !run.task.is_finished());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unfinished_update_is_reported_once_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join("attempt-old");
        std::fs::create_dir(&stale).unwrap();
        std::fs::write(stale.join(SETUP_EXE), b"old").unwrap();
        let log = dir.path().join(SETUP_LOG);
        std::fs::write(
            dir.path().join(HANDOFF_MARKER),
            format!("9.0.0\n{}\n", log.display()),
        )
        .unwrap();
        // Reopened while Setup still runs (its exe cannot be deleted): nothing is concluded yet.
        #[cfg(windows)]
        {
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
            let held = options.open(stale.join(SETUP_EXE)).unwrap();
            let (_, run) = running(Shared::default(), dir.path(), false, &[]);
            settle().await;
            assert_eq!(run.view.borrow().notice, None);
            assert!(dir.path().join(HANDOFF_MARKER).exists());
            drop(held);
        }
        let (_, run) = running(Shared::default(), dir.path(), false, &[]);
        settle().await;
        let text = format!(
            "The update to Sillon 9.0.0 did not complete; see {}",
            log.display()
        );
        assert_eq!(run.view.borrow().notice, Some((1, text.clone())));
        assert_eq!(run.view.borrow().status, text);
        assert!(!dir.path().join(HANDOFF_MARKER).exists());
        assert!(!stale.exists());
        // Setup finished: the running version is the marker's, so nothing is said.
        for version in ["0.1.2", "0.1.2+other", "0.1.1"] {
            std::fs::write(
                dir.path().join(HANDOFF_MARKER),
                format!("{version}\n{}\n", log.display()),
            )
            .unwrap();
            let (_, run) = running(Shared::default(), dir.path(), false, &[]);
            settle().await;
            assert_eq!(run.view.borrow().notice, None, "{version}");
            assert!(!dir.path().join(HANDOFF_MARKER).exists());
        }
    }
}
