//! Minimal Windows feasibility adapters. All native ownership stays on the UI thread.
use std::{cell::RefCell, collections::BTreeSet};
use windows::{
    Win32::{
        Foundation::*,
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
            },
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};
use ytm_app_runtime::vm::model::UiCommand;
use ytm_integrations::{MediaAction, smtc::Smtc};

pub const TRAY_MESSAGE: u32 = WM_APP + 75;
pub const HOTKEY_ID: i32 = 75;
#[derive(Clone, Copy, Debug)]
pub enum Action {
    Shortcut(ytm_app_runtime::shortcuts::Action),
    /// The fixed feasibility hotkey; not a saved binding, so capture never proposes it.
    Probe,
    Reveal,
    /// A tray menu choice other than Quit (Slint `shell::tray::TrayAction`).
    Tray(TrayAction),
    Quit,
    /// The shell restarted (`TaskbarCreated`) and dropped the notification-area icon.
    TrayRestore,
    /// The Windows animation setting changed (Slint `shell::motion`).
    SystemMotion,
}
thread_local! { static ACTIONS: RefCell<Option<async_channel::Sender<Action>>> = const { RefCell::new(None) };
static SHORTCUTS: RefCell<Vec<(i32, ytm_app_runtime::shortcuts::Action)>> = const { RefCell::new(Vec::new()) };
static HOTKEY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
static MISSED: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
static PLAYING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowOrHide,
    MiniPlayer,
    TogglePause,
    Next,
    Previous,
}
/// Slint's tray menu: (command ID, label), where ID 0 is a separator.
fn menu_items(visible: bool, playing: bool) -> [(u32, &'static str); 8] {
    [
        (
            1,
            if visible {
                "Hide Sillon"
            } else {
                "Show Sillon"
            },
        ),
        (2, "Mini player"),
        (0, ""),
        (3, if playing { "Pause" } else { "Play" }),
        (4, "Next"),
        (5, "Previous"),
        (0, ""),
        (6, "Quit"),
    ]
}
fn menu_action(id: usize) -> Option<Action> {
    Some(match id {
        1 => Action::Tray(TrayAction::ShowOrHide),
        2 => Action::Tray(TrayAction::MiniPlayer),
        3 => Action::Tray(TrayAction::TogglePause),
        4 => Action::Tray(TrayAction::Next),
        5 => Action::Tray(TrayAction::Previous),
        6 => Action::Quit,
        _ => return None,
    })
}
/// Slint `shell::tray::tooltip`: the title within `szTip` (127 UTF-16 units plus NUL).
pub fn tooltip(title: Option<&str>) -> String {
    let Some(title) = title else {
        return "Sillon".into();
    };
    const SUFFIX: &str = " · Sillon";
    let mut units = SUFFIX.encode_utf16().count();
    let mut text = String::new();
    for ch in title.chars().filter(|ch| *ch != '\0') {
        units += ch.len_utf16();
        if units > 127 {
            break;
        }
        text.push(ch);
    }
    text.push_str(SUFFIX);
    text
}
/// Writes `text` (already bounded by `tooltip`) into `szTip`; true if it changed.
fn set_tip(tray: &mut NOTIFYICONDATAW, text: &str) -> bool {
    let mut tip = [0u16; 128];
    for (a, b) in tip[..127].iter_mut().zip(text.encode_utf16()) {
        *a = b;
    }
    std::mem::replace(&mut tray.szTip, tip) != tip
}
/// Whether a player window of this UI thread is shown (Slint `window::is_visible`): the main
/// window, or the mini player while it replaces it. `own` is the hidden integration window.
fn player_visible(own: HWND) -> bool {
    unsafe extern "system" fn visit(hwnd: HWND, state: LPARAM) -> windows::core::BOOL {
        // SAFETY: `state` points at the caller's live tuple for the whole enumeration.
        let (own, found) = unsafe { &mut *(state.0 as *mut (HWND, bool)) };
        if hwnd != *own && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            *found = true;
            return false.into();
        }
        true.into()
    }
    let mut state = (own, false);
    // SAFETY: enumerates this thread's top-level windows synchronously.
    unsafe {
        let _ = EnumThreadWindows(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            Some(visit),
            LPARAM(&mut state as *mut _ as isize),
        );
    }
    state.1
}

pub fn media_command(action: MediaAction) -> Option<UiCommand> {
    Some(match action {
        MediaAction::Play => UiCommand::SetPaused(false),
        MediaAction::Pause => UiCommand::SetPaused(true),
        MediaAction::TogglePause => UiCommand::TogglePause,
        MediaAction::Next => UiCommand::Next,
        MediaAction::Previous => UiCommand::Previous,
        MediaAction::Seek(s) if s.is_finite() && s >= 0. => UiCommand::Seek(s),
        MediaAction::Seek(_) => return None,
        // Refused whole: one admission for both fields (docs/local-apis.md §2).
        MediaAction::Volume { level, muted }
            if level.is_none_or(|v| (0.0..=100.0).contains(&v))
                && (level.is_some() || muted.is_some()) =>
        {
            UiCommand::SetVolume { level, muted }
        }
        MediaAction::Volume { .. } => return None,
    })
}
fn dispatch(action: Action) {
    // Shell-state notifications are never resent by Windows, and a tray choice is a user's
    // one-off click, so a full queue keeps them until `requeue_missed` finds room.
    let shell = matches!(action, Action::TrayRestore | Action::SystemMotion);
    let kept = shell || matches!(action, Action::Tray(_) | Action::Reveal | Action::Quit);
    ACTIONS.with_borrow(|tx| {
        let Some(tx) = tx else { return };
        // A kept action waits behind earlier misses so tray choices are never reordered.
        let behind = kept && MISSED.with_borrow(|m| !m.is_empty());
        if behind || tx.try_send(action).is_err() {
            if kept {
                MISSED.with_borrow_mut(|m| {
                    let kind = std::mem::discriminant(&action);
                    // Shell notifications reconcile current state, so one of each is enough.
                    if !(shell && m.iter().any(|a| std::mem::discriminant(a) == kind)) {
                        m.push(action);
                    }
                });
            }
            if !behind {
                tracing::warn!(?action, "Native action not accepted; retry");
            }
        }
    });
}
/// Called after each received action, so the queue has room for kept notifications.
pub fn requeue_missed() {
    for action in MISSED.take() {
        dispatch(action);
    }
}
/// The shell broadcasts this to top-level windows when it restarts and drops every icon.
fn taskbar_created() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: a constant, NUL-terminated message name.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the message window and menu are owned by this UI thread.
    unsafe {
        match msg {
            WM_HOTKEY
                if SHORTCUTS.with_borrow(|keys| keys.iter().any(|(id, _)| *id as usize == w.0)) =>
            {
                SHORTCUTS.with_borrow(|keys| {
                    if let Some((_, action)) = keys.iter().find(|(id, _)| *id as usize == w.0) {
                        dispatch(Action::Shortcut(*action));
                    }
                });
                return LRESULT(0);
            }
            WM_HOTKEY if w.0 == HOTKEY_ID as usize && HOTKEY.get() => {
                dispatch(Action::Probe);
                return LRESULT(0);
            }
            TRAY_MESSAGE if l.0 as u32 == WM_LBUTTONUP => {
                dispatch(Action::Reveal);
                return LRESULT(0);
            }
            TRAY_MESSAGE if l.0 as u32 == WM_RBUTTONUP => {
                if let Ok(menu) = CreatePopupMenu() {
                    for (id, label) in menu_items(player_visible(hwnd), PLAYING.get()) {
                        let _ = if id == 0 {
                            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())
                        } else {
                            AppendMenuW(menu, MF_STRING, id as usize, &HSTRING::from(label))
                        };
                    }
                    let mut point = POINT::default();
                    let _ = GetCursorPos(&mut point);
                    let _ = SetForegroundWindow(hwnd);
                    let chosen =
                        TrackPopupMenu(menu, TPM_RETURNCMD, point.x, point.y, Some(0), hwnd, None)
                            .0;
                    // Win32 tray guidance (and `tray-icon`): without this the next menu can
                    // close at once.
                    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                    let _ = DestroyMenu(menu);
                    if let Some(action) = menu_action(chosen as usize) {
                        dispatch(action);
                    }
                }
                return LRESULT(0);
            }
            // SPI_SETCLIENTAREAANIMATION reaches this hidden top-level window as a broadcast.
            WM_SETTINGCHANGE if w.0 == 0x1043 => {
                dispatch(Action::SystemMotion);
                return LRESULT(0);
            }
            _ if msg != 0 && msg == taskbar_created() => {
                dispatch(Action::TrayRestore);
                return LRESULT(0);
            }
            WM_COMMAND => {
                if let Some(action) = menu_action(w.0 & 0xffff) {
                    dispatch(action);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
pub struct Native {
    hwnd: HWND,
    tray: NOTIFYICONDATAW,
    /// The tray preference, kept apart from `added` so a failed add is retried on the next
    /// `TaskbarCreated`, as `tray-icon` does for Slint.
    wanted: bool,
    added: bool,
    /// The tooltip in `tray` has not reached the shell yet.
    tip_stale: bool,
    pub smtc: Option<Smtc>,
    shortcut_settings: Option<(ytm_app_runtime::shortcuts::Settings, bool)>,
    shortcut_failures: BTreeSet<ytm_app_runtime::shortcuts::Action>,
}
impl Native {
    fn unregister_shortcuts(&self) {
        SHORTCUTS.with_borrow_mut(|keys| {
            for (id, _) in keys.drain(..) {
                // SAFETY: IDs come from successful registrations on this live window.
                unsafe {
                    let _ = UnregisterHotKey(Some(self.hwnd), id);
                }
            }
        });
        // SAFETY: removes only this window's queued hotkeys, so a stale press cannot fire
        // the action under its new binding.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(
                &mut message,
                Some(self.hwnd),
                WM_HOTKEY,
                WM_HOTKEY,
                PM_REMOVE,
            )
            .as_bool()
            {}
        }
    }
    /// Registers the saved global bindings; returns the actions Windows refused, as Slint does.
    pub fn sync_shortcuts(
        &mut self,
        settings: &ytm_app_runtime::shortcuts::Settings,
        suspended: bool,
    ) -> BTreeSet<ytm_app_runtime::shortcuts::Action> {
        if self
            .shortcut_settings
            .as_ref()
            .is_some_and(|(s, b)| s == settings && *b == suspended)
        {
            return self.shortcut_failures.clone();
        }
        self.unregister_shortcuts();
        self.shortcut_failures.clear();
        self.shortcut_settings = Some((settings.clone(), suspended));
        if settings.global_enabled && !suspended {
            for (index, action) in ytm_app_runtime::shortcuts::ALL.into_iter().enumerate() {
                if !action.global() || !settings.global_actions.contains(action.id()) {
                    continue;
                }
                let Ok(binding) =
                    ytm_app_runtime::shortcuts::Binding::parse(settings.binding(action))
                else {
                    continue;
                };
                if !binding.global_valid() {
                    continue;
                }
                let Some(key) = shortcut_vk(&binding.key) else {
                    continue;
                };
                let modifiers = MOD_NOREPEAT
                    | if binding.ctrl {
                        MOD_CONTROL
                    } else {
                        Default::default()
                    }
                    | if binding.alt {
                        MOD_ALT
                    } else {
                        Default::default()
                    }
                    | if binding.shift {
                        MOD_SHIFT
                    } else {
                        Default::default()
                    };
                let id = 100 + index as i32;
                if unsafe { RegisterHotKey(Some(self.hwnd), id, modifiers, key) }.is_ok() {
                    SHORTCUTS.with_borrow_mut(|keys| keys.push((id, action)));
                    tracing::info!(?action, "GPUI global shortcut registered");
                } else {
                    tracing::warn!(?action, "GPUI global shortcut registration unavailable");
                    self.shortcut_failures.insert(action);
                }
            }
        }
        self.shortcut_failures.clone()
    }

    pub fn sync_tray(&mut self, enabled: bool) -> bool {
        self.wanted = enabled;
        if enabled != self.added {
            // SAFETY: this icon and message window are owned by this UI thread.
            if unsafe { Shell_NotifyIconW(if enabled { NIM_ADD } else { NIM_DELETE }, &self.tray) }
                .as_bool()
            {
                self.added = enabled;
            } else {
                return false;
            }
        }
        true
    }
    /// Re-adds an icon the shell dropped, as `tray-icon` does for Slint; false if it was lost.
    pub fn restore_tray(&mut self) -> bool {
        let wanted = self.wanted;
        // SAFETY: as in `sync_tray`. The delete clears a surviving icon (DPI changes also send
        // TaskbarCreated), so the add cannot fail on a duplicate and an unwanted one goes away.
        self.restore_with(|tray| unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, tray);
            wanted && Shell_NotifyIconW(NIM_ADD, tray).as_bool()
        })
    }
    /// After `TaskbarCreated` earlier icons count as removed, so `added` is always re-derived:
    /// a failed disable must not leave close-to-tray trusting an icon that is gone.
    fn restore_with(&mut self, add: impl FnOnce(&NOTIFYICONDATAW) -> bool) -> bool {
        self.added = add(&self.tray);
        tracing::info!(
            wanted = self.wanted,
            restored = self.added,
            "GPUI tray icon reconciled after TaskbarCreated"
        );
        self.added || !self.wanted
    }
    pub fn has_tray(&self) -> bool {
        self.added
    }
    /// Slint `tray::now_playing`: the Play/Pause label and the track tooltip. The tooltip
    /// lives in `self.tray`, so `restore_tray` re-adds the current one.
    pub fn now_playing(&mut self, title: Option<&str>, playing: bool) {
        PLAYING.set(playing);
        // SAFETY: as in `sync_tray`.
        self.now_playing_with(title, |tray| unsafe {
            Shell_NotifyIconW(NIM_MODIFY, tray).as_bool()
        });
    }
    /// A failed NIM_MODIFY stays pending, so the next update retries it even with the same
    /// text, as Slint retries on every `now_playing`.
    fn now_playing_with(
        &mut self,
        title: Option<&str>,
        modify: impl FnOnce(&NOTIFYICONDATAW) -> bool,
    ) {
        self.tip_stale |= set_tip(&mut self.tray, &tooltip(title));
        if self.tip_stale && self.added {
            if modify(&self.tray) {
                self.tip_stale = false;
            } else {
                tracing::warn!("could not update GPUI tray tooltip");
            }
        }
    }
    pub fn new(
        actions: async_channel::Sender<Action>,
        tray_enabled: bool,
    ) -> windows::core::Result<Self> {
        // SAFETY: class/window are private to this process; callbacks enqueue only.
        unsafe {
            let class = w!("YtmGpuiIntegration");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            // A hidden top-level tool window, as `tray-icon` uses for Slint: message-only
            // windows never receive the TaskbarCreated broadcast.
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                class,
                class,
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?;
            let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created(), MSGFLT_ALLOW, None);

            ACTIONS.with_borrow_mut(|c| *c = Some(actions));
            // Ctrl+Alt+Shift+F24 avoids the shipped shortcut defaults.
            let registered = RegisterHotKey(
                Some(hwnd),
                HOTKEY_ID,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                0x87,
            )
            .is_ok();
            HOTKEY.set(registered);
            tracing::info!(
                registered,
                hwnd = hwnd.0 as usize,
                "GPUI hotkey registration Ctrl+Alt+Shift+F24"
            );
            if !registered {
                tracing::warn!("GPUI hotkey registration unavailable; continuing without shortcut");
            }
            let mut tray = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: TRAY_MESSAGE,
                hIcon: app_icon()?,
                ..Default::default()
            };
            set_tip(&mut tray, &tooltip(None));
            let added = tray_enabled && Shell_NotifyIconW(NIM_ADD, &tray).as_bool();
            tracing::info!(added, hwnd = hwnd.0 as usize, "GPUI tray ready");
            Ok(Self {
                hwnd,
                tray,
                wanted: tray_enabled,
                added,
                smtc: None,
                shortcut_settings: None,
                shortcut_failures: BTreeSet::new(),
                tip_stale: false,
            })
        }
    }
}
/// The executable's `ICON` resource (`build.rs`, ID 1) at the small-icon size the tray uses.
fn app_icon() -> windows::core::Result<HICON> {
    // SAFETY: loads a shared icon from this module; shared icons are never destroyed.
    unsafe {
        let module = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        match LoadImageW(
            Some(module.into()),
            PCWSTR(1 as _),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        ) {
            Ok(icon) => Ok(HICON(icon.0)),
            Err(error) => {
                tracing::warn!(%error, "GPUI app icon unavailable; using the generic icon");
                LoadIconW(None, IDI_APPLICATION)
            }
        }
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        self.smtc.take();
        self.unregister_shortcuts();
        tracing::info!("GPUI global shortcuts unregistered");
        // SAFETY: only our successful registration/icon/window are removed.
        unsafe {
            if self.added {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray);
            }
            if HOTKEY.replace(false) {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            }

            ACTIONS.with_borrow_mut(|c| *c = None);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_actions_preserve_intent_and_reject_invalid_seeks() {
        for (action, command) in [
            (MediaAction::Play, UiCommand::SetPaused(false)),
            (MediaAction::Pause, UiCommand::SetPaused(true)),
            (MediaAction::TogglePause, UiCommand::TogglePause),
            (MediaAction::Next, UiCommand::Next),
            (MediaAction::Previous, UiCommand::Previous),
            (MediaAction::Seek(0.), UiCommand::Seek(0.)),
            (MediaAction::Seek(42.), UiCommand::Seek(42.)),
        ] {
            assert_eq!(media_command(action), Some(command));
        }
        // Level and mute stay one command, so the app admits or refuses them together.
        for (level, muted) in [
            (Some(0.), None),
            (Some(35.), None),
            (Some(100.), None),
            (None, Some(true)),
            (None, Some(false)),
            (Some(80.), Some(true)),
        ] {
            assert_eq!(
                media_command(MediaAction::Volume { level, muted }),
                Some(UiCommand::SetVolume { level, muted })
            );
        }
        for value in [f64::NAN, f64::INFINITY, -1.] {
            assert_eq!(media_command(MediaAction::Seek(value)), None);
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1., 100.5] {
            for muted in [None, Some(true)] {
                let level = Some(value);
                assert_eq!(media_command(MediaAction::Volume { level, muted }), None);
            }
        }
        let empty = MediaAction::Volume {
            level: None,
            muted: None,
        };
        assert_eq!(media_command(empty), None);
    }
}

fn shortcut_vk(key: &str) -> Option<u32> {
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(u32::from(key.as_bytes()[0].to_ascii_uppercase()));
    }
    if let Some(n) = key
        .strip_prefix('F')
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| (1..=12).contains(n))
    {
        return Some(0x70 + n - 1);
    }
    Some(match key {
        "Space" => 0x20,
        "Left" => 0x25,
        "Right" => 0x27,
        "Up" => 0x26,
        "Down" => 0x28,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Insert" => 0x2d,
        "Delete" => 0x2e,
        "Backspace" => 8,
        _ => return None,
    })
}
#[test]
fn shortcut_virtual_keys_cover_canonical_bindings() {
    for key in [
        "A",
        "1",
        "Space",
        "Left",
        "Right",
        "Up",
        "Down",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Insert",
        "Delete",
        "Backspace",
        "F1",
        "F12",
    ] {
        assert!(shortcut_vk(key).is_some());
    }
    assert_eq!(shortcut_vk("F13"), None);
    assert_eq!(shortcut_vk("Ctrl+A"), None);
}

fn allowed_auth_url(url: &str) -> bool {
    url.starts_with("https://www.last.fm/api/auth/") && !url.chars().any(char::is_control)
}
pub fn open_auth_url(url: &str) -> bool {
    allowed_auth_url(url) && shell_open(url)
}
/// Settings → About → Updates on a portable copy: the fixed GitHub Releases page.
pub fn open_releases() -> bool {
    shell_open(ytm_app_runtime::updates::RELEASES_URL)
}
fn shell_open(url: &str) -> bool {
    use windows::core::{HSTRING, PCWSTR};
    let url = HSTRING::from(url);
    // SAFETY: a validated URL is passed as a single filename, without shell parameters.
    let result = unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            w!("open"),
            &url,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    result.0 as isize > 32
}
#[test]
fn browser_dispatch_is_limited_to_existing_lastfm_auth_contract() {
    assert!(allowed_auth_url(
        "https://www.last.fm/api/auth/?api_key=dummy&token=dummy"
    ));
    for url in [
        "http://www.last.fm/api/auth/",
        "https://www.last.fm.evil/api/auth/",
        "https://www.last.fm/api/auth",
        "file:///dummy",
        "cmd /c fake",
        "https://www.last.fm/api/auth/\0bad",
        "https://www.last.fm/api/auth/\n",
    ] {
        assert!(!allowed_auth_url(url));
    }
}

#[cfg(test)]
pub(crate) fn audit_p114d_fire_global(action: ytm_app_runtime::shortcuts::Action) -> Action {
    let (tx, rx) = async_channel::bounded(2);
    SHORTCUTS.with_borrow_mut(|s| *s = vec![(120, action)]);
    ACTIONS.with_borrow_mut(|s| *s = Some(tx));
    unsafe {
        procedure(HWND::default(), WM_HOTKEY, WPARAM(120), LPARAM(0));
    }
    SHORTCUTS.with_borrow_mut(Vec::clear);
    ACTIONS.with_borrow_mut(|s| *s = None);
    let result = rx.try_recv().unwrap();
    assert!(rx.try_recv().is_err(), "one native message, one UI action");
    result
}

#[test]
fn taskbar_created_asks_to_restore_the_tray_icon() {
    let (tx, rx) = async_channel::bounded(2);
    ACTIONS.with_borrow_mut(|s| *s = Some(tx));
    // SAFETY: the procedure only enqueues for this message; HWND is unused.
    unsafe {
        let message = RegisterWindowMessageW(w!("TaskbarCreated"));
        procedure(HWND::default(), message, WPARAM(0), LPARAM(0));
    }
    ACTIONS.with_borrow_mut(|s| *s = None);
    let action = rx
        .try_recv()
        .expect("TaskbarCreated must re-add the tray icon");
    assert!(matches!(action, Action::TrayRestore));
}

#[test]
fn animation_setting_change_refreshes_system_motion() {
    let (tx, rx) = async_channel::bounded(4);
    ACTIONS.with_borrow_mut(|s| *s = Some(tx));
    // SAFETY: the procedure only enqueues or defers to DefWindowProcW; HWND is unused.
    unsafe {
        // SPI_SETDESKWALLPAPER is another setting and must not refresh motion.
        procedure(HWND::default(), WM_SETTINGCHANGE, WPARAM(0x14), LPARAM(0));
        procedure(HWND::default(), WM_SETTINGCHANGE, WPARAM(0x1043), LPARAM(0));
    }
    ACTIONS.with_borrow_mut(|s| *s = None);
    let action = rx
        .try_recv()
        .expect("SPI_SETCLIENTAREAANIMATION must refresh motion");
    assert!(matches!(action, Action::SystemMotion));
    assert!(rx.try_recv().is_err(), "one setting change, one refresh");
}

#[test]
fn failed_tray_restore_is_retried_on_the_next_taskbar_created() {
    let mut native = Native {
        hwnd: HWND::default(),
        tray: NOTIFYICONDATAW::default(),
        wanted: true,
        added: true,
        smtc: None,
        shortcut_settings: None,
        shortcut_failures: BTreeSet::new(),
        tip_stale: false,
    };
    assert!(!native.restore_with(|_| false), "a failed add is reported");
    assert!(!native.has_tray());
    assert!(
        native.restore_with(|_| true),
        "the next TaskbarCreated retries"
    );
    assert!(native.has_tray());
    // A disable whose NIM_DELETE failed leaves `added` set; TaskbarCreated must clear it so
    // close does not hide the player to a tray icon that no longer exists.
    native.wanted = false;
    assert!(
        native.restore_with(|_| false),
        "a disabled tray is not lost"
    );
    assert!(!native.has_tray());
}

#[test]
fn shell_notifications_survive_a_full_action_queue() {
    let (tx, rx) = async_channel::bounded(1);
    ACTIONS.with_borrow_mut(|s| *s = Some(tx));
    dispatch(Action::Reveal);
    // SAFETY: the procedure only enqueues for these messages; HWND is unused.
    unsafe {
        for _ in 0..2 {
            procedure(HWND::default(), taskbar_created(), WPARAM(0), LPARAM(0));
            procedure(HWND::default(), WM_SETTINGCHANGE, WPARAM(0x1043), LPARAM(0));
        }
    }
    let mut seen = Vec::new();
    while let Ok(action) = rx.try_recv() {
        seen.push(action);
        requeue_missed();
    }
    ACTIONS.with_borrow_mut(|s| *s = None);
    assert!(
        matches!(
            seen[..],
            [Action::Reveal, Action::TrayRestore, Action::SystemMotion]
        ),
        "kept once each, in order: {seen:?}"
    );
}

#[test]
fn tray_menu_commands_map_to_slint_actions() {
    let (tx, rx) = async_channel::bounded(8);
    ACTIONS.with_borrow_mut(|s| *s = Some(tx));
    // SAFETY: the procedure only enqueues for WM_COMMAND; HWND is unused.
    unsafe {
        for id in 0..=7 {
            procedure(HWND::default(), WM_COMMAND, WPARAM(id), LPARAM(0));
        }
    }
    ACTIONS.with_borrow_mut(|s| *s = None);
    let seen: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|a| format!("{a:?}"))
        .collect();
    assert_eq!(
        seen,
        [
            "Tray(ShowOrHide)",
            "Tray(MiniPlayer)",
            "Tray(TogglePause)",
            "Tray(Next)",
            "Tray(Previous)",
            "Quit"
        ]
    );
}

#[test]
fn tray_menu_matches_slint_order_and_state_labels() {
    let labels = |visible, playing| menu_items(visible, playing).map(|(_, label)| label);
    assert_eq!(
        labels(true, false),
        [
            "Hide Sillon",
            "Mini player",
            "",
            "Play",
            "Next",
            "Previous",
            "",
            "Quit"
        ]
    );
    assert_eq!(labels(false, true)[0], "Show Sillon");
    assert_eq!(labels(false, true)[3], "Pause");
    for (id, label) in menu_items(true, true) {
        assert_eq!(id == 0, label.is_empty(), "ID 0 is only a separator");
        assert_eq!(menu_action(id as usize).is_some(), id != 0);
    }
}

#[test]
fn tray_tooltip_matches_slint_and_fits_sztip() {
    assert_eq!(tooltip(None), "Sillon");
    assert_eq!(tooltip(Some("Song — Artist")), "Song — Artist · Sillon");
    // 127 units: the 9-unit suffix leaves 118 for the title.
    assert_eq!(tooltip(Some(&"x".repeat(400))).encode_utf16().count(), 127);
    // A surrogate pair is never split: "a" plus 58 notes (117 units), not 58.5.
    let notes = tooltip(Some(&format!("a{}", "🎵".repeat(200))));
    assert_eq!(notes, format!("a{} · Sillon", "🎵".repeat(58)));
    // Like Slint, combining marks count by unit and may end at the bound.
    let combining = tooltip(Some(&"e\u{301}".repeat(100)));
    assert_eq!(combining.encode_utf16().count(), 127);
    assert_eq!(tooltip(Some("a\0b")), "ab · Sillon");
    let mut tray = NOTIFYICONDATAW::default();
    for text in [notes, combining] {
        assert!(set_tip(&mut tray, &text), "a new tip is reported");
        assert!(!set_tip(&mut tray, &text), "an unchanged tip is not");
        assert_eq!(tray.szTip[127], 0, "always NUL-terminated");
        let end = tray.szTip.iter().position(|u| *u == 0).unwrap();
        assert_eq!(String::from_utf16(&tray.szTip[..end]).unwrap(), text);
    }
}

#[test]
fn track_tooltip_survives_tray_restore() {
    let mut native = Native {
        hwnd: HWND::default(),
        tray: NOTIFYICONDATAW::default(),
        wanted: true,
        added: false,
        smtc: None,
        shortcut_settings: None,
        shortcut_failures: BTreeSet::new(),
        tip_stale: false,
    };
    native.now_playing(Some("Song"), true);
    assert!(PLAYING.get(), "the menu offers Pause while playing");
    assert!(native.restore_with(|tray| {
        let end = tray.szTip.iter().position(|u| *u == 0).unwrap();
        String::from_utf16(&tray.szTip[..end]).unwrap() == "Song · Sillon"
    }));
    native.now_playing(None, false);
    assert!(!PLAYING.get());
}

#[test]
fn tray_icon_is_the_executable_app_icon() {
    // SAFETY: shared system and module icons, never destroyed.
    let generic = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap();
    assert_ne!(app_icon().unwrap(), generic);
}

#[test]
fn failed_tooltip_update_is_retried_with_the_same_text() {
    let mut native = Native {
        hwnd: HWND::default(),
        tray: NOTIFYICONDATAW::default(),
        wanted: true,
        added: true,
        smtc: None,
        shortcut_settings: None,
        shortcut_failures: BTreeSet::new(),
        tip_stale: false,
    };
    native.now_playing_with(Some("Song"), |_| false);
    let mut retried = false;
    native.now_playing_with(Some("Song"), |_| {
        retried = true;
        true
    });
    assert!(
        retried,
        "an unchanged tip is retried after a failed NIM_MODIFY"
    );
    native.now_playing_with(Some("Song"), |_| panic!("a delivered tip is not resent"));
    native.added = false;
}

#[test]
fn tray_choices_survive_a_full_action_queue_in_order() {
    let (tx, rx) = async_channel::bounded(1);
    ACTIONS.with_borrow_mut(|s| *s = Some(tx));
    dispatch(Action::Reveal);
    dispatch(Action::Tray(TrayAction::Next));
    dispatch(Action::TrayRestore);
    dispatch(Action::Tray(TrayAction::Next));
    dispatch(Action::TrayRestore);
    dispatch(Action::Quit);
    let mut seen = Vec::new();
    while let Ok(action) = rx.try_recv() {
        seen.push(action);
        requeue_missed();
    }
    ACTIONS.with_borrow_mut(|s| *s = None);
    assert!(
        matches!(
            seen[..],
            [
                Action::Reveal,
                Action::Tray(TrayAction::Next),
                Action::TrayRestore,
                Action::Tray(TrayAction::Next),
                Action::Quit
            ]
        ),
        "tray choices kept in order, not coalesced; shell notices once: {seen:?}"
    );
}
