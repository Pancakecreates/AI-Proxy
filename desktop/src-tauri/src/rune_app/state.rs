//! Application state and the window-free async bridge to the proxy backend.

use ai_proxy_desktop_lib::facade::{
    AccountQuotaReport, AppLogEntry, AppSettings, AppUpdateInfo, BackendHealthStatus, BackendKind,
    BackendModelEntry, ChatMessageRecord, ChatSummary, DetectedRuntimes, Facade,
    ProxyRuntimeStatus, QuotaWindowInfo, RequestLogEntry, UpdateDownloadState, UsageSummary,
};
use rune::{CloseResponse, Latest, TextEdit, Tx, Waker};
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
            Self::Chat => "Тест-чат",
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

#[derive(Default)]
pub(crate) struct TrayPopupState {
    pub open: bool,
    pub auto_download_update: bool,
}

pub(crate) struct ChatSnapshot {
    pub chats: Vec<ChatSummary>,
    pub active_chat_id: Option<String>,
    pub messages: Vec<ChatMessageRecord>,
}

pub(crate) struct State {
    pub facade: Option<std::sync::Arc<Facade>>,
    pub main_handle: Option<rune::AppHandle<State>>,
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
    pub model_search: TextEdit,
    pub log_search: TextEdit,
    pub chat_input: TextEdit,
    pub autostart_enabled: bool,
    pub confirm_regenerate_key: bool,
    pub confirm_clear_logs: bool,
    pub confirm_delete_chat: Option<String>,
    pub copied_link: Option<&'static str>,
    pub gateway_busy: Option<&'static str>,
    pub gateway_message: Option<(bool, String)>,

    pub status: Option<ProxyRuntimeStatus>,
    pub status_error: Option<String>,
    pub models: Vec<BackendModelEntry>,
    pub models_error: Option<String>,
    pub request_logs: Vec<RequestLogEntry>,
    pub app_logs: Vec<AppLogEntry>,
    pub logs_error: Option<String>,
    pub usage: Option<UsageSummary>,
    pub runtimes: Option<DetectedRuntimes>,
    pub accounts: Vec<AccountQuotaReport>,
    pub accounts_error: Option<String>,
    pub chats: Vec<ChatSummary>,
    pub active_chat_id: Option<String>,
    pub chat_messages: Vec<ChatMessageRecord>,
    pub chat_error: Option<String>,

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
    pub latest_chats: Latest<Result<ChatSnapshot, String>>,
    pub latest_chat_send: Latest<Result<ChatMessageRecord, String>>,
    pub latest_gateway: Latest<(String, Result<String, String>)>,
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
        Self {
            facade,
            main_handle: None,
            headless,
            shutting_down: false,
            tray_popup: TrayPopupState::default(),
            fatal_error,
            tab: Tab::Overview,
            logs_tab: LogsTab::Requests,
            host_input: TextEdit::new(settings.host.clone()),
            anthropic_port_input: TextEdit::new(settings.anthropic_port.to_string()),
            openai_port_input: TextEdit::new(settings.openai_port.to_string()),
            model_search: TextEdit::new(""),
            log_search: TextEdit::new(""),
            chat_input: TextEdit::new(""),
            autostart_enabled: !headless && Facade::autostart_enabled(),
            confirm_regenerate_key: false,
            confirm_clear_logs: false,
            confirm_delete_chat: None,
            copied_link: None,
            gateway_busy: None,
            gateway_message: None,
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
            runtimes: None,
            accounts: Vec::new(),
            accounts_error: None,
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
            latest_chats: Latest::default(),
            latest_chat_send: Latest::default(),
            latest_gateway: Latest::default(),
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
    }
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
    s.latest_status.set_waker(waker.clone());
    s.latest_models.set_waker(waker.clone());
    s.latest_req_logs.set_waker(waker.clone());
    s.latest_app_logs.set_waker(waker.clone());
    s.latest_usage.set_waker(waker.clone());
    s.latest_accounts.set_waker(waker.clone());
    s.latest_chats.set_waker(waker.clone());
    s.latest_chat_send.set_waker(waker.clone());
    s.latest_gateway.set_waker(waker.clone());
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
        s.latest_app_logs.request((), move |_| f.query_app_logs(Some(400), None));
    }
}

pub(crate) fn request_usage(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    s.busy.usage = true;
    s.latest_usage.request((), move |_| f.usage_summary(Some(30)));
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

pub(crate) fn open_tray_popup(
    s: &mut State,
    popup: &rune::WindowHandle,
    tray_rect: Option<[i32; 4]>,
) {
    s.tray_popup.open = true;
    s.tray_popup.auto_download_update = false;
    if let Some(f) = &s.facade {
        if let Some(dl) = f.get_update_download_state() {
            s.update_download = Some(dl);
        }
    }
    request_status(s);
    request_models(s);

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
        (crate::tray_popup::POPUP_HEIGHT * scale).round() as i32,
    );
    let (px, py) = crate::tray_popup::popup_position(tray_rect, popup_size, work_area);
    popup.resize_instant((crate::tray_popup::POPUP_WIDTH, crate::tray_popup::POPUP_HEIGHT));
    popup.set_position((px, py));
    popup.open();
    popup.focus();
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
        return;
    }
    match Facade::set_autostart(target) {
        Ok(enabled) => {
            s.autostart_enabled = enabled;
            s.settings_message = Some((
                true,
                if enabled {
                    "Автозапуск с Windows включён".to_string()
                } else {
                    "Автозапуск с Windows отключён".to_string()
                },
            ));
        }
        Err(err) => {
            s.settings_message = Some((false, format!("Не удалось изменить автозапуск: {err}")));
        }
    }
}

pub(crate) fn refresh_accounts_page(s: &mut State) {
    let Some(f) = s.facade.clone() else { return };
    s.busy.accounts = true;
    s.accounts_error = None;
    s.latest_accounts.request((), move |_| {
        let rt = f.detect_runtimes()?;
        let accounts = f.accounts_and_quotas()?;
        Ok((rt, accounts))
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

pub(crate) fn create_chat_action(s: &mut State) {
    let Some(f) = &s.facade else { return };
    let model = s
        .models
        .first()
        .map(|m| m.id.clone())
        .unwrap_or_else(|| "gpt-5.2-codex".to_string());
    match f.create_chat(
        "Новый тест-чат".into(),
        model,
        "openai".into(),
        String::new(),
        String::new(),
    ) {
        Ok(chat) => {
            let chat_id = chat.id.clone();
            s.active_chat_id = Some(chat_id.clone());
            s.chats.insert(0, chat);
            s.chat_messages = Vec::new();
            s.chat_error = None;
            request_chat_snapshot(s, Some(chat_id));
        }
        Err(err) => s.chat_error = Some(err),
    }
}

pub(crate) fn select_chat_action(s: &mut State, chat_id: String) {
    s.active_chat_id = Some(chat_id.clone());
    s.chat_messages = Vec::new();
    s.chat_error = None;
    request_chat_snapshot(s, Some(chat_id));
}

pub(crate) fn delete_chat_action(s: &mut State, chat_id: String) {
    s.confirm_delete_chat = None;
    let Some(f) = &s.facade else { return };
    if let Err(err) = f.delete_chat(&chat_id) {
        s.chat_error = Some(err);
        return;
    }
    refresh_chats(s);
}

pub(crate) fn send_chat_action(s: &mut State) {
    if s.busy.chat_send {
        return;
    }
    let content = s.chat_input.text.trim().to_string();
    if content.is_empty() {
        return;
    }
    let Some(chat_id) = s.active_chat_id.clone() else {
        s.chat_error = Some("Создайте или выберите чат.".to_string());
        return;
    };
    let Some(f) = s.facade.clone() else { return };
    s.chat_input = TextEdit::new("");
    s.busy.chat_send = true;
    s.chat_error = None;
    let optim_msg = ChatMessageRecord {
        id: uuid::Uuid::new_v4().to_string(),
        chat_id: chat_id.clone(),
        role: "user".into(),
        content: content.clone(),
        thinking: String::new(),
        model_id: None,
        effort: None,
        input_tokens: 0,
        output_tokens: 0,
        latency_ms: 0,
        cost_usd: 0.0,
        usage_source: "estimated".into(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    s.chat_messages.push(optim_msg);
    s.latest_chat_send
        .request((chat_id, content), move |(id, text)| {
            f.send_chat_message(&id, &text)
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
        s.settings_message = Some((false, "Порт Anthropic должен быть числом от 1 до 65535".to_string()));
        return;
    };
    let Ok(openai_port) = s.openai_port_input.text.trim().parse::<u16>() else {
        s.settings_message = Some((false, "Порт OpenAI должен быть числом от 1 до 65535".to_string()));
        return;
    };
    if anthropic_port == 0 || openai_port == 0 {
        s.settings_message = Some((false, "Порт должен быть больше нуля".to_string()));
        return;
    }

    let mut next = s.draft.clone();
    next.host = host;
    next.anthropic_port = anthropic_port;
    next.openai_port = openai_port;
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
        handle.update_if(|s, tx| {
            if s.facade.is_some() && !s.headless {
                request_status(s);
                tx.instant();
            }
            false
        });
    });
}

pub(crate) fn write_gateway_action(s: &mut State, gateway: &'static str, model: Option<String>) {
    if s.gateway_busy.is_some() {
        return;
    }
    let Some(f) = s.facade.clone() else {
        s.gateway_message = Some((
            false,
            "Создание файла доступно только в запущенном приложении".to_string(),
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

pub(crate) fn poll(s: &mut State, _dt: f64, tx: &mut Tx) -> bool {
    let mut dirty = false;

    if let Some((_gateway, res)) = s.latest_gateway.take() {
        s.gateway_busy = None;
        s.gateway_message = Some(match res {
            Ok(path) => (true, format!("Файл создан: {path}")),
            Err(err) => (false, format!("Не удалось создать файл: {err}")),
        });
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
        s.busy.models = false;
        match res {
            Ok(models) => {
                s.models = models;
                s.models_error = None;
            }
            Err(err) => s.models_error = Some(err),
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

    if let Some(res) = s.latest_chats.take() {
        match res {
            Ok(snapshot) => {
                s.chats = snapshot.chats;
                s.active_chat_id = snapshot.active_chat_id;
                s.chat_messages = snapshot.messages;
                s.chat_error = None;
            }
            Err(err) => s.chat_error = Some(err),
        }
        dirty = true;
    }

    if let Some(res) = s.latest_chat_send.take() {
        s.busy.chat_send = false;
        match res {
            Ok(_assistant_msg) => {
                s.chat_error = None;
                refresh_chats(s);
            }
            Err(err) => s.chat_error = Some(err),
        }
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
            SettingsOp::RegenerateKey => {
                s.busy.regenerating_key = false;
                match res {
                    Ok(saved) => {
                        s.draft.api_key = saved.api_key.clone();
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
                if !info.has_update {
                    let channel = if s.settings.receive_beta_updates {
                        "стабильные и бета-версии"
                    } else {
                        "стабильные версии"
                    };
                    s.update_message =
                        Some(format!("Установлена последняя версия · канал: {channel}"));
                } else {
                    s.update_message = None;
                }
                if let Some(dl) = &s.update_download {
                    if dl.version != info.latest_version {
                        s.update_download = None;
                    }
                }
                s.update_error = None;
                let has_update = info.has_update;
                s.update_info = Some(info);
                if auto_download && has_update {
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
                    shutdown_once(s);
                    std::process::exit(0);
                }
            }
            Err(err) => {
                s.update_message = None;
                s.update_error = Some(err);
            }
        }
        dirty = true;
    }

    if dirty {
        tx.instant();
    }
    dirty
}
