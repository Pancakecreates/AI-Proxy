//! AI Proxy — Rune desktop UI preview.
//!
//! Reuses the same SQLite database, proxy backend, updater and settings as the
//! Tauri build. The Windows self-update helper is dispatched before Rune starts
//! so updating from 0.12.0 into this prerelease binary works unchanged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod accounts;
mod chat;
mod common;
mod gateways;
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
];

fn initial_state() -> State {
    let headless = rune::is_headless();
    match Facade::open_with_auto_start(!headless) {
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

fn main() {
    if let Some(code) = ai_proxy_desktop_lib::run_update_helper_if_requested() {
        std::process::exit(code);
    }
    if ai_proxy_desktop_lib::delegate_to_newest_version_if_needed() {
        return;
    }

    let headless = rune::is_headless();
    let start_minimized = std::env::args().any(|a| a == "--minimized");

    if !headless {
        rune::set_app_id(APP_ID);
        if !rune::single_instance(APP_ID) {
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
    let ready_handle = handle.clone();
    let periodic_handle = handle.clone();

    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    if !headless {
        let tray_app = handle.clone();
        let tray_slot_cb = tray_slot.clone();
        let popup_cb = popup_handle.clone();
        let custom_popup = tray_uses_custom_popup();
        let mut tray_spec =
            TraySpec::new(APP_ID, "AI Proxy", tray_icon()).tooltip("AI Proxy — локальный шлюз");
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
        state
    })
    .on_ready(move |_| {
        let ready_handle = ready_handle.clone();
        let periodic_handle = periodic_handle.clone();
        ready_handle.update(move |s, tx| {
            tx.instant();
            if !s.headless {
                state::refresh_all(s);
                state::start_periodic_refresh(periodic_handle);
                if start_minimized {
                    tx.close_window();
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

        click(&mut rt, "theme-seg-light");
        assert_eq!(rt.state.draft.theme, "light");
        click(&mut rt, "accent-cobalt");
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
        assert!(rt.find("overview-refresh").is_some());
        let (x, y) = rt.find("overview-refresh").unwrap();
        rt.pointer_move(x, y);
        assert_eq!(rt.cursor(), rune::Cursor::Pointer);
        assert!(rt.find("titlebar-restart-proxy").is_some());
        assert!(rt.find("backends-accounts").is_some());
        assert!(rt.find("update-check").is_some());
        assert!(rt.find("update-install").is_some());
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
        state.tab = Tab::Settings;
        let mut rt = runtime(state, (1180.0, 2600.0));
        assert!(!rt.state.confirm_regenerate_key);
        click(&mut rt, "regenerate-key");
        assert!(rt.state.confirm_regenerate_key);
        assert!(rt.state.settings_message.is_none());
        click(&mut rt, "regenerate-key");
        assert!(!rt.state.confirm_regenerate_key);
        assert!(rt.state.settings_message.is_some());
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
}
