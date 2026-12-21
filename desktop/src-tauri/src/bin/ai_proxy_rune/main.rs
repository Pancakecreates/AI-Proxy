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
mod usage;

use std::sync::{Arc, Mutex};

use ai_proxy_desktop_lib::facade::Facade;
use rune::tray::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use rune::{App, AppSpec};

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

fn tray_icon_rgba() -> TrayIcon {
    const SIZE: u32 = 32;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // Rounded square badge in AI-Proxy copper accent.
            let dx = (fx - 16.0).abs() - 10.0;
            let dy = (fy - 16.0).abs() - 10.0;
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.min(0.0).max(dy.min(0.0));
            let inside = dist <= 5.0;
            if inside {
                let idx = ((y * SIZE + x) * 4) as usize;
                // Copper #D97736 background
                let mut r: u8 = 0xD9;
                let mut g: u8 = 0x77;
                let mut b: u8 = 0x36;
                // Draw simple white chevron/node mark matching LOGO_MARK
                let on_top_node = (fx - 10.0).hypot(fy - 11.0) <= 2.4;
                let on_bot_node = (fx - 10.0).hypot(fy - 21.0) <= 2.4;
                let on_tip_node = (fx - 22.5).hypot(fy - 16.0) <= 2.8;
                let seg_dist = |ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
                    let pax = fx - ax;
                    let pay = fy - ay;
                    let bax = bx - ax;
                    let bay = by - ay;
                    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
                    (pax - bax * h).hypot(pay - bay * h)
                };
                let on_stroke = seg_dist(10.0, 11.0, 22.5, 16.0) <= 1.35
                    || seg_dist(10.0, 21.0, 22.5, 16.0) <= 1.35;
                if on_top_node || on_bot_node || on_tip_node || on_stroke {
                    r = 0xFF;
                    g = 0xFF;
                    b = 0xFF;
                }
                pixels[idx] = r;
                pixels[idx + 1] = g;
                pixels[idx + 2] = b;
                pixels[idx + 3] = 0xFF;
            }
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels)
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

    let app = App::new(spec)
        .keep_running()
        .window_options(rune::WindowOptions::default().borderless(true));

    let handle = app.handle();
    let ready_handle = handle.clone();
    let periodic_handle = handle.clone();

    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    if !headless {
        let tray_app = handle.clone();
        let tray_spec = TraySpec::new(APP_ID, "AI Proxy", tray_icon_rgba())
            .tooltip("AI Proxy — локальный шлюз")
            .menu(vec![
                TrayItem::action("open", "Открыть AI Proxy"),
                TrayItem::Separator,
                TrayItem::action("toggle-proxy", "Запустить/остановить прокси"),
                TrayItem::action("restart-proxy", "Перезапустить прокси"),
                TrayItem::Separator,
                TrayItem::action("quit", "Выход"),
            ]);
        if let Ok(tray) = Tray::new(tray_spec, move |event| match event {
            TrayEvent::Activate { token } => {
                if let Some(t) = token {
                    tray_app.activate(t);
                }
                tray_app.open();
            }
            TrayEvent::Menu(id) => match id.as_str() {
                "open" => tray_app.open(),
                "toggle-proxy" => tray_app.update(|s, _tx| state::toggle_proxy(s)),
                "restart-proxy" => tray_app.update(|s, _tx| state::restart_proxy(s)),
                "quit" => tray_app.quit(),
                _ => {}
            },
            _ => {}
        }) {
            *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray);
        }
    }

    app.init(move || initial_state())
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
    drop(tray_slot);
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
}
