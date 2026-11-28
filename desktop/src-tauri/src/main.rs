#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Some(code) = ai_proxy_desktop_lib::run_update_helper_if_requested() {
        std::process::exit(code);
    }
    if ai_proxy_desktop_lib::delegate_to_newest_version_if_needed() {
        return;
    }
    ai_proxy_desktop_lib::run()
}
