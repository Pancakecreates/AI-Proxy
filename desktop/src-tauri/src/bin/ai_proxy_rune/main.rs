//! AI Proxy — Rune desktop UI preview.
//!
//! Reuses the same SQLite database, proxy backend, updater and settings as the
//! Tauri build. The Windows self-update helper is dispatched before Rune starts
//! so updating from 0.12.0 into this prerelease binary works unchanged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod common;
mod logs;
mod models;
mod pages;
mod settings;
mod state;
mod theme;

use ai_proxy_desktop_lib::facade::Facade;
use rune::{App, AppSpec};

use state::{LogsTab, State, Tab};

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
];

fn initial_state() -> State {
    let headless = rune::is_headless();
    match Facade::open_with_auto_start(!headless) {
        Ok(facade) => State::new(Some(facade), None, headless),
        Err(err) => State::new(None, Some(err), headless),
    }
}

fn main() {
    if let Some(code) = ai_proxy_desktop_lib::run_update_helper_if_requested() {
        std::process::exit(code);
    }
    if ai_proxy_desktop_lib::delegate_to_newest_version_if_needed() {
        return;
    }

    let mut spec = AppSpec::<State> {
        scenes: SCENES,
        ..AppSpec::new("AI Proxy", (1180.0, 780.0), initial_state, pages::view)
    };
    spec.setup = Some(state::setup);
    spec.poll = Some(state::poll);

    let app = App::new(spec);
    let handle = app.handle();
    let ready_handle = handle.clone();
    let periodic_handle = handle.clone();

    app.init(move || initial_state())
    .on_ready(move |_| {
        let ready_handle = ready_handle.clone();
        let periodic_handle = periodic_handle.clone();
        ready_handle.update(move |s, tx| {
            tx.instant();
            if !s.headless {
                state::refresh_all(s);
                state::start_periodic_refresh(periodic_handle);
            }
        });
    })
    .run();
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
    fn overview_exposes_proxy_and_update_controls() {
        let mut state = State::new(None, None, true);
        state::apply_demo(&mut state);
        state.tab = Tab::Overview;
        let rt = runtime(state, (1180.0, 1200.0));
        assert!(rt.find("proxy-stop").is_some());
        assert!(rt.find("proxy-restart").is_some());
        assert!(rt.find("update-check").is_some());
        assert!(rt.find("update-install").is_some());
    }
}
