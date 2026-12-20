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
    Claude,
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
            Self::Claude => "claude",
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

/// Isolated login profile for the CLI provider.
/// profile_dir — the account state root; for Antigravity this is geminiDir,
/// for other providers the directory pointed to by the provider-specific HOME/DB variable.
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
    /// max_tokens limit in requests to the provider.
    /// 0 or empty — no limit: the client value is passed as-is; if
    /// the client hasn't set it, the field isn't sent at all (OpenAI) or a
    /// large fallback of 64000 is used (Anthropic always requires a number).
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Conversation memory (append-only chains by UUID prompt_cache_key).
    /// Opt-in: rebuilds upstream history, so proxy transparency
    /// is intentionally broken, and only for this provider. Makes sense for
    /// upstreams with exact prefix caching when clients rewrite the window.
    #[serde(default)]
    pub conversation_memory: bool,
    /// Keep only models the provider prices at zero. Gateways list hundreds of
    /// models and pricing changes weekly, so the filter is evaluated against the
    /// live `/models` payload instead of a hardcoded list.
    #[serde(default)]
    pub free_only: bool,
}

/// Machine identifier spoofing mode for the provider or account.
/// Inherit — decided one level below (account → provider → disabled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityMode {
    #[default]
    Inherit,
    Enabled,
    Disabled,
}

/// Network overrides for a specific CLI provider or account.
/// Proxy: Inherit — use the global one, Disabled — always direct,
/// Custom — its own address. ID spoofing: Inherit — same as one level above.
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

/// Where to route traffic caught by a local proxy router rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RouteAction {
    /// Tunnel through the upstream proxy (external IP is spoofed).
    Proxy,
    /// Connect directly, bypassing upstream.
    Direct,
}

/// One local forward-proxy routing rule.
/// pattern — exact host (`api.openai.com`) or wildcard suffix (`*.openai.com`,
/// covering both the domain itself and all its subdomains).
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

/// Initial set of rules: provider API domains from the catalog.
/// The user can edit the list; an empty saved list
/// is respected and not re-filled (serde default triggers only when
/// the field is entirely absent from the JSON).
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
    /// Where chat-title service requests go. `None` keeps the old behaviour
    /// (the session model generates the title). `Some("free")` picks the first
    /// available free model; any other value is a model id.
    #[serde(default)]
    pub auto_title_model: Option<String>,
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
    /// Isolated login profiles by provider key (devin, codex, grok, ...).
    /// Antigravity additionally still reads the legacy antigravity_accounts field.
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
    pub enable_claude: bool,
    #[serde(default)]
    pub claude_path: Option<String>,
    #[serde(default)]
    pub custom_acp_agents: Vec<CustomAcpAgentConfig>,
    #[serde(default)]
    pub external_providers: Vec<ExternalProviderConfig>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    /// Proxy overrides by provider key (devin, antigravity, codex, ...).
    /// Priority: provider override → global proxy_url → direct.
    #[serde(default)]
    pub provider_proxies: HashMap<String, ProviderProxyConfig>,
    /// Local forward-proxy for third-party apps (Antigravity IDE and others).
    /// Listens on 127.0.0.1:router_proxy_port, tunnels matched-by-rules
    /// domains through the global proxy_url, lets the rest pass directly.
    #[serde(default)]
    pub router_proxy_enabled: bool,
    #[serde(default = "default_router_proxy_port")]
    pub router_proxy_port: u16,
    /// true — all traffic goes through upstream, rules act as exceptions;
    /// false — only the domains from the rules go through upstream, the rest directly.
    #[serde(default)]
    pub router_proxy_all_traffic: bool,
    #[serde(default = "default_router_rules")]
    pub router_rules: Vec<RouteRule>,
    /// Qualified or gateway-id models, hidden from the API proxy.
    #[serde(default)]
    pub disabled_models: Vec<String>,
    /// Show the virtual cost-aware Flex model in the proxy catalog.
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
    #[serde(default)]
    pub receive_beta_updates: bool,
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
            auto_title_model: None,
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
            enable_claude: false,
            claude_path: None,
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
            receive_beta_updates: false,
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
    /// The context window came from a name heuristic rather than provider
    /// metadata. Such entries borrow the real value from a provider that does
    /// report it for the same model slug.
    #[serde(default)]
    pub context_inferred: bool,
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
    /// Backend is available: binary is in place and login is done. Counts as local,
    /// without a test request to the provider. Differs from `ready` (process is already
    /// running): the CLI starts lazily on the first turn, and until then `ready=false`
    /// — this is a normal state, not a failure.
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
    pub claude_path: Option<String>,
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
    /// Structured tool calls, if upstream returned tool_calls
    /// (only stateless API backends; executors run the tools themselves).
    #[serde(default)]
    pub tool_calls: Vec<NormalizedToolCall>,
    /// Real thinking-block signature from an Anthropic-compatible upstream —
    /// passed to the client instead of a placeholder, so the history stays valid
    /// when proxying back.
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
    /// Assistant thinking from the history, if the client returned thinking-blocks.
    /// Proxied upstream as-is; blocks with our placeholder signature
    /// are discarded when sending in Anthropic format (they are invalid).
    #[serde(default)]
    pub thinking_blocks: Vec<NormalizedThinkingBlock>,
    /// Structured tool calls in the assistant message.
    #[serde(default)]
    pub tool_calls: Vec<NormalizedToolCall>,
    /// Tool results in the user message.
    #[serde(default)]
    pub tool_results: Vec<NormalizedToolResult>,
    /// cache_control from the incoming Anthropic request (message blocks).
    #[serde(default)]
    pub cache_control: Option<serde_json::Value>,
    /// Block type on which `cache_control` was placed (`text`, `image`,
    /// `tool_use`, `tool_result`, `thinking`). Normalization glues message blocks
    /// into one text field, so without this hint the marker
    /// would have to be placed on the last block — i.e. cache more
    /// of the prefix than the client asked for, and pay for writing extra.
    #[serde(default)]
    pub cache_control_target: Option<String>,
}

impl NormalizedMessage {
    /// Text representation of the message for executor backends (ACP/Codex):
    /// they don't receive tools themselves, so calls and results
    /// are expanded into text markers — as was done historically
    /// normalizer at the input.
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

/// Thinking block with a cryptographic signature from upstream.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedThinkingBlock {
    pub text: String,
    #[serde(default)]
    pub signature: String,
}

/// One tool call. input_json — raw arguments as a JSON string:
/// OpenAI passes them as a string, Anthropic as an object — the string loses
/// neither key order nor formatting during pass-through proxying.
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

/// Tool description in canonical (Anthropic-like) form:
/// input_schema — JSON Schema of parameters as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub input_schema: serde_json::Value,
    /// cache_control of the tool block from the incoming Anthropic request.
    #[serde(default)]
    pub cache_control: Option<serde_json::Value>,
}

/// Tool selection in canonical form. Any = «must call some
/// tool» (Anthropic `any` ↔ OpenAI `required`).
#[derive(Debug, Clone)]
pub enum NormalizedToolChoice {
    Auto,
    None,
    Any,
    Tool(String),
}

/// Placeholder signature for thinking blocks generated by a non-Anthropic-compatible
/// upstream (or without a signature at all). Such blocks cannot be returned
/// back to the Anthropic API — the signature won't pass validation, so during serialization
/// to Anthropic format they are discarded.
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
    /// Client tool schemas. Only reach the stateless API backends
    /// (external): ACP/Codex — the executors themselves with their own tools.
    pub tools: Vec<NormalizedTool>,
    pub tool_choice: Option<NormalizedToolChoice>,
    /// max_tokens from the client request; for external providers it is capped
    /// from above by the provider's max_output_tokens setting.
    pub max_tokens: Option<u32>,
    /// cache_control system-block from the incoming Anthropic request.
    pub system_cache_control: Option<serde_json::Value>,
    /// prompt_cache_key from the incoming OpenAI request: passed through
    /// to the OpenAI upstream as-is, no own one is synthesized.
    pub prompt_cache_key: Option<String>,
}
