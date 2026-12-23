//! Window-toolkit-free access to the proxy backend.
//!
//! The Tauri build drives `commands` through webview IPC and an [`AppHandle`]
//! for events, tray state and system-proxy hooks. The Rune UI lives in the same
//! process but has none of those, so this facade wraps the exact same
//! [`AppState`] behind synchronous methods. Events are intentionally dropped:
//! Rune state polls these getters and refreshes its own view from the result.

use crate::acp_client::{LogFn, StreamEvent};
use crate::commands::{self, AppState};
use crate::db::AppDb;
use crate::discovery::merge_antigravity_accounts;
pub use crate::acp_registry::{AcpRegistryAgentInfo, InstalledAcpBinary};
pub use crate::commands::{
    CustomAcpAuthStatus, CustomAcpLoginStart, ExternalProviderTestResult, GatewayConfigState,
    ProxyTestResult, RouterProxyStatus,
};
pub use crate::sysproxy::SystemProxyState;
pub use crate::types::{
    AccountQuotaReport, AntigravityAccountConfig, AppLogEntry, AppSettings, BackendHealthStatus,
    BackendKind, BackendModelEntry, ChatMessageRecord, ChatSummary, CustomAcpAgentConfig,
    DetectedRuntimes, DevinMode, ExternalApiFormat, ExternalManualModel, ExternalProviderConfig,
    IdentityMode, KiloFilterMode, OpenCodeFilterMode, ProcessModel, ProviderAccountConfig,
    ProviderProxyConfig, ProxyMode,
    ProxyRuntimeStatus, QuotaWindowInfo, RequestLogEntry, RouteAction, RouteRule, ShowToolsMode,
    SpeedMode, ThoughtLevel, UsageBucket, UsageSummary,
};
pub use crate::types::default_router_rules;
pub use crate::updater::{AppUpdateInfo, UpdateDownloadState};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex, RwLock};

#[derive(Clone, Debug)]
pub struct ChatStreamEvent {
    pub kind: &'static str,
    pub chunk: String,
}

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
        // Same as the Tauri setup: a previous run may have exited without
        // restoring WinINET, leaving the machine offline. Put the original
        // proxy configuration back before anything starts using the proxy.
        let _ = crate::sysproxy::restore_headless();

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Failed to start async runtime: {e}"))?;

        let data_dir = resolve_data_dir();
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

        // One-time move of installed CLIs, ACP agents and accounts from the
        // legacy OpenBot directory into %APPDATA%/AI-Proxy, same as the Tauri
        // setup (no webview events to emit here).
        {
            let st = state.clone();
            rt.spawn(async move {
                if let Err(e) = commands::migrate_legacy_openbot_data_headless(&st).await {
                    (st.log)(
                        "warn",
                        "migration",
                        &format!("Legacy OpenBot data migration failed: {e}"),
                    );
                }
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

    /// Persists settings and applies them without OS autostart or UI-event
    /// side effects. The router restarts only when it is running and
    /// `restart_if_running` is set, mirroring the Tauri command; on Windows the
    /// managed system proxy is reapplied for the new port/upstream so WinINET
    /// never points at a dead listener.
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
            #[cfg(target_os = "windows")]
            commands::reapply_system_proxy_after_settings(
                state,
                &new_settings,
                commands::SystemProxyScope::Headless,
            )
            .await;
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

    pub fn warm_up_backends(&self, force: bool) -> Result<Vec<BackendModelEntry>, String> {
        self.rt.block_on(async {
            let state = self.state();
            if force {
                state.router.rebuild_backends().await;
            }
            Ok(state.router.warm_up(force).await)
        })
    }

    pub fn warm_up_backend(
        &self,
        backend_key: &str,
        force: bool,
    ) -> Result<Vec<BackendModelEntry>, String> {
        self.rt
            .block_on(async { self.state().router.warm_up_one(backend_key, force).await })
    }

    pub fn update_chat_meta(
        &self,
        chat_id: &str,
        model_id: &str,
        protocol: &str,
        effort: &str,
        system_prompt: &str,
    ) -> Result<(), String> {
        self.state().db.update_chat_meta(
            chat_id,
            None,
            Some(model_id),
            Some(protocol),
            Some(effort),
            Some(system_prompt),
        )
    }

    pub fn rename_chat(&self, chat_id: &str, title: &str) -> Result<(), String> {
        self.state()
            .db
            .update_chat_meta(chat_id, Some(title), None, None, None, None)
    }

    pub fn stop_chat_generation(&self, chat_id: &str) -> Result<(), String> {
        self.rt.block_on(async {
            if let Some(cancel) = self.state().chat_cancels.lock().await.get(chat_id).cloned() {
                cancel.cancel();
            }
            Ok(())
        })
    }

    pub fn download_provider_runtime(&self, provider: &str) -> Result<String, String> {
        self.download_provider_runtime_with_progress(provider, |_, _| {})
    }

    /// Same as [`Facade::download_provider_runtime`], but reports install
    /// progress to `on_progress(message, percent)` (`percent` is 0..=100), the
    /// way the Tauri build emits `runtime-install-progress`.
    pub fn download_provider_runtime_with_progress<F>(
        &self,
        provider: &str,
        on_progress: F,
    ) -> Result<String, String>
    where
        F: FnMut(String, f32) + Send + 'static,
    {
        let path = self.rt.block_on(
            crate::runtime_installer::install_provider_runtime_with_progress(provider, on_progress),
        )?;
        (self.state().log)(
            "info",
            "installer",
            &format!("Installed CLI {provider}: {path}"),
        );
        Ok(path)
    }

    pub fn get_acp_registry(&self) -> Result<Vec<AcpRegistryAgentInfo>, String> {
        let proxy = self.settings()?.proxy_url;
        self.rt
            .block_on(crate::acp_registry::fetch_registry(proxy.as_deref()))
    }

    pub fn install_acp_registry_binary(&self, agent_id: &str) -> Result<InstalledAcpBinary, String> {
        self.install_acp_registry_binary_with_progress(agent_id, |_, _| {})
    }

    /// Same as [`Facade::install_acp_registry_binary`], but reports install
    /// progress to `on_progress(message, percent)` (`percent` is 0..=100), the
    /// way the Tauri build emits `runtime-install-progress` for
    /// `acp:<agent_id>`.
    pub fn install_acp_registry_binary_with_progress<F>(
        &self,
        agent_id: &str,
        on_progress: F,
    ) -> Result<InstalledAcpBinary, String>
    where
        F: FnMut(String, f32) + Send + 'static,
    {
        let proxy = self.settings()?.proxy_url;
        let result = self.rt.block_on(
            crate::acp_registry::install_binary_with_progress(
                proxy.as_deref(),
                agent_id,
                on_progress,
            ),
        )?;
        (self.state().log)(
            "info",
            "installer",
            &format!("ACP agent installed {agent_id}: {}", result.command),
        );
        Ok(result)
    }

    pub fn add_provider_account(
        &self,
        provider: &str,
        label: Option<String>,
    ) -> Result<ProviderAccountConfig, String> {
        self.rt
            .block_on(commands::facade_add_provider_account(
                &self.state,
                provider,
                label,
            ))
    }

    pub fn login_provider_account(
        &self,
        provider: &str,
        account_id: Option<String>,
    ) -> Result<String, String> {
        self.rt
            .block_on(commands::facade_login_provider_account(
                &self.state,
                provider,
                account_id,
            ))
    }

    pub fn remove_or_logout_account(
        &self,
        provider: &str,
        account_id: Option<String>,
        delete_files: bool,
    ) -> Result<(), String> {
        self.rt
            .block_on(commands::facade_remove_or_logout_account(
                &self.state,
                provider,
                account_id,
                delete_files,
            ))
    }

    pub fn regenerate_machine_ids(
        &self,
        provider: &str,
        account_id: &str,
    ) -> Result<usize, String> {
        self.rt
            .block_on(commands::facade_regenerate_machine_ids(
                &self.state,
                provider,
                account_id,
            ))
    }

    pub fn custom_acp_login_start(
        &self,
        agent_id: &str,
    ) -> Result<CustomAcpLoginStart, String> {
        self.rt
            .block_on(commands::facade_custom_acp_login_start(
                &self.state,
                agent_id,
                None,
            ))
    }

    pub fn custom_acp_auth_status(
        &self,
        agent_id: &str,
    ) -> Result<CustomAcpAuthStatus, String> {
        self.rt
            .block_on(commands::facade_custom_acp_auth_status(
                &self.state,
                agent_id,
            ))
    }

    pub fn custom_acp_logout(&self, agent_id: &str) -> Result<(), String> {
        self.rt
            .block_on(commands::facade_custom_acp_logout(&self.state, agent_id))
    }

    pub fn test_external_provider(
        &self,
        config: ExternalProviderConfig,
    ) -> Result<ExternalProviderTestResult, String> {
        self.rt
            .block_on(commands::facade_test_external_provider(&self.state, config))
    }

    pub fn test_proxy_connection(
        &self,
        proxy_url: String,
        provider: Option<String>,
    ) -> Result<ProxyTestResult, String> {
        self.rt
            .block_on(commands::facade_test_proxy_connection(proxy_url, provider))
    }

    pub fn system_proxy_state(&self) -> SystemProxyState {
        crate::sysproxy::get_state_headless()
    }

    pub fn apply_system_proxy(&self, proxy_url: &str) -> Result<SystemProxyState, String> {
        let effective = self.rt.block_on(async {
            let state = self.state();
            let fp = state.forward_proxy.lock().await;
            let s = state.settings.read().await;
            if fp.shutdown_tx.is_some() && s.router_proxy_enabled {
                format!("http://127.0.0.1:{}", s.router_proxy_port)
            } else {
                proxy_url.to_string()
            }
        });
        crate::sysproxy::apply_headless(&effective)
    }

    pub fn restore_system_proxy(&self) -> Result<SystemProxyState, String> {
        crate::sysproxy::restore_headless()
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

    pub fn accounts_and_quotas(&self) -> Result<Vec<AccountQuotaReport>, String> {
        self.rt.block_on(async {
            let s = self.state().settings.read().await.clone();
            let reports = commands::collect_quota_reports(&s).await;
            self.state().router.store_quota_snapshots(&reports).await;
            Ok(reports)
        })
    }

    pub fn detect_runtimes(&self) -> Result<DetectedRuntimes, String> {
        self.rt.block_on(async {
            let s = self.state().settings.read().await.clone();
            Ok(crate::discovery::detect_all_runtimes(&s))
        })
    }

    /// Writes/merges the local client config for `claude`, `codex` or `opencode`.
    pub fn write_gateway_config(
        &self,
        gateway: &str,
        model: Option<&str>,
    ) -> Result<String, String> {
        self.rt.block_on(commands::write_gateway_config_for(
            &self.state,
            gateway,
            model,
        ))
    }

    /// Checks whether the client config exists and already contains AI Proxy.
    pub fn gateway_config_state(&self, gateway: &str) -> GatewayConfigState {
        dirs::home_dir()
            .map(|home| commands::gateway_config_state_for(&home, gateway))
            .unwrap_or(GatewayConfigState::Missing)
    }

    /// Removes AI Proxy entries from the client config; deletes the file when nothing is left.
    pub fn remove_gateway_config(&self, gateway: &str) -> Result<String, String> {
        let home = dirs::home_dir().ok_or("Home directory not found")?;
        commands::remove_gateway_config_for(&home, gateway)
    }

    pub fn list_chats(&self) -> Result<Vec<ChatSummary>, String> {
        self.state().db.list_chats()
    }

    pub fn create_chat(
        &self,
        title: String,
        model_id: String,
        protocol: String,
        effort: String,
        system_prompt: String,
    ) -> Result<ChatSummary, String> {
        let now = chrono::Utc::now().to_rfc3339();
        let chat = ChatSummary {
            id: uuid::Uuid::new_v4().to_string(),
            title: if title.trim().is_empty() {
                "New test chat".into()
            } else {
                title
            },
            model_id,
            protocol,
            effort,
            system_prompt,
            created_at: now.clone(),
            updated_at: now,
            message_count: 0,
        };
        self.state().db.create_chat(&chat)?;
        Ok(chat)
    }

    pub fn delete_chat(&self, chat_id: &str) -> Result<(), String> {
        self.state().db.delete_chat(chat_id)
    }

    pub fn get_chat_messages(&self, chat_id: &str) -> Result<Vec<ChatMessageRecord>, String> {
        self.state().db.get_chat_messages(chat_id)
    }

    /// Sends a test-chat message through the router and persists both messages.
    /// Stream chunks can be observed through `on_event`.
    pub fn send_chat_message(
        &self,
        chat_id: &str,
        content: &str,
        model_id: &str,
        effort: &str,
        protocol: &str,
        system_prompt: &str,
        on_event: Option<Arc<dyn Fn(ChatStreamEvent) + Send + Sync>>,
    ) -> Result<ChatMessageRecord, String> {
        let content = content.trim().to_string();
        if content.is_empty() {
            return Err("Empty message".into());
        }
        let state = self.state();
        let chats = state.db.list_chats()?;
        if !chats.iter().any(|c| c.id == chat_id) {
            return Err("Chat not found".into());
        }
        let _ = state.db.update_chat_meta(
            chat_id,
            None,
            Some(model_id),
            Some(protocol),
            Some(effort),
            Some(system_prompt),
        );

        let started = std::time::Instant::now();
        let now = chrono::Utc::now().to_rfc3339();
        let user_msg = ChatMessageRecord {
            id: uuid::Uuid::new_v4().to_string(),
            chat_id: chat_id.to_string(),
            role: "user".into(),
            content: content.clone(),
            thinking: String::new(),
            model_id: Some(model_id.to_string()),
            effort: Some(effort.to_string()),
            input_tokens: 0,
            output_tokens: 0,
            latency_ms: 0,
            cost_usd: 0.0,
            usage_source: "none".into(),
            created_at: now,
        };
        state.db.insert_chat_message(&user_msg)?;

        let history = state.db.get_chat_messages(chat_id)?;
        let norm_messages: Vec<crate::types::NormalizedMessage> = history
            .iter()
            .map(|m| crate::types::NormalizedMessage {
                role: m.role.clone(),
                text: m.content.clone(),
                images: Vec::new(),
                ..Default::default()
            })
            .collect();

        let requested_effort = crate::models::normalize_effort_value(Some(effort));
        let unified = crate::types::UnifiedTurnRequest {
            model: Some(model_id.to_string()),
            system: system_prompt.to_string(),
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

        let cancel = crate::cancel::CancelToken::new();
        self.rt
            .block_on(async { state.chat_cancels.lock().await.insert(chat_id.to_string(), cancel.clone()) });

        let (tx, mut rx) = mpsc::unbounded_channel::<StreamEvent>();
        let partial = Arc::new(Mutex::new(crate::types::PartialUsage::default()));
        let partial_stream = partial.clone();
        let stream_task = self.rt.spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    StreamEvent::Thinking(chunk) => {
                        partial_stream.lock().await.note_streamed_text(chunk.len());
                        if let Some(cb) = &on_event {
                            cb(ChatStreamEvent {
                                kind: "thinking",
                                chunk,
                            });
                        }
                    }
                    StreamEvent::Text(chunk) => {
                        partial_stream.lock().await.note_streamed_text(chunk.len());
                        if let Some(cb) = &on_event {
                            cb(ChatStreamEvent {
                                kind: "text",
                                chunk,
                            });
                        }
                    }
                    StreamEvent::ToolUse { name, input_json, .. } => {
                        partial_stream.lock().await.note_streamed_text(input_json.len());
                        if let Some(cb) = &on_event {
                            cb(ChatStreamEvent {
                                kind: "text",
                                chunk: format!("\n\n[Tool Call: {name}]\n{input_json}"),
                            });
                        }
                    }
                    StreamEvent::Usage {
                        input_tokens,
                        output_tokens,
                        cache_read_tokens,
                        acu,
                    } => {
                        partial_stream
                            .lock()
                            .await
                            .note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                    }
                    StreamEvent::ThinkingSignature(_) => {}
                }
            }
        });

        let (turn_res, partial) = self.rt.block_on(async {
            let res = state
                .router
                .run_turn(unified, Some(tx), Some(cancel))
                .await;
            state.chat_cancels.lock().await.remove(chat_id);
            let _ = stream_task.await;
            let partial = *partial.lock().await;
            (res, partial)
        });
        let s = self.rt.block_on(async { state.settings.read().await.clone() });

        match turn_res {
            Ok(out) => {
                let res = out.turn;
                let bkey = out.backend_key;
                let blabel = out.backend_label;
                let bkind = out.backend_kind;
                let eff = out.effective_effort;
                let in_tok = if res.usage.input_tokens > 0 {
                    res.usage.input_tokens
                } else {
                    crate::pricing::estimate_tokens_from_chars(est_chars)
                };
                let out_tok = if res.usage.output_tokens > 0 {
                    res.usage.output_tokens
                } else {
                    crate::pricing::estimate_tokens_from_chars(
                        res.assistant_text.len() + res.thinking_text.len(),
                    )
                };
                let (cost_usd, eq_usd) = crate::pricing::calculate_costs(
                    &s,
                    bkind,
                    &res.model_id,
                    in_tok,
                    out_tok,
                    res.usage.cache_read_tokens,
                );
                let latency_ms = started.elapsed().as_millis() as u64;
                let src = if res.usage.measured { "measured" } else { "estimated" }.to_string();

                let _ = state.db.insert_request_log(&RequestLogEntry {
                    id: 0,
                    created_at: chrono::Utc::now().to_rfc3339(),
                    request_id: format!("chat_{}", uuid::Uuid::new_v4().simple()),
                    protocol: format!("sandbox-{protocol}"),
                    method: "CHAT".into(),
                    path: "/sandbox".into(),
                    model: model_id.to_string(),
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
                    chat_id: chat_id.to_string(),
                    role: "assistant".into(),
                    content: res.assistant_text,
                    thinking: res.thinking_text,
                    model_id: Some(res.model_id),
                    effort: Some(effort.to_string()),
                    input_tokens: in_tok,
                    output_tokens: out_tok,
                    latency_ms,
                    cost_usd,
                    usage_source: src,
                    created_at: chrono::Utc::now().to_rfc3339(),
                };
                state.db.insert_chat_message(&reply)?;
                Ok(reply)
            }
            Err(err) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let backend_started = err.backend_key.is_some();
                let (in_tok, out_tok, cache_tok, acu, usage_source) =
                    crate::pricing::error_turn_counters(
                        backend_started,
                        err.cancelled,
                        &partial,
                        est_chars,
                    );
                let (cost_usd, eq_usd) = err
                    .backend_kind
                    .map(|kind| {
                        crate::pricing::calculate_costs(
                            &s,
                            kind,
                            err.resolved_model.as_deref().unwrap_or(model_id),
                            in_tok,
                            out_tok,
                            cache_tok,
                        )
                    })
                    .unwrap_or((0.0, 0.0));
                let _ = state.db.insert_request_log(&RequestLogEntry {
                    id: 0,
                    created_at: chrono::Utc::now().to_rfc3339(),
                    request_id: format!("chat_{}", uuid::Uuid::new_v4().simple()),
                    protocol: format!("sandbox-{protocol}"),
                    method: "CHAT".into(),
                    path: "/sandbox".into(),
                    model: model_id.to_string(),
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

    pub fn autostart_enabled() -> bool {
        #[cfg(target_os = "windows")]
        {
            use windows_registry::CURRENT_USER;
            CURRENT_USER
                .open(r"Software\Microsoft\Windows\CurrentVersion\Run")
                .ok()
                .and_then(|k| k.get_string("AI Proxy").ok())
                .is_some_and(|v| !v.trim().is_empty())
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub fn set_autostart(enabled: bool) -> Result<bool, String> {
        #[cfg(target_os = "windows")]
        {
            use windows_registry::CURRENT_USER;
            let key = CURRENT_USER
                .create(r"Software\Microsoft\Windows\CurrentVersion\Run")
                .map_err(|e| format!("Failed to open Run registry key: {e}"))?;
            if enabled {
                let exe = std::env::current_exe()
                    .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
                let launcher = exe
                    .parent()
                    .and_then(|vdir| vdir.parent())
                    .filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("versions")))
                    .and_then(|versions_dir| versions_dir.parent())
                    .map(|root| root.join("ai-proxy-desktop.exe"))
                    .filter(|p| p.exists())
                    .unwrap_or(exe);
                let cmd = format!("\"{}\" --minimized", launcher.display());
                key.set_string("AI Proxy", &cmd)
                    .map_err(|e| format!("Failed to write autostart value: {e}"))?;
                Ok(true)
            } else {
                let _ = key.remove_value("AI Proxy");
                Ok(false)
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = enabled;
            Ok(false)
        }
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

    /// Stops listeners, restores the Windows system proxy if managed, and stops proxy processes
    /// before process exit. Safe to call more than once.
    pub fn shutdown(&self) {
        if crate::sysproxy::get_state_headless().applied_by_us {
            let _ = crate::sysproxy::restore_headless();
        }
        let _ = self.stop_proxy();
    }

    /// Data directory that holds `proxy.db` (exposed for diagnostics/tests).
    pub fn data_dir() -> PathBuf {
        resolve_data_dir()
    }
}

fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("AI_PROXY_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("com.pancakecreates.aiproxy")
}
