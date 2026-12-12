//! The AppModel: owns all UI state, runs every action, and reports what changed.

#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    Shortcut(crate::shortcuts::Action),
    ShortcutEdit(crate::shortcuts::Edit),
    /// Tests open routes directly; the UI uses NavKey, Activate, SeeAll and OpenPinned.
    #[cfg(any(test, feature = "test-support"))]
    Open(Route),

    NavKey(String),
    OpenPinned(usize),
    Back,
    Forward,
    Retry,
    Chip(usize, u64),
    Activate {
        generation: u64,
        row: usize,
        card: Option<usize>,
    },
    Menu {
        generation: u64,
        row: usize,
        card: Option<usize>,
        action: String,
    },
    SeeAll(usize, u64),
    HeaderAction(usize, u64),
    NearEnd(u64),
    Organisation(String, String, String, u64),
    /// GPUI binds delayed editor actions to the displayed request. Slint uses Organisation.
    OrganisationEditor {
        action: String,
        id: String,
        value: String,
        visit: u64,
        epoch: u64,
        revision: u64,
    },
    FilterEdited(String, u64),
    FilterRetry(u64),
    SearchEdited(String),
    SearchSubmitted(String),
    SuggestionQuery(usize, u64),
    SuggestionItem(usize, u64),
    SuggestionMenu {
        generation: u64,
        index: usize,
        action: String,
    },
    ToggleMiniPlayer,
    ExpandMiniPlayer,
    MiniPlayerModeFailed {
        revision: u64,
        actual: bool,
    },
    MiniPlayerOnTop(bool),
    MiniPlayerPosition(crate::mini_player::Position),
    TogglePause,
    SetPaused(bool),
    Next,
    Previous,
    Seek(f64),
    SeekEntry {
        epoch: u64,
        entry: u64,
        seconds: f64,
    },
    /// Never unmutes by itself (docs/local-apis.md §2).
    Volume(f64),
    /// One admission for a level and/or the player's real mute, applied together. The app's
    /// sliders send `muted: Some(false)` with their level: moving them unmutes.
    SetVolume {
        level: Option<f64>,
        muted: Option<bool>,
    },
    ToggleShuffle,
    CycleRepeat,
    /// Absolute selections (playback options panel): repeated clicks on a stale snapshot land
    /// on the chosen state instead of cycling past it.
    SetShuffle(bool),
    SetRepeat(ytm_player::Repeat),
    SetSleepTimer(ytm_player::SleepTimer),
    SetTrackFade(bool),
    UndoQueueEdit {
        epoch: u64,
        token: u64,
    },
    ResumeSession {
        epoch: u64,
        token: u64,
    },
    LikeCurrent,
    ToggleQueue,
    QueueJump(usize, u64),
    QueueRemove(usize, u64),
    QueueMove(usize, usize, u64),
    QueueClear,
    PlaylistChosen(usize),
    CreatePlaylist(String),
    Duplicate(bool),
    CloseDialog,
    SignIn,
    SignOut,
    ImportCookies(String),
    AudioDevice(usize),
    Normalization(bool),
    AudioStudio(studio_model::Command),
    ListeningHistory(bool),
    LibraryIndexRefresh,
    HistoryExport,
    HistoryDelete,
    HistoryDeleteCancel,
    ShuffleMode(ytm_player::ShuffleMode),
    MediaControls(bool),
    TrayIcon(bool),
    CloseToTray(bool),
    DiscordEnabled(bool),
    DiscordWhenPaused(usize),
    LastfmEnabled(bool),
    LastfmConnect,
    LastfmCancel,
    LastfmDisconnect,
    WidgetServer(bool),
    ControlPipe(bool),
    Extension(ytm_extensions::Action),
    /// Settings → About → Updates (crate::updates).
    Update(crate::updates::Action),
    ExtensionsOpen,
    ExtensionViewError(String),
    AppearanceTheme(String),
    AppearanceAccent(String),
    AppearanceAccentSource(String),
    AppearanceDensity(String),
    AppearanceRadius(String),
    AppearanceTextScale(u16),
    AppearanceMotion(String),
    AppearanceThemeDefaults,
    AppearanceReset,
    SmartEdit(String, usize, String, u64),
    /// Nested-editor operation and page generation (GPUI only; Slint never sends it).
    SmartTree(crate::vm::smart_tree::Command, u64),
    SmartAssist(smart_assist::Command, u64),
    SmartPrompt(smart_assist::Prompt, u64),
    SmartSave(u64),
    SmartCancel(u64),
    SnapshotCompare(usize, u64),
    StatsPeriod(usize, u64),
    StatsExport,
    StatsSettings,
    Dj(String, usize, u64),
    DjPrompt(dj_prompt_model::Command),
    BannerAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    Home,
    Page,
    Library(LibraryTab),
    Settings,
    SmartEditor,
    SmartPage,
    Stats,
    SmartDj,
}

/// One full render of the page on screen ([`UiUpdate::Page`]).
///
/// # Visits: how a frontend applies a page update
///
/// A *visit* is one stay on a page, identified by [`PageView::visit`]. Only real navigation
/// starts a new visit: a new route, back or forward, a library or search tab, an account
/// switch, or an explicit filter, tag, saved-filter, sort or stats period change. The first
/// update after it is always a [`UiUpdate::Page`] carrying the new visit. Everything else that
/// renders the page again keeps the visit: opening the route on screen again (Retry, or
/// re-clicking its nav item), the fresh response after a cached or remembered copy,
/// a failed refresh, a filtered continuation, the reload after an expired continuation cursor,
/// organisation actions and their completion, library-index, history, smart-playlist and stats
/// refreshes, snapshot header actions, pins, filter retries and delete confirmations. (A
/// "see all" list whose cursor expired reopens the page it came from: that is navigation.)
///
/// - A **new** `visit`: replace the list and show it from the top. Back and forward may
///   restore a saved position instead.
/// - The **same** `visit`: update the list in place. Keep the scroll position, anchored on the
///   first visible row (match rows by identity: a track's id and set-video id, a shelf's title)
///   so rows added or removed above it do not move it, and clamp when it is gone. Keep loaded
///   artwork for rows, cards and headers whose identity and image URL are unchanged; request it
///   again only where the URL changed. A same-visit update may only change the status or
///   freshness, so compare before replacing rows.
///
/// [`UiUpdate::Append`] extends the current generation's rows; [`UiUpdate::Status`] changes the
/// status line only. Neither starts a visit. A render the shown page does not depend on (a late
/// organisation read or write for a page the user has left) is not sent at all.
#[derive(Debug, Clone, PartialEq)]
pub struct PageView {
    /// Bumped on every full page update; appends and late images for older pages are ignored.
    pub generation: u64,
    /// The visit this render belongs to; see the type's documentation. Increases only.
    pub visit: u64,
    /// A narrower, older hint (used by the Slint frontend): continuations and local metadata
    /// refreshes keep the existing scroll containers. Frontends following the visit contract
    /// can ignore it; it implies the same visit.
    pub update_in_place: bool,
    pub ready: bool,
    pub kind: PageKind,
    pub title: String,
    /// A heading to show while `title` is empty because the page is still loading: the known
    /// route name or the title of the card that opened it. Empty once the page has its data.
    pub provisional_title: String,
    pub status: String,
    pub status_kind: &'static str,
    pub show_heading: bool,
    pub chips: Vec<String>,
    pub chip_index: usize,
    pub rows: Vec<FlatRow>,
    /// Video ids among `rows` known to be liked.
    pub liked: HashSet<String>,
    /// Canonical ids of pinned playlists.
    pub pinned: HashSet<String>,
    /// Rows with a set_video_id can be removed (an editable playlist).
    pub removable: bool,
    /// The playing video id, highlighted in lists.
    pub playing: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogView {
    None,
    /// (title, subtitle) per playlist.
    AddToPlaylist(Vec<(String, String)>),
    Duplicate(String),
    Message(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsView {
    pub signed_in: bool,
    pub account_text: String,
    pub devices: Vec<String>,
    pub device_index: usize,
    pub media_controls: bool,
    pub tray: bool,
    pub close_to_tray: bool,
    pub mini_player_on_top: bool,
    pub discord_enabled: bool,
    pub discord_when_paused: usize,
    pub discord_text: String,
    pub lastfm_enabled: bool,
    pub lastfm_text: String,
    pub lastfm_action: &'static str,
    pub widget_server: bool,
    pub widget_server_text: String,
    pub control_pipe: bool,
    pub control_pipe_text: String,
    pub normalization: bool,
    pub listening_history: bool,
    pub library_index_text: String,
    pub library_index_enabled: bool,
    pub history_text: String,
    pub history_available: bool,
    pub history_confirm_delete: bool,
    pub shuffle_mode: ytm_player::ShuffleMode,
    pub discovery_has_signals: bool,
    pub volume: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiUpdate {
    Shortcuts(crate::shortcuts::Settings, bool),
    ShortcutUi(crate::shortcuts::Action),
    MiniPlayerMode {
        mini: bool,
        revision: u64,
    },
    Organisation(crate::vm::organisation::View),
    OrganisationFilter(String),
    Filter(crate::vm::filter::View),
    FilterReset,
    /// A full render of the page. Whether to apply it in place or as a new list is decided by
    /// [`PageView::visit`]; see [`PageView`] for the visit contract.
    Page(PageView),
    /// More rows for the page of `generation` (a continuation). Never a new visit: append them
    /// and keep the scroll position. Ignore it when `generation` is not the shown page's.
    Append {
        generation: u64,
        liked: HashSet<String>,
        rows: Vec<FlatRow>,
    },
    /// The status line of the page of `generation` only; never a new visit.
    Status {
        generation: u64,
        text: String,
        kind: &'static str,
    },
    Nav {
        back: bool,
        forward: bool,
        selected: &'static str,
    },
    Now(NowPlayingView),
    Position {
        position: f64,
        elapsed: String,
    },
    Queue {
        generation: u64,
        rows: Vec<QueueRowView>,
    },
    QueueOpen(bool),
    Suggestions {
        generation: u64,
        view: Option<SuggestionsView>,
    },
    Query(String),
    Banner(Option<BannerView>),
    Toast(Option<String>),
    Dialog(DialogView),
    Settings(SettingsView),
    AudioStudio(studio_model::View),
    Extensions(ytm_extensions::State),
    Updates(crate::updates::View),
    SmartEditor(crate::vm::smart_editor::Editor),
    Stats(crate::vm::stats_view::View),
    Dj(dj_model::View),
    DjPrompt(dj_prompt_model::View),
    RevealHistorySettings,
    RevealAudioStudio,
    Appearance(AppearanceView),
    Pinned(Vec<Pinned>),
    RowLiked {
        video_id: String,
        liked: bool,
    },
}

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::services::SignInError;
use tokio::sync::{broadcast, mpsc};
use tokio::task::{JoinHandle, JoinSet};
use ytm_core::browse::{LibrarySection, LikeStatus, MorePage, Suggestions};
use ytm_core::browse_service::{BrowseError, PageRequest};
use ytm_core::models::Track;
use ytm_core::session::CookieJar;
use ytm_player::{AudioDevice, Command, PlaybackEvent};

pub use crate::appearance::AppearanceView;
use crate::settings::{
    AccentSource, AppearanceSettings, Density, Pinned, Radius, Settings, canonical_playlist_id,
};
use crate::vm::actions::{self, Activation, MenuAction};
use crate::vm::likes::LikeIndex;
use crate::vm::messages::{self, BannerAction, BannerView, Health};
use crate::vm::nav::{LibraryTab, Navigator, Route};
use crate::vm::pages::{
    self, FlatRow, Freshness, HeaderAction, PAGE_MEMORY, PageData, PageMemory, PageState, Section,
};
use crate::vm::player::{Change, NowPlayingView, PlayerState, QueueRowView};
use crate::vm::ports::{AccountPort, BrowsePort, IntegrationsPort, PlayerPort, UiSink};
use crate::vm::rows::Row;
use crate::vm::search::{self, FILTERS, Suggest, SuggestionsView};

const TOAST_FOR: Duration = Duration::from_secs(4);
const SETTINGS_SAVE_DELAY: Duration = Duration::from_secs(1);
const MAX_PLAYLIST_TITLE: usize = 150;
const MAX_COOKIE_FILE: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Push,
    Replace,
    Back,
    Forward,
    Reload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Now,
    Next,
    Add,
}

enum Dialog {
    None,
    Adding {
        video_id: String,
    },
    Duplicate {
        video_id: String,
        playlist_id: String,
    },
}

#[path = "discovery_model.rs"]
mod discovery_model;
use crate::vm::filter;
#[path = "filter_model.rs"]
mod filter_model;
#[path = "organisation_model.rs"]
mod organisation_model;
#[path = "smart_model.rs"]
mod smart_model;
pub use smart_model::assist as smart_assist;
#[path = "snapshot_model.rs"]
mod snapshot_model;
#[path = "stats_model.rs"]
mod stats_model;

#[path = "dj_model.rs"]
pub mod dj_model;
#[path = "dj_prompt_model.rs"]
pub mod dj_prompt_model;
#[path = "shortcut_model.rs"]
mod shortcut_model;
#[path = "studio_model.rs"]
pub mod studio_model;

const PLAYBACK_SYNC_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackFence {
    Ready,
    Fenced,
    Awaiting { epoch: u64, token: u64 },
}

enum Internal {
    PlaybackAcknowledged {
        epoch: u64,
        token: u64,
        snapshot: Option<ytm_player::controller::PlaybackSnapshot>,
    },
    Dj(dj_model::Event),
    DjPrompt(dj_prompt_model::Event),
    FilterDue {
        epoch: u64,
        edit: u64,
    },
    Organisation(organisation_model::Event),
    Smart(smart_model::Event),
    Stats(stats_model::Event),
    Discovery(discovery_model::Event),
    Snapshot(snapshot_model::Event),
    HistoryActionDone,
    Page {
        epoch: u64,
        seq: u64,
        route: Route,
        result: Result<PageData, BrowseError>,
    },
    More {
        epoch: u64,
        seq: u64,
        ticket: u64,
        /// Pagination-progress owner only; never consulted for result acceptance.
        progress: u64,
        cursor: String,
        result: Result<MorePage, BrowseError>,
    },
    SuggestDue {
        epoch: u64,
        seq: u64,
        query: String,
    },
    Suggestions {
        epoch: u64,
        seq: u64,
        result: Result<Suggestions, BrowseError>,
    },
    LikeStatus {
        epoch: u64,
        version: u64,
        video_id: String,
        result: Result<Option<LikeStatus>, BrowseError>,
    },
    /// The status lookup of a click on an unknown song, bound to its like version.
    LikeResolved {
        epoch: u64,
        version: u64,
        video_id: String,
        result: Result<Option<LikeStatus>, BrowseError>,
    },
    LikeDone {
        epoch: u64,
        version: u64,
        video_id: String,
        liked: bool,
        result: Result<(), BrowseError>,
    },
    Tracks {
        epoch: u64,
        result: Result<PageData, BrowseError>,
        cached: Option<PageData>,
        partial: bool,
        how: How,
    },
    Playlists {
        epoch: u64,
        result: Result<PageData, BrowseError>,
    },
    Done {
        epoch: u64,
        toast: String,
        result: Result<(), BrowseError>,
        reload: bool,
    },
    SignedIn(Result<(), SignInFailure>),
    SignedOut(Result<(), String>),
    ToastExpired(u64),
    SaveSettings(u64),
}

enum AccountOperation {
    SignIn(Option<String>),
    SignOut,
}

enum SignInFailure {
    Window(String),
    File(String),
    Account(SignInError),
}

pub struct AppModel<B, P, A, U> {
    browse: Arc<B>,
    player: Arc<P>,
    account: Arc<A>,
    ui: Arc<U>,
    settings: Settings,
    /// The player's mute as of the last applied command or report, so queued commands see
    /// the effect of earlier ones before the player reports it.
    muted: bool,
    mini_mode: bool,
    mini_revision: u64,
    integrations: Option<Arc<dyn IntegrationsPort>>,
    extensions: Option<Arc<dyn crate::extensions::ExtensionsPort>>,
    updates: Option<Arc<dyn crate::updates::UpdatesPort>>,
    /// Serial of the last update notice shown as a toast.
    update_notice: u64,
    history: Option<Arc<dyn crate::vm::ports::ListeningHistoryPort>>,
    history_confirm: Option<(Option<u64>, String)>,
    organisation: organisation_model::State,
    smart: smart_model::State,
    filter: crate::vm::filter::State,
    /// (progress serial, generation) of the continuation whose progress is shown.
    more_progress: Option<(u64, u64)>,
    more_serial: u64,
    stats: stats_model::State,
    discovery: discovery_model::State,
    snapshots: snapshot_model::State,
    dj: dj_model::State,
    ai: Arc<crate::ai::Service>,
    dj_prompt: dj_prompt_model::State,
    studio: studio_model::State,
    settings_path: Option<PathBuf>,
    commands: mpsc::UnboundedReceiver<UiCommand>,
    bounded_commands: Option<mpsc::Receiver<UiCommand>>,
    internal: mpsc::UnboundedSender<Internal>,
    internal_rx: mpsc::UnboundedReceiver<Internal>,
    nav: Navigator,
    memory: PageMemory,
    page: PageState,
    generation: u64,
    /// See [`PageView::visit`].
    visit: u64,
    /// When the current load started, until its first content is shown (`browse_perf`).
    visit_started: Option<std::time::Instant>,
    /// The title of the card or row that opened a route, its provisional heading while it loads.
    provisional: Option<(Route, String)>,
    queue_generation: u64,
    suggestion_generation: u64,
    seq: u64,
    likes: LikeIndex,
    playing: PlayerState,
    suggest: Suggest,
    suggestions: Option<SuggestionsView>,
    health: Health,
    banner: Option<Option<BannerView>>,
    queue_open: bool,
    dialog: Dialog,
    playlists: Vec<(String, String)>,
    devices: Vec<AudioDevice>,
    toast_seq: u64,
    save_seq: u64,
    busy_account: bool,
    epoch: u64,
    playback_fence: PlaybackFence,
    playback_sync: Option<(u64, u64)>,
    playback_sync_token: u64,
    playback_retry: bool,
    playback_events: Option<broadcast::Receiver<PlaybackEvent>>,
    like_versions: HashMap<String, u64>,
    // Keys identify user-owned likes for this account epoch; passive data cannot replace them.
    like_intent: HashMap<String, bool>,
    like_inflight: HashMap<String, bool>,
    /// Songs whose only knowledge came from a disk-cached Liked listing (the cache fills
    /// unknowns only). A fresh listing or status answer confirms them; a fresh first page
    /// without them forgets them (they may have been unliked elsewhere).
    unconfirmed_likes: HashSet<String>,
    /// Songs clicked while unknown, each bound to the like version its status lookup carries.
    like_resolving: HashMap<String, u64>,
    /// Songs written from a still-unknown state (no status answer); a failed write makes
    /// them unknown again instead of pinning a guessed "not liked".
    like_guessed: HashSet<String>,
    /// The row a Like was clicked on, until its write settles: an open Liked Music page lists
    /// it at once even when the song is not playing or queued (LS-R3-002).
    like_rows: HashMap<String, Row>,
    mutations: usize,
    pending_account: Option<AccountOperation>,
    tasks: JoinSet<()>,
    account_task: Option<JoinHandle<Internal>>,
    collection_tasks: Vec<tokio::task::AbortHandle>,
}

impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    pub fn new(
        browse: Arc<B>,
        player: Arc<P>,
        account: Arc<A>,
        ui: Arc<U>,
        settings: Settings,
        settings_path: Option<PathBuf>,
    ) -> (Self, mpsc::UnboundedSender<UiCommand>) {
        let (tx, commands) = mpsc::unbounded_channel();
        let (internal, internal_rx) = mpsc::unbounded_channel();
        // Audio is applied before subscribing; its initial Volume event may already be gone.
        let mut playing = PlayerState::default();
        playing.apply(
            &PlaybackEvent::Volume(settings.volume),
            &LikeIndex::default(),
        );
        let model = Self {
            browse,
            player,
            account,
            ui,
            settings,
            muted: false,
            mini_mode: false,
            mini_revision: 0,
            integrations: None,
            extensions: None,
            updates: None,
            update_notice: 0,
            history: None,
            history_confirm: None,
            organisation: organisation_model::State::default(),
            smart: smart_model::State::default(),
            more_progress: None,
            more_serial: 0,
            filter: crate::vm::filter::State {
                pages: 1,
                ..Default::default()
            },
            stats: stats_model::State::default(),
            discovery: discovery_model::State::default(),
            snapshots: snapshot_model::State::default(),
            dj: dj_model::State::default(),
            ai: Arc::default(),
            dj_prompt: dj_prompt_model::State::default(),
            studio: studio_model::State::default(),
            settings_path,
            commands,
            bounded_commands: None,
            internal,
            internal_rx,
            nav: Navigator::new(),
            memory: PageMemory::new(PAGE_MEMORY),
            page: PageState::loading(Route::Home),
            generation: 0,
            visit: 0,
            visit_started: None,
            provisional: None,
            queue_generation: 0,
            suggestion_generation: 0,
            seq: 0,
            likes: LikeIndex::default(),
            playing,
            suggest: Suggest::default(),
            suggestions: None,
            health: Health::default(),
            banner: None,
            queue_open: false,
            dialog: Dialog::None,
            playlists: Vec::new(),
            devices: Vec::new(),
            toast_seq: 0,
            save_seq: 0,
            busy_account: false,
            epoch: 0,
            playback_fence: PlaybackFence::Ready,
            playback_sync: None,
            playback_sync_token: 0,
            playback_retry: false,
            playback_events: None,
            like_versions: HashMap::new(),
            like_intent: HashMap::new(),
            like_inflight: HashMap::new(),
            unconfirmed_likes: HashSet::new(),
            like_resolving: HashMap::new(),
            like_guessed: HashSet::new(),
            like_rows: HashMap::new(),
            mutations: 0,
            pending_account: None,
            tasks: JoinSet::new(),
            account_task: None,
            collection_tasks: Vec::new(),
        };
        (model, tx)
    }

    pub fn with_integrations(mut self, port: Arc<dyn IntegrationsPort>) -> Self {
        self.integrations = Some(port);
        self
    }

    pub fn with_extensions(mut self, port: Arc<dyn crate::extensions::ExtensionsPort>) -> Self {
        self.extensions = Some(port);
        self
    }

    fn push_extensions(&mut self) {
        if let Some(port) = &self.extensions {
            let state = port.state().borrow().clone();
            if state.preferences != self.settings.extensions {
                self.settings.extensions = state.preferences.clone();
                self.save_settings_now();
            }
            self.ui.send(UiUpdate::Extensions(state));
        }
    }

    pub fn with_updates(mut self, port: Arc<dyn crate::updates::UpdatesPort>) -> Self {
        self.updates = Some(port);
        self
    }

    /// One toast per notice serial ("Sillon <v> is available", once per version per run).
    fn push_updates(&mut self) {
        let Some(port) = &self.updates else { return };
        let view = port.state().borrow().clone();
        if let Some((serial, text)) = &view.notice
            && *serial > self.update_notice
        {
            self.update_notice = *serial;
            let text = text.clone();
            self.toast(text);
        }
        self.ui.send(UiUpdate::Updates(view));
    }

    pub fn with_history(mut self, port: Arc<dyn crate::vm::ports::ListeningHistoryPort>) -> Self {
        self.history = Some(port);
        self
    }

    /// Replace the legacy command input with a backpressured frontend input.
    pub fn with_command_receiver(mut self, receiver: mpsc::Receiver<UiCommand>) -> Self {
        self.commands.close();
        self.bounded_commands = Some(receiver);
        self
    }

    pub async fn run(mut self) {
        let mut extension_status = self.extensions.as_ref().map(|port| port.state());
        self.push_extensions();
        let mut update_status = self.updates.as_ref().map(|port| port.state());
        self.push_updates();
        let mut smart_changes = self.history.as_ref().map(|port| port.changes());
        let mut library_status = self.history.as_ref().map(|port| port.library_status());
        let mut history_status = self.history.as_ref().map(|port| port.status());
        let mut integration_status = self.integrations.as_ref().map(|port| port.status());
        let mut events = self.player.subscribe();
        let mut stopped = None;
        let mut at_boundary = false;
        let mut status = self.account.bridge_status();
        let (mut events_open, mut status_open) = (true, true);
        self.health.signed_in = self.account.signed_in().await;
        self.discovery_sync();
        self.dj_sync();
        self.health.bridge = (&*status.borrow()).into();
        self.push_settings();
        self.ui.send(UiUpdate::Pinned(self.settings.pinned.clone()));
        self.ui.send(UiUpdate::QueueOpen(false));
        self.push_banner();
        self.player.send(Command::Restore);
        self.open(Route::Home, Open::Reload);
        loop {
            // Superseded, failed and timed-out attempts resume the same receiver.
            if stopped != self.playback_sync {
                stopped = None;
                at_boundary = false;
            }
            tokio::select! {
                result = async { extension_status.as_mut().unwrap().changed().await }, if extension_status.is_some() => {
                    if result.is_ok() { self.push_extensions(); } else { extension_status = None; }
                },
                result = async { update_status.as_mut().unwrap().changed().await }, if update_status.is_some() => {
                    if result.is_ok() { self.push_updates(); } else { update_status = None; }
                },
                command = async {
                    match &mut self.bounded_commands {
                        Some(receiver) => receiver.recv().await,
                        None => self.commands.recv().await,
                    }
                } => match command {
                    Some(command) => self.command(command),
                    None => break,
                },
                Some(mut message) = self.internal_rx.recv() => {
                    let mut retry = None;
                    if let Internal::PlaybackAcknowledged { epoch, token, snapshot } = &mut message
                        && *epoch == self.epoch && self.playback_sync == Some((*epoch, *token))
                        && snapshot.is_some() {
                        // Install this snapshot only if we can stop at its exact boundary.
                        for _ in 0..if at_boundary { 0 } else { events.len().min(257) } {
                            match events.try_recv() {
                                Ok(PlaybackEvent::SnapshotBoundary(t)) if t == *token => {
                                    at_boundary = true;
                                    break;
                                }
                                Ok(event) => self.playback(event),
                                Err(broadcast::error::TryRecvError::Lagged(_)) => {},
                                Err(_) => break,
                            }
                        }
                        if !at_boundary {
                            // Lag may overwrite the marker too. Keep O, consume its surviving
                            // events once, and retry at a fresh boundary instead of rolling back.
                            *snapshot = None;
                            self.playback_retry = true;
                            self.ui.send(UiUpdate::Toast(Some("Playback synchronization delayed by overload; retrying.".into())));
                            retry = Some(self.playback_fence == PlaybackFence::Awaiting { epoch: *epoch, token: *token });
                        }
                        stopped = None;
                        at_boundary = false;
                    }
                    self.internal(message);
                    if let Some(receiver) = self.playback_events.take() {
                        events = receiver;
                        events_open = true;
                    }
                    if let Some(reveal) = retry { self.resync_playback(reveal); }
                },
                Some(_) = self.tasks.join_next(), if !self.tasks.is_empty() => {},
                result = async { self.account_task.as_mut().unwrap().await }, if self.account_task.is_some() => {
                    self.account_task = None;
                    // Consume the deferred watch versions before the result replays current state.
                    if let Some(watch) = &mut history_status { watch.borrow_and_update(); }
                    if let Some(watch) = &mut library_status { watch.borrow_and_update(); }
                    if let Some(watch) = &mut smart_changes { watch.borrow_and_update(); }
                    match result {
                        Ok(message) => self.internal(message),
                        Err(_) => {
                            self.busy_account = false;
                            self.ui.send(UiUpdate::Shortcuts(self.settings.shortcuts.clone(), false));
                            self.ui.send(UiUpdate::Dialog(DialogView::Message("The account operation stopped unexpectedly.".into())));
                            self.discovery_sync();
                            self.dj_sync();
                            self.push_settings();
                        }
                    }
                    self.smart_changed(); self.stats_changed(); self.organisation_changed(); self.snapshots_changed(); self.dj_changed();
                },
                event = events.recv(), if events_open && stopped.is_none() => match event {
                    Ok(PlaybackEvent::SnapshotBoundary(token)) if self.playback_sync == Some((self.epoch, token)) => {
                        stopped = self.playback_sync;
                        at_boundary = true;
                    },
                    Ok(event) => self.playback(event),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        self.resync_playback(false);
                        // The overwritten range might include our marker; do not read past it.
                        stopped = self.playback_sync;
                    },
                    Err(broadcast::error::RecvError::Closed) => events_open = false,
                },
                changed = async { smart_changes.as_mut().unwrap().changed().await }, if smart_changes.is_some() && !self.busy_account => {
                    if changed.is_ok() { self.discovery_changed(); self.smart_changed(); self.stats_changed(); self.organisation_changed(); self.snapshots_changed(); self.dj_changed(); } else { smart_changes = None; }
                }
                changed = async { library_status.as_mut().unwrap().changed().await }, if library_status.is_some() && !self.busy_account => {
                    if changed.is_ok() { self.push_settings(); self.smart_changed(); self.stats_changed(); self.organisation_changed(); self.snapshots_changed(); self.dj_changed(); } else { library_status = None; }
                }
                changed = async { history_status.as_mut().unwrap().changed().await }, if history_status.is_some() && !self.busy_account => {
                    if changed.is_ok() { self.discovery_sync(); self.dj_sync(); self.push_settings(); self.smart_changed(); self.stats_changed(); self.organisation_changed(); self.snapshots_changed(); self.dj_changed(); }
                    else { history_status = None; }
                },
                changed = async { integration_status.as_mut().unwrap().changed().await }, if integration_status.is_some() => {
                    if changed.is_ok() { self.push_settings(); }
                    else { integration_status = None; }
                },
                changed = status.changed(), if status_open => match changed {
                    Ok(()) => {
                        self.health.bridge = (&*status.borrow_and_update()).into();
                        self.push_banner();
                    }
                    Err(_) => status_open = false,
                },
            }
        }
        self.account.cancel_login();
        if let Some(mut task) = self.account_task.take() {
            let mut cancel = tokio::time::interval(Duration::from_millis(50));
            loop {
                tokio::select! {
                    _ = &mut task => break,
                    // The window can register its cancel handle after shutdown starts.
                    _ = cancel.tick() => self.account.cancel_login(),
                }
            }
        }
        self.dj_shutdown();
        self.tasks.abort_all();
        while self.tasks.join_next().await.is_some() {}
        self.save_settings_now();
    }

    // ---------- small helpers ----------

    fn spawn<F>(&mut self, work: F)
    where
        F: std::future::Future<Output = Internal> + Send + 'static,
    {
        let tx = self.internal.clone();
        self.tasks.spawn(async move {
            let _ = tx.send(work.await);
        });
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        self.ui.send(UiUpdate::Toast(Some(text.into())));
        self.spawn(async move {
            tokio::time::sleep(TOAST_FOR).await;
            Internal::ToastExpired(seq)
        });
    }

    fn push_banner(&mut self) {
        let banner = self.health.banner();
        if self.banner.as_ref() != Some(&banner) {
            self.banner = Some(banner.clone());
            self.ui.send(UiUpdate::Banner(banner));
        }
    }

    fn push_suggestions(&mut self) {
        self.suggestion_generation += 1;
        self.ui.send(UiUpdate::Suggestions {
            generation: self.suggestion_generation,
            view: self.suggestions.clone(),
        });
    }

    fn push_nav(&self) {
        self.ui.send(UiUpdate::Nav {
            back: self.nav.can_back(),
            forward: self.nav.can_forward(),
            selected: self.nav.current().nav_key(),
        });
    }

    fn appearance_changed(&mut self) {
        self.settings.appearance.sanitize();
        self.save_settings_later();
        self.ui.send(UiUpdate::Appearance(AppearanceView::from(
            &self.settings.appearance,
        )));
    }

    fn save_settings_later(&mut self) {
        self.save_seq += 1;
        let seq = self.save_seq;
        self.spawn(async move {
            tokio::time::sleep(SETTINGS_SAVE_DELAY).await;
            Internal::SaveSettings(seq)
        });
    }

    fn save_settings_now(&self) {
        if let Some(path) = &self.settings_path {
            let error = self.settings.save(path).err().map(|e| e.kind());
            if let Some(kind) = error {
                tracing::warn!(?kind, "could not save settings");
            }
            let wanted = self.settings.audio_device.as_deref().unwrap_or("auto");
            let index = self
                .devices
                .iter()
                .position(|d| d.name == wanted)
                .unwrap_or(0);
            self.ui.settings_saved(&self.settings, index, error);
        }
    }

    fn flat(&self) -> Vec<FlatRow> {
        if let Some(rows) = self.organisation_flat() {
            return rows;
        }
        pages::flatten(&self.page.sections)
            .into_iter()
            .filter(|row| self.filter.matcher.visible(row))
            .collect()
    }

    fn row_at(&self, row: usize, card: Option<usize>) -> Option<(Row, Option<(usize, usize)>)> {
        match (self.flat().get(row)?, card) {
            (
                FlatRow::Row {
                    row,
                    section,
                    index,
                },
                None,
            ) => Some((row.clone(), Some((*section, *index)))),
            (FlatRow::Cards { cards, .. }, Some(c)) => cards.get(c).map(|r| (r.clone(), None)),
            _ => None,
        }
    }

    // ---------- pages ----------

    fn liked_ids(&self, rows: &[FlatRow]) -> HashSet<String> {
        rows.iter()
            .flat_map(|r| match r {
                FlatRow::Row { row, .. } => vec![row.id.clone()],
                FlatRow::Cards { cards, .. } => cards.iter().map(|c| c.id.clone()).collect(),
                _ => vec![],
            })
            .filter(|id| self.likes.get(id) == Some(true))
            .collect()
    }

    /// Starts a new visit (see [`PageView::visit`]): the next render shows its page from the
    /// top. Only real navigation and explicit filter, tag or sort changes call this.
    pub(super) fn new_visit(&mut self) {
        self.visit += 1;
    }

    /// Renders the current page within the current visit.
    fn render_page(&mut self) {
        self.render_page_update(false);
    }

    /// Renders the current page within the current visit; `update_in_place` is the narrower
    /// [`PageView::update_in_place`] hint.
    fn render_page_update(&mut self, update_in_place: bool) {
        self.organisation_sync();
        self.snapshot_header_actions();
        self.filter_pump();
        self.ui
            .send(UiUpdate::Organisation(self.organisation_view()));
        self.generation += 1;
        let route = self.page.route.clone();
        let (chips, chip_index) = match &route {
            Route::Search { filter, .. } => (
                FILTERS.iter().map(|(l, _)| (*l).to_owned()).collect(),
                search::filter_index(*filter),
            ),
            Route::Library(tab) => (
                LibraryTab::ALL
                    .iter()
                    .map(|t| t.label().to_owned())
                    .collect(),
                tab.index(),
            ),
            _ => (Vec::new(), 0),
        };
        let rows = self.flat();
        if self.visit_started.is_some()
            && rows
                .iter()
                .any(|r| !matches!(r, FlatRow::Status(_) | FlatRow::Warning(_)))
            && let Some(started) = self.visit_started.take()
        {
            tracing::info!(target: "browse_perf", visit = self.visit, ms = started.elapsed().as_millis() as u64, freshness = ?self.page.freshness, "first content shown");
        }
        tracing::debug!(target: "browse_perf", visit = self.visit, generation = self.generation, rows = rows.len(), update_in_place, "ui enqueue");
        self.ui.send(UiUpdate::Filter(self.filter_view(&rows)));
        let liked = self.liked_ids(&rows);
        let pinned = self
            .settings
            .pinned
            .iter()
            .map(|p| canonical_playlist_id(&p.id).to_owned())
            .chain(self.organisation_folder_pins())
            .collect();
        self.ui.send(UiUpdate::Page(PageView {
            generation: self.generation,
            visit: self.visit,
            update_in_place,
            ready: route == Route::Home
                && (matches!(
                    self.page.freshness,
                    Freshness::Failed(_) | Freshness::Offline { .. }
                ) || (matches!(
                    self.page.freshness,
                    Freshness::Cached { .. } | Freshness::Fresh
                ) && self
                    .page
                    .sections
                    .iter()
                    .any(|s| !matches!(s, Section::Status(_))))),
            kind: if let Route::Library(tab) = route {
                PageKind::Library(tab)
            } else if route == Route::Home {
                PageKind::Home
            } else if route == Route::SmartDj {
                PageKind::SmartDj
            } else if route == Route::Stats {
                PageKind::Stats
            } else if matches!(route, Route::SmartPlaylistEdit(_)) {
                PageKind::SmartEditor
            } else if matches!(
                route,
                Route::SmartPlaylist(_)
                    | Route::PlaylistHistory(_)
                    | Route::PlaylistSnapshot { .. }
            ) {
                PageKind::SmartPage
            } else if route == Route::Settings {
                PageKind::Settings
            } else {
                PageKind::Page
            },
            title: self.page.title.clone(),
            provisional_title: if self.page.title.is_empty() {
                self.page.provisional_title.clone()
            } else {
                String::new()
            },
            status: self.page.status_text(ytm_core::now_unix()),
            status_kind: self.page.freshness.status_kind(self.health.offline),
            show_heading: route != Route::Stats && self.page.show_heading(),
            chips,
            chip_index,
            rows,
            liked,
            pinned,
            removable: self.page.editable,
            playing: self
                .playing
                .now()
                .has_track
                .then(|| self.playing.now().video_id.clone()),
        }));
    }

    fn open(&mut self, route: Route, how: Open) {
        // Reloading the page on screen (Retry, an edit to it, or opening the current route again,
        // such as re-clicking its nav item) is not navigation. Classify it before the history
        // changes: a reload of the page on screen sends only its status until the response, so a
        // visit it started would reach the frontend late.
        let reloads = match how {
            Open::Reload => true,
            Open::Push => route == *self.nav.current(),
            Open::Replace | Open::Back | Open::Forward => false,
        };
        if !(reloads && route == self.page.route) {
            self.new_visit();
            let movement = match how {
                Open::Back => super::ports::Navigation::Back,
                Open::Forward => super::ports::Navigation::Forward,
                Open::Replace => super::ports::Navigation::Replace,
                _ => super::ports::Navigation::Push,
            };
            self.ui.navigation(self.visit, movement);
        }
        self.visit_started = Some(std::time::Instant::now());
        tracing::info!(target: "browse_perf", visit = self.visit, route = route.nav_key(), how = ?how, "visit started");
        self.organisation_leave();
        self.dj_leave(&route);
        self.reset_filter();
        self.suggest.cancel();
        if self.suggestions.take().is_some() {
            self.push_suggestions();
        }
        if !matches!(self.page.freshness, Freshness::Loading) {
            self.memory.put(self.page.clone());
        }
        let mut reload = how == Open::Reload;
        match how {
            Open::Push => reload |= !self.nav.go(route.clone()),
            Open::Replace => self.nav.replace(route.clone()),
            Open::Back | Open::Forward | Open::Reload => {}
        }
        self.push_nav();
        self.smart_leave_assistant();
        self.smart_invalidate();
        self.stats_invalidate();
        self.snapshot_invalidate();
        if self.open_folder(&route) {
            return;
        }
        if self.open_snapshots(&route) {
            return;
        }
        if self.open_dj(&route) {
            return;
        }
        if self.open_stats(&route) {
            return;
        }
        if self.open_smart(&route) {
            return;
        }
        if route == Route::Settings {
            self.seq += 1;
            self.page = PageState {
                freshness: Freshness::Fresh,
                title: "Settings".into(),
                ..PageState::loading(Route::Settings)
            };
            self.page.editable = false;
            self.render_page();
            self.push_settings();
            return;
        }
        if !reload && let Some(remembered) = self.memory.get(&route).cloned() {
            tracing::info!(target: "browse_perf", visit = self.visit, "memory cache hit");
            self.seq += 1;
            self.page = remembered;
            let likes = &self.likes;
            self.page
                .retain_provisional(|id| likes.get(id) == Some(true));
            self.render_page();
            if matches!(how, Open::Back | Open::Forward) && !self.page.reload_on_return {
                return;
            }
        }
        self.load(route);
    }

    fn load(&mut self, route: Route) {
        self.cancel_filter_load();
        self.organisation_listing_started(&route);
        if self.open_folder(&route) {
            return;
        }
        if self.open_snapshots(&route) {
            return;
        }
        if self.open_dj(&route) {
            return;
        }
        if self.open_stats(&route) {
            return;
        }
        if self.open_smart(&route) {
            return;
        }
        let epoch = self.epoch;
        self.seq += 1;
        let seq = self.seq;
        let provisional = self.provisional.take();
        // A retry or reload of the same route keeps the heading it was opened with until its
        // data arrives (account switches clear it).
        let kept = (self.page.route == route && self.page.title.is_empty())
            .then(|| self.page.provisional_title.clone())
            .filter(|title| !title.trim().is_empty());
        if self.page.route != route
            || matches!(
                self.page.freshness,
                Freshness::Failed(_) | Freshness::Loading
            )
        {
            let mut page = PageState::loading(route.clone());
            page.provisional_title = match provisional {
                Some((target, title)) if target == route && !title.trim().is_empty() => title,
                _ => kept.unwrap_or_else(|| pages::provisional_title(&route)),
            };
            let lookup = std::time::Instant::now();
            let cached = route
                .request()
                .and_then(|req| self.browse.cached_page(&req));
            tracing::info!(target: "browse_perf", visit = self.visit, hit = cached.is_some(), ms = lookup.elapsed().as_millis() as u64, "disk cache lookup");
            if let Some((data, fetched_at)) = cached {
                let mapping = std::time::Instant::now();
                self.fill_from(&mut page, &data, true);
                tracing::info!(target: "browse_perf", visit = self.visit, ms = mapping.elapsed().as_millis() as u64, "mapping (cached)");
                page.cursor = None;
                page.freshness = Freshness::Cached {
                    fetched_at,
                    refreshing: true,
                };
            }
            self.page = page;
            self.render_page();
        } else {
            self.page.freshness = match self.page.freshness {
                Freshness::Cached { fetched_at, .. } => Freshness::Cached {
                    fetched_at,
                    refreshing: true,
                },
                _ => Freshness::Cached {
                    fetched_at: ytm_core::now_unix(),
                    refreshing: true,
                },
            };
            self.ui.send(UiUpdate::Status {
                generation: self.generation,
                text: self.page.status_text(ytm_core::now_unix()),
                kind: self.page.freshness.status_kind(self.health.offline),
            });
        }
        let (browse, account) = (self.browse.clone(), self.account.clone());
        let visit = self.visit;
        self.spawn(async move {
            let session = std::time::Instant::now();
            if let Err(e) = account.ensure_session().await {
                tracing::debug!(kind = ?e.kind(), "session not applied yet");
            }
            let session_wait_ms = session.elapsed().as_millis() as u64;
            let round_trip = std::time::Instant::now();
            let result = match &route {
                Route::Search { query, filter } => browse.search_page(query, *filter).await,
                Route::More { cursor, .. } => browse.more_page(cursor).await.map(PageData::More),
                other => match other.request() {
                    Some(req) => browse.fetch_page(&req).await,
                    None => Err(BrowseError::Decode("no page for this route".into())),
                },
            };
            // The round trip includes decoding and the disk cache write, which the browse
            // service logs under the same target.
            tracing::info!(target: "browse_perf", visit, session_wait_ms, round_trip_ms = round_trip.elapsed().as_millis() as u64, ok = result.is_ok(), "page fetched");
            Internal::Page {
                epoch,
                seq,
                route,
                result,
            }
        });
        self.ui
            .send(UiUpdate::Filter(self.filter_view(&self.flat())));
    }

    fn fill(&mut self, page: &mut PageState, data: &PageData) {
        self.fill_from(page, data, false);
    }

    fn fill_from(&mut self, page: &mut PageState, data: &PageData, cached: bool) {
        let pinned = match &page.route {
            Route::Playlist(id) => self.settings.is_pinned(id),
            _ => false,
        };
        let (title, sections) = pages::build(&page.route, data, pinned);
        page.title = title;
        page.sections = sections;
        page.provisional_likes.clear();
        if page.route == Route::Library(LibraryTab::Playlists) {
            let mut remaining = filter::MAX_ROWS;
            for section in &mut page.sections {
                if let Section::Cards(rows) | Section::Rows { rows, .. } = section {
                    let take = rows.len().min(remaining);
                    page.incomplete |= take < rows.len();
                    rows.truncate(take);
                    remaining -= take;
                }
            }
        }
        if let Route::Playlist(id) = &page.route
            && let Some(Section::Header(header)) = page.sections.first()
            && let Some(thumbnail) = header.thumbnail.as_ref()
            && crate::images::sized_url(thumbnail, 1, 1).is_some()
            && let Some(pin) = self.settings.pinned.iter_mut().find(|pin| {
                canonical_playlist_id(&pin.id) == canonical_playlist_id(id)
                    && pin.thumbnail.is_none()
            })
        {
            pin.thumbnail = Some(thumbnail.clone());
            self.save_settings_now();
            self.ui.send(UiUpdate::Pinned(self.settings.pinned.clone()));
        }
        page.cursor = data.cursor().map(str::to_owned);
        page.requested = None;
        if let PageData::Playlist(p) = data {
            page.editable = p.editable;
            page.playlist_id = Some(canonical_playlist_id(&p.id).to_owned());
            if canonical_playlist_id(&p.id) == "LM" {
                let ids = p.entries.iter().map(|e| e.track.video_id.as_str());
                if cached {
                    self.learn_cached(ids);
                } else {
                    self.learn_passive(ids);
                }
            }
        } else {
            page.editable = false;
        }
    }

    fn page_result(&mut self, seq: u64, route: Route, result: Result<PageData, BrowseError>) {
        if seq != self.seq || route != self.page.route {
            return; // a newer navigation owns the screen (Review Focus 1)
        }
        match result {
            Ok(data) => {
                let mapping = std::time::Instant::now();
                let mut page = PageState::loading(route);
                self.fill(&mut page, &data);
                self.confirm_cached_likes(&data);
                let likes = &self.likes;
                page.carry_provisional(&self.page, |id| likes.get(id) == Some(true));
                tracing::info!(target: "browse_perf", visit = self.visit, ms = mapping.elapsed().as_millis() as u64, "mapping");
                page.freshness = Freshness::Fresh;
                self.page = page;
                self.filter.pages = 1;
                self.filter.capped = false;
                self.filter.failed = false;
                self.render_page();
            }
            Err(BrowseError::CursorExpired) if matches!(route, Route::More { .. }) => {
                let Route::More { origin, .. } = route else {
                    unreachable!()
                };
                self.toast("This list expired. Reopened its page.");
                self.open(*origin, Open::Replace);
            }
            Err(e) => {
                self.filter.failed = true;
                let fetched_at = match self.page.freshness {
                    Freshness::Cached { fetched_at, .. } => Some(fetched_at),
                    _ => None,
                };
                let has_content = !self.page.sections.is_empty();
                if matches!(e, BrowseError::CursorExpired) {
                    self.toast(messages::error_text(&e));
                }
                self.page.freshness = match (has_content, messages::is_offline(&e)) {
                    (true, true) => Freshness::Offline { fetched_at },
                    (true, false) => {
                        self.toast(messages::error_text(&e));
                        Freshness::Cached {
                            fetched_at: fetched_at.unwrap_or_else(ytm_core::now_unix),
                            refreshing: false,
                        }
                    }
                    (false, _) => {
                        self.page.sections = vec![Section::Status(messages::error_text(&e))];
                        Freshness::Failed(String::new())
                    }
                };
                self.render_page();
            }
        }
        self.push_banner();
    }

    fn near_end(&mut self) {
        if self.filter.active()
            || self.organisation_auto_load()
            || (self.page.route == Route::Library(LibraryTab::Playlists)
                && (self.filter.capped || self.page.incomplete))
        {
            return;
        }
        let Some(cursor) = self.page.begin_more() else {
            return;
        };
        self.start_more(cursor);
    }

    fn more_result(&mut self, seq: u64, cursor: String, result: Result<MorePage, BrowseError>) {
        if seq != self.seq {
            return;
        }
        let mut result = result;
        // A song already shown at the top as just liked is not listed twice, on either append
        // path, and does not count against the filter budget (LS-R3-003).
        if let Ok(more) = &mut result {
            let provisional = &self.page.provisional_likes;
            more.entries
                .retain(|e| !provisional.contains(&e.track.video_id));
        }
        self.filter.task = None;
        if matches!(result, Err(BrowseError::CursorExpired))
            && (!self.filter.active() || self.page.route == Route::Library(LibraryTab::Playlists))
        {
            self.toast(messages::error_text(&BrowseError::CursorExpired));
            self.filter.failed = false;
            let route = self.page.route.clone();
            self.page.freshness = Freshness::Loading;
            self.load(route);
            return;
        }
        if self.filter.active() || self.page.route == Route::Library(LibraryTab::Playlists) {
            self.filter_more(cursor, result);
            return;
        }
        match result {
            Ok(more) => {
                let playlist = match &self.page.route {
                    Route::Playlist(id) => id.as_str(),
                    Route::Library(LibraryTab::Liked) => "LM",
                    _ => "",
                };
                if canonical_playlist_id(playlist) == "LM" {
                    self.learn_passive(more.entries.iter().map(|e| e.track.video_id.as_str()));
                }
                if let Some(before) = self.page.end_more(&cursor, Some(&more)) {
                    self.filter.pages += 1;
                    let rows = self.flat().split_off(before);
                    if self.page.incomplete {
                        self.ui
                            .send(UiUpdate::Filter(self.filter_view(&self.flat())));
                    }
                    self.ui.send(UiUpdate::Append {
                        generation: self.generation,
                        liked: self.liked_ids(&rows),
                        rows,
                    });
                }
            }
            Err(e) => {
                self.page.end_more(&cursor, None);
                self.filter.failed = true;
                self.toast(messages::error_text(&e));
            }
        }
    }

    // ---------- commands ----------

    fn command(&mut self, command: UiCommand) {
        self.discovery_sync();
        self.dj_sync();
        let current = match &command {
            UiCommand::Organisation(_, _, _, visit)
            | UiCommand::OrganisationEditor { visit, .. }
            | UiCommand::FilterEdited(_, visit)
            | UiCommand::FilterRetry(visit) => *visit == self.seq,
            UiCommand::Activate { generation, .. }
            | UiCommand::Menu { generation, .. }
            | UiCommand::Chip(_, generation)
            | UiCommand::SeeAll(_, generation)
            | UiCommand::SmartEdit(_, _, _, generation)
            | UiCommand::SmartTree(_, generation)
            | UiCommand::SmartAssist(_, generation)
            | UiCommand::SmartPrompt(_, generation)
            | UiCommand::SmartSave(generation)
            | UiCommand::SmartCancel(generation)
            | UiCommand::SnapshotCompare(_, generation)
            | UiCommand::StatsPeriod(_, generation)
            | UiCommand::HeaderAction(_, generation)
            | UiCommand::NearEnd(generation) => *generation == self.generation,
            UiCommand::QueueJump(_, generation)
            | UiCommand::QueueRemove(_, generation)
            | UiCommand::QueueMove(_, _, generation) => *generation == self.queue_generation,
            UiCommand::SuggestionQuery(_, generation)
            | UiCommand::SuggestionItem(_, generation)
            | UiCommand::SuggestionMenu { generation, .. } => {
                *generation == self.suggestion_generation
            }
            _ => true,
        };
        if !current {
            if !matches!(command, UiCommand::NearEnd(_)) {
                self.toast("The list changed. Try again.");
            }
            return;
        }

        if matches!(
            command,
            UiCommand::LikeCurrent
                | UiCommand::PlaylistChosen(_)
                | UiCommand::CreatePlaylist(_)
                | UiCommand::Duplicate(_)
        ) && self.fence_mutation()
        {
            return;
        }
        match command {
            UiCommand::Shortcut(action) => self.shortcut(action),
            UiCommand::ShortcutEdit(edit) => self.shortcut_edit(edit),
            #[cfg(any(test, feature = "test-support"))]
            UiCommand::Open(route) => self.open(route, Open::Push),
            UiCommand::NavKey(key) => match key.as_str() {
                "home" => self.open(Route::Home, Open::Push),
                "library" => self.open(Route::Library(LibraryTab::Playlists), Open::Push),
                "settings" => self.open(Route::Settings, Open::Push),
                "audio-studio" => {
                    self.open(Route::Settings, Open::Push);
                    self.ui.send(UiUpdate::RevealAudioStudio);
                }
                "stats" => self.open(Route::Stats, Open::Push),
                "dj" => self.open(Route::SmartDj, Open::Push),
                _ => {}
            },
            UiCommand::OpenPinned(i) => {
                if let Some(p) = self.settings.pinned.get(i) {
                    let route = Route::Playlist(p.id.clone());
                    self.provisional = Some((route.clone(), p.title.clone()));
                    self.open(route, Open::Push);
                }
            }
            UiCommand::Back => {
                if self.nav.back() {
                    let route = self.nav.current().clone();
                    self.open(route, Open::Back);
                }
            }
            UiCommand::Forward => {
                if self.nav.forward() {
                    let route = self.nav.current().clone();
                    self.open(route, Open::Forward);
                }
            }
            UiCommand::Retry => {
                self.health.offline = false;
                self.push_banner();
                if !self.snapshot_retry() {
                    let route = self.page.route.clone();
                    self.open(route, Open::Reload);
                }
            }
            UiCommand::Chip(i, _) => match self.page.route.clone() {
                Route::Search { query, .. } => {
                    if let Some((_, filter)) = FILTERS.get(i) {
                        self.open(
                            Route::Search {
                                query,
                                filter: *filter,
                            },
                            Open::Replace,
                        );
                    }
                }
                Route::Library(_) => {
                    if let Some(tab) = LibraryTab::from_index(i) {
                        self.open(Route::Library(tab), Open::Replace);
                    }
                }
                _ => {}
            },
            UiCommand::Activate { row, card, .. } => self.activate(row, card),
            UiCommand::Menu {
                row, card, action, ..
            } => {
                if let Some((target, _)) = self.row_at(row, card)
                    && self.organisation_menu(&action, &target)
                {
                    return;
                }
                if let (Some(action), Some((target, place))) =
                    (MenuAction::parse(&action), self.row_at(row, card))
                {
                    self.menu(action, target, place);
                }
            }
            UiCommand::SeeAll(row, _) => self.see_all(row),
            UiCommand::HeaderAction(i, _) => self.header_action(i),
            UiCommand::SmartEdit(field, index, value, _) => self.smart_edit(&field, index, value),
            UiCommand::SmartAssist(command, _) => self.assistant_command(command),
            UiCommand::SmartPrompt(p, _) => self.assistant_prompt(p.instance, p.seq, p.text),
            UiCommand::SmartSave(_) => self.smart_save(),
            UiCommand::SmartCancel(_) => self.smart_cancel(),
            UiCommand::SmartTree(command, _) => self.smart_tree(command),
            UiCommand::SnapshotCompare(index, _) => self.snapshot_compare(index),
            UiCommand::DjPrompt(command) => self.prompt_action(command),
            UiCommand::Dj(action, value, revision) => self.dj_action(&action, value, revision),
            UiCommand::StatsPeriod(period, _) => self.stats_period(period),
            UiCommand::StatsExport => self.stats_export(),
            UiCommand::StatsSettings => {
                self.open(Route::Settings, Open::Push);
                self.ui.send(UiUpdate::RevealHistorySettings);
            }
            UiCommand::NearEnd(_) => self.near_end(),
            UiCommand::Organisation(action, id, value, _) => {
                self.organisation_command(&action, &id, &value)
            }
            UiCommand::OrganisationEditor {
                action,
                id,
                value,
                epoch,
                revision,
                ..
            } => {
                self.organisation_editor_command(&action, &id, &value, epoch, revision);
            }
            UiCommand::FilterEdited(text, _) => self.filter_edited(&text),
            UiCommand::FilterRetry(_) => self.filter_retry(),
            UiCommand::SearchEdited(text) => self.search_edited(&text),
            UiCommand::SearchSubmitted(text) => self.search_submitted(&text),
            UiCommand::SuggestionQuery(i, _) => {
                if let Some(q) = self
                    .suggestions
                    .as_ref()
                    .and_then(|s| s.queries.get(i))
                    .cloned()
                {
                    self.ui.send(UiUpdate::Query(q.clone()));
                    self.search_submitted(&q);
                }
            }
            UiCommand::SuggestionItem(i, _) => {
                if let Some(row) = self
                    .suggestions
                    .as_ref()
                    .and_then(|s| s.rows.get(i))
                    .cloned()
                {
                    self.suggest.cancel();
                    self.suggestions = None;
                    self.push_suggestions();
                    self.run_activation(actions::single(&row));
                }
            }
            UiCommand::SuggestionMenu { index, action, .. } => {
                if let (Some(action), Some(row)) = (
                    MenuAction::parse(&action),
                    self.suggestions
                        .as_ref()
                        .and_then(|s| s.rows.get(index))
                        .cloned(),
                ) {
                    self.menu(action, row, None);
                    self.suggest.cancel();
                    self.suggestions = None;
                    self.push_suggestions();
                }
            }
            UiCommand::ToggleMiniPlayer | UiCommand::ExpandMiniPlayer => {
                self.mini_mode = matches!(command, UiCommand::ToggleMiniPlayer) && !self.mini_mode;
                self.settings.mini_player.last_mini = self.mini_mode;
                self.mini_revision = self.mini_revision.wrapping_add(1);
                self.ui.send(UiUpdate::MiniPlayerMode {
                    mini: self.mini_mode,
                    revision: self.mini_revision,
                });
                self.save_settings_later();
            }
            UiCommand::MiniPlayerModeFailed { revision, actual } => {
                if revision == self.mini_revision {
                    self.mini_mode = actual;
                    self.settings.mini_player.last_mini = actual;
                    self.save_settings_later();
                    self.toast("Could not switch player window.");
                }
            }
            UiCommand::MiniPlayerOnTop(on) => {
                self.settings.mini_player.keep_on_top = on;
                self.push_settings();
                self.save_settings_later();
            }
            UiCommand::MiniPlayerPosition(position) => {
                self.settings.mini_player.position = Some(position);
                self.settings.mini_player.sanitize();
                self.save_settings_later();
            }
            UiCommand::TogglePause => self.user_player_command(Command::TogglePause),
            UiCommand::SetPaused(paused) => self.user_player_command(Command::SetPaused(paused)),
            UiCommand::Next => self.user_player_command(Command::Next),
            UiCommand::Previous => self.user_player_command(Command::Previous),
            UiCommand::Seek(secs) if secs.is_finite() && secs >= 0.0 => {
                self.user_player_command(Command::Seek(secs))
            }
            UiCommand::Seek(_) => {}
            UiCommand::SeekEntry {
                epoch,
                entry,
                seconds,
            } => {
                let now = self.playing.now();
                if self.epoch == epoch
                    && !self.busy_account
                    && self.playback_fence == PlaybackFence::Ready
                    && now.entry == Some(entry)
                    && !now.loading
                    && (0.0..now.duration).contains(&seconds)
                {
                    self.user_player_command(Command::SeekEntry { entry, seconds });
                }
            }
            UiCommand::Volume(v) => self.set_volume(Some(v), None),
            UiCommand::SetVolume { level, muted } => self.set_volume(level, muted),
            UiCommand::ToggleShuffle => self.user_player_command(Command::ToggleShuffle),
            UiCommand::CycleRepeat => self.user_player_command(Command::CycleRepeat),
            UiCommand::SetShuffle(on) => self.user_player_command(Command::SetShuffle(on)),
            UiCommand::SetRepeat(repeat) => self.user_player_command(Command::SetRepeat(repeat)),
            UiCommand::SetSleepTimer(timer) => self.player.send(Command::SetSleepTimer(timer)),
            UiCommand::SetTrackFade(on) => self.player.send(Command::SetTrackFade(on)),
            UiCommand::UndoQueueEdit { epoch, token } => {
                if self.epoch == epoch
                    && !self.busy_account
                    && self.playback_fence == PlaybackFence::Ready
                    && self.playing.now().queue_undo == Some(token)
                {
                    self.player.send(Command::UndoQueueEdit(token));
                }
            }
            UiCommand::ResumeSession { epoch, token } => {
                let now = self.playing.now();
                if self.epoch == epoch
                    && !self.busy_account
                    && self.playback_fence == PlaybackFence::Ready
                    && !now.playing
                    && !now.loading
                    && now.resume.is_some_and(|(id, _)| id == token)
                {
                    self.player.send(Command::ResumeSession(token));
                }
            }
            UiCommand::LikeCurrent => {
                if let Some(track) = self.playing.current_track().cloned() {
                    self.toggle_like(&track.video_id);
                }
            }
            UiCommand::ToggleQueue => {
                self.queue_open = !self.queue_open;
                self.ui.send(UiUpdate::QueueOpen(self.queue_open));
            }
            UiCommand::QueueJump(i, _) => self.queue_command(i, Command::Jump),
            UiCommand::QueueRemove(i, _) => self.queue_command(i, Command::Remove),
            UiCommand::QueueMove(from, to, _) => {
                if let (Some(from), Some(to)) =
                    (self.playing.queue_index(from), self.playing.queue_index(to))
                {
                    self.user_player_command(Command::Move { from, to });
                }
            }
            UiCommand::QueueClear => self.user_player_command(Command::Clear),
            UiCommand::PlaylistChosen(i) => self.playlist_chosen(i),
            UiCommand::CreatePlaylist(title) => self.create_playlist(&title),
            UiCommand::Duplicate(add) => {
                if let Dialog::Duplicate {
                    video_id,
                    playlist_id,
                } = std::mem::replace(&mut self.dialog, Dialog::None)
                {
                    self.ui.send(UiUpdate::Dialog(DialogView::None));
                    if add {
                        self.add_to_playlist(playlist_id, video_id, true);
                    }
                }
            }
            UiCommand::CloseDialog => {
                self.dialog = Dialog::None;
                self.ui.send(UiUpdate::Dialog(DialogView::None));
            }
            UiCommand::SignIn => self.sign_in(None),
            UiCommand::ImportCookies(path) => self.sign_in(Some(path)),
            UiCommand::SignOut => self.request_account(AccountOperation::SignOut),
            UiCommand::AudioDevice(i) => {
                if let Some(device) = self.devices.get(i).cloned() {
                    if self.player.set_audio_device(&device.name) {
                        self.settings.audio_device = (device.name != "auto").then_some(device.name);
                        self.save_settings_now();
                    } else {
                        self.toast("That output device isn't available.");
                        self.push_settings();
                    }
                }
            }
            UiCommand::ShuffleMode(mode) => {
                self.settings.shuffle_mode = mode;
                self.discovery_sync();
                self.dj_sync();
                self.player.send(Command::SetShuffleMode(mode));
                self.save_settings_now();
            }
            UiCommand::Extension(action) => {
                if let Some(port) = &self.extensions
                    && !port.action(action)
                {
                    self.push_extensions();
                    self.toast("Extensions are busy. Try again.");
                }
            }
            UiCommand::Update(action) => {
                let enable = match &action {
                    crate::updates::Action::Enable(on) => Some(*on),
                    _ => None,
                };
                // Before the disk write, so a check cannot start while "off" is being saved.
                if let Some(port) = &self.updates {
                    port.action(action);
                }
                if let Some(on) = enable {
                    self.settings.check_updates = on;
                    self.save_settings_now();
                }
            }
            UiCommand::ExtensionsOpen => {
                if let Some(port) = &self.extensions {
                    port.open_folder();
                }
            }
            UiCommand::ExtensionViewError(id) => {
                if let Some(port) = &self.extensions {
                    port.view_error(&id);
                }
            }
            UiCommand::ListeningHistory(on) => {
                if let Some(port) = &self.history {
                    port.configure_index(on);
                }
                self.settings.listening_history = on;
                self.discovery_sync();
                self.dj_sync();
                self.smart_changed();
                self.stats_changed();
                self.snapshots_changed();
                self.dj_history_changed();
                self.player.send(Command::SetListeningHistory(on));
                self.save_settings_now();
                self.push_settings();
            }
            UiCommand::LibraryIndexRefresh => {
                if self.settings.listening_history
                    && self.health.signed_in
                    && !self.busy_account
                    && let Some(port) = &self.history
                {
                    port.refresh_index();
                }
            }
            UiCommand::HistoryExport => {
                self.history_action(crate::listening_history::Action::Export)
            }
            UiCommand::HistoryDelete => {
                self.history_action(crate::listening_history::Action::Delete)
            }
            UiCommand::HistoryDeleteCancel => {
                self.history_confirm = None;
                self.push_settings();
            }
            UiCommand::Normalization(on) => {
                self.player.set_normalization(on);
                self.settings.normalization = on;
                self.save_settings_now();
            }
            UiCommand::AudioStudio(command) => self.studio_command(command),
            UiCommand::MediaControls(on) => {
                self.settings.integrations.media_controls = on;
                self.integrations_changed();
            }
            UiCommand::TrayIcon(on) => {
                self.settings.integrations.tray = on;
                self.integrations_changed();
            }
            UiCommand::CloseToTray(on) => {
                self.settings.integrations.close_to_tray = on;
                self.integrations_changed();
            }
            UiCommand::DiscordEnabled(on) => {
                self.settings.integrations.discord.enabled = on;
                self.integrations_changed();
            }
            UiCommand::DiscordWhenPaused(i) => {
                self.settings.integrations.discord.when_paused = match i {
                    0 => crate::settings::WhenPaused::Clear,
                    1 => crate::settings::WhenPaused::Paused,
                    _ => return,
                };
                self.integrations_changed();
            }
            UiCommand::LastfmEnabled(on) => {
                self.settings.integrations.lastfm.enabled = on;
                self.integrations_changed();
            }
            UiCommand::WidgetServer(on) => {
                self.settings.integrations.widget_server = on;
                self.integrations_changed();
            }
            UiCommand::ControlPipe(on) => {
                self.settings.integrations.control_pipe = on;
                self.integrations_changed();
            }
            UiCommand::LastfmConnect | UiCommand::LastfmCancel | UiCommand::LastfmDisconnect => {
                if let Some(port) = &self.integrations {
                    port.lastfm(match command {
                        UiCommand::LastfmConnect => ytm_integrations::LastfmRequest::Connect,
                        UiCommand::LastfmCancel => ytm_integrations::LastfmRequest::Cancel,
                        _ => ytm_integrations::LastfmRequest::Disconnect,
                    });
                }
            }
            UiCommand::AppearanceTheme(id) => {
                self.settings.appearance.theme = id;
                self.appearance_changed();
            }
            UiCommand::AppearanceAccent(id) => {
                self.settings.appearance.accent = id;
                self.appearance_changed();
            }
            UiCommand::AppearanceAccentSource(id) => {
                self.settings.appearance.accent_source = AccentSource::from_id(&id);
                self.appearance_changed();
            }
            UiCommand::AppearanceDensity(id) => {
                self.settings.appearance.density = Density::from_id(&id);
                self.appearance_changed();
            }
            UiCommand::AppearanceRadius(id) => {
                self.settings.appearance.radius = Radius::from_id(&id);
                self.appearance_changed();
            }
            UiCommand::AppearanceTextScale(value) => {
                self.settings.appearance.text_scale = value;
                self.appearance_changed();
            }
            UiCommand::AppearanceMotion(id) => {
                self.settings.appearance.motion = crate::settings::Motion::from_id(&id);
                self.appearance_changed();
            }
            UiCommand::AppearanceThemeDefaults => {
                self.settings.appearance.accent_source = AccentSource::Fixed;
                self.settings.appearance.accent = AppearanceSettings::default().accent;
                self.settings.appearance.radius = Radius::Default;
                self.settings.appearance.text_scale = 100;
                self.appearance_changed();
            }
            UiCommand::AppearanceReset => {
                self.settings.appearance = AppearanceSettings::default();
                self.appearance_changed();
            }
            UiCommand::BannerAction => match self.health.banner().and_then(|b| b.action) {
                Some(BannerAction::SignIn) => self.sign_in(None),
                Some(BannerAction::Retry) => self.command(UiCommand::Retry),
                None => {}
            },
        }
    }

    fn user_player_command(&mut self, command: Command) {
        self.player.send(command);
        if self.playback_fence == PlaybackFence::Fenced {
            // A pre-action lag repair cannot acknowledge this action.
            self.playback_sync = None;
            self.resync_playback(true);
        }
    }

    fn resync_playback(&mut self, reveal: bool) {
        if self.playback_sync.is_some() {
            return;
        }
        self.playback_sync_token += 1;
        let (epoch, token) = (self.epoch, self.playback_sync_token);
        self.playback_sync = Some((epoch, token));
        if reveal {
            self.playback_fence = PlaybackFence::Awaiting { epoch, token };
        }
        let (reply, result) = tokio::sync::oneshot::channel();
        let retry = self.playback_retry;
        let reply = if retry {
            Some(reply)
        } else {
            self.player.send(Command::Sync(reply));
            None
        };
        let player = self.player.clone();
        let tx = self.internal.clone();
        self.tasks.spawn(async move {
            if let Some(reply) = reply {
                // Bound overload recovery to four attempts/second; readiness stays fenced.
                tokio::time::sleep(Duration::from_millis(250)).await;
                player.send(Command::Sync(reply));
            }
            // One deadline covers dropped, failed-send and hung Sync or Snapshot replies.
            let snapshot = tokio::time::timeout(PLAYBACK_SYNC_TIMEOUT, async {
                result.await.ok()?;
                let (reply, result) = tokio::sync::oneshot::channel();
                player.send(Command::SnapshotWithBoundary { token, reply });
                result.await.ok()
            })
            .await
            .ok()
            .flatten();
            let _ = tx.send(Internal::PlaybackAcknowledged {
                epoch,
                token,
                snapshot,
            });
        });
    }

    fn queue_command(&mut self, index: usize, make: fn(u64) -> Command) {
        if let Some(entry) = self.playing.entry_at(index) {
            self.user_player_command(make(entry));
        }
    }

    fn run_activation(&mut self, activation: Activation) {
        match activation {
            Activation::Play { tracks, start } if !tracks.is_empty() => {
                self.user_player_command(Command::PlayNow {
                    tracks,
                    start,
                    start_secs: 0.0,
                });
            }
            Activation::Open(route) => self.open(route, Open::Push),
            _ => {}
        }
    }

    fn activate(&mut self, row: usize, card: Option<usize>) {
        if self.snapshot_activate(row, card) {
            return;
        }
        if self.page.route == Route::Stats && !self.stats_active() {
            return;
        }
        if matches!(
            self.page.route,
            Route::SmartPlaylist(_) | Route::Library(LibraryTab::Smart)
        ) && !self.smart_active()
        {
            return;
        }
        if self.page.route == Route::Library(LibraryTab::Smart) {
            if let Some((target, _)) = self.row_at(row, card) {
                self.open(Route::SmartPlaylist(target.id), Open::Push);
            }
            return;
        }
        let Some((target, place)) = self.row_at(row, card) else {
            return;
        };
        let activation = match place {
            Some((section, index)) => actions::activation(&self.page.sections, section, index),
            None => actions::single(&target),
        };
        if let Activation::Open(route) = &activation {
            let title = if target.title.trim().is_empty() {
                &target.subtitle
            } else {
                &target.title
            };
            self.provisional = Some((route.clone(), title.clone()));
        }
        self.run_activation(activation);
    }

    fn see_all(&mut self, row: usize) {
        let Some(FlatRow::Title { section, .. }) = self.flat().get(row).cloned() else {
            return;
        };
        let Some(Section::Title {
            text,
            more: Some(more),
        }) = self.page.sections.get(section).cloned()
        else {
            return;
        };
        let query = match &self.page.route {
            Route::Search { query, .. } => Some(query.clone()),
            _ => None,
        };
        if let Some(route) = actions::more_route(&more, &text, query.as_deref(), &self.page.route) {
            self.open(route, Open::Push);
        }
    }

    fn header_action(&mut self, index: usize) {
        let Some(Section::Header(header)) = self.page.sections.first().cloned() else {
            return;
        };
        let Some(action) = header.actions.get(index).copied() else {
            return;
        };
        if self.organisation_header(action) {
            return;
        }
        if self.snapshot_header(action) {
            return;
        }
        if self.smart_header(action) {
            return;
        }
        let tracks = actions::list_tracks(&self.page.sections);
        match action {
            HeaderAction::Play | HeaderAction::Shuffle if !tracks.is_empty() => {
                let start = if action == HeaderAction::Shuffle {
                    ytm_core::now_unix() as usize % tracks.len()
                } else {
                    0
                };
                self.user_player_command(Command::PlayNow {
                    tracks,
                    start,
                    start_secs: 0.0,
                });
                self.player
                    .send(Command::SetShuffle(action == HeaderAction::Shuffle));
            }
            HeaderAction::Radio => {
                if let Some(first) = tracks.into_iter().next() {
                    self.user_player_command(Command::StartRadio(first));
                }
            }
            HeaderAction::Pin | HeaderAction::Unpin => {
                if let Route::Playlist(id) = self.page.route.clone() {
                    let pinned = self
                        .settings
                        .toggle_pin(&id, &header.title, header.thumbnail);
                    self.save_settings_now();
                    self.ui.send(UiUpdate::Pinned(self.settings.pinned.clone()));
                    if let Some(Section::Header(h)) = self.page.sections.first_mut() {
                        for a in &mut h.actions {
                            if matches!(a, HeaderAction::Pin | HeaderAction::Unpin) {
                                *a = if pinned {
                                    HeaderAction::Unpin
                                } else {
                                    HeaderAction::Pin
                                };
                            }
                        }
                    }
                    self.render_page();
                }
            }
            _ => {}
        }
    }

    fn menu(&mut self, action: MenuAction, row: Row, place: Option<(usize, usize)>) {
        if snapshot_model::local(&self.page.route)
            && (!self.snapshot_active()
                || matches!(self.page.route, Route::PlaylistHistory(_))
                || matches!(
                    action,
                    MenuAction::Like | MenuAction::AddToPlaylist | MenuAction::RemoveFromPlaylist
                ))
        {
            return;
        }
        if self.page.route == Route::Stats
            && (!self.stats_active()
                || matches!(
                    action,
                    MenuAction::Like | MenuAction::AddToPlaylist | MenuAction::RemoveFromPlaylist
                ))
        {
            return;
        }
        if matches!(self.page.route, Route::SmartPlaylist(_)) && !self.smart_active() {
            return;
        }
        if self.page.route == Route::Library(LibraryTab::Smart)
            || (matches!(self.page.route, Route::SmartPlaylist(_))
                && matches!(
                    action,
                    MenuAction::Like | MenuAction::AddToPlaylist | MenuAction::RemoveFromPlaylist
                ))
        {
            return;
        }

        let epoch = self.epoch;
        if matches!(
            action,
            MenuAction::Like | MenuAction::AddToPlaylist | MenuAction::RemoveFromPlaylist
        ) && self.fence_mutation()
        {
            return;
        }
        match action {
            MenuAction::Play => match &row.track {
                Some(_) if row.is_playable() => self.run_activation(actions::single(&row)),
                _ => self.collection_tracks(&row, How::Now),
            },
            MenuAction::PlayNext | MenuAction::AddToQueue => {
                let how = if action == MenuAction::PlayNext {
                    How::Next
                } else {
                    How::Add
                };
                match &row.track {
                    Some(track) if row.is_playable() => self.queue_tracks(vec![track.clone()], how),
                    _ => self.collection_tracks(&row, how),
                }
            }
            MenuAction::Radio => {
                if let Some(track) = row.track.clone() {
                    self.user_player_command(Command::StartRadio(track));
                }
            }
            MenuAction::Like => {
                if let Some(track) = row.track.as_ref().filter(|_| row.is_playable()) {
                    self.like_rows
                        .insert(row.id.clone(), Row::from_track(track));
                    self.toggle_like(&row.id);
                    // A fenced click starts nothing, so nothing would release the row.
                    if !self.like_inflight.contains_key(&row.id)
                        && !self.like_resolving.contains_key(&row.id)
                    {
                        self.like_rows.remove(&row.id);
                    }
                }
            }
            MenuAction::AddToPlaylist => {
                if row.is_playable() {
                    self.dialog = Dialog::Adding {
                        video_id: row.id.clone(),
                    };
                    let req = PageRequest::Library(LibrarySection::Playlists);
                    if let Some((data, _)) = self.browse.cached_page(&req) {
                        self.show_playlists(&data);
                    } else {
                        self.ui
                            .send(UiUpdate::Dialog(DialogView::AddToPlaylist(Vec::new())));
                    }
                    let browse = self.browse.clone();
                    self.spawn(async move {
                        Internal::Playlists {
                            epoch,
                            result: browse.fetch_page(&req).await,
                        }
                    });
                }
            }
            MenuAction::RemoveFromPlaylist => {
                let (Route::Playlist(playlist_id), Some(set_video_id)) =
                    (self.page.route.clone(), row.set_video_id.clone())
                else {
                    return;
                };
                let belongs = place
                    .and_then(|(section, index)| match self.page.sections.get(section) {
                        Some(Section::Rows { rows, .. }) => rows.get(index),
                        _ => None,
                    })
                    .is_some_and(|current| {
                        current.id == row.id
                            && current.set_video_id.as_deref() == Some(&set_video_id)
                    });
                if !belongs
                    || !self.page.editable
                    || self.page.playlist_id.as_deref() != Some(canonical_playlist_id(&playlist_id))
                {
                    return;
                }
                let browse = self.browse.clone();
                let video_id = row.id.clone();
                self.mutations += 1;
                self.ui.mutations_pending(self.epoch, self.mutations);
                self.spawn(async move {
                    let result = browse
                        .remove_from_playlist(&playlist_id, &video_id, &set_video_id)
                        .await;
                    Internal::Done {
                        epoch,
                        toast: "Removed from playlist.".into(),
                        result,
                        reload: true,
                    }
                });
            }
            MenuAction::GoAlbum => {
                if let Some(id) = row.album_id.clone() {
                    self.open(Route::Album(id), Open::Push);
                }
            }
            MenuAction::GoArtist => {
                if let Some(id) = row.artist_id.clone() {
                    self.open(Route::Artist(id), Open::Push);
                }
            }
            MenuAction::Pin => {
                if row.kind == crate::vm::rows::RowKind::Playlist {
                    self.settings.toggle_pin(&row.id, &row.title, row.thumbnail);
                    self.save_settings_now();
                    self.ui.send(UiUpdate::Pinned(self.settings.pinned.clone()));
                    self.render_page();
                }
            }
        }
    }

    fn queue_tracks(&mut self, tracks: Vec<Track>, how: How) {
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len();
        match how {
            How::Now => self.user_player_command(Command::PlayNow {
                tracks,
                start: 0,
                start_secs: 0.0,
            }),
            How::Next => {
                self.user_player_command(Command::PlayNext(tracks));
                self.toast(if n == 1 {
                    "Playing next.".to_owned()
                } else {
                    format!("{n} songs will play next.")
                });
            }
            How::Add => {
                self.user_player_command(Command::Add(tracks));
                self.toast(if n == 1 {
                    "Added to queue.".to_owned()
                } else {
                    format!("Added {n} songs to queue.")
                });
            }
        }
    }

    fn collection_tracks(&mut self, row: &Row, how: How) {
        let epoch = self.epoch;
        let req = match row.kind {
            crate::vm::rows::RowKind::Album => PageRequest::Album(row.id.clone()),
            crate::vm::rows::RowKind::Playlist => PageRequest::Playlist(row.id.clone()),
            _ => return,
        };
        let cached = self.browse.cached_page(&req);
        let browse = self.browse.clone();
        self.collection_tasks.retain(|task| !task.is_finished());
        let tx = self.internal.clone();
        let task = self.tasks.spawn(async move {
            let mut result = browse.fetch_page(&req).await;
            let mut partial = result.is_err() && matches!(cached, Some((PageData::Playlist(_), _)));
            if let Ok(PageData::Playlist(page)) = &mut result {
                let mut pages = 1;
                loop {
                    if page.entries.len() > 5_000 {
                        page.entries.truncate(5_000);
                        partial = true;
                    }
                    let Some(cursor) = page.cursor.take() else {
                        break;
                    };
                    if pages >= 50 || page.entries.len() >= 5_000 {
                        partial = true;
                        break;
                    }
                    match browse.more_page(&cursor).await {
                        Ok(more) => {
                            let remaining = 5_000 - page.entries.len();
                            partial |= more.entries.len() > remaining;
                            page.entries
                                .extend(more.entries.into_iter().take(remaining));
                            page.cursor = more.cursor;
                            pages += 1;
                        }
                        Err(_) => {
                            partial = true;
                            break;
                        }
                    }
                }
            }
            let _ = tx.send(Internal::Tracks {
                epoch,
                result,
                cached: cached.map(|(data, _)| data),
                partial,
                how,
            });
        });
        self.collection_tasks.push(task);
    }

    fn like_version(&self, video_id: &str) -> u64 {
        self.like_versions.get(video_id).copied().unwrap_or(0)
    }

    fn toggle_like(&mut self, video_id: &str) {
        if self.fence_mutation() {
            return;
        }
        match self.likes.get(video_id) {
            Some(liked) => self.set_like(video_id, !liked),
            // Unknown: ask first, so an already-liked song is not "liked" again (a no-op the
            // user then has to click twice to undo). The lookup is bound to this click's like
            // version; further clicks wait for it while the button shows it is pending.
            None => {
                if !self.like_resolving.contains_key(video_id) {
                    let version = self.like_version(video_id);
                    self.like_resolving.insert(video_id.to_owned(), version);
                    self.ui.like_pending(self.epoch, video_id, true);
                    self.spawn_like_status(video_id.to_owned(), true);
                }
            }
        }
    }

    fn set_like(&mut self, video_id: &str, liked: bool) {
        // Any write takes the song over: a click still waiting on its lookup is dropped.
        if self.like_resolving.remove(video_id).is_some() {
            self.ui.like_pending(self.epoch, video_id, false);
        }
        *self.like_versions.entry(video_id.to_owned()).or_default() += 1;
        self.like_intent.insert(video_id.to_owned(), liked);
        self.set_liked_locally(video_id, liked);
        if !self.like_inflight.contains_key(video_id) {
            self.send_like(video_id.to_owned(), liked);
        }
    }

    fn send_like(&mut self, video_id: String, liked: bool) {
        let (epoch, version) = (self.epoch, self.like_version(&video_id));
        self.like_inflight.insert(video_id.clone(), liked);
        self.mutations += 1;
        self.ui.mutations_pending(self.epoch, self.mutations);
        let browse = self.browse.clone();
        self.spawn(async move {
            let result = browse.set_like(&video_id, liked).await;
            Internal::LikeDone {
                epoch,
                version,
                video_id,
                liked,
                result,
            }
        });
    }

    fn learn_passive<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        for id in ids
            .into_iter()
            .filter(|id| !self.like_intent.contains_key(*id))
        {
            self.unconfirmed_likes.remove(id);
            self.likes.set_observed(id, true, |value| match value {
                Some((id, liked)) => self.ui.like_known(self.epoch, id, Some(liked)),
                None => self.ui.likes_reset(self.epoch),
            });
        }
        self.sync_player_like();
    }

    /// A disk-cached Liked listing may be older than anything learned since, so it only fills
    /// songs nothing else knows about, and remembers that they still need confirming.
    fn learn_cached<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        let unknown: Vec<&str> = ids
            .into_iter()
            .filter(|id| self.likes.get(id).is_none())
            .collect();
        self.learn_passive(unknown.iter().copied());
        // After learning: an overflow reset inside it would otherwise clear this provenance.
        self.unconfirmed_likes
            .extend(unknown.into_iter().map(str::to_owned));
    }

    /// A fresh Liked listing has confirmed what it contains (`learn_passive`); cached-only
    /// knowledge it does not contain is forgotten. Songs pushed past its first page become
    /// unknown, not "not liked", until a later page or a status answer teaches them.
    fn confirm_cached_likes(&mut self, data: &PageData) {
        let PageData::Playlist(p) = data else { return };
        if canonical_playlist_id(&p.id) != "LM" {
            return;
        }
        for id in std::mem::take(&mut self.unconfirmed_likes) {
            if !self.like_intent.contains_key(&id) && self.likes.forget(&id) {
                self.ui.like_known(self.epoch, &id, None);
            }
        }
        self.sync_player_like();
    }

    /// The runtime's Now Playing heart follows the effective knowledge (unknown shows unliked).
    fn sync_player_like(&mut self) {
        let Some(id) = self.playing.current_track().map(|t| t.video_id.clone()) else {
            return;
        };
        if self
            .playing
            .set_liked(&id, self.likes.get(&id).unwrap_or(false))
        {
            self.ui.send(UiUpdate::Now(self.playing.now().clone()));
        }
    }

    /// A track-status answer is authoritative passive knowledge, unless a newer write owns it.
    fn observe_like_status(
        &mut self,
        video_id: &str,
        version: u64,
        result: &Result<Option<LikeStatus>, BrowseError>,
    ) {
        if self.like_version(video_id) == version
            && !self.like_intent.contains_key(video_id)
            && let Ok(Some(status)) = result
        {
            self.unconfirmed_likes.remove(video_id);
            self.set_liked_locally(video_id, *status == LikeStatus::Like);
        }
    }

    fn set_liked_locally(&mut self, video_id: &str, liked: bool) {
        if self.like_intent.contains_key(video_id) {
            self.likes.set_owned(video_id, liked);
            self.ui
                .like_known(self.epoch, video_id, self.likes.get(video_id));
            self.show_like_on_liked_page(video_id, liked);
        } else {
            self.likes
                .set_observed(video_id, liked, |value| match value {
                    Some((id, liked)) => self.ui.like_known(self.epoch, id, Some(liked)),
                    None => self.ui.likes_reset(self.epoch),
                });
        }
        self.ui.send(UiUpdate::RowLiked {
            video_id: video_id.to_owned(),
            liked,
        });
        if self.playing.set_liked(video_id, liked) {
            self.ui.send(UiUpdate::Now(self.playing.now().clone()));
        }
    }

    fn show_playlists(&mut self, data: &PageData) {
        if !matches!(self.dialog, Dialog::Adding { .. }) {
            return;
        }
        let PageData::List(list) = data else { return };
        self.playlists = list
            .items
            .iter()
            .filter_map(|item| match item {
                ytm_core::browse::Item::Playlist(p) if canonical_playlist_id(&p.id) != "LM" => {
                    Some((p.id.clone(), p.title.clone()))
                }
                _ => None,
            })
            .collect();
        let view = self
            .playlists
            .iter()
            .map(|(_, title)| (title.clone(), String::new()))
            .collect();
        self.ui
            .send(UiUpdate::Dialog(DialogView::AddToPlaylist(view)));
    }

    fn playlist_chosen(&mut self, index: usize) {
        let Dialog::Adding { video_id } = std::mem::replace(&mut self.dialog, Dialog::None) else {
            return;
        };
        let Some((playlist_id, title)) = self.playlists.get(index).cloned() else {
            return;
        };
        let known = self
            .browse
            .cached_page(&PageRequest::Playlist(playlist_id.clone()));
        let duplicate = matches!(&known, Some((PageData::Playlist(p), _)) if p.entries.iter().any(|e| e.track.video_id == video_id));
        if duplicate {
            self.dialog = Dialog::Duplicate {
                video_id,
                playlist_id,
            };
            self.ui.send(UiUpdate::Dialog(DialogView::Duplicate(format!(
                "This song is already in \"{title}\". Add it again?"
            ))));
        } else {
            self.ui.send(UiUpdate::Dialog(DialogView::None));
            self.add_to_playlist(playlist_id, video_id, false);
        }
    }

    fn add_to_playlist(&mut self, playlist_id: String, video_id: String, allow_duplicates: bool) {
        let epoch = self.epoch;
        self.mutations += 1;
        self.ui.mutations_pending(self.epoch, self.mutations);
        let browse = self.browse.clone();
        self.spawn(async move {
            let result = browse
                .add_to_playlist(&playlist_id, &video_id, allow_duplicates)
                .await;
            Internal::Done {
                epoch,
                toast: "Added to playlist.".into(),
                result,
                reload: false,
            }
        });
    }

    fn create_playlist(&mut self, title: &str) {
        let epoch = self.epoch;
        let title = title.trim().to_owned();
        let Dialog::Adding { video_id } = &self.dialog else {
            return;
        };
        if title.is_empty() || title.encode_utf16().count() > MAX_PLAYLIST_TITLE {
            self.toast("Give the playlist a title of up to 150 characters.");
            return;
        }
        let video_id = video_id.clone();
        self.mutations += 1;
        self.ui.mutations_pending(self.epoch, self.mutations);
        self.dialog = Dialog::None;
        self.ui.send(UiUpdate::Dialog(DialogView::None));
        let browse = self.browse.clone();
        self.spawn(async move {
            let result = browse.create_playlist(&title, &video_id).await.map(|_| ());
            Internal::Done {
                epoch,
                toast: format!("Created \"{title}\"."),
                result,
                reload: false,
            }
        });
    }

    fn search_edited(&mut self, text: &str) {
        let epoch = self.epoch;
        match self.suggest.edit(text) {
            Some((seq, query)) => self.spawn(async move {
                tokio::time::sleep(search::DEBOUNCE).await;
                Internal::SuggestDue { epoch, seq, query }
            }),
            None => {
                self.suggestions = None;
                self.push_suggestions();
            }
        }
    }

    fn search_submitted(&mut self, text: &str) {
        if let Some(query) = search::normalize_query(text) {
            let filter = match &self.page.route {
                Route::Search { filter, .. } => *filter,
                _ => None,
            };
            self.open(Route::Search { query, filter }, Open::Push);
        }
    }

    fn fence_mutation(&mut self) -> bool {
        if self.busy_account {
            self.toast("Finishing sign-in…");
            true
        } else {
            false
        }
    }

    fn sign_in(&mut self, cookies_file: Option<String>) {
        self.request_account(AccountOperation::SignIn(cookies_file));
    }

    fn request_account(&mut self, operation: AccountOperation) {
        if self.account_task.is_some() {
            return;
        }
        let was_filtered = !self.filter.query.is_empty();
        self.reset_filter();
        if was_filtered {
            self.render_page();
        } else {
            self.ui
                .send(UiUpdate::Filter(self.filter_view(&self.flat())));
        }
        self.history_confirm = None;
        self.smart_account_changing();
        self.busy_account = true;
        self.ui
            .send(UiUpdate::Shortcuts(self.settings.shortcuts.clone(), true));
        self.discovery_sync();
        self.dj_sync();
        self.pending_account = Some(operation);
        self.start_pending_account();
    }

    fn start_pending_account(&mut self) {
        if self.mutations != 0 {
            return;
        }
        let Some(operation) = self.pending_account.take() else {
            return;
        };
        let account = self.account.clone();
        if matches!(operation, AccountOperation::SignIn(None)) {
            self.ui.send(UiUpdate::Dialog(DialogView::Message(
                "Finish signing in in the window that just opened.".into(),
            )));
        }
        self.account_task = Some(tokio::spawn(async move {
            match operation {
                AccountOperation::SignOut => Internal::SignedOut(account.sign_out().await),
                AccountOperation::SignIn(cookies_file) => {
                    let jar = match cookies_file {
                        Some(path) => read_cookie_file(path).await.map_err(SignInFailure::File),
                        None => match account.login_window().await {
                            Ok(Some(jar)) => Ok(jar),
                            Ok(None) => Err(SignInFailure::Window("Sign-in was cancelled.".into())),
                            Err(e) => Err(SignInFailure::Window(e)),
                        },
                    };
                    let result = match jar {
                        Ok(jar) => account.sign_in(jar).await.map_err(SignInFailure::Account),
                        Err(e) => Err(e),
                    };
                    Internal::SignedIn(result)
                }
            }
        }));
    }

    fn begin_account_change(&mut self) {
        self.player.send(Command::ResetPlaybackOptions);
        // Fence before health/scope changes: spawned work captures the new epoch, old work stays stale.
        self.epoch += 1;
        self.playback_fence = if self.ui.fences_playback_metadata() {
            PlaybackFence::Fenced
        } else {
            PlaybackFence::Ready
        };
        self.playback_sync = None;
        self.ui.account_changed(self.epoch);
    }

    fn after_account_change(&mut self) {
        self.discovery_sync();
        self.dj_sync();
        self.smart_leave_assistant();
        self.smart_invalidate();
        self.organisation = organisation_model::State::default();
        self.smart.reset();
        self.stats_invalidate();
        self.snapshot_invalidate();
        self.stats = stats_model::State::default();
        self.snapshots = snapshot_model::State::default();
        for task in self.collection_tasks.drain(..) {
            task.abort();
        }
        self.dialog = Dialog::None;
        self.ui.send(UiUpdate::Dialog(DialogView::None));
        self.playlists.clear();
        self.suggest.cancel();
        self.suggestions = None;
        self.push_suggestions();
        self.like_versions.clear();
        self.like_intent.clear();
        self.like_inflight.clear();
        self.unconfirmed_likes.clear();
        self.like_resolving.clear();
        self.like_guessed.clear();
        self.like_rows.clear();
        self.likes.clear();
        self.ui.likes_reset(self.epoch);
        if let Some(track) = self.playing.current_track() {
            let video_id = track.video_id.clone();
            self.playing.set_liked(&video_id, false);
            self.ui.send(UiUpdate::Now(self.playing.now().clone()));
            if self.health.signed_in {
                self.request_like_status(video_id);
            }
        }
        self.memory = PageMemory::new(PAGE_MEMORY);
        self.push_banner();
        self.push_settings();
        let route = if self.page.route == Route::Settings {
            Route::Settings
        } else {
            Route::Home
        };
        self.nav = Navigator::new();
        self.nav.replace(route.clone());
        self.page.freshness = Freshness::Loading;
        // Another account's headings must not carry over to this one.
        self.provisional = None;
        self.page.provisional_title.clear();
        // Another account's pages: a new visit even where the route stays.
        self.new_visit();
        self.open(route, Open::Reload);
    }

    fn integrations_changed(&mut self) {
        self.save_settings_now();
        if let Some(port) = &self.integrations {
            port.configure(self.settings.integrations.to_config());
        }
        self.push_settings();
    }

    fn history_action(&mut self, action: crate::listening_history::Action) {
        if self.busy_account {
            return;
        }
        let Some(port) = self.history.clone() else {
            return;
        };
        let status = port.status().borrow().clone();
        if !status.available {
            return;
        }
        let Some(account) = status.account else {
            return;
        };
        let scope = (status.session, account.clone());
        if action == crate::listening_history::Action::Delete
            && self.history_confirm.as_ref() != Some(&scope)
        {
            self.history_confirm = Some(scope);
            self.push_settings();
            return;
        }
        self.history_confirm = None;
        self.spawn(async move {
            port.action(status.session, account, action).await;
            Internal::HistoryActionDone
        });
        self.push_settings();
    }

    fn push_settings(&mut self) {
        // Every Settings producer reads account-scoped watches, including non-watch commands.
        if self.busy_account {
            return;
        }
        self.push_studio();
        self.ui.send(UiUpdate::Shortcuts(
            self.settings.shortcuts.clone(),
            self.busy_account,
        ));
        self.prompt_render();
        let history = self
            .history
            .as_ref()
            .map(|port| port.status().borrow().clone())
            .unwrap_or_default();
        if self
            .history_confirm
            .as_ref()
            .is_some_and(|(s, a)| *s != history.session || history.account.as_ref() != Some(a))
        {
            self.history_confirm = None;
        }
        let status = self
            .integrations
            .as_ref()
            .map(|port| port.status().borrow().clone())
            .unwrap_or_default();
        let integrations = &self.settings.integrations;
        self.devices = self.player.audio_devices();
        let wanted = self.settings.audio_device.as_deref().unwrap_or("auto");
        let device_index = self
            .devices
            .iter()
            .position(|d| d.name == wanted)
            .unwrap_or(0);
        self.ui.send(UiUpdate::Settings(SettingsView {
            signed_in: self.health.signed_in,
            account_text: if self.health.signed_in {
                "Signed in to YouTube Music.".into()
            } else {
                "Not signed in.".into()
            },
            devices: self.devices.iter().map(|d| d.description.clone()).collect(),
            device_index,
            media_controls: integrations.media_controls,
            tray: integrations.tray,
            close_to_tray: integrations.tray && integrations.close_to_tray,
            mini_player_on_top: self.settings.mini_player.keep_on_top,
            discord_enabled: integrations.discord.enabled,
            discord_when_paused: match integrations.discord.when_paused {
                crate::settings::WhenPaused::Clear => 0,
                crate::settings::WhenPaused::Paused => 1,
            },
            discord_text: messages::discord_text(status.discord),
            lastfm_enabled: integrations.lastfm.enabled,
            lastfm_text: messages::lastfm_text(&status.lastfm),
            lastfm_action: messages::lastfm_action(&status.lastfm),
            widget_server: integrations.widget_server,
            widget_server_text: messages::widget_server_text(status.widget_server),
            control_pipe: integrations.control_pipe,
            control_pipe_text: messages::control_pipe_text(status.control_pipe),
            normalization: self.settings.normalization,
            listening_history: self.settings.listening_history,
            library_index_text: self
                .history
                .as_ref()
                .map(|p| {
                    let s = p.library_status().borrow().clone();
                    if s.session == history.session && s.account == history.account {
                        s.text
                    } else if history
                        .account
                        .as_ref()
                        .is_some_and(|a| a.starts_with("pending:"))
                    {
                        "Library index: waiting to identify your account…".into()
                    } else {
                        "Library index: not built yet".into()
                    }
                })
                .unwrap_or_else(|| crate::library_index::Status::default().text),
            library_index_enabled: self.settings.listening_history
                && self.health.signed_in
                && history.available
                && !self.busy_account
                && self
                    .history
                    .as_ref()
                    .is_none_or(|p| !p.library_status().borrow().refreshing),
            history_text: history.text,
            history_available: history.available && !self.busy_account,
            history_confirm_delete: self.history_confirm.is_some(),
            shuffle_mode: self.settings.shuffle_mode,
            discovery_has_signals: self.discovery.has_signals,
            volume: self.settings.volume,
        }));
    }

    // ---------- results and events ----------

    fn internal(&mut self, message: Internal) {
        if let Internal::More { progress, .. } = &message {
            // Only the owner can end progress; an old completion cannot clear newer work.
            if self.more_progress.is_some_and(|(p, _)| p == *progress) {
                self.finish_more();
            }
        }
        let epoch = match &message {
            Internal::PlaybackAcknowledged { epoch, .. }
            | Internal::FilterDue { epoch, .. }
            | Internal::Page { epoch, .. }
            | Internal::More { epoch, .. }
            | Internal::SuggestDue { epoch, .. }
            | Internal::Suggestions { epoch, .. }
            | Internal::LikeStatus { epoch, .. }
            | Internal::LikeResolved { epoch, .. }
            | Internal::LikeDone { epoch, .. }
            | Internal::Tracks { epoch, .. }
            | Internal::Playlists { epoch, .. }
            | Internal::Done { epoch, .. } => *epoch,
            _ => self.epoch,
        };
        if epoch != self.epoch {
            return;
        }
        match &message {
            Internal::FilterDue { edit, .. } if *edit != self.filter.edit => {
                return;
            }
            Internal::More { seq, ticket, .. }
                if *seq != self.seq || *ticket != self.filter.ticket =>
            {
                return;
            }
            Internal::Page { seq, route, .. } if *seq != self.seq || *route != self.page.route => {
                return;
            }
            Internal::Suggestions { seq, .. } if !self.suggest.is_current(*seq) => return,
            _ => {}
        }
        match &message {
            Internal::Page { result, .. }
            | Internal::Playlists { result, .. }
            | Internal::Tracks { result, .. } => self.note_result(result),
            Internal::More { result, .. } => self.note_result(result),
            Internal::Suggestions { result, .. } => self.note_result(result),
            Internal::LikeStatus { result, .. } | Internal::LikeResolved { result, .. } => {
                self.note_result(result)
            }
            Internal::LikeDone { result, .. } | Internal::Done { result, .. } => {
                self.note_result(result)
            }
            _ => {}
        }
        match message {
            Internal::PlaybackAcknowledged {
                epoch,
                token,
                snapshot,
            } => {
                if self.playback_sync != Some((epoch, token)) {
                    return;
                }
                self.playback_sync = None;
                let reveal = self.playback_fence == PlaybackFence::Awaiting { epoch, token };
                let Some(snapshot) = snapshot else {
                    if reveal {
                        self.playback_fence = PlaybackFence::Fenced;
                    }
                    return;
                };
                self.playback_retry = false;
                self.playback_events = Some(snapshot.events);
                self.playing
                    .apply(&PlaybackEvent::QueueChanged(snapshot.queue), &self.likes);
                if self.playing.now().entry != snapshot.track.as_ref().map(|item| item.entry)
                    || self.playing.current_track()
                        != snapshot.track.as_ref().map(|item| &item.track)
                {
                    self.playing
                        .apply(&PlaybackEvent::TrackChanged(snapshot.track), &self.likes);
                    if let Some(track) = self.playing.current_track() {
                        self.request_like_status(track.video_id.clone());
                    }
                }
                self.queue_generation += 1;
                if reveal {
                    self.playback_fence = PlaybackFence::Ready;
                    self.ui.playback_ready(epoch);
                }
                if self.ui.observes_queue_identity() {
                    self.ui.queue_identity(
                        self.epoch,
                        self.queue_generation,
                        self.playing.queue_entries(),
                    );
                }
                self.ui.send(UiUpdate::Queue {
                    generation: self.queue_generation,
                    rows: self.playing.queue_rows(),
                });
                self.ui.send(UiUpdate::Now(self.playing.now().clone()));
            }
            Internal::FilterDue { edit, .. } => self.filter_due(edit),
            Internal::Organisation(event) => self.organisation_event(event),
            Internal::Smart(event) => self.smart_event(event),
            Internal::DjPrompt(event) => self.prompt_event(event),
            Internal::Dj(event) => self.dj_event(event),
            Internal::Stats(event) => self.stats_event(event),
            Internal::Discovery(event) => self.discovery_event(event),
            Internal::Snapshot(event) => self.snapshot_event(event),
            Internal::HistoryActionDone => self.push_settings(),
            Internal::Page {
                seq, route, result, ..
            } => self.page_result(seq, route, result),
            Internal::More {
                seq,
                cursor,
                result,
                ..
            } => self.more_result(seq, cursor, result),
            Internal::SuggestDue { seq, query, .. } => {
                if self.suggest.is_current(seq) {
                    let browse = self.browse.clone();
                    self.spawn(async move {
                        Internal::Suggestions {
                            epoch,
                            seq,
                            result: browse.suggestions_for(&query).await,
                        }
                    });
                }
            }
            Internal::Suggestions { seq, result, .. } => {
                if self.suggest.is_current(seq)
                    && let Ok(s) = result
                {
                    self.suggestions = Some(SuggestionsView::from(&s));
                    self.push_suggestions();
                }
            }
            Internal::LikeStatus {
                video_id,
                version,
                result,
                ..
            } => self.observe_like_status(&video_id, version, &result),
            Internal::LikeResolved {
                video_id,
                version,
                result,
                ..
            } => {
                self.observe_like_status(&video_id, version, &result);
                // Only the click that asked, while no other path took the song over since.
                if self.like_resolving.get(&video_id) == Some(&version)
                    && self.like_version(&video_id) == version
                {
                    self.like_resolving.remove(&video_id);
                    self.ui.like_pending(self.epoch, &video_id, false);
                    match result {
                        // No trustworthy direction: stay unknown and write nothing.
                        Err(e) => {
                            self.like_rows.remove(&video_id);
                            self.toast(messages::error_text(&e));
                        }
                        Ok(_) if self.fence_mutation() => {
                            self.like_rows.remove(&video_id);
                        }
                        Ok(_) => {
                            // No answer (P114B: liking stays the action for an unknown song);
                            // a failed write then returns to unknown, not to "not liked".
                            let known = self.likes.get(&video_id);
                            if known.is_none() {
                                self.like_guessed.insert(video_id.clone());
                            }
                            self.set_like(&video_id, !known.unwrap_or(false));
                        }
                    }
                }
            }
            Internal::LikeDone {
                video_id,
                version,
                liked,
                result,
                ..
            } => {
                let settled = video_id.clone();
                self.like_inflight.remove(&video_id);
                self.mutations -= 1;
                self.ui.mutations_pending(self.epoch, self.mutations);
                match result {
                    Ok(()) => {
                        self.like_guessed.remove(&video_id);
                        let wanted = self.like_intent.get(&video_id).copied().unwrap_or(liked);
                        if wanted != liked {
                            self.send_like(video_id, wanted);
                        }
                    }
                    Err(e) => {
                        if self.like_version(&video_id) == version
                            && self.like_guessed.remove(&video_id)
                        {
                            self.forget_guessed_like(&video_id);
                        } else if self.like_version(&video_id) == version {
                            self.like_intent.insert(video_id.clone(), !liked);
                            self.set_liked_locally(&video_id, !liked);
                        } else if let Some(wanted) = self.like_intent.get(&video_id).copied() {
                            self.send_like(video_id, wanted);
                        }
                        self.toast(messages::error_text(&e));
                    }
                }
                if !self.like_inflight.contains_key(&settled) {
                    self.like_rows.remove(&settled);
                }
                self.start_pending_account();
            }
            Internal::Tracks {
                result,
                cached,
                partial,
                how,
                ..
            } => {
                let tracks = match result.ok().or(cached) {
                    Some(PageData::Album(a)) => pages::album_tracks(&a),
                    Some(PageData::Playlist(p)) => p.entries.into_iter().map(|e| e.track).collect(),
                    _ => Vec::new(),
                };
                if tracks.is_empty() {
                    self.toast("Couldn't load those songs.");
                } else {
                    let count = tracks.len();
                    self.queue_tracks(tracks, how);
                    if partial {
                        self.toast(format!("Only the first {count} songs could be loaded."));
                    }
                }
            }
            Internal::Playlists { result, .. } => match result {
                Ok(data) => self.show_playlists(&data),
                Err(e) => {
                    if matches!(self.dialog, Dialog::Adding { .. }) && self.playlists.is_empty() {
                        self.toast(messages::error_text(&e));
                    }
                }
            },
            Internal::Done {
                toast,
                result,
                reload,
                ..
            } => {
                self.mutations -= 1;
                self.ui.mutations_pending(self.epoch, self.mutations);
                match result {
                    Ok(()) => {
                        self.toast(toast);
                        if reload {
                            let route = self.page.route.clone();
                            self.open(route, Open::Reload);
                        }
                    }
                    Err(e) => self.toast(messages::error_text(&e)),
                }
                self.start_pending_account();
            }
            Internal::SignedIn(result) => {
                let applied = matches!(
                    result,
                    Ok(()) | Err(SignInFailure::Account(SignInError::Save(_)))
                );
                if applied {
                    self.begin_account_change();
                }
                self.busy_account = false;
                self.ui
                    .send(UiUpdate::Shortcuts(self.settings.shortcuts.clone(), false));
                if applied {
                    self.health.signed_in = true;
                    self.health.session_expired = false;
                    self.toast("Signed in.");
                    self.after_account_change();
                }
                if let Err(failure) = result {
                    let text = match failure {
                        SignInFailure::Window(text) | SignInFailure::File(text) => text,
                        SignInFailure::Account(e) => e.to_string(),
                    };
                    self.ui.send(UiUpdate::Dialog(DialogView::Message(text)));
                }
                self.discovery_sync();
                self.dj_sync();
                if !applied {
                    self.push_settings();
                }
            }
            Internal::SignedOut(result) => {
                self.begin_account_change();
                self.busy_account = false;
                self.ui
                    .send(UiUpdate::Shortcuts(self.settings.shortcuts.clone(), false));
                self.health.signed_in = false;
                self.health.session_expired = false;
                self.player.send(Command::SetPaused(true));
                self.toast("Signed out.");
                self.after_account_change();
                if let Err(text) = result {
                    self.ui.send(UiUpdate::Dialog(DialogView::Message(text)));
                }
            }
            Internal::ToastExpired(seq) => {
                if seq == self.toast_seq {
                    self.ui.send(UiUpdate::Toast(None));
                }
            }
            Internal::SaveSettings(seq) => {
                if seq == self.save_seq {
                    self.save_settings_now();
                }
            }
        }
    }

    fn note_error(&mut self, e: &BrowseError) {
        if messages::is_offline(e) {
            self.health.offline = true;
        }
        if messages::is_signed_out(e) && self.health.signed_in {
            self.health.session_expired = true;
        }
        self.push_banner();
    }

    fn note_result<T>(&mut self, result: &Result<T, BrowseError>) {
        match result {
            Ok(_) => {
                self.health.offline = false;
                self.push_banner();
            }
            Err(e) => self.note_error(e),
        }
    }

    /// Both fields apply, or (a non-finite level) neither does.
    fn set_volume(&mut self, level: Option<f64>, muted: Option<bool>) {
        if level.is_some_and(|v| !v.is_finite()) {
            return;
        }
        if let Some(v) = level {
            let v = v.clamp(0.0, 100.0);
            self.player.set_volume(v);
            self.settings.volume = v;
            self.save_settings_later();
        }
        if let Some(muted) = muted {
            // Sent even when unchanged, so a missed report cannot leave the player muted.
            self.player.set_mute(muted);
            self.muted = muted;
        }
    }

    fn playback(&mut self, event: PlaybackEvent) {
        if let PlaybackEvent::Mute(muted) = event {
            self.muted = muted;
        }
        if let PlaybackEvent::AudioStudioFailed(_) = event {
            self.push_studio();
            return;
        }
        let dj_outcome = self.dj_playback(&event);
        let event = match event {
            PlaybackEvent::DjAppended { queue, .. } if dj_outcome => {
                PlaybackEvent::QueueChanged(queue)
            }
            event => event,
        };
        if let PlaybackEvent::Notice(notice) = &event {
            if matches!(notice, ytm_player::Notice::SignedOut) && self.health.signed_in {
                self.health.session_expired = true;
                self.dj_sync();
                self.push_banner();
            }
            self.toast(messages::notice_text(notice));
            return;
        }
        let started = matches!(&event, PlaybackEvent::TrackChanged(Some(_)));
        match self.playing.apply(&event, &self.likes) {
            Change::Now => self.ui.send(UiUpdate::Now(self.playing.now().clone())),
            Change::Position => {
                let now = self.playing.now();
                self.ui.send(UiUpdate::Position {
                    position: now.position,
                    elapsed: now.elapsed.clone(),
                });
            }
            Change::Queue => {
                self.queue_generation += 1;
                if self.ui.observes_queue_identity() {
                    self.ui.queue_identity(
                        self.epoch,
                        self.queue_generation,
                        self.playing.queue_entries(),
                    );
                }
                self.ui.send(UiUpdate::Queue {
                    generation: self.queue_generation,
                    rows: self.playing.queue_rows(),
                });
                self.ui.send(UiUpdate::Now(self.playing.now().clone()));
            }
            Change::None => {}
        }
        if started && let Some(track) = self.playing.current_track() {
            self.request_like_status(track.video_id.clone());
        }
    }

    fn request_like_status(&mut self, video_id: String) {
        self.spawn_like_status(video_id, false);
    }

    fn spawn_like_status(&mut self, video_id: String, click: bool) {
        let (epoch, version) = (self.epoch, self.like_version(&video_id));
        let browse = self.browse.clone();
        self.spawn(async move {
            let result = browse.track_like_status(&video_id).await;
            if click {
                Internal::LikeResolved {
                    epoch,
                    version,
                    video_id,
                    result,
                }
            } else {
                Internal::LikeStatus {
                    epoch,
                    version,
                    video_id,
                    result,
                }
            }
        });
    }

    /// A failed write from an unknown state: back to unknown, with no owned value or intent.
    /// LS-R2-005: an open Liked Music page lists a song the user just liked at its top at
    /// once, from the player's track data, and drops that provisional row again on Unlike or
    /// rollback. Rows from the server listing are never removed here.
    fn show_like_on_liked_page(&mut self, video_id: &str, liked: bool) {
        if self.page.playlist_id.as_deref() != Some("LM") {
            return;
        }
        // The clicked row (LS-R3-002), else the playing or queued track.
        let row = self
            .like_rows
            .get(video_id)
            .cloned()
            .or_else(|| self.playing.track(video_id).map(Row::from_track));
        let page = &mut self.page;
        let provisional = page.provisional_likes.contains(video_id);
        let Some(rows) = page.list_rows_mut() else {
            return;
        };
        let at = rows.iter().position(|r| r.id == video_id);
        match (liked, at, row) {
            (true, None, Some(row)) => {
                rows.insert(0, row);
                page.provisional_likes.insert(video_id.to_owned());
            }
            (false, Some(at), _) if provisional => {
                rows.remove(at);
                page.provisional_likes.remove(video_id);
            }
            _ => return,
        }
        self.render_page();
    }

    fn forget_guessed_like(&mut self, video_id: &str) {
        self.show_like_on_liked_page(video_id, false);
        self.like_intent.remove(video_id);
        self.likes.unset(video_id);
        self.ui.like_known(self.epoch, video_id, None);
        self.ui.send(UiUpdate::RowLiked {
            video_id: video_id.to_owned(),
            liked: false,
        });
        self.sync_player_like();
    }
}

async fn read_cookie_file(path: String) -> Result<CookieJar, String> {
    let path = PathBuf::from(path.trim().trim_matches('"'));
    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path).map_err(|_| "Couldn't open that file.".to_owned())?;
        if !meta.is_file() || meta.len() > MAX_COOKIE_FILE {
            return Err("That doesn't look like a cookies.txt file.".to_owned());
        }
        let text =
            std::fs::read_to_string(&path).map_err(|_| "Couldn't read that file.".to_owned())?;
        CookieJar::parse_netscape(&text, ytm_core::now_unix())
            .map_err(|_| "That doesn't look like a cookies.txt file.".to_owned())
    })
    .await
    .unwrap_or_else(|_| Err("Couldn't read that file.".into()))
}

// Shared offline probes are also driven by the frontend test harness.
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
#[doc(hidden)]
pub mod tests {
    pub use dj_tests::{dj_actor, prompt_expiry_trace};
    pub use organisation_tests::{ContinuityUi, background_refresh, continuation};
    mod playlist_filter {
        include!("filter_tests.rs");
    }
    include!("smart_tests.rs");
    include!("smart_tree_tests.rs");
    include!("organisation_tests.rs");
    include!("stats_tests.rs");
    include!("discovery_tests.rs");
    include!("snapshot_tests.rs");
    include!("dj_tests.rs");
    include!("visit_tests.rs");
    mod final_review_probes {
        use super::*;

        #[tokio::test]
        async fn upcoming_panel_actions_target_full_queue_indexes() {
            let (mut m, _tx) = model_for_test();
            let mut queue = ytm_player::QueueView {
                items: (10..=40)
                    .step_by(10)
                    .map(|entry| ytm_player::QueueItem {
                        entry,
                        track: track("aaaaaaaaaaa"),
                        suggested: false,
                        dj: false,
                    })
                    .collect(),
                current: Some(1),
                repeat: Default::default(),
                shuffled: true,
            };
            m.playback(PlaybackEvent::QueueChanged(queue.clone()));
            let generation = m.queue_generation;
            m.command(UiCommand::QueueJump(0, generation));
            m.command(UiCommand::QueueRemove(1, generation));
            m.command(UiCommand::QueueMove(0, 1, generation));
            m.command(UiCommand::QueueMove(usize::MAX, 0, generation));
            m.command(UiCommand::QueueMove(0, 2, generation));
            assert_eq!(
                *m.player.commands.lock().unwrap(),
                ["Jump(30)", "Remove(40)", "Move { from: 2, to: 3 }"]
            );
            queue.current = Some(2);
            m.playback(PlaybackEvent::QueueChanged(queue));
            m.command(UiCommand::QueueRemove(0, generation));
            assert_eq!(m.player.commands.lock().unwrap().len(), 3);
            m.command(UiCommand::QueueRemove(0, m.queue_generation));
            assert_eq!(
                m.player.commands.lock().unwrap().last().unwrap(),
                "Remove(40)"
            );
        }

        #[tokio::test]
        async fn stale_queue_commands_cannot_retarget_reordered_entries() {
            let (mut m, _tx) = model_for_test();
            let view = |ids: &[u64]| ytm_player::QueueView {
                items: ids
                    .iter()
                    .map(|&entry| ytm_player::QueueItem {
                        entry,
                        track: track("aaaaaaaaaaa"),
                        suggested: false,
                        dj: false,
                    })
                    .collect(),
                current: None,
                repeat: Default::default(),
                shuffled: false,
            };
            m.playback(PlaybackEvent::QueueChanged(view(&[10, 20])));
            let generation =
                m.ui.all()
                    .iter()
                    .find_map(|u| match u {
                        UiUpdate::Queue { generation, .. } => Some(*generation),
                        _ => None,
                    })
                    .unwrap();
            let commands = [
                UiCommand::QueueJump(0, generation),
                UiCommand::QueueRemove(0, generation),
                UiCommand::QueueMove(0, 1, generation),
            ];
            m.playback(PlaybackEvent::QueueChanged(view(&[20, 10])));
            for command in commands {
                m.command(command);
            }
            assert!(m.player.commands.lock().unwrap().is_empty());
            assert_eq!(m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "The list changed. Try again.")).count(), 3);
            m.command(UiCommand::QueueRemove(0, m.queue_generation));
            assert_eq!(*m.player.commands.lock().unwrap(), ["Remove(20)"]);
        }

        #[tokio::test]
        async fn stale_suggestion_commands_cannot_target_new_results() {
            let (mut m, _tx) = model_for_test();
            let (seq, _) = m.suggest.edit("old").unwrap();
            m.internal(Internal::Suggestions {
                epoch: m.epoch,
                seq,
                result: Ok(Suggestions {
                    queries: vec!["old query".into()],
                    items: vec![Item::Song(track("aaaaaaaaaaa"))],
                }),
            });
            let generation =
                m.ui.all()
                    .iter()
                    .find_map(|u| match u {
                        UiUpdate::Suggestions { generation, .. } => Some(*generation),
                        _ => None,
                    })
                    .unwrap();
            let commands = [
                UiCommand::SuggestionQuery(0, generation),
                UiCommand::SuggestionItem(0, generation),
                UiCommand::SuggestionMenu {
                    generation,
                    index: 0,
                    action: "add-to-queue".into(),
                },
            ];
            let (seq, _) = m.suggest.edit("new").unwrap();
            m.internal(Internal::Suggestions {
                epoch: m.epoch,
                seq,
                result: Ok(Suggestions {
                    queries: vec!["new query".into()],
                    items: vec![Item::Song(track("bbbbbbbbbbb"))],
                }),
            });
            for command in commands {
                m.command(command);
            }
            assert!(m.player.commands.lock().unwrap().is_empty());
            assert_eq!(m.page.route, Route::Home);
            assert_eq!(m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "The list changed. Try again.")).count(), 3);
            m.command(UiCommand::SuggestionMenu {
                generation: m.suggestion_generation,
                index: 0,
                action: "add-to-queue".into(),
            });
            assert!(m.player.commands.lock().unwrap()[0].contains("bbbbbbbbbbb"));
        }

        #[tokio::test]
        async fn stale_page_commands_reject_and_near_end_is_silent() {
            let (mut m, _tx) = model_for_test();
            m.page.cursor = Some("cursor".into());
            m.render_page();
            let generation = m.generation;
            m.render_page();
            m.command(UiCommand::NearEnd(generation));
            assert!(m.tasks.is_empty());
            assert!(!m.ui.all().iter().any(|u| matches!(u, UiUpdate::Toast(_))));
            for command in [
                UiCommand::Activate {
                    generation,
                    row: 0,
                    card: None,
                },
                UiCommand::SeeAll(0, generation),
                UiCommand::HeaderAction(0, generation),
                UiCommand::Chip(0, generation),
            ] {
                m.command(command);
            }
            assert_eq!(m.ui.all().iter().filter(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "The list changed. Try again.")).count(), 4);
        }

        #[tokio::test]
        async fn remove_checks_playlist_identity_even_with_current_generation() {
            let (mut m, _tx) = model_for_test();
            m.page = PageState::loading(Route::Playlist("PLtarget".into()));
            m.page_result(
                m.seq,
                m.page.route.clone(),
                Ok(playlist("PLdifferent", &["aaaaaaaaaaa"])),
            );
            m.command(UiCommand::Menu {
                generation: m.generation,
                row: 1,
                card: None,
                action: "remove-from-playlist".into(),
            });
            assert_eq!(m.mutations, 0);
            assert!(m.tasks.is_empty());
            m.page_result(
                m.seq,
                m.page.route.clone(),
                Ok(playlist("PLtarget", &["aaaaaaaaaaa"])),
            );
            m.command(UiCommand::Menu {
                generation: m.generation,
                row: 1,
                card: None,
                action: "remove-from-playlist".into(),
            });
            tokio::task::yield_now().await;
            assert_eq!(
                m.browse.calls(),
                ["remove:PLtarget:aaaaaaaaaaa:set-aaaaaaaaaaa"]
            );
        }

        #[tokio::test]
        async fn latest_like_failure_rolls_back_without_retry_loop() {
            let (mut m, _tx) = model_for_test();
            m.browse.fail_like.store(true, Ordering::SeqCst);
            let release = m.browse.gated("like:aaaaaaaaaaa:true", || Err(network()));
            m.likes.set("aaaaaaaaaaa", false);
            for _ in 0..3 {
                m.toggle_like("aaaaaaaaaaa");
            }
            release.send(()).unwrap();
            for _ in 0..2 {
                let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
                m.internal(done);
            }
            tokio::task::yield_now().await;
            assert_eq!(
                m.browse.calls(),
                ["like:aaaaaaaaaaa:true", "like:aaaaaaaaaaa:true"]
            );
            assert_eq!(m.browse.max_active_likes.load(Ordering::SeqCst), 1);
            assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(false));
            assert_eq!(m.mutations, 0);
            assert!(m.like_inflight.is_empty());
            assert!(
                m.ui.all()
                    .iter()
                    .any(|u| matches!(u, UiUpdate::Toast(Some(_))))
            );
        }

        fn collection_row() -> Row {
            Row::from_item(&Item::Playlist(PlaylistSummary {
                id: "PLsynthetic".into(),
                title: "synthetic list".into(),
                author: None,
                item_count: None,
                thumbnail: None,
            }))
        }

        fn collection_first(m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>) {
            let PageData::Playlist(mut first) = playlist("PLsynthetic", &["aaaaaaaaaaa"]) else {
                unreachable!()
            };
            first.cursor = Some("rest".into());
            m.browse.reply("page:playlist:PLsynthetic", move || {
                Ok(PageData::Playlist(first))
            });
        }

        #[tokio::test]
        async fn album_collection_actions_inherit_artists_for_live_and_cached_tracks() {
            for action in [
                MenuAction::Play,
                MenuAction::PlayNext,
                MenuAction::AddToQueue,
            ] {
                for cached in [false, true] {
                    let (mut m, _tx) = model_for_test();
                    let PageData::Album(mut page) = album("MPREsynthetic", "Album") else {
                        unreachable!()
                    };
                    page.artists = vec![ytm_core::models::ArtistRef {
                        id: None,
                        name: "Album artist".into(),
                    }];
                    let mut guest = track("ccccccccccc");
                    guest.artists = vec![ytm_core::models::ArtistRef {
                        id: None,
                        name: "Guest artist".into(),
                    }];
                    page.tracks.push(guest);
                    let mut row = collection_row();
                    row.kind = crate::vm::rows::RowKind::Album;
                    row.id = page.id.clone();
                    if cached {
                        m.browse
                            .cache(PageRequest::Album(page.id.clone()), PageData::Album(page));
                        m.browse
                            .reply("page:album:MPREsynthetic", || Err(network()));
                    } else {
                        m.browse.reply("page:album:MPREsynthetic", move || {
                            Ok(PageData::Album(page))
                        });
                    }
                    m.menu(action, row, None);
                    let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    m.internal(done);
                    let commands = m.player.commands.lock().unwrap();
                    assert_eq!(commands.len(), 1);
                    assert!(commands[0].contains("Album artist"));
                    assert!(commands[0].contains("Guest artist"));
                }
            }
        }

        #[tokio::test]
        async fn collection_failure_queues_partial_and_reports_count_for_each_action() {
            for action in [
                MenuAction::Play,
                MenuAction::PlayNext,
                MenuAction::AddToQueue,
            ] {
                let (mut m, _tx) = model_for_test();
                collection_first(&m);
                m.browse.reply("more:rest", || {
                    Ok(PageData::More(MorePage {
                        entries: vec![PlaylistEntry {
                            track: track("bbbbbbbbbbb"),
                            set_video_id: None,
                        }],
                        cursor: Some("fails".into()),
                        ..Default::default()
                    }))
                });
                m.browse.reply("more:fails", || Err(network()));
                m.menu(action, collection_row(), None);
                let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
                m.internal(done);
                let commands = m.player.commands.lock().unwrap();
                assert_eq!(commands.len(), 1);
                assert!(commands[0].contains("aaaaaaaaaaa") && commands[0].contains("bbbbbbbbbbb"));
                assert!(m.ui.all().iter().any(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "Only the first 2 songs could be loaded.")));
            }
        }

        #[tokio::test]
        async fn account_change_cancels_collection_and_discards_completed_result() {
            let (mut m, _tx) = model_for_test();
            collection_first(&m);
            let release = m.browse.gated("more:rest", || {
                Ok(PageData::More(MorePage {
                    entries: vec![PlaylistEntry {
                        track: track("bbbbbbbbbbb"),
                        set_video_id: None,
                    }],
                    cursor: Some("never".into()),
                    ..Default::default()
                }))
            });
            m.collection_tracks(&collection_row(), How::Add);
            tokio::task::yield_now().await;
            assert!(m.browse.calls().contains(&"more:rest".into()));
            m.internal(Internal::SignedIn(Ok(())));
            let _ = release.send(());
            tokio::task::yield_now().await;
            // Only the account reset may reach the player, never the stale collection.
            assert_eq!(*m.player.commands.lock().unwrap(), ["ResetPlaybackOptions"]);
            assert!(!m.browse.calls().contains(&"more:never".into()));

            collection_first(&m);
            m.browse
                .reply("more:rest", || Ok(PageData::More(MorePage::default())));
            m.collection_tracks(&collection_row(), How::Add);
            let done = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let done = m.internal_rx.recv().await.unwrap();
                    if matches!(done, Internal::Tracks { .. }) {
                        break done;
                    }
                }
            })
            .await
            .unwrap();
            m.internal(Internal::SignedIn(Ok(())));
            m.internal(done);
            assert_eq!(
                *m.player.commands.lock().unwrap(),
                ["ResetPlaybackOptions", "ResetPlaybackOptions"]
            );
        }

        #[tokio::test]
        async fn collection_page_and_track_limits_report_partial_results() {
            for track_limit in [false, true] {
                let (mut m, _tx) = model_for_test();
                collection_first(&m);
                if track_limit {
                    m.browse.reply("more:rest", || {
                        Ok(PageData::More(MorePage {
                            entries: (0..5_001)
                                .map(|_| PlaylistEntry {
                                    track: track("bbbbbbbbbbb"),
                                    set_video_id: None,
                                })
                                .collect(),
                            ..Default::default()
                        }))
                    });
                } else {
                    for _ in 0..49 {
                        m.browse.reply("more:rest", || {
                            Ok(PageData::More(MorePage {
                                cursor: Some("rest".into()),
                                ..Default::default()
                            }))
                        });
                    }
                }
                m.collection_tracks(&collection_row(), How::Add);
                let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
                let Internal::Tracks {
                    result: Ok(PageData::Playlist(page)),
                    partial,
                    ..
                } = &done
                else {
                    panic!("playlist result required")
                };
                assert!(*partial);
                assert_eq!(page.entries.len(), if track_limit { 5_000 } else { 1 });
                assert_eq!(m.browse.calls().len(), if track_limit { 2 } else { 50 });
                m.internal(done);
                assert!(m.ui.all().iter().any(
                    |u| matches!(u, UiUpdate::Toast(Some(s)) if s.starts_with("Only the first "))
                ));
            }
        }

        #[tokio::test]
        async fn account_transition_keeps_navigation_on_the_visible_home() {
            for signed_in in [false, true] {
                for settings in [false, true] {
                    let (mut m, _tx) = model_for_test();
                    m.nav.go(Route::Library(LibraryTab::Liked));
                    m.nav.go(Route::Album("MPREold".into()));
                    m.nav.back();
                    let route = if settings {
                        Route::Settings
                    } else {
                        Route::Library(LibraryTab::Liked)
                    };
                    m.nav.replace(route.clone());
                    m.page = PageState::loading(route);
                    m.internal(if signed_in {
                        Internal::SignedIn(Ok(()))
                    } else {
                        Internal::SignedOut(Ok(()))
                    });
                    let expected = if settings {
                        Route::Settings
                    } else {
                        Route::Home
                    };
                    assert_eq!(m.page.route, expected);
                    assert_eq!(m.nav.current(), &expected);
                    assert!(!m.nav.can_back() && !m.nav.can_forward());
                    assert!(m.ui.all().iter().any(|u| matches!(u, UiUpdate::Nav { back: false, forward: false, selected } if *selected == expected.nav_key())));
                    m.command(UiCommand::Open(Route::Album("MPREnew".into())));
                    m.command(UiCommand::Back);
                    assert_eq!(m.page.route, expected);
                    m.command(UiCommand::Forward);
                    assert_eq!(m.page.route, Route::Album("MPREnew".into()));
                }
            }
        }

        #[tokio::test]
        async fn liked_continuation_emits_rows_and_new_hearts() {
            let (mut m, _tx) = model_for_test();
            m.page = PageState::loading(Route::Library(LibraryTab::Liked));
            m.internal(Internal::Page {
                epoch: m.epoch,
                seq: m.seq,
                route: m.page.route.clone(),
                result: Ok(playlist("LM", &["aaaaaaaaaaa"])),
            });
            let mut first = m.ui.pages().last().unwrap().clone();
            m.like_intent.insert("ccccccccccc".into(), false);
            m.set_liked_locally("ccccccccccc", false);
            m.page.cursor = Some("cursor-one".into());
            let more = MorePage {
                entries: vec![
                    PlaylistEntry {
                        track: track("bbbbbbbbbbb"),
                        set_video_id: None,
                    },
                    PlaylistEntry {
                        track: track("ccccccccccc"),
                        set_video_id: None,
                    },
                ],
                ..Default::default()
            };
            m.internal(Internal::More {
                epoch: m.epoch,
                seq: m.seq,
                ticket: m.filter.ticket,
                progress: 0,
                cursor: "cursor-one".into(),
                result: Ok(more),
            });
            assert_eq!(m.likes.get("bbbbbbbbbbb"), Some(true));
            let (appended, liked) =
                m.ui.all()
                    .into_iter()
                    .find_map(|u| match u {
                        UiUpdate::Append { rows, liked, .. } => Some((rows, liked)),
                        _ => None,
                    })
                    .unwrap();
            first.liked.extend(liked);
            for (flat, expected_id, expected_like) in [
                (&appended[0], "bbbbbbbbbbb", true),
                (&appended[1], "ccccccccccc", false),
            ] {
                let FlatRow::Row { row, .. } = flat else {
                    panic!("expected track row")
                };
                assert_eq!(row.id, expected_id);
                assert!(matches!(
                    row.kind,
                    crate::vm::rows::RowKind::Song | crate::vm::rows::RowKind::Video
                ));
                assert_eq!(
                    first.liked.contains(&row.id),
                    expected_like,
                    "Append must carry the model's like state to the frontend"
                );
            }
            assert_eq!(m.likes.get("ccccccccccc"), Some(false));
        }

        #[tokio::test]
        async fn refresh_does_not_retarget_an_already_clicked_remove() {
            let (mut m, _tx) = model_for_test();
            let route = Route::Playlist("PLsynthetic".into());
            m.page = PageState::loading(route.clone());
            m.internal(Internal::Page {
                epoch: m.epoch,
                seq: m.seq,
                route: route.clone(),
                result: Ok(playlist("PLsynthetic", &["aaaaaaaaaaa", "bbbbbbbbbbb"])),
            });
            let clicked = UiCommand::Menu {
                generation: m.generation,
                row: 1,
                card: None,
                action: "remove-from-playlist".into(),
            };
            m.internal(Internal::Page {
                epoch: m.epoch,
                seq: m.seq,
                route,
                result: Ok(playlist("PLsynthetic", &["bbbbbbbbbbb", "aaaaaaaaaaa"])),
            });
            m.command(clicked);
            tokio::task::yield_now().await;
            assert!(m.browse.calls().is_empty(), "stale remove must be rejected");
            assert!(m.ui.all().iter().any(
                |u| matches!(u, UiUpdate::Toast(Some(s)) if s == "The list changed. Try again.")
            ));
        }

        #[tokio::test]
        async fn older_failed_like_does_not_drop_the_latest_odd_toggle() {
            let (mut m, _tx) = model_for_test();
            let release = m.browse.gated("like:aaaaaaaaaaa:true", || Err(network()));
            m.likes.set("aaaaaaaaaaa", false);
            m.toggle_like("aaaaaaaaaaa");
            m.toggle_like("aaaaaaaaaaa");
            m.toggle_like("aaaaaaaaaaa");
            release.send(()).unwrap();
            let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            m.internal(done);
            assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(true));
            tokio::task::yield_now().await;
            assert_eq!(
                m.browse
                    .calls()
                    .iter()
                    .filter(|c| c.starts_with("like:"))
                    .count(),
                2,
                "newer like intent was never sent after the older attempt failed"
            );
            assert_eq!(
                m.browse.calls(),
                ["like:aaaaaaaaaaa:true", "like:aaaaaaaaaaa:true"]
            );
            let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            m.internal(done);
            assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(true));
            assert_eq!(m.browse.max_active_likes.load(Ordering::SeqCst), 1);
            assert_eq!(m.mutations, 0);
        }

        #[tokio::test]
        async fn collection_add_includes_continuation_tracks() {
            let (mut m, _tx) = model_for_test();
            let mut first = match playlist("PLsynthetic", &["aaaaaaaaaaa"]) {
                PageData::Playlist(p) => p,
                _ => unreachable!(),
            };
            first.cursor = Some("cursor-rest".into());
            m.browse.reply("page:playlist:PLsynthetic", move || {
                Ok(PageData::Playlist(first))
            });
            m.browse.reply("more:cursor-rest", || {
                Ok(PageData::More(MorePage {
                    entries: vec![PlaylistEntry {
                        track: track("bbbbbbbbbbb"),
                        set_video_id: None,
                    }],
                    ..Default::default()
                }))
            });
            let row = Row::from_item(&Item::Playlist(PlaylistSummary {
                id: "PLsynthetic".into(),
                title: "synthetic list".into(),
                author: None,
                item_count: None,
                thumbnail: None,
            }));
            m.collection_tracks(&row, How::Add);
            let result = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            m.internal(result);
            assert!(
                m.player
                    .commands
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|c| c.contains("bbbbbbbbbbb")),
                "the playlist action discarded its continuation: {:?}",
                m.player.commands.lock().unwrap()
            );
        }
    }

    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Notify;
    use tokio::sync::{oneshot, watch};
    use ytm_core::bridge::{BridgeError, BridgeStatus, ErrorKind};
    use ytm_core::browse::*;

    type Reply = Box<dyn FnOnce() -> Result<PageData, BrowseError> + Send>;

    struct Scripted {
        reply: Reply,
        gate: Option<oneshot::Receiver<()>>,
    }

    #[derive(Default)]
    struct FakeBrowse {
        cached: Mutex<HashMap<String, (PageData, i64)>>,
        replies: Mutex<HashMap<String, VecDeque<Scripted>>>,
        calls: Mutex<Vec<String>>,
        fail_like: AtomicBool,
        status_reply: Mutex<Option<(oneshot::Receiver<()>, Option<LikeStatus>)>>,
        active_likes: AtomicUsize,
        max_active_likes: AtomicUsize,
    }

    impl FakeBrowse {
        fn cache(&self, req: PageRequest, data: PageData) {
            self.cached
                .lock()
                .unwrap()
                .insert(req.cache_key(), (data, 1_000));
        }
        fn reply(
            &self,
            key: &str,
            reply: impl FnOnce() -> Result<PageData, BrowseError> + Send + 'static,
        ) {
            self.replies
                .lock()
                .unwrap()
                .entry(key.into())
                .or_default()
                .push_back(Scripted {
                    reply: Box::new(reply),
                    gate: None,
                });
        }
        fn gated(
            &self,
            key: &str,
            reply: impl FnOnce() -> Result<PageData, BrowseError> + Send + 'static,
        ) -> oneshot::Sender<()> {
            let (tx, rx) = oneshot::channel();
            self.replies
                .lock()
                .unwrap()
                .entry(key.into())
                .or_default()
                .push_back(Scripted {
                    reply: Box::new(reply),
                    gate: Some(rx),
                });
            tx
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        async fn answer(&self, key: String) -> Result<PageData, BrowseError> {
            self.calls.lock().unwrap().push(key.clone());
            let scripted = self
                .replies
                .lock()
                .unwrap()
                .get_mut(&key)
                .and_then(VecDeque::pop_front);
            let Some(Scripted { reply, gate }) = scripted else {
                return Err(BrowseError::Bridge(BridgeError::Down));
            };
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            reply()
        }
    }

    impl BrowsePort for FakeBrowse {
        fn cached_page(&self, req: &PageRequest) -> Option<(PageData, i64)> {
            self.cached.lock().unwrap().get(&req.cache_key()).cloned()
        }
        async fn fetch_page(&self, req: &PageRequest) -> Result<PageData, BrowseError> {
            self.answer(format!("page:{}", req.cache_key())).await
        }
        async fn search_page(
            &self,
            query: &str,
            _filter: Option<SearchFilter>,
        ) -> Result<PageData, BrowseError> {
            self.answer(format!("search:{query}")).await
        }
        async fn suggestions_for(&self, query: &str) -> Result<Suggestions, BrowseError> {
            self.calls.lock().unwrap().push(format!("suggest:{query}"));
            Ok(Suggestions {
                queries: vec![format!("{query} live")],
                items: vec![],
            })
        }
        async fn more_page(&self, cursor: &str) -> Result<MorePage, BrowseError> {
            match self.answer(format!("more:{cursor}")).await? {
                PageData::More(m) => Ok(m),
                _ => Err(BrowseError::Decode("not a more page".into())),
            }
        }
        async fn set_like(&self, video_id: &str, liked: bool) -> Result<(), BrowseError> {
            let active = self.active_likes.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active_likes.fetch_max(active, Ordering::SeqCst);
            let key = format!("like:{video_id}:{liked}");
            let scripted = self
                .replies
                .lock()
                .unwrap()
                .get(&key)
                .is_some_and(|r| !r.is_empty());
            let result = if scripted {
                self.answer(key).await.map(|_| ())
            } else {
                self.calls.lock().unwrap().push(key);
                if self.fail_like.load(std::sync::atomic::Ordering::SeqCst) {
                    Err(BrowseError::Bridge(BridgeError::Remote {
                        kind: ErrorKind::Network,
                        message: "x".into(),
                        retryable: true,
                    }))
                } else {
                    Ok(())
                }
            };
            self.active_likes.fetch_sub(1, Ordering::SeqCst);
            result
        }
        async fn track_like_status(
            &self,
            video_id: &str,
        ) -> Result<Option<LikeStatus>, BrowseError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("status:{video_id}"));
            let reply = self.status_reply.lock().unwrap().take();
            if let Some((gate, status)) = reply {
                let _ = gate.await;
                self.calls.lock().unwrap().push("status:replied".into());
                Ok(status)
            } else {
                Ok(None)
            }
        }
        async fn add_to_playlist(
            &self,
            playlist_id: &str,
            video_id: &str,
            allow: bool,
        ) -> Result<(), BrowseError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("add:{playlist_id}:{video_id}:{allow}"));
            Ok(())
        }
        async fn remove_from_playlist(
            &self,
            playlist_id: &str,
            video_id: &str,
            set: &str,
        ) -> Result<(), BrowseError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("remove:{playlist_id}:{video_id}:{set}"));
            Ok(())
        }
        async fn create_playlist(
            &self,
            title: &str,
            video_id: &str,
        ) -> Result<String, BrowseError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("create:{title}:{video_id}"));
            Ok("PLnew".into())
        }
    }

    struct FakePlayer {
        commands: Mutex<Vec<String>>,
        acknowledgments: Mutex<Vec<oneshot::Sender<()>>>,
        snapshots: Mutex<Vec<oneshot::Sender<ytm_player::controller::PlaybackSnapshot>>>,
        events: broadcast::Sender<PlaybackEvent>,
    }

    impl PlayerPort for FakePlayer {
        fn send(&self, command: Command) {
            self.commands.lock().unwrap().push(format!("{command:?}"));
            match command {
                Command::Sync(reply) => self.acknowledgments.lock().unwrap().push(reply),
                Command::SnapshotWithBoundary { reply, .. } => {
                    self.snapshots.lock().unwrap().push(reply)
                }
                _ => {}
            }
        }
        fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent> {
            self.events.subscribe()
        }
        fn set_volume(&self, _: f64) {}
        fn set_mute(&self, muted: bool) {
            self.commands.lock().unwrap().push(format!("mute:{muted}"));
        }
        fn set_normalization(&self, _: bool) {}
        fn set_audio_studio(&self, settings: ytm_player::StudioSettings) {
            self.commands
                .lock()
                .unwrap()
                .push(format!("studio:{settings:?}"));
        }
        fn audio_studio_failed(&self) -> bool {
            false
        }
        fn audio_devices(&self) -> Vec<AudioDevice> {
            vec![AudioDevice {
                name: "auto".into(),
                description: "Default".into(),
            }]
        }
        fn set_audio_device(&self, _: &str) -> bool {
            true
        }
    }

    struct FakeAccount {
        signed_in: bool,
        status: watch::Sender<BridgeStatus>,
        wait_login: bool,
        login_gate: Mutex<Option<oneshot::Receiver<()>>>,
        entered: AtomicBool,
        cancelled: AtomicBool,
        cancel: Notify,
        sign_out_calls: AtomicUsize,
        sign_out_gate: Mutex<Option<oneshot::Receiver<()>>>,
        sign_out_finished: AtomicBool,
    }

    impl FakeAccount {
        fn new(signed_in: bool) -> Self {
            Self {
                signed_in,
                status: watch::channel(BridgeStatus::Ready).0,
                wait_login: false,
                login_gate: Mutex::new(None),
                entered: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
                cancel: Notify::new(),
                sign_out_calls: AtomicUsize::new(0),
                sign_out_gate: Mutex::new(None),
                sign_out_finished: AtomicBool::new(false),
            }
        }
    }

    impl AccountPort for FakeAccount {
        async fn signed_in(&self) -> bool {
            self.signed_in
        }
        async fn ensure_session(&self) -> Result<bool, BridgeError> {
            Ok(self.signed_in)
        }
        async fn sign_in(&self, _jar: CookieJar) -> Result<(), SignInError> {
            Ok(())
        }
        async fn sign_out(&self) -> Result<(), String> {
            self.sign_out_calls.fetch_add(1, Ordering::SeqCst);
            let gate = self.sign_out_gate.lock().unwrap().take();
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            self.sign_out_finished.store(true, Ordering::SeqCst);
            Ok(())
        }
        async fn login_window(&self) -> Result<Option<CookieJar>, String> {
            let gate = self.login_gate.lock().unwrap().take();
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            self.entered.store(true, Ordering::SeqCst);
            if self.wait_login {
                self.cancel.notified().await;
            }
            Ok(None)
        }
        fn cancel_login(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            self.cancel.notify_waiters();
        }
        fn bridge_status(&self) -> watch::Receiver<BridgeStatus> {
            self.status.subscribe()
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    pub enum Recorded {
        QueueIdentity(u64, u64, Vec<u64>),
        LikeKnown(u64, String, Option<bool>),
        LikesReset(u64),
        LikePending(u64, String, bool),
        Navigation(u64, super::super::ports::Navigation),
        Account(u64),
        Ready(u64),
        Pagination(u64, bool),
        Mutations(u64, usize),
        Update(Box<UiUpdate>),
    }
    #[derive(Default)]
    pub struct FakeUi(
        Mutex<Vec<UiUpdate>>,
        Mutex<Vec<Recorded>>,
        AtomicBool,
        AtomicBool,
        Mutex<Vec<(bool, usize, Option<std::io::ErrorKind>)>>,
    );

    impl UiSink for FakeUi {
        fn settings_saved(
            &self,
            settings: &Settings,
            device: usize,
            error: Option<std::io::ErrorKind>,
        ) {
            self.4
                .lock()
                .unwrap()
                .push((settings.normalization, device, error));
        }
        fn observes_queue_identity(&self) -> bool {
            self.3.load(Ordering::SeqCst)
        }
        fn queue_identity(&self, epoch: u64, generation: u64, ids: Vec<u64>) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::QueueIdentity(epoch, generation, ids));
        }
        fn like_known(&self, epoch: u64, id: &str, liked: Option<bool>) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::LikeKnown(epoch, id.into(), liked));
        }
        fn likes_reset(&self, epoch: u64) {
            self.1.lock().unwrap().push(Recorded::LikesReset(epoch));
        }
        fn like_pending(&self, epoch: u64, id: &str, pending: bool) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::LikePending(epoch, id.into(), pending));
        }
        fn mutations_pending(&self, epoch: u64, count: usize) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::Mutations(epoch, count));
        }
        fn navigation(&self, visit: u64, movement: super::super::ports::Navigation) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::Navigation(visit, movement));
        }
        fn pagination(&self, generation: u64, loading: bool) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::Pagination(generation, loading));
        }
        fn account_changed(&self, epoch: u64) {
            self.1.lock().unwrap().push(Recorded::Account(epoch));
        }
        fn fences_playback_metadata(&self) -> bool {
            self.2.load(Ordering::SeqCst)
        }
        fn playback_ready(&self, epoch: u64) {
            self.1.lock().unwrap().push(Recorded::Ready(epoch));
        }
        fn send(&self, update: UiUpdate) {
            self.1
                .lock()
                .unwrap()
                .push(Recorded::Update(Box::new(update.clone())));
            self.0.lock().unwrap().push(update);
        }
    }

    impl FakeUi {
        pub fn all(&self) -> Vec<UiUpdate> {
            self.0.lock().unwrap().clone()
        }
        fn pages(&self) -> Vec<PageView> {
            self.all()
                .into_iter()
                .filter_map(|u| match u {
                    UiUpdate::Page(p) => Some(p),
                    _ => None,
                })
                .collect()
        }
        fn last_banner(&self) -> Option<Option<BannerView>> {
            self.all().into_iter().rev().find_map(|u| match u {
                UiUpdate::Banner(b) => Some(b),
                _ => None,
            })
        }
    }

    struct Harness {
        browse: Arc<FakeBrowse>,
        player: Arc<FakePlayer>,
        ui: Arc<FakeUi>,
        tx: mpsc::UnboundedSender<UiCommand>,
        account: Arc<FakeAccount>,
        task: JoinHandle<()>,
    }

    fn harness(browse: FakeBrowse, signed_in: bool) -> Harness {
        harness_account(browse, FakeAccount::new(signed_in))
    }

    fn harness_account(browse: FakeBrowse, account: FakeAccount) -> Harness {
        let browse = Arc::new(browse);
        let player = Arc::new(FakePlayer {
            commands: Mutex::default(),
            acknowledgments: Mutex::default(),
            snapshots: Mutex::default(),
            events: broadcast::channel(16).0,
        });
        let account = Arc::new(account);
        let ui = Arc::new(FakeUi::default());
        let (model, tx) = AppModel::new(
            browse.clone(),
            player.clone(),
            account.clone(),
            ui.clone(),
            Settings::default(),
            None,
        );
        let task = tokio::spawn(model.run());
        Harness {
            browse,
            player,
            ui,
            tx,
            account,
            task,
        }
    }

    async fn until(ui: &FakeUi, what: &str, pred: impl Fn(&[UiUpdate]) -> bool) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if pred(&ui.all()) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}: {:#?}",
                ui.all()
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    fn titles(p: &PageView) -> Vec<String> {
        p.rows
            .iter()
            .filter_map(|r| match r {
                FlatRow::Title { text, .. } => Some(text.clone()),
                FlatRow::Row { row, .. } => Some(row.title.clone()),
                FlatRow::Header(h) => Some(h.title.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn track(id: &str) -> Track {
        Track {
            video_id: id.into(),
            title: id.into(),
            artists: vec![],
            album: None,
            duration_s: Some(100),
            thumbnail: None,
        }
    }

    fn home(shelf: &str) -> PageData {
        PageData::Home(HomePage {
            cursor: None,
            shelves: vec![Shelf {
                title: shelf.into(),
                items: vec![Item::Song(track("aaaaaaaaaaa"))],
                more: None,
            }],
        })
    }

    fn album(id: &str, title: &str) -> PageData {
        PageData::Album(AlbumPage {
            id: id.into(),
            title: title.into(),
            artists: vec![],
            year: None,
            album_type: None,
            thumbnail: None,
            track_count: None,
            duration_text: None,
            playlist_id: None,
            tracks: vec![track("bbbbbbbbbbb")],
            shelves: vec![],
        })
    }

    fn playlist(id: &str, ids: &[&str]) -> PageData {
        PageData::Playlist(PlaylistPage {
            id: id.into(),
            title: format!("List {id}"),
            author: None,
            description: None,
            track_count: None,
            thumbnail: None,
            editable: true,
            cursor: None,
            entries: ids
                .iter()
                .map(|v| PlaylistEntry {
                    track: track(v),
                    set_video_id: Some(format!("set-{v}")),
                })
                .collect(),
        })
    }

    #[tokio::test]
    async fn pin_actions_store_header_and_row_artwork() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        let url = "https://i.ytimg.com/vi/synthetic/pin.jpg";
        let mut data = playlist("PLsynthetic", &[]);
        if let PageData::Playlist(p) = &mut data {
            p.thumbnail = Some(url.into());
        }
        m.page = PageState::loading(Route::Playlist("VLPLsynthetic".into()));
        m.page_result(m.seq, m.page.route.clone(), Ok(data));
        let Some(Section::Header(header)) = m.page.sections.first() else {
            panic!("header")
        };
        let action = header
            .actions
            .iter()
            .position(|a| *a == HeaderAction::Pin)
            .unwrap();
        m.header_action(action);
        assert_eq!(
            Settings::load(&path).pinned[0].thumbnail.as_deref(),
            Some(url)
        );
        let mut row = Row::from_track(&track("PLrow"));
        row.kind = crate::vm::rows::RowKind::Playlist;
        row.thumbnail = Some(url.into());
        m.menu(MenuAction::Pin, row, None);
        assert_eq!(
            Settings::load(&path).pinned[1].thumbnail.as_deref(),
            Some(url)
        );
    }

    #[tokio::test]
    async fn pinned_artwork_backfills_once_without_overwriting_or_redundant_saves() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        m.settings
            .toggle_pin("VLPLsynthetic", "Original title", None);
        let url = "https://i.ytimg.com/vi/synthetic/pin.jpg";
        for thumbnail in [
            None,
            Some(""),
            Some("https://invalid.example/art.jpg"),
            Some(url),
            Some(url),
            Some("https://i.ytimg.com/vi/synthetic/new.jpg"),
        ] {
            let already_filled = m.settings.pinned[0].thumbnail.is_some();
            let mut data = playlist("PLsynthetic", &[]);
            if let PageData::Playlist(p) = &mut data {
                p.thumbnail = thumbnail.map(str::to_owned);
            }
            // Removing our disposable file makes an unexpected save directly observable.
            if path.exists() {
                std::fs::remove_file(&path).unwrap();
            }
            m.ui.0.lock().unwrap().clear();
            m.page = PageState::loading(Route::Playlist("PLsynthetic".into()));
            m.page_result(m.seq, m.page.route.clone(), Ok(data));
            let changed = !already_filled && thumbnail == Some(url);
            assert_eq!(path.exists(), changed);
            assert_eq!(
                m.ui.all()
                    .iter()
                    .filter(|u| matches!(u, UiUpdate::Pinned(_)))
                    .count(),
                usize::from(changed)
            );
            assert_eq!(m.settings.pinned[0].title, "Original title");
            if changed {
                assert_eq!(
                    Settings::load(&path).pinned[0].thumbnail.as_deref(),
                    Some(url)
                );
            }
            if changed || already_filled {
                assert_eq!(m.settings.pinned[0].thumbnail.as_deref(), Some(url));
            }
        }
    }

    fn network() -> BrowseError {
        BrowseError::Bridge(BridgeError::Remote {
            kind: ErrorKind::Network,
            message: "x".into(),
            retryable: true,
        })
    }

    #[tokio::test]
    async fn cached_page_shows_first_then_fresh() {
        let b = FakeBrowse::default();
        b.cache(PageRequest::Home, home("Old shelf"));
        b.reply("page:home", || Ok(home("New shelf")));
        let h = harness(b, true);
        until(&h.ui, "fresh home", |_| {
            h.ui.pages()
                .iter()
                .any(|p| titles(p).contains(&"New shelf".into()))
        })
        .await;
        let pages = h.ui.pages();
        assert!(titles(&pages[0]).contains(&"Old shelf".into()));
        assert_eq!(pages[0].status, "Updating…");
        assert_eq!(pages.last().unwrap().status, "");
    }

    #[tokio::test]
    async fn late_result_for_previous_route_is_dropped() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("Home shelf")));
        let release_a = b.gated("page:album:MPREa", || Ok(album("MPREa", "Album A")));
        b.reply("page:album:MPREb", || Ok(album("MPREb", "Album B")));
        let h = harness(b, true);
        until(&h.ui, "home", |_| {
            h.ui.pages().iter().any(|p| p.status.is_empty())
        })
        .await;
        h.tx.send(open(Route::Album("MPREa".into()))).unwrap();
        h.tx.send(open(Route::Album("MPREb".into()))).unwrap();
        until(&h.ui, "album B", |_| {
            h.ui.pages()
                .iter()
                .any(|p| titles(p).contains(&"Album B".into()))
        })
        .await;
        release_a.send(()).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let last = h.ui.pages().last().cloned().unwrap();
        assert!(titles(&last).contains(&"Album B".into()));
        assert!(
            !h.ui
                .pages()
                .iter()
                .skip_while(|p| !titles(p).contains(&"Album B".into()))
                .any(|p| titles(p).contains(&"Album A".into()))
        );
    }

    fn open(r: Route) -> UiCommand {
        UiCommand::Open(r)
    }

    #[tokio::test]
    async fn offline_refresh_keeps_cached_page_marked_offline() {
        let b = FakeBrowse::default();
        b.cache(PageRequest::Home, home("Saved shelf"));
        b.reply("page:home", || Err(network()));
        b.reply("page:home", || Ok(home("Fresh shelf")));
        let h = harness(b, true);
        until(&h.ui, "offline status", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| p.status.starts_with("Offline"))
        })
        .await;
        assert!(titles(h.ui.pages().last().unwrap()).contains(&"Saved shelf".into()));
        let banner = h.ui.last_banner().flatten().unwrap();
        assert_eq!(banner.action, Some(BannerAction::Retry));
        h.tx.send(UiCommand::Retry).unwrap();
        until(&h.ui, "recovered", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"Fresh shelf".into()))
        })
        .await;
        until(&h.ui, "banner cleared", |_| {
            h.ui.last_banner() == Some(None)
        })
        .await;
    }

    #[tokio::test]
    async fn auth_expired_shows_sign_in_banner_and_keeps_page() {
        let b = FakeBrowse::default();
        b.cache(PageRequest::Home, home("Saved shelf"));
        b.reply("page:home", || Err(BrowseError::SignedOut));
        let h = harness(b, true);
        until(&h.ui, "sign-in banner", |_| {
            h.ui.last_banner()
                .flatten()
                .is_some_and(|b| b.action == Some(BannerAction::SignIn))
        })
        .await;
        assert!(titles(h.ui.pages().last().unwrap()).contains(&"Saved shelf".into()));
    }

    #[tokio::test]
    async fn expired_cursor_reloads_page() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        let list = |c: Option<&str>| {
            PageData::List(ItemList {
                items: vec![Item::Song(track("ccccccccccc"))],
                cursor: c.map(Into::into),
            })
        };
        b.reply("page:library:songs", move || Ok(list(Some("c1"))));
        b.reply("more:c1", || Err(BrowseError::CursorExpired));
        b.reply("page:library:songs", move || Ok(list(None)));
        let h = harness(b, true);
        h.tx.send(open(Route::Library(crate::vm::nav::LibraryTab::Songs)))
            .unwrap();
        until(&h.ui, "songs", |_| {
            h.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:library:songs")
                .count()
                == 1
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        h.tx.send(UiCommand::NearEnd(h.ui.pages().last().unwrap().generation))
            .unwrap();
        h.tx.send(UiCommand::NearEnd(h.ui.pages().last().unwrap().generation))
            .unwrap();
        until(&h.ui, "reload", |_| {
            h.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:library:songs")
                .count()
                == 2
        })
        .await;
        assert_eq!(
            h.browse.calls().iter().filter(|c| *c == "more:c1").count(),
            1,
            "one request per cursor"
        );
        let progress: Vec<_> =
            h.ui.1
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    Recorded::Pagination(g, l) => Some((*g, *l)),
                    _ => None,
                })
                .collect();
        assert_eq!(progress.len(), 2);
        assert_eq!(progress[0], (progress[1].0, true));
        assert!(!progress[1].1);

        assert!(
            h.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(t)) if t.contains("changed")))
        );
    }

    #[tokio::test]
    async fn back_restores_page_from_memory_without_fetching() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        b.reply("page:album:MPREa", || Ok(album("MPREa", "Album A")));
        b.reply("page:album:MPREb", || Ok(album("MPREb", "Album B")));
        let h = harness(b, true);
        h.tx.send(open(Route::Album("MPREa".into()))).unwrap();
        until(&h.ui, "A", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"Album A".into()) && p.status.is_empty())
        })
        .await;
        h.tx.send(open(Route::Album("MPREb".into()))).unwrap();
        until(&h.ui, "B", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"Album B".into()) && p.status.is_empty())
        })
        .await;
        h.tx.send(UiCommand::Back).unwrap();
        until(&h.ui, "A again", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"Album A".into()))
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            h.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:album:MPREa")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn activating_a_playlist_row_queues_the_whole_list() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        b.reply("page:playlist:PLx", || {
            Ok(playlist(
                "PLx",
                &["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"],
            ))
        });
        let h = harness(b, true);
        h.tx.send(open(Route::Playlist("PLx".into()))).unwrap();
        until(&h.ui, "playlist", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| p.status.is_empty() && p.rows.len() == 4)
        })
        .await;
        h.tx.send(UiCommand::Activate {
            generation: h.ui.pages().last().unwrap().generation,
            row: 2,
            card: None,
        })
        .unwrap();
        let player = h.player.clone();
        until(&h.ui, "play", move |_| {
            player
                .commands
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.starts_with("PlayNow"))
        })
        .await;
        let cmd = h
            .player
            .commands
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.starts_with("PlayNow"))
            .cloned()
            .unwrap();
        assert!(
            cmd.contains("start: 1") && cmd.matches("video_id").count() == 3,
            "{cmd}"
        );
    }

    #[tokio::test]
    async fn like_toggle_is_optimistic_and_reverts_on_failure() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        let h = harness(b, true);
        until(&h.ui, "home", |_| {
            h.ui.pages().last().is_some_and(|p| p.status.is_empty())
        })
        .await;
        h.tx.send(UiCommand::Menu {
            generation: h.ui.pages().last().unwrap().generation,
            row: 1,
            card: None,
            action: "like".into(),
        })
        .unwrap();
        until(&h.ui, "liked", |u| {
            u.iter()
                .any(|x| matches!(x, UiUpdate::RowLiked { liked: true, .. }))
        })
        .await;
        assert!(h.browse.calls().contains(&"like:aaaaaaaaaaa:true".into()));
        h.browse
            .fail_like
            .store(true, std::sync::atomic::Ordering::SeqCst);
        h.tx.send(UiCommand::Menu {
            generation: h.ui.pages().last().unwrap().generation,
            row: 1,
            card: None,
            action: "like".into(),
        })
        .unwrap();
        until(&h.ui, "reverted", |u| {
            u.iter()
                .filter(|x| matches!(x, UiUpdate::RowLiked { liked: true, .. }))
                .count()
                == 2
        })
        .await;
        assert!(
            h.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(_))))
        );
    }

    #[tokio::test]
    async fn duplicate_add_asks_before_adding() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        b.cache(
            PageRequest::Playlist("PLx".into()),
            playlist("PLx", &["aaaaaaaaaaa"]),
        );
        b.cache(
            PageRequest::Library(LibrarySection::Playlists),
            PageData::List(ItemList {
                cursor: None,
                items: vec![Item::Playlist(PlaylistSummary {
                    id: "VLPLx".into(),
                    title: "Mine".into(),
                    author: None,
                    item_count: None,
                    thumbnail: None,
                })],
            }),
        );
        let h = harness(b, true);
        until(&h.ui, "home", |_| {
            h.ui.pages().last().is_some_and(|p| p.status.is_empty())
        })
        .await;
        h.tx.send(UiCommand::Menu {
            generation: h.ui.pages().last().unwrap().generation,
            row: 1,
            card: None,
            action: "add-to-playlist".into(),
        })
        .unwrap();
        until(&h.ui, "dialog", |u| {
            u.iter().any(
                |x| matches!(x, UiUpdate::Dialog(DialogView::AddToPlaylist(l)) if l.len() == 1),
            )
        })
        .await;
        h.tx.send(UiCommand::PlaylistChosen(0)).unwrap();
        until(&h.ui, "duplicate", |u| {
            u.iter()
                .any(|x| matches!(x, UiUpdate::Dialog(DialogView::Duplicate(_))))
        })
        .await;
        h.tx.send(UiCommand::Duplicate(true)).unwrap();
        until(&h.ui, "added", |_| {
            h.browse
                .calls()
                .contains(&"add:VLPLx:aaaaaaaaaaa:true".into())
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn suggestions_are_debounced_to_the_latest_edit() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        let h = harness(b, true);
        for text in ["d", "da", "daf"] {
            h.tx.send(UiCommand::SearchEdited(text.into())).unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let suggests: Vec<_> = h
            .browse
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("suggest:"))
            .collect();
        assert_eq!(suggests, vec!["suggest:daf".to_owned()]);
        assert!(h.ui.all().iter().any(|u| matches!(u, UiUpdate::Suggestions { view: Some(s), .. } if s.queries == vec!["daf live".to_owned()])));
    }

    #[tokio::test]
    async fn suggestion_menu_adds_its_track_and_closes_suggestions() {
        let (mut m, _tx) = model_for_test();
        m.page.sections = vec![Section::Rows {
            rows: vec![Row::from_track(&track("aaaaaaaaaaa"))],
            list: true,
        }];
        let suggested = track("bbbbbbbbbbb");
        m.suggestions = Some(SuggestionsView {
            queries: vec![],
            rows: vec![Row::from_track(&suggested)],
        });
        let (pending, _) = m.suggest.edit("pending").unwrap();

        m.command(UiCommand::SuggestionMenu {
            generation: m.suggestion_generation,
            index: 0,
            action: "add-to-queue".into(),
        });

        assert_eq!(
            *m.player.commands.lock().unwrap(),
            vec![format!("{:?}", Command::Add(vec![suggested]))]
        );
        assert!(m.suggestions.is_none());
        assert!(matches!(
            m.ui.all().last(),
            Some(UiUpdate::Suggestions { view: None, .. })
        ));
        assert!(!m.suggest.is_current(pending));
    }

    fn like_command(h: &Harness) -> UiCommand {
        UiCommand::Menu {
            generation: h.ui.pages().last().unwrap().generation,
            row: 1,
            card: None,
            action: "like".into(),
        }
    }

    fn songs(cursor: Option<&str>) -> PageData {
        PageData::List(ItemList {
            items: vec![Item::Song(track("ccccccccccc"))],
            cursor: cursor.map(Into::into),
        })
    }

    async fn ready_home(h: &Harness) {
        until(&h.ui, "home ready", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| p.ready && p.status.is_empty())
        })
        .await;
    }

    #[tokio::test]
    async fn set_paused_forwards_the_explicit_state() {
        let (mut model, _tx) = model_for_test();
        model.command(UiCommand::SetPaused(true));
        model.command(UiCommand::SetPaused(false));
        assert_eq!(
            *model.player.commands.lock().unwrap(),
            ["SetPaused(true)", "SetPaused(false)"]
        );
    }

    #[tokio::test]
    async fn update_commands_persist_the_setting_forward_and_toast_each_notice_once() {
        use crate::updates::{Action, UpdatesPort, View};
        struct Port {
            state: watch::Sender<View>,
            actions: Mutex<Vec<Action>>,
        }
        impl UpdatesPort for Port {
            fn action(&self, action: Action) {
                self.actions.lock().unwrap().push(action);
            }
            fn state(&self) -> watch::Receiver<View> {
                self.state.subscribe()
            }
        }
        let (mut model, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        model.settings_path = Some(path.clone());
        let port = Arc::new(Port {
            state: watch::channel(View::default()).0,
            actions: Mutex::new(vec![]),
        });
        model = model.with_updates(port.clone());
        model.command(UiCommand::Update(Action::Enable(false)));
        assert!(!Settings::load(&path).check_updates);
        for action in [
            Action::Enable(true),
            Action::CheckNow,
            Action::Install("0.2.0".into()),
        ] {
            model.command(UiCommand::Update(action.clone()));
            assert_eq!(port.actions.lock().unwrap().last(), Some(&action));
        }
        assert!(Settings::load(&path).check_updates);
        let toasts = |model: &AppModel<_, _, _, FakeUi>| {
            model
                .ui
                .all()
                .iter()
                .filter(
                    |u| matches!(u, UiUpdate::Toast(Some(t)) if t == "Sillon 0.2.0 is available"),
                )
                .count()
        };
        port.state
            .send_modify(|v| v.notice = Some((1, "Sillon 0.2.0 is available".into())));
        model.push_updates();
        model.push_updates();
        assert_eq!(toasts(&model), 1);
        assert!(matches!(model.ui.all().last(), Some(UiUpdate::Updates(v)) if v.notice.is_some()));
    }

    #[tokio::test]
    async fn extension_vm_forwards_consent_and_persists_host_disables() {
        use crate::extensions::ExtensionsPort;
        use ytm_extensions::{Action, Confirmation, Row, State};
        struct Port {
            state: watch::Sender<State>,
            actions: Mutex<Vec<Action>>,
        }
        impl ExtensionsPort for Port {
            fn state(&self) -> watch::Receiver<State> {
                self.state.subscribe()
            }
            fn action(&self, action: Action) -> bool {
                self.actions.lock().unwrap().push(action);
                true
            }
            fn open_folder(&self) {}
            fn view_error(&self, _: &str) {}
        }
        let (mut model, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        model.settings_path = Some(path.clone());
        let port = Arc::new(Port {
            state: watch::channel(State::default()).0,
            actions: Mutex::new(vec![]),
        });
        model = model.with_extensions(port.clone());
        model.push_extensions();
        assert!(
            matches!(model.ui.all().last(), Some(UiUpdate::Extensions(s)) if s.rows.is_empty())
        );
        for action in [
            Action::Toggle("fake-ext".into(), true),
            Action::Cancel,
            Action::Confirm(7),
            Action::Toggle("fake-ext".into(), false),
            Action::Rescan,
        ] {
            model.command(UiCommand::Extension(action.clone()));
            assert_eq!(port.actions.lock().unwrap().last(), Some(&action));
        }
        assert!(
            model.settings.extensions.is_empty(),
            "commands alone never grant consent"
        );
        for status in [
            "Disabled",
            "Waiting for session",
            "Running",
            "Failed: protocol",
            "Invalid: manifest",
        ] {
            let enabled = status == "Running";
            port.state.send_modify(|s| {
                s.rows = vec![Row {
                    id: "fake-ext".into(),
                    name: "Fake".into(),
                    version: "1".into(),
                    description: "Synthetic".into(),
                    status: status.into(),
                    enabled,
                    valid: !status.starts_with("Invalid"),
                }];
                s.confirmation = (!enabled).then(|| Confirmation {
                    id: "fake-ext".into(),
                    text: "Only enable ones you trust.".into(),
                    serial: 7,
                });
                s.preferences.insert(
                    "fake-ext".into(),
                    ytm_extensions::manifest::Consent {
                        enabled,
                        capabilities: [ytm_extensions::manifest::Capability::Track].into(),
                    },
                );
            });
            model.push_extensions();
            assert_eq!(
                Settings::load(&path).extensions["fake-ext"].enabled,
                enabled
            );
            assert!(
                matches!(model.ui.all().last(),Some(UiUpdate::Extensions(s)) if s.rows[0].status == status && s.confirmation.is_some() != enabled)
            );
        }
    }

    struct FakeIntegrations {
        configs: Mutex<Vec<ytm_integrations::IntegrationConfig>>,
        requests: Mutex<Vec<ytm_integrations::LastfmRequest>>,
        status: watch::Sender<ytm_integrations::IntegrationStatus>,
    }

    impl FakeIntegrations {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                configs: Mutex::default(),
                requests: Mutex::default(),
                status: watch::channel(Default::default()).0,
            })
        }
    }

    impl crate::vm::ports::IntegrationsPort for FakeIntegrations {
        fn configure(&self, config: ytm_integrations::IntegrationConfig) {
            self.configs.lock().unwrap().push(config);
        }
        fn lastfm(&self, request: ytm_integrations::LastfmRequest) {
            self.requests.lock().unwrap().push(request);
        }
        fn status(&self) -> watch::Receiver<ytm_integrations::IntegrationStatus> {
            self.status.subscribe()
        }
    }

    #[tokio::test]
    async fn integration_settings_save_configure_and_forward_requests() {
        use ytm_integrations::LastfmRequest;
        for attach in [false, true] {
            let (mut m, _tx) = model_for_test();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            m.settings_path = Some(path.clone());
            let port = FakeIntegrations::new();
            if attach {
                m = m.with_integrations(port.clone());
            }
            for command in [
                UiCommand::MediaControls(false),
                UiCommand::MediaControls(true),
                UiCommand::CloseToTray(true),
                UiCommand::TrayIcon(false),
                UiCommand::TrayIcon(true),
                UiCommand::CloseToTray(false),
                UiCommand::DiscordEnabled(true),
                UiCommand::DiscordEnabled(false),
                UiCommand::DiscordWhenPaused(1),
                UiCommand::DiscordWhenPaused(0),
                UiCommand::LastfmEnabled(true),
                UiCommand::LastfmEnabled(false),
                UiCommand::WidgetServer(true),
                UiCommand::ControlPipe(true),
                UiCommand::WidgetServer(false),
                UiCommand::ControlPipe(false),
            ] {
                m.command(command.clone());
                let saved = Settings::load(&path);
                assert_eq!(saved.integrations, m.settings.integrations);
                match command {
                    UiCommand::MediaControls(v) => assert_eq!(saved.integrations.media_controls, v),
                    UiCommand::TrayIcon(v) => assert_eq!(saved.integrations.tray, v),
                    UiCommand::CloseToTray(v) => assert_eq!(saved.integrations.close_to_tray, v),
                    UiCommand::DiscordEnabled(v) => {
                        assert_eq!(saved.integrations.discord.enabled, v)
                    }
                    UiCommand::LastfmEnabled(v) => assert_eq!(saved.integrations.lastfm.enabled, v),
                    UiCommand::WidgetServer(v) => {
                        assert_eq!(saved.integrations.widget_server, v);
                        assert_eq!(saved.integrations.to_config().widget_server, v);
                    }
                    UiCommand::ControlPipe(v) => {
                        assert_eq!(saved.integrations.control_pipe, v);
                        assert_eq!(saved.integrations.to_config().control_pipe, v);
                    }
                    UiCommand::DiscordWhenPaused(v) => assert_eq!(
                        saved.integrations.discord.when_paused,
                        if v == 0 {
                            crate::settings::WhenPaused::Clear
                        } else {
                            crate::settings::WhenPaused::Paused
                        }
                    ),
                    _ => unreachable!(),
                }
                if attach {
                    assert_eq!(
                        port.configs.lock().unwrap().last(),
                        Some(&saved.integrations.to_config())
                    );
                }
                let updates = m.ui.0.lock().unwrap();
                let Some(UiUpdate::Settings(view)) = updates.last() else {
                    panic!("settings update");
                };
                assert_eq!(
                    view.close_to_tray,
                    saved.integrations.tray && saved.integrations.close_to_tray
                );
                assert_eq!(view.widget_server, saved.integrations.widget_server);
                assert_eq!(view.control_pipe, saved.integrations.control_pipe);
                if command == UiCommand::TrayIcon(false) {
                    assert!(saved.integrations.close_to_tray);
                }
            }
            let before = m.settings.clone();
            let count = port.configs.lock().unwrap().len();
            m.command(UiCommand::DiscordWhenPaused(2));
            m.command(UiCommand::DiscordWhenPaused(usize::MAX));
            assert_eq!(m.settings, before);
            assert_eq!(port.configs.lock().unwrap().len(), count);
            for command in [
                UiCommand::LastfmConnect,
                UiCommand::LastfmCancel,
                UiCommand::LastfmDisconnect,
            ] {
                m.command(command);
            }
            assert_eq!(
                *port.requests.lock().unwrap(),
                if attach {
                    vec![
                        LastfmRequest::Connect,
                        LastfmRequest::Cancel,
                        LastfmRequest::Disconnect,
                    ]
                } else {
                    vec![]
                }
            );
        }
    }

    #[tokio::test]
    async fn integration_status_watch_repushes_settings() {
        use ytm_integrations::{
            DiscordStatus, IntegrationStatus, LastfmState, LastfmStatus, LocalApiProblem,
            LocalApiStatus,
        };
        let (m, tx) = model_for_test();
        let ui = m.ui.clone();
        let port = FakeIntegrations::new();
        let m = m.with_integrations(port.clone());
        let task = tokio::spawn(m.run());
        let status = IntegrationStatus {
            discord: DiscordStatus::WaitingForDiscord,
            lastfm: LastfmStatus {
                state: LastfmState::Authorizing,
                ..Default::default()
            },
            widget_server: LocalApiStatus::Failed(LocalApiProblem::InUse),
            control_pipe: LocalApiStatus::Listening,
        };
        port.status.send_replace(status);
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if ui.0.lock().unwrap().iter().any(|u| {
                    matches!(u, UiUpdate::Settings(v)
                    if v.discord_text == "Waiting for Discord to start."
                    && v.lastfm_text == "Approve access in your browser to finish connecting."
                    && v.lastfm_action == "cancel"
                    && v.widget_server_text == messages::widget_server_text(LocalApiStatus::Failed(LocalApiProblem::InUse))
                    && v.control_pipe_text == messages::control_pipe_text(LocalApiStatus::Listening))
                }) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        ui.0.lock().unwrap().clear();
        port.status.send_replace(IntegrationStatus {
            discord: DiscordStatus::Connected,
            lastfm: LastfmStatus {
                state: LastfmState::Connected,
                user: Some("synthetic-user".into()),
                pending: 2,
                ..Default::default()
            },
            ..Default::default()
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if ui.0.lock().unwrap().iter().any(|u| matches!(u, UiUpdate::Settings(v)
                    if v.discord_text == "Showing your music on Discord."
                    && v.lastfm_text == "Connected as synthetic-user. 2 scrobbles waiting to be sent."
                    && v.lastfm_action == "disconnect")) { break; }
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        drop(tx);
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
    }

    struct FakeLocalHistory {
        status: watch::Sender<crate::listening_history::Status>,
        actions: Mutex<Vec<(Option<u64>, crate::listening_history::Action)>>,
        index: watch::Sender<crate::library_index::Status>,
        configured: Mutex<Vec<bool>>,
        refreshes: std::sync::atomic::AtomicUsize,
    }
    impl crate::vm::ports::ListeningHistoryPort for FakeLocalHistory {
        fn configure_index(&self, enabled: bool) {
            self.configured.lock().unwrap().push(enabled);
        }
        fn refresh_index(&self) {
            self.refreshes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
            self.index.subscribe()
        }
        fn status(&self) -> watch::Receiver<crate::listening_history::Status> {
            self.status.subscribe()
        }
        fn action(
            &self,
            session: Option<u64>,
            _account: String,
            action: crate::listening_history::Action,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async move {
                self.actions.lock().unwrap().push((session, action));
            })
        }
    }
    #[tokio::test]
    async fn listening_history_commands_persist_and_require_scope_bound_confirmation() {
        use crate::listening_history::{Action, Status};
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        let port = Arc::new(FakeLocalHistory {
            status: watch::channel(Status {
                session: Some(1),
                account: Some("pending:1".into()),
                text: "No plays recorded yet".into(),
                available: true,
            })
            .0,
            actions: Mutex::default(),
            index: watch::channel(crate::library_index::Status::default()).0,
            configured: Mutex::default(),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
        });
        m.history = Some(port.clone());
        for on in [true, false] {
            m.command(UiCommand::ListeningHistory(on));
            assert_eq!(Settings::load(&path).listening_history, on);
        }
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .any(|c| c == "SetListeningHistory(false)")
        );
        m.command(UiCommand::HistoryDelete);
        assert!(port.actions.lock().unwrap().is_empty());
        assert_eq!(m.history_confirm, Some((Some(1), "pending:1".into())));
        m.command(UiCommand::HistoryDeleteCancel);
        assert!(m.history_confirm.is_none());
        m.command(UiCommand::HistoryDelete);
        port.status.send_replace(Status {
            session: Some(2),
            account: Some("pending:2".into()),
            text: "Waiting to identify your account…".into(),
            available: true,
        });
        m.command(UiCommand::HistoryDelete);
        assert_eq!(m.history_confirm, Some((Some(2), "pending:2".into())));
        assert!(port.actions.lock().unwrap().is_empty());
        m.command(UiCommand::HistoryDelete);
        let message = m.internal_rx.recv().await.unwrap();
        m.internal(message);
        assert_eq!(*port.actions.lock().unwrap(), [(Some(2), Action::Delete)]);
        m.command(UiCommand::HistoryExport);
        let message = m.internal_rx.recv().await.unwrap();
        m.internal(message);
        assert_eq!(
            port.actions.lock().unwrap().last(),
            Some(&(Some(2), Action::Export))
        );
        assert!(m.ui.all().iter().any(|u| matches!(u,UiUpdate::Settings(v) if v.history_text=="Waiting to identify your account…")));
        assert_eq!(m.mutations, 0);
        assert!(
            !m.ui
                .1
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, Recorded::Mutations(_, _)))
        );
    }

    #[tokio::test]
    async fn library_index_settings_consent_refresh_and_scope_safe_status() {
        let (mut m, _tx) = model_for_test();
        m.health.signed_in = true;
        let account = "a".repeat(64);
        let port = Arc::new(FakeLocalHistory {
            status: watch::channel(crate::listening_history::Status {
                session: Some(1),
                account: Some(account.clone()),
                text: String::new(),
                available: true,
            })
            .0,
            actions: Mutex::default(),
            configured: Mutex::default(),
            refreshes: std::sync::atomic::AtomicUsize::new(0),
            index: watch::channel(crate::library_index::Status {
                session: Some(1),
                account: Some(account),
                text: "Library index: 4 songs from 2 sources".into(),
                refreshing: false,
            })
            .0,
        });
        m.history = Some(port.clone());
        m.command(UiCommand::LibraryIndexRefresh);
        assert_eq!(port.refreshes.load(std::sync::atomic::Ordering::SeqCst), 0);
        m.command(UiCommand::ListeningHistory(true));
        m.command(UiCommand::LibraryIndexRefresh);
        assert_eq!(port.refreshes.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(*port.configured.lock().unwrap(), [true]);
        m.push_settings();
        assert!(m.ui.all().iter().any(|u| matches!(u,UiUpdate::Settings(v) if v.library_index_enabled && v.library_index_text.contains("4 songs"))));
        port.index.send_modify(|s| s.refreshing = true);
        m.push_settings();
        assert!(
            matches!(m.ui.all().last(),Some(UiUpdate::Settings(v)) if !v.library_index_enabled)
        );
        m.health.signed_in = false;
        m.command(UiCommand::LibraryIndexRefresh);
        assert_eq!(port.refreshes.load(std::sync::atomic::Ordering::SeqCst), 1);
        port.status.send_modify(|s| {
            s.session = Some(2);
            s.account = Some("pending:2".into());
        });
        m.push_settings();
        assert!(
            matches!(m.ui.all().last(),Some(UiUpdate::Settings(v)) if v.library_index_text.contains("waiting to identify") && !v.library_index_enabled)
        );
        m.command(UiCommand::ListeningHistory(false));
        assert_eq!(*port.configured.lock().unwrap(), [true, false]);
        assert_eq!(m.mutations, 0);
        assert!(
            !m.ui
                .1
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, Recorded::Mutations(_, _)))
        );
    }

    #[tokio::test]
    async fn studio_presets_modify_save_rename_delete_reset_bypass_and_reload() {
        use studio_model::Command as S;
        let (mut m, _tx) = model_for_test();
        assert!(!m.settings.audio_studio.enabled);
        m.command(UiCommand::AudioStudio(S::Select("Bass boost".into())));
        assert_eq!(m.settings.audio_studio.bands[0], 4.);
        m.command(UiCommand::AudioStudio(S::Band(0, 3.5)));
        assert_eq!(
            m.settings.audio_studio.selected_preset,
            ytm_player::studio::CUSTOM
        );
        m.command(UiCommand::AudioStudio(S::SaveAs("Mine".into())));
        assert_eq!(m.settings.audio_studio.selected_preset, "Mine");
        m.command(UiCommand::AudioStudio(S::Rename("Personal".into())));
        assert_eq!(m.settings.audio_studio.user_presets[0].name, "Personal");
        m.command(UiCommand::AudioStudio(S::Enable(true)));
        m.command(UiCommand::AudioStudio(S::Enable(false)));
        assert_eq!(m.settings.audio_studio.bands[0], 3.5);
        assert_eq!(m.settings.audio_studio.selected_preset, "Personal");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).audio_studio, m.settings.audio_studio);
        m.command(UiCommand::AudioStudio(S::ConfirmDelete));
        assert_eq!(m.settings.audio_studio.user_presets.len(), 1);
        m.command(UiCommand::AudioStudio(S::Delete));
        assert!(matches!(m.ui.all().last(), Some(UiUpdate::AudioStudio(v)) if v.confirm_delete));
        m.command(UiCommand::AudioStudio(S::CancelDelete));
        m.command(UiCommand::AudioStudio(S::ConfirmDelete));
        assert_eq!(m.settings.audio_studio.user_presets.len(), 1);
        m.command(UiCommand::AudioStudio(S::Delete));
        m.command(UiCommand::AudioStudio(S::Select("Flat".into())));
        m.command(UiCommand::AudioStudio(S::ConfirmDelete));
        assert_eq!(m.settings.audio_studio.user_presets.len(), 1);
        m.command(UiCommand::AudioStudio(S::Select("Personal".into())));
        m.command(UiCommand::AudioStudio(S::Delete));
        m.command(UiCommand::AudioStudio(S::ConfirmDelete));
        assert!(m.settings.audio_studio.user_presets.is_empty());
        m.command(UiCommand::AudioStudio(S::Reset));
        assert_eq!(m.settings.audio_studio.preamp, 0.);
        assert_eq!(m.settings.audio_studio.bands, [0.; 10]);
        assert_eq!(m.settings.audio_studio.selected_preset, "Flat");
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.starts_with("studio:"))
        );
        m.command(UiCommand::AudioStudio(S::Rename(
            "Cannot rename builtin".into(),
        )));
        assert!(
            matches!(m.ui.all().last(), Some(UiUpdate::AudioStudio(v)) if !v.status.is_empty())
        );
        m.command(UiCommand::AudioStudio(S::SaveAs("flat".into())));
        assert!(m.settings.audio_studio.user_presets.is_empty());
    }

    fn model_for_test() -> (
        AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>,
        mpsc::UnboundedSender<UiCommand>,
    ) {
        AppModel::new(
            Arc::new(FakeBrowse::default()),
            Arc::new(FakePlayer {
                commands: Mutex::default(),
                acknowledgments: Mutex::default(),
                snapshots: Mutex::default(),
                events: broadcast::channel(16).0,
            }),
            Arc::new(FakeAccount::new(true)),
            Arc::new(FakeUi::default()),
            Settings::default(),
            None,
        )
    }

    #[tokio::test]
    async fn fix_round1_navigation_acknowledges_only_accepted_moves_before_their_pages() {
        use super::super::ports::Navigation as N;
        let (mut m, _) = model_for_test();
        m.command(UiCommand::Back); // Rejected: no intent may leak into a later visit.
        m.open(Route::Album("a".into()), Open::Push);
        m.open(Route::Artist("b".into()), Open::Push);
        m.command(UiCommand::Back);
        m.command(UiCommand::Back);
        m.command(UiCommand::Back);
        m.command(UiCommand::Forward);
        m.open(Route::Album("c".into()), Open::Push);
        m.command(UiCommand::Forward); // Push invalidated forward history.
        m.command(UiCommand::Retry);
        let recorded = m.ui.1.lock().unwrap();
        let moves: Vec<_> = recorded
            .iter()
            .filter_map(|r| match r {
                Recorded::Navigation(_, n) => Some(*n),
                _ => None,
            })
            .collect();
        assert_eq!(
            moves,
            [N::Push, N::Push, N::Back, N::Back, N::Forward, N::Push]
        );
        for (i, r) in recorded.iter().enumerate() {
            if let Recorded::Navigation(visit, _) = r {
                assert!(recorded[i+1..].iter().any(|r| matches!(r, Recorded::Update(u) if matches!(u.as_ref(),UiUpdate::Page(p) if p.visit==*visit))));
            }
        }
    }

    #[tokio::test]
    async fn fix_round1_pagination_progress_balances_every_ending_path_and_ignores_old_owners() {
        for end in [
            "retry",
            "reclick",
            "reload",
            "navigate",
            "account",
            "seq",
            "ticket",
            "epoch",
            "success",
            "error",
            "expired",
            "supersede",
        ] {
            let (mut m, _) = model_for_test();
            m.page = PageState::loading(Route::Home);
            m.page.freshness = Freshness::Fresh;
            m.page.cursor = Some("cursor".into());
            m.near_end();
            let (owner_serial, generation) = m.more_progress.unwrap();
            let (epoch, seq, ticket) = (m.epoch, m.seq, m.filter.ticket);
            let result = match end {
                "error" => Err(BrowseError::SignedOut),
                "expired" => Err(BrowseError::CursorExpired),
                _ => Ok(MorePage::default()),
            };
            match end {
                "retry" => m.command(UiCommand::Retry),
                "reclick" => m.command(UiCommand::NavKey("home".into())),
                "reload" => m.load(Route::Home),
                "navigate" => m.open(Route::Settings, Open::Push),
                "account" => m.request_account(AccountOperation::SignOut),
                "supersede" => m.start_more("next".into()),
                _ => {
                    match end {
                        "seq" => m.seq += 1,
                        "ticket" => m.filter.ticket += 1,
                        "epoch" => m.epoch += 1,
                        _ => {}
                    }
                    m.internal(Internal::More {
                        epoch,
                        seq,
                        ticket,
                        progress: owner_serial,
                        cursor: "cursor".into(),
                        result,
                    });
                }
            }
            let progress: Vec<_> =
                m.ui.1
                    .lock()
                    .unwrap()
                    .iter()
                    .filter_map(|r| match r {
                        Recorded::Pagination(g, b) => Some((*g, *b)),
                        _ => None,
                    })
                    .collect();
            assert_eq!(
                &progress[..2],
                &[(generation, true), (generation, false)],
                "{end}"
            );
            if end == "supersede" {
                assert_eq!(progress.len(), 3);
                let owner = m.more_progress;
                m.internal(Internal::More {
                    epoch,
                    seq,
                    ticket,
                    progress: owner_serial,
                    cursor: "cursor".into(),
                    result: Ok(MorePage::default()),
                });
                assert_eq!(
                    m.more_progress, owner,
                    "old completion must not end the new request"
                );
                m.cancel_filter_load();
            } else {
                assert_eq!(progress.len(), 2, "{end}");
                assert!(m.more_progress.is_none(), "{end}");
            }
        }
    }

    #[tokio::test]
    async fn startup_now_uses_saved_volume_without_initial_player_event() {
        let (base, _) = model_for_test();
        let (mut model, _tx) = AppModel::new(
            base.browse,
            base.player,
            base.account,
            base.ui,
            Settings {
                volume: 3.,
                ..Settings::default()
            },
            None,
        );
        model.push_settings();
        model.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Paused));
        model.playback(PlaybackEvent::TrackChanged(None));
        let updates = model.ui.all();
        let now: Vec<_> = updates
            .iter()
            .filter_map(|u| {
                if let UiUpdate::Now(n) = u {
                    Some(n)
                } else {
                    None
                }
            })
            .collect();
        assert!(!now.is_empty());
        assert!(now.iter().all(|n| n.volume == 3.));
        model.playback(PlaybackEvent::Volume(4.));
        assert_eq!(model.playing.now().volume, 4.);
    }

    #[tokio::test]
    async fn bounded_frontend_ingress_runs_and_closes_without_legacy_sender() {
        let (model, legacy) = model_for_test();
        drop(legacy);
        let player = model.player.clone();
        let (tx, receiver) = mpsc::channel(1);
        let task = tokio::spawn(model.with_command_receiver(receiver).run());
        tx.send(UiCommand::Next).await.unwrap();
        drop(tx);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        assert!(
            player
                .commands
                .lock()
                .unwrap()
                .contains(&"Next".to_string())
        );
    }
    #[tokio::test]
    async fn playback_metadata_waits_for_controller_ack_and_rejects_old_epochs() {
        let (mut m, _tx) = model_for_test();
        m.ui.2.store(true, Ordering::SeqCst);
        m.ui.3.store(true, Ordering::SeqCst);
        m.internal(Internal::SignedOut(Ok(())));
        m.ui.1.lock().unwrap().clear();
        // Neither stale commands nor valid route activations acknowledge player metadata.
        m.command(UiCommand::Activate {
            generation: m.generation - 1,
            row: 0,
            card: None,
        });
        m.run_activation(Activation::Open(Route::Library(LibraryTab::Playlists)));
        assert!(m.player.acknowledgments.lock().unwrap().is_empty());
        assert_eq!(m.playback_fence, PlaybackFence::Fenced);
        m.command(UiCommand::TogglePause);
        m.queue_tracks(vec![track("duplicate")], How::Next);
        m.queue_tracks(vec![track("duplicate")], How::Next);
        m.command(UiCommand::ToggleQueue);
        m.command(UiCommand::Volume(1.));
        assert!(
            !m.ui
                .1
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Recorded::Ready(_)))
        );
        assert_eq!(m.player.acknowledgments.lock().unwrap().len(), 1);
        let entries = (1..=3)
            .map(|entry| ytm_player::QueueItem {
                entry,
                track: track("duplicate"),
                suggested: false,
                dj: false,
            })
            .collect::<Vec<_>>();
        m.playback(PlaybackEvent::QueueChanged(ytm_player::QueueView {
            items: entries.clone(),
            current: Some(0),
            repeat: ytm_player::Repeat::Off,
            shuffled: false,
        }));
        m.playback(PlaybackEvent::TrackChanged(Some(entries[0].clone())));
        m.playback(PlaybackEvent::Volume(1.));
        m.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Playing));
        m.player
            .acknowledgments
            .lock()
            .unwrap()
            .pop()
            .unwrap()
            .send(())
            .unwrap();
        tokio::task::yield_now().await;
        m.player
            .snapshots
            .lock()
            .unwrap()
            .pop()
            .unwrap()
            .send(ytm_player::controller::PlaybackSnapshot {
                queue: ytm_player::QueueView {
                    items: entries.clone(),
                    current: Some(0),
                    repeat: ytm_player::Repeat::Off,
                    shuffled: false,
                },
                track: Some(entries[0].clone()),
                events: m.player.subscribe(),
            })
            .unwrap();
        let ack = m.internal_rx.recv().await.unwrap();
        // Other transition jobs may already be queued.
        m.internal(ack);
        while !m
            .ui
            .1
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Recorded::Ready(1)))
        {
            let msg = m.internal_rx.recv().await.unwrap();
            m.internal(msg);
        }
        let updates = m.ui.all();
        assert!(
            matches!(updates.last(), Some(UiUpdate::Now(n)) if n.playing && n.volume == 1. && n.title == "duplicate")
        );
        assert!(
            matches!(&updates[updates.len()-2], UiUpdate::Queue { rows, .. } if rows.len() == 2 && rows[0] == rows[1])
        );
        {
            let trace = m.ui.1.lock().unwrap();
            let ready = trace
                .iter()
                .position(|e| matches!(e, Recorded::Ready(1)))
                .unwrap();
            assert_eq!(
                trace[ready + 1],
                Recorded::QueueIdentity(1, m.queue_generation, vec![2, 3])
            );
            assert!(
                matches!(&trace[ready + 2], Recorded::Update(u) if matches!(u.as_ref(), UiUpdate::Queue { generation, .. } if *generation == m.queue_generation))
            );
        }
        m.command(UiCommand::TogglePause);
        m.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Paused));
        assert!(matches!(m.ui.all().last(), Some(UiUpdate::Now(n)) if !n.playing));
        m.internal(Internal::SignedOut(Ok(())));
        m.ui.1.lock().unwrap().clear();
        m.internal(Internal::PlaybackAcknowledged {
            epoch: 1,
            token: 0,
            snapshot: None,
        });
        assert!(m.ui.1.lock().unwrap().is_empty());
        m.command(UiCommand::Next);
        let (epoch, token) = m.playback_sync.unwrap();
        m.internal(Internal::PlaybackAcknowledged {
            epoch,
            token: token - 1,
            snapshot: None,
        });
        assert_eq!(m.playback_fence, PlaybackFence::Awaiting { epoch, token });
        m.internal(Internal::PlaybackAcknowledged {
            epoch,
            token,
            snapshot: None,
        });
        assert_eq!(m.playback_fence, PlaybackFence::Fenced);
        m.command(UiCommand::Next);
        let retry = m.playback_sync.unwrap();
        assert_ne!(retry, (epoch, token));
        m.internal(Internal::PlaybackAcknowledged {
            epoch,
            token,
            snapshot: None,
        });
        assert_eq!(m.playback_sync, Some(retry));
        assert_eq!(
            m.playback_fence,
            PlaybackFence::Awaiting {
                epoch: retry.0,
                token: retry.1
            }
        );
    }

    #[tokio::test]
    async fn shortcuts_edits_reset_and_volume_commands() {
        use crate::shortcuts::{Action, Edit};
        let (mut m, _tx) = model_for_test();
        m.command(UiCommand::ShortcutEdit(Edit::Assign(
            Action::Next,
            "Ctrl+Alt+N".into(),
            false,
        )));
        assert_eq!(m.settings.shortcuts.binding(Action::Next), "Ctrl+Alt+N");
        m.command(UiCommand::ShortcutEdit(Edit::Global(Action::Next, true)));
        m.command(UiCommand::ShortcutEdit(Edit::GlobalEnabled(true)));
        assert!(m.settings.shortcuts.global_enabled);
        assert!(m.settings.shortcuts.global_actions.contains("next"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        m.command(UiCommand::ShortcutEdit(Edit::Clear(Action::PlayPause)));
        assert_eq!(m.settings.shortcuts.binding(Action::PlayPause), "");
        m.save_settings_now();
        assert_eq!(Settings::load(&path).shortcuts, m.settings.shortcuts);
        m.command(UiCommand::ShortcutEdit(Edit::Global(Action::Next, false)));
        assert!(!m.settings.shortcuts.global_actions.contains("next"));
        m.command(UiCommand::ShortcutEdit(Edit::Global(Action::Home, true)));
        assert!(!m.settings.shortcuts.global_actions.contains("home"));
        m.command(UiCommand::ShortcutEdit(Edit::Reset(Action::PlayPause)));
        assert_eq!(m.settings.shortcuts.binding(Action::PlayPause), "Space");
        m.command(UiCommand::ShortcutEdit(Edit::ResetAll));
        assert_eq!(m.settings.shortcuts, crate::shortcuts::Settings::default());
        m.command(UiCommand::Shortcut(Action::VolumeDown));
        assert_eq!(m.settings.volume, 95.);
        // Mute toggles the player's real mute and leaves the saved volume alone.
        m.command(UiCommand::Shortcut(Action::Mute));
        assert_eq!(m.settings.volume, 95.);
        assert!(m.muted);
        m.command(UiCommand::Shortcut(Action::Mute));
        assert_eq!(m.settings.volume, 95.);
        assert!(!m.muted);
        m.command(UiCommand::Shortcut(Action::VolumeUp));
        assert_eq!(m.settings.volume, 100.);
        m.command(UiCommand::Shortcut(Action::VolumeUp));
        assert_eq!(m.settings.volume, 100.);
    }

    #[tokio::test]
    async fn lyric_seek_requires_current_epoch_entry_and_ready_playback() {
        let (mut m, _tx) = model_for_test();
        m.epoch = 7;
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 11,
            track: track("aaaaaaaaaaa"),
            suggested: false,
            dj: false,
        })));
        let seek = |epoch, entry, seconds| UiCommand::SeekEntry {
            epoch,
            entry,
            seconds,
        };
        m.command(seek(6, 11, 42.));
        m.command(seek(7, 10, 42.));
        for seconds in [f64::NAN, f64::INFINITY, -1., 100.] {
            m.command(seek(7, 11, seconds));
        }
        m.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Loading));
        m.command(seek(7, 11, 42.));
        m.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Paused));
        m.busy_account = true;
        m.command(seek(7, 11, 42.));
        m.busy_account = false;
        m.playback_fence = PlaybackFence::Fenced;
        m.command(seek(7, 11, 42.));
        assert!(m.player.commands.lock().unwrap().is_empty());
        m.playback_fence = PlaybackFence::Ready;
        m.command(seek(7, 11, 42.));
        assert_eq!(
            *m.player.commands.lock().unwrap(),
            ["SeekEntry { entry: 11, seconds: 42.0 }"]
        );
    }

    #[tokio::test]
    async fn session_actions_reject_stale_epochs_tokens_and_playing_resume() {
        let (mut m, _tx) = model_for_test();
        let epoch = m.epoch;
        m.playback(PlaybackEvent::PlaybackOptions {
            sleep: Default::default(),
            fade: false,
            undo: Some(5),
            resume: Some((9, 17.)),
        });
        m.command(UiCommand::UndoQueueEdit { epoch, token: 4 });
        m.command(UiCommand::ResumeSession { epoch, token: 8 });
        m.command(UiCommand::UndoQueueEdit { epoch, token: 5 });
        m.command(UiCommand::ResumeSession { epoch, token: 9 });
        m.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Playing));
        m.command(UiCommand::ResumeSession { epoch, token: 9 });
        m.playback(PlaybackEvent::State(ytm_player::PlaybackStatus::Paused));
        m.begin_account_change();
        m.command(UiCommand::UndoQueueEdit { epoch, token: 5 });
        m.command(UiCommand::ResumeSession { epoch, token: 9 });
        assert_eq!(
            *m.player.commands.lock().unwrap(),
            [
                "UndoQueueEdit(5)",
                "ResumeSession(9)",
                "ResetPlaybackOptions"
            ]
        );
    }

    #[tokio::test]
    async fn session_playback_options_follow_the_controller_and_reset_on_account_change() {
        use ytm_player::SleepTimer;
        let (mut m, _tx) = model_for_test();
        let volume = m.settings.volume;
        m.command(UiCommand::SetSleepTimer(SleepTimer::Minutes(15)));
        m.command(UiCommand::SetTrackFade(true));
        m.playback(PlaybackEvent::PlaybackOptions {
            sleep: SleepTimer::Minutes(15),
            fade: true,
            undo: None,
            resume: None,
        });
        assert_eq!(m.playing.now().sleep, SleepTimer::Minutes(15));
        assert!(m.playing.now().track_fade);
        m.begin_account_change();
        assert_eq!(m.settings.volume, volume);
        assert_eq!(
            *m.player.commands.lock().unwrap(),
            [
                "SetSleepTimer(Minutes(15))",
                "SetTrackFade(true)",
                "ResetPlaybackOptions"
            ]
        );
    }

    #[tokio::test]
    async fn absolute_shuffle_and_repeat_reach_the_player_unchanged() {
        let (mut m, _tx) = model_for_test();
        for command in [
            UiCommand::SetRepeat(ytm_player::Repeat::One),
            UiCommand::SetRepeat(ytm_player::Repeat::One),
            UiCommand::SetShuffle(true),
            UiCommand::SetShuffle(true),
            UiCommand::SetShuffle(false),
        ] {
            m.command(command);
        }
        assert_eq!(
            *m.player.commands.lock().unwrap(),
            [
                "SetRepeat(One)",
                "SetRepeat(One)",
                "SetShuffle(true)",
                "SetShuffle(true)",
                "SetShuffle(false)"
            ]
        );
    }

    #[tokio::test]
    async fn shortcuts_dispatch_existing_playback_commands_and_clamp_seek_steps() {
        use crate::shortcuts::Action;
        let (mut m, _tx) = model_for_test();
        m.command(UiCommand::Shortcut(Action::SeekForward));
        assert!(m.player.commands.lock().unwrap().is_empty());
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track("aaaaaaaaaaa"),
            suggested: false,
            dj: false,
        })));
        for action in [
            Action::PlayPause,
            Action::Next,
            Action::Previous,
            Action::Shuffle,
            Action::Repeat,
        ] {
            m.command(UiCommand::Shortcut(action));
        }
        for (position, action) in [
            (40., Action::SeekForward),
            (40., Action::SeekBack),
            (95., Action::SeekForward),
            (5., Action::SeekBack),
        ] {
            m.playback(PlaybackEvent::Position { secs: position });
            m.command(UiCommand::Shortcut(action));
        }
        assert_eq!(
            *m.player.commands.lock().unwrap(),
            [
                "TogglePause",
                "Next",
                "Previous",
                "ToggleShuffle",
                "CycleRepeat",
                "Seek(50.0)",
                "Seek(30.0)",
                "Seek(100.0)",
                "Seek(0.0)"
            ]
        );
        for _ in 0..2 {
            m.command(UiCommand::Shortcut(Action::Queue));
            assert!(m.queue_open);
        }
    }

    #[tokio::test]
    async fn mini_mode_and_actions_share_one_controller_without_reload_or_seek() {
        let (mut m, _tx) = model_for_test();
        m.settings.mini_player.last_mini = true;
        assert!(!m.mini_mode, "startup always uses the full window");
        let player = m.player.clone();
        for expected in [true, false, true] {
            m.command(UiCommand::ToggleMiniPlayer);
            assert_eq!(m.mini_mode, expected);
            assert_eq!(m.settings.mini_player.last_mini, expected);
            assert!(
                matches!(m.ui.all().last(), Some(UiUpdate::MiniPlayerMode { mini, .. }) if *mini == expected)
            );
        }
        assert!(player.commands.lock().unwrap().is_empty());
        for command in [
            UiCommand::TogglePause,
            UiCommand::Previous,
            UiCommand::Next,
            UiCommand::Seek(15.),
        ] {
            m.command(command);
        }
        assert!(Arc::ptr_eq(&player, &m.player));
        assert_eq!(
            *player.commands.lock().unwrap(),
            ["TogglePause", "Previous", "Next", "Seek(15.0)"]
        );
        m.command(UiCommand::ExpandMiniPlayer);
        m.command(UiCommand::ExpandMiniPlayer);
        assert!(!m.mini_mode && !m.settings.mini_player.last_mini);
        assert_eq!(player.commands.lock().unwrap().len(), 4);
        m.health.signed_in = true;
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track("aaaaaaaaaaa"),
            suggested: false,
            dj: false,
        })));
        m.likes.set("aaaaaaaaaaa", false);
        m.command(UiCommand::LikeCurrent);
        assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(true));
        tokio::task::yield_now().await;
        assert_eq!(
            m.browse
                .calls()
                .iter()
                .filter(|call| *call == "like:aaaaaaaaaaa:true")
                .count(),
            1
        );
        m.command(UiCommand::MiniPlayerOnTop(false));
        assert!(!m.settings.mini_player.keep_on_top);
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Settings(v) if !v.mini_player_on_top))
        );
    }

    #[tokio::test]
    async fn activation_recovery_persists_actual_mode_and_reports_failure_without_playback() {
        for mode in [false, true] {
            let (mut m, _tx) = model_for_test();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("synthetic.toml");
            m.settings_path = Some(path.clone());
            if mode {
                m.command(UiCommand::ToggleMiniPlayer);
            }
            m.command(UiCommand::MiniPlayerModeFailed {
                revision: m.mini_revision,
                actual: !mode,
            });
            assert_eq!(m.mini_mode, !mode);
            m.save_settings_now();
            assert_eq!(Settings::load(&path).mini_player.last_mini, !mode);
            assert!(
                matches!(m.ui.all().last(), Some(UiUpdate::Toast(Some(text)))
                if text == "Could not switch player window.")
            );
            assert!(m.player.commands.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn mini_failure_is_fenced_and_preferences_reload() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.toml");
        m.settings_path = Some(path.clone());
        m.command(UiCommand::ToggleMiniPlayer);
        let old = m.mini_revision;
        m.command(UiCommand::ExpandMiniPlayer);
        m.command(UiCommand::MiniPlayerModeFailed {
            revision: old,
            actual: true,
        });
        assert!(!m.mini_mode, "stale failures cannot change a newer mode");
        m.command(UiCommand::ToggleMiniPlayer);
        m.command(UiCommand::MiniPlayerModeFailed {
            revision: m.mini_revision,
            actual: false,
        });
        assert!(!m.mini_mode);
        m.command(UiCommand::ToggleMiniPlayer);
        m.command(UiCommand::MiniPlayerPosition(
            crate::mini_player::Position {
                x: -20.,
                y: 40.,
                monitor: "synthetic".into(),
            },
        ));
        m.command(UiCommand::MiniPlayerOnTop(false));
        m.save_settings_now();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.mini_player, m.settings.mini_player);
        let (model, _) = AppModel::new(
            m.browse.clone(),
            m.player.clone(),
            m.account.clone(),
            m.ui.clone(),
            loaded,
            None,
        );
        assert!(!model.mini_mode);
        assert!(model.settings.mini_player.last_mini);
    }

    #[tokio::test]
    async fn optional_mutation_progress_balances_like_and_playlist_success_failure() {
        let (mut m, _tx) = model_for_test();
        let epoch = m.epoch;
        m.likes.set("aaaaaaaaaaa", false);
        m.toggle_like("aaaaaaaaaaa");
        let event = m.internal_rx.recv().await.unwrap();
        assert!(matches!(event, Internal::LikeDone { .. }));
        m.internal(event);
        m.add_to_playlist("PLsynthetic".into(), "aaaaaaaaaaa".into(), false);
        let event = m.internal_rx.recv().await.unwrap();
        assert!(matches!(event, Internal::Done { .. }));
        m.internal(event);
        m.dialog = Dialog::Adding {
            video_id: "aaaaaaaaaaa".into(),
        };
        m.create_playlist("Fixture");
        let event = m.internal_rx.recv().await.unwrap();
        assert!(matches!(event, Internal::Done { .. }));
        m.internal(event);
        m.page = PageState::loading(Route::Playlist("PLsynthetic".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("PLsynthetic", &["aaaaaaaaaaa"])),
        );
        let (section, index, row) = m
            .page
            .sections
            .iter()
            .enumerate()
            .find_map(|(section, s)| match s {
                Section::Rows { rows, .. } => rows.first().map(|r| (section, 0, r.clone())),
                _ => None,
            })
            .unwrap();
        m.menu(MenuAction::RemoveFromPlaylist, row, Some((section, index)));
        let event = m.internal_rx.recv().await.unwrap();
        assert!(matches!(event, Internal::Done { .. }));
        // Exercise the same completion path with an offline result: progress must end before feedback.
        if let Internal::Done {
            epoch,
            toast,
            reload,
            ..
        } = event
        {
            m.internal(Internal::Done {
                epoch,
                toast,
                reload,
                result: Err(BrowseError::SignedOut),
            });
        }
        let events: Vec<_> =
            m.ui.1
                .lock()
                .unwrap()
                .iter()
                .filter_map(|e| match e {
                    Recorded::Mutations(e, n) => Some((*e, *n)),
                    _ => None,
                })
                .collect();
        assert_eq!(
            events,
            vec![
                (epoch, 1),
                (epoch, 0),
                (epoch, 1),
                (epoch, 0),
                (epoch, 1),
                (epoch, 0),
                (epoch, 1),
                (epoch, 0)
            ]
        );
        assert_eq!(m.mutations, 0);
    }

    #[tokio::test]
    async fn mutation_progress_drains_before_account_epoch_changes() {
        let (mut m, _tx) = model_for_test();
        let epoch = m.epoch;
        m.likes.set("aaaaaaaaaaa", false);
        m.toggle_like("aaaaaaaaaaa");
        m.request_account(AccountOperation::SignOut);
        assert_eq!(m.mutations, 1);
        assert!(m.account_task.is_none());
        assert_eq!(m.epoch, epoch);
        let done = m.internal_rx.recv().await.unwrap();
        assert!(matches!(done, Internal::LikeDone { .. }));
        m.internal(done);
        assert_eq!(m.mutations, 0);
        let signed_out = m.account_task.take().unwrap().await.unwrap();
        m.internal(signed_out);
        assert_eq!(m.epoch, epoch + 1);
        let events = m.ui.1.lock().unwrap();
        let drained = events
            .iter()
            .position(|e| matches!(e, Recorded::Mutations(e, 0) if *e == epoch))
            .unwrap();
        let changed = events
            .iter()
            .position(|e| matches!(e, Recorded::Account(e) if *e == epoch + 1))
            .unwrap();
        assert!(drained < changed);
    }

    #[tokio::test]
    async fn regression_status_during_like_does_not_undo_user_intent() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        let release_like = m
            .browse
            .gated("like:aaaaaaaaaaa:true", || Ok(home("unused")));
        let (release_status, gate) = oneshot::channel();
        *m.browse.status_reply.lock().unwrap() = Some((gate, Some(LikeStatus::Indifferent)));
        m.likes.set(id, false);
        m.toggle_like(id);
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track(id),
            suggested: false,
            dj: false,
        })));
        release_status.send(()).unwrap();
        let status = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(status, Internal::LikeStatus { version: 1, .. }));
        m.internal(status);
        assert_eq!(m.likes.get(id), Some(true));
        assert!(m.playing.now().liked);
        release_like.send(()).unwrap();
        let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(done, Internal::LikeDone { .. }));
        m.internal(done);
        assert!(m.like_inflight.is_empty());
        // Passive reads remain subordinate even after the write has completed.
        m.internal(Internal::LikeStatus {
            epoch: m.epoch,
            version: m.like_version(id),
            video_id: id.into(),
            result: Ok(Some(LikeStatus::Indifferent)),
        });
        assert_eq!(m.likes.get(id), Some(true));
        assert_eq!(m.mutations, 0);
    }

    #[tokio::test]
    async fn regression_liked_page_does_not_undo_an_unlike() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.likes.set(id, true);
        m.toggle_like(id);
        let mut page = PageState::loading(Route::Playlist("LM".into()));
        m.fill(&mut page, &playlist("LM", &[id, "bbbbbbbbbbb"]));
        assert_eq!(m.likes.get(id), Some(false));
        assert_eq!(m.likes.get("bbbbbbbbbbb"), Some(true));
        m.internal(Internal::LikeDone {
            epoch: m.epoch,
            version: m.like_version(id),
            video_id: id.into(),
            liked: false,
            result: Ok(()),
        });
        assert!(m.like_inflight.is_empty());
        m.fill(&mut page, &playlist("LM", &[id]));
        assert_eq!(m.likes.get(id), Some(false));
    }

    #[tokio::test]
    async fn regression_liked_append_does_not_undo_an_unlike() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.likes.set(id, true);
        m.toggle_like(id);
        let mut page = PageState::loading(Route::Library(LibraryTab::Liked));
        m.fill(&mut page, &playlist("LM", &[]));
        page.freshness = Freshness::Fresh;
        page.cursor = Some("next".into());
        m.page = page;
        let cursor = m.page.begin_more().unwrap();
        let PageData::Playlist(data) = playlist("LM", &[id, "bbbbbbbbbbb"]) else {
            unreachable!()
        };
        m.more_result(
            m.seq,
            cursor,
            Ok(MorePage {
                entries: data.entries,
                items: vec![],
                shelves: vec![],
                cursor: None,
            }),
        );
        assert_eq!(m.likes.get(id), Some(false));
        assert_eq!(m.likes.get("bbbbbbbbbbb"), Some(true));
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Append { .. }))
        );
    }

    async fn model_at_like_capacity() -> (
        AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>,
        mpsc::UnboundedSender<UiCommand>,
    ) {
        let (mut m, tx) = model_for_test();
        // Owned rather than observed, so the passive map below starts empty.
        m.likes.set_owned("aaaaaaaaaaa", false);
        m.toggle_like("aaaaaaaaaaa");
        let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(done, Internal::LikeDone { result: Ok(()), .. }));
        m.internal(done);
        assert!(m.like_inflight.is_empty());
        assert_eq!(m.mutations, 0);
        for i in 0..crate::vm::likes::MAX_KNOWN {
            m.likes.set(&format!("passive{i}"), true);
        }
        assert_eq!(m.likes.len(), crate::vm::likes::MAX_KNOWN + 1);
        assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(true));
        (m, tx)
    }

    fn assert_owned_like_displayed(
        m: &mut AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>,
        id: &str,
    ) {
        assert_eq!(m.like_intent.get(id), Some(&true));
        assert_eq!(m.likes.get(id), Some(true));
        m.render_page();
        assert!(m.ui.pages().last().unwrap().liked.contains(id));
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track(id),
            suggested: false,
            dj: false,
        })));
        assert!(m.playing.now().liked);
        assert!(matches!(m.ui.all().last(), Some(UiUpdate::Now(now)) if now.liked));
    }

    /// Redesign r2 ("we need to double like it"): a click on a song whose state is unknown
    /// asks the server first and toggles from the answer, instead of re-liking a liked song.
    #[tokio::test]
    async fn unknown_like_toggles_from_the_server_status() {
        for (status, expected) in [
            (Some(LikeStatus::Like), "like:aaaaaaaaaaa:false"),
            (Some(LikeStatus::Indifferent), "like:aaaaaaaaaaa:true"),
            (None, "like:aaaaaaaaaaa:true"),
        ] {
            let (mut m, _tx) = model_for_test();
            let (release, gate) = oneshot::channel();
            *m.browse.status_reply.lock().unwrap() = Some((gate, status));
            m.toggle_like("aaaaaaaaaaa");
            m.toggle_like("aaaaaaaaaaa");
            assert_eq!(
                m.likes.get("aaaaaaaaaaa"),
                None,
                "nothing guessed while asking"
            );
            release.send(()).unwrap();
            let answer = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(answer, Internal::LikeResolved { .. }));
            m.internal(answer);
            assert_eq!(
                m.likes.get("aaaaaaaaaaa"),
                Some(expected.ends_with("true")),
                "optimistic from the answer"
            );
            tokio::task::yield_now().await;
            let calls = m.browse.calls();
            let likes: Vec<_> = calls.iter().filter(|c| c.starts_with("like:")).collect();
            assert_eq!(
                likes,
                [expected],
                "one status request, one mutation: {calls:?}"
            );
            assert_eq!(
                calls.iter().filter(|c| *c == "status:aaaaaaaaaaa").count(),
                1
            );
            assert!(m.like_resolving.is_empty());
            let pending: Vec<_> =
                m.ui.1
                    .lock()
                    .unwrap()
                    .iter()
                    .filter_map(|r| match r {
                        Recorded::LikePending(_, _, p) => Some(*p),
                        _ => None,
                    })
                    .collect();
            assert_eq!(pending, [true, false], "pending shown once, then cleared");
        }
    }

    /// Feeds every queued completion to the model until nothing arrives for a short while.
    async fn settle(m: &mut AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>) {
        while let Ok(Some(message)) =
            tokio::time::timeout(Duration::from_millis(200), m.internal_rx.recv()).await
        {
            if !matches!(message, Internal::ToastExpired(_)) {
                m.internal(message);
            }
        }
    }

    fn like_writes(m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>) -> Vec<String> {
        m.browse
            .calls()
            .into_iter()
            .filter(|c| c.starts_with("like:"))
            .collect()
    }

    fn resolved(
        m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>,
        id: &str,
        version: u64,
        result: Result<Option<LikeStatus>, BrowseError>,
    ) -> Internal {
        Internal::LikeResolved {
            epoch: m.epoch,
            version,
            video_id: id.into(),
            result,
        }
    }

    /// LS-R1-001: a click waits on its lookup; a Liked listing teaches the song and a second
    /// surface unlikes it. The held lookup (and a playback one) then answers: no inverse write.
    #[tokio::test]
    async fn held_unknown_lookup_cannot_reverse_a_newer_like_change() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.toggle_like(id);
        assert_eq!(m.like_resolving.get(id), Some(&0));
        m.learn_passive([id]);
        m.toggle_like(id);
        assert!(m.like_resolving.is_empty(), "the newer click took over");
        m.internal(resolved(&m, id, 0, Ok(Some(LikeStatus::Indifferent))));
        m.internal(Internal::LikeStatus {
            epoch: m.epoch,
            version: 0,
            video_id: id.into(),
            result: Ok(Some(LikeStatus::Indifferent)),
        });
        settle(&mut m).await;
        assert_eq!(like_writes(&m), [format!("like:{id}:false")]);
        assert_eq!(m.likes.get(id), Some(false));
        let pending: Vec<_> =
            m.ui.1
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    Recorded::LikePending(_, i, p) if i == id => Some(*p),
                    _ => None,
                })
                .collect();
        assert_eq!(pending, [true, false]);
    }

    /// LS-R1-001: a playback status answer for the same song only observes; the click is
    /// resolved by its own lookup, once.
    #[tokio::test]
    async fn playback_status_cannot_consume_a_click_lookup() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.toggle_like(id);
        m.internal(Internal::LikeStatus {
            epoch: m.epoch,
            version: 0,
            video_id: id.into(),
            result: Ok(Some(LikeStatus::Like)),
        });
        assert_eq!(m.likes.get(id), Some(true));
        assert!(m.like_resolving.contains_key(id) && like_writes(&m).is_empty());
        m.internal(resolved(&m, id, 0, Ok(Some(LikeStatus::Like))));
        settle(&mut m).await;
        assert_eq!(like_writes(&m), [format!("like:{id}:false")]);
        assert_eq!(m.likes.get(id), Some(false));
    }

    /// LS-R1-003: a failed lookup writes nothing, stays unknown and says so.
    #[tokio::test]
    async fn failed_unknown_lookup_stays_unknown_and_writes_nothing() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.toggle_like(id);
        m.internal(resolved(&m, id, 0, Err(network())));
        settle(&mut m).await;
        assert!(like_writes(&m).is_empty());
        assert_eq!(m.likes.get(id), None);
        assert!(m.like_resolving.is_empty() && m.like_intent.is_empty());
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(s)) if s == "You're offline."))
        );
        assert!(matches!(
            m.ui.1
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|r| matches!(r, Recorded::LikePending(..))),
            Some(Recorded::LikePending(_, _, false))
        ));
    }

    /// LS-R1-003: with no answer the click likes; if that write fails the song is unknown
    /// again (no owned "not liked"), so a later status answer still shows it.
    #[tokio::test]
    async fn failed_write_from_unknown_restores_unknown() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track(id),
            suggested: false,
            dj: false,
        })));
        settle(&mut m).await;
        m.browse.fail_like.store(true, Ordering::SeqCst);
        m.toggle_like(id);
        m.internal(resolved(&m, id, 0, Ok(None)));
        assert_eq!(m.likes.get(id), Some(true), "optimistic like");
        assert!(m.playing.now().liked);
        settle(&mut m).await;
        assert_eq!(like_writes(&m), [format!("like:{id}:true")]);
        assert_eq!(m.likes.get(id), None, "unknown again");
        assert!(!m.like_intent.contains_key(id) && m.like_guessed.is_empty());
        assert!(!m.playing.now().liked);
        assert!(
            m.ui.1
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, Recorded::LikeKnown(_, i, None) if i == id))
        );
        m.internal(Internal::LikeStatus {
            epoch: m.epoch,
            version: m.like_version(id),
            video_id: id.into(),
            result: Ok(Some(LikeStatus::Like)),
        });
        assert_eq!(m.likes.get(id), Some(true), "later answers are not refused");
    }

    /// LS-R1-002: a status answer newer than the disk-cached Liked listing survives the fresh
    /// listing; a forgotten song's player heart follows the runtime knowledge.
    #[tokio::test]
    async fn fresh_liked_page_keeps_newer_status_answers_and_syncs_the_player() {
        let (mut m, _tx) = model_for_test();
        let route = Route::Playlist("LM".into());
        let (a, b, c) = ("aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc");
        m.browse.cache(
            PageRequest::Playlist("LM".into()),
            playlist("LM", &[a, b, c]),
        );
        m.open(route.clone(), Open::Push);
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track(b),
            suggested: false,
            dj: false,
        })));
        assert!(m.playing.now().liked);
        m.internal(Internal::LikeStatus {
            epoch: m.epoch,
            version: 0,
            video_id: c.into(),
            result: Ok(Some(LikeStatus::Like)),
        });
        m.ui.1.lock().unwrap().clear();
        m.page_result(m.seq, route, Ok(playlist("LM", &[a])));
        assert_eq!(m.likes.get(a), Some(true));
        assert_eq!(m.likes.get(b), None, "cache-only knowledge is forgotten");
        assert_eq!(m.likes.get(c), Some(true), "the newer status answer stays");
        assert!(!m.playing.now().liked, "player follows the forgotten song");
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Now(now) if !now.liked))
        );
    }

    /// LS-R1-002 (reverse order): opening the disk cache does not overwrite a status answer.
    #[tokio::test]
    async fn cached_liked_listing_does_not_overwrite_a_status_answer() {
        let (mut m, _tx) = model_for_test();
        let (a, b) = ("aaaaaaaaaaa", "bbbbbbbbbbb");
        m.internal(Internal::LikeStatus {
            epoch: m.epoch,
            version: 0,
            video_id: a.into(),
            result: Ok(Some(LikeStatus::Indifferent)),
        });
        m.browse
            .cache(PageRequest::Playlist("LM".into()), playlist("LM", &[a, b]));
        m.open(Route::Playlist("LM".into()), Open::Push);
        assert_eq!(m.likes.get(a), Some(false));
        assert_eq!(m.likes.get(b), Some(true));
        assert_eq!(m.unconfirmed_likes, HashSet::from([b.to_owned()]));
    }

    #[tokio::test]
    async fn fresh_liked_listing_forgets_stale_cached_likes() {
        let (mut m, _) = model_for_test();
        let route = Route::Playlist("LM".into());
        let (a, b, c) = ("aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc");
        m.browse.cache(
            PageRequest::Playlist("LM".into()),
            playlist("LM", &[a, b, c]),
        );
        m.open(route.clone(), Open::Push);
        for id in [a, b, c] {
            assert_eq!(
                m.likes.get(id),
                Some(true),
                "cached listing shows {id} liked"
            );
        }
        m.toggle_like(c);
        m.ui.1.lock().unwrap().clear();
        // b and c were unliked elsewhere; c is now also the user's own unlike.
        m.page_result(m.seq, route, Ok(playlist("LM", &[a])));
        assert_eq!(m.likes.get(a), Some(true));
        assert_eq!(m.likes.get(b), None, "stale cached like is forgotten");
        assert_eq!(m.likes.get(c), Some(false), "user intent survives");
        let observed: Vec<_> =
            m.ui.1
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    Recorded::LikeKnown(_, id, value) if id != a => Some((id.clone(), *value)),
                    _ => None,
                })
                .collect();
        assert_eq!(observed, [(b.to_owned(), None)]);
        assert!(m.unconfirmed_likes.is_empty());
    }

    #[tokio::test]
    async fn regression_capacity_liked_page_preserves_user_intent() {
        for ids in [
            ["bbbbbbbbbbb", "aaaaaaaaaaa"],
            ["aaaaaaaaaaa", "bbbbbbbbbbb"],
        ] {
            let (mut m, _tx) = model_at_like_capacity().await;
            let route = Route::Playlist("LM".into());
            m.page = PageState::loading(route.clone());
            m.internal(Internal::Page {
                epoch: m.epoch,
                seq: m.seq,
                route,
                result: Ok(playlist("LM", &ids)),
            });
            assert!(m.ui.pages().last().unwrap().liked.contains("aaaaaaaaaaa"));
            assert_owned_like_displayed(&mut m, "aaaaaaaaaaa");
        }
    }

    #[tokio::test]
    async fn regression_capacity_liked_append_preserves_user_intent() {
        for ids in [
            ["bbbbbbbbbbb", "aaaaaaaaaaa"],
            ["aaaaaaaaaaa", "bbbbbbbbbbb"],
        ] {
            let (mut m, _tx) = model_at_like_capacity().await;
            let mut page = PageState::loading(Route::Library(LibraryTab::Liked));
            m.fill(&mut page, &playlist("LM", &[]));
            page.freshness = Freshness::Fresh;
            page.cursor = Some("next".into());
            m.page = page;
            let cursor = m.page.begin_more().unwrap();
            let PageData::Playlist(data) = playlist("LM", &ids) else {
                unreachable!()
            };
            m.internal(Internal::More {
                epoch: m.epoch,
                seq: m.seq,
                ticket: m.filter.ticket,
                progress: 0,
                cursor,
                result: Ok(MorePage {
                    entries: data.entries,
                    items: vec![],
                    shelves: vec![],
                    cursor: None,
                }),
            });
            assert!(matches!(m.ui.all().last(), Some(UiUpdate::Append { .. })));
            assert_owned_like_displayed(&mut m, "aaaaaaaaaaa");
        }
    }

    #[tokio::test]
    async fn regression_capacity_local_writes_preserve_user_intent() {
        for passive in [true, false] {
            let (mut m, _tx) = model_at_like_capacity().await;
            let mut page = PageState::loading(Route::Playlist("PLx".into()));
            m.fill(&mut page, &playlist("PLx", &["aaaaaaaaaaa", "bbbbbbbbbbb"]));
            m.page = page;
            if passive {
                m.internal(Internal::LikeStatus {
                    epoch: m.epoch,
                    version: m.like_version("bbbbbbbbbbb"),
                    video_id: "bbbbbbbbbbb".into(),
                    result: Ok(Some(LikeStatus::Like)),
                });
            } else {
                m.likes.set_owned("bbbbbbbbbbb", false);
                m.toggle_like("bbbbbbbbbbb");
            }
            assert_eq!(m.likes.get("bbbbbbbbbbb"), Some(true));
            assert_owned_like_displayed(&mut m, "aaaaaaaaaaa");
        }
    }

    #[tokio::test]
    async fn regression_capacity_two_intents_survive_passive_snapshots() {
        use crate::vm::likes::MAX_KNOWN;

        let owned = ["aaaaaaaaaaa", "ccccccccccc"];
        for append in [false, true] {
            for reverse in [false, true] {
                let (mut m, _tx) = model_for_test();
                for id in owned {
                    m.likes.set(id, false);
                    m.toggle_like(id);
                    let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    assert!(matches!(done, Internal::LikeDone { result: Ok(()), .. }));
                    m.internal(done);
                    m.likes.set(id, true);
                }
                assert!(m.like_inflight.is_empty());
                assert_eq!(m.mutations, 0);
                for i in 0..MAX_KNOWN - owned.len() {
                    m.likes.set(&format!("old{i}"), true);
                }
                assert_eq!(m.likes.len(), MAX_KNOWN + owned.len());
                let mut ids: Vec<String> = (0..MAX_KNOWN - 1)
                    .map(|i| format!("new{i}"))
                    .chain(owned.map(str::to_owned))
                    .collect();
                if reverse {
                    ids.reverse();
                }
                let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                let route = Route::Playlist("LM".into());
                m.page = PageState::loading(route.clone());
                if append {
                    m.page.cursor = Some("next".into());
                    let cursor = m.page.begin_more().unwrap();
                    let PageData::Playlist(data) = playlist("LM", &ids) else {
                        unreachable!()
                    };
                    m.internal(Internal::More {
                        epoch: m.epoch,
                        seq: m.seq,
                        ticket: m.filter.ticket,
                        progress: 0,
                        cursor,
                        result: Ok(MorePage {
                            entries: data.entries,
                            items: vec![],
                            shelves: vec![],
                            cursor: None,
                        }),
                    });
                    assert!(matches!(m.ui.all().last(), Some(UiUpdate::Append { .. })));
                } else {
                    m.internal(Internal::Page {
                        epoch: m.epoch,
                        seq: m.seq,
                        route,
                        result: Ok(playlist("LM", &ids)),
                    });
                    assert!(
                        owned
                            .iter()
                            .all(|id| m.ui.pages().last().unwrap().liked.contains(*id))
                    );
                }
                for id in owned {
                    assert_owned_like_displayed(&mut m, id);
                }
            }
        }
    }

    #[tokio::test]
    async fn regression_public_page_success_keeps_auth_expiry() {
        let (mut m, _tx) = model_for_test();
        m.health.signed_in = true;
        m.note_error(&BrowseError::SignedOut);
        m.note_error(&network());
        m.internal(Internal::Page {
            epoch: m.epoch,
            seq: m.seq,
            route: Route::Home,
            result: Ok(home("Public home")),
        });
        assert!(m.health.session_expired);
        assert!(!m.health.offline);
        assert_eq!(
            m.ui.last_banner().flatten().unwrap().action,
            Some(BannerAction::SignIn)
        );
    }

    #[tokio::test]
    async fn regression_sign_in_replacement_resets_and_refreshes_current_heart() {
        for result in [
            Ok(()),
            Err(SignInFailure::Account(SignInError::Save(
                std::io::ErrorKind::PermissionDenied,
            ))),
        ] {
            let (mut m, _tx) = model_for_test();
            let id = "aaaaaaaaaaa";
            m.health.signed_in = true;
            m.toggle_like(id);
            m.playing.apply(
                &PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
                    entry: 1,
                    track: track(id),
                    suggested: false,
                    dj: false,
                })),
                &m.likes,
            );
            let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            m.internal(done);
            assert!(m.playing.now().liked);
            m.note_error(&BrowseError::SignedOut);
            let old_epoch = m.epoch;
            let (release, gate) = oneshot::channel();
            *m.browse.status_reply.lock().unwrap() = Some((gate, Some(LikeStatus::Like)));
            m.internal(Internal::SignedIn(result));
            assert!(!m.playing.now().liked);
            assert!(!m.health.session_expired);
            assert!(m.likes.is_empty() && m.like_versions.is_empty());
            assert_eq!(m.playing.current_track().unwrap().video_id, id);
            assert!(
                m.ui.all()
                    .iter()
                    .any(|u| matches!(u, UiUpdate::Now(n) if !n.liked && n.video_id == id))
            );
            m.internal(Internal::LikeStatus {
                epoch: old_epoch,
                version: 0,
                video_id: id.into(),
                result: Ok(Some(LikeStatus::Like)),
            });
            assert!(!m.playing.now().liked);
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let message = m.internal_rx.recv().await.unwrap();
                    let status =
                        matches!(message, Internal::LikeStatus { epoch, .. } if epoch == m.epoch);
                    m.internal(message);
                    if status {
                        break;
                    }
                }
            })
            .await
            .unwrap();
            assert!(m.playing.now().liked);
            assert_eq!(m.likes.get(id), Some(true));
        }
    }

    #[tokio::test]
    async fn regression_sign_out_resets_current_heart_without_status_query() {
        for result in [Ok(()), Err("could not delete file".into())] {
            let (mut m, _tx) = model_for_test();
            let id = "aaaaaaaaaaa";
            m.health.signed_in = true;
            m.likes.set(id, true);
            m.playing.apply(
                &PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
                    entry: 1,
                    track: track(id),
                    suggested: false,
                    dj: false,
                })),
                &m.likes,
            );
            m.note_error(&BrowseError::SignedOut);
            m.internal(Internal::SignedOut(result));
            assert!(!m.playing.now().liked);
            assert!(!m.health.session_expired);
            assert_eq!(m.playing.current_track().unwrap().video_id, id);
            assert!(
                m.ui.all()
                    .iter()
                    .any(|u| matches!(u, UiUpdate::Now(n) if !n.liked && n.video_id == id))
            );
            // Let all immediately ready jobs run before checking that sign-out did not query.
            tokio::task::yield_now().await;
            assert!(!m.browse.calls().iter().any(|c| c.starts_with("status:")));
        }
    }

    #[tokio::test]
    async fn stale_like_status_does_not_override_a_click() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        let (release, gate) = oneshot::channel();
        *b.status_reply.lock().unwrap() = Some((gate, Some(LikeStatus::Indifferent)));
        let h = harness(b, true);
        ready_home(&h).await;
        h.player
            .events
            .send(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
                entry: 1,
                track: track("aaaaaaaaaaa"),
                suggested: false,
                dj: false,
            })))
            .unwrap();
        until(&h.ui, "status requested", |_| {
            h.browse.calls().contains(&"status:aaaaaaaaaaa".into())
        })
        .await;
        h.tx.send(like_command(&h)).unwrap();
        until(&h.ui, "like sent", |_| {
            h.browse.calls().contains(&"like:aaaaaaaaaaa:true".into())
        })
        .await;
        release.send(()).unwrap();
        until(&h.ui, "status returned", |_| {
            h.browse.calls().contains(&"status:replied".into())
        })
        .await;
        drop(h.tx);
        h.task.await.unwrap();
        assert!(
            !h.ui
                .all()
                .iter()
                .any(|u| matches!(u, UiUpdate::RowLiked { liked: false, .. }))
        );
        assert!(
            h.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Now(n) if n.liked))
        );
    }

    #[tokio::test]
    async fn rapid_toggles_end_on_the_last_click() {
        // Two clicks exercise the follow-up; three exercise coalescing back to the sent value.
        for clicks in [2, 3] {
            let b = FakeBrowse::default();
            b.reply("page:home", || Ok(home("H")));
            let release = b.gated("like:aaaaaaaaaaa:true", || Ok(home("unused")));
            let h = harness(b, true);
            ready_home(&h).await;
            h.tx.send(like_command(&h)).unwrap();
            until(&h.ui, "first like", |_| {
                h.browse.calls().contains(&"like:aaaaaaaaaaa:true".into())
            })
            .await;
            for _ in 1..clicks {
                h.tx.send(like_command(&h)).unwrap();
            }
            until(&h.ui, "local clicks", |u| {
                u.iter()
                    .filter(|u| matches!(u, UiUpdate::RowLiked { .. }))
                    .count()
                    == clicks
            })
            .await;
            assert_eq!(
                h.browse
                    .calls()
                    .iter()
                    .filter(|c| c.starts_with("like:"))
                    .count(),
                1
            );
            release.send(()).unwrap();
            h.tx.send(UiCommand::SignOut).unwrap();
            until(&h.ui, "mutations drained", |_| {
                h.account.sign_out_calls.load(Ordering::SeqCst) == 1
            })
            .await;
            let calls = h.browse.calls();
            let last = calls.iter().rfind(|c| c.starts_with("like:")).unwrap();
            assert_eq!(last, &format!("like:aaaaaaaaaaa:{}", clicks % 2 == 1));
            assert_eq!(h.browse.max_active_likes.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn old_failure_does_not_revert_a_newer_click() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        let release = b.gated("like:aaaaaaaaaaa:true", || Err(network()));
        let h = harness(b, true);
        ready_home(&h).await;
        h.tx.send(like_command(&h)).unwrap();
        until(&h.ui, "first like", |_| {
            h.browse.calls().contains(&"like:aaaaaaaaaaa:true".into())
        })
        .await;
        h.tx.send(like_command(&h)).unwrap();
        h.tx.send(like_command(&h)).unwrap();
        until(&h.ui, "third click", |u| {
            u.iter()
                .filter(|u| matches!(u, UiUpdate::RowLiked { .. }))
                .count()
                == 3
        })
        .await;
        release.send(()).unwrap();
        until(&h.ui, "failure", |u| {
            u.iter().any(|u| matches!(u, UiUpdate::Toast(Some(_))))
        })
        .await;
        let last =
            h.ui.all()
                .into_iter()
                .filter_map(|u| match u {
                    UiUpdate::RowLiked { liked, .. } => Some(liked),
                    _ => None,
                })
                .next_back();
        assert_eq!(last, Some(true));
    }

    #[tokio::test]
    async fn back_keeps_playlist_editability() {
        let b = FakeBrowse::default();
        b.reply("page:playlist:PLx", || {
            Ok(playlist("PLx", &["aaaaaaaaaaa"]))
        });
        b.reply("page:album:MPREa", || Ok(album("MPREa", "A")));
        let h = harness(b, true);
        h.tx.send(open(Route::Playlist("PLx".into()))).unwrap();
        until(&h.ui, "editable", |_| {
            h.ui.pages().last().is_some_and(|p| p.removable)
        })
        .await;
        h.tx.send(open(Route::Album("MPREa".into()))).unwrap();
        until(&h.ui, "album", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"A".into()) && p.status.is_empty())
        })
        .await;
        h.tx.send(UiCommand::Back).unwrap();
        until(&h.ui, "editable restored", |_| {
            h.ui.pages().last().is_some_and(|p| p.removable)
        })
        .await;
        assert_eq!(
            h.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:playlist:PLx")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn back_during_more_reloads_instead_of_stranding() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        b.reply("page:library:songs", || Ok(songs(Some("c1"))));
        b.reply("page:library:songs", || Ok(songs(Some("c2"))));
        let release = b.gated("more:c1", || Ok(PageData::More(MorePage::default())));
        b.reply("more:c2", || {
            Ok(PageData::More(MorePage {
                items: vec![Item::Song(track("ddddddddddd"))],
                ..MorePage::default()
            }))
        });
        let h = harness(b, true);
        h.tx.send(open(Route::Library(LibraryTab::Songs))).unwrap();
        until(&h.ui, "songs", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"ccccccccccc".into()) && p.status.is_empty())
        })
        .await;
        h.tx.send(UiCommand::NearEnd(h.ui.pages().last().unwrap().generation))
            .unwrap();
        until(&h.ui, "more started", |_| {
            h.browse.calls().contains(&"more:c1".into())
        })
        .await;
        h.tx.send(open(Route::Settings)).unwrap();
        h.tx.send(UiCommand::Back).unwrap();
        until(&h.ui, "reloaded", |_| {
            h.browse
                .calls()
                .iter()
                .filter(|c| *c == "page:library:songs")
                .count()
                == 2
                && h.ui.pages().last().is_some_and(|p| {
                    p.status.is_empty() && p.kind == PageKind::Library(LibraryTab::Songs)
                })
        })
        .await;
        h.tx.send(UiCommand::NearEnd(h.ui.pages().last().unwrap().generation))
            .unwrap();
        until(&h.ui, "new cursor applied", |u| {
            u.iter()
                .any(|u| matches!(u, UiUpdate::Append { rows, .. } if !rows.is_empty()))
        })
        .await;
        assert!(release.send(()).is_err(), "navigation cancels old paging");
        assert_eq!(
            h.browse.calls().iter().filter(|c| *c == "more:c2").count(),
            1
        );
    }

    #[tokio::test]
    async fn home_readiness_waits_for_cold_reply_and_accepts_cache_immediately() {
        let b = FakeBrowse::default();
        let release = b.gated("page:home", || Ok(home("Fresh")));
        let h = harness(b, true);
        until(&h.ui, "cold page", |_| !h.ui.pages().is_empty()).await;
        assert_eq!(h.ui.pages()[0].kind, PageKind::Home);
        assert!(!h.ui.pages()[0].ready);
        release.send(()).unwrap();
        ready_home(&h).await;
        let b = FakeBrowse::default();
        b.cache(PageRequest::Home, home("Cached"));
        let _release = b.gated("page:home", || Ok(home("Fresh")));
        let h = harness(b, true);
        until(&h.ui, "cached page", |_| !h.ui.pages().is_empty()).await;
        assert!(h.ui.pages()[0].ready);
        assert_eq!(h.ui.pages()[0].status, "Updating…");
    }

    #[tokio::test]
    async fn continuation_auth_expiry_shows_sign_in_banner() {
        let b = FakeBrowse::default();
        b.reply("page:library:songs", || Ok(songs(Some("c"))));
        b.reply("more:c", || Err(BrowseError::SignedOut));
        let h = harness(b, true);
        h.tx.send(open(Route::Library(LibraryTab::Songs))).unwrap();
        until(&h.ui, "songs", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"ccccccccccc".into()) && p.status.is_empty())
        })
        .await;
        h.tx.send(UiCommand::NearEnd(h.ui.pages().last().unwrap().generation))
            .unwrap();
        until(&h.ui, "expiry banner", |_| {
            h.ui.last_banner()
                .flatten()
                .is_some_and(|b| b.action == Some(BannerAction::SignIn))
        })
        .await;
        assert!(titles(h.ui.pages().last().unwrap()).contains(&"ccccccccccc".into()));
    }

    #[tokio::test]
    async fn mutation_network_error_shows_offline_banner() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        b.fail_like.store(true, Ordering::SeqCst);
        let h = harness(b, true);
        ready_home(&h).await;
        h.tx.send(like_command(&h)).unwrap();
        until(&h.ui, "offline banner", |_| {
            h.ui.last_banner()
                .flatten()
                .is_some_and(|b| b.action == Some(BannerAction::Retry))
        })
        .await;
    }

    #[tokio::test]
    async fn expired_see_all_reopens_its_origin() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        b.reply("page:home", || Ok(home("Reloaded origin")));
        b.reply("more:expired", || Err(BrowseError::CursorExpired));
        let h = harness(b, true);
        ready_home(&h).await;
        h.tx.send(open(
            actions::more_route(
                &ShelfMore::Cursor {
                    cursor: "expired".into(),
                },
                "List",
                None,
                &Route::Home,
            )
            .unwrap(),
        ))
        .unwrap();
        until(&h.ui, "origin reopened", |_| {
            h.ui.pages()
                .last()
                .is_some_and(|p| titles(p).contains(&"Reloaded origin".into()))
        })
        .await;
        assert!(h.ui.all().iter().any(|u| matches!(u, UiUpdate::Toast(Some(t)) if t == "This list expired. Reopened its page.")));
        assert_eq!(
            h.browse
                .calls()
                .iter()
                .filter(|c| *c == "more:expired")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn playlist_title_uses_utf16_units() {
        let (mut m, _tx) = model_for_test();
        m.dialog = Dialog::Adding {
            video_id: "aaaaaaaaaaa".into(),
        };
        m.command(UiCommand::CreatePlaylist("😀".repeat(100)));
        assert_eq!(m.mutations, 0);
        assert!(matches!(m.dialog, Dialog::Adding { .. }));
        assert!(
            m.ui.all()
                .iter()
                .any(|u| matches!(u, UiUpdate::Toast(Some(t)) if t.contains("150")))
        );
        m.command(UiCommand::CreatePlaylist(format!(
            "  {}  ",
            "😀".repeat(75)
        )));
        assert_eq!(m.mutations, 1);
        let done = m.internal_rx.recv().await.unwrap();
        m.internal(done);
        assert!(
            m.browse
                .calls()
                .contains(&format!("create:{}:aaaaaaaaaaa", "😀".repeat(75)))
        );
    }

    #[tokio::test]
    async fn closing_cancels_login_and_awaits_account_work() {
        let h = harness_account(
            FakeBrowse::default(),
            FakeAccount {
                wait_login: true,
                ..FakeAccount::new(true)
            },
        );
        h.tx.send(UiCommand::SignIn).unwrap();
        until(&h.ui, "login entered", |_| {
            h.account.entered.load(Ordering::SeqCst)
        })
        .await;
        drop(h.tx);
        tokio::time::timeout(Duration::from_secs(2), h.task)
            .await
            .unwrap()
            .unwrap();
        assert!(h.account.cancelled.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn closing_waits_for_account_commit_before_returning() {
        let (release, gate) = oneshot::channel();
        let h = harness_account(
            FakeBrowse::default(),
            FakeAccount {
                sign_out_gate: Mutex::new(Some(gate)),
                ..FakeAccount::new(true)
            },
        );
        h.tx.send(UiCommand::SignOut).unwrap();
        until(&h.ui, "sign out entered", |_| {
            h.account.sign_out_calls.load(Ordering::SeqCst) == 1
        })
        .await;
        drop(h.tx);
        until(&h.ui, "shutdown entered", |_| {
            h.account.cancelled.load(Ordering::SeqCst)
        })
        .await;
        assert!(!h.task.is_finished());
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), h.task)
            .await
            .unwrap()
            .unwrap();
        assert!(h.account.sign_out_finished.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn account_outcomes_keep_typed_transition_semantics() {
        for failure in [
            SignInError::NotSignedIn,
            SignInError::Rejected(ErrorKind::Network),
        ] {
            let (mut m, _tx) = model_for_test();
            m.health.signed_in = true;
            m.likes.set("old", true);
            m.internal(Internal::SignedIn(Err(SignInFailure::Account(failure))));
            assert_eq!(m.epoch, 0);
            assert!(m.health.signed_in);
            assert_eq!(m.likes.get("old"), Some(true));
        }
        let (mut m, _tx) = model_for_test();
        m.dialog = Dialog::Adding {
            video_id: "old".into(),
        };
        m.playlists.push(("PLold".into(), "Old".into()));
        m.likes.set("old", true);
        m.like_versions.insert("old".into(), 4);
        m.suggestions = Some(SuggestionsView::default());
        m.internal(Internal::SignedIn(Err(SignInFailure::Account(
            SignInError::Save(std::io::ErrorKind::PermissionDenied),
        ))));
        assert!(m.health.signed_in);
        assert_eq!(m.epoch, 1);
        assert!(m.likes.is_empty() && m.like_versions.is_empty() && m.playlists.is_empty());
        assert!(m.suggestions.is_none() && matches!(m.dialog, Dialog::None));
        assert!(
            matches!(m.ui.all().last(), Some(UiUpdate::Dialog(DialogView::Message(t))) if t.contains("couldn't be saved"))
        );
        m.internal(Internal::SignedOut(Err("could not delete file".into())));
        assert!(!m.health.signed_in);
        assert_eq!(m.epoch, 2);
        assert!(
            m.player
                .commands
                .lock()
                .unwrap()
                .contains(&"SetPaused(true)".into())
        );
        assert!(
            matches!(m.ui.all().last(), Some(UiUpdate::Dialog(DialogView::Message(t))) if t == "could not delete file")
        );
    }

    #[tokio::test]
    async fn stale_account_results_cannot_change_new_account_state() {
        let (mut m, _tx) = model_for_test();
        m.epoch = 1;
        m.health.signed_in = true;
        let stale = vec![
            Internal::Page {
                epoch: 0,
                seq: 0,
                route: Route::Home,
                result: Ok(home("Old")),
            },
            Internal::More {
                epoch: 0,
                seq: 0,
                ticket: m.filter.ticket,
                progress: 0,
                cursor: "old".into(),
                result: Err(network()),
            },
            Internal::SuggestDue {
                epoch: 0,
                seq: 0,
                query: "old".into(),
            },
            Internal::Suggestions {
                epoch: 0,
                seq: 0,
                result: Ok(Suggestions {
                    queries: vec!["old".into()],
                    items: vec![],
                }),
            },
            Internal::LikeStatus {
                epoch: 0,
                version: 0,
                video_id: "old".into(),
                result: Ok(Some(LikeStatus::Like)),
            },
            Internal::LikeDone {
                epoch: 0,
                version: 0,
                video_id: "old".into(),
                liked: true,
                result: Err(network()),
            },
            Internal::Tracks {
                epoch: 0,
                result: Ok(album("MPREa", "Old")),
                cached: None,
                partial: false,
                how: How::Now,
            },
            Internal::Playlists {
                epoch: 0,
                result: Err(BrowseError::SignedOut),
            },
            Internal::Done {
                epoch: 0,
                toast: "old".into(),
                result: Ok(()),
                reload: true,
            },
        ];
        for result in stale {
            m.internal(result);
        }
        assert!(m.ui.all().is_empty());
        assert!(m.player.commands.lock().unwrap().is_empty());
        assert!(m.likes.is_empty() && m.tasks.is_empty());
        assert!(!m.health.offline && !m.health.session_expired);
    }

    #[tokio::test]
    async fn pending_account_waits_for_mutation_and_fences_new_side_effects() {
        let b = FakeBrowse::default();
        b.reply("page:home", || Ok(home("H")));
        let release = b.gated("like:aaaaaaaaaaa:true", || Ok(home("unused")));
        let h = harness(b, true);
        ready_home(&h).await;
        h.tx.send(like_command(&h)).unwrap();
        until(&h.ui, "mutation started", |_| {
            h.browse.active_likes.load(Ordering::SeqCst) == 1
        })
        .await;
        h.tx.send(UiCommand::SignIn).unwrap();
        h.tx.send(UiCommand::ImportCookies("not-read.txt".into()))
            .unwrap();
        h.tx.send(UiCommand::SignOut).unwrap();
        for cmd in [
            like_command(&h),
            UiCommand::LikeCurrent,
            UiCommand::Menu {
                generation: h.ui.pages().last().unwrap().generation,
                row: 1,
                card: None,
                action: "add-to-playlist".into(),
            },
            UiCommand::Menu {
                generation: h.ui.pages().last().unwrap().generation,
                row: 1,
                card: None,
                action: "remove-from-playlist".into(),
            },
            UiCommand::PlaylistChosen(0),
            UiCommand::CreatePlaylist("T".into()),
            UiCommand::Duplicate(true),
        ] {
            h.tx.send(cmd).unwrap();
        }
        h.tx.send(UiCommand::Next).unwrap();
        until(&h.ui, "fenced commands", |u| {
            u.iter()
                .filter(|u| matches!(u, UiUpdate::Toast(Some(t)) if t == "Finishing sign-in…"))
                .count()
                == 7
        })
        .await;
        assert!(!h.account.entered.load(Ordering::SeqCst));
        assert_eq!(h.account.sign_out_calls.load(Ordering::SeqCst), 0);
        assert!(h.player.commands.lock().unwrap().contains(&"Next".into()));
        assert_eq!(
            h.browse
                .calls()
                .iter()
                .filter(|c| c.starts_with("like:"))
                .count(),
            1
        );
        release.send(()).unwrap();
        until(&h.ui, "last account request started", |_| {
            h.account.sign_out_calls.load(Ordering::SeqCst) == 1
        })
        .await;
        assert!(!h.account.entered.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn shuffle_mode_command_saves_sends_controller_command_and_updates_settings_view() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        for mode in [
            ytm_player::ShuffleMode::Random,
            ytm_player::ShuffleMode::Balanced,
            ytm_player::ShuffleMode::Discovery,
        ] {
            m.command(UiCommand::ShuffleMode(mode));
            assert_eq!(Settings::load(&path).shuffle_mode, mode);
            assert_eq!(
                m.player.commands.lock().unwrap().last().unwrap(),
                &format!("SetShuffleMode({mode:?})")
            );
            m.push_settings();
            assert!(
                m.ui.0
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|u| matches!(u, UiUpdate::Settings(v) if v.shuffle_mode == mode))
            );
        }
    }

    #[tokio::test]
    async fn settings_save_observation_preserves_legacy_updates_and_reports_failure() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        let before = m.ui.all();
        m.command(UiCommand::Normalization(false));
        assert_eq!(
            m.ui.all(),
            before,
            "Slint receives exactly its original update sequence"
        );
        assert!(!Settings::load(&path).normalization);
        assert_eq!(m.ui.4.lock().unwrap().last(), Some(&(false, 0, None)));
        let original = std::fs::read(&path).unwrap();
        m.settings_path = Some(dir.path().to_path_buf());
        m.command(UiCommand::Normalization(true));
        assert_eq!(m.ui.all(), before);
        assert!(m.ui.4.lock().unwrap().last().unwrap().2.is_some());
        assert_eq!(
            std::fs::read(path).unwrap(),
            original,
            "Failed save preserves previous file"
        );
        struct Legacy;
        impl UiSink for Legacy {
            fn send(&self, _: UiUpdate) {}
        }
        Legacy.settings_saved(&m.settings, 0, Some(std::io::ErrorKind::PermissionDenied));
    }

    #[tokio::test(start_paused = true)]
    async fn appearance_commands_save_once_without_touching_player_or_browsing() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        m.settings.audio_device = Some("synthetic".into());
        m.settings.volume = 37.0;
        m.settings.normalization = false;
        m.settings.toggle_pin("PLsynthetic", "Synthetic", None);
        let original = m.settings.clone();
        let generation = m.generation;
        let queue_generation = m.queue_generation;
        let suggestion_generation = m.suggestion_generation;
        for (command, expected) in [
            (
                UiCommand::AppearanceTheme("obsidian".into()),
                "obsidian",
                "steel",
                Density::Comfortable,
            ),
            (
                UiCommand::AppearanceAccent("#AbCdEf".into()),
                "obsidian",
                "#abcdef",
                Density::Comfortable,
            ),
            (
                UiCommand::AppearanceDensity("compact".into()),
                "obsidian",
                "#abcdef",
                Density::Compact,
            ),
            (
                UiCommand::AppearanceTheme("future".into()),
                "midnight",
                "#abcdef",
                Density::Compact,
            ),
            (
                UiCommand::AppearanceAccent("#FFF".into()),
                "midnight",
                "steel",
                Density::Compact,
            ),
            (
                UiCommand::AppearanceDensity("unknown".into()),
                "midnight",
                "steel",
                Density::Comfortable,
            ),
            (
                UiCommand::AppearanceAccent("rose".into()),
                "midnight",
                "rose",
                Density::Comfortable,
            ),
            (
                UiCommand::AppearanceDensity("compact".into()),
                "midnight",
                "rose",
                Density::Compact,
            ),
            (
                UiCommand::AppearanceReset,
                "midnight",
                "steel",
                Density::Comfortable,
            ),
        ]
        .into_iter()
        .map(|(command, theme, accent, density)| {
            (
                command,
                AppearanceSettings {
                    theme: theme.into(),
                    accent: accent.into(),
                    density,
                    ..Default::default()
                },
            )
        })
        .chain([
            (
                UiCommand::AppearanceTheme("graphite".into()),
                AppearanceSettings {
                    theme: "graphite".into(),
                    ..Default::default()
                },
            ),
            (
                UiCommand::AppearanceTheme("midnight".into()),
                AppearanceSettings {
                    theme: "midnight".into(),
                    ..Default::default()
                },
            ),
            (
                UiCommand::AppearanceRadius("round".into()),
                AppearanceSettings {
                    theme: "midnight".into(),
                    radius: Radius::Round,
                    ..Default::default()
                },
            ),
            (
                UiCommand::AppearanceTextScale(119),
                AppearanceSettings {
                    theme: "midnight".into(),
                    radius: Radius::Round,
                    text_scale: 120,
                    ..Default::default()
                },
            ),
            (
                UiCommand::AppearanceDensity("compact".into()),
                AppearanceSettings {
                    theme: "midnight".into(),
                    radius: Radius::Round,
                    text_scale: 120,
                    density: Density::Compact,
                    ..Default::default()
                },
            ),
            (
                UiCommand::AppearanceAccent("rose".into()),
                AppearanceSettings {
                    theme: "midnight".into(),
                    accent: "rose".into(),
                    radius: Radius::Round,
                    text_scale: 120,
                    density: Density::Compact,
                    ..Default::default()
                },
            ),
            (
                UiCommand::AppearanceThemeDefaults,
                AppearanceSettings {
                    theme: "midnight".into(),
                    density: Density::Compact,
                    ..Default::default()
                },
            ),
            (UiCommand::AppearanceReset, AppearanceSettings::default()),
        ]) {
            let before = m.ui.all().len();
            let save_seq = m.save_seq;
            m.command(command);
            assert_eq!(m.settings.appearance, expected);
            assert_eq!(m.save_seq, save_seq + 1);
            assert_eq!(
                &m.ui.all()[before..],
                &[UiUpdate::Appearance(AppearanceView::from(
                    &m.settings.appearance
                ))]
            );
            assert!(m.player.commands.lock().unwrap().is_empty());
            let mut unrelated = m.settings.clone();
            unrelated.appearance = original.appearance.clone();
            assert_eq!(unrelated, original);
            assert_eq!(
                (m.generation, m.queue_generation, m.suggestion_generation),
                (generation, queue_generation, suggestion_generation)
            );
            let save = m.internal_rx.recv().await.unwrap();
            m.internal(save);
            assert_eq!(Settings::load(&path), m.settings);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn appearance_saves_debounce_and_shutdown_flushes_the_last_choice() {
        let (mut m, tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        m.command(UiCommand::AppearanceAccent("sage".into()));
        tokio::time::sleep(Duration::from_millis(500)).await;
        m.command(UiCommand::AppearanceAccent("iris".into()));
        let stale = m.internal_rx.recv().await.unwrap();
        m.internal(stale);
        assert!(!path.exists());
        let current = m.internal_rx.recv().await.unwrap();
        m.internal(current);
        assert_eq!(Settings::load(&path).appearance.accent, "iris");
        m.command(UiCommand::AppearanceDensity("compact".into()));
        drop(tx);
        m.run().await;
        assert_eq!(Settings::load(&path).appearance.density, Density::Compact);
    }

    #[tokio::test(start_paused = true)]
    async fn motion_commands_save_once_and_only_appearance_reset_resets_motion() {
        use crate::settings::Motion;
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        for (command, expected) in [
            (
                UiCommand::AppearanceMotion("reduced".into()),
                Motion::Reduced,
            ),
            (UiCommand::AppearanceThemeDefaults, Motion::Reduced),
            (UiCommand::AppearanceMotion("full".into()), Motion::Full),
            (
                UiCommand::AppearanceMotion("unknown".into()),
                Motion::System,
            ),
            (UiCommand::AppearanceMotion("full".into()), Motion::Full),
            (UiCommand::AppearanceReset, Motion::System),
        ] {
            let seq = m.save_seq;
            let updates = m.ui.all().len();
            m.command(command);
            assert_eq!(m.save_seq, seq + 1);
            assert_eq!(m.ui.all().len(), updates + 1);
            assert_eq!(m.settings.appearance.motion, expected);
            assert!(m.player.commands.lock().unwrap().is_empty());
            let save = m.internal_rx.recv().await.unwrap();
            m.internal(save);
            assert_eq!(Settings::load(&path).appearance.motion, expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn artwork_source_commands_persist_fallback_and_both_resets_restore_fixed() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        m.settings_path = Some(path.clone());
        m.command(UiCommand::AppearanceAccent("rose".into()));
        for reset in [
            UiCommand::AppearanceThemeDefaults,
            UiCommand::AppearanceReset,
        ] {
            let before = m.save_seq;
            m.command(UiCommand::AppearanceAccentSource("artwork".into()));
            assert_eq!(m.save_seq, before + 1);
            assert_eq!(m.settings.appearance.accent_source, AccentSource::Artwork);
            let saved_accent = m.settings.appearance.accent.clone();
            assert!(
                matches!(m.ui.all().last(), Some(UiUpdate::Appearance(v)) if v.settings.accent_source == AccentSource::Artwork)
            );
            for _ in 0..3 {
                if path.exists() && Settings::load(&path).appearance == m.settings.appearance {
                    break;
                }
                let message = m.internal_rx.recv().await.unwrap();
                m.internal(message);
            }
            assert_eq!(Settings::load(&path).appearance, m.settings.appearance);
            assert_eq!(Settings::load(&path).appearance.accent, saved_accent);
            m.command(reset);
            assert_eq!(m.settings.appearance.accent_source, AccentSource::Fixed);
        }
        m.command(UiCommand::AppearanceAccentSource("future".into()));
        assert_eq!(m.settings.appearance.accent_source, AccentSource::Fixed);
    }

    #[tokio::test]
    async fn mute_reaches_the_player_unsaved_and_volume_never_unmutes() {
        let (mut m, _tx) = model_for_test();
        let mutes = |m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>| {
            m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with("mute:"))
                .cloned()
                .collect::<Vec<_>>()
        };
        let set = |level, muted| UiCommand::SetVolume { level, muted };
        m.command(set(None, Some(true)));
        m.command(UiCommand::Volume(20.0));
        m.command(set(None, Some(false)));
        assert_eq!(mutes(&m), ["mute:true", "mute:false"]);
        m.playback(PlaybackEvent::Mute(true));
        assert!(m.playing.now().muted);
        // While the player is muted the Mute key unmutes; the volume is never touched.
        m.command(UiCommand::Shortcut(crate::shortcuts::Action::Mute));
        assert_eq!(mutes(&m).last().map(String::as_str), Some("mute:false"));
        assert_eq!(m.settings.volume, 20.0);
        // A non-finite level refuses the whole change.
        m.command(set(Some(f64::NAN), Some(true)));
        assert_eq!(mutes(&m).len(), 3);
    }

    #[tokio::test]
    async fn local_controls_see_a_queued_mute_before_the_player_reports_it() {
        let (mut m, _tx) = model_for_test();
        let mutes = |m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>| {
            m.player
                .commands
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with("mute:"))
                .count()
        };
        m.command(UiCommand::Volume(40.0));
        // A pipe mute is applied but its report has not arrived.
        m.command(UiCommand::SetVolume {
            level: None,
            muted: Some(true),
        });
        assert!(!m.playing.now().muted);
        // The Mute key unmutes instead of zeroing (and persisting) the volume.
        m.command(UiCommand::Shortcut(crate::shortcuts::Action::Mute));
        assert_eq!(m.settings.volume, 40.0);
        assert_eq!(
            m.player.commands.lock().unwrap().last().map(String::as_str),
            Some("mute:false")
        );
        // Now unmuted in the model, so the key mutes again, still without touching the volume.
        m.command(UiCommand::Shortcut(crate::shortcuts::Action::Mute));
        assert_eq!(m.settings.volume, 40.0);
        assert_eq!(mutes(&m), 3);
        assert!(m.muted);
        // A slider move is one command: it sets the level and unmutes a queued mute.
        m.command(UiCommand::SetVolume {
            level: None,
            muted: Some(true),
        });
        m.command(UiCommand::SetVolume {
            level: Some(30.0),
            muted: Some(false),
        });
        assert_eq!(m.settings.volume, 30.0);
        assert_eq!(
            m.player.commands.lock().unwrap().last().map(String::as_str),
            Some("mute:false")
        );
        assert!(!m.muted);
    }

    #[tokio::test]
    async fn mute_key_after_a_stale_unmute_report_never_changes_or_saves_the_volume() {
        let (mut m, _tx) = model_for_test();
        m.command(UiCommand::Volume(40.0));
        m.command(UiCommand::SetVolume {
            level: None,
            muted: Some(true),
        });
        // A Mute(false) report from before the pipe mute arrives late.
        m.playback(PlaybackEvent::Mute(false));
        let (saves, mut sent) = (m.save_seq, m.player.commands.lock().unwrap().clone());
        m.command(UiCommand::Shortcut(crate::shortcuts::Action::Mute));
        // One toggle in the believed direction; a level would bump save_seq (set_volume saves).
        sent.push("mute:true".into());
        assert_eq!(*m.player.commands.lock().unwrap(), sent);
        assert_eq!(m.settings.volume, 40.0);
        assert_eq!(m.save_seq, saves);
    }

    #[tokio::test(start_paused = true)]
    async fn volume_saves_are_debounced_and_shutdown_flushes_settings() {
        let (mut m, _tx) = model_for_test();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        m.settings_path = Some(path.clone());
        m.command(UiCommand::Volume(20.0));
        tokio::time::sleep(Duration::from_millis(500)).await;
        m.command(UiCommand::Volume(30.0));
        let stale = m.internal_rx.recv().await.unwrap();
        m.internal(stale);
        assert!(!path.exists());
        let current = m.internal_rx.recv().await.unwrap();
        m.internal(current);
        assert_eq!(Settings::load(&path).volume, 30.0);
        m.command(UiCommand::Volume(40.0));
        drop(_tx);
        m.run().await;
        assert_eq!(Settings::load(&path).volume, 40.0);
    }

    #[tokio::test]
    async fn closing_cancels_a_login_that_registers_after_shutdown_starts() {
        let (release, gate) = oneshot::channel();
        let h = harness_account(
            FakeBrowse::default(),
            FakeAccount {
                wait_login: true,
                login_gate: Mutex::new(Some(gate)),
                ..FakeAccount::new(true)
            },
        );
        h.tx.send(UiCommand::SignIn).unwrap();
        until(&h.ui, "account task started", |u| u.iter().any(|u| matches!(u, UiUpdate::Dialog(DialogView::Message(t)) if t.starts_with("Finish signing in")))).await;
        drop(h.tx);
        until(&h.ui, "shutdown started", |_| {
            h.account.cancelled.load(Ordering::SeqCst)
        })
        .await;
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), h.task)
            .await
            .expect("late login must also be cancelled")
            .unwrap();
    }
    /// P114B-R4-001: owned `true` with a toggle in flight, then a passive capacity reset.
    /// Returns the trace through `LikesReset`, the delayed owned replay, and the runtime's
    /// next toggle target (false: it would unlike).
    fn shown_ids(m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>) -> Vec<String> {
        let page =
            m.ui.all()
                .into_iter()
                .rev()
                .find_map(|u| match u {
                    UiUpdate::Page(p) => Some(p),
                    _ => None,
                })
                .unwrap();
        page.rows
            .iter()
            .filter_map(|r| match r {
                FlatRow::Row { row, .. } => Some(row.id.clone()),
                _ => None,
            })
            .collect()
    }

    /// LS-R2-005: Liked Music is open without the playing song; the user likes it from Now
    /// Playing and the write fails. Returns the trace through the optimistic Like, then the
    /// rollback's trace.
    pub async fn liked_page_provisional_trace() -> (Vec<Recorded>, Vec<Recorded>) {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.page = PageState::loading(Route::Playlist("LM".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb"])),
        );
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track(id),
            suggested: false,
            dj: false,
        })));
        m.likes.set(id, false);
        m.browse.fail_like.store(true, Ordering::SeqCst);
        let visit = m.visit;
        m.command(UiCommand::LikeCurrent);
        assert_eq!(
            shown_ids(&m),
            [id, "bbbbbbbbbbb"],
            "listed at the top at once"
        );
        assert_eq!(m.visit, visit, "same visit: no navigation");
        let liked = std::mem::take(&mut *m.ui.1.lock().unwrap());
        settle(&mut m).await;
        assert_eq!(shown_ids(&m), ["bbbbbbbbbbb"], "rollback removes it");
        let rolled_back = std::mem::take(&mut *m.ui.1.lock().unwrap());
        (liked, rolled_back)
    }

    /// LS-R2-005: a confirmed Like stays listed, a continuation that contains it does not list
    /// it twice, Unlike removes the provisional row, and a fresh listing replaces it.
    #[tokio::test]
    async fn a_like_on_the_open_liked_page_is_listed_once_and_follows_unlike() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.page = PageState::loading(Route::Library(LibraryTab::Liked));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb"])),
        );
        m.page.cursor = Some("next".into());
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            track: track(id),
            suggested: false,
            dj: false,
        })));
        m.likes.set(id, false);
        m.command(UiCommand::LikeCurrent);
        settle(&mut m).await;
        assert_eq!(like_writes(&m), [format!("like:{id}:true")]);
        assert_eq!(shown_ids(&m), [id, "bbbbbbbbbbb"]);
        let cursor = m.page.begin_more().unwrap();
        let PageData::Playlist(more) = playlist("LM", &[id, "ccccccccccc"]) else {
            unreachable!()
        };
        m.more_result(
            m.seq,
            cursor,
            Ok(MorePage {
                entries: more.entries,
                items: vec![],
                shelves: vec![],
                cursor: None,
            }),
        );
        let flat: Vec<_> = pages::flatten(&m.page.sections)
            .into_iter()
            .filter_map(|r| match r {
                FlatRow::Row { row, .. } => Some(row.id),
                _ => None,
            })
            .collect();
        assert_eq!(flat, [id, "bbbbbbbbbbb", "ccccccccccc"], "listed once");
        m.command(UiCommand::LikeCurrent);
        assert_eq!(
            shown_ids(&m),
            ["bbbbbbbbbbb", "ccccccccccc"],
            "Unlike drops it"
        );
        settle(&mut m).await;
        // Liked again, then a fresh listing that has it replaces the provisional row.
        m.command(UiCommand::LikeCurrent);
        settle(&mut m).await;
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &[id, "bbbbbbbbbbb"])),
        );
        assert_eq!(shown_ids(&m), [id, "bbbbbbbbbbb"]);
        assert!(m.page.provisional_likes.is_empty());
        m.command(UiCommand::LikeCurrent);
        assert_eq!(
            shown_ids(&m),
            [id, "bbbbbbbbbbb"],
            "a server row stays, shown as not liked"
        );
    }

    fn listed_ids(m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>) -> Vec<String> {
        pages::flatten(&m.page.sections)
            .into_iter()
            .filter_map(|r| match r {
                FlatRow::Row { row, .. } => Some(row.id),
                _ => None,
            })
            .collect()
    }

    /// LS-R3-002: a song liked from a search/album row (not playing, not queued) whose status
    /// lookup is held while Liked Music opens is listed there once the Like is confirmed.
    #[tokio::test]
    async fn a_like_from_any_row_is_listed_on_the_open_liked_page() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        let (release_status, gate) = oneshot::channel();
        *m.browse.status_reply.lock().unwrap() = Some((gate, Some(LikeStatus::Indifferent)));
        m.menu(MenuAction::Like, Row::from_track(&track(id)), None);
        assert!(m.like_resolving.contains_key(id) && m.playing.track(id).is_none());
        m.page = PageState::loading(Route::Playlist("LM".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb"])),
        );
        release_status.send(()).unwrap();
        settle(&mut m).await;
        assert_eq!(like_writes(&m), [format!("like:{id}:true")]);
        assert_eq!(shown_ids(&m), [id, "bbbbbbbbbbb"]);
        assert!(m.like_rows.is_empty(), "dropped once the write settles");
        // Unlike from the same row removes the provisional row again.
        m.menu(MenuAction::Like, Row::from_track(&track(id)), None);
        assert_eq!(shown_ids(&m), ["bbbbbbbbbbb"]);
        settle(&mut m).await;
        // A click fenced by an account operation starts nothing and keeps no row.
        m.busy_account = true;
        m.menu(
            MenuAction::Like,
            Row::from_track(&track("ccccccccccc")),
            None,
        );
        assert!(m.like_rows.is_empty(), "a fenced click keeps no row");
    }

    /// LS-R3-003: with a filter active, a continuation that contains the provisional song goes
    /// through the filter path and still lists it once; Unlike then removes it entirely.
    #[tokio::test]
    async fn a_filtered_continuation_does_not_duplicate_a_provisional_like() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.page = PageState::loading(Route::Library(LibraryTab::Liked));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb"])),
        );
        m.page.cursor = Some("next".into());
        m.likes.set(id, false);
        m.menu(MenuAction::Like, Row::from_track(&track(id)), None);
        settle(&mut m).await;
        assert_eq!(listed_ids(&m), [id, "bbbbbbbbbbb"]);
        m.filter.text = "a".into();
        let cursor = m.page.begin_more().unwrap();
        let PageData::Playlist(more) = playlist("LM", &[id, "ccccccccccc"]) else {
            unreachable!()
        };
        m.more_result(
            m.seq,
            cursor,
            Ok(MorePage {
                entries: more.entries,
                items: vec![],
                shelves: vec![],
                cursor: None,
            }),
        );
        assert_eq!(
            listed_ids(&m),
            [id, "bbbbbbbbbbb", "ccccccccccc"],
            "listed once"
        );
        m.menu(MenuAction::Like, Row::from_track(&track(id)), None);
        assert_eq!(
            listed_ids(&m),
            ["bbbbbbbbbbb", "ccccccccccc"],
            "no copy left"
        );
    }

    /// LS-R3-004: a Like on the open Liked page, then navigation away; the write fails while
    /// another page is current. Back restores the remembered visit without the rolled-back row.
    #[tokio::test]
    async fn back_does_not_restore_a_rolled_back_provisional_like() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.open(Route::Playlist("LM".into()), Open::Push);
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb"])),
        );
        m.likes.set(id, false);
        let release = m.browse.gated(&format!("like:{id}:true"), || {
            Err(BrowseError::Bridge(BridgeError::Down))
        });
        m.menu(MenuAction::Like, Row::from_track(&track(id)), None);
        assert_eq!(listed_ids(&m), [id, "bbbbbbbbbbb"]);
        m.open(Route::Album("a".into()), Open::Push);
        release.send(()).unwrap();
        settle(&mut m).await;
        assert_eq!(m.likes.get(id), Some(false), "rolled back");
        m.command(UiCommand::Back);
        assert_eq!(m.page.route, Route::Playlist("LM".into()));
        assert_eq!(listed_ids(&m), ["bbbbbbbbbbb"]);
        assert_eq!(shown_ids(&m), ["bbbbbbbbbbb"]);
    }

    /// LS-R3-004: a same-visit first page fetched before the Like lacks the song; the
    /// provisional row stays at its top instead of disappearing.
    #[tokio::test]
    async fn an_older_first_page_keeps_the_provisional_like() {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.page = PageState::loading(Route::Playlist("LM".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb"])),
        );
        m.likes.set(id, false);
        m.menu(MenuAction::Like, Row::from_track(&track(id)), None);
        settle(&mut m).await;
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["bbbbbbbbbbb", "ccccccccccc"])),
        );
        assert_eq!(shown_ids(&m), [id, "bbbbbbbbbbb", "ccccccccccc"]);
        assert!(m.page.provisional_likes.contains(id));
    }

    /// LS-R2-004: a click-owned lookup is held while passive knowledge overflows the
    /// LikeIndex. Returns the trace through the same-account reset, then the completion's.
    pub async fn held_lookup_overflow_trace() -> (Vec<Recorded>, Vec<Recorded>) {
        let (mut m, _tx) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.toggle_like(id);
        for i in 0..=crate::vm::likes::MAX_KNOWN {
            m.learn_passive([format!("passive{i}").as_str()]);
        }
        assert!(
            m.like_resolving.contains_key(id),
            "the runtime still owns the click"
        );
        let held = std::mem::take(&mut *m.ui.1.lock().unwrap());
        assert!(held.iter().any(|e| matches!(e, Recorded::LikesReset(_))));
        m.internal(resolved(&m, id, 0, Ok(Some(LikeStatus::Indifferent))));
        settle(&mut m).await;
        let done = std::mem::take(&mut *m.ui.1.lock().unwrap());
        (held, done)
    }

    pub async fn r4_reset_during_flight_trace() -> (Vec<Recorded>, Vec<Recorded>, bool) {
        let (mut m, _) = model_for_test();
        let id = "aaaaaaaaaaa";
        m.page = PageState::loading(Route::Playlist("PLsynthetic".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("PLsynthetic", &[id])),
        );
        // Known not liked (owned, outside the passive map): the toggle likes at once.
        m.likes.set_owned(id, false);
        m.toggle_like(id);
        assert_eq!(m.likes.get(id), Some(true));
        for i in 0..=crate::vm::likes::MAX_KNOWN {
            m.learn_passive([format!("passive{i}").as_str()]);
        }
        assert_eq!(m.likes.get(id), Some(true), "owned true survives the reset");
        let mut trace = std::mem::take(&mut *m.ui.1.lock().unwrap());
        let split = trace
            .iter()
            .position(|e| matches!(e, Recorded::LikesReset(_)))
            .unwrap()
            + 1;
        let tail = trace.split_off(split);
        assert!(
            tail.iter()
                .any(|e| matches!(e, Recorded::LikeKnown(_, x, Some(true)) if x == id))
        );
        m.toggle_like(id);
        let target = m.like_intent[id];
        for _ in 0..2 {
            let event = tokio::time::timeout(Duration::from_secs(3), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            m.internal(event);
        }
        (trace, tail, target)
    }

    #[tokio::test]
    async fn queue_observer_is_opt_in_and_preserves_legacy_stream() {
        let (mut legacy, _) = model_for_test();
        let (mut observed, _) = model_for_test();
        observed.ui.3.store(true, Ordering::SeqCst);
        let view = ytm_player::QueueView {
            items: (10..13)
                .map(|entry| ytm_player::QueueItem {
                    entry,
                    track: track("duplicate"),
                    suggested: false,
                    dj: false,
                })
                .collect(),
            current: Some(0),
            repeat: Default::default(),
            shuffled: false,
        };
        for event in [
            PlaybackEvent::QueueChanged(view.clone()),
            PlaybackEvent::QueueChanged(ytm_player::QueueView {
                items: vec![
                    view.items[0].clone(),
                    view.items[2].clone(),
                    view.items[1].clone(),
                ],
                ..view
            }),
        ] {
            legacy.playback(event.clone());
            observed.playback(event);
        }
        assert_eq!(*legacy.ui.0.lock().unwrap(), *observed.ui.0.lock().unwrap());
        assert!(
            !legacy
                .ui
                .1
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Recorded::QueueIdentity(..)))
        );
        let trace = observed.ui.1.lock().unwrap();
        let ids: Vec<_> = trace
            .iter()
            .filter_map(|e| match e {
                Recorded::QueueIdentity(_, _, ids) => Some(ids.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, [vec![11, 12], vec![12, 11]]);
        for pair in trace.windows(2) {
            if let Recorded::QueueIdentity(epoch, gen_id, ids) = &pair[0] {
                assert_eq!(*epoch, observed.epoch);
                assert!(
                    matches!(&pair[1], Recorded::Update(u) if matches!(u.as_ref(), UiUpdate::Queue {generation, rows} if generation == gen_id && rows.len() == ids.len()))
                );
            }
        }
    }

    // Offline AppModel traces shared with frontend regression tests.
    /// Liked songs (redesign r2 owner report): a disk-cached listing, its fresh replacement
    /// without `ccccccccccc`, one click unliking `bbbbbbbbbbb` from its row, and the failed
    /// request's rollback. Each element is the recording of one of those steps.
    pub async fn liked_listing_trace() -> Vec<Vec<Recorded>> {
        let (mut m, _) = model_for_test();
        let route = Route::Playlist("LM".into());
        let ids = ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"];
        m.browse
            .cache(PageRequest::Playlist("LM".into()), playlist("LM", &ids));
        let take = |m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>| {
            std::mem::take(&mut *m.ui.1.lock().unwrap())
        };
        m.open(route.clone(), Open::Push);
        let mut trace = vec![take(&m)];
        m.page_result(m.seq, route, Ok(playlist("LM", &ids[..2])));
        trace.push(take(&m));
        m.browse.fail_like.store(true, Ordering::SeqCst);
        let row = m
            .flat()
            .iter()
            .position(|r| matches!(r, FlatRow::Row { row, .. } if row.id == ids[1]))
            .unwrap();
        m.command(UiCommand::Menu {
            generation: m.generation,
            row,
            card: None,
            action: "like".into(),
        });
        assert_eq!(m.likes.get(ids[1]), Some(false), "optimistic unlike");
        trace.push(take(&m));
        // Skip the superseded page fetch the cached open started.
        loop {
            let done = tokio::time::timeout(Duration::from_secs(2), m.internal_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(done, Internal::LikeDone { .. }) {
                m.internal(done);
                break;
            }
        }
        assert_eq!(m.likes.get(ids[1]), Some(true), "rolled back");
        trace.push(take(&m));
        trace
    }
    pub fn r3_passive_now_trace() -> (Vec<Recorded>, bool, bool) {
        let (mut m, _) = model_for_test();
        m.playback(PlaybackEvent::TrackChanged(Some(ytm_player::QueueItem {
            entry: 1,
            dj: false,
            suggested: false,
            track: track("aaaaaaaaaaa"),
        })));
        m.page = PageState::loading(Route::Playlist("LM".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["aaaaaaaaaaa"])),
        );
        assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(true));
        m.playback(PlaybackEvent::Volume(1.0));
        let trace = m.ui.1.lock().unwrap().clone();
        let snapshot = trace
            .iter()
            .rev()
            .find_map(|u| match u {
                Recorded::Update(u) => match u.as_ref() {
                    UiUpdate::Now(n) => Some(n.liked),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        m.toggle_like("aaaaaaaaaaa");
        let target = m.like_intent["aaaaaaaaaaa"];
        println!("R3 passive Now: now.liked={snapshot}, runtime desired after toggle={target}");
        (trace, snapshot, target)
    }
    pub fn r3_passive_capacity_trace() -> (Vec<Recorded>, bool) {
        let (mut m, _) = model_for_test();
        m.page = PageState::loading(Route::Playlist("LM".into()));
        m.page_result(
            m.seq,
            m.page.route.clone(),
            Ok(playlist("LM", &["aaaaaaaaaaa"])),
        );
        for batch in 0..20 {
            let ids: Vec<_> = (batch * 1000..(batch + 1) * 1000)
                .map(|i| format!("p11{i:08}"))
                .collect();
            let ids: Vec<_> = ids.iter().map(String::as_str).collect();
            m.page_result(m.seq, m.page.route.clone(), Ok(playlist("LM", &ids)));
        }
        assert_eq!(
            m.likes.get("aaaaaaaaaaa"),
            None,
            "passive capacity must really forget initial song"
        );
        let trace = m.ui.1.lock().unwrap().clone();
        m.toggle_like("aaaaaaaaaaa");
        // Unknown: the toggle waits for the status request; it finds nothing, so it likes.
        m.internal(Internal::LikeResolved {
            epoch: m.epoch,
            version: m.like_version("aaaaaaaaaaa"),
            video_id: "aaaaaaaaaaa".into(),
            result: Ok(None),
        });
        let target = m.like_intent["aaaaaaaaaaa"];
        println!(
            "R3 passive capacity: MAX_KNOWN={}, runtime desired after toggle={target}",
            crate::vm::likes::MAX_KNOWN
        );
        (trace, target)
    }
    pub async fn r3_rapid_failure_trace() -> Vec<(Vec<Recorded>, bool)> {
        let (mut m, _) = model_for_test();
        let mut trace = Vec::new();
        m.page = PageState::loading(Route::Home);
        m.page_result(m.seq, Route::Home, Ok(home("Fixture")));
        m.likes.set_owned("aaaaaaaaaaa", false);
        m.toggle_like("aaaaaaaaaaa");
        trace.push((std::mem::take(&mut *m.ui.1.lock().unwrap()), true));
        m.toggle_like("aaaaaaaaaaa");
        m.render_page();
        trace.push((std::mem::take(&mut *m.ui.1.lock().unwrap()), false));
        m.toggle_like("aaaaaaaaaaa");
        trace.push((std::mem::take(&mut *m.ui.1.lock().unwrap()), true));
        let done = m.internal_rx.recv().await.unwrap();
        match done {
            Internal::LikeDone {
                epoch,
                version,
                video_id,
                liked,
                ..
            } => m.internal(Internal::LikeDone {
                epoch,
                version,
                video_id,
                liked,
                result: Err(BrowseError::SignedOut),
            }),
            _ => panic!("expected like completion"),
        }
        trace.push((std::mem::take(&mut *m.ui.1.lock().unwrap()), true));
        let done = m.internal_rx.recv().await.unwrap();
        match done {
            Internal::LikeDone {
                epoch,
                version,
                video_id,
                liked,
                ..
            } => m.internal(Internal::LikeDone {
                epoch,
                version,
                video_id,
                liked,
                result: Err(BrowseError::SignedOut),
            }),
            _ => panic!("expected retried like completion"),
        }
        assert_eq!(m.likes.get("aaaaaaaaaaa"), Some(false));
        trace.push((m.ui.1.lock().unwrap().clone(), false));
        trace
    }

    #[tokio::test]
    async fn r3_like_observer_matches_effective_index_and_preserves_legacy_updates() {
        let (mut m, _) = model_for_test();
        let mut mirror = HashMap::new();
        let check = |m: &AppModel<FakeBrowse, FakePlayer, FakeAccount, FakeUi>,
                     mirror: &mut HashMap<String, bool>| {
            let events = std::mem::take(&mut *m.ui.1.lock().unwrap());
            let mut legacy = Vec::new();
            for event in events {
                match event {
                    Recorded::LikesReset(epoch) => {
                        assert_eq!(epoch, m.epoch);
                        mirror.clear();
                    }
                    Recorded::LikeKnown(epoch, id, value) => {
                        assert_eq!(epoch, m.epoch);
                        if let Some(value) = value {
                            mirror.insert(id, value);
                        } else {
                            mirror.remove(&id);
                        }
                    }
                    Recorded::Update(u) => {
                        if let UiUpdate::RowLiked { video_id, liked } = u.as_ref() {
                            assert_eq!(
                                mirror.get(video_id),
                                Some(liked),
                                "observer precedes legacy projection"
                            );
                        }
                        legacy.push(*u);
                    }
                    _ => {}
                }
            }
            assert_eq!(
                legacy,
                std::mem::take(&mut *m.ui.0.lock().unwrap()),
                "legacy send stream/order unchanged"
            );
            assert!(mirror.len() <= m.likes.len());
            for (id, liked) in mirror.iter() {
                assert_eq!(m.likes.get(id), Some(*liked));
            }
        };
        m.learn_passive(["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        check(&m, &mut mirror);
        assert_eq!(mirror.len(), 2);
        m.toggle_like("aaaaaaaaaaa");
        check(&m, &mut mirror);
        assert!(!mirror["aaaaaaaaaaa"]);
        let done = m.internal_rx.recv().await.unwrap();
        m.internal(done);
        check(&m, &mut mirror);
        m.toggle_like("aaaaaaaaaaa");
        check(&m, &mut mirror);
        let Internal::LikeDone {
            epoch,
            version,
            video_id,
            liked,
            ..
        } = m.internal_rx.recv().await.unwrap()
        else {
            panic!("like completion")
        };
        m.internal(Internal::LikeDone {
            epoch,
            version,
            video_id,
            liked,
            result: Err(network()),
        });
        check(&m, &mut mirror);
        assert!(!mirror["aaaaaaaaaaa"]);
        for i in 0..crate::vm::likes::MAX_KNOWN {
            m.learn_passive([format!("passive{i}").as_str()]);
        }
        check(&m, &mut mirror);
        assert!(!mirror["aaaaaaaaaaa"], "owned rollback survives reset");
        assert!(!mirror.contains_key("bbbbbbbbbbb"));
        assert_eq!(mirror.len(), 3);
        m.begin_account_change();
        m.after_account_change();
        check(&m, &mut mirror);
        assert!(mirror.is_empty() && m.likes.is_empty());
    }
}
