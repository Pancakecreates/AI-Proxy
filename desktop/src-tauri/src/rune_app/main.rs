//! AI Proxy — Rune desktop UI preview.
//!
//! Reuses the same SQLite database, proxy backend, updater and settings as the
//! Tauri build. The Windows self-update helper is dispatched before Rune starts
//! so updating from 0.12.0 into this prerelease binary works unchanged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

mod accounts;
mod chat;
mod common;
mod gateways;
mod i18n;
mod icons;
mod logs;
mod models;
mod pages;
mod settings;
mod state;
mod theme;
mod tray_popup;
mod usage;

use std::sync::{Arc, Mutex};

use ai_proxy_desktop_lib::facade::Facade;
use rune::tray::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use rune::{App, AppSpec, Key, SharedWindowSpec, WindowOptions};

use state::{LogsTab, State, Tab};

const APP_ID: &str = "com.pancakecreates.aiproxy";

const SCENES: &[(&str, fn(&mut State))] = &[
    ("default", |_| {}),
    ("overview", |s| s.tab = Tab::Overview),
    ("models", |s| s.tab = Tab::Models),
    ("logs", |s| {
        s.tab = Tab::Logs;
        s.logs_tab = LogsTab::Requests;
    }),
    ("settings", |s| s.tab = Tab::Settings),
    ("demo-overview", |s| {
        state::apply_demo(s);
        s.tab = Tab::Overview;
    }),
    ("demo-models", |s| {
        state::apply_demo(s);
        s.tab = Tab::Models;
    }),
    ("demo-logs", |s| {
        state::apply_demo(s);
        s.tab = Tab::Logs;
        s.logs_tab = LogsTab::Requests;
    }),
    ("demo-logs-app", |s| {
        state::apply_demo(s);
        s.tab = Tab::Logs;
        s.logs_tab = LogsTab::App;
    }),
    ("demo-settings", |s| {
        state::apply_demo(s);
        s.tab = Tab::Settings;
    }),
    ("demo-settings-off", |s| {
        state::apply_demo(s);
        s.draft.receive_beta_updates = false;
        s.tab = Tab::Settings;
    }),
    ("demo-settings-select", |s| {
        state::apply_demo(s);
        s.tab = Tab::Settings;
        s.open_select = Some("auto-title-select".to_string());
    }),
    ("demo-chat-select", |s| {
        state::apply_demo(s);
        s.tab = Tab::Chat;
        s.open_select = Some("chat-effort-select".to_string());
    }),
    ("demo-chat-attach", |s| {
        state::apply_demo(s);
        s.tab = Tab::Chat;
        s.open_select = Some("chat-attach-menu".to_string());
    }),
    ("demo-settings-light", |s| {
        state::apply_demo(s);
        s.settings.theme = "light".to_string();
        s.draft.theme = "light".to_string();
        s.settings.accent = "cobalt".to_string();
        s.draft.accent = "cobalt".to_string();
        s.tab = Tab::Settings;
    }),
    ("demo-overview-light", |s| {
        state::apply_demo(s);
        s.settings.theme = "light".to_string();
        s.draft.theme = "light".to_string();
        s.tab = Tab::Overview;
    }),
    ("demo-chat", |s| {
        state::apply_demo(s);
        s.tab = Tab::Chat;
    }),
    ("demo-accounts", |s| {
        state::apply_demo(s);
        s.tab = Tab::Accounts;
    }),
    ("demo-usage", |s| {
        state::apply_demo(s);
        s.tab = Tab::Usage;
    }),
    ("demo-overview-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Overview;
    }),
    ("demo-settings-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Settings;
    }),
    ("demo-models-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Models;
    }),
    ("demo-chat-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Chat;
    }),
    ("demo-accounts-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Accounts;
    }),
    ("demo-logs-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Logs;
        s.logs_tab = LogsTab::Requests;
    }),
    ("demo-usage-en", |s| {
        state::apply_demo(s);
        s.settings.language = "en".to_string();
        s.draft.language = "en".to_string();
        s.tab = Tab::Usage;
    }),
];

fn initial_state() -> State {
    let headless = rune::is_headless();
    let auto_start = !headless
        && std::env::var("AI_PROXY_NO_AUTOSTART")
            .map(|v| v != "1")
            .unwrap_or(true);
    match Facade::open_with_auto_start(auto_start) {
        Ok(facade) => State::new(Some(facade), None, headless),
        Err(err) => State::new(None, Some(err), headless),
    }
}

fn tray_icon() -> TrayIcon {
    TrayIcon::from_png(include_bytes!("../../icons/32x32.png"))
        .unwrap_or_else(|_| TrayIcon::rgba(16, 16, vec![255; 16 * 16 * 4]))
}

fn fallback_tray_menu() -> Vec<TrayItem> {
    vec![
        TrayItem::action("open", "Открыть AI Proxy"),
        TrayItem::Separator,
        TrayItem::action("toggle-proxy", "Запустить/остановить прокси"),
        TrayItem::action("restart-proxy", "Перезапустить прокси"),
        TrayItem::Separator,
        TrayItem::action("quit", "Выход"),
    ]
}

fn tray_uses_custom_popup() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}

fn popup_focus_changed(s: &mut State, focused: bool, tx: &mut rune::Tx) {
    if !focused && s.tray_popup.open && tx.window_key() == Some("tray-popup") {
        state::close_tray_popup(s, tx);
    }
}

fn popup_key(s: &mut State, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    if ev.key == Key::Escape && s.tray_popup.open && tx.window_key() == Some("tray-popup") {
        state::close_tray_popup(s, tx);
        true
    } else {
        false
    }
}

#[cfg(target_os = "windows")]
static MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn apply_chrome_to_hwnd(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;

    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    let corner = DWMWCP_ROUND;
    let no_border = DWMWA_COLOR_NONE;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const no_border).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn apply_window_chrome(window: &rune::WindowHandle) {
    use rune::raw_window_handle::RawWindowHandle;

    let _ = window.with_raw_handle(|raw| {
        let RawWindowHandle::Win32(win32) = raw.as_raw() else {
            return;
        };
        let handle = win32.hwnd.get();
        MAIN_HWND.store(handle as isize, std::sync::atomic::Ordering::Relaxed);
        let hwnd = handle as windows_sys::Win32::Foundation::HWND;
        apply_chrome_to_hwnd(hwnd);
        // Rune/winit applies window styles and reparents the HWND right after creation,
        // which resets DWM attributes; re-apply while the window settles after launch.
        std::thread::spawn(move || {
            for delay_ms in [60u64, 200, 500, 1200, 2500] {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let raw = MAIN_HWND.load(std::sync::atomic::Ordering::Relaxed);
                if raw == 0 {
                    return;
                }
                apply_chrome_to_hwnd(raw as windows_sys::Win32::Foundation::HWND);
            }
        });
    });
}

/// Re-applies the DWM corner/border attributes; called from periodic refreshes so a
/// style change after startup never leaves the window with sharp corners.
pub(crate) fn reapply_window_chrome() {
    #[cfg(target_os = "windows")]
    {
        let raw = MAIN_HWND.load(std::sync::atomic::Ordering::Relaxed);
        if raw != 0 {
            apply_chrome_to_hwnd(raw as windows_sys::Win32::Foundation::HWND);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_window_chrome(_window: &rune::WindowHandle) {}

#[cfg(not(target_os = "windows"))]
pub(crate) fn reapply_window_chrome() {}

fn main() {
    if let Some(code) = ai_proxy_desktop_lib::run_update_helper_if_requested() {
        std::process::exit(code);
    }
    if ai_proxy_desktop_lib::delegate_to_newest_version_if_needed() {
        return;
    }

    let headless = rune::is_headless();
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    let instance_id = std::env::var("AI_PROXY_INSTANCE_ID")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| APP_ID.to_string());

    if !headless {
        let _ = rune::set_app_icon(include_bytes!("../../icons/icon.png").to_vec());
        rune::set_app_id(instance_id.clone());
        if !rune::single_instance(instance_id.as_str()) {
            return;
        }
    }

    let mut spec = AppSpec::<State> {
        scenes: SCENES,
        min_size: Some((920.0, 620.0)),
        ..AppSpec::new("AI Proxy", (1280.0, 820.0), initial_state, pages::view)
    };
    spec.setup = Some(state::setup);
    spec.poll = Some(state::poll);

    let mut app = App::new(spec)
        .keep_running()
        .window_options(rune::WindowOptions::default().borderless(true))
        .on_close_request(state::on_close_request)
        .on_quit(state::on_quit);

    let popup_handle = app.shared_window(
        SharedWindowSpec::new(
            "tray-popup",
            "AI Proxy",
            (tray_popup::POPUP_WIDTH, tray_popup::POPUP_HEIGHT),
            tray_popup::view,
        )
        .options(
            WindowOptions::default()
                .visible(false)
                .borderless(true)
                .transparent(true)
                .resizable(false)
                .always_on_top(true)
                .min_size((0.0, 0.0))
                .windows(|w| w.tool_window(true).skip_taskbar(true)),
        )
        .keep_running()
        .on_focus(popup_focus_changed)
        .on_key(popup_key),
    );

    let handle = app.handle();
    let init_handle = handle.clone();
    let init_popup = popup_handle.clone();
    let ready_handle = handle.clone();
    let periodic_handle = handle.clone();

    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    if !headless {
        let tray_app = handle.clone();
        let tray_slot_cb = tray_slot.clone();
        let popup_cb = popup_handle.clone();
        let custom_popup = tray_uses_custom_popup();
        let mut tray_spec = TraySpec::new(instance_id.as_str(), "AI Proxy", tray_icon())
            .tooltip("AI Proxy — локальный шлюз");
        if !custom_popup {
            tray_spec = tray_spec.menu(fallback_tray_menu());
        }
        if let Ok(tray) = Tray::new(tray_spec, move |event| match event {
            TrayEvent::Activate { token } => {
                if let Some(t) = token {
                    tray_app.activate(t);
                } else {
                    tray_app.open();
                }
            }
            TrayEvent::MenuOpened if custom_popup => {
                let rect = tray_slot_cb
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .and_then(|tray| tray.rect());
                let popup = popup_cb.clone();
                tray_app.update(move |s, tx| {
                    state::open_tray_popup(s, &popup, rect);
                    tx.instant();
                });
            }
            TrayEvent::Menu(id) => match id.as_str() {
                "open" => tray_app.open(),
                "toggle-proxy" => tray_app.update(|s, _tx| state::toggle_proxy(s)),
                "restart-proxy" => tray_app.update(|s, _tx| state::restart_proxy(s)),
                "quit" => tray_app.update(|s, tx| state::quit_gracefully(s, tx)),
                _ => {}
            },
            _ => {}
        }) {
            *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray);
        }
    }

    app.init(move || {
        let mut state = initial_state();
        state.main_handle = Some(init_handle.clone());
        state.popup_handle = Some(init_popup.clone());
        state
    })
    .on_ready(move |window| {
        apply_window_chrome(window);
        let ready_handle = ready_handle.clone();
        let periodic_handle = periodic_handle.clone();
        ready_handle.update(move |s, tx| {
            tx.instant();
            if !s.headless {
                state::refresh_all(s);
                state::start_periodic_refresh(periodic_handle);
                if start_minimized {
                    tx.minimize();
                }
            }
        });
    })
    .run();
    let taken = tray_slot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    drop(taken);
    drop(popup_handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(rt: &mut rune::Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing control {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    }

    fn runtime(state: State, size: (f32, f32)) -> rune::Runtime<State> {
        let mut rt = rune::Runtime::new(
            state,
            pages::view,
            size,
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    }

    #[test]
    fn settings_beta_toggle_is_saved_into_live_settings() {
        let mut state = State::new(None, None, true);
        state.tab = Tab::Settings;
        let mut rt = runtime(state, (1180.0, 1500.0));
        assert!(!rt.state.draft.receive_beta_updates);

        click(&mut rt, "beta-toggle");
        assert!(rt.state.draft.receive_beta_updates);

        click(&mut rt, "settings-save");
        assert!(rt.state.settings.receive_beta_updates);
        assert_eq!(
            rt.state.settings_message.as_ref().map(|(ok, _)| *ok),
            Some(true)
        );
    }

    #[test]
    fn navigation_and_appearance_segments_update_state() {
        let mut rt = runtime(State::new(None, None, true), (1180.0, 1500.0));
        click(&mut rt, "settings-nav");
        assert_eq!(rt.state.tab, Tab::Settings);

        click(&mut rt, "theme-select");
        click(&mut rt, "theme-select-menu-light");
        assert_eq!(rt.state.draft.theme, "light");
        click(&mut rt, "accent-select");
        click(&mut rt, "accent-select-menu-cobalt");
        assert_eq!(rt.state.draft.accent, "cobalt");
        click(&mut rt, "models-nav");
        assert_eq!(rt.state.tab, Tab::Models);
    }

    #[test]
    fn logs_segment_switches_between_requests_and_application() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Logs;
        state.logs_tab = LogsTab::Requests;
        let mut rt = runtime(state, (1180.0, 900.0));
        assert!(rt.find("request-1").is_some());

        click(&mut rt, "logs-tabs-app");
        assert_eq!(rt.state.logs_tab, LogsTab::App);
        assert!(rt.find("app-log-1").is_some());
    }

    #[test]
    fn overview_exposes_gateway_configs_and_sidebar_copy_links() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Overview;
        let mut rt = runtime(state, (1180.0, 2400.0));
        assert!(rt.find("gw-main-token").is_some());
        let (x, y) = rt.find("gw-main-token").unwrap();
        rt.pointer_move(x, y);
        assert_eq!(rt.cursor(), rune::Cursor::Pointer);
        assert!(rt.find("titlebar-restart-proxy").is_some());
        assert!(rt.find("backends-accounts").is_some());
        assert!(rt.find("gw-claude-url").is_some());
        assert!(rt.find("gw-openai-url").is_some());
        assert!(rt.find("gw-regenerate-token").is_some());
        assert!(rt.find("gw-claude-create").is_some());
        assert!(rt.find("gw-codex-create").is_some());
        assert!(rt.find("gw-opencode-create").is_some());
        assert!(rt.find("sidebar-copy-anthropic").is_some());
        assert!(rt.find("sidebar-copy-openai").is_some());
    }

    #[test]
    fn logs_request_list_virtualizes_offscreen_rows() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Logs;
        state.logs_tab = LogsTab::Requests;
        let template = state.request_logs[0].clone();
        state.request_logs = (0..300)
            .map(|i| {
                let mut row = template.clone();
                row.id = i + 1;
                row
            })
            .collect();
        let rt = runtime(state, (1180.0, 900.0));
        assert!(rt.find("request-1").is_some());
        assert!(rt.find("request-300").is_none());
    }

    #[test]
    fn overview_async_content_does_not_shift_unkeyed_interactive_siblings() {
        let mut state = State::new(None, None, true);
        state.tab = Tab::Overview;
        let mut rt = runtime(state, (1180.0, 2400.0));
        rt.enable_key_warnings();
        rt.update(|s, _| state::apply_demo(s));
        rt.frame(0.0);
        let warnings = rt.key_warnings().unwrap_or(&[]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    fn type_into(rt: &mut rune::Runtime<State>, key: &str, value: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing control {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.paste(value);
        rt.frame(0.0);
    }

    #[test]
    fn models_search_accepts_typing_and_filters_immediately() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Models;
        let mut rt = runtime(state, (1180.0, 900.0));
        assert!(rt.find("model-codex/gpt-5.2-codex").is_some());

        type_into(&mut rt, "models-search", "claude");
        assert_eq!(rt.state.model_search.text, "claude");
        assert!(rt.find("model-opencode/claude-sonnet-4-5").is_some());
        assert!(rt.find("model-codex/gpt-5.2-codex").is_none());
    }

    #[test]
    fn logs_search_accepts_typing_and_filters_rows() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Logs;
        state.logs_tab = LogsTab::Requests;
        let mut rt = runtime(state, (1180.0, 900.0));
        assert!(rt.find("request-1").is_some());

        type_into(&mut rt, "logs-search", "grok");
        assert_eq!(rt.state.log_search.text, "grok");
        assert!(rt.find("request-5").is_some());
        assert!(rt.find("request-1").is_none());
    }

    #[test]
    fn destructive_actions_require_a_second_click() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Overview;
        let mut rt = runtime(state, (1180.0, 2400.0));
        assert!(!rt.state.confirm_regenerate_key);
        click(&mut rt, "gw-regenerate-token");
        assert!(rt.state.confirm_regenerate_key);
        click(&mut rt, "gw-regenerate-token");
        assert!(!rt.state.confirm_regenerate_key);
    }

    #[test]
    fn close_button_honors_minimize_to_tray_setting() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.settings.minimize_to_tray = true;
        let mut rt = runtime(state, (1180.0, 2400.0));
        click(&mut rt, "win-close");
        assert_eq!(rt.shell_request, Some(rune::Shell::Close));
        assert!(!rt.state.shutting_down);

        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.settings.minimize_to_tray = false;
        let mut rt = runtime(state, (1180.0, 2400.0));
        click(&mut rt, "win-close");
        assert_eq!(rt.shell_request, Some(rune::Shell::Quit));
        assert!(rt.state.shutting_down);
    }

    #[test]
    fn tray_popup_renders_required_controls_and_quit_is_graceful() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        let mut rt = rune::Runtime::new(
            state,
            tray_popup::view,
            (tray_popup::POPUP_WIDTH, tray_popup::POPUP_HEIGHT),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        for key in [
            "tray-open-window",
            "tray-check-updates",
            "tray-install-update",
            "tray-proxy-toggle",
            "tray-restart-proxy",
            "tray-quit",
        ] {
            assert!(rt.find(key).is_some(), "missing tray control {key}");
        }
        click(&mut rt, "tray-quit");
        assert_eq!(rt.shell_request, Some(rune::Shell::Quit));
        assert!(rt.state.shutting_down);
        assert!(!rt.state.tray_popup.open);
    }

    #[test]
    fn tray_icon_decodes_canonical_png() {
        let icon = tray_icon();
        assert!(TrayIcon::from_png(include_bytes!("../../icons/32x32.png")).is_ok());
        let _ = icon;
    }

    #[test]
    fn all_pages_render_at_supported_sizes_in_dark_and_light() {
        for theme in ["dark", "light"] {
            for size in [(1440.0, 900.0), (920.0, 620.0)] {
                for tab in [
                    Tab::Overview,
                    Tab::Chat,
                    Tab::Models,
                    Tab::Accounts,
                    Tab::Usage,
                    Tab::Logs,
                    Tab::Settings,
                ] {
                    let mut state = State::new(None, None, true);
                    state::apply_demo(&mut state);
                    state.settings.theme = theme.to_string();
                    state.draft.theme = theme.to_string();
                    state.tab = tab;
                    state.logs_tab = LogsTab::Requests;
                    let rt = runtime(state, size);
                    assert!(rt.find("sidebar").is_some(), "missing sidebar for {tab:?}");
                    let key = match tab {
                        Tab::Overview => "gw-main-token",
                        Tab::Chat => "chat-input",
                        Tab::Models => "models-search",
                        Tab::Accounts => "accounts-refresh",
                        Tab::Usage => "usage-refresh",
                        Tab::Logs => "logs-search",
                        Tab::Settings => "settings-save",
                    };
                    assert!(rt.find(key).is_some(), "missing {key} for {tab:?} at {size:?}");
                }
            }
        }
    }

    #[test]
    fn interface_switches_to_english_from_saved_language() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.settings.language = "en".to_string();
        state.draft.language = "en".to_string();
        state.tab = Tab::Overview;
        let rt = runtime(state, (1180.0, 800.0));
        let tree = rt.accessibility_tree();
        assert!(tree
            .nodes
            .iter()
            .any(|(_, n)| n.role() == rune::a11y::Role::Button && n.label() == Some("Settings")));
        assert!(!tree
            .nodes
            .iter()
            .any(|(_, n)| n.role() == rune::a11y::Role::Button && n.label() == Some("Настройки")));
    }

    #[test]
    fn tray_popup_uses_english_language_and_ready_update_action() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.settings.language = "en".to_string();
        let mut rt = rune::Runtime::new(
            state,
            tray_popup::view,
            (tray_popup::POPUP_WIDTH, tray_popup::POPUP_HEIGHT),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_tree();
        assert!(tree
            .nodes
            .iter()
            .any(|(_, n)| n.role() == rune::a11y::Role::Button && n.label() == Some("Open window")));
        assert!(tree
            .nodes
            .iter()
            .any(|(_, n)| n.role() == rune::a11y::Role::Button && n.label() == Some("Quit")));
    }

    #[test]
    fn models_filter_and_toggle_update_state() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Models;
        let mut rt = runtime(state, (1180.0, 900.0));
        click(&mut rt, "models-backend-select");
        click(&mut rt, "models-backend-select-menu-codex");
        assert_eq!(rt.state.model_backend_filter, "codex");
        assert!(rt.find("model-codex/gpt-5.2-codex").is_some());
        assert!(rt.find("model-opencode/claude-sonnet-4-5").is_none());
        click(&mut rt, "model-toggle-codex/gpt-5.2-codex");
        assert!(rt
            .state
            .settings
            .disabled_models
            .iter()
            .any(|m| m == "codex/gpt-5.2-codex"));
        assert!(rt
            .state
            .draft
            .disabled_models
            .iter()
            .any(|m| m == "codex/gpt-5.2-codex"));
    }

    #[test]
    fn logs_level_filter_hides_other_levels() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Logs;
        state.logs_tab = LogsTab::App;
        let mut rt = runtime(state, (1180.0, 900.0));
        click(&mut rt, "logs-level-select");
        click(&mut rt, "logs-level-select-menu-error");
        assert_eq!(rt.state.log_level_filter, "error");
        assert!(rt.find("app-log-1").is_some());
        assert!(rt.find("app-log-6").is_none());
    }

    #[test]
    fn usage_range_selector_updates_requested_days() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Usage;
        let mut rt = runtime(state, (1180.0, 2200.0));
        click(&mut rt, "usage-range-7");
        assert_eq!(rt.state.usage_days, 7);
        click(&mut rt, "usage-range-90");
        assert_eq!(rt.state.usage_days, 90);
    }

    #[test]
    fn settings_save_validates_and_applies_extended_fields_in_preview() {
        let mut state = State::new(None, None, true);
        state.draft.model_map.insert("a".into(), "b".into());
        state.model_map_input = rune::TextEdit::new("broken-line");
        state::save_settings_action(&mut state);
        assert_eq!(state.settings_message.as_ref().map(|(ok, _)| *ok), Some(true));
        assert!(state.settings.model_map.is_empty());

        state.model_map_input = rune::TextEdit::new("claude-sonnet-4-5 = opencode/big-pickle");
        state.request_timeout_min_input = rune::TextEdit::new("20");
        state.max_sessions_input = rune::TextEdit::new("6");
        state.idle_ttl_min_input = rune::TextEdit::new("45");
        state.router_port_input = rune::TextEdit::new("53200");
        state.api_key_input = rune::TextEdit::new("aipx_manual_key");
        state.proxy_url_input = rune::TextEdit::new("http://127.0.0.1:8080");
        state::save_settings_action(&mut state);
        assert_eq!(state.settings_message.as_ref().map(|(ok, _)| *ok), Some(true));
        assert_eq!(
            state
                .settings
                .model_map
                .get("claude-sonnet-4-5")
                .map(String::as_str),
            Some("opencode/big-pickle")
        );
        assert_eq!(state.settings.request_timeout_ms, 20 * 60_000);
        assert_eq!(state.settings.max_sessions, 6);
        assert_eq!(state.settings.idle_session_ttl_ms, 45 * 60_000);
        assert_eq!(state.settings.router_proxy_port, 53200);
        assert_eq!(state.settings.api_key.as_deref(), Some("aipx_manual_key"));
        assert_eq!(state.settings.proxy_url.as_deref(), Some("http://127.0.0.1:8080"));
    }

    #[test]
    fn chat_attach_menu_opens_and_folder_collects_files() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Chat;
        let mut rt = runtime(state, (1180.0, 900.0));
        click(&mut rt, "chat-attach");
        for key in ["chat-attach-menu", "chat-attach-file", "chat-attach-files", "chat-attach-folder"] {
            assert!(rt.find(key).is_some(), "missing attach menu item {key}");
        }
        let (ax, ay) = rt.find("chat-attach").unwrap();
        let (mx, my) = rt.find("chat-attach-file").unwrap();
        assert!(ax >= 0.0 && ax <= 1180.0 && ay >= 0.0 && ay <= 900.0, "attach button must stay visible: {ax},{ay}");
        assert!(mx >= 0.0 && mx <= 1180.0 && my >= 0.0 && my <= 900.0, "attach menu must stay visible: {mx},{my}");
        click(&mut rt, "chat-attach");
        assert_eq!(rt.state.open_select, None);

        let mut state = State::new(None, None, true);
        let dir = std::env::temp_dir().join(format!("aiproxy-attach-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("a.txt"), "alpha").unwrap();
        std::fs::write(dir.join("nested").join("b.txt"), "beta").unwrap();
        std::fs::write(dir.join(".hidden"), "skip").unwrap();
        crate::state::attach_chat_folder(&mut state, dir.clone());
        assert_eq!(state.chat_attachments.len(), 2);
        assert!(state
            .chat_attachments
            .iter()
            .any(|a| a.name.ends_with("a.txt") && a.content.as_deref() == Some("alpha")));
        assert!(state
            .chat_attachments
            .iter()
            .any(|a| a.name.contains("nested/b.txt") && a.content.as_deref() == Some("beta")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_exposes_model_effort_protocol_and_system_prompt_controls() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Chat;
        let mut rt = runtime(state, (1180.0, 900.0));
        for key in [
            "chat-model-toggle",
            "chat-effort-select",
            "chat-protocol-select",
            "chat-system-toggle",
            "chat-input",
            "chat-send",
        ] {
            assert!(rt.find(key).is_some(), "missing chat control {key}");
        }
        click(&mut rt, "chat-protocol-select");
        click(&mut rt, "chat-protocol-select-menu-openai");
        assert_eq!(rt.state.chat_protocol, "openai");
        click(&mut rt, "chat-effort-select");
        assert!(rt.find("chat-effort-select-menu-high").is_some());
        click(&mut rt, "chat-effort-select-menu-high");
        assert_eq!(rt.state.open_select, None);
        click(&mut rt, "chat-model-toggle");
        assert!(rt.state.chat_picker_open);
        assert!(rt.find("chat-model-search").is_some());
        assert!(rt.find("chat-model-option-codex/gpt-5.2-codex").is_some());
        click(&mut rt, "chat-model-option-opencode/claude-sonnet-4-5");
        assert_eq!(rt.state.chat_model, "opencode/claude-sonnet-4-5");
        assert!(!rt.state.chat_picker_open);
        click(&mut rt, "chat-system-toggle");
        assert!(rt.state.chat_show_system);
        assert!(rt.find("chat-system-input").is_some());
    }

    #[test]
    fn settings_controls_change_theme_accent_language_and_density_live() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Settings;
        let mut rt = runtime(state, (1180.0, 1400.0));
        let app_fill = |rt: &rune::Runtime<State>| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("app"))
                .map(|e| e.fill)
                .expect("app root")
        };
        let header_x = |rt: &rune::Runtime<State>| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("theme-row"))
                .map(|e| e.rect[0])
                .expect("theme row")
        };
        let action_fill = |rt: &rune::Runtime<State>| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("titlebar-update-ready"))
                .map(|e| e.fill)
                .expect("update-ready action")
        };

        let dark_fill = app_fill(&rt);
        let copper_fill = action_fill(&rt);
        let x_before = header_x(&rt);
        click(&mut rt, "theme-select");
        click(&mut rt, "theme-select-menu-light");
        rt.frame(0.0);
        assert_eq!(rt.state.draft.theme, "light");
        assert_ne!(app_fill(&rt), dark_fill, "light theme must repaint immediately");

        click(&mut rt, "accent-select");
        click(&mut rt, "accent-select-menu-cobalt");
        rt.frame(0.0);
        assert_eq!(rt.state.draft.accent, "cobalt");
        assert_ne!(action_fill(&rt), copper_fill, "accent change must repaint immediately");

        click(&mut rt, "density-select");
        click(&mut rt, "density-select-menu-compact");
        rt.frame(0.0);
        rt.frame(0.1);
        assert_eq!(rt.state.draft.density, "compact");
        let x_after = header_x(&rt);
        assert!(
            x_after < x_before,
            "compact density must tighten padding: before {x_before}, after {x_after}"
        );

        let saved_language = rt.state.settings.language.clone();
        click(&mut rt, "language-select");
        click(&mut rt, "language-select-menu-en");
        rt.frame(0.0);
        rt.frame(0.1);
        assert_eq!(rt.state.draft.language, "en");
        assert_eq!(rt.state.settings.language, saved_language);
        let tree = rt.accessibility_tree();
        assert!(tree
            .nodes
            .iter()
            .any(|(_, n)| n.role() == rune::a11y::Role::Button && n.label() == Some("Settings")));
        click(&mut rt, "settings-save");
        rt.frame(0.0);
        assert_eq!(rt.state.settings.language, "en");
        assert_eq!(rt.state.settings.theme, "light");
        assert_eq!(rt.state.settings.accent, "cobalt");
        assert_eq!(rt.state.settings.density, "compact");
    }

    #[test]
    fn accounts_page_exposes_provider_and_acp_controls() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Accounts;
        let mut rt = runtime(state, (1180.0, 6000.0));
        for key in [
            "accounts-refresh",
            "provider-toggle-codex",
            "accounts-add-codex",
            "acp-form-toggle",
            "acp-registry-refresh",
            "acp-registry-search",
        ] {
            assert!(rt.find(key).is_some(), "missing accounts control {key}");
        }
        click(&mut rt, "provider-toggle-codex");
        assert!(!rt.state.settings.enable_codex);
        click(&mut rt, "acp-form-toggle");
        assert!(rt.state.acp_form_open);
        assert!(rt.find("acp-name-input").is_some());
    }
}
