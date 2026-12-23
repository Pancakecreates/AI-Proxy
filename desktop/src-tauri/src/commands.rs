use crate::acp_client::{LogFn, StreamEvent};
use crate::cancel::CancelToken;
use crate::db::AppDb;
use crate::discovery::{app_managed_accounts_dir, detect_all_runtimes, read_antigravity_account_email, resolve_runtime_executable, ANTIGRAVITY_BINARY_NAMES};
use crate::http_server::{build_http_router, HttpSharedState};
use crate::models::normalize_effort_value;
use crate::pricing::{calculate_costs, error_turn_counters, estimate_tokens_from_chars};
use crate::quota::{
    check_simple_auth_status, devin_status_windows_to_quota, fetch_antigravity_quota, fetch_codex_quota,
    fetch_devin_plan, run_acp_authenticate, run_cli_login_command, run_cli_login_interactive,
};
use crate::router::BackendRouter;
use crate::runtime_installer::install_provider_runtime;
use crate::types::{
    AccountQuotaReport, AntigravityAccountConfig, AppLogEntry, AppSettings, BackendModelEntry,
    ProviderAccountConfig,
    ChatMessageRecord, ChatSummary, DetectedRuntimes, NormalizedMessage, PartialUsage, ProxyRuntimeStatus,
    RequestLogEntry, UnifiedTurnRequest, UsageSummary,
};
use chrono::Utc;
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};

pub struct ServerHandle {
    pub shutdown_tx: oneshot::Sender<()>,
}

pub struct AppState {
    pub db: Arc<AppDb>,
    pub settings: Arc<RwLock<AppSettings>>,
    pub router: Arc<BackendRouter>,
    pub log: LogFn,
    pub server_handles: Mutex<Vec<ServerHandle>>,
    pub starting: Mutex<bool>,
    pub last_error: RwLock<Option<String>>,
    pub chat_cancels: Mutex<HashMap<String, Arc<CancelToken>>>,
    pub forward_proxy: Mutex<crate::forward_proxy::ForwardProxyState>,
}

impl AppState {
    pub async fn runtime_status(&self) -> ProxyRuntimeStatus {
        let handles = self.server_handles.lock().await;
        let running = !handles.is_empty();
        drop(handles);
        let starting = *self.starting.lock().await;
        let s = self.settings.read().await.clone();
        let backends = self.router.get_health_statuses().await;
        let models = self.router.list_models().await;
        let active_sessions = self.router.active_session_count().await;

        let anthropic_url = if running && s.enable_anthropic {
            Some(format!("http://{}:{}", s.host, s.anthropic_port))
        } else {
            None
        };
        let openai_url = if running && s.enable_openai {
            let port = if s.openai_port != s.anthropic_port {
                s.openai_port
            } else {
                s.anthropic_port
            };
            Some(format!("http://{}:{}/v1", s.host, port))
        } else {
            None
        };

        ProxyRuntimeStatus {
            running,
            starting,
            anthropic_url,
            openai_url,
            models_count: models.len(),
            active_sessions,
            backends,
            last_error: self.last_error.read().await.clone(),
        }
    }

    pub async fn start_proxy_internal(&self, app: Option<AppHandle>) -> Result<ProxyRuntimeStatus, String> {
        {
            let mut st = self.starting.lock().await;
            if *st {
                drop(st);
                return Ok(self.runtime_status().await);
            }
            *st = true;
        }

        let result: Result<(), String> = async {
            self.stop_proxy_internal_logged(false).await;
            self.router.rebuild_backends().await;
            let s = self.settings.read().await.clone();
            let mut new_handles = Vec::new();

            let mut bind_errors: Vec<String> = Vec::new();
            let make_log_cb = |app_opt: Option<AppHandle>| {
                app_opt.map(|h| {
                    Arc::new(move |entry: &RequestLogEntry| {
                        let _ = h.emit("request-log", entry);
                    }) as Arc<dyn Fn(&RequestLogEntry) + Send + Sync>
                })
            };

            if s.enable_anthropic || (s.enable_openai && s.openai_port == s.anthropic_port) {
                let addr = format!("{}:{}", s.host, s.anthropic_port);
                match tokio::net::TcpListener::bind(&addr).await {
                    Ok(listener) => {
                        let http_state = HttpSharedState {
                            router: self.router.clone(),
                            settings: self.settings.clone(),
                            db: self.db.clone(),
                            on_request_log: make_log_cb(app.clone()),
                            force_openai: false,
                        };
                        let router = build_http_router(http_state);
                        let (tx, rx) = oneshot::channel::<()>();
                        tokio::spawn(async move {
                            let _ = axum::serve(listener, router)
                                .with_graceful_shutdown(async {
                                    let _ = rx.await;
                                })
                                .await;
                        });
                        new_handles.push(ServerHandle { shutdown_tx: tx });
                        (self.log)("info", "http", &format!("Anthropic/Unified HTTP started on http://{addr}"));
                    }
                    Err(e) => {
                        let msg = format!("Port {} unavailable: {e}", s.anthropic_port);
                        (self.log)("error", "http", &msg);
                        bind_errors.push(msg);
                    }
                }
            }

            if s.enable_openai && s.openai_port != s.anthropic_port {
                let addr = format!("{}:{}", s.host, s.openai_port);
                match tokio::net::TcpListener::bind(&addr).await {
                    Ok(listener) => {
                        let http_state = HttpSharedState {
                            router: self.router.clone(),
                            settings: self.settings.clone(),
                            db: self.db.clone(),
                            on_request_log: make_log_cb(app.clone()),
                            force_openai: true,
                        };
                        let router = build_http_router(http_state);
                        let (tx, rx) = oneshot::channel::<()>();
                        tokio::spawn(async move {
                            let _ = axum::serve(listener, router)
                                .with_graceful_shutdown(async {
                                    let _ = rx.await;
                                })
                                .await;
                        });
                        new_handles.push(ServerHandle { shutdown_tx: tx });
                        (self.log)("info", "http", &format!("OpenAI HTTP started on http://{addr}/v1"));
                    }
                    Err(e) => {
                        let msg = format!("Port {} unavailable: {e}", s.openai_port);
                        (self.log)("error", "http", &msg);
                        bind_errors.push(msg);
                    }
                }
            }

            if new_handles.is_empty() && !bind_errors.is_empty() {
                return Err(bind_errors.join("; "));
            }
            *self.server_handles.lock().await = new_handles;
            *self.last_error.write().await = if bind_errors.is_empty() {
                None
            } else {
                Some(bind_errors.join("; "))
            };
            Ok(())
        }
        .await;

        *self.starting.lock().await = false;

        if let Err(e) = result {
            *self.last_error.write().await = Some(e.clone());
            (self.log)("error", "http", &e);
            return Err(e);
        }

        // Warm up backends in background so UI responds immediately
        let router = self.router.clone();
        let app_clone = app.clone();
        let log = self.log.clone();
        tokio::spawn(async move {
            let models = router.warm_up_at_startup().await;
            log("info", "router", &format!("Startup catalog ready: {} models available (agents start on demand)", models.len()));
            if let Some(h) = app_clone {
                let _ = h.emit("proxy-status-updated", json!({ "modelsCount": models.len() }));
            }
        });

        Ok(self.runtime_status().await)
    }

    pub async fn stop_proxy_internal(&self) {
        self.stop_proxy_internal_logged(true).await;
    }

    pub async fn stop_proxy_internal_logged(&self, log_stop: bool) {
        let handles = {
            let mut g = self.server_handles.lock().await;
            std::mem::take(&mut *g)
        };
        let was_running = !handles.is_empty();
        for h in handles {
            let _ = h.shutdown_tx.send(());
        }
        self.router.shutdown().await;
        if was_running && log_stop {
            (self.log)("info", "http", "Proxy stopped");
        }
    }
}

#[tauri::command]
pub async fn get_proxy_status(state: State<'_, Arc<AppState>>) -> Result<ProxyRuntimeStatus, String> {
    Ok(state.runtime_status().await)
}

#[tauri::command]
pub async fn start_proxy(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<ProxyRuntimeStatus, String> {
    state.start_proxy_internal(Some(app)).await
}

#[tauri::command]
pub async fn stop_proxy(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<ProxyRuntimeStatus, String> {
    state.stop_proxy_internal().await;
    let st = state.runtime_status().await;
    let _ = app.emit("proxy-status-updated", &st);
    Ok(st)
}

#[tauri::command]
pub async fn restart_proxy(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<ProxyRuntimeStatus, String> {
    state.start_proxy_internal(Some(app)).await
}

#[tauri::command]
pub async fn warm_up_backends(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    force: bool,
) -> Result<Vec<BackendModelEntry>, String> {
    if force {
        state.router.rebuild_backends().await;
    }
    let models = state.router.warm_up(force).await;
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(models)
}

#[tauri::command]
pub async fn warm_up_backend(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    backend_key: String,
    force: bool,
) -> Result<Vec<BackendModelEntry>, String> {
    let models = state.router.warm_up_one(&backend_key, force).await?;
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(models)
}

#[tauri::command]
pub async fn list_models(state: State<'_, Arc<AppState>>) -> Result<Vec<BackendModelEntry>, String> {
    Ok(state.router.list_models().await)
}

#[tauri::command]
pub async fn get_settings(state: State<'_, Arc<AppState>>) -> Result<AppSettings, String> {
    Ok(state.settings.read().await.clone())
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    new_settings: AppSettings,
    restart_if_running: bool,
) -> Result<AppSettings, String> {
    state.db.save_settings(&new_settings)?;
    *state.settings.write().await = new_settings.clone();

    // Sync OS autostart
    let autolaunch = app.autolaunch();
    if new_settings.autostart_os {
        let _ = autolaunch.enable();
    } else {
        let _ = autolaunch.disable();
    }

    if restart_if_running && !state.server_handles.lock().await.is_empty() {
        let _ = state.start_proxy_internal(Some(app.clone())).await;
    }
    // Local forward proxy reloads settings on every save:
    // enabling/disabling, port, rules and upstream are picked up without
    // restarting the application.
    crate::forward_proxy::sync_with_settings(&state).await;

    // If the Windows system proxy was enabled via AI-Proxy, and the
    // router just stopped or changed port, WinINET would point at a dead
    // listener and the entire internet on the machine would drop out.
    // Reapply the current address; if there is no longer any way to proxy —
    // restore the original settings.
    #[cfg(target_os = "windows")]
    reapply_system_proxy_after_settings(&state, &new_settings, SystemProxyScope::App(&app)).await;

    let _ = app.emit("settings-updated", &new_settings);
    Ok(new_settings)
}

/// Which system-proxy entry points to use after settings were saved: the
/// Tauri command goes through the app-scoped backup file, the Rune facade has
/// no `AppHandle` and uses the headless helpers.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
pub enum SystemProxyScope<'a> {
    App(&'a AppHandle),
    Headless,
}

/// Keeps WinINET pointed at a living listener after settings changed: when the
/// system proxy is managed by us, reapply the current effective address (local
/// router or configured upstream) or restore the user's original settings when
/// there is nothing left to proxy through. Shared by the Tauri `save_settings`
/// command and `Facade::save_settings`.
#[cfg(target_os = "windows")]
pub async fn reapply_system_proxy_after_settings(
    state: &AppState,
    new_settings: &AppSettings,
    scope: SystemProxyScope<'_>,
) {
    let sys = match scope {
        SystemProxyScope::App(app) => crate::sysproxy::get_state(app),
        SystemProxyScope::Headless => crate::sysproxy::get_state_headless(),
    };
    if !(sys.applied_by_us && sys.enabled) {
        return;
    }
    let fp = state.forward_proxy.lock().await;
    let router_alive = fp.shutdown_tx.is_some() && new_settings.router_proxy_enabled;
    drop(fp);
    let effective = if router_alive {
        Some(format!("http://127.0.0.1:{}", new_settings.router_proxy_port))
    } else {
        new_settings
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_string)
    };
    match (scope, effective) {
        (SystemProxyScope::App(app), Some(url)) => {
            let _ = crate::sysproxy::apply(app, &url);
        }
        (SystemProxyScope::App(app), None) => {
            let _ = crate::sysproxy::restore(app);
        }
        (SystemProxyScope::Headless, Some(url)) => {
            let _ = crate::sysproxy::apply_headless(&url);
        }
        (SystemProxyScope::Headless, None) => {
            let _ = crate::sysproxy::restore_headless();
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouterProxyStatus {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    pub address: String,
    pub upstream_configured: bool,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn get_router_proxy_status(
    state: State<'_, Arc<AppState>>,
) -> Result<RouterProxyStatus, String> {
    let s = state.settings.read().await.clone();
    let fp = state.forward_proxy.lock().await;
    Ok(RouterProxyStatus {
        enabled: s.router_proxy_enabled,
        running: fp.shutdown_tx.is_some(),
        port: s.router_proxy_port,
        address: format!("127.0.0.1:{}", s.router_proxy_port),
        upstream_configured: s
            .proxy_url
            .as_deref()
            .map(str::trim)
            .is_some_and(|u| !u.is_empty()),
        error: fp.last_error.clone(),
    })
}

#[tauri::command]
pub async fn regenerate_api_key(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<AppSettings, String> {
    let raw = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let new_key = format!("aipx_{}", &raw[..40]);
    let mut settings = state.settings.read().await.clone();
    settings.api_key = Some(new_key);
    state.db.save_settings(&settings)?;
    *state.settings.write().await = settings.clone();
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

/// Merges the AI Proxy provider block into an OpenCode config (JSONC).
/// Existing providers, models and unrelated settings are preserved.
fn merge_opencode_jsonc(existing: &str, base_url: &str, token: &str) -> Result<String, String> {
    let mut doc: serde_json::Value = if existing.trim().is_empty() {
        serde_json::json!({})
    } else {
        json5::from_str(existing).map_err(|e| format!("opencode.jsonc could not be parsed: {e}"))?
    };
    let root = doc
        .as_object_mut()
        .ok_or("opencode.jsonc must contain a JSON object")?;
    if !root.contains_key("providers") {
        root.insert("providers".to_string(), serde_json::json!({}));
    }
    let providers = root
        .get_mut("providers")
        .and_then(|v| v.as_object_mut())
        .ok_or("The providers key in opencode.jsonc must be an object")?;
    let provider = providers
        .entry("aiproxy".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let provider = provider
        .as_object_mut()
        .ok_or("providers.aiproxy in opencode.jsonc must be an object")?;
    provider
        .entry("name".to_string())
        .or_insert_with(|| serde_json::json!("AI Proxy (local)"));
    provider.insert(
        "package".to_string(),
        serde_json::json!("@opencode/ai/providers/openai-compatible"),
    );
    let settings = provider
        .entry("settings".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let settings = settings
        .as_object_mut()
        .ok_or("providers.aiproxy.settings must be an object")?;
    settings.insert("baseURL".to_string(), serde_json::json!(base_url));
    settings.insert("apiKey".to_string(), serde_json::json!(token));
    provider.insert(
        "discovery".to_string(),
        serde_json::json!({ "format": "openrouter" }),
    );
    serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())
}

/// Presence of AI Proxy settings in a client config file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GatewayConfigState {
    /// No config file exists yet.
    Missing,
    /// The file exists, but has no AI Proxy provider.
    OtherOnly,
    /// The file contains the AI Proxy provider.
    Installed,
}

const AIPROXY_PROVIDER: &str = "aiproxy";

fn opencode_config_dir(home: &Path) -> std::path::PathBuf {
    home.join(".config").join("opencode")
}

fn gateway_paths(home: &Path, gateway: &str) -> Vec<std::path::PathBuf> {
    match gateway {
        "claude" => vec![home.join(".claude").join("settings.json")],
        "codex" => vec![home.join(".codex").join("config.toml")],
        "opencode" => {
            let dir = opencode_config_dir(home);
            vec![dir.join("opencode.jsonc"), dir.join("opencode.json")]
        }
        _ => Vec::new(),
    }
}

/// Whether a JSON value still carries user data (ignores `$schema` and empty containers).
fn json_has_content(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => true,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Array(items) => items.iter().any(json_has_content),
        serde_json::Value::Object(map) => map
            .iter()
            .any(|(key, item)| key != "$schema" && json_has_content(item)),
    }
}

/// OpenCode config layout: 1 = legacy `provider`, 2 = `providers`, 0 = neither yet.
fn opencode_doc_version(doc: &serde_json::Value) -> u8 {
    if doc.get("providers").and_then(|v| v.as_object()).is_some() {
        2
    } else if doc.get("provider").and_then(|v| v.as_object()).is_some() {
        1
    } else {
        0
    }
}

fn opencode_doc_has_aiproxy(doc: &serde_json::Value) -> bool {
    doc.get("providers")
        .and_then(|p| p.get(AIPROXY_PROVIDER))
        .is_some()
        || doc.get("provider")
            .and_then(|p| p.get(AIPROXY_PROVIDER))
            .is_some()
}

fn codex_doc_has_aiproxy(raw: &str) -> bool {
    raw.parse::<toml_edit::DocumentMut>()
        .ok()
        .and_then(|doc| {
            doc.get("model_providers")
                .and_then(|p| p.get(AIPROXY_PROVIDER))
                .map(|_| ())
        })
        .is_some()
}

fn claude_doc_has_aiproxy(raw: &str) -> bool {
    json5::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|doc| {
            let env = doc.get("env")?;
            (env.get("ANTHROPIC_AUTH_TOKEN").is_some()
                || env.get("ANTHROPIC_BASE_URL").is_some())
                .then_some(())
        })
        .is_some()
}

/// Checks whether the client config for `claude`, `codex` or `opencode` exists and
/// already contains the AI Proxy provider.
pub fn gateway_config_state_for(home: &Path, gateway: &str) -> GatewayConfigState {
    let paths = gateway_paths(home, gateway);
    let mut any_exists = false;
    for path in &paths {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        any_exists = true;
        let installed = match gateway {
            "claude" => claude_doc_has_aiproxy(&raw),
            "codex" => codex_doc_has_aiproxy(&raw),
            "opencode" => json5::from_str::<serde_json::Value>(&raw)
                .map(|doc| opencode_doc_has_aiproxy(&doc))
                .unwrap_or(false),
            _ => false,
        };
        if installed {
            return GatewayConfigState::Installed;
        }
    }
    if any_exists {
        GatewayConfigState::OtherOnly
    } else {
        GatewayConfigState::Missing
    }
}

/// Installed OpenCode major version (`1` or `2`), when the CLI answers `--version`.
fn opencode_installed_major(settings: &AppSettings) -> Option<u32> {
    let exe = resolve_provider_exe(settings, "opencode")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.split_whitespace().next()?;
    first
        .trim_start_matches('v')
        .split('.')
        .next()?
        .parse::<u32>()
        .ok()
}

/// Merges the AI Proxy provider into a legacy OpenCode config (v1, top-level `provider`).
/// Existing providers and models are preserved; our models are added when missing.
fn merge_opencode_v1_jsonc(
    existing: &str,
    base_url: &str,
    token: &str,
    models: &[(String, String)],
) -> Result<String, String> {
    let mut doc: serde_json::Value = if existing.trim().is_empty() {
        serde_json::json!({})
    } else {
        json5::from_str(existing).map_err(|e| format!("OpenCode config could not be parsed: {e}"))?
    };
    let root = doc
        .as_object_mut()
        .ok_or("OpenCode config must contain a JSON object")?;
    if !root.contains_key("provider") {
        root.insert("provider".to_string(), serde_json::json!({}));
    }
    let providers = root
        .get_mut("provider")
        .and_then(|v| v.as_object_mut())
        .ok_or("The provider key in the OpenCode config must be an object")?;
    let provider = providers
        .entry("aiproxy".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let provider = provider
        .as_object_mut()
        .ok_or("provider.aiproxy in the OpenCode config must be an object")?;
    provider
        .entry("name".to_string())
        .or_insert_with(|| serde_json::json!("AI Proxy (local)"));
    provider.insert(
        "npm".to_string(),
        serde_json::json!("@ai-sdk/openai-compatible"),
    );
    let options = provider
        .entry("options".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let options = options
        .as_object_mut()
        .ok_or("provider.aiproxy.options must be an object")?;
    options.insert("baseURL".to_string(), serde_json::json!(base_url));
    options.insert("apiKey".to_string(), serde_json::json!(token));
    let model_map = provider
        .entry("models".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let model_map = model_map
        .as_object_mut()
        .ok_or("provider.aiproxy.models must be an object")?;
    for (id, display) in models {
        model_map
            .entry(id.clone())
            .or_insert_with(|| serde_json::json!({ "name": display }));
    }
    serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())
}

/// Removes AI Proxy from a JSON map key (`providers` or `provider`) and drops the key
/// when it becomes empty. Returns `true` when our provider was present.
fn strip_aiproxy_from_map(root: &mut serde_json::Map<String, serde_json::Value>, key: &str) -> bool {
    let (removed, empty) = match root.get_mut(key).and_then(|v| v.as_object_mut()) {
        Some(map) => {
            let removed = map.remove(AIPROXY_PROVIDER).is_some();
            (removed, map.is_empty())
        }
        None => (false, false),
    };
    if removed && empty {
        root.remove(key);
    }
    removed
}

/// Removes AI Proxy entries from a client config. Other providers and settings stay;
/// when nothing else is left the file itself is deleted.
///
/// Returns the config path, or an error when AI Proxy settings were not found.
pub fn remove_gateway_config_for(home: &Path, gateway: &str) -> Result<String, String> {
    for path in gateway_paths(home, gateway) {
        if !path.is_file() {
            continue;
        }
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        match gateway {
            "claude" => {
                let mut doc: serde_json::Value = if raw.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    json5::from_str(&raw)
                        .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?
                };
                let root = doc
                    .as_object_mut()
                    .ok_or_else(|| format!("{} must contain a JSON object", path.display()))?;
                let mut removed = false;
                let mut env_empty = false;
                if let Some(env) = root.get_mut("env").and_then(|e| e.as_object_mut()) {
                    removed = env.remove("ANTHROPIC_BASE_URL").is_some();
                    removed |= env.remove("ANTHROPIC_AUTH_TOKEN").is_some();
                    env_empty = env.is_empty();
                }
                if !removed {
                    return Err(format!(
                        "AI Proxy settings were not found in {}",
                        path.display()
                    ));
                }
                if env_empty {
                    root.remove("env");
                }
                if json_has_content(&doc) {
                    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
                    std::fs::write(&path, format!("{text}\n")).map_err(|e| e.to_string())?;
                } else {
                    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                }
                return Ok(path.to_string_lossy().to_string());
            }
            "codex" => {
                if !codex_doc_has_aiproxy(&raw) {
                    continue;
                }
                let mut doc: toml_edit::DocumentMut = raw
                    .parse()
                    .map_err(|e| format!("{} is not valid TOML: {e}", path.display()))?;
                let providers_empty = match doc
                    .get_mut("model_providers")
                    .and_then(|p| p.as_table_mut())
                {
                    Some(providers) => {
                        providers.remove(AIPROXY_PROVIDER);
                        providers.is_empty()
                    }
                    None => false,
                };
                if providers_empty {
                    doc.remove("model_providers");
                }
                let ours_selected = doc
                    .get("model_provider")
                    .and_then(|v| v.as_str())
                    == Some(AIPROXY_PROVIDER);
                if ours_selected {
                    doc.remove("model_provider");
                    doc.remove("model");
                }
                if doc.as_table().is_empty() {
                    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                } else {
                    std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())?;
                }
                return Ok(path.to_string_lossy().to_string());
            }
            "opencode" => {
                let Ok(mut doc) = json5::from_str::<serde_json::Value>(&raw) else {
                    continue;
                };
                let Some(root) = doc.as_object_mut() else {
                    continue;
                };
                let removed = strip_aiproxy_from_map(root, "providers")
                    | strip_aiproxy_from_map(root, "provider");
                if !removed {
                    continue;
                }
                if json_has_content(&doc) {
                    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
                    std::fs::write(&path, format!("{text}\n")).map_err(|e| e.to_string())?;
                } else {
                    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
                }
                return Ok(path.to_string_lossy().to_string());
            }
            other => return Err(format!("Unknown gateway «{other}»")),
        }
    }
    Err(format!(
        "AI Proxy settings were not found in the {gateway} config"
    ))
}

fn gateway_host(host: &str) -> &str {
    match host.trim() {
        "" | "0.0.0.0" | "::" | "[::]" => "127.0.0.1",
        other => other,
    }
}

/// Writes the client config for one of the local gateways, merging into an
/// existing file instead of overwriting it. Supported: "claude" (~/.claude/settings.json)
/// and "codex" (~/.codex/config.toml).
#[tauri::command]
pub async fn write_gateway_config(
    state: State<'_, Arc<AppState>>,
    gateway: String,
    model: Option<String>,
) -> Result<String, String> {
    write_gateway_config_for(state.inner(), &gateway, model.as_deref()).await
}

pub(crate) async fn write_gateway_config_for(
    state: &Arc<AppState>,
    gateway: &str,
    model: Option<&str>,
) -> Result<String, String> {
    let s = state.settings.read().await.clone();
    let host = gateway_host(&s.host).to_string();
    let token = s
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .unwrap_or("local-proxy")
        .to_string();
    let home = dirs::home_dir().ok_or("Home directory not found")?;

    match gateway {
        "claude" => {
            let path = home.join(".claude").join("settings.json");
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut doc: serde_json::Value = match std::fs::read_to_string(&path) {
                Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
                    .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?,
                _ => serde_json::json!({}),
            };
            let root = doc
                .as_object_mut()
                .ok_or_else(|| format!("{} must contain a JSON object", path.display()))?;
            let env = root.entry("env").or_insert_with(|| serde_json::json!({}));
            let env_obj = env
                .as_object_mut()
                .ok_or_else(|| "The \"env\" key in settings.json must be an object".to_string())?;
            env_obj.insert(
                "ANTHROPIC_BASE_URL".to_string(),
                serde_json::json!(format!("http://{host}:{}", s.anthropic_port)),
            );
            env_obj.insert("ANTHROPIC_AUTH_TOKEN".to_string(), serde_json::json!(token));
            let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
            std::fs::write(&path, format!("{text}\n")).map_err(|e| e.to_string())?;
            Ok(path.to_string_lossy().to_string())
        }
        "codex" => {
            let path = home.join(".codex").join("config.toml");
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            let mut doc: toml_edit::DocumentMut = if existing.trim().is_empty() {
                toml_edit::DocumentMut::new()
            } else {
                existing
                    .parse()
                    .map_err(|e| format!("{} is not valid TOML: {e}", path.display()))?
            };
            let port = if s.openai_port != s.anthropic_port {
                s.openai_port
            } else {
                s.anthropic_port
            };
            let base_url = format!("http://{host}:{port}/v1");
            let catalog_url = format!("http://{host}:{port}/codex-catalog.json");
            doc["model_provider"] = toml_edit::value("aiproxy");
            if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
                doc["model"] = toml_edit::value(m);
            }
            if !doc.contains_key("model_providers") {
                doc["model_providers"] = toml_edit::Item::Table(toml_edit::Table::new());
            }
            let providers = doc["model_providers"]
                .as_table_mut()
                .ok_or("model_providers in config.toml must be a table")?;
            let mut provider = toml_edit::Table::new();
            provider["name"] = toml_edit::value("AI Proxy");
            provider["base_url"] = toml_edit::value(base_url);
            provider["wire_api"] = toml_edit::value("responses");
            provider["model_catalog_url"] = toml_edit::value(catalog_url);
            let mut auth = toml_edit::Table::new();
            let mut args = toml_edit::Array::new();
            if cfg!(target_os = "windows") {
                auth["command"] = toml_edit::value("cmd.exe");
                args.push("/c");
                args.push(format!("echo {token}"));
            } else {
                auth["command"] = toml_edit::value("sh");
                args.push("-c");
                args.push(format!("echo {token}"));
            }
            auth["args"] = toml_edit::value(args);
            provider["auth"] = toml_edit::Item::Table(auth);
            providers.insert("aiproxy", toml_edit::Item::Table(provider));
            std::fs::write(&path, doc.to_string()).map_err(|e| e.to_string())?;
            Ok(path.to_string_lossy().to_string())
        }
        "opencode" => {
            let dir = opencode_config_dir(&home);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let existing_path = gateway_paths(&home, "opencode")
                .into_iter()
                .find(|p| p.is_file());
            let existing = existing_path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            let existing_doc: serde_json::Value = if existing.trim().is_empty() {
                serde_json::json!({})
            } else {
                json5::from_str(&existing).map_err(|e| {
                    let shown = existing_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "opencode config".to_string());
                    format!("{shown}: OpenCode config could not be parsed: {e}")
                })?
            };
            let mut version = opencode_doc_version(&existing_doc);
            if version == 0 {
                version = if opencode_installed_major(&s) == Some(1) {
                    1
                } else {
                    2
                };
            }
            let path = match existing_path {
                Some(path) => path,
                None => dir.join(if version == 1 {
                    "opencode.json"
                } else {
                    "opencode.jsonc"
                }),
            };
            let port = if s.openai_port != s.anthropic_port {
                s.openai_port
            } else {
                s.anthropic_port
            };
            let base_url = format!("http://{host}:{port}/v1");
            let text = if version == 1 {
                let models: Vec<(String, String)> = state
                    .router
                    .cached_models()
                    .await
                    .into_iter()
                    .filter(|m| !crate::router::is_model_disabled(&s, m))
                    .map(|m| {
                        let name = if m.display_name.trim().is_empty() {
                            m.gateway_id.clone()
                        } else {
                            m.display_name.clone()
                        };
                        (m.gateway_id, name)
                    })
                    .collect();
                merge_opencode_v1_jsonc(&existing, &base_url, &token, &models)
            } else {
                merge_opencode_jsonc(&existing, &base_url, &token)
            }
            .map_err(|e| format!("{}: {e}", path.display()))?;
            if path.exists() {
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("opencode.jsonc");
                let backup = dir.join(format!(
                    "{file_name}.bak-aiproxy-{}",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                ));
                let _ = std::fs::copy(&path, backup);
            }
            std::fs::write(&path, format!("{text}\n")).map_err(|e| e.to_string())?;
            Ok(path.to_string_lossy().to_string())
        }
        other => Err(format!("Unknown gateway «{other}»")),
    }
}

fn hardlink_or_copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            hardlink_or_copy_tree(&from, &to)?;
        } else if ty.is_file() && !to.exists() {
            // Hard links keep the migration instant and cost no extra disk
            // space on the same volume; anything else falls back to a copy.
            if std::fs::hard_link(&from, &to).is_err() {
                std::fs::copy(&from, &to)?;
            }
        }
    }
    Ok(())
}

/// Older builds kept runtimes, ACP agents and isolated accounts under
/// %APPDATA%/OpenBot. Copy the installed tree into our own directory
/// (%APPDATA%/AI-Proxy) once and rewrite the saved paths to match.
pub async fn migrate_legacy_openbot_data(
    state: &Arc<AppState>,
    app: &AppHandle,
) -> Result<(), String> {
    if let Some(settings) = migrate_legacy_openbot_data_state(state).await? {
        let _ = app.emit("settings-updated", &settings);
        let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    }
    Ok(())
}

/// Same migration as [`migrate_legacy_openbot_data`], but without a Tauri
/// `AppHandle`: the Rune facade has no webview to notify with events.
pub async fn migrate_legacy_openbot_data_headless(state: &Arc<AppState>) -> Result<(), String> {
    migrate_legacy_openbot_data_state(state).await.map(|_| ())
}

async fn migrate_legacy_openbot_data_state(
    state: &Arc<AppState>,
) -> Result<Option<AppSettings>, String> {
    let legacy = crate::discovery::legacy_openbot_data_dir();
    let dest = crate::discovery::ai_proxy_data_dir();
    if !legacy.is_dir() {
        return Ok(None);
    }
    let marker = dest.join(".legacy-openbot-migrated");
    if marker.exists() {
        return Ok(None);
    }
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;

    let legacy_copy = legacy.clone();
    let dest_copy = dest.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        for sub in ["provider-runtimes", "acp-agents", "provider-accounts"] {
            let from = legacy_copy.join(sub);
            let to = dest_copy.join(sub);
            if from.is_dir() {
                hardlink_or_copy_tree(&from, &to).map_err(|e| format!("copy {sub}: {e}"))?;
            }
        }
        for file in ["acp-registry-cache.json", "model-cache.json"] {
            let from = legacy_copy.join(file);
            let to = dest_copy.join(file);
            if from.is_file() && !to.exists() {
                let _ = std::fs::copy(&from, &to);
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;

    let mut s = state.settings.read().await.clone();
    let legacy_str = legacy.to_string_lossy().to_string();
    let legacy_lower = legacy_str.to_lowercase();
    let dest_str = dest.to_string_lossy().to_string();
    let mut changed = false;
    {
        let mut rewrite = |p: &mut String| {
            if p.to_lowercase().starts_with(&legacy_lower) {
                *p = format!("{dest_str}{}", &p[legacy_str.len()..]);
                changed = true;
            }
        };
        for acc in s.antigravity_accounts.iter_mut() {
            rewrite(&mut acc.gemini_dir);
        }
        for list in s.provider_accounts.values_mut() {
            for acc in list.iter_mut() {
                rewrite(&mut acc.profile_dir);
            }
        }
        for agent in s.custom_acp_agents.iter_mut() {
            rewrite(&mut agent.command);
        }
    }

    let _ = std::fs::write(&marker, "Migrated from %APPDATA%/OpenBot\n");
    (state.log)(
        "info",
        "migration",
        &format!("Installed data copied from OpenBot into {}", dest.display()),
    );
    if changed {
        state.db.save_settings(&s)?;
        *state.settings.write().await = s.clone();
        state.router.rebuild_backends().await;
        Ok(Some(s))
    } else {
        Ok(None)
    }
}

#[tauri::command]
pub async fn detect_runtimes(state: State<'_, Arc<AppState>>) -> Result<DetectedRuntimes, String> {
    let s = state.settings.read().await.clone();
    Ok(detect_all_runtimes(&s))
}

#[tauri::command]
pub async fn download_provider_runtime(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    provider: String,
) -> Result<String, String> {
    let path = install_provider_runtime(&provider, Some(app.clone())).await?;
    (state.log)("info", "installer", &format!("Installed CLI {provider}: {path}"));
    Ok(path)
}

#[tauri::command]
pub async fn get_acp_registry(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::acp_registry::AcpRegistryAgentInfo>, String> {
    let s = state.settings.read().await.clone();
    crate::acp_registry::fetch_registry(s.proxy_url.as_deref()).await
}

#[tauri::command]
pub async fn install_acp_registry_binary(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    agent_id: String,
) -> Result<crate::acp_registry::InstalledAcpBinary, String> {
    let s = state.settings.read().await.clone();
    let result = crate::acp_registry::install_binary(Some(&app), s.proxy_url.as_deref(), &agent_id).await?;
    (state.log)("info", "installer", &format!("ACP agent installed {agent_id}: {}", result.command));
    Ok(result)
}


pub const ACCOUNT_PROVIDERS: &[&str] = &[
    "devin", "antigravity", "opencode", "grok", "codex", "copilot", "cursor", "cline", "mistral", "kimi", "hermes", "claude",
];

fn resolve_provider_exe(s: &AppSettings, provider: &str) -> Option<String> {
    match provider {
        "devin" => resolve_runtime_executable("devin", &["devin"], s.devin_path.as_deref()),
        "antigravity" => resolve_runtime_executable("antigravity", ANTIGRAVITY_BINARY_NAMES, s.antigravity_path.as_deref()),
        "opencode" => resolve_runtime_executable("opencode", &["opencode"], s.opencode_path.as_deref()),
        "grok" => resolve_runtime_executable("grok", &["grok"], s.grok_path.as_deref()),
        "codex" => resolve_runtime_executable("codex", &["codex"], s.codex_path.as_deref()),
        "copilot" => resolve_runtime_executable("copilot", &["copilot"], s.copilot_path.as_deref()),
        "cursor" => resolve_runtime_executable("cursor", &["cursor-agent", "agent"], s.cursor_path.as_deref()),
        "cline" => resolve_runtime_executable("cline", &["cline"], s.cline_path.as_deref()),
        "mistral" => resolve_runtime_executable("mistral", &["vibe-acp", "vibe"], s.mistral_path.as_deref()),
        "kimi" => resolve_runtime_executable("kimi", &["kimi"], s.kimi_path.as_deref()),
        "hermes" => resolve_runtime_executable("hermes", &["hermes"], s.hermes_path.as_deref()),
        "claude" => crate::discovery::resolve_claude_acp_executable(s.claude_path.as_deref()),
        _ => None,
    }
}

fn find_provider_account<'a>(s: &'a AppSettings, provider: &str, account_id: Option<&str>) -> Option<crate::types::ProviderAccountConfig> {
    let aid = account_id?;
    crate::accounts::accounts_for_provider(s, provider)
        .into_iter()
        .find(|a| a.id == aid)
}

fn account_login_envs(acc: Option<&crate::types::ProviderAccountConfig>, provider: &str) -> Vec<(String, String)> {
    let Some(acc) = acc else { return Vec::new() };
    if provider == "antigravity" {
        return Vec::new();
    }
    crate::accounts::profile_env_overrides(provider, acc)
        .into_iter()
        .filter_map(|(k, v)| v.map(|val| (k, val)))
        .collect()
}

/// Checks known auth artifacts inside a provider profile dir. File names come
/// from what each CLI really writes (`~/.codex/auth.json`, `~/.grok/auth.json`,
/// `~/.copilot/config.json`, `~/.vibe/config.toml`, `~/.kimi-code/credentials/`).
/// A generic "directory not empty" test is useless here because
/// `prepare_profile_dirs` pre-creates subdirectories in every profile, so it
/// would always report signed-in.
fn file_nonempty(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| m.is_file() && m.len() > 0).unwrap_or(false)
}

fn dir_has_files(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|mut it| {
            it.any(|e| e.map(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false)).unwrap_or(false))
        })
        .unwrap_or(false)
}

/// Recursive (depth-limited) check that the tree contains at least one
/// real file. Symlinks are not expanded — we don't go beyond the profile.
fn tree_has_files(path: &Path, depth: usize) -> bool {
    if depth > 5 {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(path) else { return false };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.is_symlink() {
            continue;
        }
        if meta.is_file() {
            return true;
        }
        if meta.is_dir() && tree_has_files(&p, depth + 1) {
            return true;
        }
    }
    false
}

/// Auth detection inside the isolated account profile. We check both layouts:
/// vendor-override (CODEX_HOME=profile → auth.json right at the profile root) and
/// home-isolation fallback (if the vendor variable didn't take effect, the CLI writes to
/// profile/home/.codex/auth.json, etc.). A successful login here is the only
/// honest proof that isolation actually works for this CLI version.
pub(crate) fn provider_signed_in_at(provider: &str, dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let home = dir.join("home");
    match provider {
        "codex" => file_nonempty(&dir.join("auth.json")) || file_nonempty(&home.join(".codex").join("auth.json")),
        "grok" => file_nonempty(&dir.join("auth.json")) || file_nonempty(&home.join(".grok").join("auth.json")),
        "copilot" => file_nonempty(&dir.join("config.json")) || file_nonempty(&home.join(".copilot").join("config.json")),
        "mistral" => {
            file_nonempty(&dir.join("config.toml"))
                || file_nonempty(&dir.join(".env"))
                || file_nonempty(&home.join(".vibe").join("config.toml"))
                || file_nonempty(&home.join(".vibe").join(".env"))
        }
        "kimi" => {
            dir_has_files(&dir.join("credentials"))
                || file_nonempty(&dir.join("server.token"))
                || tree_has_files(&home.join(".kimi"), 0)
                || tree_has_files(&home.join(".kimi-code"), 0)
        }
        "opencode" => {
            file_nonempty(&dir.join("xdg-data").join("opencode").join("auth.json"))
                || file_nonempty(&dir.join("xdg-data").join("opencode").join("account.json"))
                || file_nonempty(&dir.join("auth.json"))
                || file_nonempty(&home.join(".local").join("share").join("opencode").join("auth.json"))
        }
        "devin" => {
            tree_has_files(&dir.join("appdata").join("devin"), 0)
                || tree_has_files(&dir.join("xdg-data").join("devin"), 0)
        }
        // For providers without a verified vendor-override we scan the whole
        // profile: prepare_profile_dirs only creates empty directories, so any
        // file inside is a trace of real CLI activity regardless of exactly where
        // (home/appdata/xdg) it writes in this version.
        "hermes" | "cline" | "cursor" => tree_has_files(dir, 0),
        _ => {
            // Fallback: any regular file at the top level. `prepare_profile_dirs`
            // only creates directories, so a file can only appear from real CLI activity.
            std::fs::read_dir(dir)
                .map(|mut it| {
                    it.any(|e| {
                        e.map(|e| {
                            e.file_type().map(|t| t.is_file()).unwrap_or(false)
                                && !e.file_name().to_string_lossy().starts_with('.')
                        })
                        .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        }
    }
}

fn account_profile_signed_in(provider: &str, acc: &crate::types::ProviderAccountConfig) -> bool {
    if provider == "antigravity" {
        let dir = Path::new(&acc.profile_dir);
        let app_data = acc.app_data_dir.clone().unwrap_or_else(|| "antigravity-acp".into());
        return dir.join(app_data).join("antigravity-oauth-token").is_file();
    }
    provider_signed_in_at(provider, Path::new(&acc.profile_dir))
}

/// Seed for substituting the fingerprint for provider usage requests: Some(key) when
/// substitution is enabled for this key, otherwise None — the UA will remain AI-Proxy-Desktop.
fn usage_spoof_seed(settings: &crate::types::AppSettings, key: &str) -> Option<String> {
    if crate::net::resolve_identity_mode(key, &settings.provider_proxies) {
        Some(key.to_string())
    } else {
        None
    }
}

async fn fetch_grok_quota_with_fallback(
    s: &AppSettings,
    env_overrides: &std::collections::HashMap<String, Option<String>>,
    cred: Option<&crate::usage_api::GrokCred>,
    proxy: Option<&str>,
    spoof_key: &str,
) -> Option<Result<(Vec<crate::types::QuotaWindowInfo>, Option<String>, Option<String>), String>> {
    let cred = cred?;
    match crate::quota::fetch_grok_quota_acp(s, env_overrides, proxy).await {
        Ok(res) => Some(Ok(res)),
        Err(acp_err) => match crate::usage_api::fetch_grok_usage_direct(
            &cred.key,
            cred.user_id.as_deref(),
            proxy,
            usage_spoof_seed(s, spoof_key).as_deref(),
        )
        .await
        {
            Ok(w) => Some(Ok((w, cred.email.clone(), None))),
            Err(http_err) => {
                if acp_err.contains("not found") {
                    Some(Err(http_err))
                } else {
                    Some(Err(format!("{acp_err} ({http_err})")))
                }
            }
        },
    }
}

#[tauri::command]
pub async fn get_accounts_and_quotas(state: State<'_, Arc<AppState>>) -> Result<Vec<AccountQuotaReport>, String> {
    let s = state.settings.read().await.clone();
    let reports = collect_quota_reports(&s).await;
    state.router.store_quota_snapshots(&reports).await;
    Ok(reports)
}

/// Collects quotas of all providers and accounts. Used both by the UI command,
/// and by the background cache refresh that Flex uses during routing.
pub async fn collect_quota_reports(s: &AppSettings) -> Vec<AccountQuotaReport> {
    let s = s.clone();
    let rt = detect_all_runtimes(&s);
    let simple_auth = check_simple_auth_status(&s);

    let mut reports = Vec::new();
    let agy_exe = resolve_provider_exe(&s, "antigravity");
    let agy_futures: Vec<_> = rt
        .antigravity_accounts
        .iter()
        .map(|acc| {
            let key = format!("antigravity:{}", acc.id);
            let proxy = crate::net::resolve_provider_proxy(
                &key,
                &s.provider_proxies,
                s.proxy_url.as_deref(),
            )
            .map(str::to_string);
            let seed = usage_spoof_seed(&s, &key);
            let exe = agy_exe.clone();
            async move { fetch_antigravity_quota(acc, exe.as_deref(), proxy.as_deref(), seed.as_deref()).await }
        })
        .collect();
    let agy_results = futures::future::join_all(agy_futures).await;
    reports.extend(agy_results);

// Codex: direct usage API read; app-server RPC as fallback
    let codex_default_home = std::env::var("CODEX_HOME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")));
    let mut codex_default_done = false;
    if let Some(home) = codex_default_home {
        let proxy = crate::net::resolve_provider_proxy("codex", &s.provider_proxies, s.proxy_url.as_deref())
            .map(str::to_string);
        if let Some(usage) = crate::usage_api::fetch_codex_usage_direct(&home, proxy.as_deref(), usage_spoof_seed(&s, "codex").as_deref()).await {
            if usage.2.as_deref() == Some("__expired__") {
                let mut r = crate::usage_api::codex_report_from_usage("codex", "Codex", (Vec::new(), None, None));
                r.error = Some("Токен Codex протух — выполните вход заново: codex login".to_string());
                reports.push(r);
            } else {
                reports.push(crate::usage_api::codex_report_from_usage("codex", "Codex", usage));
            }
            codex_default_done = true;
        }
    }
    if !codex_default_done && rt.codex_path.is_some() {
        reports.push(fetch_codex_quota(&s).await);
    }

// Claude (subscription): direct oauth usage API read, only if login exists
    if let Some(claude_dir) = crate::usage_api::find_claude_config_dir() {
        if crate::usage_api::claude_oauth_present(&claude_dir) {
            let proxy = crate::net::resolve_provider_proxy("claude", &s.provider_proxies, s.proxy_url.as_deref())
                .map(str::to_string);
            if let Some(usage) = crate::usage_api::fetch_claude_usage_direct(&claude_dir, proxy.as_deref(), usage_spoof_seed(&s, "claude").as_deref()).await {
                if usage.2.as_deref() == Some("__expired__") {
                    let mut r = crate::usage_api::claude_report_from_usage((Vec::new(), None, None));
                    r.error = Some("Токен Claude протух — выполните вход заново в Claude Code".to_string());
                    reports.push(r);
                } else {
                    reports.push(crate::usage_api::claude_report_from_usage(usage));
                }
            }
        }
    }

    reports.push(fetch_devin_plan(&s).await);
// Direct usage API read: grok / copilot / kimi (default profiles)
    {
        let home = dirs::home_dir();
        let grok_home = std::env::var("GROK_HOME").ok().filter(|v| !v.trim().is_empty()).map(std::path::PathBuf::from)
            .or_else(|| home.clone().map(|h| h.join(".grok")));
        // Pick the directory the token can actually be read from: ~/.kimi is the
        // legacy layout, ~/.kimi-code what the current CLI writes.
        let kimi_token = std::env::var("KIMI_CODE_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(std::path::PathBuf::from)
            .and_then(|h| crate::usage_api::read_kimi_token(&h))
            .or_else(|| home.as_ref().and_then(|h| crate::usage_api::read_kimi_token(&h.join(".kimi-code"))))
            .or_else(|| home.as_ref().and_then(|h| crate::usage_api::read_kimi_token(&h.join(".kimi"))));

        let grok_cred = grok_home.as_ref().and_then(|h| crate::usage_api::read_grok_cred(h));
        let copilot_token = crate::usage_api::resolve_copilot_token(None);

        let grok_proxy = crate::net::resolve_provider_proxy("grok", &s.provider_proxies, s.proxy_url.as_deref()).map(str::to_string);
        let kimi_proxy = crate::net::resolve_provider_proxy("kimi", &s.provider_proxies, s.proxy_url.as_deref()).map(str::to_string);
        let copilot_proxy = crate::net::resolve_provider_proxy("copilot", &s.provider_proxies, s.proxy_url.as_deref()).map(str::to_string);

        let grok_fut = async {
            fetch_grok_quota_with_fallback(
                &s,
                &std::collections::HashMap::new(),
                grok_cred.as_ref(),
                grok_proxy.as_deref(),
                "grok",
            )
            .await
        };
        let kimi_fut = async {
            match &kimi_token {
                Some(t) => crate::usage_api::fetch_kimi_usage_direct(t, kimi_proxy.as_deref(), usage_spoof_seed(&s, "kimi").as_deref()).await,
                None => None,
            }
        };
        let copilot_fut = async {
            match &copilot_token {
                Some(t) => crate::usage_api::fetch_copilot_usage_direct(t, copilot_proxy.as_deref(), usage_spoof_seed(&s, "copilot").as_deref()).await,
                None => None,
            }
        };
        let (grok_windows, kimi_windows, copilot_usage) = futures::join!(grok_fut, kimi_fut, copilot_fut);

        {
            let signed = simple_auth.get("grok").copied().unwrap_or(false) || grok_cred.is_some();
            let mut label = "Grok Build (xAI)".to_string();
            let mut acp_email: Option<String> = None;
            let mut tier: Option<String> = None;
            let (windows, grok_err) = match grok_windows {
                Some(Ok((w, email_opt, tier_opt))) => {
                    acp_email = email_opt;
                    if let Some(t) = tier_opt {
                        label = format!("{label} · {t}");
                        tier = Some(t);
                    }
                    (w, None)
                }
                Some(Err(e)) => (Vec::new(), Some(e)),
                None => (Vec::new(), None),
            };
            let mut r = AccountQuotaReport {
                account_key: "grok".to_string(),
                provider: "grok".to_string(),
                label,
                email: grok_cred.as_ref().and_then(|c| c.email.clone()).or(acp_email),
                signed_in: signed,
                windows,
                error: grok_err,
                verification_url: None,
                checked_at: Utc::now().to_rfc3339(),
            };
            if r.windows.is_empty() && r.error.is_none() {
                // A free plan logs in fine; billing simply reports no paid windows.
                r.error = Some(if tier.as_deref().map(|t| t.eq_ignore_ascii_case("free")).unwrap_or(false) {
                    "Вход выполнен (тариф Free) — у бесплатного тарифа нет окон платных лимитов.".to_string()
                } else if signed {
                    "OAuth-сессия SuperGrok не найдена — используется API-ключ или отсутствует токен.".to_string()
                } else {
                    "Вход не выполнен.".to_string()
                });
            }
            reports.push(r);
        }
        {
            let signed = simple_auth.get("copilot").copied().unwrap_or(false) || copilot_token.is_some();
            let (windows, plan) = copilot_usage.unwrap_or((Vec::new(), None));
            let mut r = AccountQuotaReport {
                account_key: "copilot".to_string(),
                provider: "copilot".to_string(),
                label: match &plan {
                    Some(p) => format!("GitHub Copilot · {p}"),
                    None => "GitHub Copilot".to_string(),
                },
                email: None,
                signed_in: signed,
                windows,
                error: None,
                verification_url: None,
                checked_at: Utc::now().to_rfc3339(),
            };
            if r.windows.is_empty() && signed {
                r.error = Some("Не удалось прочитать квоты Copilot — проверьте вход (gh auth login или copilot)".to_string());
            } else if !signed {
                r.error = Some("Вход не выполнен.".to_string());
            }
            reports.push(r);
        }
        {
            let signed = simple_auth.get("kimi").copied().unwrap_or(false) || kimi_token.is_some();
            let mut r = AccountQuotaReport {
                account_key: "kimi".to_string(),
                provider: "kimi".to_string(),
                label: "Kimi for Coding".to_string(),
                email: None,
                signed_in: signed,
                windows: kimi_windows.unwrap_or_default(),
                error: None,
                verification_url: None,
                checked_at: Utc::now().to_rfc3339(),
            };
            if r.windows.is_empty() && signed {
                r.error = Some("Не удалось прочитать лимиты Kimi — возможно, токен протух.".to_string());
            } else if !signed {
                r.error = Some("Вход не выполнен.".to_string());
            }
            reports.push(r);
        }
        reports.push(AccountQuotaReport {
            account_key: "mistral".to_string(),
            provider: "mistral".to_string(),
            label: "Mistral Vibe".to_string(),
            email: None,
            signed_in: simple_auth.get("mistral").copied().unwrap_or(false),
            windows: Vec::new(),
            error: None,
            verification_url: None,
            checked_at: Utc::now().to_rfc3339(),
        });
    }

    // Per-account reports for providers with configured profile accounts.
    for prov in ACCOUNT_PROVIDERS {
        if *prov == "antigravity" {
            continue;
        }
        for acc in crate::accounts::accounts_for_provider(&s, prov) {
            let key = format!("{prov}:{}", acc.id);
            if reports.iter().any(|r| r.account_key == key) {
                continue;
            }
            let email = acc.email.clone();
            let signed = account_profile_signed_in(prov, &acc);
            let profile_dir = std::path::PathBuf::from(&acc.profile_dir);
            let proxy = crate::net::resolve_provider_proxy(&key, &s.provider_proxies, s.proxy_url.as_deref())
                .map(str::to_string);
            let mut windows = Vec::new();
            let mut label = format!("{} ({})", prov, acc.label);
            let mut error = None;
            if signed {
                match *prov {
                    "codex" => {
                        match crate::usage_api::fetch_codex_usage_direct(&profile_dir, proxy.as_deref(), usage_spoof_seed(&s, &key).as_deref()).await {
                            Some(usage) if usage.2.as_deref() == Some("__expired__") => {
                                error = Some("Токен протух — войдите заново через аккаунт.".to_string());
                            }
                            Some((w, plan, _)) => {
                                windows = w;
                                if let Some(p) = plan {
                                    label = format!("{label} · {p}");
                                }
                            }
                            None => {
                                error = Some("API лимитов недоступен — проверьте вход.".to_string());
                            }
                        }
                    }
                    "grok" => {
                        let cred = crate::usage_api::read_grok_cred(&profile_dir);
                        let env = crate::accounts::profile_env_overrides("grok", &acc);
                        match fetch_grok_quota_with_fallback(&s, &env, cred.as_ref(), proxy.as_deref(), &key).await {
                            Some(Ok((w, _, tier_opt))) => {
                                windows = w;
                                if let Some(tier) = tier_opt {
                                    label = format!("{label} · {tier}");
                                }
                            }
                            Some(Err(err_msg)) => error = Some(err_msg),
                            None => {}
                        }
                    }
                    "kimi" => {
                        if let Some(t) = crate::usage_api::read_kimi_token(&profile_dir) {
                            if let Some(w) = crate::usage_api::fetch_kimi_usage_direct(&t, proxy.as_deref(), usage_spoof_seed(&s, &key).as_deref()).await {
                                windows = w;
                            } else {
                                error = Some("Не удалось прочитать лимиты — возможно, токен протух.".to_string());
                            }
                        }
                    }
                    "devin" => {
                        if email.as_deref().map(str::trim).filter(|v| !v.is_empty()).is_none() {
                            error = Some("Чтобы прочитать лимиты, укажите email аккаунта Devin — кэши CLI различаются по email.".to_string());
                        } else {
                            let extra = [crate::devin_status::profile_cache_dir(&profile_dir)];
                            if let Some(cache) = crate::devin_status::read_latest_status_cache(email.as_deref(), &extra) {
                                let tier_label = cache.status.tier_label.clone();
                                windows = devin_status_windows_to_quota(cache.status.windows);
                                if let Some(tier) = tier_label {
                                    label = format!("{label} · {tier}");
                                }
                            } else {
                                error = Some("Кэш лимитов этого аккаунта Devin ещё не создан — запустите его CLI.".to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            reports.push(AccountQuotaReport {
                account_key: key,
                provider: prov.to_string(),
                label,
                email,
                signed_in: signed,
                windows,
                error,
                verification_url: None,
                checked_at: Utc::now().to_rfc3339(),
            });
        }
    }

    reports
}

#[tauri::command]
pub async fn add_antigravity_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    label: Option<String>,
) -> Result<AntigravityAccountConfig, String> {
    let s = state.settings.read().await.clone();
    let exe = resolve_runtime_executable("antigravity", ANTIGRAVITY_BINARY_NAMES, s.antigravity_path.as_deref())
        .ok_or("Antigravity CLI not found — download it or specify the path to antigravity first")?;

    let short_id = format!("agy-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let dir = app_managed_accounts_dir().join(&short_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let app_data_dir = "antigravity-acp".to_string();

    let args = vec![
        "acp".to_string(),
        format!("--gemini-dir={}", dir.to_string_lossy()),
        format!("--app-data-dir={app_data_dir}"),
    ];
    let envs = [("WSL_DISTRO_NAME", "OpenBot"), ("ANTIGRAVITY_CLI_NO_AUTO_UPDATE", "1")];
    run_acp_authenticate(&exe, &args, &envs, "oauth-personal").await?;

    let email = read_antigravity_account_email(&dir.join(&app_data_dir));
    let acc = AntigravityAccountConfig {
        id: short_id,
        label: label
            .filter(|l| !l.trim().is_empty())
            .or_else(|| email.clone())
            .unwrap_or_else(|| "Antigravity Account".to_string()),
        gemini_dir: dir.to_string_lossy().to_string(),
        app_data_dir,
        email,
        enabled: true,
        managed: true,
    };

    let mut updated = state.settings.read().await.clone();
    updated.antigravity_accounts = crate::discovery::merge_antigravity_accounts(&updated.antigravity_accounts);
    if !updated.antigravity_accounts.iter().any(|a| a.gemini_dir == acc.gemini_dir) {
        updated.antigravity_accounts.push(acc.clone());
    }
    state.db.save_settings(&updated)?;
    *state.settings.write().await = updated;
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(acc)
}

#[tauri::command]
pub async fn add_provider_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    provider: String,
    label: Option<String>,
) -> Result<ProviderAccountConfig, String> {
    if !ACCOUNT_PROVIDERS.contains(&provider.as_str()) {
        return Err(format!("Multi-accounts are not supported for \"{provider}\""));
    }
    let s = state.settings.read().await.clone();
    resolve_provider_exe(&s, &provider)
        .ok_or_else(|| format!("CLI {provider} not found — download it or specify the path first"))?;

    let short_id = format!("{}-{}", &provider[..3.min(provider.len())], &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let dir = app_managed_accounts_dir().join(&provider).join(&short_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let count = crate::accounts::accounts_for_provider(&s, &provider).len();
    let acc = ProviderAccountConfig {
        id: short_id,
        label: label
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| format!("Account {}", count + 1)),
        profile_dir: dir.to_string_lossy().to_string(),
        app_data_dir: if provider == "antigravity" { Some("antigravity-acp".into()) } else { None },
        email: None,
        enabled: true,
        managed: true,
    };
    crate::accounts::prepare_profile_dirs(&provider, &acc)?;

    let mut updated = state.settings.read().await.clone();
    updated
        .provider_accounts
        .entry(provider.clone())
        .or_default()
        .push(acc.clone());
    state.db.save_settings(&updated)?;
    *state.settings.write().await = updated;
    state.router.rebuild_backends().await;
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(acc)
}


/// Builds the sign-in verification closure for interactive terminal logins.
/// Account logins must check the account profile dir — the CLI writes auth
/// files where its `*_HOME` env points, not into the default home — otherwise a
/// successful login is reported as a 3-minute timeout.
fn login_verify<'a>(
    s: &'a AppSettings,
    provider: &'a str,
    acc: Option<crate::types::ProviderAccountConfig>,
) -> impl Fn() -> bool + 'a {
    move || {
        if let Some(a) = &acc {
            return account_profile_signed_in(provider, a);
        }
        match provider {
            "codex" | "grok" | "copilot" => check_simple_auth_status(s)
                .get(provider)
                .copied()
                .unwrap_or(false),
            "opencode" => {
                let home = dirs::home_dir().unwrap_or_default();
                let data = home.join(".local").join("share").join("opencode");
                file_nonempty(&data.join("auth.json")) || file_nonempty(&data.join("account.json"))
            }
            "kimi" => {
                let home = dirs::home_dir().unwrap_or_default();
                provider_signed_in_at("kimi", &home.join(".kimi-code"))
            }
            "hermes" => {
                let home = dirs::home_dir().unwrap_or_default();
                provider_signed_in_at("hermes", &home.join(".hermes"))
            }
            _ => false,
        }
    }
}

#[tauri::command]
pub async fn login_provider_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    provider: String,
    account_id: Option<String>,
) -> Result<String, String> {
    let s = state.settings.read().await.clone();
    let acc = find_provider_account(&s, &provider, account_id.as_deref());
    if account_id.is_some() && acc.is_none() {
        return Err(format!("Account {provider} not found"));
    }
    let extra = account_login_envs(acc.as_ref(), &provider);
    let extra_refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    fn with_extra<'a>(base: &[(&'a str, &'a str)], extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut v: Vec<(&'a str, &'a str)> = base.to_vec();
        v.extend_from_slice(extra);
        v
    }

    let msg = match provider.as_str() {
        "antigravity" => {
            let exe = resolve_provider_exe(&s, "antigravity")
                .ok_or("Antigravity CLI is not installed")?;
            let acc = acc.ok_or("Add the Antigravity account first")?;
            let app_data = acc.app_data_dir.clone().unwrap_or_else(|| "antigravity-acp".into());
            let args = vec![
                "acp".to_string(),
                format!("--gemini-dir={}", acc.profile_dir),
                format!("--app-data-dir={app_data}"),
            ];
            run_acp_authenticate(
                &exe,
                &args,
                &with_extra(&[("WSL_DISTRO_NAME", "OpenBot"), ("ANTIGRAVITY_CLI_NO_AUTO_UPDATE", "1")], &extra_refs),
                "oauth-personal",
            )
            .await?
        }
        "devin" => {
            let exe = resolve_provider_exe(&s, "devin").ok_or("Devin CLI is not installed")?;
            run_acp_authenticate(&exe, &["acp".into()], &with_extra(&[], &extra_refs), "devin-browser").await?
        }
        "mistral" => {
            let exe = resolve_provider_exe(&s, "mistral").ok_or("Mistral Vibe CLI is not installed")?;
            run_acp_authenticate(&exe, &[], &with_extra(&[], &extra_refs), "browser-auth").await?
        }
        "cline" => {
            let exe = resolve_provider_exe(&s, "cline").ok_or("Cline CLI is not installed")?;
            run_acp_authenticate(&exe, &["--acp".into()], &with_extra(&[("CLINE_SESSION_BACKEND_MODE", "local")], &extra_refs), "cline").await?
        }
        "codex" => {
            let exe = resolve_provider_exe(&s, "codex").ok_or("Codex CLI not installed")?;
            run_cli_login_interactive(&exe, &["login".into()], &with_extra(&[], &extra_refs), login_verify(&s, "codex", acc.clone())).await?
        }
        "grok" => {
            let exe = resolve_provider_exe(&s, "grok").ok_or("Grok CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["--no-auto-update".into(), "login".into()],
                &with_extra(&[("GROK_OAUTH2_REFERRER", "openbot")], &extra_refs),
                login_verify(&s, "grok", acc.clone()),
            )
            .await?
        }
        "copilot" => {
            let exe = resolve_provider_exe(&s, "copilot").ok_or("Copilot CLI not installed")?;
            run_cli_login_interactive(&exe, &["login".into()], &with_extra(&[], &extra_refs), login_verify(&s, "copilot", acc.clone())).await?
        }
        "opencode" => {
            let exe = resolve_provider_exe(&s, "opencode").ok_or("OpenCode CLI not installed")?;
            run_cli_login_interactive(&exe, &["auth".into(), "login".into()], &with_extra(&[], &extra_refs), login_verify(&s, "opencode", acc.clone())).await?
        }
        "kimi" => {
            let exe = resolve_provider_exe(&s, "kimi").ok_or("Kimi CLI not installed")?;
            run_cli_login_interactive(&exe, &["login".into()], &with_extra(&[], &extra_refs), login_verify(&s, "kimi", acc.clone())).await?
        }
        "hermes" => {
            let exe = resolve_provider_exe(&s, "hermes").ok_or("Hermes CLI not installed")?;
            run_cli_login_interactive(&exe, &["auth".into(), "add".into(), "nous".into(), "--type".into(), "oauth".into()], &with_extra(&[], &extra_refs), login_verify(&s, "hermes", acc.clone())).await?
        }
        other => return Err(format!("Login for \"{other}\" is not supported")),
    };

    (state.log)("info", "auth", &format!("Login {provider}: {msg}"));
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(msg)
}

// Custom ACP agent login

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAcpLoginStart {
    pub kind: String,
    pub verification_url: Option<String>,
    pub code: Option<String>,
    pub expires_in: Option<u64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAcpAuthStatus {
    pub signed_in: Option<bool>,
    pub email: Option<String>,
    pub is_kilo: bool,
}

fn find_custom_acp_agent<'a>(s: &'a AppSettings, agent_id: &str) -> Option<&'a crate::types::CustomAcpAgentConfig> {
    s.custom_acp_agents.iter().find(|a| a.id == agent_id)
}

/// Starts the login flow for a custom ACP agent. Kilo gets the native
/// device-authorization flow (pure HTTP, browser-based, no terminal); other
/// agents go through the ACP `authenticate` method with auto-selected method id.
#[tauri::command]
pub async fn custom_acp_login_start(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    agent_id: String,
) -> Result<CustomAcpLoginStart, String> {
    let s = state.settings.read().await.clone();
    let agent = find_custom_acp_agent(&s, &agent_id)
        .ok_or_else(|| "Agent not found".to_string())?
        .clone();
    let global_proxy = s.proxy_url.as_deref().map(str::trim).filter(|u| !u.is_empty());

    if crate::kilo_auth::is_kilo_agent(&agent.command, &agent.args) {
        let client = crate::net::build_client(global_proxy, Some(std::time::Duration::from_secs(20)), None)?;
        let init = crate::kilo_auth::initiate_device_auth(&client).await?;
        let _ = app.opener().open_url(&init.verification_url, None::<&str>);

        // Background poller: waits for the user to authorize in the browser,
        // then writes credentials in the exact format the Kilo CLI reads and
        // emits the outcome. The token never leaves this process unwritten and
        // is never logged or emitted.
        let poll_client = client.clone();
        let poll_code = init.code.clone();
        let poll_agent = agent_id.clone();
        let poll_app = app.clone();
        let poll_router = state.router.clone();
        let expires_in = init.expires_in;
        tokio::spawn(async move {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(expires_in + 30);
            let mut consecutive_errors = 0u32;
            let mut payload = json!({ "agentId": poll_agent, "ok": false, "error": "Auth time expired — the code is no longer valid" });
            loop {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                match crate::kilo_auth::poll_device_auth(&poll_client, &poll_code).await {
                    Ok(crate::kilo_auth::DevicePollOutcome::Pending) => {
                        consecutive_errors = 0;
                    }
                    Ok(crate::kilo_auth::DevicePollOutcome::Denied) => {
                        payload["error"] = json!("Login rejected on the confirmation page");
                        break;
                    }
                    Ok(crate::kilo_auth::DevicePollOutcome::Expired) => {
                        payload["error"] = json!("Auth code expired — start the login again");
                        break;
                    }
                    Ok(crate::kilo_auth::DevicePollOutcome::Approved { token, email }) => {
                        let profile = crate::kilo_auth::fetch_profile(&poll_client, &token).await.ok();
                        let org = profile.as_ref().and_then(|p| p.default_org_id.clone());
                        let email = email.or_else(|| profile.as_ref().and_then(|p| p.email.clone()));
                        match crate::kilo_auth::write_credentials(&token, org.as_deref()) {
                            Ok(()) => {
                                payload = json!({ "agentId": poll_agent, "ok": true, "email": email });
                                // The running agent process read its credentials at
                                // startup and would keep failing auth with the old
                                // token forever — cycle it so the very next message
                                // picks up the fresh login.
                                if poll_router.restart_custom_acp_backend(&poll_agent).await {
                                    let warm_router = poll_router.clone();
                                    tokio::spawn(async move {
                                        let _ = warm_router.warm_up(false).await;
                                    });
                                }
                            }
                            Err(e) => {
                                payload["error"] = json!(format!("Login confirmed, but the auth file could not be saved: {e}"));
                            }
                        }
                        break;
                    }
                    Err(_) => {
                        consecutive_errors += 1;
                        if consecutive_errors >= 15 {
                            payload["error"] = json!("Network unavailable — auth could not be verified");
                            break;
                        }
                    }
                }
            }
            let _ = poll_app.emit("custom-acp-login-done", &payload);
        });

        return Ok(CustomAcpLoginStart {
            kind: "device".to_string(),
            verification_url: Some(init.verification_url),
            // The short user-facing code, not the long polling key.
            code: Some(init.user_code),
            expires_in: Some(init.expires_in),
            message: None,
        });
    }

    // Generic path: ACP authenticate. Empty method id = auto-pick the first
    // method the agent advertises in its initialize response.
    let env_pairs: Vec<(&str, &str)> = agent
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let method = agent.auth_method_id.clone().unwrap_or_default();
    let msg = run_acp_authenticate(&agent.command, &agent.args, &env_pairs, &method).await?;
    (state.log)("info", "auth", &format!("Login {}: {msg}", agent.name));
    // Same staleness problem as the Kilo path: a running agent process keeps
    // the credentials it started with, so cycle it after a completed login.
    if state.router.restart_custom_acp_backend(&agent_id).await {
        let warm_router = state.router.clone();
        tokio::spawn(async move {
            let _ = warm_router.warm_up(false).await;
        });
    }
    Ok(CustomAcpLoginStart {
        kind: "acp".to_string(),
        verification_url: None,
        code: None,
        expires_in: None,
        message: Some(msg),
    })
}

/// Auth status for a custom ACP agent. Kilo validates the stored token against
/// the profile endpoint (cheap, no quota cost): a revoked token — the case the
/// file alone can't see — is reported honestly as signed out. For other agents
/// there is no portable way to know, so signed_in stays null.
#[tauri::command]
pub async fn custom_acp_auth_status(
    state: State<'_, Arc<AppState>>,
    agent_id: String,
) -> Result<CustomAcpAuthStatus, String> {
    let s = state.settings.read().await.clone();
    let agent = find_custom_acp_agent(&s, &agent_id)
        .ok_or_else(|| "Agent not found".to_string())?
        .clone();
    if !crate::kilo_auth::is_kilo_agent(&agent.command, &agent.args) {
        return Ok(CustomAcpAuthStatus {
            signed_in: None,
            email: None,
            is_kilo: false,
        });
    }
    let stored = crate::kilo_auth::read_stored_auth();
    if !stored.present || stored.expired {
        return Ok(CustomAcpAuthStatus {
            signed_in: Some(false),
            email: None,
            is_kilo: true,
        });
    }
    let global_proxy = s.proxy_url.as_deref().map(str::trim).filter(|u| !u.is_empty());
    let Some(token) = crate::kilo_auth::read_stored_token() else {
        return Ok(CustomAcpAuthStatus {
            signed_in: Some(false),
            email: None,
            is_kilo: true,
        });
    };
    let client = crate::net::build_client(global_proxy, Some(std::time::Duration::from_secs(10)), None)?;
    match crate::kilo_auth::fetch_profile(&client, &token).await {
        Ok(profile) => Ok(CustomAcpAuthStatus {
            signed_in: Some(true),
            email: profile.email,
            is_kilo: true,
        }),
        Err(e) if e.contains("invalid") || e.contains("revoked") => Ok(CustomAcpAuthStatus {
            signed_in: Some(false),
            email: None,
            is_kilo: true,
        }),
        // Network failure must not masquerade as signed out: the file is there
        // and unexpired, we just couldn't reach the server.
        Err(_) => Ok(CustomAcpAuthStatus {
            signed_in: Some(true),
            email: None,
            is_kilo: true,
        }),
    }
}

#[tauri::command]
pub async fn custom_acp_logout(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    agent_id: String,
) -> Result<(), String> {
    let s = state.settings.read().await.clone();
    let agent = find_custom_acp_agent(&s, &agent_id)
        .ok_or_else(|| "Agent not found".to_string())?
        .clone();
    if !crate::kilo_auth::is_kilo_agent(&agent.command, &agent.args) {
        return Err("Выход поддерживается только для Kilo — для остальных используйте их CLI".to_string());
    }
    crate::kilo_auth::remove_credentials()?;
    // The running process still holds the now-deleted token in memory and
    // would keep using it until the next full rebuild — cycle the backend so
    // logout takes effect immediately.
    if state.router.restart_custom_acp_backend(&agent_id).await {
        let warm_router = state.router.clone();
        tokio::spawn(async move {
            let _ = warm_router.warm_up(false).await;
        });
    }
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(())
}

#[tauri::command]
pub async fn remove_or_logout_account(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    provider: String,
    account_id: Option<String>,
    delete_files: bool,
) -> Result<(), String> {
    let mut s = state.settings.read().await.clone();

    // Generic profile-account removal (any provider with configured accounts).
    if let Some(aid) = account_id.clone() {
        let acc = find_provider_account(&s, &provider, Some(&aid));
        if provider == "antigravity" {
            let mut merged = crate::discovery::merge_antigravity_accounts(&s.antigravity_accounts);
            if let Some(pos) = merged.iter().position(|a| a.id == aid) {
                let removed = merged.remove(pos);
                if delete_files {
                    let token_path = Path::new(&removed.gemini_dir).join(&removed.app_data_dir);
                    let _ = std::fs::remove_dir_all(token_path);
                    if removed.managed {
                        let _ = std::fs::remove_dir_all(&removed.gemini_dir);
                    }
                }
            }
            s.antigravity_accounts = merged;
        }
        if let Some(list) = s.provider_accounts.get_mut(&provider) {
            if let Some(pos) = list.iter().position(|a| a.id == aid) {
                let removed = list.remove(pos);
                if delete_files && removed.managed {
                    let _ = std::fs::remove_dir_all(&removed.profile_dir);
                }
            }
        }
        if acc.is_some() || provider == "antigravity" {
            state.db.save_settings(&s)?;
            *state.settings.write().await = s;
            state.router.rebuild_backends().await;
            let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
            return Ok(());
        }
        // Reaching this point means the id is stale. Falling through to the
        // default-profile branch below would log the user out of their main CLI
        // account instead of removing the one they picked.
        return Err(format!("Аккаунт не найден: {aid}"));
    }

    match provider.as_str() {
        "codex" => {
            if let Some(exe) = resolve_provider_exe(&s, "codex") {
                let _ = run_cli_login_command(&exe, &["logout".into()], &[]).await;
            }
        }
        "devin" => {
            if let Some(exe) = resolve_provider_exe(&s, "devin") {
                let _ = run_cli_login_command(&exe, &["auth".into(), "logout".into()], &[]).await;
            }
        }
        "grok" => {
            if let Some(exe) = resolve_provider_exe(&s, "grok") {
                let _ = run_cli_login_command(&exe, &["--no-auto-update".into(), "logout".into()], &[]).await;
            }
        }
        _ => {}
    }
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(())
}

/// Regenerate the machine-id of a managed account on user request.
/// Managed accounts only: unmanaged profiles point to the user's real home
/// directory, and touching identifiers there is unacceptable.
#[tauri::command]
pub async fn regenerate_machine_ids(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    provider: String,
    account_id: String,
) -> Result<usize, String> {
    let s = state.settings.read().await.clone();
    let Some(acc) = find_provider_account(&s, &provider, Some(&account_id)) else {
        return Err("Аккаунт не найден".into());
    };
    if !acc.managed {
        return Err("Machine-id regeneration is only available for managed accounts".into());
    }
    let rewritten = crate::accounts::regenerate_profile_identity(Path::new(&acc.profile_dir));
    // Running CLIs keep the old id in process memory — rebuild
    // backends so new processes start with an already-fresh machine.
    state.router.rebuild_backends().await;
    let _ = app.emit("proxy-status-updated", &state.runtime_status().await);
    Ok(rewritten)
}

#[tauri::command]
pub async fn query_request_logs(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
    search: Option<String>,
) -> Result<Vec<RequestLogEntry>, String> {
    state.db.query_request_logs(limit.unwrap_or(150), search.as_deref())
}

#[tauri::command]
pub async fn query_app_logs(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
    level: Option<String>,
) -> Result<Vec<AppLogEntry>, String> {
    state.db.query_app_logs(limit.unwrap_or(200), level.as_deref())
}

#[tauri::command]
pub async fn clear_logs(state: State<'_, Arc<AppState>>, kind: String) -> Result<(), String> {
    state.db.clear_logs(&kind)
}

#[tauri::command]
pub async fn get_usage_summary(state: State<'_, Arc<AppState>>, days: Option<i64>) -> Result<UsageSummary, String> {
    state.db.get_usage_summary(days.unwrap_or(30))
}

#[tauri::command]
pub async fn list_chats(state: State<'_, Arc<AppState>>) -> Result<Vec<ChatSummary>, String> {
    state.db.list_chats()
}

#[tauri::command]
pub async fn create_chat(
    state: State<'_, Arc<AppState>>,
    title: String,
    model_id: String,
    protocol: String,
    effort: String,
    system_prompt: String,
) -> Result<ChatSummary, String> {
    let now = Utc::now().to_rfc3339();
    let chat = ChatSummary {
        id: uuid::Uuid::new_v4().to_string(),
        title: if title.trim().is_empty() { "New test chat".into() } else { title },
        model_id,
        protocol,
        effort,
        system_prompt,
        created_at: now.clone(),
        updated_at: now,
        message_count: 0,
    };
    state.db.create_chat(&chat)?;
    Ok(chat)
}

#[tauri::command]
pub async fn update_chat_meta(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
    title: Option<String>,
    model_id: Option<String>,
    protocol: Option<String>,
    effort: Option<String>,
    system_prompt: Option<String>,
) -> Result<(), String> {
    state.db.update_chat_meta(
        &chat_id,
        title.as_deref(),
        model_id.as_deref(),
        protocol.as_deref(),
        effort.as_deref(),
        system_prompt.as_deref(),
    )
}

#[tauri::command]
pub async fn delete_chat(state: State<'_, Arc<AppState>>, chat_id: String) -> Result<(), String> {
    state.db.delete_chat(&chat_id)
}

#[tauri::command]
pub async fn get_chat_messages(
    state: State<'_, Arc<AppState>>,
    chat_id: String,
) -> Result<Vec<ChatMessageRecord>, String> {
    state.db.get_chat_messages(&chat_id)
}

#[tauri::command]
pub async fn send_chat_message(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    chat_id: String,
    content: String,
    model_id: String,
    effort: String,
    protocol: String,
    system_prompt: String,
) -> Result<ChatMessageRecord, String> {
    let start = std::time::Instant::now();
    let now = Utc::now().to_rfc3339();
    let user_msg = ChatMessageRecord {
        id: uuid::Uuid::new_v4().to_string(),
        chat_id: chat_id.clone(),
        role: "user".into(),
        content: content.clone(),
        thinking: String::new(),
        model_id: Some(model_id.clone()),
        effort: Some(effort.clone()),
        input_tokens: 0,
        output_tokens: 0,
        latency_ms: 0,
        cost_usd: 0.0,
        usage_source: "none".into(),
        created_at: now,
    };
    state.db.insert_chat_message(&user_msg)?;

    let history = state.db.get_chat_messages(&chat_id)?;
    let norm_messages: Vec<NormalizedMessage> = history
        .iter()
        .map(|m| NormalizedMessage {
            role: m.role.clone(),
            text: m.content.clone(),
            images: Vec::new(),
            ..Default::default()
        })
        .collect();

    let requested_effort = normalize_effort_value(Some(&effort));
    let unified = UnifiedTurnRequest {
        model: Some(model_id.clone()),
        system: system_prompt.clone(),
        messages: norm_messages,
        requested_effort,
        thinking_disabled: effort == "none",
        thinking_budget: None,
        requested_speed: None,
        cwd: None,
        ..Default::default()
    };

    let mut est_chars = system_prompt.len();
    for m in &history {
        est_chars += m.content.len();
    }

    let cancel = CancelToken::new();
    state.chat_cancels.lock().await.insert(chat_id.clone(), cancel.clone());

    let (tx, mut rx) = mpsc::unbounded_channel::<StreamEvent>();
    let app_stream = app.clone();
    let cid_stream = chat_id.clone();
    let partial = Arc::new(Mutex::new(PartialUsage::default()));
    let partial_stream = partial.clone();
    let stream_task = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::Thinking(chunk) => {
                    partial_stream.lock().await.note_streamed_text(chunk.len());
                    let _ = app_stream.emit("chat-stream", json!({ "chatId": cid_stream, "kind": "thinking", "chunk": chunk }));
                }
                StreamEvent::Text(chunk) => {
                    partial_stream.lock().await.note_streamed_text(chunk.len());
                    let _ = app_stream.emit("chat-stream", json!({ "chatId": cid_stream, "kind": "text", "chunk": chunk }));
                }
                // In the sandbox tools aren't executed — show the upstream call
                // as text so the user sees what the model
                // wanted to do.
                StreamEvent::ToolUse { name, input_json, .. } => {
                    partial_stream.lock().await.note_streamed_text(input_json.len());
                    let chunk = format!("\n\n[Tool Call: {name}]\n{input_json}");
                    let _ = app_stream.emit("chat-stream", json!({ "chatId": cid_stream, "kind": "text", "chunk": chunk }));
                }
                StreamEvent::ThinkingSignature(_) => {}
                StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu } => {
                    partial_stream.lock().await.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                    let _ = app_stream.emit("chat-stream", json!({ "chatId": cid_stream, "kind": "usage", "inputTokens": input_tokens, "outputTokens": output_tokens }));
                }
            }
        }
    });

    let turn_res = state.router.run_turn(unified, Some(tx), Some(cancel)).await;
    state.chat_cancels.lock().await.remove(&chat_id);
    let _ = stream_task.await;
    let partial = *partial.lock().await;

    let s = state.settings.read().await.clone();
    match turn_res {
        Ok(out) => {
            let res = out.turn;
            let bkey = out.backend_key;
            let blabel = out.backend_label;
            let bkind = out.backend_kind;
            let eff = out.effective_effort;
            let in_tok = if res.usage.input_tokens > 0 { res.usage.input_tokens } else { estimate_tokens_from_chars(est_chars) };
            let out_tok = if res.usage.output_tokens > 0 { res.usage.output_tokens } else { estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len()) };
            let (cost_usd, eq_usd) = calculate_costs(&s, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);
            let latency_ms = start.elapsed().as_millis() as u64;
            let src = if res.usage.measured { "measured" } else { "estimated" }.to_string();

            let _ = state.db.insert_request_log(&RequestLogEntry {
                id: 0,
                created_at: Utc::now().to_rfc3339(),
                request_id: format!("chat_{}", uuid::Uuid::new_v4().simple()),
                protocol: format!("sandbox-{protocol}"),
                method: "CHAT".into(),
                path: "/sandbox".into(),
                model: model_id.clone(),
                resolved_model: Some(res.model_id.clone()),
                effort: eff.clone(),
                backend_key: Some(bkey),
                account_label: Some(blabel),
                status: 200,
                latency_ms,
                input_tokens: in_tok,
                output_tokens: out_tok,
                cache_read_tokens: res.usage.cache_read_tokens,
                thinking_tokens: res.usage.thinking_tokens,
                usage_source: src.clone(),
                cost_usd,
                api_equivalent_usd: eq_usd,
                acu: res.usage.acu,
                error: None,
                prompt_preview: Some(content.chars().take(180).collect()),
                response_preview: Some(res.assistant_text.chars().take(180).collect()),
            });

            let reply = ChatMessageRecord {
                id: uuid::Uuid::new_v4().to_string(),
                chat_id,
                role: "assistant".into(),
                content: res.assistant_text,
                thinking: res.thinking_text,
                model_id: Some(res.model_id),
                effort: Some(effort),
                input_tokens: in_tok,
                output_tokens: out_tok,
                latency_ms,
                cost_usd,
                usage_source: src,
                created_at: Utc::now().to_rfc3339(),
            };
            state.db.insert_chat_message(&reply)?;
            Ok(reply)
        }
        Err(err) => {
            let latency_ms = start.elapsed().as_millis() as u64;
            let backend_started = err.backend_key.is_some();
            let (in_tok, out_tok, cache_tok, acu, usage_source) =
                error_turn_counters(backend_started, err.cancelled, &partial, est_chars);
            let (cost_usd, eq_usd) = err
                .backend_kind
                .map(|kind| {
                    calculate_costs(
                        &s,
                        kind,
                        err.resolved_model.as_deref().unwrap_or(model_id.as_str()),
                        in_tok,
                        out_tok,
                        cache_tok,
                    )
                })
                .unwrap_or((0.0, 0.0));
            let _ = state.db.insert_request_log(&RequestLogEntry {
                id: 0,
                created_at: Utc::now().to_rfc3339(),
                request_id: format!("chat_{}", uuid::Uuid::new_v4().simple()),
                protocol: format!("sandbox-{protocol}"),
                method: "CHAT".into(),
                path: "/sandbox".into(),
                model: model_id,
                resolved_model: err.resolved_model,
                effort: err.effort,
                backend_key: err.backend_key,
                account_label: err.backend_label,
                status: if err.cancelled { 499 } else { 502 },
                latency_ms,
                input_tokens: in_tok,
                output_tokens: out_tok,
                cache_read_tokens: cache_tok,
                thinking_tokens: 0,
                usage_source: usage_source.into(),
                cost_usd,
                api_equivalent_usd: eq_usd,
                acu,
                error: Some(err.message.clone()),
                prompt_preview: Some(content.chars().take(180).collect()),
                response_preview: None,
            });
            Err(err.message)
        }
    }
}

#[tauri::command]
pub async fn stop_chat_generation(state: State<'_, Arc<AppState>>, chat_id: String) -> Result<(), String> {
    if let Some(n) = state.chat_cancels.lock().await.get(&chat_id).cloned() {
        n.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn set_autostart(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<bool, String> {
    let mgr = app.autolaunch();
    if enabled {
        mgr.enable().map_err(|e| e.to_string())?;
    } else {
        mgr.disable().map_err(|e| e.to_string())?;
    }
    let mut s = state.settings.read().await.clone();
    s.autostart_os = enabled;
    state.db.save_settings(&s)?;
    *state.settings.write().await = s;
    Ok(enabled)
}

/// Windows keeps the Run entry by the name used when it was first written and
/// the Startup Apps switch by the same name in StartupApproved. An update that
/// registers under a different capitalisation (ai proxy vs AI Proxy) leaves a
/// ghost row and a path pointing at the previous version folder, so the entry
/// looks broken in Settings. Rewrite the entry for the current executable and
/// drop the stale duplicates.
#[cfg(target_os = "windows")]
fn repair_windows_autostart(app: &AppHandle) -> Result<(), String> {
    use windows_registry::CURRENT_USER;
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED_KEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // A downloaded Update exe (the app binary renamed) can be run from anywhere.
    // Rewriting autostart from such a copy would point Windows at Downloads.
    if !crate::updater::exe_is_inside_version_dir(&exe) {
        return Ok(());
    }
    let exe_path = exe.to_string_lossy().to_string();

    let run = CURRENT_USER.open(RUN_KEY).map_err(|e| e.to_string())?;
    let names: Vec<String> = run
        .values()
        .map(|it| it.map(|(name, _)| name).collect())
        .unwrap_or_default();
    let mut stale: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for name in names {
        if !name.eq_ignore_ascii_case("ai proxy") {
            continue;
        }
        let value = run.get_string(&name).unwrap_or_default();
        if value.contains(&exe_path) {
            current = Some(name);
        } else {
            stale.push(name);
        }
    }
    // Nothing to do on the normal path: rewriting the Run key on every launch is
    // both pointless and extra registry churn for behavioural heuristics.
    if stale.is_empty() && current.is_some() {
        return Ok(());
    }
    for name in &stale {
        let _ = run.remove_value(name);
        if let Ok(approved) = CURRENT_USER.open(APPROVED_KEY) {
            let _ = approved.remove_value(name);
        }
    }

    let mgr = app.autolaunch();
    let _ = mgr.disable();
    mgr.enable().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn repair_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if enabled {
            repair_windows_autostart(&app)
        } else {
            app.autolaunch().disable().map_err(|e| e.to_string())
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (&app, enabled);
        Ok(())
    }
}

#[tauri::command]
pub async fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn hide_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn show_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(tray) = app.get_webview_window("tray") {
        let _ = tray.hide();
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
    Ok(())
}

#[tauri::command]
pub fn tray_content_size(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    // Clamp against aberrant measurements: a broken value must not blow the
    // popup up to a screen-sized black rectangle.
    let w = width.clamp(180.0, 480.0);
    let h = height.clamp(60.0, 700.0);
    if let Ok(mut guard) = crate::TRAY_CONTENT_SIZE.lock() {
        *guard = Some((w, h));
    }
    if let Some(win) = app.get_webview_window("tray") {
        let _ = win.set_size(tauri::LogicalSize::new(w, h));
    }
    Ok(())
}

#[tauri::command]
pub async fn quit_app(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        crate::persist_main_window_state(&win, &state.db);
    }
    if let Some(tray) = app.get_webview_window("tray") {
        let _ = tray.hide();
    }
    crate::sysproxy::restore_quiet(&app);
    state.stop_proxy_internal().await;
    app.exit(0);
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalProviderTestResult {
    pub models_count: usize,
    pub sample_models: Vec<String>,
    pub latency_ms: u64,
}

#[tauri::command]
pub async fn test_external_provider(
    state: State<'_, Arc<AppState>>,
    config: crate::types::ExternalProviderConfig,
) -> Result<ExternalProviderTestResult, String> {
    let settings = state.settings.clone();
    let log: crate::acp_client::LogFn = Arc::new(|_, _, _| {});
    let backend = crate::external_client::ExternalBackend::new(config, settings, log);
    let started = std::time::Instant::now();
    let models = backend.warm_up(true).await?;
    let sample = models
        .iter()
        .take(6)
        .map(|m| m.native_id.clone())
        .collect::<Vec<_>>();
    Ok(ExternalProviderTestResult {
        models_count: models.len(),
        sample_models: sample,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyTestResult {
    pub latency_ms: u64,
    pub external_ip: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub provider_status: Option<u16>,
    #[serde(default)]
    pub geo_blocked: Option<bool>,
    /// false — the provider's host is completely unreachable via this path (DNS/TCP/TLS).
    #[serde(default)]
    pub provider_reachable: Option<bool>,
}

    /// Checks the path to the provider: via the specified proxy, and with an empty address —
    /// directly. Outbound IP and country are taken from ipwho.is (one request, no key);
    /// if it's unavailable, falls back to ipify without the country. Then it tries
    /// the provider's API host and detects the regional block by the response body.
#[tauri::command]
pub async fn test_proxy_connection(proxy_url: String, provider: Option<String>) -> Result<ProxyTestResult, String> {
    let direct = proxy_url.trim().is_empty();
    let client = crate::net::build_client(
        Some(&proxy_url),
        Some(std::time::Duration::from_secs(15)),
        None,
    )?;
    let path_label = if direct { "direct" } else { "via proxy" };
    let started = std::time::Instant::now();

    let mut ip = String::new();
    let mut country: Option<String> = None;
    let mut ip_ok = false;
    if let Ok(resp) = client.get("https://ipwho.is/").send().await {
        if resp.status().is_success() {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if json.get("success").and_then(|v| v.as_bool()).unwrap_or(true) {
                    if let Some(v) = json.get("ip").and_then(|v| v.as_str()) {
                        ip = v.chars().take(64).collect();
                        ip_ok = true;
                    }
                    if let Some(c) = json.get("country_code").and_then(|v| v.as_str()) {
                        country = Some(c.chars().take(8).collect());
                    }
                }
            }
        }
    }
    if !ip_ok {
        // Fallback without country: the main thing is to prove the path is reachable at all.
        let resp = client
            .get("https://api.ipify.org")
            .send()
            .await
            .map_err(|e| format!("Connection {path_label} failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Verification request {path_label} returned HTTP {}", resp.status()));
        }
        let body = resp.text().await.unwrap_or_default();
        ip = body.trim().chars().take(64).collect();
    }
    let latency_ms = started.elapsed().as_millis() as u64;

    // When a provider is given, also probe its API host through the proxy:
    // a working proxy is useless for the user if the provider still answers
    // with a location block. Geo-block and host-unreachable come back as
    // structured fields rather than errors so the UI can render per-state
    // badges without parsing message text.
    let mut provider_status = None;
    let mut geo_blocked = None;
    let mut provider_reachable = None;
    if let Some(key) = provider.as_deref() {
        if let Some(url) = crate::net::provider_probe_url(key) {
            match client.get(url).send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let body = resp.text().await.unwrap_or_default();
                    geo_blocked = Some(crate::net::is_geo_block_error(&body));
                    // Any response at all proves reachability; 5xx means the
                    // host itself struggled, which is still not a proxy failure.
                    provider_status = Some(status);
                    provider_reachable = Some(true);
                }
                Err(_) => {
                    provider_reachable = Some(false);
                }
            }
        }
    }

    Ok(ProxyTestResult {
        latency_ms,
        external_ip: if ip.is_empty() { None } else { Some(ip) },
        country,
        provider_status,
        geo_blocked,
        provider_reachable,
    })
}

#[tauri::command]
pub fn get_system_proxy_state(app: AppHandle) -> crate::sysproxy::SystemProxyState {
    crate::sysproxy::get_state(&app)
}

#[tauri::command]
pub async fn apply_system_proxy(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    proxy_url: String,
) -> Result<crate::sysproxy::SystemProxyState, String> {
    // If the local router is running, the system proxy points at it,
    // not at the upstream directly: that way apps like Antigravity IDE
    // get per-domain routing (Google domains via upstream,
    // the rest directly) without patching the binaries.
    let fp = state.forward_proxy.lock().await;
    let s = state.settings.read().await;
    let effective = if fp.shutdown_tx.is_some() && s.router_proxy_enabled {
        format!("http://127.0.0.1:{}", s.router_proxy_port)
    } else {
        proxy_url
    };
    drop(fp);
    drop(s);
    crate::sysproxy::apply(&app, &effective)
}

#[tauri::command]
pub fn restore_system_proxy(app: AppHandle) -> Result<crate::sysproxy::SystemProxyState, String> {
    crate::sysproxy::restore(&app)
}

#[tauri::command]
pub async fn check_app_update(
    state: State<'_, Arc<AppState>>,
) -> Result<crate::updater::AppUpdateInfo, String> {
    let include_prereleases = state.settings.read().await.receive_beta_updates;
    crate::updater::check_for_updates(include_prereleases).await
}

#[tauri::command]
pub async fn download_app_update(
    app: AppHandle,
    asset_url: Option<String>,
    asset_name: Option<String>,
    asset_sha256_url: Option<String>,
    release_url: String,
    version: String,
) -> Result<crate::updater::UpdateDownloadState, String> {
    crate::updater::download_update(
        &app,
        asset_url,
        asset_name,
        asset_sha256_url,
        release_url,
        version,
    )
    .await
}

#[tauri::command]
pub async fn get_update_download_state() -> Option<crate::updater::UpdateDownloadState> {
    crate::updater::get_update_download_state().await
}

#[tauri::command]
pub async fn install_downloaded_update(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<String, String> {
    let (msg, should_restart) = crate::updater::install_downloaded_update(&app).await?;
    if should_restart {
        crate::sysproxy::restore_quiet(&app);
        // Schedule the exit first: a slow or stuck proxy shutdown must never
        // prevent the app from exiting, or the update helper will not be able
        // to refresh the installation. The helper treats a missing exit as fatal.
        let app_h = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            app_h.exit(0);
        });
        let st = state.inner().clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                st.stop_proxy_internal(),
            )
            .await;
        });
    }
    Ok(msg)
}



// Window-free operations shared with the Rune facade.

pub(crate) async fn facade_add_provider_account(
    state: &Arc<AppState>,
    provider: &str,
    label: Option<String>,
) -> Result<ProviderAccountConfig, String> {
    if !ACCOUNT_PROVIDERS.contains(&provider) {
        return Err(format!("Multi-accounts are not supported for \"{provider}\""));
    }
    let s = state.settings.read().await.clone();
    resolve_provider_exe(&s, provider)
        .ok_or_else(|| format!("CLI {provider} not found — download it or specify the path first"))?;

    let short_id = format!(
        "{}-{}",
        &provider[..3.min(provider.len())],
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    );
    let dir = app_managed_accounts_dir().join(provider).join(&short_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let count = crate::accounts::accounts_for_provider(&s, provider).len();
    let acc = ProviderAccountConfig {
        id: short_id,
        label: label
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| format!("Account {}", count + 1)),
        profile_dir: dir.to_string_lossy().to_string(),
        app_data_dir: if provider == "antigravity" {
            Some("antigravity-acp".into())
        } else {
            None
        },
        email: None,
        enabled: true,
        managed: true,
    };
    crate::accounts::prepare_profile_dirs(provider, &acc)?;

    let mut updated = state.settings.read().await.clone();
    updated
        .provider_accounts
        .entry(provider.to_string())
        .or_default()
        .push(acc.clone());
    state.db.save_settings(&updated)?;
    *state.settings.write().await = updated;
    state.router.rebuild_backends().await;
    Ok(acc)
}

pub(crate) async fn facade_login_provider_account(
    state: &Arc<AppState>,
    provider: &str,
    account_id: Option<String>,
) -> Result<String, String> {
    let s = state.settings.read().await.clone();
    let acc = find_provider_account(&s, provider, account_id.as_deref());
    if account_id.is_some() && acc.is_none() {
        return Err(format!("Account {provider} not found"));
    }
    let extra = account_login_envs(acc.as_ref(), provider);
    let extra_refs: Vec<(&str, &str)> = extra.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    fn with_extra<'a>(base: &[(&'a str, &'a str)], extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut v: Vec<(&'a str, &'a str)> = base.to_vec();
        v.extend_from_slice(extra);
        v
    }

    let msg = match provider {
        "antigravity" => {
            let exe = resolve_provider_exe(&s, "antigravity")
                .ok_or("Antigravity CLI is not installed")?;
            let acc = acc.ok_or("Add the Antigravity account first")?;
            let app_data = acc.app_data_dir.clone().unwrap_or_else(|| "antigravity-acp".into());
            let args = vec![
                "acp".to_string(),
                format!("--gemini-dir={}", acc.profile_dir),
                format!("--app-data-dir={app_data}"),
            ];
            run_acp_authenticate(
                &exe,
                &args,
                &with_extra(
                    &[("WSL_DISTRO_NAME", "OpenBot"), ("ANTIGRAVITY_CLI_NO_AUTO_UPDATE", "1")],
                    &extra_refs,
                ),
                "oauth-personal",
            )
            .await?
        }
        "devin" => {
            let exe = resolve_provider_exe(&s, "devin").ok_or("Devin CLI is not installed")?;
            run_acp_authenticate(&exe, &["acp".into()], &with_extra(&[], &extra_refs), "devin-browser").await?
        }
        "mistral" => {
            let exe = resolve_provider_exe(&s, "mistral").ok_or("Mistral Vibe CLI is not installed")?;
            run_acp_authenticate(&exe, &[], &with_extra(&[], &extra_refs), "browser-auth").await?
        }
        "cline" => {
            let exe = resolve_provider_exe(&s, "cline").ok_or("Cline CLI is not installed")?;
            run_acp_authenticate(
                &exe,
                &["--acp".into()],
                &with_extra(&[("CLINE_SESSION_BACKEND_MODE", "local")], &extra_refs),
                "cline",
            )
            .await?
        }
        "codex" => {
            let exe = resolve_provider_exe(&s, "codex").ok_or("Codex CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["login".into()],
                &with_extra(&[], &extra_refs),
                login_verify(&s, "codex", acc.clone()),
            )
            .await?
        }
        "grok" => {
            let exe = resolve_provider_exe(&s, "grok").ok_or("Grok CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["--no-auto-update".into(), "login".into()],
                &with_extra(&[("GROK_OAUTH2_REFERRER", "openbot")], &extra_refs),
                login_verify(&s, "grok", acc.clone()),
            )
            .await?
        }
        "copilot" => {
            let exe = resolve_provider_exe(&s, "copilot").ok_or("Copilot CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["login".into()],
                &with_extra(&[], &extra_refs),
                login_verify(&s, "copilot", acc.clone()),
            )
            .await?
        }
        "opencode" => {
            let exe = resolve_provider_exe(&s, "opencode").ok_or("OpenCode CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["auth".into(), "login".into()],
                &with_extra(&[], &extra_refs),
                login_verify(&s, "opencode", acc.clone()),
            )
            .await?
        }
        "kimi" => {
            let exe = resolve_provider_exe(&s, "kimi").ok_or("Kimi CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["login".into()],
                &with_extra(&[], &extra_refs),
                login_verify(&s, "kimi", acc.clone()),
            )
            .await?
        }
        "hermes" => {
            let exe = resolve_provider_exe(&s, "hermes").ok_or("Hermes CLI not installed")?;
            run_cli_login_interactive(
                &exe,
                &["auth".into(), "add".into(), "nous".into(), "--type".into(), "oauth".into()],
                &with_extra(&[], &extra_refs),
                login_verify(&s, "hermes", acc.clone()),
            )
            .await?
        }
        other => return Err(format!("Login for \"{other}\" is not supported")),
    };

    (state.log)("info", "auth", &format!("Login {provider}: {msg}"));
    Ok(msg)
}

pub(crate) async fn facade_custom_acp_login_start(
    state: &Arc<AppState>,
    agent_id: &str,
    app: Option<&AppHandle>,
) -> Result<CustomAcpLoginStart, String> {
    let s = state.settings.read().await.clone();
    let agent = find_custom_acp_agent(&s, agent_id)
        .ok_or_else(|| "Agent not found".to_string())?
        .clone();
    let global_proxy = s.proxy_url.as_deref().map(str::trim).filter(|u| !u.is_empty());

    if crate::kilo_auth::is_kilo_agent(&agent.command, &agent.args) {
        let client = crate::net::build_client(global_proxy, Some(std::time::Duration::from_secs(20)), None)?;
        let init = crate::kilo_auth::initiate_device_auth(&client).await?;
        if let Some(app) = app {
            let _ = app.opener().open_url(&init.verification_url, None::<&str>);
        }

        let poll_client = client.clone();
        let poll_code = init.code.clone();
        let poll_agent = agent_id.to_string();
        let poll_app = app.cloned();
        let poll_router = state.router.clone();
        let expires_in = init.expires_in;
        tokio::spawn(async move {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(expires_in + 30);
            let mut consecutive_errors = 0u32;
            let mut payload = json!({ "agentId": poll_agent, "ok": false, "error": "Auth time expired — the code is no longer valid" });
            loop {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                match crate::kilo_auth::poll_device_auth(&poll_client, &poll_code).await {
                    Ok(crate::kilo_auth::DevicePollOutcome::Pending) => {
                        consecutive_errors = 0;
                    }
                    Ok(crate::kilo_auth::DevicePollOutcome::Denied) => {
                        payload["error"] = json!("Login rejected on the confirmation page");
                        break;
                    }
                    Ok(crate::kilo_auth::DevicePollOutcome::Expired) => {
                        payload["error"] = json!("Auth code expired — start the login again");
                        break;
                    }
                    Ok(crate::kilo_auth::DevicePollOutcome::Approved { token, email }) => {
                        let profile = crate::kilo_auth::fetch_profile(&poll_client, &token).await.ok();
                        let org = profile.as_ref().and_then(|p| p.default_org_id.clone());
                        let email = email.or_else(|| profile.as_ref().and_then(|p| p.email.clone()));
                        match crate::kilo_auth::write_credentials(&token, org.as_deref()) {
                            Ok(()) => {
                                payload = json!({ "agentId": poll_agent, "ok": true, "email": email });
                                if poll_router.restart_custom_acp_backend(&poll_agent).await {
                                    let warm_router = poll_router.clone();
                                    tokio::spawn(async move {
                                        let _ = warm_router.warm_up(false).await;
                                    });
                                }
                            }
                            Err(e) => {
                                payload["error"] = json!(format!("Login confirmed, but the auth file could not be saved: {e}"));
                            }
                        }
                        break;
                    }
                    Err(_) => {
                        consecutive_errors += 1;
                        if consecutive_errors >= 15 {
                            payload["error"] = json!("Network unavailable — auth could not be verified");
                            break;
                        }
                    }
                }
            }
            if let Some(app) = poll_app {
                let _ = app.emit("custom-acp-login-done", &payload);
            }
        });

        return Ok(CustomAcpLoginStart {
            kind: "device".to_string(),
            verification_url: Some(init.verification_url),
            code: Some(init.user_code),
            expires_in: Some(init.expires_in),
            message: None,
        });
    }

    let env_pairs: Vec<(&str, &str)> = agent
        .env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let method = agent.auth_method_id.clone().unwrap_or_default();
    let msg = run_acp_authenticate(&agent.command, &agent.args, &env_pairs, &method).await?;
    (state.log)("info", "auth", &format!("Login {}: {msg}", agent.name));
    if state.router.restart_custom_acp_backend(agent_id).await {
        let warm_router = state.router.clone();
        tokio::spawn(async move {
            let _ = warm_router.warm_up(false).await;
        });
    }
    Ok(CustomAcpLoginStart {
        kind: "acp".to_string(),
        verification_url: None,
        code: None,
        expires_in: None,
        message: Some(msg),
    })
}

pub(crate) async fn facade_custom_acp_auth_status(
    state: &Arc<AppState>,
    agent_id: &str,
) -> Result<CustomAcpAuthStatus, String> {
    let s = state.settings.read().await.clone();
    let agent = find_custom_acp_agent(&s, agent_id)
        .ok_or_else(|| "Agent not found".to_string())?
        .clone();
    if !crate::kilo_auth::is_kilo_agent(&agent.command, &agent.args) {
        return Ok(CustomAcpAuthStatus {
            signed_in: None,
            email: None,
            is_kilo: false,
        });
    }
    let stored = crate::kilo_auth::read_stored_auth();
    if !stored.present || stored.expired {
        return Ok(CustomAcpAuthStatus {
            signed_in: Some(false),
            email: None,
            is_kilo: true,
        });
    }
    let global_proxy = s.proxy_url.as_deref().map(str::trim).filter(|u| !u.is_empty());
    let Some(token) = crate::kilo_auth::read_stored_token() else {
        return Ok(CustomAcpAuthStatus {
            signed_in: Some(false),
            email: None,
            is_kilo: true,
        });
    };
    let client = crate::net::build_client(global_proxy, Some(std::time::Duration::from_secs(10)), None)?;
    match crate::kilo_auth::fetch_profile(&client, &token).await {
        Ok(profile) => Ok(CustomAcpAuthStatus {
            signed_in: Some(true),
            email: profile.email,
            is_kilo: true,
        }),
        Err(e) if e.contains("invalid") || e.contains("revoked") => Ok(CustomAcpAuthStatus {
            signed_in: Some(false),
            email: None,
            is_kilo: true,
        }),
        Err(_) => Ok(CustomAcpAuthStatus {
            signed_in: Some(true),
            email: None,
            is_kilo: true,
        }),
    }
}

pub(crate) async fn facade_custom_acp_logout(
    state: &Arc<AppState>,
    agent_id: &str,
) -> Result<(), String> {
    let s = state.settings.read().await.clone();
    let agent = find_custom_acp_agent(&s, agent_id)
        .ok_or_else(|| "Agent not found".to_string())?
        .clone();
    if !crate::kilo_auth::is_kilo_agent(&agent.command, &agent.args) {
        return Err("Выход поддерживается только для Kilo — для остальных используйте их CLI".to_string());
    }
    crate::kilo_auth::remove_credentials()?;
    if state.router.restart_custom_acp_backend(agent_id).await {
        let warm_router = state.router.clone();
        tokio::spawn(async move {
            let _ = warm_router.warm_up(false).await;
        });
    }
    Ok(())
}

pub(crate) async fn facade_remove_or_logout_account(
    state: &Arc<AppState>,
    provider: &str,
    account_id: Option<String>,
    delete_files: bool,
) -> Result<(), String> {
    let mut s = state.settings.read().await.clone();

    if let Some(aid) = account_id.clone() {
        let acc = find_provider_account(&s, provider, Some(&aid));
        if provider == "antigravity" {
            let mut merged = crate::discovery::merge_antigravity_accounts(&s.antigravity_accounts);
            if let Some(pos) = merged.iter().position(|a| a.id == aid) {
                let removed = merged.remove(pos);
                if delete_files {
                    let token_path = Path::new(&removed.gemini_dir).join(&removed.app_data_dir);
                    let _ = std::fs::remove_dir_all(token_path);
                    if removed.managed {
                        let _ = std::fs::remove_dir_all(&removed.gemini_dir);
                    }
                }
            }
            s.antigravity_accounts = merged;
        }
        if let Some(list) = s.provider_accounts.get_mut(provider) {
            if let Some(pos) = list.iter().position(|a| a.id == aid) {
                let removed = list.remove(pos);
                if delete_files && removed.managed {
                    let _ = std::fs::remove_dir_all(&removed.profile_dir);
                }
            }
        }
        if acc.is_some() || provider == "antigravity" {
            state.db.save_settings(&s)?;
            *state.settings.write().await = s;
            state.router.rebuild_backends().await;
            return Ok(());
        }
        return Err(format!("Аккаунт не найден: {aid}"));
    }

    match provider {
        "codex" => {
            if let Some(exe) = resolve_provider_exe(&s, "codex") {
                let _ = run_cli_login_command(&exe, &["logout".into()], &[]).await;
            }
        }
        "devin" => {
            if let Some(exe) = resolve_provider_exe(&s, "devin") {
                let _ = run_cli_login_command(&exe, &["auth".into(), "logout".into()], &[]).await;
            }
        }
        "grok" => {
            if let Some(exe) = resolve_provider_exe(&s, "grok") {
                let _ = run_cli_login_command(&exe, &["--no-auto-update".into(), "logout".into()], &[]).await;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) async fn facade_regenerate_machine_ids(
    state: &Arc<AppState>,
    provider: &str,
    account_id: &str,
) -> Result<usize, String> {
    let s = state.settings.read().await.clone();
    let Some(acc) = find_provider_account(&s, provider, Some(account_id)) else {
        return Err("Аккаунт не найден".into());
    };
    if !acc.managed {
        return Err("Machine-id regeneration is only available for managed accounts".into());
    }
    let rewritten = crate::accounts::regenerate_profile_identity(Path::new(&acc.profile_dir));
    state.router.rebuild_backends().await;
    Ok(rewritten)
}

pub(crate) async fn facade_test_external_provider(
    state: &Arc<AppState>,
    config: crate::types::ExternalProviderConfig,
) -> Result<ExternalProviderTestResult, String> {
    let settings = state.settings.clone();
    let log: crate::acp_client::LogFn = Arc::new(|_, _, _| {});
    let backend = crate::external_client::ExternalBackend::new(config, settings, log);
    let started = std::time::Instant::now();
    let models = backend.warm_up(true).await?;
    let sample = models
        .iter()
        .take(6)
        .map(|m| m.native_id.clone())
        .collect::<Vec<_>>();
    Ok(ExternalProviderTestResult {
        models_count: models.len(),
        sample_models: sample,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub(crate) async fn facade_test_proxy_connection(
    proxy_url: String,
    provider: Option<String>,
) -> Result<ProxyTestResult, String> {
    let direct = proxy_url.trim().is_empty();
    let client = crate::net::build_client(
        Some(&proxy_url),
        Some(std::time::Duration::from_secs(15)),
        None,
    )?;
    let path_label = if direct { "direct" } else { "via proxy" };
    let started = std::time::Instant::now();

    let mut ip = String::new();
    let mut country: Option<String> = None;
    let mut ip_ok = false;
    if let Ok(resp) = client.get("https://ipwho.is/").send().await {
        if resp.status().is_success() {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if json.get("success").and_then(|v| v.as_bool()).unwrap_or(true) {
                    if let Some(v) = json.get("ip").and_then(|v| v.as_str()) {
                        ip = v.chars().take(64).collect();
                        ip_ok = true;
                    }
                    if let Some(c) = json.get("country_code").and_then(|v| v.as_str()) {
                        country = Some(c.chars().take(8).collect());
                    }
                }
            }
        }
    }
    if !ip_ok {
        let resp = client
            .get("https://api.ipify.org")
            .send()
            .await
            .map_err(|e| format!("Connection {path_label} failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Verification request {path_label} returned HTTP {}",
                resp.status()
            ));
        }
        let body = resp.text().await.unwrap_or_default();
        ip = body.trim().chars().take(64).collect();
    }
    let latency_ms = started.elapsed().as_millis() as u64;

    let mut provider_status = None;
    let mut geo_blocked = None;
    let mut provider_reachable = None;
    if let Some(key) = provider.as_deref() {
        if let Some(url) = crate::net::provider_probe_url(key) {
            match client.get(url).send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let body = resp.text().await.unwrap_or_default();
                    geo_blocked = Some(crate::net::is_geo_block_error(&body));
                    provider_status = Some(status);
                    provider_reachable = Some(true);
                }
                Err(_) => {
                    provider_reachable = Some(false);
                }
            }
        }
    }

    Ok(ProxyTestResult {
        latency_ms,
        external_ip: if ip.is_empty() { None } else { Some(ip) },
        country,
        provider_status,
        geo_blocked,
        provider_reachable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_profile(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("aipx-signin-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn signed_in_detection_covers_vendor_and_home_layouts() {
        // vendor-layout: CODEX_HOME=profile → auth.json in the profile root
        let dir = temp_profile("vendor");
        std::fs::write(dir.join("auth.json"), "{}").unwrap();
        assert!(provider_signed_in_at("codex", &dir));
        let _ = std::fs::remove_dir_all(&dir);

        // home-layout: the vendor variable didn't take effect, CLI wrote to the isolated HOME
        let dir = temp_profile("home");
        let nested = dir.join("home").join(".codex");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("auth.json"), "{}").unwrap();
        assert!(provider_signed_in_at("codex", &dir));
        assert!(!provider_signed_in_at("grok", &dir), "foreign layout should not count as a grok sign-in");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_prepared_profile_is_not_signed_in() {
        // prepare_profile_dirs only creates directories — detection should not
        // trigger on an empty structure even for tree-scan providers.
        let dir = temp_profile("empty");
        for child in ["home", "appdata", "local-appdata", "xdg-config", "xdg-data", "xdg-cache"] {
            std::fs::create_dir_all(dir.join(child)).unwrap();
        }
        for provider in ["codex", "grok", "copilot", "mistral", "kimi", "opencode", "devin", "hermes", "cline", "cursor"] {
            assert!(!provider_signed_in_at(provider, &dir), "{provider}: an empty profile cannot be signed-in");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cline_tree_scan_detects_cli_activity_anywhere_in_profile() {
        let dir = temp_profile("cline");
        let nested = dir.join("appdata").join("cline").join("data");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("state.json"), "{}").unwrap();
        assert!(provider_signed_in_at("cline", &dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opencode_config_merge_keeps_existing_entries_and_sets_discovery() {
        let existing = r#"{
  // user comment
  "provider": { "ollama": { "name": "Ollama Local", } },
  "providers": {
    "aiproxy": {
      "name": "My Proxy",
      "settings": { "apiKey": "old", "headerTimeout": 600000 },
      "models": { "flex": { "name": "AI Proxy Flex" } },
    },
  },
}"#;
        let merged = merge_opencode_jsonc(existing, "http://127.0.0.1:8788/v1", "aipx_test").unwrap();
        let doc: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(doc["provider"]["ollama"]["name"], "Ollama Local");
        let proxy = &doc["providers"]["aiproxy"];
        assert_eq!(proxy["name"], "My Proxy", "existing name is kept");
        assert_eq!(proxy["package"], "@opencode/ai/providers/openai-compatible");
        assert_eq!(proxy["discovery"]["format"], "openrouter");
        assert_eq!(proxy["settings"]["apiKey"], "aipx_test");
        assert_eq!(proxy["settings"]["baseURL"], "http://127.0.0.1:8788/v1");
        assert_eq!(proxy["settings"]["headerTimeout"], 600000);
        assert_eq!(proxy["models"]["flex"]["name"], "AI Proxy Flex");
        // Empty existing config yields a fresh provider block.
        let fresh = merge_opencode_jsonc("", "http://127.0.0.1:8788/v1", "aipx_x").unwrap();
        let doc: serde_json::Value = serde_json::from_str(&fresh).unwrap();
        assert_eq!(doc["providers"]["aiproxy"]["settings"]["apiKey"], "aipx_x");
        assert!(merge_opencode_jsonc("[1,2]", "u", "t").is_err());
    }

    #[test]
    fn gateway_configs_add_and_remove_only_our_entries() {
        let dir = std::env::temp_dir().join(format!("aipx-gw-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::create_dir_all(dir.join(".codex")).unwrap();
        std::fs::create_dir_all(dir.join(".config").join("opencode")).unwrap();

        // Codex: missing -> other only -> installed -> removal keeps other providers.
        assert_eq!(
            gateway_config_state_for(&dir, "codex"),
            GatewayConfigState::Missing
        );
        let codex = dir.join(".codex").join("config.toml");
        std::fs::write(
            &codex,
            "model_provider = \"other\"\n\n[model_providers.other]\nname = \"Other\"\n",
        )
        .unwrap();
        assert_eq!(
            gateway_config_state_for(&dir, "codex"),
            GatewayConfigState::OtherOnly
        );
        std::fs::write(
            &codex,
            "model_provider = \"aiproxy\"\nmodel = \"flex\"\n\n[model_providers.aiproxy]\nname = \"AI Proxy\"\n\n[model_providers.other]\nname = \"Other\"\n",
        )
        .unwrap();
        assert_eq!(
            gateway_config_state_for(&dir, "codex"),
            GatewayConfigState::Installed
        );
        remove_gateway_config_for(&dir, "codex").unwrap();
        let left = std::fs::read_to_string(&codex).unwrap();
        assert!(left.contains("[model_providers.other]"));
        assert!(!left.contains("aiproxy"));
        assert_eq!(
            gateway_config_state_for(&dir, "codex"),
            GatewayConfigState::OtherOnly
        );
        // Only our provider: the file is deleted.
        std::fs::write(
            &codex,
            "model_provider = \"aiproxy\"\nmodel = \"flex\"\n\n[model_providers.aiproxy]\nname = \"AI Proxy\"\n",
        )
        .unwrap();
        remove_gateway_config_for(&dir, "codex").unwrap();
        assert!(!codex.exists());

        // Claude: other env keys and settings stay; file goes when nothing is left.
        let claude = dir.join(".claude").join("settings.json");
        std::fs::write(
            &claude,
            r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"t","FOO":"bar"},"theme":"dark"}"#,
        )
        .unwrap();
        assert_eq!(
            gateway_config_state_for(&dir, "claude"),
            GatewayConfigState::Installed
        );
        remove_gateway_config_for(&dir, "claude").unwrap();
        let left = std::fs::read_to_string(&claude).unwrap();
        assert!(left.contains("FOO") && left.contains("theme") && !left.contains("ANTHROPIC"));
        std::fs::write(
            &claude,
            r#"{"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:8787","ANTHROPIC_AUTH_TOKEN":"t"}}"#,
        )
        .unwrap();
        remove_gateway_config_for(&dir, "claude").unwrap();
        assert!(!claude.exists());

        // OpenCode v1: merge preserves other providers and adds our models.
        let v1_existing = r#"{"provider":{"ollama":{"name":"Ollama","models":{"qwen":{}}}}}"#;
        let merged = merge_opencode_v1_jsonc(
            v1_existing,
            "http://127.0.0.1:8788/v1",
            "tok",
            &[("flex".into(), "AI Proxy Flex".into())],
        )
        .unwrap();
        let doc: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(doc["provider"]["ollama"]["name"], "Ollama");
        assert_eq!(doc["provider"]["aiproxy"]["npm"], "@ai-sdk/openai-compatible");
        assert_eq!(doc["provider"]["aiproxy"]["options"]["apiKey"], "tok");
        assert_eq!(
            doc["provider"]["aiproxy"]["models"]["flex"]["name"],
            "AI Proxy Flex"
        );
        let open_dir = dir.join(".config").join("opencode");
        let v1 = open_dir.join("opencode.json");
        std::fs::write(&v1, merged).unwrap();
        assert_eq!(
            gateway_config_state_for(&dir, "opencode"),
            GatewayConfigState::Installed
        );
        remove_gateway_config_for(&dir, "opencode").unwrap();
        let left = std::fs::read_to_string(&v1).unwrap();
        assert!(left.contains("ollama") && !left.contains("aiproxy"));

        // OpenCode v2 with only our provider: the file is deleted.
        std::fs::remove_file(&v1).unwrap();
        let v2 = open_dir.join("opencode.jsonc");
        std::fs::write(
            &v2,
            r#"{"$schema":"https://opencode.ai/config.json","providers":{"aiproxy":{"name":"AI Proxy"}}}"#,
        )
        .unwrap();
        assert_eq!(
            gateway_config_state_for(&dir, "opencode"),
            GatewayConfigState::Installed
        );
        remove_gateway_config_for(&dir, "opencode").unwrap();
        assert!(!v2.exists());
        assert_eq!(
            gateway_config_state_for(&dir, "opencode"),
            GatewayConfigState::Missing
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
