//! Window-toolkit-free access to the proxy backend.
//!
//! The Tauri build drives `commands` through webview IPC and an [`AppHandle`]
//! for events, tray state and system-proxy hooks. The Rune UI lives in the same
//! process but has none of those, so this facade wraps the exact same
//! [`AppState`] behind synchronous methods. Events are intentionally dropped:
//! Rune state polls these getters and refreshes its own view from the result.

use crate::acp_client::LogFn;
use crate::commands::{self, AppState, RouterProxyStatus};
use crate::db::AppDb;
use crate::discovery::merge_antigravity_accounts;
pub use crate::types::{
    AppLogEntry, AppSettings, BackendHealthStatus, BackendKind, BackendModelEntry,
    ProxyRuntimeStatus, RequestLogEntry, UsageSummary,
};
pub use crate::updater::{AppUpdateInfo, UpdateDownloadState};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

/// Shared backend state plus the runtime that owns its background tasks.
pub struct Facade {
    state: Arc<AppState>,
    rt: tokio::runtime::Runtime,
}

impl Facade {
    /// Opens the shared data directory and starts background maintenance.
    ///
    /// Auto-start follows the saved `auto_start_proxy` setting; pass
    /// `open_with_auto_start(false)` for headless renders and tests.
    pub fn open() -> Result<Arc<Self>, String> {
        Self::open_with_auto_start(true)
    }

    pub fn open_with_auto_start(auto_start: bool) -> Result<Arc<Self>, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Failed to start async runtime: {e}"))?;

        let data_dir = dirs::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("com.pancakecreates.aiproxy");
        let db = Arc::new(AppDb::open(&data_dir.join("proxy.db"))?);

        let mut settings = db.load_settings().ok().flatten().unwrap_or_default();
        settings.antigravity_accounts =
            merge_antigravity_accounts(&settings.antigravity_accounts);
        if settings
            .api_key
            .as_deref()
            .map(|k| k.trim().is_empty())
            .unwrap_or(true)
        {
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

        let db_for_log = db.clone();
        let log_fn: LogFn = Arc::new(move |level, source, message| {
            let _ = db_for_log.insert_app_log(level, source, message);
        });

        let settings_lock = Arc::new(RwLock::new(settings.clone()));
        let router = crate::router::BackendRouter::new(settings_lock.clone(), log_fn.clone());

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

        // Local forward proxy for third-party apps follows saved settings and
        // reloads on every save, same as the Tauri host.
        {
            let st = state.clone();
            rt.spawn(async move {
                crate::forward_proxy::sync_with_settings(&st).await;
            });
        }

        // Background quota refresh, matching the Tauri host cadence.
        {
            let st = state.clone();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(45)).await;
                loop {
                    let s = st.settings.read().await.clone();
                    let reports = commands::collect_quota_reports(&s).await;
                    st.router.store_quota_snapshots(&reports).await;
                    tokio::time::sleep(std::time::Duration::from_secs(600)).await;
                }
            });
        }

        if auto_start && settings.auto_start_proxy {
            let st = state.clone();
            rt.spawn(async move {
                let _ = st.start_proxy_internal(None).await;
            });
        }

        Ok(Arc::new(Self { state, rt }))
    }

    fn state(&self) -> &AppState {
        &self.state
    }

    pub fn runtime_status(&self) -> Result<ProxyRuntimeStatus, String> {
        Ok(self.rt.block_on(self.state().runtime_status()))
    }

    pub fn start_proxy(&self) -> Result<ProxyRuntimeStatus, String> {
        self.rt.block_on(self.state().start_proxy_internal(None))
    }

    pub fn stop_proxy(&self) -> Result<ProxyRuntimeStatus, String> {
        self.rt.block_on(async {
            self.state().stop_proxy_internal().await;
            Ok(self.state().runtime_status().await)
        })
    }

    /// Equivalent to the Tauri `restart_proxy` command.
    pub fn restart_proxy(&self) -> Result<ProxyRuntimeStatus, String> {
        self.rt.block_on(self.state().start_proxy_internal(None))
    }

    pub fn list_models(&self) -> Result<Vec<BackendModelEntry>, String> {
        self.rt.block_on(async { Ok(self.state().router.list_models().await) })
    }

    pub fn settings(&self) -> Result<AppSettings, String> {
        self.rt.block_on(async { Ok(self.state().settings.read().await.clone()) })
    }

    /// Persists settings and applies them without OS autostart, system-proxy or
    /// UI-event side effects. The router restarts only when it is running and
    /// `restart_if_running` is set, mirroring the Tauri command.
    pub fn save_settings(
        &self,
        new_settings: AppSettings,
        restart_if_running: bool,
    ) -> Result<AppSettings, String> {
        self.rt.block_on(async {
            let state = self.state();
            state.db.save_settings(&new_settings)?;
            *state.settings.write().await = new_settings.clone();

            if restart_if_running && !state.server_handles.lock().await.is_empty() {
                let _ = state.start_proxy_internal(None).await;
            }
            crate::forward_proxy::sync_with_settings(state).await;
            Ok(new_settings)
        })
    }

    pub fn router_proxy_status(&self) -> Result<RouterProxyStatus, String> {
        self.rt.block_on(async {
            let s = self.state().settings.read().await.clone();
            let fp = self.state().forward_proxy.lock().await;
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
        })
    }

    pub fn regenerate_api_key(&self) -> Result<AppSettings, String> {
        self.rt.block_on(async {
            let state = self.state();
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
            Ok(settings)
        })
    }

    pub fn query_request_logs(
        &self,
        limit: Option<usize>,
        search: Option<String>,
    ) -> Result<Vec<RequestLogEntry>, String> {
        self.state()
            .db
            .query_request_logs(limit.unwrap_or(150), search.as_deref())
    }

    pub fn query_app_logs(
        &self,
        limit: Option<usize>,
        level: Option<String>,
    ) -> Result<Vec<AppLogEntry>, String> {
        self.state()
            .db
            .query_app_logs(limit.unwrap_or(200), level.as_deref())
    }

    pub fn clear_logs(&self, kind: &str) -> Result<(), String> {
        self.state().db.clear_logs(kind)
    }

    pub fn usage_summary(&self, days: Option<i64>) -> Result<UsageSummary, String> {
        self.state().db.get_usage_summary(days.unwrap_or(30))
    }

    pub fn check_for_updates(&self, include_prereleases: bool) -> Result<AppUpdateInfo, String> {
        self.rt
            .block_on(crate::updater::check_for_updates(include_prereleases))
    }

    pub fn get_update_download_state(&self) -> Option<UpdateDownloadState> {
        self.rt
            .block_on(crate::updater::get_update_download_state())
    }

    /// Downloads and verifies an update without a Tauri window or event stream.
    pub fn download_update_headless(
        &self,
        asset_url: Option<String>,
        asset_name: Option<String>,
        asset_sha256_url: Option<String>,
        release_url: String,
        version: String,
    ) -> Result<UpdateDownloadState, String> {
        self.rt.block_on(crate::updater::download_update_headless(
            asset_url,
            asset_name,
            asset_sha256_url,
            release_url,
            version,
        ))
    }

    /// Runs the downloaded package. `true` means the caller must exit so the
    /// Windows update helper can replace the binaries and relaunch.
    pub fn install_downloaded_update_headless(&self) -> Result<(String, bool), String> {
        self.rt
            .block_on(crate::updater::install_downloaded_update_headless())
    }

    /// Stops listeners and proxy processes before process exit.
    pub fn shutdown(&self) {
        let _ = self.stop_proxy();
    }

    /// Data directory that holds `proxy.db` (exposed for diagnostics/tests).
    pub fn data_dir() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("com.pancakecreates.aiproxy")
    }
}
