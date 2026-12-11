#![windows_subsystem = "windows"]
extern crate gpui_kit as gpui;
mod artwork;
mod commands;
mod components;
mod exports;
mod guard;
mod mailbox;
mod mini;
mod native;
mod theme;
mod view;
#[cfg(test)]
mod wheel_cancel_tests;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use ytm_app_runtime::{
    services::AppServices,
    settings::Settings,
    single_instance::{self, Instance, PipeName, Timeouts},
    vm::{
        model::{AppModel, UiCommand, UiUpdate},
        ports::{LiveAccount, UiSink},
    },
};

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let message = ytm_core::redact::redact(&error.to_string()).into_owned();
            eprintln!("{message}");
            use windows::{
                Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
                core::{PCWSTR, w},
            };
            let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
            // SAFETY: both strings stay live and NUL-terminated for this modal call.
            unsafe {
                MessageBoxW(
                    None,
                    PCWSTR(text.as_ptr()),
                    w!("Sillon"),
                    MB_OK | MB_ICONERROR,
                );
            }
            std::process::ExitCode::from(2)
        }
    }
}
fn run() -> anyhow::Result<()> {
    let began = Instant::now();
    // Inno Setup's AppMutex (packaging/installer.iss) sees this and will not replace or remove
    // files while the app runs. The handle is never closed, so it lives until the process exits.
    // Reopening the mutex of a running copy succeeds; the profile lock below decides admission.
    // A failure would hide this app from Setup, so it stops startup.
    // SAFETY: a static NUL-terminated name and default security attributes.
    unsafe {
        windows::Win32::System::Threading::CreateMutexW(
            None,
            false,
            windows::core::w!("Local\\YtmRevamped.App"),
        )
    }
    .map_err(|error| {
        anyhow::anyhow!("Could not create the app mutex the installer checks: {error}")
    })?;
    let (options, export_directory) = exports::parse(std::env::args_os().skip(1))?;
    anyhow::ensure!(
        !options.sign_in()?,
        "Sign-in uses the packaged ytm-revamped-sign-in.exe helper"
    );
    let paths = options.paths()?;
    std::fs::create_dir_all(&paths.data_dir)?;
    let pipe = PipeName::for_data_dir(&paths.data_dir)?;
    let mut instance = match single_instance::acquire(
        &paths.data_dir.join("instance.lock"),
        &pipe,
        Timeouts::default(),
    )? {
        Instance::Primary(guard) => guard,
        Instance::AlreadyRunning => return Ok(()),
        Instance::TimedOut => {
            anyhow::bail!("This profile is already running. Close its owner before restarting.")
        }
    };
    let _log = ytm_core::logging::init(&paths.log_dir())?;
    // Disambiguate simultaneous synthetic profiles in Windows media session enumeration.
    let app_id = windows::core::HSTRING::from(format!("YtmRevamped.Gpui.{}", std::process::id()));
    unsafe {
        windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(&app_id)?;
    }
    tracing::info!(app_id=%app_id,"GPUI media session identity");
    let startup = Arc::new(Mutex::new(guard::StartupGuard::create(&paths.data_dir)?));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (mailbox, wake) = mailbox::Mailbox::new();
    let mailbox = Arc::new(mailbox);
    let images = Arc::new(ytm_app_runtime::images::Images::new(
        ytm_app_runtime::images::HttpFetch::new(),
        Some(paths.image_cache_dir()),
    ));
    let maintenance = images.clone();
    runtime.spawn(async move { maintenance.maintain().await });
    let ui_runtime = runtime.handle().clone();
    let (commands, command_wake) = commands::Commands::new();
    let commands = Arc::new(commands);
    let forwarded = commands.clone();
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let sink = mailbox.clone();
    let barrier = mailbox.clone();
    let (presented_tx, presented_rx) = async_channel::bounded(1);
    let (integration_tx, integration_rx) = async_channel::bounded(1);
    let settings_path = paths.config_file();
    let settings = Settings::load(&settings_path);
    let initial_volume = settings.volume;
    let initial_appearance = settings.appearance.clone();
    let mini_position = settings.mini_player.position.clone();
    let (url_tx, url_rx) = async_channel::bounded::<String>(1);
    let worker = runtime.spawn(async move {
        let services = match async {
            AppServices::start_with_export_directory(&paths, ytm_app_runtime::cli::resources()?, ytm_app_runtime::cli::open_db(&paths), &settings, Arc::new(move |url| { let _ = url_tx.try_send(url.to_owned()); }), export_directory).await
        }.await {
            Ok(services) => Arc::new(services),
            Err(error) => { sink.send(UiUpdate::Toast(Some(ytm_core::redact::redact(&error.to_string()).into_owned()))); return; }
        };
        // Local API actions (the control pipe) take the same command path as SMTC.
        let pipe_commands = forwarded.clone();
        services.integrations.connect_actions(Arc::new(move |action| {
            let Some(command) = native::media_command(action) else { return false };
            pipe_commands.send(command).inspect_err(|error| tracing::warn!(error, "local API action dropped")).is_ok()
        }));
        let _ = integration_tx.try_send((services.integrations.clone(), settings.integrations.tray));
        // Setup restarts the app without --profile, so a profile session never runs it.
        let updater = Arc::new(ytm_app_runtime::updates::Updater::start(settings.check_updates, paths.updates_dir(), options.profile.is_none()));
        let account = Arc::new(LiveAccount { services: services.clone(), login_cancel: Default::default(), profile: options.profile,
            login_program: Arc::new(|| Ok(std::env::current_exe()?.with_file_name("ytm-revamped-sign-in.exe"))) });
        let (model, legacy) = AppModel::new(services.browse.clone(), services.clone(), account, sink, settings, Some(settings_path));
        let model = model.with_integrations(services.integrations.clone()).with_extensions(services.extensions.clone()).with_history(services.listening_history.clone()).with_updates(updater).with_smart_tree();
        drop(legacy);
        let (tx, receiver) = tokio::sync::mpsc::channel::<UiCommand>(1);
        let model_task = tokio::spawn(model.with_command_receiver(receiver).run());
        let mut window_shown = false;
        loop { tokio::select! {
            biased;
            _ = &mut stopped => break,
            shown = presented_rx.recv(), if !window_shown => {
                window_shown = true;
                if shown.is_ok() { services.extensions.window_shown(); }
            },
            command = command_wake.recv() => {
                if command.is_err() { break; }
                while let Some((command, seq)) = forwarded.pop_seq() {
                    match &command {
                        UiCommand::Volume(percent) => tracing::info!(percent, "GPUI volume command"),
                        UiCommand::SetVolume { level, muted } => tracing::info!(?level, ?muted, "GPUI volume command"),
                        UiCommand::Seek(seconds) => tracing::info!(seconds, "GPUI seek command"),
                        _ => {},
                    }
                    tracing::debug!(kind=?std::mem::discriminant(&command), "GPUI command forwarded");
                    tokio::select! { biased; _ = &mut stopped => { drop(tx); let _ = model_task.await; services.finish().await; return; }, sent = commands::forward(&tx, command, seq, &barrier) => { if !sent { break; } } }
                }
            },
        } }
        drop(tx);
        if let Err(error) = model_task.await { tracing::error!(%error, "model shutdown failed"); }
        services.finish().await;
    });
    let (activate, activation) = async_channel::bounded(1);
    instance.serve(move || {
        let _ = activate.try_send(());
    })?;
    let ui_mailbox = mailbox.clone();
    let native_commands = commands.clone();
    let exit_guard = startup.clone();
    application().with_assets(assets::AllAssets).run(move |cx| {
        init(cx);
        guard::settle_on_quit(exit_guard, cx);
        Theme::change(ThemeMode::Dark, None, cx);
        theme::Tokens::resolve(&initial_appearance, ytm_app_runtime::appearance::system_reduced_motion()).install(cx);
        tracing::info!(theme=%initial_appearance.theme, accent=%initial_appearance.accent, density=?initial_appearance.density, scale=initial_appearance.text_scale, motion=?initial_appearance.motion, volume=initial_volume, "GPUI appearance installed before window creation");
        let result = open_window(
            WindowOptions {
                // Client-side caption (view/top_bar.rs): GPUI hides the system title bar and
                // answers WM_NCHITTEST from the drawn drag/min/max/close areas.
                titlebar: Some(TitlebarOptions {
                    title: Some("Sillon".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                // Slint `app.slint` min-width/min-height.
                window_min_size: Some(size(px(900.), px(600.))),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let presents = observe_startup(startup, began, presented_tx, window, cx);
                cx.new(|cx| {
                    let mut view = view::View::new(
                        commands,
                        ui_mailbox.clone(),
                        images,
                        ui_runtime,
                        initial_volume,
                        initial_appearance,
                        window,
                        cx,
                    );
                    view.mini_position = mini_position;
                    view.startup = Some(presents);
                    view
                })
            },
        );
        let (handle, view) = match result {
            Ok(value) => value,
            Err(error) => {
                tracing::error!(%error, "GPUI window creation failed; marker retained");
                cx.quit();
                return;
            }
        };
        let browser_view = view.downgrade();
        cx.spawn(async move |cx| {
            while let Ok(url) = url_rx.recv().await {
                if browser_view.update(cx, |v, cx| {
                    if !native::open_auth_url(&url) { v.settings_native_error("Could not open Last.fm authorization in the browser.", cx); }
                }).is_err() { break; }
            }
        }).detach();
        let main_id = handle.window_id();
        let (actions, action_rx) = async_channel::bounded(16);
        let native = std::rc::Rc::new(std::cell::RefCell::new(None::<native::Native>));
        let closing = native.clone();
        cx.on_window_closed(move |cx, _| {
            if !cx.windows().iter().any(|w| w.window_id() == main_id) {
                closing.borrow_mut().take();
                for window in cx.windows() {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
                cx.quit();
            }
        })
        .detach();
        let close_view = view.downgrade();
        let close_native = native.clone();
        let _ = handle.update(cx, |_, window, cx| {
            window.on_window_should_close(cx, move |window, cx| {
                let keep = close_view.upgrade().is_some_and(|v| v.read(cx).native_settings().is_some_and(|s| s.close_to_tray))
                    && close_native.borrow().as_ref().is_some_and(native::Native::has_tray);
                if keep && let Some(hwnd) = native_handle(window) {
                    // A hidden window must not keep shortcut dispatch suspended behind a capture panel.
                    if let Some(v) = close_view.upgrade() { v.update(cx, |v, cx| v.leave_shortcuts(cx)); }
                    unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE); }
                    return false;
                }
                true
            });
        });
        let initial_view = view.clone();
        let native_state = native.clone();
        let media_commands = native_commands.clone();
        cx.spawn(async move |cx| {
            let Ok((integrations, tray_enabled)) = integration_rx.recv().await else {
                return;
            };
            let mut snapshots = integrations.snapshots();
            let mut config = integrations.config();
            let mut policy = ytm_integrations::smtc::SmtcPolicy::default();
            let artwork = integrations.artwork();
            let _ = handle.update(cx, |_, window, cx| {
                let Some(hwnd) = native_handle(window) else {
                    return;
                };
                match native::Native::new(actions, tray_enabled) {
                    Ok(mut n) => {
                        if let Some(s) = initial_view.read(cx).native_settings() && !n.sync_tray(s.tray) {
                            initial_view.update(cx, |v, cx| v.settings_native_error("Could not update the notification-area icon.", cx));
                        }
                        let (settings, suspended) = initial_view.read(cx).native_shortcuts();
                        let failures = n.sync_shortcuts(settings, suspended);
                        initial_view.update(cx, |v, cx| v.shortcut_registration(failures, cx));
                        sync_tray_track(&mut n, initial_view.read(cx));
                        let commands = media_commands;
                        match ytm_integrations::smtc::Smtc::new(hwnd.0 as isize, move |action| {
                            if let Some(command) = native::media_command(action) {
                                if let Err(error) = commands.send(command) {
                                    tracing::warn!(error);
                                } else {
                                    tracing::info!(?action, "GPUI SMTC action accepted");
                                }
                            }
                        }) {
                            Ok(smtc) => {
                                n.smtc = Some(smtc);
                                tracing::info!("GPUI SMTC created for main HWND");
                            }
                            Err(error) => tracing::warn!(%error,"GPUI SMTC unavailable"),
                        }
                        *native_state.borrow_mut() = Some(n);
                    }
                    Err(error) => {
                        tracing::warn!(%error,"GPUI native adapters unavailable");
                        initial_view.update(cx, |v, cx| v.hotkeys_unavailable(cx));
                    }
                }
            });
            loop {
                let snapshot = snapshots.borrow_and_update().clone();
                let config = config.borrow_and_update().clone();
                let now = tokio::time::Instant::now();
                let push = policy.plan(&snapshot, now);
                let projected =
                    ytm_integrations::smtc::SmtcView::from_snapshot(&snapshot, now, &artwork);
                if native_state.borrow().is_none() {
                    break;
                }
                if let Some(n) = native_state.borrow().as_ref()
                    && let Some(smtc) = &n.smtc
                    && let Err(error) = smtc
                        .set_enabled(config.media_controls)
                        .and_then(|_| smtc.apply(&projected, push))
                {
                    tracing::warn!(%error,"GPUI SMTC update failed");
                }
                if snapshots.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        let shortcut_view = view.clone();
        let restore_native = native.clone();
        cx.spawn(async move |cx| {
            while let Ok(action) = action_rx.recv().await {
                native::requeue_missed();
                match action {
                    native::Action::Shortcut(action) => {
                        let _ = handle.update(cx, |_, window, cx| {
                            shortcut_view.update(cx, |v, cx| v.global_shortcut(action, window.is_window_active(), window, cx));
                        });
                    }
                    native::Action::Probe => {
                        let _ = handle.update(cx, |_, window, cx| {
                            shortcut_view.update(cx, |v, cx| if !v.capturing() { v.global_shortcut(ytm_app_runtime::shortcuts::Action::PlayPause, window.is_window_active(), window, cx) });
                        });
                    }
                    native::Action::Reveal => {
                        if let Some(hwnd) = player_hwnd(&shortcut_view, cx) {
                            reveal(hwnd);
                        }
                    }
                    native::Action::Tray(native::TrayAction::ShowOrHide) => {
                        let tray = restore_native.borrow().as_ref().is_some_and(native::Native::has_tray);
                        if let Some(hwnd) = player_hwnd(&shortcut_view, cx) {
                            use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, ShowWindow};
                            // Slint `TrayAction::ShowOrHide`: hide only while a tray icon can bring it back.
                            if tray && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                                cx.update(|cx| shortcut_view.update(cx, |v, cx| v.leave_shortcuts(cx)));
                                unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
                            } else {
                                reveal(hwnd);
                            }
                        }
                    }
                    native::Action::Tray(action) => {
                        let command = match action {
                            native::TrayAction::MiniPlayer => UiCommand::ToggleMiniPlayer,
                            native::TrayAction::TogglePause => UiCommand::TogglePause,
                            native::TrayAction::Next => UiCommand::Next,
                            native::TrayAction::Previous => UiCommand::Previous,
                            native::TrayAction::ShowOrHide => continue,
                        };
                        cx.update(|cx| shortcut_view.update(cx, |v, cx| v.send(command, cx)));
                    }
                    native::Action::TrayRestore => {
                        let lost = restore_native.borrow_mut().as_mut().is_some_and(|n| !n.restore_tray());
                        // Slint `set_tray_active(false)`: losing the tray never strands a hidden window.
                        if lost && let Some(hwnd) = player_hwnd(&shortcut_view, cx) {
                            reveal(hwnd);
                        }
                    }
                    native::Action::SystemMotion => {
                        cx.update(|cx| shortcut_view.update(cx, |v, cx| v.system_motion_changed(cx)));
                    }
                    native::Action::Quit => {
                        // Drop the integration window before the App borrow below: after the
                        // tray menu it is foreground, and destroying it activates the visible
                        // main window synchronously, whose input would find the App borrowed.
                        drop(restore_native.borrow_mut().take());
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                        break;
                    }
                }
            }
        })
        .detach();
        let activation_view = view.clone();
        let view = view.downgrade();
        cx.spawn(async move |cx| {
            while wake.recv().await.is_ok() {
                let updates = ui_mailbox.drain();
                if view
                    .update(cx, |view, cx| {
                        for update in updates {
                            match update {
                                mailbox::Delivery::SettingsSaved(
                                    normalization,
                                    device,
                                    shuffle,
                                    error,
                                ) => {
                                    view.settings_saved(normalization, device, shuffle, error, cx);
                                }
                                mailbox::Delivery::QueueIdentity(epoch, generation, entries) => {
                                    view.queue_identity(epoch, generation, entries)
                                }
                                mailbox::Delivery::LikeKnown(epoch, id, liked) => {
                                    view.like_known(epoch, &id, liked, cx)
                                }
                                mailbox::Delivery::LikesReset(epoch) => view.likes_reset(epoch, cx),
                                mailbox::Delivery::LikePending(epoch, id, pending) => {
                                    view.like_pending(epoch, &id, pending, cx)
                                }
                                mailbox::Delivery::Navigation(visit, movement) => {
                                    view.navigation(visit, movement)
                                }
                                mailbox::Delivery::Mutations(epoch, count) => {
                                    view.mutations_pending(epoch, count, cx);
                                }
                                mailbox::Delivery::Pagination(generation, loading) => {
                                    view.pagination_progress(generation, loading, cx)
                                }
                                mailbox::Delivery::Update(update) => {
                                    if let UiUpdate::Settings(s) = update.as_ref()
                                        && let Some(n) = native.borrow_mut().as_mut() {
                                        if !n.sync_tray(s.tray) { view.settings_native_error("Could not update the notification-area icon.", cx); }
                                        if let Some(smtc) = &n.smtc && smtc.set_enabled(s.media_controls).is_err() { view.settings_native_error("Could not update Windows media controls.", cx); }
                                    }
                                    if let UiUpdate::Shortcuts(settings, suspended) = update.as_ref()
                                        && let Some(n) = native.borrow_mut().as_mut() {
                                        let failures = n.sync_shortcuts(settings, *suspended);
                                        view.shortcut_registration(failures, cx);
                                    }
                                    view.apply(*update, cx)
                                },
                                mailbox::Delivery::PlaybackReady(epoch) => {
                                    view.playback_ready(epoch)
                                }
                                mailbox::Delivery::Processed(seq) => view.processed(seq),
                                mailbox::Delivery::Account(epoch) => {
                                    view.account_changed(epoch, cx)
                                }
                            }
                        }
                        if let Some(n) = native.borrow_mut().as_mut() {
                            sync_tray_track(n, view);
                        }
                        if let Some(error) = ui_mailbox.failure() {
                            view.transport_error(error, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            while activation.recv().await.is_ok() {
                let Some(hwnd) = player_hwnd(&activation_view, cx) else {
                    break;
                };
                // Foreground changes dispatch input synchronously; release GPUI's App borrow first.
                reveal(hwnd);
            }
        })
        .detach();
    });
    mailbox.close();
    instance.stop_serving();
    let _ = stop.send(());
    runtime.block_on(worker)?;
    runtime.shutdown_timeout(Duration::from_secs(2));
    drop(_log);
    drop(instance);
    Ok(())
}
/// Slint `bind.rs` feeds the tray the shown track (masked while the account is blocked).
fn sync_tray_track(native: &mut native::Native, view: &view::View) {
    let now = view.now();
    native.now_playing(now.has_track.then_some(now.title.as_str()), now.playing);
}
fn observe_startup(
    startup: Arc<Mutex<guard::StartupGuard>>,
    began: Instant,
    presented: async_channel::Sender<()>,
    window: &mut Window,
    cx: &mut App,
) -> guard::Presents {
    tracing::info!(gpu=?window.gpu_specs(), "actual GPUI adapter");
    let (signal, first) = async_channel::bounded(1);
    let presents = guard::Presents {
        guard: startup.clone(),
        first: signal,
    };
    let observed = presents.clone();
    let first_logged = std::cell::Cell::new(false);
    window.on_present(move |outcome| {
        tracing::debug!(?outcome, "present outcome");
        observed.observe(&outcome);
        if outcome == PresentOutcome::Presented && !first_logged.replace(true) {
            let _ = presented.try_send(());
            tracing::info!(
                ms = began.elapsed().as_secs_f64() * 1000.,
                "GPUI first Presented"
            );
        }
    });
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        if first.recv().await.is_err() {
            return;
        }
        let mut wait = guard::CLEAR_DELAY;
        loop {
            cx.background_executor().timer(wait).await;
            if handle.update(cx, |_, _, _| ()).is_err() {
                return;
            }
            let result = startup.lock().unwrap().clear_if_ready(Instant::now());
            match result {
                Ok(guard::Clear::Cleared) => {
                    tracing::info!("GPU startup marker cleared after Presented")
                }
                Ok(guard::Clear::Failed) => {
                    tracing::warn!("GPU startup failure latched; marker retained")
                }
                Ok(guard::Clear::NotYet(rest)) => {
                    wait = rest;
                    continue;
                }
                Err(error) => tracing::error!(%error, "could not clear GPU startup marker"),
            }
            return;
        }
    })
    .detach();
    presents
}

// GPUI 0.3.11 activate_window synthesizes Alt input; use native APIs only.
fn native_handle(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(handle) = handle.as_raw()
    {
        Some(windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut _))
    } else {
        None
    }
}
/// The visible player window's handle: mini while mini mode hides the main window.
fn player_hwnd(
    view: &Entity<view::View>,
    cx: &mut AsyncApp,
) -> Option<windows::Win32::Foundation::HWND> {
    let target = cx.update(|cx| mini::current(view, cx));
    target
        .update(cx, |_, window, _| native_handle(window))
        .ok()
        .flatten()
}
fn reveal(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };
    // SAFETY: obtained from our live window on this UI thread, with no intervening await.
    unsafe {
        let mode = if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(hwnd, mode);
        let _ = SetForegroundWindow(hwnd);
    }
}
