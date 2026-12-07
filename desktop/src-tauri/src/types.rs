use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DevinMode {
    Bypass,
    AcceptEdits,
    Smart,
    Ask,
    Plan,
}

impl Default for DevinMode {
    fn default() -> Self {
        Self::Bypass
    }
}

impl DevinMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bypass => "bypass",
            Self::AcceptEdits => "accept-edits",
            Self::Smart => "smart",
            Self::Ask => "ask",
            Self::Plan => "plan",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThoughtLevel {
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ThoughtLevel {
    pub const SCALE: [ThoughtLevel; 7] = [
        ThoughtLevel::None,
        ThoughtLevel::Minimal,
        ThoughtLevel::Low,
        ThoughtLevel::Medium,
        ThoughtLevel::High,
        ThoughtLevel::Xhigh,
        ThoughtLevel::Max,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThoughtConfigId {
    ThoughtLevel,
    Effort,
    ReasoningEffort,
}

impl ThoughtConfigId {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ThoughtLevel => "thought_level",
            Self::Effort => "effort",
            Self::ReasoningEffort => "reasoning_effort",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeedMode {
    Standard,
    Fast,
    Ultrafast,
}

impl SpeedMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Fast => "fast",
            Self::Ultrafast => "ultrafast",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShowToolsMode {
    Thinking,
    Text,
    None,
}

impl Default for ShowToolsMode {
    fn default() -> Self {
        Self::Thinking
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProcessModel {
    InProcess,
    Daemon,
}

impl Default for ProcessModel {
    fn default() -> Self {
        Self::InProcess
    }
}

impl ProcessModel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InProcess => "in-process",
            Self::Daemon => "daemon",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Devin,
    Antigravity,
    Opencode,
    Grok,
    Codex,
    Copilot,
    Cursor,
    Cline,
    Mistral,
    Kimi,
    Hermes,
    Custom,
    External,
    Flex,
}

impl BackendKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Devin => "devin",
            Self::Antigravity => "antigravity",
            Self::Opencode => "opencode",
            Self::Grok => "grok",
            Self::Codex => "codex",
            Self::Copilot => "copilot",
            Self::Cursor => "cursor",
            Self::Cline => "cline",
            Self::Mistral => "mistral",
            Self::Kimi => "kimi",
            Self::Hermes => "hermes",
            Self::Custom => "acp",
            Self::External => "external",
            Self::Flex => "flex",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OpenCodeFilterMode {
    GoFree,
    All,
    Custom,
}

impl Default for OpenCodeFilterMode {
    fn default() -> Self {
        Self::GoFree
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KiloFilterMode {
    FreeOnly,
    All,
}

impl Default for KiloFilterMode {
    fn default() -> Self {
        Self::FreeOnly
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityAccountConfig {
    pub id: String,
    pub label: String,
    pub gemini_dir: String,
    pub app_data_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub managed: bool,
}

/// Изолированный профиль входа для CLI-провайдера.
/// profile_dir — корень состояния аккаунта; для Antigravity это geminiDir,
/// для остальных провайдеров каталог, на который указывает provider-specific HOME/DB переменная.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccountConfig {
    pub id: String,
    pub label: String,
    pub profile_dir: String,
    #[serde(default)]
    pub app_data_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub managed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAcpAgentConfig {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub auth_method_id: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyMode {
    Inherit,
    Disabled,
    Custom,
}

impl Default for ProxyMode {
    fn default() -> Self {
        Self::Inherit
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalApiFormat {
    Openai,
    Anthropic,
}

impl Default for ExternalApiFormat {
    fn default() -> Self {
        Self::Openai
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalManualModel {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalProviderConfig {
    pub id: String,
    pub display_name: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub api_format: ExternalApiFormat,
    #[serde(default)]
    pub manual_models: Vec<ExternalManualModel>,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    /// Лимит max_tokens в запросах к провайдеру.
    /// 0 или пусто — без лимита: значение клиента передаётся как есть; если
    /// клиент его не задал, поле не отправляется вовсе (OpenAI) или берётся
    /// большой резерв 64000 (Anthropic требует число всегда).
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Память диалогов (append-only цепочки по UUID prompt_cache_key).
    /// Opt-in: перестраивает историю апстрима, поэтому прозрачность прокси
    /// нарушается осознанно и только для этого провайдера. Имеет смысл для
    /// апстримов с точным префиксным кэшем при клиентах, перекраивающих окно.
    #[serde(default)]
    pub conversation_memory: bool,
}

/// Режим подмены идентификаторов машины для провайдера или аккаунта.
/// Inherit — решение уровнем ниже (аккаунт → провайдер → выключено).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityMode {
    #[default]
    Inherit,
    Enabled,
    Disabled,
}

/// Сетевые переопределения для конкретного CLI-провайдера или аккаунта.
/// Прокси: Inherit — использовать глобальный, Disabled — всегда напрямую,
/// Custom — свой адрес. Подмена идентификаторов: Inherit — как уровнем выше.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProxyConfig {
    #[serde(default)]
    pub mode: ProxyMode,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub identity_mode: IdentityMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricing {
    pub input_per_1m_usd: f64,
    pub output_per_1m_usd: f64,
    #[serde(default)]
    pub billable: bool,
}

/// Куда направлять трафик, попавший под правило локального прокси-маршрутизатора.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RouteAction {
    /// Туннелировать через upstream-прокси (подменяется внешний IP).
    Proxy,
    /// Соединять напрямую, минуя upstream.
    Direct,
}

/// Одно правило маршрутизации локального forward-прокси.
/// pattern — точный хост (`api.openai.com`) или wildcard-суффикс (`*.openai.com`,
/// покрывает и сам домен, и все поддомены).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteRule {
    pub pattern: String,
    #[serde(default = "default_route_action_proxy")]
    pub action: RouteAction,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_route_action_proxy() -> RouteAction {
    RouteAction::Proxy
}

/// Стартовый набор правил: API-домены провайдеров из каталога.
/// Пользователь может редактировать список; пустой сохранённый список
/// уважается и не перезаполняется (serde default срабатывает только когда
/// поле вообще отсутствует в JSON).
pub fn default_router_rules() -> Vec<RouteRule> {
    const PATTERNS: &[&str] = &[
        "*.googleapis.com",
        "*.openai.com",
        "*.chatgpt.com",
        "*.anthropic.com",
        "*.claude.ai",
        "*.x.ai",
        "*.githubcopilot.com",
        "copilot-proxy.githubusercontent.com",
        "*.kimi.com",
        "*.mistral.ai",
        "*.devin.ai",
        "*.cognition.ai",
    ];
    PATTERNS
        .iter()
        .map(|p| RouteRule {
            pattern: (*p).to_string(),
            action: RouteAction::Proxy,
            enabled: true,
        })
        .collect()
}

pub fn default_router_proxy_port() -> u16 {
    53131
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppSettings {
    pub host: String,
    pub anthropic_port: u16,
    pub enable_anthropic: bool,
    pub openai_port: u16,
    pub enable_openai: bool,
    pub api_key: Option<String>,
    pub cwd: String,
    pub mode: DevinMode,
    pub default_model: String,
    pub thought_level: Option<ThoughtLevel>,
    pub speed: Option<SpeedMode>,
    pub show_tools: ShowToolsMode,
    pub process_model: ProcessModel,
    pub gateway_aliases: bool,
    pub request_timeout_ms: u64,
    pub startup_timeout_ms: u64,
    pub idle_session_ttl_ms: u64,
    pub max_sessions: usize,
    pub debug: bool,

    pub enable_devin: bool,
    pub devin_path: Option<String>,
    pub enable_antigravity: bool,
    pub antigravity_path: Option<String>,
    pub antigravity_accounts: Vec<AntigravityAccountConfig>,
    /// Изолированные профили входа по ключу провайдера (devin, codex, grok, ...).
    /// Antigravity пока дополнительно читает legacy-поле antigravity_accounts.
    #[serde(default)]
    pub provider_accounts: HashMap<String, Vec<ProviderAccountConfig>>,
    pub enable_opencode: bool,
    pub opencode_path: Option<String>,
    pub opencode_filter: OpenCodeFilterMode,
    pub opencode_providers: Vec<String>,
    #[serde(default)]
    pub kilo_filter: KiloFilterMode,
    pub enable_grok: bool,
    pub grok_path: Option<String>,
    pub xai_api_key: Option<String>,
    pub enable_codex: bool,
    pub codex_path: Option<String>,
    #[serde(default)]
    pub enable_copilot: bool,
    #[serde(default)]
    pub copilot_path: Option<String>,
    #[serde(default)]
    pub enable_cursor: bool,
    #[serde(default)]
    pub cursor_path: Option<String>,
    #[serde(default)]
    pub enable_cline: bool,
    #[serde(default)]
    pub cline_path: Option<String>,
    #[serde(default)]
    pub enable_mistral: bool,
    #[serde(default)]
    pub mistral_path: Option<String>,
    #[serde(default)]
    pub enable_kimi: bool,
    #[serde(default)]
    pub kimi_path: Option<String>,
    #[serde(default)]
    pub enable_hermes: bool,
    #[serde(default)]
    pub hermes_path: Option<String>,
    #[serde(default)]
    pub custom_acp_agents: Vec<CustomAcpAgentConfig>,
    #[serde(default)]
    pub external_providers: Vec<ExternalProviderConfig>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    /// Прокси-переопределения по ключу провайдера (devin, antigravity, codex, ...).
    /// Приоритет: переопределение провайдера → глобальный proxy_url → напрямую.
    #[serde(default)]
    pub provider_proxies: HashMap<String, ProviderProxyConfig>,
    /// Локальный forward-прокси для сторонних приложений (Antigravity IDE и др.).
    /// Слушает 127.0.0.1:router_proxy_port, туннелирует совпавшие по правилам
    /// домены через глобальный proxy_url, остальное пускает напрямую.
    #[serde(default)]
    pub router_proxy_enabled: bool,
    #[serde(default = "default_router_proxy_port")]
    pub router_proxy_port: u16,
    /// true — через upstream идёт весь трафик, правила работают как исключения;
    /// false — через upstream только домены из правил, остальное напрямую.
    #[serde(default)]
    pub router_proxy_all_traffic: bool,
    #[serde(default = "default_router_rules")]
    pub router_rules: Vec<RouteRule>,
    /// Квалифицированные или gateway-id моделей, скрытых из API прокси.
    #[serde(default)]
    pub disabled_models: Vec<String>,
    /// Показывать виртуальную cost-aware модель Flex в каталоге прокси.
    #[serde(default = "default_true")]
    pub flex_enabled: bool,

    pub model_map: HashMap<String, String>,
    pub custom_pricing: HashMap<String, ModelPricing>,

    pub theme: String,
    pub accent: String,
    pub density: String,
    pub show_thinking_in_chat: bool,
    pub minimize_to_tray: bool,
    pub auto_start_proxy: bool,
    pub autostart_os: bool,
    #[serde(default = "default_true")]
    pub check_updates_on_start: bool,
    pub language: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        let home = dirs::home_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .to_string_lossy()
            .to_string();
        Self {
            host: "127.0.0.1".to_string(),
            anthropic_port: 8787,
            enable_anthropic: true,
            openai_port: 8788,
            enable_openai: true,
            api_key: None,
            cwd: home,
            mode: DevinMode::Bypass,
            default_model: "swe-2-1-medium".to_string(),
            thought_level: None,
            speed: None,
            show_tools: ShowToolsMode::Thinking,
            process_model: ProcessModel::InProcess,
            gateway_aliases: true,
            request_timeout_ms: 900_000,
            startup_timeout_ms: 45_000,
            idle_session_ttl_ms: 1_800_000,
            max_sessions: 12,
            debug: false,

            enable_devin: true,
            devin_path: None,
            enable_antigravity: true,
            antigravity_path: None,
            antigravity_accounts: Vec::new(),
            provider_accounts: HashMap::new(),
            enable_opencode: true,
            opencode_path: None,
            opencode_filter: OpenCodeFilterMode::GoFree,
            opencode_providers: Vec::new(),
            kilo_filter: KiloFilterMode::FreeOnly,
            enable_grok: true,
            grok_path: None,
            xai_api_key: None,
            enable_codex: true,
            codex_path: None,
            enable_copilot: false,
            copilot_path: None,
            enable_cursor: false,
            cursor_path: None,
            enable_cline: false,
            cline_path: None,
            enable_mistral: false,
            mistral_path: None,
            enable_kimi: false,
            kimi_path: None,
            enable_hermes: false,
            hermes_path: None,
            custom_acp_agents: Vec::new(),
            external_providers: Vec::new(),
            proxy_url: None,
            provider_proxies: HashMap::new(),
            router_proxy_enabled: false,
            router_proxy_port: default_router_proxy_port(),
            router_proxy_all_traffic: false,
            router_rules: default_router_rules(),
            disabled_models: Vec::new(),
            flex_enabled: true,

            model_map: HashMap::new(),
            custom_pricing: HashMap::new(),

            theme: "auto".to_string(),
            accent: "copper".to_string(),
            density: "comfortable".to_string(),
            show_thinking_in_chat: true,
            minimize_to_tray: true,
            auto_start_proxy: true,
            autostart_os: false,
            check_updates_on_start: true,
            language: "auto".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawModelEntry {
    pub id: String,
    pub name: String,
    pub supports_images: bool,
    pub description: Option<String>,
    pub supported_efforts: Vec<ThoughtLevel>,
    pub effort_wire_values: HashMap<ThoughtLevel, String>,
    pub default_effort: Option<ThoughtLevel>,
    pub supported_speeds: Vec<SpeedMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendModelEntry {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub gateway_id: String,
    pub supports_images: bool,
    pub description: String,
    pub backend_key: String,
    pub backend_kind: BackendKind,
    pub backend_label: String,
    pub native_id: String,
    pub qualified_id: String,
    pub brand: String,
    pub max_input_tokens: u64,
    pub max_tokens: u64,
    pub supported_efforts: Vec<ThoughtLevel>,
    pub supported_speeds: Vec<SpeedMode>,
    pub is_free: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendHealthStatus {
    pub key: String,
    pub kind: BackendKind,
    pub label: String,
    pub ready: bool,
    pub models_count: usize,
    pub active_sessions: usize,
    pub error: Option<String>,
    pub executable: Option<String>,
    /// Бэкенд доступен: бинарник на месте и вход выполнен. Считается локально,
    /// без тестового запроса к провайдеру. Отличается от `ready` (процесс уже
    /// запущен): CLI стартует лениво по первому ходу, и до этого `ready=false`
    /// — это нормальное состояние, а не сбой.
    #[serde(default)]
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyRuntimeStatus {
    pub running: bool,
    pub starting: bool,
    pub anthropic_url: Option<String>,
    pub openai_url: Option<String>,
    pub models_count: usize,
    pub active_sessions: usize,
    pub backends: Vec<BackendHealthStatus>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedRuntimes {
    pub devin_path: Option<String>,
    pub antigravity_path: Option<String>,
    pub opencode_path: Option<String>,
    pub grok_path: Option<String>,
    pub codex_path: Option<String>,
    pub copilot_path: Option<String>,
    pub cursor_path: Option<String>,
    pub cline_path: Option<String>,
    pub mistral_path: Option<String>,
    pub kimi_path: Option<String>,
    pub hermes_path: Option<String>,
    pub antigravity_accounts: Vec<AntigravityAccountConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindowInfo {
    pub label: String,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub resets_at: Option<String>,
    pub window_minutes: Option<u64>,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountQuotaReport {
    pub account_key: String,
    pub provider: String,
    pub label: String,
    pub email: Option<String>,
    pub signed_in: bool,
    pub windows: Vec<QuotaWindowInfo>,
    pub error: Option<String>,
    pub verification_url: Option<String>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub measured: bool,
    /// ACU cost as reported by the backend itself (Devin `cognition.ai/acuAmount`
    /// in ACP usage_update meta). 0 means the backend did not report it.
    #[serde(default)]
    pub acu: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnResult {
    pub model_id: String,
    pub stop_reason: String,
    pub usage: TurnUsage,
    pub assistant_text: String,
    pub thinking_text: String,
    /// Структурированные вызовы инструментов, если upstream ответил tool_calls
    /// (только stateless API-бэкенды; executor'ы выполняют инструменты сами).
    #[serde(default)]
    pub tool_calls: Vec<NormalizedToolCall>,
    /// Настоящая подпись thinking-блока от Anthropic-совместимого upstream'а —
    /// отдаётся клиенту вместо заглушки, чтобы история оставалась валидной
    /// при проксировании обратно.
    #[serde(default)]
    pub thinking_signature: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PartialUsage {
    pub measured_input: u64,
    pub measured_output: u64,
    pub measured_cache: u64,
    pub acu: f64,
    pub streamed_out_chars: usize,
    pub stream_activity: bool,
    /// True once a real usage object arrived from upstream. Zeros in the
    /// measured fields are then authoritative (e.g. a full cache hit reports
    /// input_tokens = 0) and must not fall back to character estimation.
    pub usage_seen: bool,
}

impl PartialUsage {
    pub fn note_usage(&mut self, input_tokens: u64, output_tokens: u64, cache_read_tokens: u64, acu: f64) {
        self.measured_input = input_tokens;
        self.measured_output = output_tokens;
        self.measured_cache = cache_read_tokens;
        self.usage_seen = true;
        if acu > 0.0 {
            self.acu = acu;
        }
    }

    pub fn note_streamed_text(&mut self, chunk_len: usize) {
        if chunk_len > 0 {
            self.streamed_out_chars += chunk_len;
            self.stream_activity = true;
        }
    }

    pub fn has_measured(&self) -> bool {
        self.usage_seen || self.measured_input > 0 || self.measured_output > 0 || self.acu > 0.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLogEntry {
    pub id: i64,
    pub created_at: String,
    pub request_id: String,
    pub protocol: String,
    pub method: String,
    pub path: String,
    pub model: String,
    pub resolved_model: Option<String>,
    pub effort: Option<String>,
    pub backend_key: Option<String>,
    pub account_label: Option<String>,
    pub status: u16,
    pub latency_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub thinking_tokens: u64,
    pub usage_source: String,
    pub cost_usd: f64,
    pub api_equivalent_usd: f64,
    #[serde(default)]
    pub acu: f64,
    pub error: Option<String>,
    pub prompt_preview: Option<String>,
    pub response_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppLogEntry {
    pub id: i64,
    pub created_at: String,
    pub level: String,
    pub source: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    pub key: String,
    pub label: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub api_equivalent_usd: f64,
    #[serde(default)]
    pub acu: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_requests: u64,
    pub success_requests: u64,
    pub error_requests: u64,
    #[serde(default)]
    pub cancelled_requests: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_thinking_tokens: u64,
    pub total_cost_usd: f64,
    pub total_api_equivalent_usd: f64,
    #[serde(default)]
    pub total_acu: f64,
    pub measured_count: u64,
    pub estimated_count: u64,
    pub avg_latency_ms: f64,
    pub by_day: Vec<UsageBucket>,
    pub by_backend: Vec<UsageBucket>,
    pub by_model: Vec<UsageBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    pub model_id: String,
    pub protocol: String,
    pub effort: String,
    pub system_prompt: String,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageRecord {
    pub id: String,
    pub chat_id: String,
    pub role: String,
    pub content: String,
    pub thinking: String,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub latency_ms: u64,
    pub cost_usd: f64,
    pub usage_source: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedMessage {
    pub role: String,
    pub text: String,
    pub images: Vec<ImageAttachment>,
    /// Мышление ассистента из истории, если клиент вернул thinking-блоки.
    /// Проксируется upstream как есть; блоки с нашей подписью-заглушкой
    /// при отправке в Anthropic-формате выкидываются (они невалидны).
    #[serde(default)]
    pub thinking_blocks: Vec<NormalizedThinkingBlock>,
    /// Структурированные вызовы инструментов в сообщении ассистента.
    #[serde(default)]
    pub tool_calls: Vec<NormalizedToolCall>,
    /// Результаты инструментов в пользовательском сообщении.
    #[serde(default)]
    pub tool_results: Vec<NormalizedToolResult>,
    /// cache_control из входящего Anthropic-запроса (блоки сообщения).
    #[serde(default)]
    pub cache_control: Option<serde_json::Value>,
    /// Тип блока, на котором стоял `cache_control` (`text`, `image`,
    /// `tool_use`, `tool_result`, `thinking`). Нормализация склеивает блоки
    /// сообщения в одно текстовое поле, поэтому без этой подсказки маркер
    /// пришлось бы ставить на последний блок — то есть кэшировать больше
    /// префикса, чем просил клиент, и платить за запись лишнего.
    #[serde(default)]
    pub cache_control_target: Option<String>,
}

impl NormalizedMessage {
    /// Текстовое представление сообщения для executor-бэкендов (ACP/Codex):
    /// сами они инструменты не получают, поэтому вызовы и результаты
    /// разворачиваются в текстовые маркеры — как исторически делал
    /// нормализатор на входе.
    pub fn flattened_text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.text.is_empty() {
            parts.push(self.text.clone());
        }
        for call in &self.tool_calls {
            parts.push(format!("[Tool Call: {}]\n{}", call.name, call.input_json));
        }
        for res in &self.tool_results {
            let prefix = if res.is_error { "[Tool Error]" } else { "[Tool Result]" };
            parts.push(format!("{prefix}\n{}", res.text));
        }
        parts.join("\n\n").trim().to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageAttachment {
    pub data: String,
    pub mime_type: String,
}

/// Блок мышления с криптографической подписью upstream'а.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedThinkingBlock {
    pub text: String,
    #[serde(default)]
    pub signature: String,
}

/// Один вызов инструмента. input_json — сырые аргументы JSON строкой:
/// OpenAI передаёт их строкой, Anthropic объектом — строка не теряет
/// ни порядок ключей, ни форматирование при сквозном проксировании.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedToolCall {
    pub id: String,
    pub name: String,
    pub input_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedToolResult {
    pub tool_use_id: String,
    pub text: String,
    #[serde(default)]
    pub is_error: bool,
}

/// Описание инструмента в канонической (Anthropic-подобной) форме:
/// input_schema — JSON Schema параметров как есть.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub input_schema: serde_json::Value,
    /// cache_control блока инструмента из входящего Anthropic-запроса.
    #[serde(default)]
    pub cache_control: Option<serde_json::Value>,
}

/// Выбор инструмента в канонической форме. Any = «обязан вызвать какой-то
/// инструмент» (Anthropic `any` ↔ OpenAI `required`).
#[derive(Debug, Clone)]
pub enum NormalizedToolChoice {
    Auto,
    None,
    Any,
    Tool(String),
}

/// Подпись-заглушка для thinking-блоков, порождённых не Anthropic-совместимым
/// upstream'ом (или вообще без подписи). Такие блоки нельзя отдавать обратно
/// в Anthropic API — подпись не пройдёт проверку, поэтому при сериализации
/// в Anthropic-формат они отбрасываются.
pub const THINKING_SIGNATURE_PLACEHOLDER: &str =
    "ErcBCkYIAxgCIkA3cHJveHktdGVybWluYXRlZC10aGlua2luZy1ibG9jay1zaWduYXR1cmUtcGxhY2Vob2xkZXISAA==";

#[derive(Debug, Clone, Default)]
pub struct UnifiedTurnRequest {
    pub model: Option<String>,
    pub system: String,
    pub messages: Vec<NormalizedMessage>,
    pub requested_effort: Option<ThoughtLevel>,
    pub thinking_disabled: bool,
    pub thinking_budget: Option<u64>,
    pub requested_speed: Option<SpeedMode>,
    pub cwd: Option<String>,
    /// Схемы инструментов клиента. Доходят только до stateless API-бэкендов
    /// (external): ACP/Codex — сами исполнители со своими инструментами.
    pub tools: Vec<NormalizedTool>,
    pub tool_choice: Option<NormalizedToolChoice>,
    /// max_tokens из запроса клиента; для внешних провайдеров ограничивается
    /// сверху настройкой провайдера max_output_tokens.
    pub max_tokens: Option<u32>,
    /// cache_control system-блока из входящего Anthropic-запроса.
    pub system_cache_control: Option<serde_json::Value>,
    /// prompt_cache_key из входящего OpenAI-запроса: пробрасывается
    /// в OpenAI-апстрим как есть, свое не синтезируется.
    pub prompt_cache_key: Option<String>,
}
