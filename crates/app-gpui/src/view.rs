use crate::{artwork::Artwork, commands::Commands, mailbox::Mailbox};
use crate::{
    components::{
        AlbumCard, Button, IconButton, TrackRow, artwork,
        slider::{Commit, Slider},
    },
    theme::Tokens,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable, TestSupportExt, TestTextExt};
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;
use ytm_app_runtime::settings::AppearanceSettings;
use ytm_app_runtime::vm::{
    messages::BannerAction,
    model::{PageKind, PageView, UiCommand, UiUpdate},
    nav::LibraryTab,
    pages::FlatRow,
};
use ytm_app_runtime::{
    images::{HttpFetch, Images},
    vm::player::{NowPlayingView, QueueRowView},
};
pub(crate) const DISABLED_REASON: &str =
    "Updates stopped. Close and reopen the app to use this control.";

#[derive(Clone, Default)]
struct Item {
    id: String,
    identity: String,
    label: String,
    subtitle: String,
    duration: String,
    video_id: String,
    card: bool,
    track: bool,
    has_menu: bool,
    source: usize,
    section: Option<usize>,
    header: Option<ytm_app_runtime::vm::pages::Header>,
    stats: bool,
    compare: Option<(Vec<String>, usize)>,
    more: bool,
    status: bool,
    unavailable: bool,
    folder: Option<String>,
    library_icon: Option<IconName>,
    target: Option<(usize, Option<usize>)>,
    thumbnail: Option<String>,
    /// Track list columns: 1-based position in its section, artist line and album name.
    number: usize,
    artist: String,
    album: String,
}
fn items(page: &PageView, filtered_playlists: bool) -> Vec<Item> {
    let playlists = page.kind == PageKind::Library(LibraryTab::Playlists);
    let collections = matches!(
        page.kind,
        PageKind::Library(LibraryTab::Albums | LibraryTab::Artists | LibraryTab::Smart)
    );
    let mut items = Vec::new();
    for (index, row) in page.rows.iter().enumerate() {
        match row {
            FlatRow::Row {
                row,
                index: within_section,
                section,
            } => items.push(Item {
                id: format!(
                    "{}:{}:{}",
                    row.kind.as_str(),
                    row.id,
                    row.set_video_id.as_deref().unwrap_or_default()
                ),
                label: row.title.clone(),
                subtitle: row.subtitle.clone(),
                duration: row.duration.clone(),
                video_id: row.id.clone(),
                track: matches!(row.kind.as_str(), "song" | "video"),
                has_menu: matches!(
                    row.kind.as_str(),
                    "song" | "video" | "album" | "playlist" | "folder" | "unavailable-playlist"
                ) || row.album_id.is_some()
                    || row.artist_id.is_some(),
                unavailable: row.kind == ytm_app_runtime::vm::rows::RowKind::UnavailablePlaylist,
                folder: (row.kind == ytm_app_runtime::vm::rows::RowKind::Folder)
                    .then(|| row.id.clone()),
                card: collections,
                source: if collections {
                    index.saturating_sub(*within_section)
                } else {
                    index
                },
                section: Some(*section),
                target: Some((index, None)),
                thumbnail: row.thumbnail.clone(),
                number: within_section + 1,
                artist: row
                    .track
                    .as_ref()
                    .map(|t| t.artist_line())
                    .filter(|a| !a.is_empty())
                    .unwrap_or_else(|| row.subtitle.clone()),
                album: row
                    .track
                    .as_ref()
                    .and_then(|t| t.album.as_ref())
                    .map(|a| a.name.clone())
                    .unwrap_or_default(),
                ..Default::default()
            }),
            FlatRow::Cards { cards, .. } => {
                for (card, row) in cards.iter().enumerate() {
                    use ytm_app_runtime::{settings::canonical_playlist_id, vm::rows::RowKind};
                    let library_icon = match row.kind {
                        RowKind::Folder if playlists => Some(IconName::Folder),
                        RowKind::Playlist
                            if playlists && canonical_playlist_id(&row.id) == "LM" =>
                        {
                            Some(IconName::Heart)
                        }
                        _ => None,
                    };
                    items.push(Item {
                        id: if library_icon == Some(IconName::Heart) {
                            library::LIKED_KEY.into()
                        } else {
                            format!("{}:{}", row.kind.as_str(), row.id)
                        },
                        label: row.title.clone(),
                        subtitle: row.subtitle.clone(),
                        card: true,
                        unavailable: row.kind
                            == ytm_app_runtime::vm::rows::RowKind::UnavailablePlaylist,
                        folder: (row.kind == ytm_app_runtime::vm::rows::RowKind::Folder)
                            .then(|| row.id.clone()),
                        library_icon,
                        // The Library grid combines folders and playlists. Commands still
                        // address the original model row and card within that row.
                        source: if playlists && !filtered_playlists {
                            0
                        } else {
                            index
                        },
                        target: Some((index, Some(card))),
                        thumbnail: row.thumbnail.clone(),
                        ..Default::default()
                    });
                }
            }
            FlatRow::Header(header) => items.push(Item {
                id: "header".into(),
                source: index,
                header: Some(header.clone()),
                label: header.title.clone(),
                target: None,
                thumbnail: header.thumbnail.clone(),
                ..Default::default()
            }),
            FlatRow::Title { more: false, .. } if playlists && !filtered_playlists => {}
            FlatRow::Title { text, more, .. } => items.push(Item {
                id: format!("title:{text}"),
                source: index,
                more: *more,
                label: text.clone(),
                ..Default::default()
            }),
            FlatRow::Warning(text) | FlatRow::Status(text) => items.push(Item {
                id: format!("status:{text}"),
                status: true,
                source: index,
                label: text.clone(),
                target: None,
                thumbnail: None,
                ..Default::default()
            }),
            FlatRow::Stats => items.push(Item {
                id: "stats".into(),
                source: index,
                stats: true,
                ..Default::default()
            }),
            FlatRow::SnapshotCompare { labels, selected } => items.push(Item {
                id: "snapshot-compare".into(),
                source: index,
                compare: Some((labels.clone(), *selected)),
                ..Default::default()
            }),
        }
    }
    if playlists
        && !filtered_playlists
        && !items
            .iter()
            .any(|i| i.library_icon == Some(IconName::Heart))
    {
        items.insert(
            0,
            Item {
                id: library::LIKED_KEY.into(),
                label: LibraryTab::Liked.label().into(),
                card: true,
                library_icon: Some(IconName::Heart),
                ..Default::default()
            },
        );
    }
    // Disambiguate repeated identities in their stable occurrence order.
    let mut counts = std::collections::HashMap::new();
    for item in &mut items {
        item.identity = item.id.clone();
        let count = counts.entry(item.id.clone()).or_insert(0);
        item.id = format!("{}#{count}", item.id);
        *count += 1;
    }
    items
}
fn without_metadata(now: NowPlayingView) -> NowPlayingView {
    NowPlayingView {
        sleep: match now.sleep {
            ytm_player::SleepTimer::EndOfTrack(_) => Default::default(),
            timer => timer,
        },
        track_fade: now.track_fade,
        playing: now.playing,
        loading: now.loading,
        volume: now.volume,
        muted: now.muted,
        shuffle: now.shuffle,
        repeat: now.repeat,
        ..Default::default()
    }
}
pub struct View {
    organisation: ytm_app_runtime::vm::organisation::View,
    organisation_input: Entity<InputState>,
    organisation_popup: Option<(String, String, u64, u64, u64)>,
    organisation_opener: Option<FocusHandle>,
    organisation_dirty: bool,
    organisation_value_sync: Option<String>,
    organisation_filter_sync: Option<String>,
    organisation_delete: Option<(String, String, u64, u64, FocusHandle)>,
    organisation_chips_scroll: ScrollHandle,
    library_tools_open: bool,
    organisation_chips_focus: Option<FocusHandle>,
    stats: Arc<ytm_app_runtime::vm::stats_view::View>,
    smart: smart::State,
    dj: dj::State,
    settings: Option<ytm_app_runtime::vm::model::SettingsView>,
    settings_volume: Entity<Slider>,
    settings_category: usize,
    settings_focus: FocusHandle,
    settings_tabs: Vec<FocusHandle>,
    settings_scroll: ScrollHandle,
    settings_category_scroll: ScrollHandle,
    custom_accent: Entity<InputState>,
    cookie_path: Entity<InputState>,
    settings_error: Option<String>,
    shortcuts: ytm_app_runtime::shortcuts::Settings,
    shortcuts_suspended: bool,
    shortcut_capture: shortcuts::Capture,
    shortcut_capture_focus: FocusHandle,
    shortcut_change_focus: Vec<FocusHandle>,
    shortcut_reset_focus: FocusHandle,
    shortcut_reset_confirm: bool,
    /// Per-surface fences (`fences.rs`): last admitted Studio and shortcut-edit sequence numbers,
    /// and the last one the forwarder proved handled.
    studio_sent: u64,
    shortcut_sent: u64,
    processed: u64,
    /// Shortcuts frame fence: bumped by changed Shortcuts settings, leaving the section and each
    /// Reset all step. Callbacks capture it at render and do nothing once it has moved on.
    shortcut_fence: u64,
    /// Identity of the open capture panel; a replaced or closed panel's buttons are inert.
    capture_seq: u64,
    shortcut_failures: std::collections::BTreeSet<ytm_app_runtime::shortcuts::Action>,
    hotkeys_unavailable: bool,
    preset_delete_focus: FocusHandle,
    extensions: ytm_extensions::State,
    updates: Option<ytm_app_runtime::updates::View>,
    extension_consent_focus: FocusHandle,
    extension_consent_pending: bool,
    page: Option<PageView>,
    items: Arc<Vec<Item>>,
    cards: Arc<Vec<Item>>,
    card_focus: FocusHandle,
    card_selected: usize,

    card_columns: usize,
    pick_columns: usize,
    mix_scroll: std::collections::HashMap<String, gpui_kit::base::VirtualListScrollHandle>,
    card_width: f32,
    card_height: f32,
    card_visible: std::ops::Range<usize>,
    title: String,
    route_title: String,
    status: String,
    mutations: usize,
    scroll: ListState,
    layout: Vec<browse::Entry>,
    pending_focus: bool,
    focus_cards: bool,
    history_back: Vec<browse::Bookmark>,
    history_forward: Vec<browse::Bookmark>,
    history_move: Option<(u64, ytm_app_runtime::vm::ports::Navigation)>,
    restore: Option<browse::Bookmark>,
    pagination: Option<(u64, usize)>,
    loading_more: bool,
    wanted_artwork: Vec<(String, u32)>,
    /// LS-R2-002: the visit whose first rows stay hidden until their painted artwork has
    /// settled, and the task that reveals them at the deadline.
    staged: Option<(u64, Task<()>)>,
    /// Off-screen neighbours of each painted home shelf, requested after painted artwork.
    shelf_prefetch: Vec<(String, u32)>,
    pinned: Vec<ytm_app_runtime::settings::Pinned>,
    liked: std::collections::HashMap<String, bool>,
    /// Songs whose Like click waits on the runtime's status lookup.
    like_pending: std::collections::HashSet<String>,
    menu_target: Option<String>,
    commands: Arc<Commands>,
    search: Entity<InputState>,
    search_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    query_sync: Option<String>,
    suggestions: Option<ytm_app_runtime::vm::search::SuggestionsView>,
    suggestion_generation: u64,
    suggestion_selected: Option<usize>,
    suggestion_scroll: ScrollHandle,
    suggestion_bounds:
        std::rc::Rc<std::cell::RefCell<std::collections::HashMap<usize, Bounds<Pixels>>>>,
    suggestions_dismissed: bool,
    filter_input: Entity<InputState>,
    filter: ytm_app_runtime::vm::filter::View,
    filter_reset: bool,
    filter_bookmark: Option<browse::Bookmark>,
    filter_transition: bool,
    filter_restore: bool,
    dialog: Option<ytm_app_runtime::vm::model::DialogView>,
    playlist_name: Entity<InputState>,
    seek: Entity<Slider>,
    volume: Entity<Slider>,
    pub(crate) tokens: Tokens,
    appearance: AppearanceSettings,
    now_open: bool,
    expand_focus: FocusHandle,
    volume_button: FocusHandle,
    more_button: FocusHandle,
    /// The column's Playback options panel is open; `options_focus` is its first control.
    playback_options: bool,
    options_focus: FocusHandle,
    now_focus: FocusHandle,
    studio_open: bool,
    preset_editor_open: bool,
    studio_band_scroll: ScrollHandle,
    studio_focus: FocusHandle,
    row_bounds: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<usize, Bounds<Pixels>>>>,
    card_bounds: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<usize, Bounds<Pixels>>>>,
    preset_name: Entity<InputState>,
    studio: Option<ytm_app_runtime::vm::model::studio_model::View>,
    bands: Vec<Entity<Slider>>,
    preamp: Entity<Slider>,
    popup: Option<Entity<crate::components::popup::Popup>>,
    popup_subscription: Option<Subscription>,
    root_focus: FocusHandle,
    focus_scopes: Vec<(FocusHandle, FocusHandle)>,
    focus_restore: Option<FocusHandle>,
    back: bool,
    forward: bool,
    nav: String,
    banner: Option<ytm_app_runtime::vm::messages::BannerView>,
    content_focus: FocusHandle,
    selected: usize,
    now: NowPlayingView,
    pub(crate) mini: Option<AnyWindowHandle>,
    /// The main window; natively hidden while `main_hidden` (mini mode, Slint `ACTIVE`).
    pub(crate) main_window: AnyWindowHandle,
    pub(crate) main_hidden: bool,
    /// The latest requested `MiniPlayerMode` revision; only its queued switch runs.
    pub(crate) mini_revision: u64,
    /// The mini arrow keys' pending seek target (Slint's in-out mini `position`).
    pub(crate) mini_seek: Option<f64>,
    /// Last persisted mini geometry (startup settings, then captured moves).
    pub(crate) mini_position: Option<ytm_app_runtime::mini_player::Position>,
    /// Startup-guard observer shared with the mini window's presents (P117C-R1-002).
    pub(crate) startup: Option<crate::guard::Presents>,
    pub(crate) native: std::rc::Rc<dyn crate::mini::Native>,
    queue: Arc<Vec<QueueRowView>>,
    queue_summary: String,
    queue_generation: u64,
    queue_ids: Vec<u64>,
    queue_pending_ids: Option<(u64, Vec<u64>)>,
    queue_move_pending: Option<(u64, usize, usize)>,
    queue_open: bool,
    queue_focus: FocusHandle,
    queue_selected: usize,
    queue_scroll: UniformListScrollHandle,
    queue_anchor: Option<queue::Anchor>,
    /// Keyboard-opened queue menu and its entry, until the reveal's first layout.
    queue_reveal: Option<(u64, EntityId)>,
    queue_bounds: std::rc::Rc<std::cell::RefCell<std::collections::HashMap<u64, Bounds<Pixels>>>>,
    pub(crate) artwork: Artwork,
    /// The runtime toast (Slint `toast`), shown by the mini window.
    pub(crate) toast: String,
    subscriptions: Vec<Subscription>,
    failed: Option<String>,
    signed_in: bool,
    account_blocked: bool,
    account_epoch: u64,
    visible: std::ops::Range<usize>,
    mailbox: Arc<Mailbox>,
}
mod browse;
mod dj;
mod history;
mod home;
mod identity;
mod keyboard_menu;
mod library;
mod organisation;
mod search_actions;
mod settings;
mod smart;
mod updates;
impl View {
    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }
    pub fn now(&self) -> &NowPlayingView {
        &self.now
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        commands: Arc<Commands>,
        mailbox: Arc<Mailbox>,
        images: Arc<Images<HttpFetch>>,
        runtime: tokio::runtime::Handle,
        initial_volume: f64,
        appearance: AppearanceSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tokens = Tokens::resolve(
            &appearance,
            ytm_app_runtime::appearance::system_reduced_motion(),
        );
        tokens.install(cx);
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search songs, albums, artists"));
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter songs"));
        let organisation_input = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let seek = cx.new(|cx| Slider::new("Seek position", 1., tokens.clone(), cx).waveform());
        let volume = cx.new(|cx| Slider::new("Volume", 1., tokens.clone(), cx).height(40.));
        let settings_volume = cx.new(|cx| Slider::new("Settings volume", 1., tokens.clone(), cx));
        let custom_accent = cx.new(|cx| InputState::new(window, cx).placeholder("#RRGGBB"));
        if appearance.accent.starts_with('#') {
            custom_accent.update(cx, |s, cx| {
                s.set_value(appearance.accent.clone(), window, cx)
            });
        }
        let mut subscriptions = vec![
            cx.subscribe(&organisation_input, |s, input, event, cx| {
                if matches!(event, InputEvent::Change) && s.organisation.dialog.is_some() {
                    s.organisation_action("value", "", input.read(cx).value().as_ref(), cx);
                }
            }),
            cx.subscribe(&custom_accent, |s, _, event, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    s.apply_custom_accent(cx);
                }
            }),
            cx.subscribe(&settings_volume, |s, _, Commit(value), cx| {
                s.send_volume(f64::from(*value), cx)
            }),
            cx.subscribe(&search, |this, input, event, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_search(cx),
                InputEvent::Change => {
                    this.suggestions = None;
                    this.suggestion_selected = None;
                    this.suggestions_dismissed = false;
                    this.send(
                        UiCommand::SearchEdited(input.read(cx).value().to_string()),
                        cx,
                    );
                }
                _ => {}
            }),
            cx.subscribe(&filter_input, |this, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.edit_filter(input.read(cx).value().to_string(), cx);
                }
            }),
            cx.subscribe(&seek, |this, _, Commit(value), cx| {
                this.send(
                    UiCommand::Seek(f64::from(*value) * this.now.duration / 100.),
                    cx,
                )
            }),
            cx.subscribe(&volume, |this, _, Commit(value), cx| {
                this.send_volume(f64::from(*value), cx)
            }),
        ];
        let preamp = cx.new(|cx| {
            Slider::new("Preamp", 0.5, tokens.clone(), cx)
                .range(-12., 6.)
                .vertical()
        });
        subscriptions.push(cx.subscribe(&preamp, |this, _, Commit(v), cx| {
            this.send(
                UiCommand::AudioStudio(ytm_app_runtime::vm::model::studio_model::Command::Preamp(
                    f64::from(*v),
                )),
                cx,
            )
        }));
        let bands: Vec<_> = [
            "31 Hz", "63 Hz", "125 Hz", "250 Hz", "500 Hz", "1 kHz", "2 kHz", "4 kHz", "8 kHz",
            "16 kHz",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let slider = cx.new(|cx| {
                Slider::new(name, 0.5, tokens.clone(), cx)
                    .range(-12., 12.)
                    .vertical()
            });
            subscriptions.push(cx.subscribe(&slider, move |this, _, Commit(v), cx| {
                this.send(
                    UiCommand::AudioStudio(
                        ytm_app_runtime::vm::model::studio_model::Command::Band(i, f64::from(*v)),
                    ),
                    cx,
                )
            }));
            slider
        })
        .collect();
        let (artwork, rx) = Artwork::new(images, runtime);
        cx.spawn(async move |entity, cx| {
            while let Ok(first) = rx.recv().await {
                if entity
                    .update(cx, |this, cx| {
                        // Apply every completion already waiting, so they appear in one frame.
                        let mut applied = false;
                        let mut next = Some(first);
                        while let Some((url, owner, decoded)) = next {
                            applied |= this.artwork.apply(url, owner, decoded);
                            next = rx.try_recv().ok();
                        }
                        if applied {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        subscriptions.push(cx.on_focus_lost(window, |s, w, cx| s.restore_mounted_focus(w, cx)));
        let shortcut_capture_focus = cx.focus_handle();
        // Blur ends capture, so normal dispatch can never stay suspended behind an unfocused panel.
        subscriptions.push(
            cx.on_focus_out(&shortcut_capture_focus, window, |s, _, _, cx| {
                s.cancel_capture(cx);
            }),
        );
        let (main, this) = (window.window_handle(), cx.weak_entity());
        subscriptions.push(cx.intercept_keystrokes(move |event, w, cx| {
            let _ = this.update(cx, |s, cx| {
                s.capture_key(&event.keystroke, w.window_handle() == main, w, cx)
            });
        }));
        let root_focus = cx.focus_handle();
        root_focus.focus(window, cx);
        Self {
            organisation: Default::default(),
            organisation_input,
            organisation_popup: None,
            organisation_opener: None,
            organisation_dirty: false,
            organisation_value_sync: None,
            organisation_filter_sync: None,
            organisation_delete: None,
            organisation_chips_scroll: ScrollHandle::new(),
            library_tools_open: false,
            organisation_chips_focus: None,
            stats: Default::default(),
            smart: Default::default(),
            dj: Default::default(),
            settings: None,
            settings_volume,
            settings_category: 0,
            settings_focus: cx.focus_handle(),
            settings_tabs: (0..9).map(|_| cx.focus_handle().tab_stop(true)).collect(),
            settings_scroll: ScrollHandle::new(),
            settings_category_scroll: ScrollHandle::new(),
            custom_accent,
            cookie_path: cx
                .new(|cx| InputState::new(window, cx).placeholder("Path to a cookies.txt file")),
            settings_error: None,
            shortcuts: Default::default(),
            shortcuts_suspended: false,
            shortcut_capture: Default::default(),
            shortcut_capture_focus,
            shortcut_change_focus: ytm_app_runtime::shortcuts::ALL
                .iter()
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            shortcut_reset_focus: cx.focus_handle().tab_stop(true),
            shortcut_reset_confirm: false,
            studio_sent: 0,
            shortcut_sent: 0,
            processed: 0,
            shortcut_fence: 0,
            capture_seq: 0,
            shortcut_failures: Default::default(),
            hotkeys_unavailable: false,
            preset_delete_focus: cx.focus_handle().tab_stop(true),
            extensions: Default::default(),
            updates: None,
            extension_consent_focus: cx.focus_handle(),
            extension_consent_pending: false,
            mutations: 0,
            search_bounds: Default::default(),
            query_sync: None,
            suggestions: None,
            suggestion_generation: 0,
            suggestion_selected: None,
            suggestion_scroll: ScrollHandle::new(),
            suggestion_bounds: Default::default(),
            suggestions_dismissed: false,
            filter_input,
            filter: Default::default(),
            filter_reset: false,
            filter_bookmark: None,
            filter_transition: false,
            filter_restore: false,
            dialog: None,
            playlist_name: cx
                .new(|cx| InputState::new(window, cx).placeholder("New playlist title")),
            appearance,
            now_open: false,
            expand_focus: cx.focus_handle().tab_stop(true),
            volume_button: cx.focus_handle().tab_stop(true),
            more_button: cx.focus_handle().tab_stop(true),
            playback_options: false,
            options_focus: cx.focus_handle().tab_stop(true),
            now_focus: cx.focus_handle(),
            studio_open: false,
            preset_editor_open: false,
            studio_band_scroll: ScrollHandle::new(),
            studio_focus: cx.focus_handle(),
            row_bounds: Default::default(),
            card_bounds: Default::default(),
            preset_name: cx
                .new(|cx| InputState::new(window, cx).placeholder("Preset name (1–40 characters)")),
            studio: None,
            bands,
            preamp,
            popup: None,
            popup_subscription: None,
            root_focus,
            focus_scopes: Vec::new(),
            focus_restore: None,
            back: false,
            forward: false,
            nav: "home".into(),
            banner: None,
            page: None,
            items: Arc::new(Vec::new()),
            cards: Arc::default(),
            card_focus: cx.focus_handle().tab_stop(true),
            card_selected: 0,

            card_columns: 1,
            pick_columns: 1,
            mix_scroll: Default::default(),
            card_width: tokens.card,
            card_height: AlbumCard::height(&tokens) + 8.,
            card_visible: 0..0,
            title: "Home".into(),
            route_title: "Home".into(),
            status: "Starting…".into(),
            scroll: ListState::new(0, ListAlignment::Top, px(0.)),
            layout: Vec::new(),
            pending_focus: false,
            focus_cards: false,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            history_move: None,
            restore: None,
            pagination: None,
            loading_more: false,
            wanted_artwork: Vec::new(),
            staged: None,
            shelf_prefetch: Vec::new(),
            pinned: Vec::new(),
            liked: Default::default(),
            like_pending: Default::default(),
            menu_target: None,
            commands,
            mailbox,
            search,
            seek,
            volume,
            tokens,
            content_focus: cx.focus_handle().tab_stop(true),
            selected: 0,
            now: NowPlayingView {
                volume: initial_volume,
                ..NowPlayingView::default()
            },
            mini: None,
            main_window: window.window_handle(),
            main_hidden: false,
            mini_revision: 0,
            mini_seek: None,
            mini_position: None,
            startup: None,
            native: std::rc::Rc::new(crate::mini::Win32),
            queue: Arc::default(),
            queue_summary: String::new(),
            queue_generation: 0,
            queue_ids: Vec::new(),
            queue_pending_ids: None,
            queue_move_pending: None,
            queue_open: false,
            queue_focus: cx.focus_handle().tab_stop(true),
            queue_selected: 0,
            queue_scroll: UniformListScrollHandle::new(),
            queue_anchor: None,
            queue_reveal: None,
            queue_bounds: Default::default(),
            artwork,
            toast: String::new(),
            subscriptions,
            failed: None,
            signed_in: false,
            account_blocked: false,
            account_epoch: 0,
            visible: 0..0,
        }
    }
    pub fn send(&mut self, command: UiCommand, cx: &mut Context<Self>) {
        self.try_send(command, cx);
    }
    /// Moving the app's own volume slider also unmutes; `Volume` alone never does. One
    /// command, so the model resolves it against mutes still queued ahead of it.
    fn send_volume(&mut self, percent: f64, cx: &mut Context<Self>) {
        self.send(
            UiCommand::SetVolume {
                level: Some(percent),
                muted: Some(false),
            },
            cx,
        );
    }
    /// Sends, returning whether the queue admitted the command.
    pub fn try_send(&mut self, command: UiCommand, cx: &mut Context<Self>) -> bool {
        if self.failed.is_some() || !self.local_command_valid(&command) {
            return false;
        }
        if matches!(command, UiCommand::Dj(..)) && !self.fence_manual_dj(cx) {
            return false;
        }
        if matches!(command, UiCommand::Seek(_)) {
            tracing::info!("GPUI user seek");
        }
        let fenced = fences::tracks(&command).then(|| command.clone());
        match self.commands.send(command) {
            Ok(seq) => {
                if let Some(command) = fenced {
                    self.fence_sent(&command, seq);
                    cx.notify();
                }
                true
            }
            Err(error) => {
                self.status = error.into();
                cx.notify();
                false
            }
        }
    }
    pub fn account_changed(&mut self, epoch: u64, cx: &mut Context<Self>) {
        self.smart = Default::default();
        self.dj = Default::default();
        self.organisation = Default::default();
        self.library_tools_open = false;
        self.organisation_popup = None;
        self.organisation_opener = None;
        self.organisation_filter_sync = None;
        self.organisation_delete = None;
        self.popup_subscription = None;
        self.organisation_value_sync = None;
        self.stats = Default::default();
        self.settings = None;
        self.signed_in = false;
        self.suggestions = None;
        self.dialog = None;
        self.filter = Default::default();
        self.filter_reset = true;
        self.filter_bookmark = None;
        self.popup = None;
        self.leave_shortcuts(cx);
        self.now_open = false;
        self.studio_open = false;
        self.account_blocked = true;
        self.preset_editor_open = false;
        self.account_epoch = epoch;
        self.mutations = 0;
        self.title = "Home".into();
        self.route_title = "Home".into();
        self.items = Arc::default();
        self.cards = Arc::default();
        self.page = None;
        self.pinned.clear();
        self.liked.clear();
        self.like_pending.clear();
        self.menu_target = None;
        self.history_back.clear();
        self.history_forward.clear();
        self.history_move = None;
        self.restore = None;
        self.layout.clear();
        self.mix_scroll.clear();
        self.scroll.reset(0);
        self.pagination = None;
        self.loading_more = false;
        self.queue = Arc::default();
        self.queue_summary.clear();
        self.queue_ids.clear();
        self.queue_anchor = None;
        self.queue_bounds.borrow_mut().clear();
        self.queue_pending_ids = None;
        self.queue_move_pending = None;
        self.now = without_metadata(self.now.clone());
        self.artwork.clear(cx);
        self.status = "Account changed".into();
        tracing::info!(epoch, "GPUI account view cleared");
        cx.notify();
    }
    pub fn mutations_pending(&mut self, epoch: u64, count: usize, cx: &mut Context<Self>) {
        if epoch < self.account_epoch || self.failed.is_some() {
            return;
        }
        self.mutations = count;
        cx.notify();
    }
    pub fn playback_ready(&mut self, epoch: u64) {
        if epoch == self.account_epoch {
            self.account_blocked = false;
        }
    }
    pub fn transport_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.organisation_popup = None;
        self.organisation.dialog = None;
        // One supported recovery step for the user; the technical cause stays in the log.
        // The mailbox already logs the failure as ERROR with its byte count; keep one ERROR per failure.
        tracing::warn!(%error, "GPUI transport failed permanently");
        self.popup = None;
        self.leave_shortcuts(cx);
        self.dialog = None;
        self.suggestions = None;
        self.mutations = 0;
        self.failed = Some(
            "This window stopped receiving updates. Close and reopen the app to continue.".into(),
        );
        self.now_open = false;
        self.studio_open = false;
        self.loading_more = false;
        // Pending page progress can never complete now; don't suggest waiting.
        self.status.clear();
        cx.notify();
    }
    pub fn apply(&mut self, update: UiUpdate, cx: &mut Context<Self>) {
        match update {
            UiUpdate::Page(mut page) => {
                if self
                    .page
                    .as_ref()
                    .is_some_and(|old| page.generation < old.generation || page.visit < old.visit)
                {
                    return;
                }

                let same_visit = self
                    .page
                    .as_ref()
                    .is_some_and(|old| old.visit == page.visit);
                let filter_projection = self.filter_transition && self.history_move.is_none();
                let period_transition = self.history_move.is_none()
                    && ((page.kind == ytm_app_runtime::vm::model::PageKind::Stats
                        && self.page.as_ref().is_some_and(|p| p.kind == page.kind))
                        || self.organisation.visible);
                if !same_visit {
                    self.leave_shortcuts(cx);
                    let choice = self.dj.choice.take();
                    self.retire_choice(choice, cx);
                    self.dj.reset_controls();
                    let choice = self.smart.choice.take();
                    self.retire_choice(choice, cx);
                    self.smart.reset_inputs();
                    if page.kind != ytm_app_runtime::vm::model::PageKind::SmartEditor {
                        self.smart.editor = None;
                    }
                    self.visit_history(page.visit);
                }
                let same_visit = same_visit || filter_projection;
                let (mut cards, mut rows): (Vec<_>, Vec<_>) =
                    items(&page, self.organisation.active)
                        .into_iter()
                        .partition(|i| i.card);
                for item in cards.iter_mut().chain(rows.iter_mut()) {
                    if let Some(id) = &item.folder {
                        item.thumbnail = self
                            .organisation
                            .artwork
                            .get(id)
                            .and_then(|urls| crate::artwork::folder_key(urls));
                        if page.pinned.contains(id) {
                            item.subtitle = format!("Pinned · {}", item.subtitle);
                        }
                    }
                }
                if same_visit {
                    identity::reconcile(&self.cards, &mut cards);
                    identity::reconcile(&self.items, &mut rows);
                }
                self.card_selected = if same_visit {
                    self.cards
                        .get(self.card_selected)
                        .and_then(|old| identity::selected(old, self.card_selected, &cards))
                        .unwrap_or_else(|| {
                            if self.cards.is_empty() && self.card_selected == 0 {
                                0
                            } else {
                                usize::MAX
                            }
                        })
                } else {
                    0
                };
                self.cards = Arc::new(cards);
                if !same_visit {
                    self.artwork.clear(cx);
                }
                self.title = if page.title.is_empty() {
                    if page.provisional_title.is_empty() {
                        self.route_title.clone()
                    } else {
                        page.provisional_title.clone()
                    }
                } else {
                    page.title.clone()
                };
                if self.failed.is_none() {
                    // After a permanent failure no later page can complete, so its progress text would be stale.
                    self.status.clear();
                }
                tracing::info!(visit=page.visit, generation=page.generation, same_visit, rows=rows.len(), title=%self.title, "GPUI page applied");
                self.selected = if same_visit {
                    self.items
                        .get(self.selected)
                        .and_then(|old| identity::selected(old, self.selected, &rows))
                        .unwrap_or_else(|| {
                            if self.items.is_empty() && self.selected == 0 {
                                0
                            } else {
                                usize::MAX
                            }
                        })
                } else {
                    0
                };
                if rows.get(self.selected).is_some_and(|i| i.target.is_none()) {
                    self.selected = rows.iter().position(|i| i.target.is_some()).unwrap_or(0);
                }
                if self.staged.as_ref().is_some_and(|(v, _)| *v != page.visit) {
                    self.staged = None;
                }
                // Library → Liked is the Liked Music playlist too (LS-R3-005).
                if matches!(
                    page.kind,
                    PageKind::Page | PageKind::Library(LibraryTab::Liked)
                ) && rows.iter().any(|i| i.thumbnail.is_some())
                    && (!same_visit || self.items.iter().all(|i| i.thumbnail.is_none()))
                {
                    self.stage_first_rows(page.visit, cx);
                }
                self.items = Arc::new(rows);
                self.pagination = None;
                self.loading_more = false;
                // A period acknowledgment resets scroll, but keeps the mounted chooser's focus.
                self.pending_focus |= !same_visit && !period_transition;
                if !same_visit && page.kind == ytm_app_runtime::vm::model::PageKind::Settings {
                    self.settings_scroll.set_offset(point(px(0.), px(0.)));
                }
                let restore = !page.rows.is_empty() || page.kind == PageKind::Settings;
                page.liked = self
                    .liked
                    .iter()
                    .filter(|(_, liked)| **liked)
                    .map(|(id, _)| id.clone())
                    .collect();
                self.page = Some(page);
                self.rebuild_layout(same_visit);
                if restore {
                    self.restore_bookmark();
                }
            }
            UiUpdate::Append {
                generation,
                rows,
                liked: _,
            } => {
                if let Some(page) = &mut self.page
                    && page.generation == generation
                {
                    page.rows.extend(rows);
                    tracing::info!(generation, rows = page.rows.len(), "GPUI append applied");
                    let (mut cards, mut rows): (Vec<_>, Vec<_>) =
                        items(page, self.organisation.active)
                            .into_iter()
                            .partition(|i| i.card);
                    identity::reconcile(&self.cards, &mut cards);
                    identity::reconcile(&self.items, &mut rows);
                    self.cards = Arc::new(cards);
                    self.items = Arc::new(rows);
                    self.rebuild_layout(true);
                }
            }
            UiUpdate::Status {
                generation,
                text,
                kind,
            } => {
                if let Some(page) = &mut self.page
                    && page.generation == generation
                {
                    page.status = text;
                    page.status_kind = kind;
                }
            }
            UiUpdate::Pinned(pins) => self.pinned = pins,
            UiUpdate::Nav {
                selected,
                back,
                forward,
            } => {
                self.nav = selected.into();
                self.back = back;
                self.forward = forward;
                self.route_title = if selected == "library" {
                    "Library"
                } else {
                    "Home"
                }
                .into();
            }
            UiUpdate::Toast(text) => {
                self.toast = text.clone().unwrap_or_default();
                self.status = text.unwrap_or_default();
            }
            UiUpdate::Appearance(appearance) => {
                self.appearance = appearance.settings.clone();
                self.tokens = Tokens::resolve(
                    &appearance.settings,
                    ytm_app_runtime::appearance::system_reduced_motion(),
                );
                self.tokens.install(cx);
            }
            // Studio callbacks check the current mirror and `studio_synced` when clicked.
            UiUpdate::AudioStudio(studio) => self.studio = Some(studio),
            UiUpdate::SmartEditor(editor) => self.apply_smart(editor, cx),
            UiUpdate::Dj(view) => self.apply_dj(view, cx),
            UiUpdate::DjPrompt(view) => self.dj.prompt = view,
            UiUpdate::Stats(stats) => {
                self.stats = Arc::new(stats);
                self.scroll.remeasure();
            }
            UiUpdate::RevealHistorySettings | UiUpdate::RevealAudioStudio => {
                self.leave_shortcuts(cx);
                self.settings_category = if matches!(update, UiUpdate::RevealAudioStudio) {
                    3
                } else {
                    6
                };
                self.settings_category_scroll
                    .scroll_to_item(self.settings_category);
                self.settings_scroll.set_offset(point(px(0.), px(0.)));
                self.pending_focus = true;
            }
            UiUpdate::Settings(settings) => {
                self.now.volume = settings.volume;
                self.signed_in = settings.signed_in;
                self.settings = Some(settings);
            }
            UiUpdate::Shortcuts(settings, suspended) => {
                // Settings pushes repeat unchanged shortcuts; only a change retires the frame.
                if settings != self.shortcuts || suspended != self.shortcuts_suspended {
                    self.shortcuts = settings;
                    self.shortcuts_suspended = suspended;
                    self.shortcuts_changed(cx);
                }
            }
            UiUpdate::Extensions(state) => {
                // A re-request of the shown consent (same id and text) does not move focus again.
                let shown = |c: &ytm_extensions::Confirmation| (c.id.clone(), c.text.clone());
                self.extension_consent_pending = state.confirmation.is_some()
                    && (self.extension_consent_pending
                        || state.confirmation.as_ref().map(shown)
                            != self.extensions.confirmation.as_ref().map(shown));
                self.extensions = state;
            }
            UiUpdate::Updates(view) => {
                if view.restarting && !self.updates.as_ref().is_some_and(|u| u.restarting) {
                    // Setup waits for the app mutex; close like the main window's close path.
                    cx.defer(|cx| {
                        for window in cx.windows() {
                            let _ = window.update(cx, |_, window, _| window.remove_window());
                        }
                    });
                }
                self.updates = Some(view);
            }
            UiUpdate::MiniPlayerMode { mini, revision } => {
                let main = cx.entity();
                // Opening renders synchronously; release the main entity borrow first.
                cx.defer(move |cx| crate::mini::set_mode(main, mini, revision, cx));
            }
            UiUpdate::Now(mut now) => {
                now.liked = self.liked.get(&now.video_id).copied().unwrap_or(false);
                // Slint `bind.rs` resyncs the mini position only on a track or position change.
                let playing = |n: &NowPlayingView| n.has_track.then(|| n.video_id.clone());
                if playing(&now) != playing(&self.now) || now.position != self.now.position {
                    self.mini_seek = None;
                }
                self.now = if self.account_blocked {
                    without_metadata(now)
                } else {
                    now
                }
            }
            UiUpdate::Position { position, elapsed } if !self.account_blocked => {
                self.mini_seek = None;
                self.now.position = position;
                self.now.elapsed = elapsed;
                tracing::debug!(position, "GPUI position applied; no seek");
            }
            UiUpdate::Queue { generation, rows }
                if generation >= self.queue_generation && !self.account_blocked =>
            {
                self.apply_queue(generation, rows);
            }
            UiUpdate::QueueOpen(open) => {
                self.queue_open = open;
                if !open {
                    self.popup = None;
                }
            }
            UiUpdate::Banner(banner) => self.banner = banner,
            UiUpdate::Query(query) => self.query_sync = Some(query),
            UiUpdate::Suggestions { generation, view }
                if generation >= self.suggestion_generation =>
            {
                self.suggestion_scroll.set_offset(point(px(0.), px(0.)));
                self.suggestion_bounds.borrow_mut().clear();
                self.suggestion_generation = generation;
                self.suggestion_selected = None;
                self.suggestions = if self.suggestions_dismissed {
                    None
                } else {
                    view
                };
            }
            UiUpdate::Filter(view) => self.filter = view,
            UiUpdate::Organisation(view) => self.apply_organisation(view, cx),
            UiUpdate::OrganisationFilter(text) => self.organisation_filter_sync = Some(text),
            UiUpdate::FilterReset => {
                self.filter_reset = true;
                self.filter_bookmark = None;
                self.filter_transition = false;
                self.filter_restore = false;
            }
            UiUpdate::Dialog(ytm_app_runtime::vm::model::DialogView::Message(text)) => {
                self.status = text;
                self.dialog = Some(ytm_app_runtime::vm::model::DialogView::None);
            }
            UiUpdate::Dialog(dialog) => self.dialog = Some(dialog),

            _ => {} // Other delivered variants belong to subsequent frontend slices.
        }
        cx.notify();
    }
}
impl Drop for View {
    fn drop(&mut self) {
        self.mailbox.close();
    }
}
impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Unoptimized builds give every builder temporary its own stack slot, so this frame
        // only sequences the parts: page renderers never nest under a large layout frame,
        // which overflowed the 1 MiB main-thread stack in debug builds (P11.6d).
        let failed = self.prepare_frame(window, cx);
        if self.now_open {
            let transport = self.expanded_transport(failed, cx);
            let mini = IconButton::element("mini", IconName::Minimize, "Mini player")
                .disabled(failed)
                .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::ToggleMiniPlayer, cx)));
            return div()
                .track_focus(&self.root_focus)
                .size_full()
                .child(self.render_now(transport, mini, window, cx))
                .into_any_element();
        }
        self.retain_lyrics(window, cx);
        self.prepare_browse(window, cx);
        let body = self.render_body(window, cx);
        let header = self.top_bar(failed, window, cx);
        let player = self.now_playing_column(failed, window, cx);
        self.render_root(player, header, body, failed, window, cx)
    }
}
impl View {
    /// Per-frame reconciliation before any element is built; returns whether the transport failed.
    fn prepare_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // An immediate menu can lose focus before its first layout (including UIA Focus).
        if self
            .popup
            .as_ref()
            .is_some_and(|p| p.read(cx).lost_focus(window, cx))
        {
            self.popup = None;
            self.popup_subscription = None;
        }
        if let Some(popup) = &self.popup {
            popup.update(cx, |p, cx| {
                if p.volume.is_some() {
                    p.update_choice(0, if self.now.muted { "Unmute" } else { "Mute" }, cx);
                }
            });
        }
        self.sync_search_actions(window, cx);
        self.sync_organisation(window, cx);
        self.reconcile_focus(window, cx);
        self.enforce_mounted_focus(window, cx);
        self.reconcile_queue_reveal(window, cx);
        self.reconcile_capture(window, cx);
        tracing::debug!(
            position = self.now.position,
            playing = self.now.playing,
            volume = self.now.volume,
            theme = %self.appearance.theme, accent = %self.appearance.accent, density = ?self.appearance.density, text_scale = self.appearance.text_scale, reduced_motion = cx.reduce_motion(),
            "GPUI frame state"
        );
        self.refresh_accent(cx);
        let failed = self.failed.is_some();
        let _ = &self.subscriptions;
        self.seek.update(cx, |s, cx| s.set_disabled(failed, cx));
        let volume_visible = self.now_open
            || now_playing_column::column_width(window) > 0.
            || self
                .popup
                .as_ref()
                .is_some_and(|p| p.read(cx).volume.is_some());
        self.volume
            .update(cx, |s, cx| s.set_disabled(failed || !volume_visible, cx));
        let progress = if self.now.duration > 0. {
            (self.now.position / self.now.duration * 100.) as f32
        } else {
            0.
        };
        self.seek
            .update(cx, |s, cx| s.sync(progress, &self.tokens, cx));
        self.volume
            .update(cx, |s, cx| s.sync(self.now.volume as f32, &self.tokens, cx));
        let note = self.now.muted.then_some("Muted");
        self.volume.update(cx, |s, cx| s.set_note(note, cx));
        failed
    }
    fn expanded_transport(&self, failed: bool, cx: &mut Context<Self>) -> Div {
        let shuffle = self.now.shuffle;
        let repeat = self.now.repeat != Default::default();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                IconButton::element("shuffle", IconName::Shuffle, self.shuffle_label())
                    .toggled(shuffle)
                    .selected(shuffle)
                    .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                    .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::ToggleShuffle, cx))),
            )
            .children(self.playback_buttons(44., failed, cx))
            .child(
                IconButton::element(
                    "repeat",
                    if self.now.repeat == ytm_player::Repeat::One {
                        IconName::Repeat1
                    } else {
                        IconName::Repeat
                    },
                    self.repeat_label(),
                )
                .toggled(repeat)
                .selected(repeat)
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::CycleRepeat, cx))),
            )
    }
    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_1().min_h_0().child(
            div()
                .id("featured")
                .track_focus(&self.card_focus)
                .flex_1()
                .min_w_0()
                .h_full()
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| s.card_key(e, w, cx)))
                .child(
                    div()
                        .id("content")
                        .track_focus(&self.content_focus)
                        .size_full()
                        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                            // Nothing hidden is selectable or operable until the first screen
                            // is revealed (LS-R3-001).
                            if !this.content_focus.is_focused(window) || this.staged.is_some() {
                                return;
                            }
                            if e.keystroke.key == "f10" && e.keystroke.modifiers.shift
                                || e.keystroke.key == "menu"
                            {
                                this.keyboard_page_menu(false, window, cx);
                                cx.stop_propagation();
                                return;
                            }
                            let delta = match e.keystroke.key.as_str() {
                                "up" | "left" => -1,
                                "down" | "right" => 1,
                                _ => 0,
                            };
                            if delta != 0 {
                                this.content_focus.clone().focus(window, cx);
                                if this.is_home()
                                    && this.selected < this.items.len()
                                    && matches!(e.keystroke.key.as_str(), "up" | "down")
                                {
                                    if let Some(next) =
                                        this.home_vertical_neighbor(this.selected, false, delta > 0)
                                    {
                                        this.selected = next;
                                    }
                                    this.reveal_selection(false);
                                    cx.notify();
                                    cx.stop_propagation();
                                    return;
                                }
                                let mut next = if this.selected == usize::MAX {
                                    if delta > 0 {
                                        0
                                    } else {
                                        this.items.len() as isize - 1
                                    }
                                } else {
                                    this.selected as isize + delta
                                };
                                while next >= 0 && (next as usize) < this.items.len() {
                                    if this.items[next as usize].target.is_some() {
                                        this.selected = next as usize;
                                        break;
                                    }
                                    next += delta;
                                }
                                this.reveal_selection(false);
                                cx.notify();
                                cx.stop_propagation();
                            } else if e.keystroke.key == "n" && e.keystroke.modifiers.control {
                                if let Some((row, card)) = this
                                    .items
                                    .get(this.selected)
                                    .filter(|i| !i.unavailable)
                                    .and_then(|i| i.target)
                                {
                                    this.send(
                                        UiCommand::Menu {
                                            generation: this
                                                .page
                                                .as_ref()
                                                .map_or(0, |p| p.generation),
                                            row,
                                            card,
                                            action: "play-next".into(),
                                        },
                                        cx,
                                    );
                                }
                                cx.stop_propagation();
                            } else if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                if let Some((row, card)) = this
                                    .items
                                    .get(this.selected)
                                    .and_then(|i| if i.unavailable { None } else { i.target })
                                {
                                    this.send(
                                        UiCommand::Activate {
                                            generation: this
                                                .page
                                                .as_ref()
                                                .map_or(0, |p| p.generation),
                                            row,
                                            card,
                                        },
                                        cx,
                                    );
                                }
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            list(
                                self.scroll.clone(),
                                cx.processor(|s, i, w, cx| s.render_entry(i, w, cx)),
                            )
                            .size_full(),
                        ),
                ),
        );
        if self
            .page
            .as_ref()
            .is_some_and(|p| p.kind == ytm_app_runtime::vm::model::PageKind::Settings)
        {
            body = div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(self.render_settings(window, cx));
        }
        if let Some(kind) = self.page.as_ref().map(|p| p.kind) {
            use ytm_app_runtime::vm::model::PageKind;
            if matches!(kind, PageKind::SmartEditor | PageKind::SmartDj) {
                let content = if kind == PageKind::SmartEditor {
                    self.render_smart_editor(window, cx)
                } else {
                    self.render_dj(window, cx)
                };
                body = div().flex().flex_1().min_h_0().child(content);
            }
        }
        if self.queue_open {
            body = body.child(self.render_queue(cx));
        }
        body
    }
    fn routed_page(
        &mut self,
        body: Div,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let library = self.is_library();
        let show_tools = !library || self.library_tools_open;
        let inset = now_playing_column::page_inset(window);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .pl(px(inset.0))
            .pr(px(inset.1))
            .pt(px(inset.2))
            .when(library, |d| d.child(self.library_header(cx)))
            .when(
                show_tools
                    && (!self.organisation.visible || self.filter.label != "Filter playlists"),
                |d| d.child(self.filter_controls(cx)),
            )
            .when(
                !library
                    && self.page.as_ref().is_none_or(|p| {
                        !matches!(
                            p.kind,
                            PageKind::Home
                                | PageKind::SmartEditor
                                | ytm_app_runtime::vm::model::PageKind::SmartDj
                                // Settings draws its own heading above the category nav.
                                | ytm_app_runtime::vm::model::PageKind::Settings
                        ) && (p.show_heading || p.title.is_empty())
                    }),
                |d| {
                    d.child(
                        div()
                            .id("page-heading")
                            .role(Role::Heading)
                            .aria_label(self.title.clone())
                            .aria_value(self.title.clone())
                            .px_4()
                            .pb_2()
                            .text_size(px(self.tokens.title))
                            .child(self.title.clone()),
                    )
                },
            )
            .when_some(self.failed.clone(), |d, text| {
                d.child(
                    div().px_4().pb_2().text_color(self.tokens.danger).child(
                        crate::components::live::live(
                            div()
                                .id("transport-error")
                                .test_support()
                                .role(Role::Alert)
                                .aria_label(text.clone())
                                .child(text.clone().test_text(text)),
                            true,
                        ),
                    ),
                )
            })
            .when(self.banner.is_some(), |d| {
                d.child(
                    div()
                        .px_4()
                        .pb_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(self.tokens.caption))
                                .text_color(self.tokens.secondary)
                                .when_some(self.banner.as_ref(), |d, b| {
                                    d.child(
                                        div()
                                            .id("account-notice")
                                            .test_support()
                                            .role(Role::Status)
                                            .aria_label(b.text.clone())
                                            .child(b.text.clone().test_text(b.text.clone())),
                                    )
                                }),
                        )
                        // Slint `Banner` action, except a signed-out Sign in that
                        // would duplicate the account button beside it.
                        .when_some(
                            self.banner
                                .as_ref()
                                .and_then(|b| b.action)
                                .filter(|a| self.signed_in || *a != BannerAction::SignIn),
                            |d, action| {
                                d.child(
                                    Button::element(
                                        "banner-action",
                                        match action {
                                            BannerAction::SignIn => "Sign in",
                                            BannerAction::Retry => "Retry",
                                        },
                                    )
                                    .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| this.send(UiCommand::BannerAction, cx),
                                    )),
                                )
                            },
                        ),
                )
            })
            .when(self.mutations > 0 || !self.status.is_empty(), |d| {
                d.child(self.action_status())
            })
            .child(self.page_controls(cx))
            .when(show_tools, |d| {
                d.child(self.organisation_controls(window, cx))
            })
            .when(self.is_home(), |d| {
                d.children(self.home_resume(cx))
                    .children(self.home_dj_strip(cx))
            })
            .child(body)
    }
    fn render_root(
        &mut self,
        player: AnyElement,
        header: Stateful<Div>,
        body: Div,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("app")
            .track_focus(&self.root_focus)
            .tab_group()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(self.tokens.background)
            .text_color(self.tokens.text)
            .font_family("Segoe UI Variable Text")
            .text_size(px(self.tokens.body))
            .capture_action(
                cx.listener(|s, _: &gpui_kit::component::input::Search, w, cx| {
                    if s.popup.is_none()
                        && !s.shortcuts_suspended
                        && !s.filter.label.is_empty()
                        && s.shortcuts
                            .binding(ytm_app_runtime::shortcuts::Action::Filter)
                            == "Ctrl+F"
                    {
                        s.focus_filter(w, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(
                cx.listener(|this, _: &gpui_kit::component::input::Escape, w, cx| {
                    // Kit dispatches bindings before raw keys; keep preedit owned by the IME.
                    if this
                        .search
                        .update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
                        || this.local_composing(w, cx)
                    {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                // Candidate navigation/cancellation belongs to the input while composing.
                if this
                    .search
                    .update(cx, |s, cx| s.marked_text_range(w, cx).is_some())
                    || this.local_composing(w, cx)
                {
                    return;
                }
                if this.popup.is_some() {
                    return;
                }
                if this.settings_shortcut(e, w, cx) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "tab" => {
                        if e.keystroke.modifiers.shift {
                            w.focus_prev(cx)
                        } else {
                            w.focus_next(cx)
                        };
                        cx.stop_propagation();
                    }
                    "f" if e.keystroke.modifiers.control
                        && !this.filter.label.is_empty()
                        && !this.shortcuts_suspended
                        && this
                            .shortcuts
                            .binding(ytm_app_runtime::shortcuts::Action::Filter)
                            == "Ctrl+F" =>
                    {
                        this.focus_filter(w, cx);
                        cx.stop_propagation();
                    }
                    "l" if e.keystroke.modifiers.control
                        && !this.shortcuts_suspended
                        && this
                            .shortcuts
                            .binding(ytm_app_runtime::shortcuts::Action::Search)
                            == "Ctrl+L" =>
                    {
                        this.search.focus_handle(cx).focus(w, cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        if this.close_playback_options(w, cx) {
                            cx.stop_propagation();
                            return;
                        }
                        if this.cancel_history_confirmation(cx) {
                            cx.stop_propagation();
                            return;
                        }
                        if this.consent_mounted(w) {
                            this.send(UiCommand::Extension(ytm_extensions::Action::Cancel), cx);
                            cx.stop_propagation();
                            return;
                        }
                        this.escape_search(w, cx);
                        if this.queue_open {
                            this.content_focus.clone().focus(w, cx);
                            this.send(UiCommand::ToggleQueue, cx);
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|s, _, _, cx| {
                    if s.back {
                        s.send(UiCommand::Back, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|s, _, _, cx| {
                    if s.forward {
                        s.send(UiCommand::Forward, cx);
                    }
                }),
            )
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(now_playing_column::column_width(window) == 0., |d| {
                        d.flex_col()
                    })
                    .child(player)
                    .child(self.routed_page(body, failed, window, cx)),
            )
            .children(self.popup.clone())
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::Item;
    #[test]
    fn retained_metadata_is_hidden_but_transport_remains_live() {
        let old = super::NowPlayingView {
            has_track: true,
            title: "Old account".into(),
            video_id: "old".into(),
            thumbnail: Some("old artwork".into()),
            playing: true,
            volume: 1.,
            shuffle: true,
            ..Default::default()
        };
        let masked = super::without_metadata(old);
        assert!(masked.playing && masked.shuffle);
        assert_eq!(masked.volume, 1.);
        assert!(!masked.has_track && masked.title.is_empty() && masked.video_id.is_empty());
        assert!(masked.thumbnail.is_none());
    }
    #[gpui_kit::test]
    fn focus_navigation_search_editing_and_activation(cx: &mut gpui_kit::TestAppContext) {
        use super::{Arc, Commands, HttpFetch, Images, Mailbox, UiCommand, View};
        use gpui_kit::Focusable;
        cx.update(gpui_kit::init);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (commands, _) = Commands::new();
        let commands = Arc::new(commands);
        let (mailbox, _) = Mailbox::new();
        let (view, cx) = cx.add_window_view(|w, cx| {
            View::new(
                commands.clone(),
                Arc::new(mailbox),
                Arc::new(Images::new(HttpFetch::new(), None)),
                runtime.handle().clone(),
                1.,
                Default::default(),
                w,
                cx,
            )
        });
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.items = Arc::new(vec![
                    Item {
                        id: "0".into(),
                        label: "First".into(),
                        target: Some((0, None)),
                        ..Default::default()
                    },
                    Item {
                        id: "1".into(),
                        label: "Second".into(),
                        target: Some((1, None)),
                        ..Default::default()
                    },
                ]);
                s.content_focus.focus(w, cx);
            });
        });
        cx.simulate_keystrokes("down enter");
        assert!(matches!(
            commands.pop(),
            Some(UiCommand::Activate { row: 1, .. })
        ));
        cx.simulate_keystrokes("up space");
        assert!(matches!(
            commands.pop(),
            Some(UiCommand::Activate { row: 0, .. })
        ));
        let row_bounds = cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &gpui_kit::ElementId::from("track:0"))
                .expect("painted first track")
                .bounds()
        });
        cx.simulate_click(row_bounds.center(), gpui_kit::Modifiers::default());
        assert!(matches!(
            commands.pop(),
            Some(UiCommand::Activate { row: 0, .. })
        ));
        cx.simulate_keystrokes("down enter");
        assert!(matches!(
            commands.pop(),
            Some(UiCommand::Activate { row: 1, .. })
        ));
        // Tab through the real shell in either direction, including the volume flyout.
        for _ in 0..32 {
            cx.simulate_keystrokes("tab");
            if cx.update(|w, cx| view.read(cx).seek.read(cx).focus.is_focused(w)) {
                break;
            }
        }
        cx.update(|w, cx| assert!(view.read(cx).seek.read(cx).focus.is_focused(w)));
        // Seek → shuffle, previous, play, next, repeat → mute → the inline volume slider.
        for _ in 0..6 {
            cx.simulate_keystrokes("tab");
        }
        cx.update(|w, cx| assert!(view.read(cx).volume_button.is_focused(w)));
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| assert!(view.read(cx).volume.read(cx).focus.is_focused(w)));
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| assert!(view.read(cx).more_button.is_focused(w)));
        cx.simulate_keystrokes("shift-tab shift-tab");
        cx.update(|w, cx| assert!(view.read(cx).volume_button.is_focused(w)));
        for _ in 0..6 {
            cx.simulate_keystrokes("shift-tab");
        }
        cx.update(|w, cx| assert!(view.read(cx).seek.read(cx).focus.is_focused(w)));
        cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));
        cx.update(|w, cx| view.read(cx).search.focus_handle(cx).focus(w, cx));
        cx.simulate_keystrokes("a b c ctrl-a x backspace h i enter");
        assert_eq!(commands.pop(), Some(UiCommand::SearchEdited("hi".into())));
        assert_eq!(
            commands.pop(),
            Some(UiCommand::SearchSubmitted("hi".into()))
        );
        cx.simulate_keystrokes("ctrl-a ctrl-c end ctrl-v");
        cx.update(|_, cx| assert_eq!(view.read(cx).search.read(cx).value().as_ref(), "hihi"));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).search.read(cx).value().is_empty()));
        while commands.pop().is_some() {}
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.cards = Arc::new(
                    (0..1500)
                        .map(|i| Item {
                            id: i.to_string(),
                            label: format!("Album {i}"),
                            card: true,
                            target: Some((0, Some(i))),
                            ..Default::default()
                        })
                        .collect(),
                );
                s.card_focus.focus(w, cx);
            })
        });
        let columns = cx.update(|_, cx| view.read(cx).card_columns);
        cx.simulate_keystrokes("down enter");
        assert!(
            matches!(commands.pop(), Some(UiCommand::Activate { card: Some(i), .. }) if i == columns)
        );
        cx.update(|w, _| {
            let bounds = |index| {
                gpui_kit::base::test_support::find(
                    w,
                    &[],
                    &gpui_kit::ElementId::from(gpui_kit::SharedString::from(format!(
                        "album:{index}"
                    ))),
                )
                .unwrap()
                .bounds()
            };
            assert_eq!(bounds(0usize).top(), bounds(columns - 1).top());
            assert!(bounds(columns).top() > bounds(0usize).top());
        });
        cx.simulate_keystrokes("up right space");
        assert!(matches!(
            commands.pop(),
            Some(UiCommand::Activate { card: Some(1), .. })
        ));
        for _ in 0..32 {
            cx.simulate_keystrokes("shift-tab");
            if cx.update(|w, cx| view.read(cx).search.focus_handle(cx).is_focused(w)) {
                break;
            }
        }
        cx.update(|w, cx| assert!(view.read(cx).search.focus_handle(cx).is_focused(w)));
        for _ in 0..32 {
            cx.simulate_keystrokes("tab");
            if cx.update(|w, cx| view.read(cx).card_focus.is_focused(w)) {
                break;
            }
        }
        cx.update(|w, cx| assert!(view.read(cx).card_focus.is_focused(w)));
        cx.simulate_keystrokes(&format!("{}enter", "down ".repeat(110)));
        assert!(matches!(
            commands.pop(),
            Some(UiCommand::Activate {
                card: Some(i),
                ..
            }) if i == 110 * columns + 1
        ));
        cx.update(|w, cx| {
            let state = view.read(cx);
            assert!(state.card_visible.start >= 100 * columns);
            assert!(
                state.card_visible.len()
                    <= columns
                        * ((f32::from(w.viewport_size().height) / state.card_height).ceil()
                            as usize
                            + 2)
            );
            assert!(
                gpui_kit::base::test_support::find(w, &[], &gpui_kit::ElementId::from("album:0"))
                    .is_none()
            );
            assert!(
                gpui_kit::base::test_support::find(
                    w,
                    &[],
                    &gpui_kit::ElementId::from(gpui_kit::SharedString::from(format!(
                        "album:{}",
                        110 * columns + 1
                    )))
                )
                .is_some()
            );
        });
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                let old = s.tokens.clone();
                let appearance = super::AppearanceSettings {
                    theme: "graphite".into(),
                    ..Default::default()
                };
                s.apply(super::UiUpdate::Appearance((&appearance).into()), cx);
                assert_ne!(s.tokens.surface, old.surface);
                assert_eq!(
                    gpui_kit::component::Theme::global(cx).button_primary,
                    s.tokens.accent
                );
                assert_eq!(
                    gpui_kit::component::Theme::global(cx).button_primary_foreground,
                    s.tokens.on_accent
                );
                assert_eq!(
                    gpui_kit::component::Theme::global(cx).background,
                    s.tokens.background
                );
                use ytm_app_runtime::vm::{
                    model::PageKind,
                    rows::{Row, RowKind},
                };
                let album = |id: usize| Row {
                    kind: RowKind::Album,
                    id: id.to_string(),
                    title: format!("Album {id}"),
                    subtitle: String::new(),
                    duration: String::new(),
                    thumbnail: None,
                    track: None,
                    set_video_id: None,
                    album_id: None,
                    artist_id: None,
                };
                let mut page = super::PageView {
                    generation: 1,
                    visit: 1,
                    update_in_place: false,
                    ready: true,
                    kind: PageKind::Page,
                    title: "Home".into(),
                    provisional_title: String::new(),
                    status: String::new(),
                    status_kind: "",
                    show_heading: true,
                    chips: vec![],
                    chip_index: 0,
                    rows: vec![super::FlatRow::Cards {
                        cards: (0..6).map(album).collect(),
                        section: 0,
                    }],
                    liked: Default::default(),
                    pinned: Default::default(),
                    removable: false,
                    playing: None,
                };
                s.apply(super::UiUpdate::Page(page.clone()), cx);
                s.card_selected = 4;
                s.scroll.scroll_to(gpui_kit::ListOffset {
                    item_ix: 0,
                    offset_in_item: gpui_kit::px(100.),
                });
                page.generation = 2;
                if let super::FlatRow::Cards { cards, .. } = &mut page.rows[0] {
                    cards.insert(0, album(6));
                }
                s.apply(super::UiUpdate::Page(page.clone()), cx);
                assert_eq!(s.card_selected, 5);
                assert!(s.scroll.logical_scroll_top().offset_in_item > gpui_kit::px(0.));
                page.visit = 2;
                page.generation = 3;
                s.apply(super::UiUpdate::Page(page), cx);
                assert_eq!(s.card_selected, 0);
                assert_eq!(
                    s.scroll.logical_scroll_top().offset_in_item,
                    gpui_kit::px(0.)
                );
            })
        });
    }
    #[gpui_kit::test]
    fn ime_preedit_is_not_cleared_by_shell_escape(cx: &mut gpui_kit::TestAppContext) {
        use super::{Arc, Commands, HttpFetch, Images, Mailbox, View};
        use gpui_kit::{EntityInputHandler, Focusable};
        cx.update(gpui_kit::init);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (commands, _) = Commands::new();
        let (mailbox, _) = Mailbox::new();
        let (view, cx) = cx.add_window_view(|w, cx| {
            View::new(
                Arc::new(commands),
                Arc::new(mailbox),
                Arc::new(Images::new(HttpFetch::new(), None)),
                runtime.handle().clone(),
                1.,
                Default::default(),
                w,
                cx,
            )
        });
        cx.update(|w, cx| {
            let search = view.read(cx).search.clone();
            search.focus_handle(cx).focus(w, cx);
            search.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "に", Some(1..1), w, cx)
            });
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert_eq!(view.read(cx).search.read(cx).value().as_ref(), "に"));
        cx.update(|w, cx| {
            view.read(cx)
                .search
                .clone()
                .update(cx, |s, cx| s.replace_text_in_range(Some(0..1), "日", w, cx))
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).search.read(cx).value().as_ref(), "日"));
    }
}

mod now_playing_column;
mod output_meter;
mod queue;
#[cfg(test)]
mod regressions;
mod shortcuts;
mod studio;
mod top_bar;

#[cfg(test)]
mod first_frame_tests {
    use super::{Arc, Commands, HttpFetch, Images, Mailbox, Tokens, View};
    use gpui_kit::{AppContext, TestAppContext, component::Theme};
    use ytm_app_runtime::settings::{AppearanceSettings, Density, Motion};
    #[gpui_kit::test]
    fn persisted_theme_is_installed_before_view_can_render(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let settings = AppearanceSettings {
            theme: "midnight".into(),
            accent: "iris".into(),
            density: Density::Compact,
            text_scale: 120,
            motion: Motion::Reduced,
            ..Default::default()
        };
        let expected = Tokens::resolve(&settings, false);
        cx.add_window_view(|w, cx| {
            let v = cx.new(|cx| {
                let v = View::new(
                    Arc::new(Commands::new().0),
                    Arc::new(Mailbox::new().0),
                    Arc::new(Images::new(HttpFetch::new(), None)),
                    rt.handle().clone(),
                    1.,
                    settings,
                    w,
                    cx,
                );
                assert_eq!(v.tokens, expected);
                assert_eq!(Theme::global(cx).font_size, gpui_kit::px(expected.body));
                assert!(cx.reduce_motion());
                assert_eq!(v.now.volume, 1.);
                v
            });
            gpui_kit::base::Root::new(v, w, cx)
        });
    }
}

#[cfg(test)]
mod audit_p114d;
#[cfg(test)]
mod audit_r2;

#[cfg(test)]
mod audit_r3;

mod fences;
mod focus;
#[cfg(test)]
mod mini_tests;
#[cfg(test)]
mod p115d_tests;
#[cfg(test)]
mod p115e_tests;
#[cfg(test)]
mod p116e_tests;
#[cfg(test)]
mod p117c_tests;
#[cfg(test)]
mod smart_dj_tests;
