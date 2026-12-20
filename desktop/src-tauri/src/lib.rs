mod acp_client;
mod acp_registry;
mod accounts;
mod activity;
mod cancel;
mod codex_client;
mod commands;
mod db;
mod devin_status;
mod discovery;
mod external_client;
mod forward_proxy;
mod http_server;
mod kilo_auth;
mod models;
mod net;
mod pricing;
mod procenv;
mod quota;
mod router;
mod runtime_installer;
mod sysproxy;
mod types;
mod usage_api;
mod updater;

pub mod facade;

pub use updater::{delegate_to_newest_version_if_needed, run_update_helper_if_requested};

use crate::acp_client::LogFn;
use crate::commands::AppState;
use crate::db::AppDb;
use crate::discovery::merge_antigravity_accounts;
use crate::router::BackendRouter;
use std::collections::HashMap;
use std::sync::{Arc, RwLock as StdRwLock};
#[cfg(not(target_os = "windows"))]
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow, WindowEvent};
#[cfg(target_os = "windows")]
use tauri::{WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::MacosLauncher;
use tokio::sync::{Mutex, RwLock};

// WebView2 does not composite per-pixel transparency: the "transparent"
// padding around the popup renders as opaque black. The window is therefore
// sized to the exact popup content and the OS rounds the corners instead.
#[cfg(target_os = "windows")]
const TRAY_WIDTH: f64 = 264.0;
#[cfg(target_os = "windows")]
const TRAY_HEIGHT: f64 = 236.0;

// Last content size reported by the tray webview, in logical pixels. The
// frontend measures synchronously because rAF/ResizeObserver are throttled
// in hidden WebView2 windows; the stored size is applied right before every
// show so the popup never renders with a black strip under the content.
pub(crate) static TRAY_CONTENT_SIZE: std::sync::Mutex<Option<(f64, f64)>> =
    std::sync::Mutex::new(None);

static MAIN_WINDOW_STATE: std::sync::Mutex<Option<crate::db::WindowState>> =
    std::sync::Mutex::new(None);

fn capture_main_window_state(win: &WebviewWindow) {
    let maximized = win.is_maximized().unwrap_or(false);
    let minimized = win.is_minimized().unwrap_or(false);
    let Ok(mut guard) = MAIN_WINDOW_STATE.lock() else {
        return;
    };
    if !maximized && !minimized {
        if let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) {
            if size.width >= 400 && size.height >= 300 {
                *guard = Some(crate::db::WindowState {
                    x: pos.x,
                    y: pos.y,
                    width: size.width,
                    height: size.height,
                    maximized: false,
                });
                return;
            }
        }
    }
    if let Some(prev) = guard.as_mut() {
        prev.maximized = maximized;
    } else if maximized {
        *guard = Some(crate::db::WindowState {
            x: 0,
            y: 0,
            width: 1320,
            height: 860,
            maximized: true,
        });
    }
}

pub(crate) fn persist_main_window_state(win: &WebviewWindow, db: &AppDb) {
    capture_main_window_state(win);
    if let Ok(guard) = MAIN_WINDOW_STATE.lock() {
        if let Some(ws) = guard.as_ref() {
            let _ = db.save_window_state(ws);
        }
    }
}

fn is_position_on_any_monitor(win: &WebviewWindow, x: i32, y: i32, w: u32, h: u32) -> bool {
    let Ok(monitors) = win.available_monitors() else {
        return false;
    };
    let cx = x + (w as i32) / 2;
    let cy = y + (h.min(80) as i32) / 2;
    monitors.into_iter().any(|m| {
        let pos = m.position();
        let sz = m.size();
        cx >= pos.x && cx < pos.x + sz.width as i32 && cy >= pos.y && cy < pos.y + sz.height as i32
    })
}

fn apply_initial_main_window_state(win: &WebviewWindow, db: &AppDb, theme_setting: &str) {
    let is_dark = match theme_setting {
        "dark" => true,
        "light" => false,
        _ => matches!(win.theme(), Ok(tauri::Theme::Dark)),
    };
    let bg = if is_dark {
        tauri::window::Color(0, 0, 0, 255)
    } else {
        tauri::window::Color(250, 250, 250, 255)
    };
    let _ = win.set_background_color(Some(bg));

    if let Some(ws) = db.load_window_state() {
        if let Ok(mut guard) = MAIN_WINDOW_STATE.lock() {
            *guard = Some(ws.clone());
        }
        let w = ws.width.max(980);
        let h = ws.height.max(640);
        let _ = win.set_size(tauri::PhysicalSize::new(w, h));
        if is_position_on_any_monitor(win, ws.x, ws.y, w, h) {
            let _ = win.set_position(PhysicalPosition::new(ws.x, ws.y));
        }
        if ws.maximized {
            let _ = win.maximize();
        }
    }
    let _ = win.show();
}

#[cfg(target_os = "windows")]
fn round_window_corners(win: &WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    let Ok(hwnd) = win.hwnd() else {
        return;
    };
    let preference: u32 = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd.0 as _,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        // A rounded DWM window keeps its 1px frame unless told otherwise, and
        // on the tray popup that frame reads as a stray outline.
        const DWMWA_BORDER_COLOR: u32 = 34;
        const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
        let no_border: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd.0 as _,
            DWMWA_BORDER_COLOR,
            &no_border as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(target_os = "windows")]
fn position_and_show_tray_window(
    app: &AppHandle,
    win: &WebviewWindow,
    click_pos: PhysicalPosition<f64>,
) {
    let scale = win
        .current_monitor()
        .ok()
        .flatten()
        .map(|m| m.scale_factor())
        .unwrap_or(1.0);
    // Apply the newest reported content size before positioning: the webview
    // may have been hidden (and thus unable to resize itself) when the
    // content last changed.
    if let Some((cw, ch)) = TRAY_CONTENT_SIZE.lock().ok().and_then(|g| *g) {
        let _ = win.set_size(tauri::LogicalSize::new(cw, ch));
    }
    // The frontend shrinks the popup to the content size; positioning uses
    // the real physical size, otherwise the popup would float too far from
    // the icon.
    let (win_w, win_h) = win
        .inner_size()
        .map(|s| (s.width as i32, s.height as i32))
        .unwrap_or_else(|_| {
            (
                (TRAY_WIDTH * scale).round() as i32,
                (TRAY_HEIGHT * scale).round() as i32,
            )
        });

    let mut x = click_pos.x.round() as i32 - win_w / 2;
    let mut y = click_pos.y.round() as i32 - win_h - (10.0 * scale).round() as i32;

    if let Ok(monitors) = app.available_monitors() {
        let target_monitor = monitors.into_iter().find(|m| {
            let pos = m.position();
            let sz = m.size();
            let cx = click_pos.x as i32;
            let cy = click_pos.y as i32;
            cx >= pos.x && cx < pos.x + sz.width as i32 && cy >= pos.y && cy < pos.y + sz.height as i32
        });
        if let Some(mon) = target_monitor {
            let wa = mon.work_area();
            let min_x = wa.position.x + 8;
            let max_x = wa.position.x + wa.size.width as i32 - win_w - 8;
            let min_y = wa.position.y + 8;
            let max_y = wa.position.y + wa.size.height as i32 - win_h - 8;
            if y < min_y {
                y = (click_pos.y.round() as i32 + (10.0 * scale).round() as i32).min(max_y);
            }
            x = x.clamp(min_x, max_x.max(min_x));
            y = y.clamp(min_y, max_y.max(min_y));
        }
    }

    let _ = win.set_position(PhysicalPosition::new(x, y));
    let _ = win.show();
    let _ = win.set_focus();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app_handle_slot: Arc<StdRwLock<Option<AppHandle>>> = Arc::new(StdRwLock::new(None));

    tauri::Builder::default()
        // Registered before the other plugins: a second launch (for example the
        // published Update exe, which is just the app binary renamed) focuses
        // the running window and exits instead of starting a twin.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            // A previous run may have exited before restoring WinINET settings.
            // Put the user's original proxy configuration back before anything
            // else, so a dead local proxy never leaves the machine offline.
            sysproxy::restore_quiet(&app.handle().clone());

            // Update leftovers: installer payloads under %TEMP%\ai-proxy-updates
            // cannot delete themselves while running, so the app collects them
            // on the next start. Entries younger than half an hour are left
            // alone in case an update is mid-flight on another instance.
            std::thread::spawn(|| {
                let dir = std::env::temp_dir().join("ai-proxy-updates");
                let cutoff = std::time::SystemTime::now()
                    - std::time::Duration::from_secs(30 * 60);
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let stale = entry
                            .metadata()
                            .and_then(|m| m.modified())
                            .map(|t| t < cutoff)
                            .unwrap_or(false);
                        if stale {
                            let _ = std::fs::remove_dir_all(entry.path());
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                }
            });

            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("ai-proxy-desktop"));
            let db = Arc::new(AppDb::open(&data_dir.join("proxy.db")).expect("open sqlite db"));

            let mut settings = db.load_settings().ok().flatten().unwrap_or_default();
            settings.antigravity_accounts = merge_antigravity_accounts(&settings.antigravity_accounts);
            if settings.api_key.as_deref().map(|k| k.trim().is_empty()).unwrap_or(true) {
                if let Ok(Some(saved_key)) = db.load_persisted_api_key() {
                    settings.api_key = Some(saved_key);
                } else {
                    let raw = format!(
                        "{}{}",
                        uuid::Uuid::new_v4().simple(),
                        uuid::Uuid::new_v4().simple()
                    );
                    settings.api_key = Some(format!("aipx_{}", &raw[..40]));
                }
            }
            let _ = db.save_settings(&settings);

            *app_handle_slot.write().unwrap() = Some(app.handle().clone());

            let db_for_log = db.clone();
            let handle_for_log = app_handle_slot.clone();
            let log_fn: LogFn = Arc::new(move |level, source, message| {
                if let Ok(entry) = db_for_log.insert_app_log(level, source, message) {
                    if let Ok(guard) = handle_for_log.read() {
                        if let Some(h) = guard.as_ref() {
                            let _ = h.emit("app-log", &entry);
                        }
                    }
                }
            });

            let settings_lock = Arc::new(RwLock::new(settings.clone()));
            let router = BackendRouter::new(settings_lock.clone(), log_fn.clone());

            let state = Arc::new(AppState {
                db,
                settings: settings_lock,
                router,
                log: log_fn,
                server_handles: Mutex::new(Vec::new()),
                starting: Mutex::new(false),
                last_error: RwLock::new(None),
                chat_cancels: Mutex::new(HashMap::new()),
                forward_proxy: Mutex::new(crate::forward_proxy::ForwardProxyState::default()),
            });

            app.manage(state.clone());

            if let Some(main_win) = app.get_webview_window("main") {
                apply_initial_main_window_state(&main_win, &state.db, &settings.theme);
            }

            // Local forward proxy for third-party apps starts immediately,
            // regardless of the API gateway: the Windows system proxy may point
            // to it until the user launches the main server.
            {
                let st = state.clone();
                tauri::async_runtime::spawn(async move {
                    crate::forward_proxy::sync_with_settings(&st).await;
                });
            }

            // One-time move of installed CLIs, ACP agents and accounts from
            // the legacy OpenBot directory into %APPDATA%/AI-Proxy.
            {
                let st = state.clone();
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = crate::commands::migrate_legacy_openbot_data(&st, &handle).await {
                        (st.log)("warn", "migration", &format!("Legacy OpenBot data migration failed: {e}"));
                    }
                });
            }

            // Background quota refresh: the UI polls them only while open,
            // and Flex reads snapshots on every routing. Quota windows are
            // hours/days, so ten minutes is plenty, and the load is
            // a few usage endpoint reads, which the UI already polls more often.
            {
                let st = state.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(45)).await;
                    loop {
                        let s = st.settings.read().await.clone();
                        let reports = crate::commands::collect_quota_reports(&s).await;
                        st.router.store_quota_snapshots(&reports).await;
                        tokio::time::sleep(std::time::Duration::from_secs(600)).await;
                    }
                });
            }

            #[cfg(target_os = "windows")]
            let _tray_win = WebviewWindowBuilder::new(
                app,
                "tray",
                WebviewUrl::App("index.html?view=tray".into()),
            )
            .title("AI Proxy")
            .inner_size(TRAY_WIDTH, TRAY_HEIGHT)
            .decorations(false)
            .resizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .shadow(false)
            .visible(false)
            .build()?;

            #[cfg(target_os = "windows")]
            round_window_corners(&_tray_win);

            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?;

            #[cfg(target_os = "windows")]
            {
                let st_tray = state.clone();
                TrayIconBuilder::new()
                    .icon(tray_icon)
                    .tooltip("AI Proxy")
                    .on_tray_icon_event(move |tray, event| {
                        if let TrayIconEvent::Click {
                            button,
                            button_state: MouseButtonState::Up,
                            position,
                            ..
                        } = event
                        {
                            let app_h = tray.app_handle();
                            match button {
                                MouseButton::Left => {
                                    if let Some(t) = app_h.get_webview_window("tray") {
                                        let _ = t.hide();
                                    }
                                    if let Some(w) = app_h.get_webview_window("main") {
                                        let _ = w.unminimize();
                                        let _ = w.show();
                                        let _ = w.set_focus();
                                    }
                                }
                                MouseButton::Right => {
                                    if let Some(t) = app_h.get_webview_window("tray") {
                                        if t.is_visible().unwrap_or(false) {
                                            let _ = t.hide();
                                        } else {
                                            let st = st_tray.clone();
                                            let h = app_h.clone();
                                            tauri::async_runtime::spawn(async move {
                                                let _ = h.emit("proxy-status-updated", &st.runtime_status().await);
                                            });
                                            position_and_show_tray_window(app_h, &t, position);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    })
                    .build(app)?;
            }

            #[cfg(not(target_os = "windows"))]
            {
                let initial_toggle_label = if settings.auto_start_proxy {
                    "Stop proxy"
                } else {
                    "Start proxy"
                };
                let show_item = MenuItem::with_id(app, "show", "Open AI Proxy", true, None::<&str>)?;
                let toggle_item = MenuItem::with_id(app, "toggle", initial_toggle_label, true, None::<&str>)?;
                let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&show_item, &toggle_item, &quit_item])?;

                let state_tray = state.clone();
                let toggle_item_handle = toggle_item.clone();
                TrayIconBuilder::new()
                    .icon(tray_icon)
                    .tooltip("AI Proxy")
                    .menu(&menu)
                    .on_menu_event(move |app_h, event| {
                        let id = event.id().as_ref();
                        if id == "show" {
                            if let Some(w) = app_h.get_webview_window("main") {
                                let _ = w.show();
                                let _ = w.set_focus();
                            }
                        } else if id == "toggle" {
                            let st = state_tray.clone();
                            let h = app_h.clone();
                            let toggle_ref = toggle_item_handle.clone();
                            tauri::async_runtime::spawn(async move {
                                let is_running = !st.server_handles.lock().await.is_empty();
                                if is_running {
                                    st.stop_proxy_internal().await;
                                    let _ = toggle_ref.set_text("Start proxy");
                                } else {
                                    let _ = st.start_proxy_internal(Some(h.clone())).await;
                                    let _ = toggle_ref.set_text("Stop proxy");
                                }
                                let _ = h.emit("proxy-status-updated", &st.runtime_status().await);
                            });
                        } else if id == "quit" {
                            let st = state_tray.clone();
                            let h = app_h.clone();
                            tauri::async_runtime::spawn(async move {
                                st.stop_proxy_internal().await;
                                h.exit(0);
                            });
                        }
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            let app_h = tray.app_handle();
                            if let Some(w) = app_h.get_webview_window("main") {
                                let _ = w.show();
                                let _ = w.set_focus();
                            }
                        }
                    })
                    .build(app)?;
            }

            // Auto-start HTTP proxy if configured
            if settings.auto_start_proxy {
                let st_boot = state.clone();
                let h_boot = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let _ = st_boot.start_proxy_internal(Some(h_boot)).await;
                });
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "tray" {
                match event {
                    WindowEvent::Focused(false) => {
                        let _ = window.hide();
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                    _ => {}
                }
                return;
            }

            if window.label() == "main" {
                match event {
                    WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                        if let Some(win) = window.app_handle().get_webview_window("main") {
                            capture_main_window_state(&win);
                        }
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        let state = window.state::<Arc<AppState>>().inner().clone();
                        if let Some(win) = window.app_handle().get_webview_window("main") {
                            persist_main_window_state(&win, &state.db);
                        }
                        let minimize_to_tray = tauri::async_runtime::block_on(async {
                            state.settings.read().await.minimize_to_tray
                        });
                        if minimize_to_tray {
                            api.prevent_close();
                            let _ = window.hide();
                        } else {
                            tauri::async_runtime::block_on(async {
                                state.stop_proxy_internal().await;
                            });
                            sysproxy::restore_quiet(&window.app_handle().clone());
                        }
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_proxy_status,
            commands::start_proxy,
            commands::stop_proxy,
            commands::restart_proxy,
            commands::warm_up_backends,
            commands::warm_up_backend,
            commands::list_models,
            commands::get_settings,
            commands::save_settings,
            commands::regenerate_api_key,
            commands::write_gateway_config,
            commands::detect_runtimes,
            commands::download_provider_runtime,
            commands::get_acp_registry,
            commands::install_acp_registry_binary,
            commands::get_accounts_and_quotas,
            commands::add_antigravity_account,
            commands::add_provider_account,
            commands::login_provider_account,
            commands::custom_acp_login_start,
            commands::custom_acp_auth_status,
            commands::custom_acp_logout,
            commands::remove_or_logout_account,
            commands::regenerate_machine_ids,
            commands::query_request_logs,
            commands::query_app_logs,
            commands::clear_logs,
            commands::get_usage_summary,
            commands::list_chats,
            commands::create_chat,
            commands::update_chat_meta,
            commands::delete_chat,
            commands::get_chat_messages,
            commands::send_chat_message,
            commands::stop_chat_generation,
            commands::set_autostart,
            commands::get_autostart,
            commands::repair_autostart,
            commands::hide_main_window,
            commands::show_main_window,
            commands::tray_content_size,
            commands::quit_app,
            commands::test_external_provider,
            commands::test_proxy_connection,
            commands::check_app_update,
            commands::download_app_update,
            commands::get_update_download_state,
            commands::install_downloaded_update,
            commands::get_system_proxy_state,
            commands::apply_system_proxy,
            commands::restore_system_proxy,
            commands::get_router_proxy_status,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
