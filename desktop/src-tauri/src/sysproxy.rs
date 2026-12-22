#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const INTERNET_SETTINGS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const USER_ENV_KEY: &str = "Environment";

/// User-level environment variables managed while the system-wide proxy is on.
/// WinINET only covers apps that read Windows proxy settings (Electron/Chromium
/// GUIs); CLI harnesses in Node/Python/Go/Rust read process env instead, so a
/// real machine-wide mode has to set both. Values carry credentials, unlike
/// WinINET — the raw upstream URL is used here, not the normalized form.
const MANAGED_ENV_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "NODE_USE_ENV_PROXY",
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ProxyBackup {
    enabled: u32,
    server: Option<String>,
    override_list: Option<String>,
    /// Original user env values: name → old value (`None` = variable was absent).
    #[serde(default)]
    env: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemProxyState {
    pub supported: bool,
    pub enabled: bool,
    pub server: Option<String>,
    pub applied_by_us: bool,
}

fn backup_path(app: &AppHandle) -> PathBuf {
    let dir = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("ai-proxy"));
    dir.join("system-proxy-backup.json")
}

fn backup_path_default() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("com.pancakecreates.aiproxy")
        .join("system-proxy-backup.json")
}

#[cfg(target_os = "windows")]
fn read_settings() -> Result<(u32, Option<String>, Option<String>), String> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER
        .open(INTERNET_SETTINGS_KEY)
        .map_err(|e| format!("Failed to open Windows proxy settings: {e}"))?;
    let enabled = key.get_u32("ProxyEnable").unwrap_or(0);
    let server = key.get_string("ProxyServer").ok();
    let override_list = key.get_string("ProxyOverride").ok();
    Ok((enabled, server, override_list))
}

#[cfg(target_os = "windows")]
fn write_settings(enabled: u32, server: Option<&str>, override_list: Option<&str>) -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER
        .create(INTERNET_SETTINGS_KEY)
        .map_err(|e| format!("Failed to modify Windows proxy settings: {e}"))?;
    key.set_u32("ProxyEnable", enabled)
        .map_err(|e| format!("Failed to write ProxyEnable: {e}"))?;
    match server {
        Some(value) => key
            .set_string("ProxyServer", value)
            .map_err(|e| format!("Failed to write ProxyServer: {e}"))?,
        None => {
            let _ = key.remove_value("ProxyServer");
        }
    }
    match override_list {
        Some(value) => key
            .set_string("ProxyOverride", value)
            .map_err(|e| format!("Failed to write ProxyOverride: {e}"))?,
        None => {
            let _ = key.remove_value("ProxyOverride");
        }
    }
    notify_settings_changed();
    Ok(())
}

#[cfg(target_os = "windows")]
fn notify_settings_changed() {
    use windows_sys::Win32::Networking::WinInet::{
        InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
    };
    unsafe {
        InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_SETTINGS_CHANGED, std::ptr::null(), 0);
        InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_REFRESH, std::ptr::null(), 0);
    }
}

/// Reads the current user-level values of the managed env vars, preserving
/// whether each variable existed at all so restore can delete what we created.
#[cfg(target_os = "windows")]
fn read_env_backup() -> Vec<(String, Option<String>)> {
    use windows_registry::CURRENT_USER;
    let mut out = Vec::new();
    if let Ok(key) = CURRENT_USER.open(USER_ENV_KEY) {
        for name in MANAGED_ENV_VARS {
            out.push((name.to_string(), key.get_string(name).ok()));
        }
    } else {
        for name in MANAGED_ENV_VARS {
            out.push((name.to_string(), None));
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn write_env_vars(entries: &[(String, Option<String>)]) -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER
        .create(USER_ENV_KEY)
        .map_err(|e| format!("Failed to modify user environment variables: {e}"))?;
    for (name, value) in entries {
        match value {
            Some(v) => key
                .set_string(name, v)
                .map_err(|e| format!("Failed to write {name}: {e}"))?,
            None => {
                let _ = key.remove_value(name);
            }
        }
    }
    broadcast_environment_changed();
    Ok(())
}

/// Tells running processes the user environment changed. New console windows
/// and most freshly spawned processes pick the values up; already-running
/// programs keep their old environment, which the UI states honestly.
#[cfg(target_os = "windows")]
fn broadcast_environment_changed() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };
    let wide: Vec<u16> = "Environment".encode_utf16().chain(std::iter::once(0)).collect();
    let mut result: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            wide.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            2000,
            &mut result,
        );
    }
}

/// Builds the env values for the enabled state. `proxy_url` is the raw URL
/// (credentials allowed — env vars support them, unlike WinINET).
#[cfg(any(target_os = "windows", test))]
fn env_entries_for(proxy_url: &str) -> Vec<(String, Option<String>)> {
    // The scheme is required: without it Node/CLI parses the login as a host and fails with
    // getaddrinfo ENOTFOUND, even though the proxy is alive (see net::normalize_proxy_url).
    let url = crate::net::normalize_proxy_url(proxy_url)
        .unwrap_or_else(|| proxy_url.trim().trim_end_matches('/').to_string());
    vec![
        ("HTTP_PROXY".to_string(), Some(url.clone())),
        ("HTTPS_PROXY".to_string(), Some(url.clone())),
        ("ALL_PROXY".to_string(), Some(url)),
        (
            "NO_PROXY".to_string(),
            Some("localhost,127.0.0.1,::1".to_string()),
        ),
        ("NODE_USE_ENV_PROXY".to_string(), Some("1".to_string())),
    ]
}

/// WinINET stores a bare `host:port` for HTTP(S) and `socks=host:port` for SOCKS.
/// It cannot carry credentials inline, so reject those instead of silently
/// configuring a proxy that can never authenticate.
#[cfg(target_os = "windows")]
fn normalize_for_wininet(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Specify the proxy address first".to_string());
    }
    if trimmed.contains('@') {
        return Err(
            "The Windows system proxy doesn't support credentials in the address. Enable a proxy forwarder — it authenticates to upstream on its own, and the system points to it."
                .to_string(),
        );
    }
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "The proxy address must start with http://, https:// or socks5://".to_string())?;
    let host_port = rest.trim_end_matches('/');
    if host_port.is_empty() {
        return Err("The proxy address contains no host".to_string());
    }
    match scheme.to_lowercase().as_str() {
        "http" | "https" => Ok(host_port.to_string()),
        "socks5" | "socks5h" | "socks" => Ok(format!("socks={host_port}")),
        other => Err(format!("Unsupported proxy scheme: {other}")),
    }
}

#[cfg(target_os = "windows")]
fn get_state_at(backup_file: &Path) -> SystemProxyState {
    let applied_by_us = backup_file.exists();
    match read_settings() {
        Ok((enabled, server, _)) => SystemProxyState {
            supported: true,
            enabled: enabled != 0,
            server,
            applied_by_us,
        },
        Err(_) => SystemProxyState {
            supported: true,
            enabled: false,
            server: None,
            applied_by_us,
        },
    }
}

#[cfg(target_os = "windows")]
pub fn get_state(app: &AppHandle) -> SystemProxyState {
    get_state_at(&backup_path(app))
}

#[cfg(not(target_os = "windows"))]
pub fn get_state(_app: &AppHandle) -> SystemProxyState {
    SystemProxyState {
        supported: false,
        enabled: false,
        server: None,
        applied_by_us: false,
    }
}

pub fn get_state_headless() -> SystemProxyState {
    #[cfg(target_os = "windows")]
    {
        get_state_at(&backup_path_default())
    }
    #[cfg(not(target_os = "windows"))]
    {
        SystemProxyState {
            supported: false,
            enabled: false,
            server: None,
            applied_by_us: false,
        }
    }
}

#[cfg(target_os = "windows")]
pub fn apply(app: &AppHandle, proxy_url: &str) -> Result<SystemProxyState, String> {
    apply_at(backup_path(app), proxy_url)
}

#[cfg(target_os = "windows")]
fn apply_at(backup_file: PathBuf, proxy_url: &str) -> Result<SystemProxyState, String> {
    let server = normalize_for_wininet(proxy_url)?;
    if !backup_file.exists() {
        let (enabled, old_server, old_override) = read_settings()?;
        if let Some(parent) = backup_file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let backup = ProxyBackup {
            enabled,
            server: old_server,
            override_list: old_override,
            env: read_env_backup(),
        };
        std::fs::write(
            &backup_file,
            serde_json::to_vec_pretty(&backup).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("Failed to save the original proxy settings: {e}"))?;
    }
    // Migration: backups written before env management existed have an empty
    // env list. Capture current values now so restore can still revert them.
    if backup_file.exists() {
        if let Ok(raw) = std::fs::read(&backup_file) {
            if let Ok(mut backup) = serde_json::from_slice::<ProxyBackup>(&raw) {
                if backup.env.is_empty() {
                    backup.env = read_env_backup();
                    if let Ok(json) = serde_json::to_vec_pretty(&backup) {
                        let _ = std::fs::write(&backup_file, json);
                    }
                }
            }
        }
    }
    write_settings(1, Some(&server), Some("<local>;localhost;127.0.0.1;::1"))?;
    write_env_vars(&env_entries_for(proxy_url))?;
    Ok(get_state_at(&backup_file))
}

#[cfg(not(target_os = "windows"))]
pub fn apply(_app: &AppHandle, _proxy_url: &str) -> Result<SystemProxyState, String> {
    Err("System proxy is only available on Windows".to_string())
}

pub fn apply_headless(proxy_url: &str) -> Result<SystemProxyState, String> {
    #[cfg(target_os = "windows")]
    {
        apply_at(backup_path_default(), proxy_url)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = proxy_url;
        Err("System proxy is only available on Windows".to_string())
    }
}

#[cfg(target_os = "windows")]
pub fn restore(app: &AppHandle) -> Result<SystemProxyState, String> {
    restore_at(backup_path(app))
}

#[cfg(target_os = "windows")]
fn restore_at(backup_file: PathBuf) -> Result<SystemProxyState, String> {
    if backup_file.exists() {
        let raw = std::fs::read(&backup_file).map_err(|e| e.to_string())?;
        let backup: ProxyBackup = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        write_settings(
            backup.enabled,
            backup.server.as_deref(),
            backup.override_list.as_deref(),
        )?;
        // Backups from before env management have an empty list — nothing to
        // revert then, and we must not delete variables we never set.
        if !backup.env.is_empty() {
            write_env_vars(&backup.env)?;
        }
        let _ = std::fs::remove_file(&backup_file);
    }
    Ok(get_state_at(&backup_file))
}

#[cfg(not(target_os = "windows"))]
pub fn restore(_app: &AppHandle) -> Result<SystemProxyState, String> {
    Ok(get_state(_app))
}

pub fn restore_headless() -> Result<SystemProxyState, String> {
    #[cfg(target_os = "windows")]
    {
        restore_at(backup_path_default())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(get_state_headless())
    }
}

/// Best-effort restore used on exit paths where returning an error would only
/// leave the machine pointed at a dead proxy.
pub fn restore_quiet(app: &AppHandle) {
    let _ = restore(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn normalizes_http_and_socks() {
        assert_eq!(normalize_for_wininet("http://127.0.0.1:8080").unwrap(), "127.0.0.1:8080");
        assert_eq!(
            normalize_for_wininet("https://proxy.example:8443/").unwrap(),
            "proxy.example:8443"
        );
        assert_eq!(
            normalize_for_wininet("socks5://127.0.0.1:1080").unwrap(),
            "socks=127.0.0.1:1080"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rejects_credentials_and_bad_schemes() {
        assert!(normalize_for_wininet("http://user:pass@host:8080").is_err());
        assert!(normalize_for_wininet("ftp://host:21").is_err());
        assert!(normalize_for_wininet("").is_err());
    }

    #[test]
    fn env_entries_carry_full_url_and_node_opt_in() {
        let entries = env_entries_for("http://user:pass@127.0.0.1:53131/");
        let get = |name: &str| {
            entries
                .iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, v)| v.clone())
        };
        // Credentials survive in env vars (unlike WinINET); trailing slash trimmed.
        assert_eq!(
            get("HTTP_PROXY").as_deref(),
            Some("http://user:pass@127.0.0.1:53131")
        );
        assert_eq!(
            get("HTTPS_PROXY").as_deref(),
            Some("http://user:pass@127.0.0.1:53131")
        );
        assert_eq!(
            get("ALL_PROXY").as_deref(),
            Some("http://user:pass@127.0.0.1:53131")
        );
        assert_eq!(get("NODE_USE_ENV_PROXY").as_deref(), Some("1"));
        let no_proxy = get("NO_PROXY").unwrap_or_default();
        assert!(no_proxy.contains("localhost") && no_proxy.contains("127.0.0.1"));
        // Every managed variable is emitted exactly once.
        assert_eq!(entries.len(), MANAGED_ENV_VARS.len());
    }

    #[test]
    fn backup_without_env_field_deserializes() {
        // Backups written before env management existed lack the field entirely.
        let legacy = r#"{"enabled":1,"server":"1.2.3.4:8080","override_list":null}"#;
        let backup: ProxyBackup = serde_json::from_str(legacy).unwrap();
        assert!(backup.env.is_empty());
        assert_eq!(backup.enabled, 1);
    }
}
