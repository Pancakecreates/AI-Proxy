//! Application state and the window-free async bridge to the proxy backend.

use ai_proxy_desktop_lib::facade::{
    AccountQuotaReport, AcpRegistryAgentInfo, AppLogEntry, AppSettings, AppUpdateInfo,
    BackendHealthStatus, BackendKind, BackendModelEntry, ChatMessageRecord, ChatStreamEvent,
    ChatSummary, CustomAcpAgentConfig, CustomAcpAuthStatus, CustomAcpLoginStart, DetectedRuntimes,
    ExternalApiFormat, ExternalManualModel, ExternalProviderConfig, Facade, GatewayConfigState,
    IdentityMode, InstalledAcpBinary, ProxyMode, ProxyRuntimeStatus, QuotaWindowInfo,
    RequestLogEntry, RouteAction, RouteRule, SystemProxyState, UpdateDownloadState, UsageSummary,
};
use rune::{CloseResponse, Latest, TextEdit, Tx, Waker};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

pub(crate) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tab {
    Overview,
    Chat,
    Models,
    Accounts,
    Usage,
    Logs,
    Settings,
}

impl Tab {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Overview => "Шлюзы",
            Self::Chat => "Плейграунд",
            Self::Models => "Модели",
            Self::Accounts => "Аккаунты и CLI",
            Self::Usage => "Траты",
            Self::Logs => "Логи",
            Self::Settings => "Настройки",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LogsTab {
    Requests,
    App,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProxyOp {
    Start,
    Stop,
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsOp {
    Save,
    SaveModels,
    RegenerateKey,
}

#[derive(Default)]
pub(crate) struct Busy {
    pub status: bool,
    pub models: bool,
    pub logs: bool,
    pub usage: bool,
    pub accounts: bool,
    pub chat_send: bool,
    pub action: bool,
    pub saving: bool,
    pub regenerating_key: bool,
    pub update_check: bool,
    pub update_download: bool,
    pub update_install: bool,
}

pub(crate) struct DownloadRequest {
    pub asset_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_sha256_url: Option<String>,
    pub release_url: String,
    pub version: String,
}

#[derive(Clone)]
pub(crate) struct AcpLoginFlowState {
    pub phase: String,
    pub verification_url: Option<String>,
    pub code: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
}

impl Default for AcpLoginFlowState {
    fn default() -> Self {
        Self {
            phase: "starting".to_string(),
            verification_url: None,
            code: None,
            message: None,
            error: None,
        }
    }
}

pub(crate) enum AccountAction {
    AddProvider {
        provider: String,
    },
    LoginProvider {
        provider: String,
        account_id: Option<String>,
    },
    RemoveProvider {
        provider: String,
        account_id: Option<String>,
        delete_files: bool,
    },
    RegenerateMachine {
        provider: String,
        account_id: String,
    },
    DownloadRuntime {
        provider: String,
    },
    InstallRegistryAgent {
        agent: AcpRegistryAgentInfo,
    },
    AcpLoginStart {
        agent_id: String,
    },
    AcpLogout {
        agent_id: String,
    },
}

pub(crate) enum SysProxyAction {
    Apply(String),
    Restore,
}

pub(crate) enum AccountOutcome {
    Message(String),
    AddedProvider {
        provider: String,
        account_id: String,
        label: String,
    },
    InstalledAcp {
        agent: AcpRegistryAgentInfo,
        binary: InstalledAcpBinary,
    },
    AcpLoginStarted {
        agent_id: String,
        start: CustomAcpLoginStart,
    },
}

#[derive(Default)]
pub(crate) struct TrayPopupState {
    pub open: bool,
    pub auto_download_update: bool,
    pub checked_update: bool,
    pub anchor: Option<[i32; 4]>,
    pub height: f32,
}

#[derive(Default)]
pub(crate) struct ChatStreamBuffer {
    pub text: String,
    pub thinking: String,
    pub rev: u64,
}

pub(crate) struct ChatSendRequest {
    pub chat_id: String,
    pub content: String,
    pub model_id: String,
    pub effort: String,
    pub protocol: String,
    pub system_prompt: String,
    pub on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync>,
}

#[derive(Clone)]
pub(crate) struct ChatAttachment {
    pub name: String,
    pub size: u64,
    pub content: Option<String>,
}

#[derive(Clone)]
pub(crate) struct QueuedChatMessage {
    pub chat_id: String,
    pub content: String,
    pub model_id: String,
    pub effort: String,
    pub protocol: String,
    pub system_prompt: String,
}

pub(crate) struct ChatSnapshot {
    pub chats: Vec<ChatSummary>,
    pub active_chat_id: Option<String>,
    pub messages: Vec<ChatMessageRecord>,
}

pub(crate) struct State {
    pub facade: Option<std::sync::Arc<Facade>>,
    pub main_handle: Option<rune::AppHandle<State>>,
    pub popup_handle: Option<rune::WindowHandle>,
    pub headless: bool,
    pub shutting_down: bool,
    pub tray_popup: TrayPopupState,
    pub fatal_error: Option<String>,
    pub tab: Tab,
    pub logs_tab: LogsTab,

    pub settings: AppSettings,
    pub draft: AppSettings,
    pub host_input: TextEdit,
    pub anthropic_port_input: TextEdit,
    pub openai_port_input: TextEdit,
    pub api_key_input: TextEdit,
    pub cwd_input: TextEdit,
    pub request_timeout_min_input: TextEdit,
    pub max_sessions_input: TextEdit,
    pub idle_ttl_min_input: TextEdit,
    pub xai_key_input: TextEdit,
    pub proxy_url_input: TextEdit,
    pub router_port_input: TextEdit,
    pub router_new_rule_input: TextEdit,
    pub router_rule_inputs: Vec<TextEdit>,
    pub opencode_providers_input: TextEdit,
    pub model_map_input: TextEdit,
    pub provider_proxy_inputs: HashMap<String, TextEdit>,
    pub proxy_test_message: Option<(bool, String)>,
    pub external_test_message: Option<(bool, String)>,
    pub ext_edit_id: Option<String>,
    pub ext_name_input: TextEdit,
    pub ext_base_url_input: TextEdit,
    pub ext_api_key_input: TextEdit,
    pub ext_models_input: TextEdit,
    pub ext_proxy_url_input: TextEdit,
    pub ext_max_tokens_input: TextEdit,
    pub ext_headers_input: TextEdit,
    pub ext_format: ExternalApiFormat,
    pub ext_proxy_mode: ProxyMode,
    pub ext_conversation_memory: bool,
    pub ext_free_only: bool,
    pub system_proxy_state: Option<SystemProxyState>,
    pub model_search: TextEdit,
    pub model_backend_filter: String,
    pub copied_model: Option<String>,
    pub log_search: TextEdit,
    pub log_level_filter: String,
    pub expanded_request_id: Option<i64>,
    pub chat_input: TextEdit,
    pub chat_system_prompt: TextEdit,
    pub chat_model_search: TextEdit,
    pub chat_model: String,
    pub chat_effort: String,
    pub chat_protocol: String,
    pub chat_show_system: bool,
    pub chat_picker_open: bool,
    /// Key of the currently open dropdown select (settings and chat share one overlay slot).
    pub open_select: Option<String>,
    pub chat_stream: Arc<StdMutex<ChatStreamBuffer>>,
    pub chat_stream_seen: u64,
    pub chat_stream_text: String,
    pub chat_stream_thinking: String,
    pub chat_generating_chat_id: Option<String>,
    pub chat_open_thinking: HashMap<String, bool>,
    pub stream_waker: Option<Waker>,
    pub warming_up: bool,
    pub warming_backend: Option<String>,
    pub autostart_enabled: bool,
    pub confirm_regenerate_key: bool,
    pub confirm_clear_logs: bool,
    pub confirm_delete_chat: Option<String>,
    pub copied_link: Option<&'static str>,
    pub gateway_busy: Option<&'static str>,
    pub gateway_message: Option<(bool, String)>,
    pub gateway_configs: HashMap<&'static str, GatewayConfigState>,

    pub status: Option<ProxyRuntimeStatus>,
    pub status_error: Option<String>,
    pub models: Vec<BackendModelEntry>,
    pub models_error: Option<String>,
    pub request_logs: Vec<RequestLogEntry>,
    pub app_logs: Vec<AppLogEntry>,
    pub logs_error: Option<String>,
    pub usage: Option<UsageSummary>,
    pub usage_days: i64,
    pub runtimes: Option<DetectedRuntimes>,
    pub accounts: Vec<AccountQuotaReport>,
    pub accounts_error: Option<String>,
    pub accounts_feedback: Option<(bool, String)>,
    pub account_busy: Option<String>,
    pub confirm_account_action: Option<String>,
    pub acp_registry: Vec<AcpRegistryAgentInfo>,
    pub acp_registry_error: Option<String>,
    pub acp_registry_loaded: bool,
    pub acp_registry_loading: bool,
    pub acp_install_progress: HashMap<String, (String, f32)>,
    pub runtime_install_progress: HashMap<String, (String, f32)>,
    pub install_progress: Arc<StdMutex<HashMap<String, (String, f32)>>>,
    pub acp_registry_search: TextEdit,
    pub acp_auth: HashMap<String, CustomAcpAuthStatus>,
    pub acp_login: HashMap<String, AcpLoginFlowState>,
    pub acp_form_open: bool,
    pub acp_new_name: TextEdit,
    pub acp_new_command: TextEdit,
    pub acp_new_args: TextEdit,
    pub acp_new_cwd: TextEdit,
    pub acp_new_env: TextEdit,
    pub acp_new_auth: TextEdit,
    pub chats: Vec<ChatSummary>,
    pub active_chat_id: Option<String>,
    pub chat_messages: Vec<ChatMessageRecord>,
    pub chat_error: Option<String>,
    pub chat_renaming: bool,
    pub chat_title_input: TextEdit,
    pub chat_attachments: Vec<ChatAttachment>,
    pub chat_queue: VecDeque<QueuedChatMessage>,
    pub chat_pending_send: Option<QueuedChatMessage>,
    pub chat_export_message: Option<(bool, String)>,

    pub update_info: Option<AppUpdateInfo>,
    pub update_download: Option<UpdateDownloadState>,
    pub update_message: Option<String>,
    pub update_error: Option<String>,
    pub settings_message: Option<(bool, String)>,
    pub action_error: Option<String>,
    pub busy: Busy,

    pub latest_status: Latest<Result<ProxyRuntimeStatus, String>>,
    pub latest_models: Latest<Result<Vec<BackendModelEntry>, String>>,
    pub latest_req_logs: Latest<Result<Vec<RequestLogEntry>, String>>,
    pub latest_app_logs: Latest<Result<Vec<AppLogEntry>, String>>,
    pub latest_usage: Latest<Result<UsageSummary, String>>,
    pub latest_accounts: Latest<Result<(DetectedRuntimes, Vec<AccountQuotaReport>), String>>,
    pub latest_account_action: Latest<(AccountAction, Result<AccountOutcome, String>)>,
    pub latest_acp_registry: Latest<Result<Vec<AcpRegistryAgentInfo>, String>>,
    pub latest_acp_auth: Latest<Result<HashMap<String, CustomAcpAuthStatus>, String>>,
    pub latest_proxy_test: Latest<Result<String, String>>,
    pub latest_external_test: Latest<Result<String, String>>,
    pub latest_system_proxy: Latest<(SysProxyAction, Result<SystemProxyState, String>)>,
    pub latest_chats: Latest<Result<ChatSnapshot, String>>,
    pub latest_chat_send: Latest<Result<ChatMessageRecord, String>>,
    pub latest_gateway: Latest<(String, Result<String, String>)>,
    pub latest_gateway_remove: Latest<(String, Result<String, String>)>,
    pub latest_proxy_action: Latest<(ProxyOp, Result<ProxyRuntimeStatus, String>)>,
    pub latest_settings_action: Latest<(SettingsOp, Result<AppSettings, String>)>,
    pub latest_update_check: Latest<Result<AppUpdateInfo, String>>,
    pub latest_download: Latest<Result<UpdateDownloadState, String>>,
    pub latest_install: Latest<Result<(String, bool), String>>,
}

impl State {
    pub(crate) fn new(
        facade: Option<std::sync::Arc<Facade>>,
        fatal_error: Option<String>,
        headless: bool,
    ) -> Self {
        let settings = facade
            .as_ref()
            .and_then(|f| f.settings().ok())
            .unwrap_or_default();
        let draft = settings.clone();
        let gateway_configs = gateway_configs_snapshot(facade.as_ref());
        Self {
            facade,
            main_handle: None,
            popup_handle: None,
            headless,
            shutting_down: false,
            tray_popup: TrayPopupState::default(),
            fatal_error,
            tab: Tab::Overview,
            logs_tab: LogsTab::Requests,
            host_input: TextEdit::new(settings.host.clone()),
            anthropic_port_input: TextEdit::new(settings.anthropic_port.to_string()),
            openai_port_input: TextEdit::new(settings.openai_port.to_string()),
            api_key_input: TextEdit::new(settings.api_key.clone().unwrap_or_default()),
            cwd_input: TextEdit::new(settings.cwd.clone()),
            request_timeout_min_input: TextEdit::new(
                ((settings.request_timeout_ms / 60_000).max(1)).to_string(),
            ),
            max_sessions_input: TextEdit::new(settings.max_sessions.max(1).to_string()),
            idle_ttl_min_input: TextEdit::new(
                ((settings.idle_session_ttl_ms / 60_000).max(1)).to_string(),
            ),
            xai_key_input: TextEdit::new(settings.xai_api_key.clone().unwrap_or_default()),
            proxy_url_input: TextEdit::new(settings.proxy_url.clone().unwrap_or_default()),
            router_port_input: TextEdit::new(settings.router_proxy_port.to_string()),
            router_new_rule_input: TextEdit::new(""),
            router_rule_inputs: settings
                .router_rules
                .iter()
                .map(|r| TextEdit::new(r.pattern.clone()))
                .collect(),
            opencode_providers_input: TextEdit::new(settings.opencode_providers.join(", ")),
            model_map_input: TextEdit::new(serialize_model_map(&settings.model_map)),
            provider_proxy_inputs: build_provider_proxy_inputs(&settings),
            proxy_test_message: None,
            external_test_message: None,
            ext_edit_id: None,
            ext_name_input: TextEdit::new(""),
            ext_base_url_input: TextEdit::new(""),
            ext_api_key_input: TextEdit::new(""),
            ext_models_input: TextEdit::new(""),
            ext_proxy_url_input: TextEdit::new(""),
            ext_max_tokens_input: TextEdit::new(""),
            ext_headers_input: TextEdit::new(""),
            ext_format: ExternalApiFormat::Openai,
            ext_proxy_mode: ProxyMode::Inherit,
            ext_conversation_memory: false,
            ext_free_only: false,
            system_proxy_state: None,
            model_search: TextEdit::new(""),
            model_backend_filter: "all".to_string(),
            copied_model: None,
            log_search: TextEdit::new(""),
            log_level_filter: "all".to_string(),
            expanded_request_id: None,
            chat_input: TextEdit::new(""),
            chat_system_prompt: TextEdit::new(""),
            chat_model_search: TextEdit::new(""),
            chat_model: String::new(),
            chat_effort: "high".to_string(),
            chat_protocol: "anthropic".to_string(),
            chat_show_system: false,
            chat_picker_open: false,
            chat_renaming: false,
            chat_title_input: TextEdit::new(""),
            chat_attachments: Vec::new(),
            chat_queue: VecDeque::new(),
            chat_pending_send: None,
            chat_export_message: None,
            open_select: None,
            chat_stream: Arc::new(StdMutex::new(ChatStreamBuffer::default())),
            chat_stream_seen: 0,
            chat_stream_text: String::new(),
            chat_stream_thinking: String::new(),
            chat_generating_chat_id: None,
            chat_open_thinking: HashMap::new(),
            stream_waker: None,
            warming_up: false,
            warming_backend: None,
            autostart_enabled: !headless && Facade::autostart_enabled(),
            confirm_regenerate_key: false,
            confirm_clear_logs: false,
            confirm_delete_chat: None,
            copied_link: None,
            gateway_busy: None,
            gateway_message: None,
            gateway_configs,
            settings,
            draft,
            status: None,
            status_error: None,
            models: Vec::new(),
            models_error: None,
            request_logs: Vec::new(),
            app_logs: Vec::new(),
            logs_error: None,
            usage: None,
            usage_days: 30,
            runtimes: None,
            accounts: Vec::new(),
            accounts_error: None,
            accounts_feedback: None,
            account_busy: None,
            confirm_account_action: None,
            acp_registry: Vec::new(),
            acp_registry_error: None,
            acp_registry_loaded: false,
            acp_registry_loading: false,
            acp_install_progress: HashMap::new(),
            runtime_install_progress: HashMap::new(),
            install_progress: Arc::new(StdMutex::new(HashMap::new())),
            acp_registry_search: TextEdit::new(""),
            acp_auth: HashMap::new(),
            acp_login: HashMap::new(),
            acp_form_open: false,
            acp_new_name: TextEdit::new(""),
            acp_new_command: TextEdit::new(""),
            acp_new_args: TextEdit::new("acp"),
            acp_new_cwd: TextEdit::new(""),
            acp_new_env: TextEdit::new(""),
            acp_new_auth: TextEdit::new(""),
            chats: Vec::new(),
            active_chat_id: None,
            chat_messages: Vec::new(),
            chat_error: None,
            update_info: None,
            update_download: None,
            update_message: None,
            update_error: None,
            settings_message: None,
            action_error: None,
            busy: Busy::default(),
            latest_status: Latest::default(),
            latest_models: Latest::default(),
            latest_req_logs: Latest::default(),
            latest_app_logs: Latest::default(),
            latest_usage: Latest::default(),
            latest_accounts: Latest::default(),
            latest_account_action: Latest::default(),
            latest_acp_registry: Latest::default(),
            latest_acp_auth: Latest::default(),
            latest_proxy_test: Latest::default(),
            latest_external_test: Latest::default(),
            latest_system_proxy: Latest::default(),
            latest_chats: Latest::default(),
            latest_chat_send: Latest::default(),
            latest_gateway: Latest::default(),
            latest_gateway_remove: Latest::default(),
            latest_proxy_action: Latest::default(),
            latest_settings_action: Latest::default(),
            latest_update_check: Latest::default(),
            latest_download: Latest::default(),
            latest_install: Latest::default(),
        }
    }

    pub(crate) fn sync_inputs(&mut self, s: &AppSettings) {
        self.host_input = TextEdit::new(s.host.clone());
        self.anthropic_port_input = TextEdit::new(s.anthropic_port.to_string());
        self.openai_port_input = TextEdit::new(s.openai_port.to_string());
        self.api_key_input = TextEdit::new(s.api_key.clone().unwrap_or_default());
        self.cwd_input = TextEdit::new(s.cwd.clone());
        self.request_timeout_min_input =
            TextEdit::new(((s.request_timeout_ms / 60_000).max(1)).to_string());
        self.max_sessions_input = TextEdit::new(s.max_sessions.max(1).to_string());
        self.idle_ttl_min_input =
            TextEdit::new(((s.idle_session_ttl_ms / 60_000).max(1)).to_string());
        self.xai_key_input = TextEdit::new(s.xai_api_key.clone().unwrap_or_default());
        self.proxy_url_input = TextEdit::new(s.proxy_url.clone().unwrap_or_default());
        self.router_port_input = TextEdit::new(s.router_proxy_port.to_string());
        self.router_rule_inputs = s
            .router_rules
            .iter()
            .map(|r| TextEdit::new(r.pattern.clone()))
            .collect();
        self.opencode_providers_input = TextEdit::new(s.opencode_providers.join(", "));
        self.model_map_input = TextEdit::new(serialize_model_map(&s.model_map));
        self.provider_proxy_inputs = build_provider_proxy_inputs(s);
        self.external_test_message = None;
    }
}

pub(crate) const CLI_PROXY_PROVIDERS: &[(&str, &str, &str)] = &[
    ("devin", "Devin", "devin"),
    ("antigravity", "Antigravity", "gemini"),
    ("opencode", "OpenCode", "opencode"),
    ("grok", "Grok Build", "grok"),
    ("codex", "Codex", "openai"),
    ("copilot", "GitHub Copilot", "copilot"),
    ("cline", "Cline", "cline"),
    ("mistral", "Mistral Vibe", "mistral"),
    ("kimi", "Kimi", "kimi"),
    ("hermes", "Hermes", "hermes"),
    ("claude", "Claude Code", "claude"),
    ("custom", "Custom ACP", "agent"),
];

pub(crate) fn serialize_model_map(map: &HashMap<String, String>) -> String {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    keys.into_iter()
        .map(|k| format!("{k} = {}", map[k]))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn parse_model_map(raw: &str) -> (HashMap<String, String>, usize) {
    let mut map = HashMap::new();
    let mut invalid = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((from, to)) = trimmed.split_once('=') else {
            invalid += 1;
            continue;
        };
        let from = from.trim();
        let to = to.trim();
        if from.is_empty() || to.is_empty() {
            invalid += 1;
            continue;
        }
        map.insert(from.to_string(), to.to_string());
    }
    (map, invalid)
}

fn build_provider_proxy_inputs(settings: &AppSettings) -> HashMap<String, TextEdit> {
    let mut inputs = HashMap::new();
    for (key, _, _) in CLI_PROXY_PROVIDERS {
        let url = settings
            .provider_proxies
            .get(*key)
            .and_then(|p| p.proxy_url.clone())
            .unwrap_or_default();
        inputs.insert((*key).to_string(), TextEdit::new(url));
    }
    let mut account_keys: Vec<String> = settings
        .provider_accounts
        .iter()
        .flat_map(|(provider, list)| {
            list.iter()
                .map(move |a| format!("{provider}:{}", a.id))
        })
        .collect();
    for a in &settings.antigravity_accounts {
        let key = format!("antigravity:{}", a.id);
        if !account_keys.contains(&key) {
            account_keys.push(key);
        }
    }
    for key in account_keys {
        let url = settings
            .provider_proxies
            .get(&key)
            .and_then(|p| p.proxy_url.clone())
            .unwrap_or_default();
        inputs.insert(key, TextEdit::new(url));
    }
    inputs
}

fn demo_model(
    display: &str,
    id: &str,
    backend: &str,
    kind: BackendKind,
    free: bool,
    context: u64,
) -> BackendModelEntry {
    BackendModelEntry {
        id: id.to_string(),
        name: id.to_string(),
        display_name: display.to_string(),
        gateway_id: id.to_string(),
        supports_images: true,
        description: String::new(),
        backend_key: kind.as_str().to_string(),
        backend_kind: kind,
        backend_label: backend.to_string(),
        native_id: id.to_string(),
        qualified_id: format!("{}/{id}", kind.as_str()),
        brand: kind.as_str().to_string(),
        max_input_tokens: context,
        max_tokens: 32_000,
        supported_efforts: Vec::new(),
        supported_speeds: Vec::new(),
        is_free: free,
        context_inferred: false,
    }
}

/// Populates a representative scene for screenshots and layout checks.
pub(crate) fn apply_demo(s: &mut State) {
    let mut settings = AppSettings::default();
    settings.api_key = Some("aipx_demo_7f3c9a12b4d8e6f0a1c2b3d4e5f60718".to_string());
    settings.receive_beta_updates = true;
    settings.theme = "dark".to_string();
    settings.language = "ru".to_string();
    s.gateway_configs = gateway_configs_snapshot(None);
    s.gateway_message = None;
    s.sync_inputs(&settings);
    s.draft = settings.clone();
    s.settings = settings;
    s.fatal_error = None;
    s.status = Some(ProxyRuntimeStatus {
        running: true,
        starting: false,
        anthropic_url: Some("http://127.0.0.1:8787".to_string()),
        openai_url: Some("http://127.0.0.1:8788/v1".to_string()),
        models_count: 5,
        active_sessions: 2,
        backends: vec![
            BackendHealthStatus {
                key: "codex".into(),
                kind: BackendKind::Codex,
                label: "Codex".into(),
                ready: true,
                models_count: 2,
                active_sessions: 1,
                error: None,
                executable: Some("codex".into()),
                available: true,
            },
            BackendHealthStatus {
                key: "opencode".into(),
                kind: BackendKind::Opencode,
                label: "OpenCode".into(),
                ready: true,
                models_count: 2,
                active_sessions: 1,
                error: None,
                executable: Some("opencode".into()),
                available: true,
            },
            BackendHealthStatus {
                key: "grok".into(),
                kind: BackendKind::Grok,
                label: "Grok".into(),
                ready: false,
                models_count: 1,
                active_sessions: 0,
                error: None,
                executable: Some("grok".into()),
                available: true,
            },
            BackendHealthStatus {
                key: "antigravity".into(),
                kind: BackendKind::Antigravity,
                label: "Antigravity".into(),
                ready: false,
                models_count: 0,
                active_sessions: 0,
                error: Some("Требуется вход в аккаунт".into()),
                executable: None,
                available: false,
            },
        ],
        last_error: None,
    });
    s.status_error = None;
    s.models = vec![
        demo_model("GPT-5.2 Codex", "gpt-5.2-codex", "Codex", BackendKind::Codex, false, 400_000),
        demo_model("GPT-5.1 Mini", "gpt-5.1-mini", "Codex", BackendKind::Codex, true, 128_000),
        demo_model("Claude Sonnet 4.5", "claude-sonnet-4-5", "OpenCode", BackendKind::Opencode, false, 200_000),
        demo_model("Grok Code Fast", "grok-code-fast-1", "Grok", BackendKind::Grok, true, 256_000),
        demo_model("Gemini 3 Pro", "gemini-3-pro", "Antigravity", BackendKind::Antigravity, false, 1_000_000),
    ];
    s.usage = Some(UsageSummary {
        total_requests: 128,
        success_requests: 124,
        error_requests: 4,
        cancelled_requests: 1,
        total_input_tokens: 1_482_300,
        total_output_tokens: 96_450,
        total_cache_read_tokens: 310_000,
        total_thinking_tokens: 12_000,
        total_cost_usd: 0.0,
        total_api_equivalent_usd: 4.82,
        total_acu: 0.0,
        measured_count: 118,
        estimated_count: 10,
        avg_latency_ms: 1840.0,
        by_day: Vec::new(),
        by_backend: Vec::new(),
        by_model: Vec::new(),
    });
    s.request_logs = vec![
        demo_request(1, "gpt-5.2-codex", "codex", 200, 2410, 18_420, 1_255, "Сегодня, 14:32"),
        demo_request(2, "claude-sonnet-4-5", "opencode", 200, 1930, 9_840, 780, "Сегодня, 14:18"),
        demo_request(3, "gpt-5.1-mini", "codex", 200, 640, 2_110, 310, "Сегодня, 13:55"),
        demo_request(4, "gemini-3-pro", "antigravity", 429, 320, 0, 0, "Сегодня, 13:40"),
        demo_request(5, "grok-code-fast-1", "grok", 200, 890, 4_560, 420, "Сегодня, 13:12"),
    ];
    s.app_logs = vec![
        demo_log(6, "info", "http", "Anthropic/Unified HTTP started on http://127.0.0.1:8787"),
        demo_log(5, "info", "http", "OpenAI HTTP started on http://127.0.0.1:8788/v1"),
        demo_log(4, "info", "router", "Startup catalog ready: 5 models available"),
        demo_log(3, "warn", "quota", "Antigravity: no active session for account"),
        demo_log(2, "info", "forward-proxy", "Local forward proxy listening on 127.0.0.1:53131"),
        demo_log(1, "error", "http", "Port 9999 unavailable: address already in use"),
    ];
    s.update_info = Some(AppUpdateInfo {
        current_version: "0.12.0".to_string(),
        latest_version: "1.0.0-beta.1".to_string(),
        has_update: true,
        release_url: "https://github.com/Pancakecreates/AI-Proxy/releases/tag/v1.0.0-beta.1".to_string(),
        release_notes: "Rune UI preview: the desktop interface runs on Rune, with the same proxy backend, settings, models, logs and update flow.".to_string(),
        asset_name: Some("AI-Proxy-Update-1.0.0-beta.1-x64.zip".to_string()),
        asset_url: Some("https://github.com/Pancakecreates/AI-Proxy/releases/download/v1.0.0-beta.1/AI-Proxy-Update-1.0.0-beta.1-x64.zip".to_string()),
        asset_size: Some(42_000_000),
        asset_sha256_url: Some("https://github.com/Pancakecreates/AI-Proxy/releases/download/v1.0.0-beta.1/AI-Proxy-Update-1.0.0-beta.1-x64.zip.sha256".to_string()),
        published_at: Some("2026-12-20T12:00:00Z".to_string()),
        checked_at: "2026-12-20T15:00:00Z".to_string(),
        is_prerelease: true,
    });
    s.update_download = Some(UpdateDownloadState {
        version: "1.0.0-beta.1".to_string(),
        ready: true,
        downloading: false,
        percent: 100.0,
        message: "Version 1.0.0-beta.1 is ready to install".to_string(),
        path: Some("C:\\Users\\Admin\\AppData\\Local\\Temp\\ai-proxy-updates\\1.0.0-beta.1\\ai-proxy-desktop.exe".to_string()),
        error: None,
    });
    s.update_message = Some("Канал обновлений: стабильные + бета-версии".to_string());
    s.update_error = None;
    s.action_error = None;
    s.models_error = None;
    s.logs_error = None;
    s.autostart_enabled = true;
    s.runtimes = Some(DetectedRuntimes {
        devin_path: None,
        antigravity_path: Some("C:\\Users\\demo\\bin\\antigravity.exe".into()),
        opencode_path: Some("C:\\Users\\demo\\.opencode\\bin\\opencode.exe".into()),
        grok_path: Some("C:\\Users\\demo\\bin\\grok.exe".into()),
        codex_path: Some("C:\\Users\\demo\\AppData\\Roaming\\npm\\codex.cmd".into()),
        copilot_path: None,
        cursor_path: None,
        cline_path: None,
        mistral_path: None,
        kimi_path: None,
        hermes_path: None,
        claude_path: Some("C:\\Users\\demo\\.local\\bin\\claude.exe".into()),
        antigravity_accounts: Vec::new(),
    });
    s.accounts = vec![
        AccountQuotaReport {
            account_key: "codex-main".into(),
            provider: "codex".into(),
            label: "Codex Основной".into(),
            email: Some("dev@example.com".into()),
            signed_in: true,
            windows: vec![QuotaWindowInfo {
                label: "Лимит 5 часов".into(),
                used_percent: 28.0,
                remaining_percent: 72.0,
                resets_at: None,
                window_minutes: Some(300),
                models: Vec::new(),
            }],
            error: None,
            verification_url: None,
            checked_at: "2026-12-20T14:30:00Z".into(),
        },
        AccountQuotaReport {
            account_key: "ag-main".into(),
            provider: "antigravity".into(),
            label: "Antigravity".into(),
            email: Some("user@gmail.com".into()),
            signed_in: false,
            windows: Vec::new(),
            error: Some("Требуется повторный вход".into()),
            verification_url: None,
            checked_at: "2026-12-20T14:30:00Z".into(),
        },
    ];
    s.chats = vec![ChatSummary {
        id: "demo-1".into(),
        title: "Проверка ответа GPT-5.2".into(),
        model_id: "gpt-5.2-codex".into(),
        protocol: "openai".into(),
        effort: "medium".into(),
        system_prompt: String::new(),
        created_at: "2026-12-20T14:10:00Z".into(),
        updated_at: "2026-12-20T14:12:00Z".into(),
        message_count: 2,
    }];
    s.active_chat_id = Some("demo-1".into());
    s.chat_model = "gpt-5.2-codex".into();
    s.chat_effort = "medium".into();
    s.chat_protocol = "openai".into();
    s.chat_system_prompt = TextEdit::new("");
    s.chat_messages = vec![
        ChatMessageRecord {
            id: "m-1".into(),
            chat_id: "demo-1".into(),
            role: "user".into(),
            content: "Привет! Проверь, что локальный прокси отвечает.".into(),
            thinking: String::new(),
            model_id: Some("gpt-5.2-codex".into()),
            effort: None,
            input_tokens: 0,
            output_tokens: 0,
            latency_ms: 0,
            cost_usd: 0.0,
            usage_source: "estimated".into(),
            created_at: "2026-12-20T14:10:00Z".into(),
        },
        ChatMessageRecord {
            id: "m-2".into(),
            chat_id: "demo-1".into(),
            role: "assistant".into(),
            content: "Прокси работает штатно. Запрос прошёл через локальный OpenAI-эндпоинт.".into(),
            thinking: String::new(),
            model_id: Some("gpt-5.2-codex".into()),
            effort: None,
            input_tokens: 24,
            output_tokens: 18,
            latency_ms: 640,
            cost_usd: 0.0,
            usage_source: "measured".into(),
            created_at: "2026-12-20T14:10:01Z".into(),
        },
    ];
    if let Some(u) = s.usage.as_mut() {
        use ai_proxy_desktop_lib::facade::UsageBucket;
        u.by_backend = vec![
            UsageBucket {
                key: "codex".into(),
                label: "Codex".into(),
                requests: 74,
                input_tokens: 820_000,
                output_tokens: 54_000,
                cost_usd: 0.0,
                api_equivalent_usd: 2.94,
                acu: 0.0,
            },
            UsageBucket {
                key: "opencode".into(),
                label: "OpenCode".into(),
                requests: 42,
                input_tokens: 510_000,
                output_tokens: 34_000,
                cost_usd: 0.0,
                api_equivalent_usd: 1.56,
                acu: 0.0,
            },
            UsageBucket {
                key: "grok".into(),
                label: "Grok".into(),
                requests: 12,
                input_tokens: 152_300,
                output_tokens: 8_450,
                cost_usd: 0.0,
                api_equivalent_usd: 0.32,
                acu: 0.0,
            },
        ];
        u.by_model = vec![
            UsageBucket {
                key: "gpt-5.2-codex".into(),
                label: "gpt-5.2-codex".into(),
                requests: 58,
                input_tokens: 710_000,
                output_tokens: 46_000,
                cost_usd: 0.0,
                api_equivalent_usd: 2.48,
                acu: 0.0,
            },
            UsageBucket {
                key: "claude-sonnet-4-5".into(),
                label: "claude-sonnet-4-5".into(),
                requests: 42,
                input_tokens: 510_000,
                output_tokens: 34_000,
                cost_usd: 0.0,
                api_equivalent_usd: 1.56,
                acu: 0.0,
            },
        ];
    }
}

fn demo_request(
    id: i64,
    model: &str,
    backend: &str,
    status: u16,
    latency_ms: u64,
    input_tokens: u64,
    output_tokens: u64,
    _when: &str,
) -> RequestLogEntry {
    RequestLogEntry {
        id,
        created_at: format!("2026-12-20T14:{:02}:00Z", 30 + id as u32),
        request_id: format!("req-{id}"),
        protocol: "openai".into(),
        method: "POST".into(),
        path: "/v1/chat/completions".into(),
        model: model.into(),
        resolved_model: Some(model.into()),
        effort: None,
        backend_key: Some(backend.into()),
        account_label: None,
        status,
        latency_ms,
        input_tokens,
        output_tokens,
        cache_read_tokens: 0,
        thinking_tokens: 0,
        usage_source: "measured".into(),
        cost_usd: 0.0,
        api_equivalent_usd: 0.031,
        acu: 0.0,
        error: (status >= 400).then(|| "rate limit exceeded".into()),
        prompt_preview: None,
        response_preview: None,
    }
}

fn demo_log(id: i64, level: &str, source: &str, message: &str) -> AppLogEntry {
    AppLogEntry {
        id,
        created_at: format!("2026-12-20T14:{:02}:00Z", 10 + id),
        level: level.into(),
        source: source.into(),
        message: message.into(),
    }
}

// ---------------------------------------------------------------------------
// Background requests (Latest) and user actions
// ---------------------------------------------------------------------------

pub(crate) fn setup(s: &mut State, waker: Waker) {
    s.stream_waker = Some(waker.clone());
    s.latest_status.set_waker(waker.clone());
    s.latest_models.set_waker(waker.clone());
    s.latest_req_logs.set_waker(waker.clone());
    s.latest_app_logs.set_waker(waker.clone());
    s.latest_usage.set_waker(waker.clone());
    s.latest_accounts.set_waker(waker.clone());
    s.latest_account_action.set_waker(waker.clone());
    s.latest_acp_registry.set_waker(waker.clone());
    s.latest_acp_auth.set_waker(waker.clone());
    s.latest_proxy_test.set_waker(waker.clone());
    s.latest_external_test.set_waker(waker.clone());
    s.latest_system_proxy.set_waker(waker.clone());
    s.latest_chats.set_waker(waker.clone());
    s.latest_chat_send.set_waker(waker.clone());
    s.latest_gateway.set_waker(waker.clone());
    s.latest_gateway_remove.set_waker(waker.clone());
    s.latest_proxy_action.set_waker(waker.clone());
    s.latest_settings_action.set_waker(waker.clone());
    s.latest_update_check.set_waker(waker.clone());
    s.latest_download.set_waker(waker.clone());
    s.latest_install.set_waker(waker);
}

pub(crate) fn request_status(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    s.busy.status = true;
    s.latest_status.request((), move |_| f.runtime_status());
}

pub(crate) fn request_models(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    s.busy.models = true;
    s.latest_models.request((), move |_| f.list_models());
}

pub(crate) fn warm_up_backends_action(s: &mut State) {
    if s.busy.models || s.warming_up || s.warming_backend.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else {
        request_status(s);
        request_models(s);
        return;
    };
    s.warming_up = true;
    s.busy.models = true;
    s.models_error = None;
    s.latest_models.request((), move |_| f.warm_up_backends(true));
}

pub(crate) fn warm_up_backend_action(s: &mut State, backend_key: String) {
    if s.busy.models || s.warming_up || s.warming_backend.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else {
        request_status(s);
        return;
    };
    s.warming_backend = Some(backend_key.clone());
    s.busy.models = true;
    s.models_error = None;
    s.latest_models.request(backend_key, move |key| {
        f.warm_up_backend(&key, true)
    });
}

pub(crate) fn model_is_disabled(settings: &AppSettings, m: &BackendModelEntry) -> bool {
    let qualified = m.qualified_id.to_lowercase();
    let gateway = m.gateway_id.to_lowercase();
    settings.disabled_models.iter().any(|d| {
        let d = d.to_lowercase();
        d == qualified || d == gateway
    })
}

pub(crate) fn toggle_model_enabled_action(s: &mut State, qualified_id: String) {
    let Some(model) = s
        .models
        .iter()
        .find(|m| m.qualified_id == qualified_id)
        .cloned()
    else {
        return;
    };
    let disabled_now = model_is_disabled(&s.settings, &model);
    let qualified = model.qualified_id.to_lowercase();
    let gateway = model.gateway_id.to_lowercase();
    let mut disabled = s.settings.disabled_models.clone();
    if disabled_now {
        disabled.retain(|d| {
            let d = d.to_lowercase();
            d != qualified && d != gateway
        });
    } else if !disabled.iter().any(|d| d.to_lowercase() == qualified) {
        disabled.push(model.qualified_id.clone());
    }

    let mut next = s.settings.clone();
    next.disabled_models = disabled.clone();
    s.settings.disabled_models = disabled.clone();
    s.draft.disabled_models = disabled;

    if let Some(f) = s.facade.clone() {
        s.latest_settings_action
            .request((SettingsOp::SaveModels, f), move |(op, f)| {
                (op, f.save_settings(next, true))
            });
    }
}

pub(crate) fn open_chat_for_model_action(s: &mut State, qualified_id: String) {
    s.chat_model = qualified_id;
    let options = chat_effort_options(s);
    if !options.contains(&s.chat_effort.as_str()) {
        if let Some(last) = options.last() {
            s.chat_effort = (*last).to_string();
        }
    }
    s.chat_picker_open = false;
    s.chat_model_search = TextEdit::new("");
    s.tab = Tab::Chat;
    if s.chats.is_empty() {
        refresh_chats(s);
    }
}

pub(crate) fn request_logs(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    let search = s.log_search.text.trim().to_string();
    s.busy.logs = true;
    s.logs_error = None;
    if s.logs_tab == LogsTab::Requests {
        s.latest_req_logs.request(search, move |q| {
            let search = (!q.is_empty()).then_some(q);
            f.query_request_logs(Some(300), search)
        });
    } else {
        let level = (s.log_level_filter != "all").then(|| s.log_level_filter.clone());
        s.latest_app_logs
            .request((), move |_| f.query_app_logs(Some(400), level));
    }
}

pub(crate) fn request_usage(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    let days = s.usage_days;
    s.busy.usage = true;
    s.latest_usage
        .request(days, move |days| f.usage_summary(Some(days)));
}

pub(crate) fn refresh_logs_page(s: &mut State) {
    request_logs(s);
    request_usage(s);
}

pub(crate) fn refresh_all(s: &mut State) {
    request_status(s);
    request_models(s);
    refresh_logs_page(s);
    refresh_accounts_page(s);
    if !s.acp_registry_loaded {
        request_acp_registry(s);
    }
    refresh_chats(s);
    if s.settings.check_updates_on_start {
        check_updates(s);
    }
}

pub(crate) fn toggle_proxy(s: &mut State) {
    if s.status.as_ref().is_some_and(|st| st.running) {
        stop_proxy(s);
    } else {
        start_proxy(s);
    }
}

pub(crate) fn shutdown_once(s: &mut State) {
    if s.shutting_down {
        return;
    }
    s.shutting_down = true;
    if let Some(f) = &s.facade {
        f.shutdown();
    }
}

pub(crate) fn quit_gracefully(s: &mut State, tx: &mut Tx) {
    shutdown_once(s);
    tx.quit();
}

pub(crate) fn close_main_window(s: &mut State, tx: &mut Tx) {
    if s.settings.minimize_to_tray {
        tx.close_window();
    } else {
        quit_gracefully(s, tx);
    }
}

pub(crate) fn on_close_request(s: &mut State, tx: &mut Tx) -> CloseResponse {
    if !s.settings.minimize_to_tray {
        tx.quit();
    }
    CloseResponse::Close
}

pub(crate) fn on_quit(s: &mut State, _tx: &mut Tx) {
    shutdown_once(s);
}

pub(crate) fn close_tray_popup(s: &mut State, tx: &mut Tx) {
    s.tray_popup.open = false;
    s.tray_popup.auto_download_update = false;
    s.tray_popup.checked_update = false;
    s.tray_popup.anchor = None;
    if matches!(
        s.copied_link,
        Some("tray-copy-anthropic") | Some("tray-copy-openai")
    ) {
        s.copied_link = None;
    }
    let keep_download = s
        .update_download
        .as_ref()
        .is_some_and(|dl| dl.ready || dl.downloading || s.busy.update_download);
    if !keep_download {
        s.update_error = None;
        s.update_message = None;
    }
    tx.close_window();
}

fn tray_popup_screen_position(tray_rect: Option<[i32; 4]>, height: f32) -> (i32, i32) {
    let displays = rune::displays();
    let display = tray_rect
        .and_then(|[x, y, w, h]| {
            let cx = x + w / 2;
            let cy = y + h / 2;
            displays.iter().find(|d| {
                let (dx, dy) = d.position;
                cx >= dx
                    && cx < dx + d.size.0 as i32
                    && cy >= dy
                    && cy < dy + d.size.1 as i32
            })
        })
        .or_else(|| displays.iter().find(|d| d.primary))
        .or_else(|| displays.first());
    let (work_area, scale) = match display {
        Some(d) => {
            let ((x, y), (w, h)) = d.work_area();
            ([x, y, w as i32, h as i32], d.scale.max(0.5) as f32)
        }
        None => ([0, 0, 1920, 1080], 1.0),
    };
    let popup_size = (
        (crate::tray_popup::POPUP_WIDTH * scale).round() as i32,
        (height * scale).round() as i32,
    );
    crate::tray_popup::popup_position(tray_rect, popup_size, work_area)
}

pub(crate) fn open_tray_popup(
    s: &mut State,
    popup: &rune::WindowHandle,
    tray_rect: Option<[i32; 4]>,
) {
    s.tray_popup.open = true;
    s.tray_popup.auto_download_update = false;
    s.tray_popup.checked_update = false;
    s.tray_popup.anchor = tray_rect;
    if matches!(
        s.copied_link,
        Some("tray-copy-anthropic") | Some("tray-copy-openai")
    ) {
        s.copied_link = None;
    }
    if let Some(f) = &s.facade {
        if let Some(dl) = f.get_update_download_state() {
            s.update_download = Some(dl);
        }
    }
    request_status(s);
    request_models(s);

    let height = crate::tray_popup::popup_height(s);
    s.tray_popup.height = height;
    let (px, py) = tray_popup_screen_position(tray_rect, height);
    popup.resize_instant((crate::tray_popup::POPUP_WIDTH, height));
    popup.set_position((px, py));
    popup.open();
    popup.focus();
}

pub(crate) fn resize_tray_popup_if_needed(s: &mut State) -> bool {
    if !s.tray_popup.open {
        return false;
    }
    let height = crate::tray_popup::popup_height(s);
    if (height - s.tray_popup.height).abs() <= 0.5 {
        return false;
    }
    s.tray_popup.height = height;
    if let Some(handle) = s.popup_handle.clone() {
        let (px, py) = tray_popup_screen_position(s.tray_popup.anchor, height);
        handle.resize_instant((crate::tray_popup::POPUP_WIDTH, height));
        handle.set_position((px, py));
    }
    true
}

pub(crate) fn check_updates_from_tray(s: &mut State) {
    s.tray_popup.auto_download_update = true;
    check_updates(s);
}

pub(crate) fn cycle_theme(s: &mut State) {
    let next = match s.settings.theme.as_str() {
        "auto" => "dark",
        "dark" => "light",
        _ => "auto",
    };
    s.settings.theme = next.to_string();
    s.draft.theme = next.to_string();
    if let Some(f) = s.facade.clone() {
        let saved = s.settings.clone();
        s.latest_settings_action
            .request((SettingsOp::Save, f), move |(op, f)| {
                (op, f.save_settings(saved, false))
            });
    }
}

pub(crate) fn toggle_autostart(s: &mut State) {
    let target = !s.autostart_enabled;
    if s.headless || s.facade.is_none() {
        s.autostart_enabled = target;
        s.draft.autostart_os = target;
        s.settings.autostart_os = target;
        return;
    }
    match Facade::set_autostart(target) {
        Ok(enabled) => {
            s.autostart_enabled = enabled;
            s.draft.autostart_os = enabled;
            let mut next = s.settings.clone();
            next.autostart_os = enabled;
            s.settings_message = Some((
                true,
                if enabled {
                    "Автозапуск с Windows включён".to_string()
                } else {
                    "Автозапуск с Windows отключён".to_string()
                },
            ));
            persist_settings_live(s, next);
        }
        Err(err) => {
            s.settings_message = Some((false, format!("Не удалось изменить автозапуск: {err}")));
        }
    }
}

pub(crate) fn refresh_accounts_page(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    if !s.acp_registry_loaded && !s.acp_registry_loading {
        request_acp_registry(s);
    }
    s.busy.accounts = true;
    s.accounts_error = None;
    s.latest_accounts.request((), move |_| {
        let rt = f.detect_runtimes()?;
        let accounts = f.accounts_and_quotas()?;
        Ok((rt, accounts))
    });
    let ids: Vec<String> = s
        .settings
        .custom_acp_agents
        .iter()
        .map(|a| a.id.clone())
        .collect();
    if !ids.is_empty() {
        request_acp_auth_for(s, ids);
    }
}

pub(crate) fn persist_settings_live(s: &mut State, next: AppSettings) {
    s.settings = next.clone();
    let Some(f) = s.facade.clone() else { return };
    s.latest_settings_action
        .request((SettingsOp::SaveModels, f), move |(op, f)| {
            (op, f.save_settings(next, true))
        });
}

pub(crate) fn toggle_provider_enabled_action(s: &mut State, provider: &str) {
    let mut next = s.settings.clone();
    match provider {
        "devin" => {
            next.enable_devin = !next.enable_devin;
            s.draft.enable_devin = next.enable_devin;
        }
        "antigravity" => {
            next.enable_antigravity = !next.enable_antigravity;
            s.draft.enable_antigravity = next.enable_antigravity;
        }
        "opencode" => {
            next.enable_opencode = !next.enable_opencode;
            s.draft.enable_opencode = next.enable_opencode;
        }
        "grok" => {
            next.enable_grok = !next.enable_grok;
            s.draft.enable_grok = next.enable_grok;
        }
        "codex" => {
            next.enable_codex = !next.enable_codex;
            s.draft.enable_codex = next.enable_codex;
        }
        "copilot" => {
            next.enable_copilot = !next.enable_copilot;
            s.draft.enable_copilot = next.enable_copilot;
        }
        "cursor" => {
            next.enable_cursor = !next.enable_cursor;
            s.draft.enable_cursor = next.enable_cursor;
        }
        "cline" => {
            next.enable_cline = !next.enable_cline;
            s.draft.enable_cline = next.enable_cline;
        }
        "mistral" => {
            next.enable_mistral = !next.enable_mistral;
            s.draft.enable_mistral = next.enable_mistral;
        }
        "kimi" => {
            next.enable_kimi = !next.enable_kimi;
            s.draft.enable_kimi = next.enable_kimi;
        }
        "hermes" => {
            next.enable_hermes = !next.enable_hermes;
            s.draft.enable_hermes = next.enable_hermes;
        }
        "claude" => {
            next.enable_claude = !next.enable_claude;
            s.draft.enable_claude = next.enable_claude;
        }
        _ => return,
    }
    persist_settings_live(s, next);
}

fn begin_account_action(s: &mut State, busy_key: String) {
    s.account_busy = Some(busy_key);
    s.accounts_feedback = None;
}

pub(crate) fn download_runtime_action(s: &mut State, provider: String) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    begin_account_action(s, format!("dl-{provider}"));
    let action = AccountAction::DownloadRuntime {
        provider: provider.clone(),
    };
    let progress = s.install_progress.clone();
    s.latest_account_action
        .request((action, f, progress), |(action, f, progress)| {
            let AccountAction::DownloadRuntime { provider } = &action else {
                unreachable!()
            };
            let key = format!("runtime:{provider}");
            let progress_cb = progress.clone();
            let progress_key = key.clone();
            let result = f
                .download_provider_runtime_with_progress(provider, move |msg, pct| {
                    if let Ok(mut map) = progress_cb.lock() {
                        if pct >= 100.0 {
                            map.remove(&progress_key);
                        } else {
                            map.insert(progress_key.clone(), (msg, pct));
                        }
                    }
                })
                .map(|path| AccountOutcome::Message(format!("CLI {provider} установлен: {path}")));
            if let Ok(mut map) = progress.lock() {
                map.remove(&key);
            }
            (action, result)
        });
}

pub(crate) fn login_provider_action(s: &mut State, provider: String, account_id: Option<String>) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    let busy = match &account_id {
        Some(id) => format!("login-{provider}-{id}"),
        None => format!("login-{provider}-"),
    };
    begin_account_action(s, busy);
    let action = AccountAction::LoginProvider {
        provider: provider.clone(),
        account_id: account_id.clone(),
    };
    s.latest_account_action.request((action, f), |(action, f)| {
        let AccountAction::LoginProvider {
            provider,
            account_id,
        } = &action
        else {
            unreachable!()
        };
        let result = f
            .login_provider_account(provider, account_id.clone())
            .map(|msg| AccountOutcome::Message(format!("{provider}: {msg}")));
        (action, result)
    });
}

pub(crate) fn add_provider_account_action(s: &mut State, provider: String) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    begin_account_action(s, format!("add-{provider}"));
    let action = AccountAction::AddProvider {
        provider: provider.clone(),
    };
    s.latest_account_action.request((action, f), |(action, f)| {
        let AccountAction::AddProvider { provider } = &action else {
            unreachable!()
        };
        let result = f.add_provider_account(provider, None).map(|acc| {
            AccountOutcome::AddedProvider {
                provider: provider.clone(),
                account_id: acc.id,
                label: acc.label,
            }
        });
        (action, result)
    });
}

pub(crate) fn remove_account_action(
    s: &mut State,
    provider: String,
    account_id: Option<String>,
    delete_files: bool,
) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    s.confirm_account_action = None;
    let busy = match &account_id {
        Some(id) => format!("out-{provider}-{id}"),
        None => format!("out-{provider}-"),
    };
    begin_account_action(s, busy);
    let action = AccountAction::RemoveProvider {
        provider: provider.clone(),
        account_id: account_id.clone(),
        delete_files,
    };
    s.latest_account_action.request((action, f), |(action, f)| {
        let AccountAction::RemoveProvider {
            provider,
            account_id,
            delete_files,
        } = &action
        else {
            unreachable!()
        };
        let result = f
            .remove_or_logout_account(provider, account_id.clone(), *delete_files)
            .map(|_| AccountOutcome::Message(format!("Аккаунт {provider} отключён")));
        (action, result)
    });
}

pub(crate) fn regenerate_machine_action(
    s: &mut State,
    provider: String,
    account_id: String,
) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    s.confirm_account_action = None;
    begin_account_action(s, format!("regen-{provider}-{account_id}"));
    let action = AccountAction::RegenerateMachine {
        provider: provider.clone(),
        account_id: account_id.clone(),
    };
    s.latest_account_action.request((action, f), |(action, f)| {
        let AccountAction::RegenerateMachine {
            provider,
            account_id,
        } = &action
        else {
            unreachable!()
        };
        let result = f.regenerate_machine_ids(provider, account_id).map(|_| {
            AccountOutcome::Message(
                "Machine-id перегенерирован: аккаунт теперь выглядит новым устройством".to_string(),
            )
        });
        (action, result)
    });
}

pub(crate) fn request_acp_registry(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    s.acp_registry_error = None;
    s.acp_registry_loading = true;
    s.latest_acp_registry.request((), move |_| f.get_acp_registry());
}

pub(crate) fn request_acp_auth_for(s: &mut State, ids: Vec<String>) {
    if ids.is_empty() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    s.latest_acp_auth.request(ids, move |ids| {
        let mut map = HashMap::new();
        for id in ids {
            if let Ok(status) = f.custom_acp_auth_status(&id) {
                map.insert(id, status);
            }
        }
        Ok(map)
    });
}

pub(crate) fn acp_login_start_action(s: &mut State, agent_id: String) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    begin_account_action(s, format!("acp-login-{agent_id}"));
    s.acp_login
        .insert(agent_id.clone(), AcpLoginFlowState::default());
    let action = AccountAction::AcpLoginStart {
        agent_id: agent_id.clone(),
    };
    s.latest_account_action.request((action, f), |(action, f)| {
        let AccountAction::AcpLoginStart { agent_id } = &action else {
            unreachable!()
        };
        let result = f
            .custom_acp_login_start(agent_id)
            .map(|start| AccountOutcome::AcpLoginStarted {
                agent_id: agent_id.clone(),
                start,
            });
        (action, result)
    });
}

pub(crate) fn acp_logout_action(s: &mut State, agent_id: String) {
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    begin_account_action(s, format!("acp-logout-{agent_id}"));
    let action = AccountAction::AcpLogout {
        agent_id: agent_id.clone(),
    };
    s.latest_account_action.request((action, f), |(action, f)| {
        let AccountAction::AcpLogout { agent_id } = &action else {
            unreachable!()
        };
        let result = f
            .custom_acp_logout(agent_id)
            .map(|_| AccountOutcome::Message("Выход из ACP-агента выполнен".to_string()));
        (action, result)
    });
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "acp-agent".to_string()
    } else {
        out
    }
}

fn unique_acp_id(s: &State, base: &str) -> String {
    let mut id = base.to_string();
    let mut n = 2;
    while s.settings.custom_acp_agents.iter().any(|a| a.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

fn persist_custom_acp_agents(s: &mut State, agents: Vec<CustomAcpAgentConfig>) {
    let mut next = s.settings.clone();
    next.custom_acp_agents = agents.clone();
    s.draft.custom_acp_agents = agents;
    persist_settings_live(s, next);
}

pub(crate) fn save_custom_acp_agent_action(s: &mut State) {
    let name = s.acp_new_name.text.trim().to_string();
    let command = s.acp_new_command.text.trim().to_string();
    if name.is_empty() || command.is_empty() {
        s.accounts_feedback = Some((false, "Укажите название и команду ACP-агента".to_string()));
        return;
    }
    let base = slugify(&name);
    let id = unique_acp_id(s, &base);
    let args: Vec<String> = s
        .acp_new_args
        .text
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut env = HashMap::new();
    for line in s.acp_new_env.text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                env.insert(key.to_string(), value.trim().to_string());
            }
        }
    }
    let cwd = {
        let v = s.acp_new_cwd.text.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    let auth_method_id = {
        let v = s.acp_new_auth.text.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    let agent = CustomAcpAgentConfig {
        id,
        name: name.clone(),
        command,
        args,
        env,
        cwd,
        auth_method_id,
        enabled: true,
    };
    let mut agents = s.settings.custom_acp_agents.clone();
    agents.push(agent);
    persist_custom_acp_agents(s, agents);
    s.acp_new_name = TextEdit::new("");
    s.acp_new_command = TextEdit::new("");
    s.acp_new_args = TextEdit::new("acp");
    s.acp_new_cwd = TextEdit::new("");
    s.acp_new_env = TextEdit::new("");
    s.acp_new_auth = TextEdit::new("");
    s.acp_form_open = false;
    s.accounts_feedback = Some((true, format!("ACP-агент {name} добавлен")));
}

pub(crate) fn remove_custom_acp_agent_action(s: &mut State, agent_id: String) {
    s.confirm_account_action = None;
    let agents: Vec<CustomAcpAgentConfig> = s
        .settings
        .custom_acp_agents
        .iter()
        .filter(|a| a.id != agent_id)
        .cloned()
        .collect();
    persist_custom_acp_agents(s, agents);
    s.acp_auth.remove(&agent_id);
    s.acp_login.remove(&agent_id);
    s.accounts_feedback = Some((true, "ACP-агент удалён".to_string()));
}

fn upsert_custom_acp_agent(agents: &mut Vec<CustomAcpAgentConfig>, entry: CustomAcpAgentConfig) {
    if let Some(existing) = agents
        .iter_mut()
        .find(|a| a.id == entry.id || a.name == entry.name)
    {
        *existing = entry;
    } else {
        agents.push(entry);
    }
}

pub(crate) fn add_registry_agent_action(s: &mut State, agent_id: String) {
    let Some(agent) = s
        .acp_registry
        .iter()
        .find(|a| a.id == agent_id)
        .cloned()
    else {
        return;
    };
    if agent.has_npx {
        if let Some(package) = &agent.npx_package {
            let mut args = vec!["-y".to_string(), package.clone()];
            args.extend(agent.npx_args.clone());
            let entry = CustomAcpAgentConfig {
                id: agent.id.clone(),
                name: agent.name.clone(),
                command: "npx".to_string(),
                args,
                env: HashMap::new(),
                cwd: None,
                auth_method_id: None,
                enabled: true,
            };
            let mut agents = s.settings.custom_acp_agents.clone();
            upsert_custom_acp_agent(&mut agents, entry);
            persist_custom_acp_agents(s, agents);
            s.accounts_feedback = Some((true, format!("{} сохранён из реестра", agent.name)));
            return;
        }
    }
    if !agent.has_binary {
        if agent.has_uvx {
            if let Some(package) = &agent.uvx_package {
                let mut args = vec![package.clone()];
                args.extend(agent.uvx_args.clone());
                let entry = CustomAcpAgentConfig {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    command: "uvx".to_string(),
                    args,
                    env: HashMap::new(),
                    cwd: None,
                    auth_method_id: None,
                    enabled: true,
                };
                let mut agents = s.settings.custom_acp_agents.clone();
                upsert_custom_acp_agent(&mut agents, entry);
                persist_custom_acp_agents(s, agents);
                s.accounts_feedback = Some((true, format!("{} сохранён из реестра", agent.name)));
            }
        }
        return;
    }
    if s.account_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    begin_account_action(s, format!("acp-add-{}", agent.id));
    let action = AccountAction::InstallRegistryAgent {
        agent: agent.clone(),
    };
    let progress = s.install_progress.clone();
    s.latest_account_action
        .request((action, f, progress), |(action, f, progress)| {
            let AccountAction::InstallRegistryAgent { agent } = &action else {
                unreachable!()
            };
            let key = format!("acp:{}", agent.id);
            let progress_cb = progress.clone();
            let progress_key = key.clone();
            let result = f
                .install_acp_registry_binary_with_progress(&agent.id, move |msg, pct| {
                    if let Ok(mut map) = progress_cb.lock() {
                        if pct >= 100.0 {
                            map.remove(&progress_key);
                        } else {
                            map.insert(progress_key.clone(), (msg, pct));
                        }
                    }
                })
                .map(|binary| AccountOutcome::InstalledAcp {
                    agent: agent.clone(),
                    binary,
                });
            if let Ok(mut map) = progress.lock() {
                map.remove(&key);
            }
            (action, result)
        });
}

pub(crate) fn refresh_chats(s: &mut State) {
    let active = s.active_chat_id.clone();
    request_chat_snapshot(s, active);
}

fn request_chat_snapshot(s: &mut State, active: Option<String>) {
    let Some(f) = s.facade.clone() else { return };
    s.latest_chats.request(active, move |wanted| {
        let chats = f.list_chats()?;
        let keep = wanted
            .as_deref()
            .filter(|id| chats.iter().any(|c| c.id == *id))
            .map(str::to_string);
        let active = keep.or_else(|| chats.first().map(|c| c.id.clone()));
        let messages = match active.as_deref() {
            Some(id) => f.get_chat_messages(id).unwrap_or_default(),
            None => Vec::new(),
        };
        Ok(ChatSnapshot {
            chats,
            active_chat_id: active,
            messages,
        })
    });
}

pub(crate) fn default_chat_model(s: &State) -> String {
    if !s.chat_model.trim().is_empty() {
        return s.chat_model.clone();
    }
    let want = s.settings.default_model.as_str();
    s.models
        .iter()
        .find(|m| m.qualified_id == want || m.gateway_id == want || m.native_id == want)
        .or_else(|| s.models.first())
        .map(|m| m.qualified_id.clone())
        .unwrap_or_else(|| "gpt-5.2-codex".to_string())
}

pub(crate) fn chat_effort_options(s: &State) -> Vec<&'static str> {
    const ORDER: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    let model = s.chat_model.as_str();
    let Some(m) = s
        .models
        .iter()
        .find(|m| m.qualified_id == model || m.gateway_id == model || m.native_id == model)
    else {
        return ORDER.to_vec();
    };
    if m.supported_efforts.len() >= 2 {
        let allowed: Vec<&'static str> = ORDER
            .into_iter()
            .filter(|lvl| m.supported_efforts.iter().any(|e| e.as_str() == *lvl))
            .collect();
        if !allowed.is_empty() {
            return allowed;
        }
    }
    ORDER.to_vec()
}

pub(crate) fn sync_chat_fields_from_chat(s: &mut State, chat: &ChatSummary) {
    s.chat_model = chat.model_id.clone();
    s.chat_effort = if chat.effort.is_empty() {
        "high".to_string()
    } else {
        chat.effort.clone()
    };
    s.chat_protocol = if chat.protocol.is_empty() {
        "anthropic".to_string()
    } else {
        chat.protocol.clone()
    };
    s.chat_system_prompt = TextEdit::new(chat.system_prompt.clone());
    s.chat_open_thinking.clear();
}

pub(crate) fn persist_chat_meta(s: &mut State) {
    let Some(chat_id) = s.active_chat_id.clone() else {
        return;
    };
    let Some(f) = s.facade.clone() else {
        return;
    };
    let model = default_chat_model(s);
    let protocol = if s.chat_protocol.is_empty() {
        "anthropic".to_string()
    } else {
        s.chat_protocol.clone()
    };
    let effort = s.chat_effort.clone();
    let prompt = s.chat_system_prompt.text.clone();
    if let Err(err) = f.update_chat_meta(&chat_id, &model, &protocol, &effort, &prompt) {
        s.chat_error = Some(err);
    } else if let Some(chat) = s.chats.iter_mut().find(|c| c.id == chat_id) {
        chat.model_id = model;
        chat.protocol = protocol;
        chat.effort = effort;
        chat.system_prompt = prompt;
    }
}

pub(crate) fn create_chat_action(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    let model = default_chat_model(s);
    let protocol = if s.chat_protocol.is_empty() {
        "anthropic".to_string()
    } else {
        s.chat_protocol.clone()
    };
    let effort = s.chat_effort.clone();
    let prompt = s.chat_system_prompt.text.clone();
    match f.create_chat("Новый чат".into(), model, protocol, effort, prompt) {
        Ok(chat) => {
            let chat_id = chat.id.clone();
            s.active_chat_id = Some(chat_id.clone());
            s.chats.insert(0, chat);
            s.chat_messages = Vec::new();
            s.chat_error = None;
            s.chat_picker_open = false;
            request_chat_snapshot(s, Some(chat_id));
        }
        Err(err) => s.chat_error = Some(err),
    }
}

pub(crate) fn select_chat_action(s: &mut State, chat_id: String) {
    if let Some(chat) = s.chats.iter().find(|c| c.id == chat_id).cloned() {
        sync_chat_fields_from_chat(s, &chat);
    }
    s.active_chat_id = Some(chat_id.clone());
    s.chat_messages = Vec::new();
    s.chat_error = None;
    s.chat_picker_open = false;
    s.chat_renaming = false;
    s.chat_export_message = None;
    s.chat_queue.clear();
    s.chat_pending_send = None;
    s.chat_open_thinking.clear();
    request_chat_snapshot(s, Some(chat_id));
}

pub(crate) fn begin_rename_chat_action(s: &mut State) {
    let Some(chat) = s
        .active_chat_id
        .as_deref()
        .and_then(|id| s.chats.iter().find(|c| c.id == id))
    else {
        return;
    };
    s.chat_title_input = TextEdit::new(chat.title.clone());
    s.chat_renaming = true;
}

pub(crate) fn cancel_rename_chat_action(s: &mut State) {
    s.chat_renaming = false;
}

pub(crate) fn save_rename_chat_action(s: &mut State) {
    if !s.chat_renaming {
        return;
    }
    let Some(chat_id) = s.active_chat_id.clone() else {
        s.chat_renaming = false;
        return;
    };
    let title = s.chat_title_input.text.trim().to_string();
    if title.is_empty() {
        s.chat_renaming = false;
        return;
    }
    if let Some(f) = s.facade.clone() {
        if let Err(err) = f.rename_chat(&chat_id, &title) {
            s.chat_error = Some(err);
            return;
        }
    }
    if let Some(chat) = s.chats.iter_mut().find(|c| c.id == chat_id) {
        chat.title = title;
    }
    s.chat_renaming = false;
}

pub(crate) fn set_chat_model_action(s: &mut State, model_id: String) {
    s.chat_model = model_id;
    let options = chat_effort_options(s);
    if !options.contains(&s.chat_effort.as_str()) {
        if let Some(last) = options.last() {
            s.chat_effort = (*last).to_string();
        }
    }
    s.chat_picker_open = false;
    s.chat_model_search = TextEdit::new("");
    persist_chat_meta(s);
}

pub(crate) fn set_chat_protocol_action(s: &mut State, protocol: &'static str) {
    s.chat_protocol = protocol.to_string();
    persist_chat_meta(s);
}

pub(crate) fn toggle_chat_thinking(s: &mut State, message_id: &str) {
    let current = s
        .chat_open_thinking
        .get(message_id)
        .copied()
        .unwrap_or(s.settings.show_thinking_in_chat);
    s.chat_open_thinking
        .insert(message_id.to_string(), !current);
}

pub(crate) fn stop_chat_generation_action(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    let target = s
        .chat_generating_chat_id
        .clone()
        .or_else(|| s.active_chat_id.clone());
    if let Some(chat_id) = target {
        let _ = f.stop_chat_generation(&chat_id);
    }
    s.chat_queue.clear();
    s.chat_pending_send = None;
}

pub(crate) fn delete_chat_action(s: &mut State, chat_id: String) {
    s.confirm_delete_chat = None;
    let Some(f) = s.facade.clone() else { return };
    if let Err(err) = f.delete_chat(&chat_id) {
        s.chat_error = Some(err);
        return;
    }
    if s.active_chat_id.as_deref() == Some(chat_id.as_str()) {
        s.active_chat_id = None;
        s.chat_messages.clear();
        s.chat_queue.clear();
        s.chat_pending_send = None;
        s.chat_renaming = false;
    }
    refresh_chats(s);
}

pub(crate) fn send_chat_action(s: &mut State) {
    let content = s.chat_input.text.trim().to_string();
    if content.is_empty() {
        return;
    }
    if s.busy.chat_send {
        queue_chat_action(s, content);
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    if s.active_chat_id.is_none() {
        let model = default_chat_model(s);
        let protocol = if s.chat_protocol.is_empty() {
            "anthropic".to_string()
        } else {
            s.chat_protocol.clone()
        };
        let effort = s.chat_effort.clone();
        let prompt = s.chat_system_prompt.text.clone();
        let title: String = content.chars().take(40).collect();
        match f.create_chat(title, model, protocol, effort, prompt) {
            Ok(chat) => {
                s.active_chat_id = Some(chat.id.clone());
                s.chats.insert(0, chat);
                s.chat_messages.clear();
            }
            Err(err) => {
                s.chat_error = Some(err);
                return;
            }
        }
    }
    let Some(chat_id) = s.active_chat_id.clone() else {
        s.chat_error = Some("Создайте или выберите чат.".to_string());
        return;
    };
    persist_chat_meta(s);
    let attachments = std::mem::take(&mut s.chat_attachments);
    let content = compose_chat_content(&content, &attachments);
    s.chat_input = TextEdit::new("");
    let model = default_chat_model(s);
    let effort = s.chat_effort.clone();
    let protocol = if s.chat_protocol.is_empty() {
        "anthropic".to_string()
    } else {
        s.chat_protocol.clone()
    };
    let system_prompt = s.chat_system_prompt.text.clone();
    start_chat_send(
        s,
        QueuedChatMessage {
            chat_id,
            content,
            model_id: model,
            effort,
            protocol,
            system_prompt,
        },
    );
}

fn queue_chat_action(s: &mut State, content: String) {
    let Some(chat_id) = s.active_chat_id.clone() else {
        return;
    };
    let attachments = std::mem::take(&mut s.chat_attachments);
    let content = compose_chat_content(&content, &attachments);
    s.chat_input = TextEdit::new("");
    let model = default_chat_model(s);
    let protocol = if s.chat_protocol.is_empty() {
        "anthropic".to_string()
    } else {
        s.chat_protocol.clone()
    };
    s.chat_queue.push_back(QueuedChatMessage {
        chat_id,
        content,
        model_id: model,
        effort: s.chat_effort.clone(),
        protocol,
        system_prompt: s.chat_system_prompt.text.clone(),
    });
}

fn compose_chat_content(content: &str, attachments: &[ChatAttachment]) -> String {
    let mut out = content.to_string();
    for a in attachments {
        out.push_str("\n\n");
        match &a.content {
            Some(text) => {
                out.push_str(&format!("[Файл: {}]\n```\n{}\n```", a.name, text));
            }
            None => {
                out.push_str(&format!(
                    "[Файл: {} — {} байт, нетекстовое или слишком большое содержимое]",
                    a.name, a.size
                ));
            }
        }
    }
    out
}

const MAX_CHAT_ATTACHMENTS: usize = 8;
const MAX_ATTACHMENT_BYTES: u64 = 256 * 1024;
const MAX_FOLDER_FILES: usize = 8;

fn attach_chat_path(s: &mut State, name: String, path: &std::path::Path) {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let content = if size <= MAX_ATTACHMENT_BYTES {
        std::fs::read_to_string(path).ok()
    } else {
        None
    };
    s.chat_attachments
        .push(ChatAttachment { name, size, content });
}

fn file_display_name(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string()
}

pub(crate) fn attach_chat_file(s: &mut State, path: std::path::PathBuf) {
    if s.chat_attachments.len() >= MAX_CHAT_ATTACHMENTS {
        s.chat_error = Some("Можно прикрепить не больше 8 файлов.".to_string());
        return;
    }
    s.chat_error = None;
    let name = file_display_name(&path);
    attach_chat_path(s, name, &path);
}

pub(crate) fn attach_chat_files(s: &mut State, paths: Vec<std::path::PathBuf>) {
    if paths.is_empty() {
        return;
    }
    s.chat_error = None;
    for path in paths {
        if s.chat_attachments.len() >= MAX_CHAT_ATTACHMENTS {
            break;
        }
        let name = file_display_name(&path);
        attach_chat_path(s, name, &path);
    }
}

fn collect_folder_files(
    dir: &std::path::Path,
    out: &mut Vec<std::path::PathBuf>,
    budget: &mut usize,
) {
    if *budget == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    paths.sort();
    for path in paths {
        if *budget == 0 {
            return;
        }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if matches!(name, "node_modules" | "target" | "dist" | "build") {
                continue;
            }
            collect_folder_files(&path, out, budget);
        } else {
            out.push(path);
            *budget = budget.saturating_sub(1);
        }
    }
}

pub(crate) fn attach_chat_folder(s: &mut State, dir: std::path::PathBuf) {
    let mut files = Vec::new();
    let mut budget = 400usize;
    collect_folder_files(&dir, &mut files, &mut budget);
    s.chat_error = None;
    let folder_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("folder")
        .to_string();
    let mut added = 0usize;
    for file in files {
        if added >= MAX_FOLDER_FILES || s.chat_attachments.len() >= MAX_CHAT_ATTACHMENTS {
            break;
        }
        let rel = file.strip_prefix(&dir).unwrap_or(&file);
        let rel_name = rel.to_string_lossy().replace('\\', "/");
        attach_chat_path(s, format!("{folder_name}/{rel_name}"), &file);
        added += 1;
    }
    if added == 0 {
        s.chat_error = Some("В папке нет файлов для вложения.".to_string());
    }
}

pub(crate) fn remove_chat_attachment(s: &mut State, index: usize) {
    if index < s.chat_attachments.len() {
        s.chat_attachments.remove(index);
    }
}

fn start_chat_send(s: &mut State, msg: QueuedChatMessage) {
    let Some(f) = s.facade.clone() else { return };
    let QueuedChatMessage {
        chat_id,
        content,
        model_id: model,
        effort,
        protocol,
        system_prompt,
    } = msg;
    s.busy.chat_send = true;
    s.chat_error = None;
    s.chat_generating_chat_id = Some(chat_id.clone());
    let rev = if let Ok(mut buffer) = s.chat_stream.lock() {
        buffer.text.clear();
        buffer.thinking.clear();
        buffer.rev = buffer.rev.wrapping_add(1);
        buffer.rev
    } else {
        s.chat_stream_seen
    };
    s.chat_stream_seen = rev;
    s.chat_stream_text.clear();
    s.chat_stream_thinking.clear();

    let optim_msg = ChatMessageRecord {
        id: uuid::Uuid::new_v4().to_string(),
        chat_id: chat_id.clone(),
        role: "user".into(),
        content: content.clone(),
        thinking: String::new(),
        model_id: Some(model.clone()),
        effort: Some(effort.clone()),
        input_tokens: 0,
        output_tokens: 0,
        latency_ms: 0,
        cost_usd: 0.0,
        usage_source: "none".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    s.chat_messages.push(optim_msg);

    let buffer = s.chat_stream.clone();
    let waker = s.stream_waker.clone();
    let on_event: Arc<dyn Fn(ChatStreamEvent) + Send + Sync> = Arc::new(move |event| {
        if let Ok(mut b) = buffer.lock() {
            match event.kind {
                "thinking" => b.thinking.push_str(&event.chunk),
                _ => b.text.push_str(&event.chunk),
            }
            b.rev = b.rev.wrapping_add(1);
        }
        if let Some(w) = &waker {
            w();
        }
    });
    let req = ChatSendRequest {
        chat_id,
        content,
        model_id: model,
        effort,
        protocol,
        system_prompt,
        on_event,
    };
    s.latest_chat_send.request(req, move |req| {
        f.send_chat_message(
            &req.chat_id,
            &req.content,
            &req.model_id,
            &req.effort,
            &req.protocol,
            &req.system_prompt,
            Some(req.on_event),
        )
    });
}

pub(crate) fn start_proxy(s: &mut State) {
    proxy_action(s, ProxyOp::Start);
}

pub(crate) fn stop_proxy(s: &mut State) {
    proxy_action(s, ProxyOp::Stop);
}

pub(crate) fn restart_proxy(s: &mut State) {
    proxy_action(s, ProxyOp::Restart);
}

fn proxy_action(s: &mut State, op: ProxyOp) {
    if s.busy.action {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    s.busy.action = true;
    s.action_error = None;
    s.latest_proxy_action.request((op, f), move |(op, f)| {
        let result = match op {
            ProxyOp::Start => f.start_proxy(),
            ProxyOp::Stop => f.stop_proxy(),
            ProxyOp::Restart => f.restart_proxy(),
        };
        (op, result)
    });
}

pub(crate) fn save_settings_action(s: &mut State) {
    if s.busy.saving {
        return;
    }
    let host = s.host_input.text.trim().to_string();
    if host.is_empty() {
        s.settings_message = Some((false, "Укажите адрес хоста".to_string()));
        return;
    }
    let Ok(anthropic_port) = s.anthropic_port_input.text.trim().parse::<u16>() else {
        s.settings_message = Some((false, "Порт Anthropic должен быть числом от 1024 до 65535".to_string()));
        return;
    };
    let Ok(openai_port) = s.openai_port_input.text.trim().parse::<u16>() else {
        s.settings_message = Some((false, "Порт OpenAI должен быть числом от 1024 до 65535".to_string()));
        return;
    };
    if !(1024..=65535).contains(&anthropic_port) || !(1024..=65535).contains(&openai_port) {
        s.settings_message = Some((false, "Порт должен быть числом от 1024 до 65535".to_string()));
        return;
    }
    let Ok(timeout_min) = s.request_timeout_min_input.text.trim().parse::<u64>() else {
        s.settings_message = Some((false, "Ожидание модели должно быть числом минут от 1 до 120".to_string()));
        return;
    };
    if !(1..=120).contains(&timeout_min) {
        s.settings_message = Some((false, "Ожидание модели должно быть от 1 до 120 минут".to_string()));
        return;
    }
    let Ok(max_sessions) = s.max_sessions_input.text.trim().parse::<usize>() else {
        s.settings_message = Some((false, "Сессий на агента должно быть числом от 1 до 32".to_string()));
        return;
    };
    if !(1..=32).contains(&max_sessions) {
        s.settings_message = Some((false, "Сессий на агента должно быть от 1 до 32".to_string()));
        return;
    }
    let Ok(idle_min) = s.idle_ttl_min_input.text.trim().parse::<u64>() else {
        s.settings_message = Some((false, "Простой сессии должен быть числом минут от 1 до 720".to_string()));
        return;
    };
    if !(1..=720).contains(&idle_min) {
        s.settings_message = Some((false, "Простой сессии должен быть от 1 до 720 минут".to_string()));
        return;
    }
    let Ok(router_port) = s.router_port_input.text.trim().parse::<u16>() else {
        s.settings_message = Some((false, "Порт роутер-прокси должен быть числом от 1024 до 65535".to_string()));
        return;
    };
    if !(1024..=65535).contains(&router_port) {
        s.settings_message = Some((false, "Порт роутер-прокси должен быть числом от 1024 до 65535".to_string()));
        return;
    }
    let (model_map, _invalid_map_lines) = parse_model_map(&s.model_map_input.text);

    let mut next = s.draft.clone();
    next.host = host;
    next.anthropic_port = anthropic_port;
    next.openai_port = openai_port;
    next.api_key = {
        let v = s.api_key_input.text.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    next.cwd = s.cwd_input.text.trim().to_string();
    next.request_timeout_ms = timeout_min * 60_000;
    next.max_sessions = max_sessions;
    next.idle_session_ttl_ms = idle_min * 60_000;
    next.xai_api_key = {
        let v = s.xai_key_input.text.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    next.proxy_url = {
        let v = s.proxy_url_input.text.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    next.router_proxy_port = router_port;
    next.opencode_providers = s
        .opencode_providers_input
        .text
        .split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect();
    next.model_map = model_map;
    for (key, input) in &s.provider_proxy_inputs {
        if let Some(entry) = next.provider_proxies.get_mut(key) {
            let trimmed = input.text.trim();
            entry.proxy_url = (!trimmed.is_empty()).then(|| trimmed.to_string());
        }
    }
    next.provider_proxies.retain(|_, cfg| {
        !(cfg.mode == ProxyMode::Inherit && cfg.identity_mode == IdentityMode::Inherit)
    });
    for (i, rule) in next.router_rules.iter_mut().enumerate() {
        if let Some(input) = s.router_rule_inputs.get(i) {
            let pattern = input.text.trim().to_lowercase();
            if !pattern.is_empty() {
                rule.pattern = pattern;
            }
        }
    }
    next.router_rules.retain(|r| !r.pattern.trim().is_empty());

    s.draft = next.clone();
    s.settings_message = None;

    let Some(f) = s.facade.clone() else {
        // Headless preview without a backend: keep edits in memory.
        s.settings = next.clone();
        s.draft = next;
        s.settings_message = Some((true, "Настройки сохранены (предпросмотр)".to_string()));
        return;
    };

    s.busy.saving = true;
    s.latest_settings_action.request((SettingsOp::Save, f), move |(op, f)| {
        let result = f.save_settings(next, true);
        (op, result)
    });
}

pub(crate) fn reset_settings_draft(s: &mut State) {
    s.draft = s.settings.clone();
    let saved = s.settings.clone();
    s.sync_inputs(&saved);
    s.settings_message = None;
    s.proxy_test_message = None;
    s.external_test_message = None;
}

pub(crate) fn router_toggle_rule(s: &mut State, index: usize) {
    if let Some(rule) = s.draft.router_rules.get_mut(index) {
        rule.enabled = !rule.enabled;
    }
}

pub(crate) fn router_cycle_rule_action(s: &mut State, index: usize) {
    if let Some(rule) = s.draft.router_rules.get_mut(index) {
        rule.action = match rule.action {
            RouteAction::Proxy => RouteAction::Direct,
            RouteAction::Direct => RouteAction::Proxy,
        };
    }
}

pub(crate) fn router_remove_rule(s: &mut State, index: usize) {
    if index < s.draft.router_rules.len() {
        s.draft.router_rules.remove(index);
    }
    if index < s.router_rule_inputs.len() {
        s.router_rule_inputs.remove(index);
    }
}

pub(crate) fn router_add_rule(s: &mut State) {
    let pattern = s.router_new_rule_input.text.trim().to_lowercase();
    if pattern.is_empty() {
        return;
    }
    if s.draft.router_rules.iter().any(|r| r.pattern == pattern) {
        s.router_new_rule_input = TextEdit::new("");
        return;
    }
    s.draft.router_rules.push(RouteRule {
        pattern: pattern.clone(),
        action: RouteAction::Proxy,
        enabled: true,
    });
    s.router_rule_inputs.push(TextEdit::new(pattern));
    s.router_new_rule_input = TextEdit::new("");
}

pub(crate) fn router_reset_rules(s: &mut State) {
    let defaults = ai_proxy_desktop_lib::facade::default_router_rules();
    s.draft.router_rules = defaults;
    s.router_rule_inputs = s
        .draft
        .router_rules
        .iter()
        .map(|r| TextEdit::new(r.pattern.clone()))
        .collect();
}

pub(crate) fn test_proxy_connection_action(s: &mut State) {
    let url = s.proxy_url_input.text.trim().to_string();
    s.proxy_test_message = None;
    let Some(f) = s.facade.clone() else {
        s.proxy_test_message = Some((
            true,
            "Тест прокси доступен только в запущенном приложении".to_string(),
        ));
        return;
    };
    s.latest_proxy_test.request(url, move |url| {
        f.test_proxy_connection(url, None).map(|result| {
            let mut msg = format!("Прокси работает: ответ за {} мс", result.latency_ms);
            if let Some(ip) = result.external_ip {
                msg.push_str(&format!(", внешний IP {ip}"));
            }
            if let Some(country) = result.country {
                msg.push_str(&format!(" ({country})"));
            }
            msg
        })
    });
}

pub(crate) fn refresh_system_proxy_state_action(s: &mut State) {
    if let Some(f) = &s.facade {
        s.system_proxy_state = Some(f.system_proxy_state());
    }
}

pub(crate) fn apply_system_proxy_action(s: &mut State) {
    let url = s.proxy_url_input.text.trim().to_string();
    if url.is_empty() && !s.draft.router_proxy_enabled {
        s.settings_message = Some((
            false,
            "Укажите внешний прокси или включите локальный роутер-прокси".to_string(),
        ));
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    s.latest_system_proxy
        .request((SysProxyAction::Apply(url), f), |(action, f)| {
            let outcome = match &action {
                SysProxyAction::Apply(url) => f.apply_system_proxy(url),
                SysProxyAction::Restore => f.restore_system_proxy(),
            };
            (action, outcome)
        });
}

pub(crate) fn restore_system_proxy_action(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    s.latest_system_proxy
        .request((SysProxyAction::Restore, f), |(action, f)| {
            (action, f.restore_system_proxy())
        });
}

pub(crate) fn reset_external_form(s: &mut State) {
    s.ext_edit_id = None;
    s.ext_name_input = TextEdit::new("");
    s.ext_base_url_input = TextEdit::new("");
    s.ext_api_key_input = TextEdit::new("");
    s.ext_models_input = TextEdit::new("");
    s.ext_proxy_url_input = TextEdit::new("");
    s.ext_max_tokens_input = TextEdit::new("");
    s.ext_headers_input = TextEdit::new("");
    s.ext_format = ExternalApiFormat::Openai;
    s.ext_proxy_mode = ProxyMode::Inherit;
    s.ext_conversation_memory = false;
    s.ext_free_only = false;
    s.external_test_message = None;
}

pub(crate) fn edit_external_provider_action(s: &mut State, id: String) {
    let Some(cfg) = s
        .draft
        .external_providers
        .iter()
        .find(|p| p.id == id)
        .cloned()
    else {
        return;
    };
    s.ext_edit_id = Some(cfg.id.clone());
    s.ext_name_input = TextEdit::new(cfg.display_name.clone());
    s.ext_base_url_input = TextEdit::new(cfg.base_url.clone());
    s.ext_api_key_input = TextEdit::new(cfg.api_key.clone().unwrap_or_default());
    s.ext_models_input = TextEdit::new(
        cfg.manual_models
            .iter()
            .map(|m| match &m.name {
                Some(name) if !name.is_empty() => format!("{} = {name}", m.id),
                _ => m.id.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    );
    s.ext_proxy_url_input = TextEdit::new(cfg.proxy_url.clone().unwrap_or_default());
    s.ext_max_tokens_input = TextEdit::new(
        cfg.max_output_tokens
            .map(|v| v.to_string())
            .unwrap_or_default(),
    );
    let mut header_lines: Vec<String> = cfg
        .extra_headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    header_lines.sort();
    s.ext_headers_input = TextEdit::new(header_lines.join("\n"));
    s.ext_format = cfg.api_format;
    s.ext_proxy_mode = cfg.proxy_mode;
    s.ext_conversation_memory = cfg.conversation_memory;
    s.ext_free_only = cfg.free_only;
    s.external_test_message = None;
}

fn build_external_config_from_form(s: &State) -> Result<ExternalProviderConfig, String> {
    let name = s.ext_name_input.text.trim();
    let base_url = s.ext_base_url_input.text.trim();
    if name.is_empty() {
        return Err("Укажите название провайдера".to_string());
    }
    if base_url.is_empty() {
        return Err("Укажите base URL".to_string());
    }
    let id = s
        .ext_edit_id
        .clone()
        .unwrap_or_else(|| format!("ext-{}", slugify(name)));
    let mut manual_models = Vec::new();
    for line in s.ext_models_input.text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (model_id, model_name) = match trimmed.split_once('=') {
            Some((a, b)) => (a.trim().to_string(), {
                let n = b.trim();
                (!n.is_empty()).then(|| n.to_string())
            }),
            None => (trimmed.to_string(), None),
        };
        if !model_id.is_empty()
            && !manual_models
                .iter()
                .any(|m: &ExternalManualModel| m.id.eq_ignore_ascii_case(&model_id))
        {
            manual_models.push(ExternalManualModel {
                id: model_id,
                name: model_name,
            });
        }
    }
    let mut extra_headers = HashMap::new();
    for line in s.ext_headers_input.text.lines() {
        if let Some((key, value)) = line.split_once(':') {
            let key = key.trim();
            if !key.is_empty() {
                extra_headers.insert(key.to_string(), value.trim().to_string());
            }
        }
    }
    let max_output_tokens = {
        let raw = s.ext_max_tokens_input.text.trim();
        if raw.is_empty() {
            None
        } else {
            let value = raw
                .parse::<u32>()
                .map_err(|_| "Лимит токенов ответа должен быть числом".to_string())?;
            (value > 0).then_some(value)
        }
    };
    let existing_enabled = s
        .draft
        .external_providers
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.enabled)
        .unwrap_or(true);
    Ok(ExternalProviderConfig {
        id,
        display_name: name.to_string(),
        base_url: base_url.to_string(),
        api_key: {
            let v = s.ext_api_key_input.text.trim();
            (!v.is_empty()).then(|| v.to_string())
        },
        enabled: existing_enabled,
        api_format: s.ext_format,
        manual_models,
        proxy_mode: s.ext_proxy_mode,
        proxy_url: {
            let v = s.ext_proxy_url_input.text.trim();
            (!v.is_empty()).then(|| v.to_string())
        },
        extra_headers,
        max_output_tokens,
        conversation_memory: s.ext_conversation_memory,
        free_only: s.ext_free_only,
    })
}

pub(crate) fn save_external_form_action(s: &mut State) {
    let cfg = match build_external_config_from_form(s) {
        Ok(cfg) => cfg,
        Err(err) => {
            s.external_test_message = Some((false, err));
            return;
        }
    };
    let id = cfg.id.clone();
    s.draft.external_providers.retain(|p| p.id != id);
    s.draft.external_providers.push(cfg);
    reset_external_form(s);
    s.settings_message =
        Some((true, "Провайдер добавлен в черновик — нажмите «Сохранить»".to_string()));
}

pub(crate) fn toggle_external_provider_draft(s: &mut State, id: String) {
    if let Some(cfg) = s.draft.external_providers.iter_mut().find(|p| p.id == id) {
        cfg.enabled = !cfg.enabled;
    }
}

pub(crate) fn remove_external_provider_draft(s: &mut State, id: String) {
    s.draft.external_providers.retain(|p| p.id != id);
    if s.ext_edit_id.as_deref() == Some(id.as_str()) {
        reset_external_form(s);
    }
}

pub(crate) fn test_external_form_action(s: &mut State) {
    let cfg = match build_external_config_from_form(s) {
        Ok(cfg) => cfg,
        Err(err) => {
            s.external_test_message = Some((false, err));
            return;
        }
    };
    s.external_test_message = None;
    let Some(f) = s.facade.clone() else {
        s.external_test_message = Some((
            true,
            "Тест доступен только в запущенном приложении".to_string(),
        ));
        return;
    };
    s.latest_external_test.request(cfg, move |cfg| {
        f.test_external_provider(cfg).map(|result| {
            let sample = if result.sample_models.is_empty() {
                String::new()
            } else {
                format!(" · {}", result.sample_models.join(", "))
            };
            format!(
                "Провайдер доступен: {} моделей за {} мс{sample}",
                result.models_count, result.latency_ms
            )
        })
    });
}

pub(crate) fn regenerate_api_key_action(s: &mut State) {
    s.confirm_regenerate_key = false;
    if s.busy.regenerating_key {
        return;
    }
    let Some(f) = s.facade.clone() else {
        s.settings_message = Some((true, "Ключ перегенерирован (предпросмотр)".to_string()));
        return;
    };
    s.busy.regenerating_key = true;
    s.latest_settings_action
        .request((SettingsOp::RegenerateKey, f), move |(op, f)| {
            (op, f.regenerate_api_key())
        });
}

pub(crate) fn check_updates(s: &mut State) {
    if s.busy.update_check {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    let include_prereleases = s.settings.receive_beta_updates;
    s.busy.update_check = true;
    s.update_error = None;
    s.update_message = None;
    s.latest_update_check
        .request(include_prereleases, move |include| {
            f.check_for_updates(include)
        });
}

pub(crate) fn download_update(s: &mut State) {
    if s.busy.update_download || s.busy.update_install {
        return;
    }
    let Some(info) = s.update_info.clone() else { return };
    let Some(f) = s.facade.clone() else { return };
    let req = DownloadRequest {
        asset_url: info.asset_url.clone(),
        asset_name: info.asset_name.clone(),
        asset_sha256_url: info.asset_sha256_url.clone(),
        release_url: info.release_url.clone(),
        version: info.latest_version.clone(),
    };
    s.busy.update_download = true;
    s.update_error = None;
    s.update_message = Some("Подключение к GitHub Releases…".to_string());
    s.latest_download.request(req, move |req| {
        f.download_update_headless(
            req.asset_url,
            req.asset_name,
            req.asset_sha256_url,
            req.release_url,
            req.version,
        )
    });
}

pub(crate) fn install_update(s: &mut State) {
    if s.busy.update_install || s.busy.update_download {
        return;
    }
    let Some(f) = s.facade.clone() else { return };
    s.busy.update_install = true;
    s.update_error = None;
    s.update_message = Some("Установка обновления…".to_string());
    s.latest_install
        .request((), move |_| f.install_downloaded_update_headless());
}

pub(crate) fn clear_current_logs(s: &mut State) {
    s.confirm_clear_logs = false;
    let Some(f) = &s.facade else { return };
    let kind = if s.logs_tab == LogsTab::Requests {
        "requests"
    } else {
        "app"
    };
    if let Err(err) = f.clear_logs(kind) {
        s.logs_error = Some(err);
        return;
    }
    if s.logs_tab == LogsTab::Requests {
        s.request_logs = Vec::new();
    } else {
        s.app_logs = Vec::new();
    }
    refresh_logs_page(s);
}

pub(crate) fn select_logs_tab(s: &mut State, tab: LogsTab) {
    if s.logs_tab == tab {
        return;
    }
    s.logs_tab = tab;
    s.logs_error = None;
    request_logs(s);
}

pub(crate) fn set_logs_search(s: &mut State) {
    request_logs(s);
}

/// Periodic lightweight poll used by the real window, never by headless snaps.
pub(crate) fn start_periodic_refresh(handle: rune::AppHandle<State>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        crate::reapply_window_chrome();
        handle.update_if(|s, tx| {
            if s.facade.is_some() && !s.headless {
                request_status(s);
                if s.tab == Tab::Logs {
                    request_logs(s);
                }
                if s.tab == Tab::Overview {
                    refresh_gateway_configs(s);
                }
                let waiting: Vec<String> = s
                    .acp_login
                    .iter()
                    .filter(|(_, flow)| flow.phase == "waiting")
                    .map(|(id, _)| id.clone())
                    .collect();
                if !waiting.is_empty() {
                    request_acp_auth_for(s, waiting);
                }
                tx.instant();
            }
            false
        });
    });
}

/// Reads the AI Proxy presence in each client config (Claude, Codex, OpenCode).
fn gateway_configs_snapshot(
    facade: Option<&Arc<Facade>>,
) -> HashMap<&'static str, GatewayConfigState> {
    let state_for = |gateway: &str| match facade {
        Some(f) => f.gateway_config_state(gateway),
        None => GatewayConfigState::Missing,
    };
    [
        ("claude", state_for("claude")),
        ("codex", state_for("codex")),
        ("opencode", state_for("opencode")),
    ]
    .into_iter()
    .collect()
}

pub(crate) fn refresh_gateway_configs(s: &mut State) {
    s.gateway_configs = gateway_configs_snapshot(s.facade.as_ref());
}

pub(crate) fn write_gateway_action(s: &mut State, gateway: &'static str, model: Option<String>) {
    if s.gateway_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else {
        s.gateway_message = Some((
            false,
            "Сохранение настроек доступно только в запущенном приложении".to_string(),
        ));
        return;
    };
    s.gateway_busy = Some(gateway);
    s.gateway_message = None;
    s.latest_gateway
        .request((gateway.to_string(), model), move |(gw, model)| {
            let result = f.write_gateway_config(&gw, model.as_deref());
            (gw, result)
        });
}

pub(crate) fn remove_gateway_action(s: &mut State, gateway: &'static str) {
    if s.gateway_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else {
        s.gateway_message = Some((
            false,
            "Удаление настроек доступно только в запущенном приложении".to_string(),
        ));
        return;
    };
    s.gateway_busy = Some(gateway);
    s.gateway_message = None;
    s.latest_gateway_remove.request(gateway.to_string(), move |gw| {
        let result = f.remove_gateway_config(&gw);
        (gw, result)
    });
}

pub(crate) fn poll(s: &mut State, _dt: f64, tx: &mut Tx) -> bool {
    let mut dirty = false;

    if let Some((_gateway, res)) = s.latest_gateway.take() {
        s.gateway_busy = None;
        s.gateway_message = Some(match res {
            Ok(path) => (true, format!("Настройки AI Proxy сохранены: {path}")),
            Err(err) => (false, format!("Не удалось сохранить настройки: {err}")),
        });
        refresh_gateway_configs(s);
        dirty = true;
    }

    if let Some((_gateway, res)) = s.latest_gateway_remove.take() {
        s.gateway_busy = None;
        s.gateway_message = Some(match res {
            Ok(path) => (true, format!("Настройки AI Proxy удалены: {path}")),
            Err(err) => (false, format!("Не удалось удалить настройки: {err}")),
        });
        refresh_gateway_configs(s);
        dirty = true;
    }

    if let Some(res) = s.latest_status.take() {
        s.busy.status = false;
        match res {
            Ok(status) => {
                s.status = Some(status);
                s.status_error = None;
            }
            Err(err) => s.status_error = Some(err),
        }
        dirty = true;
    }

    if let Some(res) = s.latest_models.take() {
        let was_warming = s.warming_up || s.warming_backend.is_some();
        s.busy.models = false;
        s.warming_up = false;
        s.warming_backend = None;
        match res {
            Ok(models) => {
                s.models = models;
                s.models_error = None;
            }
            Err(err) => s.models_error = Some(err),
        }
        if was_warming {
            request_status(s);
        }
        dirty = true;
    }

    if let Some(res) = s.latest_req_logs.take() {
        s.busy.logs = false;
        match res {
            Ok(logs) => {
                s.request_logs = logs;
                s.logs_error = None;
            }
            Err(err) => s.logs_error = Some(err),
        }
        dirty = true;
    }

    if let Some(res) = s.latest_app_logs.take() {
        s.busy.logs = false;
        match res {
            Ok(logs) => {
                s.app_logs = logs;
                s.logs_error = None;
            }
            Err(err) => s.logs_error = Some(err),
        }
        dirty = true;
    }

    if let Some(res) = s.latest_usage.take() {
        s.busy.usage = false;
        if let Ok(usage) = res {
            s.usage = Some(usage);
        }
        dirty = true;
    }

    if let Some(res) = s.latest_accounts.take() {
        s.busy.accounts = false;
        match res {
            Ok((rt, accounts)) => {
                s.runtimes = Some(rt);
                s.accounts = accounts;
                s.accounts_error = None;
            }
            Err(err) => s.accounts_error = Some(err),
        }
        dirty = true;
    }

    if let Some((action, res)) = s.latest_account_action.take() {
        s.account_busy = None;
        match res {
            Ok(outcome) => match outcome {
                AccountOutcome::Message(msg) => {
                    s.accounts_feedback = Some((true, msg));
                }
                AccountOutcome::AddedProvider {
                    provider,
                    account_id,
                    label,
                } => {
                    s.accounts_feedback = Some((
                        true,
                        format!("Добавлен аккаунт {provider}: {label}"),
                    ));
                    let _ = account_id;
                }
                AccountOutcome::InstalledAcp { agent, binary } => {
                    let existed = s
                        .settings
                        .custom_acp_agents
                        .iter()
                        .any(|a| a.id == agent.id || a.name == agent.name);
                    let mut agents = s.settings.custom_acp_agents.clone();
                    upsert_custom_acp_agent(
                        &mut agents,
                        CustomAcpAgentConfig {
                            id: agent.id.clone(),
                            name: agent.name.clone(),
                            command: binary.command,
                            args: binary.args,
                            env: HashMap::new(),
                            cwd: None,
                            auth_method_id: None,
                            enabled: true,
                        },
                    );
                    persist_custom_acp_agents(s, agents);
                    s.acp_install_progress.remove(&agent.id);
                    s.accounts_feedback = Some((
                        true,
                        if existed {
                            format!("{} обновлён", agent.name)
                        } else {
                            format!("{} установлен и добавлен", agent.name)
                        },
                    ));
                }
                AccountOutcome::AcpLoginStarted { agent_id, start } => {
                    if start.kind == "device" {
                        s.acp_login.insert(
                            agent_id.clone(),
                            AcpLoginFlowState {
                                phase: "waiting".to_string(),
                                verification_url: start.verification_url.clone(),
                                code: start.code.clone(),
                                message: None,
                                error: None,
                            },
                        );
                    } else {
                        s.acp_login.insert(
                            agent_id.clone(),
                            AcpLoginFlowState {
                                phase: "done".to_string(),
                                verification_url: None,
                                code: None,
                                message: start.message.clone(),
                                error: None,
                            },
                        );
                        s.accounts_feedback = Some((
                            true,
                            start
                                .message
                                .clone()
                                .unwrap_or_else(|| "Вход выполнен".to_string()),
                        ));
                    }
                    request_acp_auth_for(s, vec![agent_id]);
                }
            },
            Err(err) => {
                if let AccountAction::AcpLoginStart { agent_id } = action {
                    s.acp_login.insert(
                        agent_id,
                        AcpLoginFlowState {
                            phase: "error".to_string(),
                            verification_url: None,
                            code: None,
                            message: None,
                            error: Some(err),
                        },
                    );
                } else {
                    s.accounts_feedback = Some((false, err));
                }
            }
        }
        refresh_accounts_page(s);
        dirty = true;
    }

    if let Some(res) = s.latest_acp_registry.take() {
        s.acp_registry_loading = false;
        match res {
            Ok(agents) => {
                s.acp_registry = agents;
                s.acp_registry_error = None;
                s.acp_registry_loaded = true;
            }
            Err(err) => s.acp_registry_error = Some(err),
        }
        dirty = true;
    }

    if let Some(res) = s.latest_acp_auth.take() {
        if let Ok(map) = res {
            for (agent_id, status) in &map {
                if status.signed_in == Some(true) {
                    if let Some(flow) = s.acp_login.get_mut(agent_id) {
                        if flow.phase == "waiting" || flow.phase == "starting" {
                            flow.phase = "done".to_string();
                            flow.message = Some(
                                status
                                    .email
                                    .clone()
                                    .unwrap_or_else(|| "Вход выполнен".to_string()),
                            );
                            flow.error = None;
                            s.accounts_feedback = Some((
                                true,
                                format!(
                                    "Вход выполнен{}",
                                    status
                                        .email
                                        .as_ref()
                                        .map(|e| format!(": {e}"))
                                        .unwrap_or_default()
                                ),
                            ));
                        }
                    }
                }
            }
            s.acp_auth.extend(map);
        }
        dirty = true;
    }

    if let Some(res) = s.latest_proxy_test.take() {
        s.proxy_test_message = Some(match res {
            Ok(msg) => (true, msg),
            Err(err) => (false, format!("Ошибка проверки прокси: {err}")),
        });
        dirty = true;
    }

    if let Some(res) = s.latest_external_test.take() {
        s.external_test_message = Some(match res {
            Ok(msg) => (true, msg),
            Err(err) => (false, format!("Ошибка проверки провайдера: {err}")),
        });
        dirty = true;
    }

    if let Some((action, res)) = s.latest_system_proxy.take() {
        match res {
            Ok(state) => {
                s.system_proxy_state = Some(state);
                if matches!(action, SysProxyAction::Apply(_)) {
                    s.settings_message =
                        Some((true, "Системный прокси Windows обновлён".to_string()));
                } else if matches!(action, SysProxyAction::Restore) {
                    s.settings_message =
                        Some((true, "Системный прокси Windows восстановлен".to_string()));
                }
            }
            Err(err) => {
                s.settings_message = Some((false, format!("Системный прокси: {err}")));
                refresh_system_proxy_state_action(s);
            }
        }
        dirty = true;
    }

    if let Some(res) = s.latest_chats.take() {
        match res {
            Ok(snapshot) => {
                let active_changed = s.active_chat_id != snapshot.active_chat_id;
                if active_changed {
                    if let Some(chat) = snapshot
                        .active_chat_id
                        .as_deref()
                        .and_then(|id| snapshot.chats.iter().find(|c| c.id == id))
                    {
                        sync_chat_fields_from_chat(s, chat);
                    }
                }
                s.chats = snapshot.chats;
                s.active_chat_id = snapshot.active_chat_id;
                s.chat_messages = snapshot.messages;
                s.chat_error = None;
            }
            Err(err) => s.chat_error = Some(err),
        }
        if let Some(pending) = s.chat_pending_send.take() {
            if !s.busy.chat_send {
                if s.active_chat_id.as_deref() == Some(pending.chat_id.as_str()) {
                    start_chat_send(s, pending);
                } else {
                    s.chat_queue.push_front(pending);
                }
            }
        }
        dirty = true;
    }

    let (stream_rev, stream_text, stream_thinking) = {
        let b = s.chat_stream.lock().unwrap_or_else(|e| e.into_inner());
        (b.rev, b.text.clone(), b.thinking.clone())
    };
    if stream_rev != s.chat_stream_seen {
        s.chat_stream_seen = stream_rev;
        s.chat_stream_text = stream_text;
        s.chat_stream_thinking = stream_thinking;
        dirty = true;
    }

    if let Some(res) = s.latest_chat_send.take() {
        s.busy.chat_send = false;
        s.chat_generating_chat_id = None;
        let new_rev = if let Ok(mut buffer) = s.chat_stream.lock() {
            buffer.text.clear();
            buffer.thinking.clear();
            buffer.rev = buffer.rev.wrapping_add(1);
            Some(buffer.rev)
        } else {
            None
        };
        if let Some(rev) = new_rev {
            s.chat_stream_seen = rev;
        }
        s.chat_stream_text.clear();
        s.chat_stream_thinking.clear();
        match res {
            Ok(_assistant_msg) => {
                s.chat_error = None;
            }
            Err(err) => {
                s.chat_error = Some(err);
            }
        }
        if let Some(next) = s.chat_queue.pop_front() {
            s.chat_pending_send = Some(next);
        }
        refresh_chats(s);
        dirty = true;
    }

    if let Some((op, res)) = s.latest_proxy_action.take() {
        s.busy.action = false;
        match res {
            Ok(status) => {
                s.status = Some(status);
                s.action_error = None;
                request_models(s);
            }
            Err(err) => {
                s.action_error = Some(match op {
                    ProxyOp::Start => format!("Не удалось запустить прокси: {err}"),
                    ProxyOp::Stop => format!("Не удалось остановить прокси: {err}"),
                    ProxyOp::Restart => format!("Не удалось перезапустить прокси: {err}"),
                });
                request_status(s);
            }
        }
        dirty = true;
    }

    if let Some((op, res)) = s.latest_settings_action.take() {
        match op {
            SettingsOp::Save => {
                s.busy.saving = false;
                match res {
                    Ok(saved) => {
                        let channel_changed =
                            s.settings.receive_beta_updates != saved.receive_beta_updates;
                        s.settings = saved.clone();
                        s.draft = saved.clone();
                        s.sync_inputs(&saved);
                        s.settings_message = Some((true, "Настройки сохранены".to_string()));
                        refresh_system_proxy_state_action(s);
                        if channel_changed {
                            s.update_info = None;
                            s.update_download = None;
                            s.update_error = None;
                            s.update_message = Some(
                                "Канал обновлений изменён — проверьте обновления снова".to_string(),
                            );
                        }
                        request_status(s);
                        request_models(s);
                    }
                    Err(err) => {
                        s.settings_message = Some((false, format!("Не удалось сохранить: {err}")));
                    }
                }
            }
            SettingsOp::SaveModels => {
                match res {
                    Ok(saved) => {
                        s.settings = saved.clone();
                        request_status(s);
                        request_models(s);
                    }
                    Err(err) => {
                        s.settings_message =
                            Some((false, format!("Не удалось сохранить модели: {err}")));
                        request_models(s);
                    }
                }
            }
            SettingsOp::RegenerateKey => {
                s.busy.regenerating_key = false;
                match res {
                    Ok(saved) => {
                        s.draft.api_key = saved.api_key.clone();
                        s.api_key_input =
                            TextEdit::new(saved.api_key.clone().unwrap_or_default());
                        s.settings = saved;
                        s.settings_message = Some((true, "Ключ API обновлён".to_string()));
                    }
                    Err(err) => {
                        s.settings_message =
                            Some((false, format!("Не удалось обновить ключ: {err}")));
                    }
                }
            }
        }
        dirty = true;
    }

    if let Some(res) = s.latest_update_check.take() {
        s.busy.update_check = false;
        let auto_download = std::mem::take(&mut s.tray_popup.auto_download_update);
        match res {
            Ok(info) => {
                if auto_download {
                    s.tray_popup.checked_update = !info.has_update;
                }
                if !info.has_update {
                    let channel = if s.settings.receive_beta_updates {
                        "стабильные и бета-версии"
                    } else {
                        "стабильные версии"
                    };
                    s.update_message =
                        Some(format!("Установлена последняя версия ({channel})"));
                } else {
                    s.update_message = None;
                }
                if let Some(dl) = &s.update_download {
                    if dl.version != info.latest_version {
                        s.update_download = None;
                    }
                }
                s.update_error = None;
                let should_download = info.has_update && info.asset_url.is_some();
                s.update_info = Some(info);
                if should_download {
                    download_update(s);
                }
            }
            Err(err) => s.update_error = Some(err),
        }
        dirty = true;
    }

    if let Some(res) = s.latest_download.take() {
        s.busy.update_download = false;
        match res {
            Ok(state) => {
                s.update_message = Some(state.message.clone());
                if state.error.is_some() {
                    s.update_error = state.error.clone();
                }
                s.update_download = Some(state);
            }
            Err(err) => {
                s.update_download = None;
                s.update_message = None;
                s.update_error = Some(err);
            }
        }
        dirty = true;
    }

    if let Some(res) = s.latest_install.take() {
        s.busy.update_install = false;
        match res {
            Ok((message, should_restart)) => {
                s.update_message = Some(message);
                if should_restart {
                    s.shutting_down = true;
                    if let Some(facade) = s.facade.clone() {
                        std::thread::spawn(move || facade.shutdown());
                    }
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(600));
                        std::process::exit(0);
                    });
                }
            }
            Err(err) => {
                s.update_message = None;
                s.update_error = Some(err);
            }
        }
        dirty = true;
    }

    let progress_snapshot = s
        .install_progress
        .lock()
        .map(|map| map.clone())
        .unwrap_or_default();
    let mut acp_progress = HashMap::new();
    let mut runtime_progress = HashMap::new();
    for (key, value) in progress_snapshot {
        if let Some(id) = key.strip_prefix("acp:") {
            acp_progress.insert(id.to_string(), value);
        } else if let Some(provider) = key.strip_prefix("runtime:") {
            runtime_progress.insert(provider.to_string(), value);
        }
    }
    if s.acp_install_progress != acp_progress || s.runtime_install_progress != runtime_progress
    {
        s.acp_install_progress = acp_progress;
        s.runtime_install_progress = runtime_progress;
        dirty = true;
    }

    if resize_tray_popup_if_needed(s) {
        dirty = true;
    }
    if dirty {
        tx.instant();
    }
    dirty
}
