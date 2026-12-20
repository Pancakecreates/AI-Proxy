use crate::activity::{PlanActivityTracker, ToolActivityTracker};
use crate::cancel::CancelToken;
use crate::models::{
    filter_kilo_models, filter_opencode_models, infer_max_input_tokens, infer_model_brand,
    parse_config_catalog, resolve_speed, resolve_thought_level, to_gateway_model_id,
};
use crate::types::{
    AppSettings, BackendHealthStatus, BackendKind, BackendModelEntry, DevinMode, KiloFilterMode,
    OpenCodeFilterMode, RawModelEntry, SpeedMode, ThoughtConfigId, ThoughtLevel, TurnResult,
    TurnUsage, UnifiedTurnRequest,
};
use chrono::Utc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, Mutex, RwLock};

#[derive(Clone)]
pub enum StreamEvent {
    Thinking(String),
    /// Real signature of the thinking block from an Anthropic-compatible upstream.
    ThinkingSignature(String),
    Text(String),
    /// Completed tool call (input_json already fully assembled).
    ToolUse { id: String, name: String, input_json: String },
    Usage { input_tokens: u64, output_tokens: u64, cache_read_tokens: u64, acu: f64 },
}

pub type StreamSink = mpsc::UnboundedSender<StreamEvent>;
pub type LogFn = Arc<dyn Fn(&str, &str, &str) + Send + Sync>;

fn devin_thought_chunk(kind: BackendKind, existing: &str, chunk: &str) -> String {
    if kind != BackendKind::Devin || existing.is_empty() || chunk.is_empty() {
        return chunk.to_string();
    }
    if existing.chars().last().map_or(false, |c| c.is_whitespace())
        || chunk.chars().next().map_or(false, |c| c.is_whitespace())
    {
        return chunk.to_string();
    }
    if !ends_status_sentence(existing) || !starts_status_sentence(chunk) {
        return chunk.to_string();
    }
    format!("\n\n{chunk}")
}

fn ends_status_sentence(text: &str) -> bool {
    for c in text.chars().rev() {
        if matches!(c, '"' | '\'' | ')' | ']' | '}' | '»' | '”') {
            continue;
        }
        return matches!(c, '.' | '!' | '?' | '…' | ':' | ';');
    }
    false
}

fn starts_status_sentence(text: &str) -> bool {
    text.chars()
        .next()
        .map_or(false, |c| c.is_uppercase() || c.is_ascii_digit() || matches!(c, '«' | '[' | '(' | '`'))
}

/// Below this size the replay file indirection is not worth it: the agent may
/// spend a whole tool roundtrip reading the attachment, while a few kilobytes
/// inline cost nothing.
const REPLAY_OFFLOAD_MIN_BYTES: usize = 4096;

/// Kinds verified live against their CLIs to resolve file:// resource links in
/// session/prompt into model context (probe: a token existing only inside the
/// linked file is echoed back — devin CLI 3000.x, opencode 2.6.x). ACP makes
/// resource_link a baseline requirement, but unverified backends stay on the
/// inline replay: a silently dropped history costs more than a large payload.
fn acp_replay_offload_supported(kind: BackendKind) -> bool {
    matches!(kind, BackendKind::Devin | BackendKind::Opencode)
}

/// Local path as a file:// URI: `C:\x\y` → `file:///C:/x/y`, everything outside
/// the unreserved set (plus `/` and `:`) percent-encoded by UTF-8 byte.
fn file_uri_for_path(path: &std::path::Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let s = s.trim_start_matches('/');
    let mut out = String::from("file:///");
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone)]
pub struct AcpEndpointConfig {
    pub key: String,
    pub kind: BackendKind,
    pub label: String,
    pub executable: String,
    pub args: Vec<String>,
    pub env_overrides: HashMap<String, Option<String>>,
    pub auth_method_ids: Vec<String>,
    pub supports_close_session: bool,
    pub close_force_meta: bool,
    pub qualified_prefix: String,
    pub description_prefix: String,
    pub opencode_filter: Option<(OpenCodeFilterMode, Vec<String>)>,
    pub kilo_filter: Option<KiloFilterMode>,
    pub discovery_cwd: Option<String>,
    /// Configurable account profile directory (multi-account backends only
    /// backends). Used for machine-identity rotation when identifier spoofing
    /// is enabled. Never points at the user's real home.
    pub identity_profile_dir: Option<std::path::PathBuf>,
}

struct AcpInner {
    child: Option<Child>,
    stdin: Option<Box<dyn AsyncWrite + Unpin + Send>>,
    initialized: bool,
}

#[derive(Clone)]
struct SessionRecord {
    id: String,
    cwd: String,
    system_hash: String,
    fingerprints: Vec<String>,
    model: Option<String>,
    mode: Option<String>,
    thought_level: Option<ThoughtLevel>,
    thought_config_id: Option<ThoughtConfigId>,
    thought_wire_values: HashMap<ThoughtLevel, String>,
    speed: Option<SpeedMode>,
    supported_modes: Vec<String>,
    supported_thought_levels: Vec<ThoughtLevel>,
    supported_speeds: Vec<SpeedMode>,
    busy: bool,
    last_used_ms: u64,
}

pub struct AcpBackend {
    pub cfg: AcpEndpointConfig,
    settings: Arc<RwLock<AppSettings>>,
    log: LogFn,
    proc_state: Arc<Mutex<AcpInner>>,
    ready_lock: Arc<Mutex<()>>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    session_sinks: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>>,
    models: Arc<RwLock<Vec<RawModelEntry>>>,
    default_thought_config_id: Arc<RwLock<Option<ThoughtConfigId>>>,
    default_thought_levels: Arc<RwLock<Vec<ThoughtLevel>>>,
    default_thought_wire: Arc<RwLock<HashMap<ThoughtLevel, String>>>,
    default_modes: Arc<RwLock<Vec<String>>>,
    sessions: Arc<Mutex<HashMap<String, SessionRecord>>>,
    warmup_lock: Arc<Mutex<()>>,
    last_error: Arc<RwLock<Option<String>>>,
    stopping: AtomicBool,
    last_msg_ms: Arc<AtomicU64>,
    tools_in_flight: Arc<AtomicUsize>,
    running_tools: Arc<Mutex<HashMap<String, ()>>>,
    /// Last non-empty CLI stderr line. When the process dies before answering the
    /// RPC, the real cause is usually written exactly there; without this buffer
    /// The UI only showed «ACP stdout closed» or initialize timeout.
    stderr_tail: Arc<Mutex<Option<String>>>,
    /// Most recent error-looking stderr line. Agents keep logging info lines
    /// after a failure (GitLab Duo does), so the very last line is often not
    /// the cause; this slot keeps the actual error until the next one.
    stderr_error: Arc<Mutex<Option<String>>>,
    /// The agent advertised `session/close` in its initialize response.
    advertised_close: AtomicBool,
}

fn looks_like_cli_error(line: &str) -> bool {
    let lower = line.to_lowercase();
    ["error", "failed", "failure", "denied", "required", "unauthorized", "refused", "not found", "missing"]
        .iter()
        .any(|needle| lower.contains(needle))
}

fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// While the agent executes a tool (build, tests, a long command), it
/// legitimately sends no events. For this period the silence limit is at least half an hour.
const TOOL_IDLE_FLOOR_MS: u64 = 30 * 60_000;

pub fn hash_system(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

pub fn message_fingerprint(role: &str, text: &str, img_count: usize) -> String {
    let mut h = Sha256::new();
    h.update(format!("{role}\0{}\0{img_count}", text.trim()).as_bytes());
    format!("{:x}", h.finalize())
}

fn map_mode_for_backend(kind: BackendKind, requested: DevinMode, supported: &[String]) -> Option<String> {
    if supported.is_empty() {
        return None;
    }
    let req = requested.as_str();
    if supported.iter().any(|m| m == req) {
        return Some(req.to_string());
    }
    if kind == BackendKind::Antigravity {
        let mapped = match requested {
            DevinMode::Bypass | DevinMode::Smart => "auto",
            DevinMode::Ask => "default",
            _ => req,
        };
        if supported.iter().any(|m| m == mapped) {
            return Some(mapped.to_string());
        }
    } else if kind == BackendKind::Opencode {
        let mapped = if requested == DevinMode::Plan { "plan" } else { "build" };
        if supported.iter().any(|m| m == mapped) {
            return Some(mapped.to_string());
        }
    }
    None
}

/// Antigravity turbo-seeding allow-rules — one wildcard for every documented
/// fine-grained CLI permission action: commands inside and outside the sandbox,
/// files, web, and MCP.
const ANTIGRAVITY_TURBO_ALLOW_RULES: [&str; 7] = [
    "command(*)",
    "unsandboxed(*)",
    "write_file(*)",
    "read_file(*)",
    "read_url(*)",
    "execute_url(*)",
    "mcp(*)",
];

/// In these modes the proxy still auto-approves every escalation, so turbo-seeding
/// weakens nothing — it merely removes the escalations themselves (and their
/// roundtrips/hangs) along with the sandbox, which breaks network commands.
/// Ask and Plan — deliberately restrictive modes; their seeding is left untouched.
fn antigravity_turbo_enabled(mode: DevinMode) -> bool {
    matches!(mode, DevinMode::Bypass | DevinMode::AcceptEdits | DevinMode::Smart)
}

/// Actual app-data directory of Antigravity: the `--app-data-dir` value from
/// launch arguments; relative paths are resolved inside gemini-dir
/// (which also holds the account's oauth token). Without the flag we don't guess.
fn antigravity_app_data_dir(profile_dir: &std::path::Path, args: &[String]) -> Option<std::path::PathBuf> {
    let mut value: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if let Some(v) = arg.strip_prefix("--app-data-dir=") {
            value = Some(v.to_string());
        } else if arg == "--app-data-dir" {
            if let Some(v) = args.get(i + 1) {
                value = Some(v.clone());
                i += 1;
            }
        }
        i += 1;
    }
    let value = value?;
    let p = std::path::PathBuf::from(&value);
    Some(if p.is_absolute() { p } else { profile_dir.join(p) })
}

/// Merges the turbo keys into `<app-data>/settings.json` of Antigravity, preserving
/// everything the CLI itself writes there (model, gcp project, other allow/ask/deny).
/// turbo=true — sets `toolPermission: always-proceed`,
/// `allowNonWorkspaceAccess` and wildcard allow rules; turbo=false — removes
/// exactly what the seeding set, without touching the rest. Returns true
/// if the file actually changed. Broken JSON is not overwritten — error.
fn seed_antigravity_settings(settings_path: &std::path::Path, turbo: bool) -> Result<bool, String> {
    let original_raw = std::fs::read_to_string(settings_path).ok();
    let original: Value = match &original_raw {
        Some(text) if !text.trim().is_empty() => match serde_json::from_str::<Value>(text) {
            Ok(v) if v.is_object() => v,
            Ok(_) => return Err("settings.json exists but is not a JSON object".into()),
            Err(e) => return Err(format!("settings.json cannot be read as JSON: {e}")),
        },
        _ => json!({}),
    };
    let mut root = original.clone();
    let obj = root.as_object_mut().ok_or("settings.json is not an object")?;

    if turbo {
        obj.insert("toolPermission".into(), json!("always-proceed"));
        obj.insert("allowNonWorkspaceAccess".into(), json!(true));
        let perms = obj.entry("permissions".to_string()).or_insert_with(|| json!({}));
        if !perms.is_object() {
            *perms = json!({});
        }
        let perms_obj = perms.as_object_mut().ok_or("permissions is not an object")?;
        let allow = perms_obj.entry("allow".to_string()).or_insert_with(|| json!([]));
        if !allow.is_array() {
            *allow = json!([]);
        }
        let arr = allow.as_array_mut().ok_or("allow is not an array")?;
        for rule in ANTIGRAVITY_TURBO_ALLOW_RULES {
            if !arr.iter().any(|v| v.as_str() == Some(rule)) {
                arr.push(json!(rule));
            }
        }
    } else {
        if obj.get("toolPermission").and_then(|v| v.as_str()) == Some("always-proceed") {
            obj.remove("toolPermission");
        }
        if obj.get("allowNonWorkspaceAccess") == Some(&json!(true)) {
            obj.remove("allowNonWorkspaceAccess");
        }
        let mut drop_perms = false;
        if let Some(perms) = obj.get_mut("permissions") {
            if let Some(perms_obj) = perms.as_object_mut() {
                let mut drop_allow = false;
                if let Some(allow) = perms_obj.get_mut("allow") {
                    if let Some(arr) = allow.as_array_mut() {
                        arr.retain(|v| v.as_str().map_or(true, |s| !ANTIGRAVITY_TURBO_ALLOW_RULES.contains(&s)));
                    }
                    drop_allow = allow.as_array().map_or(false, |a| a.is_empty());
                }
                if drop_allow {
                    perms_obj.remove("allow");
                }
                drop_perms = perms_obj.is_empty();
            }
        }
        if drop_perms {
            obj.remove("permissions");
        }
    }

    if root == original {
        return Ok(false);
    }
    if let Some(parent) = settings_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(&root).map_err(|e| format!("settings.json serialization: {e}"))?;
    std::fs::write(settings_path, format!("{body}\n")).map_err(|e| format!("settings.json write: {e}"))?;
    Ok(true)
}

impl AcpBackend {
    pub fn new(cfg: AcpEndpointConfig, settings: Arc<RwLock<AppSettings>>, log: LogFn) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            settings,
            log,
            proc_state: Arc::new(Mutex::new(AcpInner {
                child: None,
                stdin: None,
                initialized: false,
            })),
            ready_lock: Arc::new(Mutex::new(())),
            next_id: AtomicU64::new(1),
            pending: Arc::new(Mutex::new(HashMap::new())),
            session_sinks: Arc::new(Mutex::new(HashMap::new())),
            models: Arc::new(RwLock::new(Vec::new())),
            default_thought_config_id: Arc::new(RwLock::new(None)),
            default_thought_levels: Arc::new(RwLock::new(Vec::new())),
            default_thought_wire: Arc::new(RwLock::new(HashMap::new())),
            default_modes: Arc::new(RwLock::new(Vec::new())),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            warmup_lock: Arc::new(Mutex::new(())),
            last_error: Arc::new(RwLock::new(None)),
            stopping: AtomicBool::new(false),
            last_msg_ms: Arc::new(AtomicU64::new(0)),
            tools_in_flight: Arc::new(AtomicUsize::new(0)),
            running_tools: Arc::new(Mutex::new(HashMap::new())),
            stderr_tail: Arc::new(Mutex::new(None)),
            stderr_error: Arc::new(Mutex::new(None)),
            advertised_close: AtomicBool::new(false),
        })
    }

    pub async fn is_ready(&self) -> bool {
        let guard = self.proc_state.lock().await;
        guard.initialized && guard.stdin.is_some()
    }

    pub async fn active_session_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    async fn ensure_ready(self: &Arc<Self>) -> Result<(), String> {
        if self.is_ready().await {
            return Ok(());
        }
        let _guard = self.ready_lock.lock().await;
        if self.is_ready().await {
            return Ok(());
        }
        self.start_and_initialize().await
    }

    async fn start_and_initialize(self: &Arc<Self>) -> Result<(), String> {
        self.stopping.store(false, Ordering::SeqCst);
        let startup_ms = self.settings.read().await.startup_timeout_ms;

        (self.log)(
            "info",
            &format!("acp:{}", self.cfg.key),
            &format!("Launching {} {}", self.cfg.executable, self.cfg.args.join(" ")),
        );

        let mut cmd = crate::procenv::hidden_tokio_command(&self.cfg.executable);
        cmd.args(&self.cfg.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v_opt) in &self.cfg.env_overrides {
            match v_opt {
                Some(v) => {
                    cmd.env(k, v);
                }
                None => {
                    cmd.env_remove(k);
                }
            }
        }
        {
            let (proxy, spoof_identity) = {
                let s = self.settings.read().await;
                (
                    crate::net::resolve_provider_proxy(&self.cfg.key, &s.provider_proxies, s.proxy_url.as_deref())
                        .map(str::to_string),
                    crate::net::resolve_identity_mode(&self.cfg.key, &s.provider_proxies),
                )
            };
            crate::net::apply_proxy_env(&mut cmd, proxy.as_deref(), &self.cfg.env_overrides);
            // Machine-identity spoofing: stable per-account installation/agent id within
            // the managed account profile before CLI launch. Only for managed
            // profiles — the real user home never ends up here.
            if spoof_identity {
                if let Some(dir) = &self.cfg.identity_profile_dir {
                    let rotated = crate::accounts::enforce_stable_profile_identity(dir);
                    if rotated > 0 {
                        (self.log)(
                            "info",
                            &format!("acp:{}", self.cfg.key),
                            &format!("Identifier spoofing: stable machine-id: files updated: {rotated}"),
                        );
                    }
                }
            }
        }
        // Antigravity turbo-seeding before CLI launch. In allow modes the proxy
        // still auto-approves every escalation — seeding removes the escalation itself:
        // no permission-request roundtrips (on which sessions
        // stalled), and the offline command sandbox does not hinder dev work.
        // In Ask/Plan the seeding keys are removed. Only managed profiles —
        // we don't touch foreign configs. Foreign config file keys are preserved.
        if self.cfg.kind == BackendKind::Antigravity {
            if let Some(dir) = &self.cfg.identity_profile_dir {
                if let Some(app_data) = antigravity_app_data_dir(dir, &self.cfg.args) {
                    let turbo = antigravity_turbo_enabled(self.settings.read().await.mode);
                    let settings_path = app_data.join("settings.json");
                    match seed_antigravity_settings(&settings_path, turbo) {
                        Ok(true) => {
                            (self.log)(
                                "info",
                                &format!("acp:{}", self.cfg.key),
                                &format!(
                                    "Antigravity turbo-seeding ({}): {}",
                                    if turbo { "always-proceed" } else { "removal" },
                                    settings_path.display()
                                ),
                            );
                        }
                        Ok(false) => {}
                        Err(e) => {
                            (self.log)(
                                "warn",
                                &format!("acp:{}", self.cfg.key),
                                &format!("Turbo-planting Antigravity skipped: {e}"),
                            );
                        }
                    }
                }
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    format!("Failed to launch {}: {}", self.cfg.label, crate::procenv::spawn_hint(&self.cfg.executable))
                } else {
                    format!("Failed to launch {}: {e}", self.cfg.label)
                }
            })?;
        let stdin = child.stdin.take().ok_or("No stdin")?;
        let stdout = child.stdout.take().ok_or("No stdout")?;
        let stderr = child.stderr.take();

        {
            let mut st = self.proc_state.lock().await;
            st.child = Some(child);
            st.stdin = Some(Box::new(stdin));
            st.initialized = false;
        }

        if let Some(err_stream) = stderr {
            let log = self.log.clone();
            let src = format!("acp:{}", self.cfg.key);
            let settings = self.settings.clone();
            let tail = self.stderr_tail.clone();
            let err_slot = self.stderr_error.clone();
            *tail.lock().await = None;
            *err_slot.lock().await = None;
            tokio::spawn(async move {
                let mut lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    // The stderr tail outlives the process: it lets
                    // handle_process_exit report the real cause.
                    let clipped: String = trimmed.chars().take(400).collect();
                    *tail.lock().await = Some(clipped.clone());
                    if looks_like_cli_error(&clipped) {
                        *err_slot.lock().await = Some(clipped);
                    }
                    if settings.read().await.debug || trimmed.to_lowercase().contains("error") {
                        log("debug", &src, trimmed);
                    }
                }
            });
        }

        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                this.last_msg_ms.store(now_ms(), Ordering::SeqCst);
                this.handle_incoming(msg).await;
            }
            this.handle_process_exit("ACP stdout closed").await;
        });

        let init_res = self
            .rpc_request(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false
                    },
                    "clientInfo": { "name": "ai-proxy-desktop", "title": "AI Proxy", "version": "0.1.0" }
                }),
                startup_ms,
            )
            .await?;

        let advertises_close = init_res
            .pointer("/agentCapabilities/sessionCapabilities/close")
            .is_some()
            || init_res.pointer("/sessionCapabilities/close").is_some();
        self.advertised_close.store(advertises_close, Ordering::SeqCst);

        if !self.cfg.auth_method_ids.is_empty() {
            let advertised: HashSet<String> = init_res
                .get("authMethods")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("id").and_then(|i| i.as_str()).map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(method) = self.cfg.auth_method_ids.iter().find(|id| advertised.contains(*id)) {
                self.rpc_request("authenticate", json!({ "methodId": method }), startup_ms)
                    .await?;
            }
        }

        {
            let mut st = self.proc_state.lock().await;
            st.initialized = true;
        }
        Ok(())
    }

    async fn handle_incoming(self: &Arc<Self>, msg: Value) {
        // JSON-RPC allows id as both a number and a string. Antigravity sends
        // server requests (session/request_permission) with a string id —
        // if id is read only as u64, such a request is silently discarded,
        // the reply never goes out and the agent waits for permission forever.
        let id_raw = msg.get("id").cloned().filter(|v| !v.is_null());
        let id = id_raw
            .as_ref()
            .and_then(|v| v.as_u64())
            .or_else(|| {
                id_raw
                    .as_ref()
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<u64>().ok())
            });
        let method = msg.get("method").and_then(|v| v.as_str());

        if let (Some(req_id), None) = (id, method) {
            if let Some(tx) = self.pending.lock().await.remove(&req_id) {
                if let Some(err) = msg.get("error") {
                    let message = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("ACP error");
                    let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(-32603);
                    let _ = tx.send(Err(format!("[{code}] {message}")));
                } else {
                    let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(json!({}))));
                }
            }
            return;
        }

        if let (Some(req_id), Some(m)) = (id_raw, method) {
            let mode = self.settings.read().await.mode;
            let result = if m == "session/request_permission" {
                let allow = mode != DevinMode::Ask;
                let opts = msg
                    .get("params")
                    .and_then(|p| p.get("options"))
                    .and_then(|o| o.as_array())
                    .cloned()
                    .unwrap_or_default();
                let picked = if allow {
                    opts.iter()
                        .find(|o| o.get("kind").and_then(|k| k.as_str()) == Some("allow_always"))
                        .or_else(|| opts.iter().find(|o| o.get("kind").and_then(|k| k.as_str()) == Some("allow_once")))
                        .or_else(|| opts.first())
                } else {
                    opts.iter()
                        .find(|o| o.get("kind").and_then(|k| k.as_str()) == Some("reject_once"))
                        .or_else(|| opts.iter().find(|o| o.get("kind").and_then(|k| k.as_str()) == Some("reject_always")))
                };
                if let Some(opt_id) = picked.and_then(|o| o.get("optionId")).and_then(|s| s.as_str()) {
                    json!({ "outcome": { "outcome": "selected", "optionId": opt_id } })
                } else {
                    json!({ "outcome": { "outcome": "cancelled" } })
                }
            } else if m == "session/create_elicitation" {
                json!({ "action": "decline" })
            } else {
                json!({})
            };

            let reply = format!("{}\n", json!({ "jsonrpc": "2.0", "id": req_id, "result": result }));
            let mut st = self.proc_state.lock().await;
            if let Some(stdin) = st.stdin.as_mut() {
                let _ = stdin.write_all(reply.as_bytes()).await;
            }
            return;
        }

        if method == Some("session/update") {
            if let Some(params) = msg.get("params") {
                if let (Some(sid), Some(update)) = (
                    params.get("sessionId").and_then(|s| s.as_str()),
                    params.get("update"),
                ) {
                    self.track_tool(sid, update).await;
                    if let Some(tx) = self.session_sinks.lock().await.get(sid).cloned() {
                        let _ = tx.send(update.clone());
                    }
                }
            }
        } else if method == Some("_x.ai/session_notification") {
            // Grok Build reports upstream retries here rather than as session/update;
            // without this the user sees a silent turn while the CLI retries a 503.
            if let Some(params) = msg.get("params") {
                let sid = params.get("sessionId").and_then(|s| s.as_str()).unwrap_or("");
                let Some(update) = params.get("update") else { return };
                if update.get("sessionUpdate").and_then(|s| s.as_str()) != Some("retry_state") {
                    return;
                }
                if let Some(tx) = self.session_sinks.lock().await.get(sid).cloned() {
                    let attempt = update.get("attempt").and_then(|v| v.as_u64()).unwrap_or(0);
                    let max = update.get("max_retries").and_then(|v| v.as_u64()).unwrap_or(0);
                    let reason = update.get("reason").and_then(|v| v.as_str()).unwrap_or("");
                    let text = format!("\n[{}] retry {}/{}: {}\n", self.cfg.label, attempt, max, reason);
                    let synthetic = json!({
                        "sessionUpdate": "agent_thought_chunk",
                        "content": { "type": "text", "text": text },
                    });
                    let _ = tx.send(synthetic);
                }
            }
        }
    }

    async fn stderr_detail(&self) -> Option<String> {
        let error = self.stderr_error.lock().await.clone();
        if error.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            return error;
        }
        self.stderr_tail.lock().await.clone().filter(|t| !t.trim().is_empty())
    }

    async fn track_tool(&self, session_id: &str, update: &Value) {
        let kind = update.get("sessionUpdate").and_then(|v| v.as_str()).unwrap_or("");
        if kind != "tool_call" && kind != "tool_call_update" {
            return;
        }
        let Some(tool_id) = update.get("toolCallId").and_then(|v| v.as_str()) else {
            return;
        };
        let status = update.get("status").and_then(|v| v.as_str()).unwrap_or("in_progress");
        let key = format!("{session_id}\u{0}{tool_id}");
        let mut map = self.running_tools.lock().await;
        match status {
            "pending" | "in_progress" => {
                map.insert(key, ());
            }
            _ => {
                map.remove(&key);
            }
        }
        self.tools_in_flight.store(map.len(), Ordering::SeqCst);
    }

    async fn clear_tools(&self, session_id: Option<&str>) {
        let mut map = self.running_tools.lock().await;
        match session_id {
            Some(sid) => {
                let prefix = format!("{sid}\u{0}");
                map.retain(|k, _| !k.starts_with(&prefix));
            }
            None => map.clear(),
        }
        self.tools_in_flight.store(map.len(), Ordering::SeqCst);
    }

    async fn handle_process_exit(&self, reason: &str) {
        // The real cause of CLI death is usually in stderr («failed to load …»,
        // 401, «permission denied»); without it the UI only showed «stdout closed».
        let tail = self.stderr_detail().await;
        let detail = tail
            .filter(|t| !t.trim().is_empty())
            .map(|t| format!("{reason}: {t}"))
            .unwrap_or_else(|| reason.to_string());
        if !self.stopping.load(Ordering::SeqCst) {
            *self.last_error.write().await = Some(detail.clone());
        }
        {
            let mut st = self.proc_state.lock().await;
            st.stdin = None;
            st.initialized = false;
            if let Some(mut child) = st.child.take() {
                crate::procenv::kill_process_tree(&mut child).await;
            }
        }
        self.sessions.lock().await.clear();
        self.clear_tools(None).await;
        let mut pend = self.pending.lock().await;
        for (_, tx) in pend.drain() {
            let _ = tx.send(Err(format!("{} {reason}", self.cfg.label)));
        }
        if !self.stopping.load(Ordering::SeqCst) {
            (self.log)("warn", &format!("acp:{}", self.cfg.key), reason);
        }
    }

    async fn rpc_request(&self, method: &str, params: Value, timeout_ms: u64) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        {
            let mut st = self.proc_state.lock().await;
            let Some(stdin) = st.stdin.as_mut() else {
                self.pending.lock().await.remove(&id);
                return Err(format!("{} ACP process not launched", self.cfg.label));
            };
            if let Err(e) = stdin.write_all(line.as_bytes()).await {
                self.pending.lock().await.remove(&id);
                return Err(e.to_string());
            }
        }

        match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(format!("{} RPC channel closed", self.cfg.label)),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!("{} RPC \"{method}\" timeout {timeout_ms}ms", self.cfg.label))
            }
        }
    }

    /// Waits for the response, treating the timeout as silence duration, not total duration.
    /// While the agent keeps sending session/update (text, thinking, tool calls),
    /// the request stays alive; it aborts only if the process goes silent for idle_ms.
    async fn rpc_request_idle(&self, method: &str, params: Value, idle_ms: u64) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, mut rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        self.last_msg_ms.store(now_ms(), Ordering::SeqCst);
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        {
            let mut st = self.proc_state.lock().await;
            let Some(stdin) = st.stdin.as_mut() else {
                self.pending.lock().await.remove(&id);
                return Err(format!("{} ACP process is not running", self.cfg.label));
            };
            if let Err(e) = stdin.write_all(line.as_bytes()).await {
                self.pending.lock().await.remove(&id);
                return Err(e.to_string());
            }
        }

        let mut last_report = 0u64;
        loop {
            match tokio::time::timeout(std::time::Duration::from_millis(1_000), &mut rx).await {
                Ok(Ok(res)) => return res,
                Ok(Err(_)) => return Err(format!("{} RPC channel closed", self.cfg.label)),
                Err(_) => {
                    let busy = self.tools_in_flight.load(Ordering::SeqCst);
                    let limit = if busy > 0 { idle_ms.max(TOOL_IDLE_FLOOR_MS) } else { idle_ms };
                    let silent = now_ms().saturating_sub(self.last_msg_ms.load(Ordering::SeqCst));
                    if silent >= limit {
                        self.pending.lock().await.remove(&id);
                        let hint = if busy > 0 {
                            format!(", tool never completed within {} min", limit / 60_000)
                        } else {
                            String::new()
                        };
                        return Err(format!(
                            "{} silent for {} s ({method}){hint}: looks stuck — try again",
                            self.cfg.label,
                            silent / 1000
                        ));
                    }
                    if silent >= 60_000 && silent / 60_000 > last_report {
                        last_report = silent / 60_000;
                        let suffix = if busy > 0 {
                            format!("; a tool is running, limit extended to {} min", limit / 60_000)
                        } else {
                            String::new()
                        };
                        (self.log)(
                            "info",
                            &format!("acp:{}", self.cfg.key),
                            &format!(
                                "{} waiting for a response {} s: the agent sends no text, no events{}",
                                self.cfg.label,
                                silent / 1000,
                                suffix
                            ),
                        );
                    }
                }
            }
        }
    }

    async fn close_session(&self, session_id: &str) {
        // A backend flagged as "no close" may still advertise the capability at
        // runtime; not closing leaks the CLI session and every MCP server that
        // CLI spawned for it, which is how one app ends up with hundreds of
        // child processes.
        if !(self.cfg.supports_close_session || self.advertised_close.load(Ordering::SeqCst))
            || !self.is_ready().await
        {
            return;
        }
        let params = if self.cfg.close_force_meta {
            json!({ "sessionId": session_id, "_meta": { "cognition.ai/force": true } })
        } else {
            json!({ "sessionId": session_id })
        };
        let _ = self.rpc_request("session/close", params, 5_000).await;
    }

    async fn rpc_notification(&self, method: &str, params: Value) -> Result<(), String> {
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "method": method, "params": params }));
        let mut st = self.proc_state.lock().await;
        let Some(stdin) = st.stdin.as_mut() else {
            return Err(format!("{} ACP process is not running", self.cfg.label));
        };
        stdin.write_all(line.as_bytes()).await.map_err(|e| e.to_string())
    }

    async fn cancel_session(&self, session_id: &str) {
        if !self.is_ready().await {
            return;
        }
        let _ = self
            .rpc_notification("session/cancel", json!({ "sessionId": session_id }))
            .await;
    }

    fn update_catalog_from(&self, parsed: &crate::models::ParsedConfigCatalog) -> Vec<RawModelEntry> {
        let mut models = parsed.models.clone();
        if let Some((mode, custom)) = &self.cfg.opencode_filter {
            models = filter_opencode_models(&models, *mode, custom);
        }
        if let Some(mode) = self.cfg.kilo_filter {
            models = filter_kilo_models(&models, mode);
        }
        models
    }

    pub async fn warm_up(self: &Arc<Self>, force: bool) -> Result<Vec<RawModelEntry>, String> {
        if !force {
            let cached = self.models.read().await;
            if !cached.is_empty() {
                return Ok(cached.clone());
            }
        }
        let _lock = self.warmup_lock.lock().await;
        if !force {
            let cached = self.models.read().await;
            if !cached.is_empty() {
                return Ok(cached.clone());
            }
        }

        let res: Result<Vec<RawModelEntry>, String> = async {
            self.ensure_ready().await?;
            let (default_cwd, startup_ms) = {
                let s = self.settings.read().await;
                (s.cwd.clone(), s.startup_timeout_ms)
            };
            let cwd = self.cfg.discovery_cwd.clone().unwrap_or(default_cwd);

            let mut created = self
                .rpc_request("session/new", json!({ "cwd": cwd, "mcpServers": [] }), startup_ms)
                .await?;
            if created
                .get("sessionId")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                let detail = self.stderr_detail().await;
                return Err(match detail {
                    Some(d) => format!("{} did not create a session: {d}", self.cfg.label),
                    None => format!(
                        "{} did not create a session (session/new returned no sessionId)",
                        self.cfg.label
                    ),
                });
            }
            if let Some(sid) = created.get("sessionId").and_then(|v| v.as_str()) {
                self.close_session(sid).await;
            }
            let mut parsed = parse_config_catalog(
                created.get("configOptions"),
                created.get("models").and_then(|m| m.get("availableModels")),
            );
            let mut models = self.update_catalog_from(&parsed);

            if self.cfg.kind == BackendKind::Opencode
                && !parsed.models.iter().any(|m| m.id.to_lowercase().starts_with("opencode-go/"))
            {
                tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
                created = self
                    .rpc_request("session/new", json!({ "cwd": cwd, "mcpServers": [] }), startup_ms)
                    .await?;
                if let Some(sid) = created.get("sessionId").and_then(|v| v.as_str()) {
                    self.close_session(sid).await;
                }
                parsed = parse_config_catalog(
                    created.get("configOptions"),
                    created.get("models").and_then(|m| m.get("availableModels")),
                );
                models = self.update_catalog_from(&parsed);
            }

            if !models.is_empty() {
                *self.models.write().await = models.clone();
            }
            if parsed.thought_config_id.is_some() {
                *self.default_thought_config_id.write().await = parsed.thought_config_id;
            }
            if !parsed.thought_levels.is_empty() {
                *self.default_thought_levels.write().await = parsed.thought_levels;
            }
            if !parsed.thought_wire_values.is_empty() {
                *self.default_thought_wire.write().await = parsed.thought_wire_values;
            }
            if !parsed.modes.is_empty() {
                *self.default_modes.write().await = parsed.modes;
            }
            *self.last_error.write().await = None;
            Ok(models)
        }
        .await;

        if let Err(ref e) = res {
            *self.last_error.write().await = Some(e.clone());
        }
        res
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        let models = self.models.read().await;
        let thought_levels = self.default_thought_levels.read().await;
        let entries: Vec<BackendModelEntry> = models
            .iter()
            .map(|m| {
                let qualified_id = if self.cfg.kind == BackendKind::Opencode {
                    let lower = m.id.to_lowercase();
                    if lower.starts_with("opencode-go/") {
                        format!("oc-go.{}", &m.id["opencode-go/".len()..])
                    } else if lower.starts_with("opencode/") {
                        format!("oc-free.{}", &m.id["opencode/".len()..])
                    } else {
                        format!("oc.{}", m.id)
                    }
                } else if self.cfg.qualified_prefix.is_empty() {
                    m.id.clone()
                } else {
                    format!("{}{}", self.cfg.qualified_prefix, m.id)
                };

                let description = if self.cfg.kind == BackendKind::Opencode {
                    let lower = m.id.to_lowercase();
                    if lower.starts_with("opencode-go/") {
                        format!("OpenCode Go: {}", &m.id["opencode-go/".len()..])
                    } else if lower.starts_with("opencode/") {
                        format!("OpenCode: {}", &m.id["opencode/".len()..])
                    } else {
                        format!("OpenCode: {}", m.id)
                    }
                } else {
                    format!("{}: {}", self.cfg.description_prefix, m.id)
                };

                let display_raw = if self.cfg.kind == BackendKind::Opencode {
                    m.name
                        .trim_start_matches("opencode-go/")
                        .trim_start_matches("opencode/")
                        .trim()
                        .to_string()
                } else {
                    crate::models::normalize_tier_display_name(&m.name)
                };
                let display_raw = crate::models::strip_effort_display_noise(&display_raw);

                // All ids are replaced with no exceptions — including claude-*:
                // once the original id is recognized, the Claude client switches to
                // first-party behavior and breaks the request (see models.rs).
                let gateway_id = to_gateway_model_id(&qualified_id);

                // A single no-charge rule — the same one applied to
                // Disk cache writes on load: the live catalog and the cache
                // must stay in agreement, otherwise a stale cache quietly wins.
                let is_free = crate::models::infer_is_free(self.cfg.kind, &m.id, &m.name);

                BackendModelEntry {
                    id: qualified_id.clone(),
                    name: display_raw.clone(),
                    display_name: display_raw,
                    gateway_id,
                    supports_images: m.supports_images,
                    description: description.chars().take(100).collect(),
                    backend_key: self.cfg.key.clone(),
                    backend_kind: self.cfg.kind,
                    backend_label: self.cfg.label.clone(),
                    native_id: m.id.clone(),
                    qualified_id,
                    brand: infer_model_brand(&m.id, self.cfg.kind).to_string(),
                    max_input_tokens: infer_max_input_tokens(&format!("{} {}", m.id, m.name)),
                    max_tokens: 64_000,
                    supported_efforts: if m.supported_efforts.is_empty() {
                        thought_levels.clone()
                    } else {
                        m.supported_efforts.clone()
                    },
                    supported_speeds: m.supported_speeds.clone(),
                    is_free,
                    context_inferred: true,
                }
            })
            .collect();
        let mut entries: Vec<BackendModelEntry> = entries;
        if self.cfg.kind == BackendKind::Devin {
            crate::models::apply_devin_variant_efforts(&mut entries);
        }
        entries
    }

    pub async fn get_status(&self) -> BackendHealthStatus {
        BackendHealthStatus {
            key: self.cfg.key.clone(),
            kind: self.cfg.kind,
            label: self.cfg.label.clone(),
            ready: self.is_ready().await,
            models_count: self.models.read().await.len(),
            active_sessions: self.active_session_count().await,
            error: self.last_error.read().await.clone(),
            executable: Some(self.cfg.executable.clone()),
            // Binary is in place — backend is available. The process starts lazily,
            // so `ready=false` here is normal and does not mean "sleeping".
            available: std::path::Path::new(&self.cfg.executable).exists(),
        }
    }

    pub async fn run_turn(
        self: &Arc<Self>,
        native_model_id: &str,
        req: &UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel_notify: Option<Arc<CancelToken>>,
    ) -> Result<TurnResult, String> {
        if self.models.read().await.is_empty() {
            // A failed warm-up must not be swallowed: rpc_request will still
            // hits "process not running", and the client gets a 502 without
            // the real cause (initialize timeout, auth error, CLI stderr).
            self.warm_up(false).await?;
        } else {
            self.ensure_ready().await?;
        }

        let settings = self.settings.read().await.clone();

        // Devin exposes some effort levels as separate model variants (`<base>-<effort>`);
        // map base+effort onto the variant id so the chosen effort actually applies.
        let variant_native;
        let native_model_id = if self.cfg.kind == BackendKind::Devin
            && crate::models::split_effort_suffix(native_model_id).is_none()
        {
            let desired = req.requested_effort.or(settings.thought_level);
            let mapped = match desired {
                Some(level) => {
                    let candidate = format!("{}-{}", native_model_id, level.as_str());
                    if self.models.read().await.iter().any(|m| m.id == candidate) {
                        Some(candidate)
                    } else {
                        None
                    }
                }
                None => None,
            };
            match mapped {
                Some(c) => {
                    variant_native = c;
                    variant_native.as_str()
                }
                None => native_model_id,
            }
        } else {
            native_model_id
        };

        let cwd = req
            .cwd
            .clone()
            .or_else(|| self.cfg.discovery_cwd.clone())
            .unwrap_or_else(|| settings.cwd.clone());
        let sys_hash = hash_system(&req.system);
        let fingerprints: Vec<String> = req
            .messages
            .iter()
            .map(|m| message_fingerprint(&m.role, &m.flattened_text(), m.images.len()))
            .collect();

        let supports_images = self
            .models
            .read()
            .await
            .iter()
            .find(|m| m.id == native_model_id)
            .map(|m| m.supports_images)
            .unwrap_or(true);

        let (matched_id, expired_ids) = {
            let mut sessions = self.sessions.lock().await;
            let now = now_ms();
            let expired: Vec<String> = sessions
                .iter()
                .filter(|(_, s)| !s.busy && now.saturating_sub(s.last_used_ms) > settings.idle_session_ttl_ms)
                .map(|(k, _)| k.clone())
                .collect();
            for k in &expired {
                sessions.remove(k);
            }

            let mut best: Option<(String, usize)> = None;
            for (sid, s) in sessions.iter() {
                if s.busy || s.cwd != cwd || s.system_hash != sys_hash {
                    continue;
                }
                let len = s.fingerprints.len();
                if len == 0 || len >= fingerprints.len() {
                    continue;
                }
                if s.fingerprints.iter().zip(fingerprints.iter()).all(|(a, b)| a == b) {
                    if best.as_ref().map(|(_, bl)| len > *bl).unwrap_or(true) {
                        best = Some((sid.clone(), len));
                    }
                }
            }
            (best.map(|(id, _)| id), expired)
        };
        // Dropping a session from the map only forgets it locally: the agent
        // keeps the conversation alive, and with it every MCP server the CLI
        // spawned for that session. Closing explicitly is what releases them.
        for sid in expired_ids {
            self.close_session(&sid).await;
        }

        let (mut session, is_fresh) = if let Some(sid) = matched_id {
            let mut sessions = self.sessions.lock().await;
            if let Some(s) = sessions.get_mut(&sid) {
                s.busy = true;
                s.last_used_ms = now_ms();
                (s.clone(), false)
            } else {
                drop(sessions);
                let created = self.create_session(&cwd, &sys_hash, &settings).await?;
                (created, true)
            }
        } else {
            let created = self.create_session(&cwd, &sys_hash, &settings).await?;
            (created, true)
        };

        let mode_list = if session.supported_modes.is_empty() {
            self.default_modes.read().await.clone()
        } else {
            session.supported_modes.clone()
        };
        if let Some(target_mode) = map_mode_for_backend(self.cfg.kind, settings.mode, &mode_list) {
            if session.mode.as_deref() != Some(&target_mode) {
                if let Ok(upd) = self
                    .rpc_request(
                        "session/set_config_option",
                        json!({ "sessionId": session.id, "configId": "mode", "value": target_mode }),
                        15_000,
                    )
                    .await
                {
                    let p = parse_config_catalog(upd.get("configOptions"), None);
                    if !p.thought_levels.is_empty() {
                        session.supported_thought_levels = p.thought_levels;
                    }
                    if !p.thought_wire_values.is_empty() {
                        session.thought_wire_values.extend(p.thought_wire_values);
                    }
                    session.mode = Some(target_mode);
                }
            }
        }

        if session.model.as_deref() != Some(native_model_id) {
            let upd = self
                .rpc_request(
                    "session/set_config_option",
                    json!({ "sessionId": session.id, "configId": "model", "value": native_model_id }),
                    15_000,
                )
                .await?;
            let p = parse_config_catalog(upd.get("configOptions"), None);
            if let Some(tid) = p.thought_config_id {
                session.thought_config_id = Some(tid);
            }
            if !p.thought_levels.is_empty() {
                session.supported_thought_levels = p.thought_levels;
            }
            if !p.thought_wire_values.is_empty() {
                session.thought_wire_values.extend(p.thought_wire_values);
            }
            if !p.speeds.is_empty() {
                session.supported_speeds = p.speeds;
            }
            session.model = Some(native_model_id.to_string());
        }

        let thought_id = session
            .thought_config_id
            .or(*self.default_thought_config_id.read().await);
        let supported_efforts = if session.supported_thought_levels.is_empty() {
            self.default_thought_levels.read().await.clone()
        } else {
            session.supported_thought_levels.clone()
        };
        let target_effort = resolve_thought_level(
            req.requested_effort,
            None,
            req.thinking_disabled,
            req.thinking_budget,
            settings.thought_level,
            &supported_efforts,
        );
        if let (Some(cid), Some(eff)) = (thought_id, target_effort) {
            if session.thought_level != Some(eff) {
                let wire = session
                    .thought_wire_values
                    .get(&eff)
                    .cloned()
                    .or_else(|| self.default_thought_wire.try_read().ok().and_then(|w| w.get(&eff).cloned()))
                    .unwrap_or_else(|| eff.as_str().to_string());
                if self
                    .rpc_request(
                        "session/set_config_option",
                        json!({ "sessionId": session.id, "configId": cid.as_str(), "value": wire }),
                        15_000,
                    )
                    .await
                    .is_ok()
                {
                    session.thought_level = Some(eff);
                }
            }
        }

        if let Some(spd) = resolve_speed(req.requested_speed, settings.speed, &session.supported_speeds) {
            if session.speed != Some(spd) {
                if self
                    .rpc_request(
                        "session/set_config_option",
                        json!({ "sessionId": session.id, "configId": "speed", "value": spd.as_str() }),
                        15_000,
                    )
                    .await
                    .is_ok()
                {
                    session.speed = Some(spd);
                }
            }
        }

        let delta = if is_fresh {
            &req.messages[..]
        } else {
            &req.messages[session.fingerprints.len()..]
        };

        let mut blocks: Vec<Value> = Vec::new();
        // (text, is_current_user_message): the final user turn of a fresh replay
        // is marked so it can stay inline when the rest is offloaded to a file.
        let mut text_chunks: Vec<(String, bool)> = Vec::new();
        let mut images: Vec<Value> = Vec::new();

        if is_fresh && !req.system.trim().is_empty() {
            text_chunks.push((format!("<system_instructions>\n{}\n</system_instructions>", req.system.trim()), false));
        }
        if delta.len() == 1 && delta[0].role == "user" {
            let flat = delta[0].flattened_text();
            if !flat.is_empty() {
                text_chunks.push((flat, is_fresh));
            }
            for img in &delta[0].images {
                images.push(json!({ "type": "image", "data": img.data, "mimeType": img.mime_type }));
            }
        } else {
            let last_idx = delta.len().saturating_sub(1);
            for (i, m) in delta.iter().enumerate() {
                let lbl = if m.role == "assistant" { "Assistant" } else { "User" };
                let flat = m.flattened_text();
                if !flat.is_empty() {
                    text_chunks.push((format!("[{lbl}]\n{flat}"), is_fresh && i == last_idx && m.role == "user"));
                }
                for img in &m.images {
                    images.push(json!({ "type": "image", "data": img.data, "mimeType": img.mime_type }));
                }
            }
        }
        if !images.is_empty() && !supports_images {
            text_chunks.push((
                format!(
                    "[{} image attachment(s) omitted because selected model does not support images]",
                    images.len()
                ),
                false,
            ));
            images.clear();
        }

        // Fresh-session replay offload: the bulk — system instructions plus
        // prior history — goes into a temp file referenced as a resource_link,
        // keeping only the live user message inline. The wire payload stops
        // scaling with conversation length (an opencode system prompt alone is
        // ~170 KB re-sent per fresh session); the agent reads the file itself.
        // ACP makes resource_link support mandatory for agents, but only the
        // kinds empirically verified to actually resolve file:// links into
        // model context are allowed — a silently dropped history costs more
        // than a large payload. The file is deleted when the turn ends: by the
        // time session/prompt returns, the content lives in the agent's own
        // session state.
        let mut offload_path: Option<std::path::PathBuf> = None;
        if is_fresh && acp_replay_offload_supported(self.cfg.kind) {
            let file_body = text_chunks
                .iter()
                .filter(|(_, is_user)| !is_user)
                .map(|(t, _)| t.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            if file_body.len() >= REPLAY_OFFLOAD_MIN_BYTES {
                let mut hasher = Sha256::new();
                hasher.update(self.cfg.key.as_bytes());
                hasher.update(session.id.as_bytes());
                let digest = hasher.finalize();
                let fname: String = digest[..10].iter().map(|b| format!("{b:02x}")).collect();
                let dir = std::env::temp_dir().join("ai-proxy-replay");
                let path = dir.join(format!("replay-{fname}.txt"));
                let written = tokio::fs::create_dir_all(&dir).await.is_ok()
                    && tokio::fs::write(&path, file_body.as_bytes()).await.is_ok();
                if written {
                    offload_path = Some(path);
                }
            }
        }

        if let Some(path) = &offload_path {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            blocks.push(json!({
                "type": "resource_link",
                "uri": file_uri_for_path(path),
                "name": "conversation-context.txt",
                "mimeType": "text/plain",
                "size": size,
            }));
            let user_text = text_chunks
                .iter()
                .find(|(_, is_user)| *is_user)
                .map(|(t, _)| t.strip_prefix("[User]\n").unwrap_or(t.as_str()).to_string());
            let mut inline = String::from(
                "The attached file is part of this prompt: it contains the system instructions \
                 and the earlier conversation history of this session. Read it in full before responding.",
            );
            if let Some(user) = user_text {
                inline.push_str("\n\n");
                inline.push_str(&user);
            }
            blocks.push(json!({ "type": "text", "text": inline }));
        } else if !text_chunks.is_empty() {
            blocks.push(json!({ "type": "text", "text": text_chunks.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n\n") }));
        }
        blocks.extend(images);
        if blocks.is_empty() {
            blocks.push(json!({ "type": "text", "text": "Continue." }));
        }

        let (upd_tx, mut upd_rx) = mpsc::unbounded_channel::<Value>();
        self.session_sinks
            .lock()
            .await
            .insert(session.id.clone(), upd_tx);

        let sid_clone = session.id.clone();
        let sink_clone = sink.clone();
        let show_tools = settings.show_tools;
        let backend_label = self.cfg.label.clone();
        let backend_kind = self.cfg.kind;

        let collector = tokio::spawn(async move {
            let mut assistant_text = String::new();
            let mut thinking_text = String::new();
            let mut input_tokens = 0u64;
            let mut output_tokens = 0u64;
            let mut cache_read_tokens = 0u64;
            let mut acu_amount = 0.0f64;
            let mut measured = false;
            let mut tool_activity = ToolActivityTracker::new();
            let mut plan_activity = PlanActivityTracker::new();
            // An agent that runs tools emits text in separate statuses: a
            // note before the tool, the answer after it. The stream is a flat
            // list of chunks, so without an explicit break they glue together
            // («there. There is a folder»).
            let mut text_break_pending = false;

            while let Some(upd) = upd_rx.recv().await {
                let kind = upd.get("sessionUpdate").and_then(|v| v.as_str()).unwrap_or("");
                if !assistant_text.is_empty()
                    && matches!(
                        kind,
                        "agent_thought_chunk"
                            | "tool_call_content_chunk"
                            | "tool_call"
                            | "tool_call_update"
                            | "plan"
                            | "plan_update"
                            | "plan_removed"
                    )
                {
                    text_break_pending = true;
                }
                if kind == "usage_update" {
                    let meta = upd.get("_meta");
                    let inp = meta
                        .and_then(|m| m.get("cognition.ai/inputTokens"))
                        .or_else(|| upd.get("used"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let out = meta
                        .and_then(|m| m.get("cognition.ai/outputTokens"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let cached = meta
                        .and_then(|m| {
                            m.get("cognition.ai/cacheReadTokens")
                                .or_else(|| m.get("cognition.ai/cachedReadTokens"))
                        })
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    let acu = meta
                        .and_then(|m| {
                            m.get("cognition.ai/acuAmount")
                                .or_else(|| m.get("cognition.ai/acuCost"))
                                .or_else(|| m.get("cognition.ai/committedAcuCost"))
                                .or_else(|| m.get("cognition.ai/acu"))
                                .or_else(|| {
                                    m.as_object().and_then(|obj| {
                                        obj.iter()
                                            .find(|(k, _)| k.to_ascii_lowercase().contains("acu"))
                                            .map(|(_, v)| v)
                                    })
                                })
                        })
                        .and_then(|v| {
                            v.as_f64().or_else(|| {
                                v.as_str().and_then(|s| s.parse::<f64>().ok())
                            })
                        })
                        .unwrap_or(0.0);
                    if inp > 0 || out > 0 || acu > 0.0 {
                        input_tokens = inp;
                        output_tokens = out;
                        cache_read_tokens = cached;
                        if acu > 0.0 {
                            acu_amount = acu;
                        }
                        measured = true;
                        if let Some(s) = &sink_clone {
                            let _ = s.send(StreamEvent::Usage {
                                input_tokens,
                                output_tokens,
                                cache_read_tokens,
                                acu: acu_amount,
                            });
                        }
                    }
                } else if kind == "agent_thought_chunk" {
                    if let Some(txt) = upd.get("content").and_then(|c| c.get("text")).and_then(|t| t.as_str()) {
                        let chunk = devin_thought_chunk(backend_kind, &thinking_text, txt);
                        thinking_text.push_str(&chunk);
                        if let Some(s) = &sink_clone {
                            let _ = s.send(StreamEvent::Thinking(chunk));
                        }
                    }
                } else if kind == "agent_message_chunk" {
                    if let Some(txt) = upd.get("content").and_then(|c| c.get("text")).and_then(|t| t.as_str()) {
                        if text_break_pending && !assistant_text.ends_with('\n') {
                            assistant_text.push_str("\n\n");
                            if let Some(s) = &sink_clone {
                                let _ = s.send(StreamEvent::Text("\n\n".to_string()));
                            }
                        }
                        text_break_pending = false;
                        assistant_text.push_str(txt);
                        if let Some(s) = &sink_clone {
                            let _ = s.send(StreamEvent::Text(txt.to_string()));
                        }
                    }
                } else if kind == "tool_call_content_chunk" {
                    if show_tools != crate::types::ShowToolsMode::None {
                        tool_activity.note_acp_content_chunk(&upd);
                    }
                } else if (kind == "tool_call"
                        || kind == "tool_call_update"
                        || kind == "plan_update"
                        || kind == "plan"
                        || kind == "plan_removed")
                    && show_tools != crate::types::ShowToolsMode::None
                {
                    let hidden_hook = upd
                        .get("_meta")
                        .and_then(|meta| meta.get("cognition.ai/eventType"))
                        .and_then(|v| v.as_str())
                        == Some("hook_execution")
                        && upd.get("status").and_then(|v| v.as_str()) != Some("failed");
                    let line = if hidden_hook {
                        None
                    } else if kind == "plan_update" || kind == "plan" || kind == "plan_removed" {
                        plan_activity.acp_plan_line(&backend_label, &upd)
                    } else {
                        tool_activity.acp_tool_line(&backend_label, &upd)
                    };
                    if let Some(line) = line {
                        if show_tools == crate::types::ShowToolsMode::Text {
                            assistant_text.push_str(&line);
                            if let Some(s) = &sink_clone {
                                let _ = s.send(StreamEvent::Text(line));
                            }
                        } else {
                            thinking_text.push_str(&line);
                            if let Some(s) = &sink_clone {
                                let _ = s.send(StreamEvent::Thinking(line));
                            }
                        }
                    }
                }
            }
            (
                assistant_text,
                thinking_text,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                measured,
                acu_amount,
            )
        });

        let prompt_fut = self.rpc_request_idle(
            "session/prompt",
            json!({ "sessionId": sid_clone, "prompt": blocks }),
            settings.request_timeout_ms,
        );

        let prompt_res = if let Some(notify) = cancel_notify {
            tokio::select! {
                res = prompt_fut => res,
                _ = notify.cancelled() => {
                    self.cancel_session(&sid_clone).await;
                    Err("Request cancelled by user".to_string())
                }
            }
        } else {
            prompt_fut.await
        };

        if let Some(path) = &offload_path {
            let _ = tokio::fs::remove_file(path).await;
        }
        self.session_sinks.lock().await.remove(&sid_clone);
        self.clear_tools(Some(&sid_clone)).await;
        let (assistant_text, thinking_text, mut input_tokens, mut output_tokens, mut cache_read_tokens, mut measured, acu_amount) =
            collector.await.unwrap_or_default();

        match prompt_res {
            Ok(res) => {
                if let Some(usage) = res.get("usage") {
                    let inp = usage.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let out = usage.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let cached = usage
                        .get("cacheReadTokens")
                        .or_else(|| usage.get("cache_read_input_tokens"))
                        .or_else(|| usage.get("cachedInputTokens"))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    if inp > 0 || out > 0 {
                        input_tokens = inp;
                        output_tokens = out;
                        cache_read_tokens = cached;
                        measured = true;
                    }
                }

                let mut new_fps = fingerprints;
                new_fps.push(message_fingerprint("assistant", &assistant_text, 0));
                session.fingerprints = new_fps;
                session.busy = false;
                session.last_used_ms = now_ms();
                self.sessions.lock().await.insert(session.id.clone(), session);

                let stop_reason = match res.get("stopReason").and_then(|v| v.as_str()) {
                    Some("max_tokens") | Some("max_turn_requests") => "max_tokens",
                    Some("refusal") => "refusal",
                    _ => "end_turn",
                }
                .to_string();

                let thinking_tokens = crate::pricing::estimate_tokens_from_chars(thinking_text.len());
                Ok(TurnResult {
                    model_id: native_model_id.to_string(),
                    stop_reason,
                    usage: TurnUsage {
                        input_tokens,
                        output_tokens,
                        cache_read_tokens,
                        thinking_tokens,
                        measured,
                        acu: acu_amount,
                    },
                    assistant_text,
                    thinking_text,
                    tool_calls: Vec::new(),
                    thinking_signature: None,
                })
            }
            Err(e) => {
                self.sessions.lock().await.remove(&sid_clone);
                Err(e)
            }
        }
    }

    async fn create_session(
        &self,
        cwd: &str,
        sys_hash: &str,
        settings: &AppSettings,
    ) -> Result<SessionRecord, String> {
        let evicted: Vec<String> = {
            let mut sessions = self.sessions.lock().await;
            let mut evicted = Vec::new();
            while sessions.len() >= settings.max_sessions {
                let oldest = sessions
                    .values()
                    .filter(|s| !s.busy)
                    .min_by_key(|s| s.last_used_ms)
                    .map(|s| s.id.clone());
                let Some(oid) = oldest else { break };
                sessions.remove(&oid);
                evicted.push(oid);
            }
            evicted
        };
        // Same as idle expiry: the agent must be told, otherwise its session and
        // the MCP servers it spawned outlive our bookkeeping.
        for sid in evicted {
            self.close_session(&sid).await;
        }

        let created = self
            .rpc_request(
                "session/new",
                json!({ "cwd": cwd, "mcpServers": [] }),
                settings.startup_timeout_ms,
            )
            .await?;
        let sid = match created
            .get("sessionId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sid) => sid.to_string(),
            None => {
                let detail = self.stderr_detail().await;
                return Err(match detail {
                    Some(d) => format!("{} did not create a session: {d}", self.cfg.label),
                    None => format!(
                        "{} did not create a session (session/new returned no sessionId)",
                        self.cfg.label
                    ),
                });
            }
        };
        let parsed = parse_config_catalog(
            created.get("configOptions"),
            created.get("models").and_then(|m| m.get("availableModels")),
        );
        let rec = SessionRecord {
            id: sid.clone(),
            cwd: cwd.to_string(),
            system_hash: sys_hash.to_string(),
            fingerprints: Vec::new(),
            model: parsed.current_model,
            mode: parsed.current_mode,
            thought_level: parsed.current_thought_level,
            thought_config_id: parsed.thought_config_id,
            thought_wire_values: parsed.thought_wire_values,
            speed: parsed.current_speed,
            supported_modes: parsed.modes,
            supported_thought_levels: parsed.thought_levels,
            supported_speeds: parsed.speeds,
            busy: true,
            last_used_ms: now_ms(),
        };
        self.sessions.lock().await.insert(sid, rec.clone());
        Ok(rec)
    }

    pub async fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let sids: Vec<String> = self.sessions.lock().await.keys().cloned().collect();
        for sid in sids {
            self.close_session(&sid).await;
        }
        self.sessions.lock().await.clear();
        let mut st = self.proc_state.lock().await;
        st.stdin = None;
        st.initialized = false;
        if let Some(mut child) = st.child.take() {
            crate::procenv::kill_process_tree(&mut child).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    fn test_backend() -> Arc<AcpBackend> {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        AcpBackend::new(
            AcpEndpointConfig {
                key: "test".into(),
                kind: BackendKind::Devin,
                label: "Test ACP".into(),
                executable: "unused-in-test".into(),
                args: vec![],
                env_overrides: HashMap::new(),
                auth_method_ids: vec![],
                supports_close_session: false,
                close_force_meta: false,
                qualified_prefix: String::new(),
                description_prefix: String::new(),
                opencode_filter: None,
                kilo_filter: None,
                discovery_cwd: None,
                identity_profile_dir: None,
            },
            settings,
            log,
        )
    }

    #[test]
    fn devin_thought_chunks_get_markdown_paragraph_boundaries() {
        assert_eq!(devin_thought_chunk(BackendKind::Devin, "", "First step."), "First step.");
        assert_eq!(
            devin_thought_chunk(BackendKind::Devin, "First step.", "Second step."),
            "\n\nSecond step."
        );
        assert_eq!(
            devin_thought_chunk(BackendKind::Devin, "Measuring the refusal.", "93 milliseconds."),
            "\n\n93 milliseconds."
        );
        assert_eq!(
            devin_thought_chunk(BackendKind::Devin, "Looking into the file.", "`config.toml` matters."),
            "\n\n`config.toml` matters."
        );
    }

    #[test]
    fn devin_thought_chunk_boundaries_do_not_break_token_streams() {
        assert_eq!(
            devin_thought_chunk(BackendKind::Devin, "split", "token"),
            "token"
        );
        assert_eq!(
            devin_thought_chunk(BackendKind::Devin, "First step. ", "Second step."),
            "Second step."
        );
        assert_eq!(
            devin_thought_chunk(BackendKind::Devin, "First step.\n", "Second step."),
            "Second step."
        );
    }

    #[test]
    fn non_devin_thought_chunks_stay_byte_exact() {
        assert_eq!(
            devin_thought_chunk(BackendKind::Custom, "First step.", "Second step."),
            "Second step."
        );
        assert_eq!(
            devin_thought_chunk(BackendKind::Antigravity, "First step.", "Second step."),
            "Second step."
        );
    }

    #[tokio::test]
    async fn cancel_session_sends_acp_notification_without_request_id() {
        let backend = test_backend();
        let (writer, mut reader) = tokio::io::duplex(1024);
        {
            let mut st = backend.proc_state.lock().await;
            st.stdin = Some(Box::new(writer));
            st.initialized = true;
        }

        let cancel_backend = backend.clone();
        let cancel_task = tokio::spawn(async move {
            cancel_backend.cancel_session("sess-1").await;
        });

        let mut buf = vec![0u8; 1024];
        let n = tokio::time::timeout(std::time::Duration::from_secs(1), reader.read(&mut buf))
            .await
            .expect("cancel frame was not written")
            .expect("cancel pipe read failed");
        let frame: Value = serde_json::from_slice(&buf[..n]).expect("cancel frame is not JSON");
        assert_eq!(frame["method"], "session/cancel");
        assert_eq!(frame["params"]["sessionId"], "sess-1");
        assert!(
            frame.get("id").is_none(),
            "session/cancel must be an ACP notification, not a request: {frame}"
        );

        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), cancel_task).await;
    }
}

#[cfg(test)]
mod cancel_integration_tests {
    use super::*;
    use crate::types::NormalizedMessage;
    use std::io::{BufRead as StdBufRead, Write as StdWrite};

    fn write_json_line(stdout: &mut impl StdWrite, value: Value) {
        let mut line = value.to_string();
        line.push('\n');
        let _ = stdout.write_all(line.as_bytes());
        let _ = stdout.flush();
    }

    fn write_child_response(stdout: &mut impl StdWrite, id: Value, result: Value) {
        write_json_line(stdout, json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    fn append_child_event(path: &str, event: &str) {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{event}");
            let _ = file.flush();
        }
    }

    /// Auxiliary entry point in the test binary: with the env variable set,
    /// the process acts as a minimal ACP agent over stdio.
    #[test]
    fn fake_acp_cancel_child() {
        if std::env::var("AI_PROXY_FAKE_ACP_CHILD").is_err() {
            return;
        }
        let events_path = std::env::var("AI_PROXY_FAKE_ACP_EVENTS").unwrap_or_default();
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        let mut prompt_id: Option<Value> = None;

        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            let method = msg.get("method").and_then(|v| v.as_str());
            let id = msg.get("id").cloned();
            match method {
                Some("initialize") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({ "protocolVersion": 1, "authMethods": [] }));
                    }
                }
                Some("session/new") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({
                            "sessionId": "fake-session",
                            "configOptions": [
                                {
                                    "id": "model",
                                    "currentValue": "fake-model",
                                    "options": [{ "value": "fake-model", "name": "Fake Model" }]
                                },
                                {
                                    "id": "mode",
                                    "currentValue": "bypass",
                                    "options": [{ "value": "bypass", "name": "Bypass" }]
                                }
                            ]
                        }));
                    }
                }
                Some("session/set_config_option") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({ "configOptions": [] }));
                    }
                }
                Some("session/prompt") => {
                    prompt_id = id;
                    append_child_event(&events_path, "prompt");
                    write_json_line(&mut stdout, json!({
                        "jsonrpc": "2.0",
                        "method": "session/update",
                        "params": {
                            "sessionId": "fake-session",
                            "update": {
                                "sessionUpdate": "agent_message_chunk",
                                "content": { "type": "text", "text": "working" }
                            }
                        }
                    }));
                }
                Some("session/cancel") => {
                    append_child_event(
                        &events_path,
                        if id.is_some() { "cancel-request" } else { "cancel-notification" },
                    );
                    if let Some(cancel_id) = id {
                        write_child_response(&mut stdout, cancel_id, json!({}));
                    }
                    if let Some(pid) = prompt_id.take() {
                        write_child_response(&mut stdout, pid, json!({ "stopReason": "cancelled" }));
                    }
                }
                Some("session/close") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({}));
                    }
                }
                _ => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({}));
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn cancel_token_sends_acp_cancel_notification() {
        let mut env = HashMap::new();
        env.insert("AI_PROXY_FAKE_ACP_CHILD".to_string(), Some("1".to_string()));
        let events_path = std::env::temp_dir()
            .join(format!("ai-proxy-acp-cancel-{}.log", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .to_string();
        env.insert("AI_PROXY_FAKE_ACP_EVENTS".to_string(), Some(events_path.clone()));

        let exe = std::env::current_exe().expect("current test executable");
        let cfg = AcpEndpointConfig {
            key: "fake-acp".into(),
            kind: BackendKind::Custom,
            label: "Fake ACP".into(),
            executable: exe.to_string_lossy().to_string(),
            args: vec![
                "--nocapture".into(),
                "--exact".into(),
                "acp_client::cancel_integration_tests::fake_acp_cancel_child".into(),
            ],
            env_overrides: env,
            auth_method_ids: Vec::new(),
            supports_close_session: true,
            close_force_meta: false,
            qualified_prefix: "fake.".into(),
            description_prefix: "Fake".into(),
            opencode_filter: None,
            kilo_filter: None,
            discovery_cwd: None,
            identity_profile_dir: None,
        };

        let app_settings = AppSettings {
            startup_timeout_ms: 5_000,
            request_timeout_ms: 5_000,
            ..Default::default()
        };
        let settings = Arc::new(RwLock::new(app_settings));
        let log: LogFn = Arc::new(|_, _, _| {});
        let backend = AcpBackend::new(cfg, settings, log);
        backend.models.write().await.push(RawModelEntry {
            id: "fake-model".into(),
            name: "Fake Model".into(),
            supports_images: true,
            description: None,
            supported_efforts: Vec::new(),
            effort_wire_values: HashMap::new(),
            default_effort: None,
            supported_speeds: Vec::new(),
        });

        let (sink, mut stream_rx) = mpsc::unbounded_channel();
        let cancel = CancelToken::new();
        let backend_for_turn = backend.clone();
        let cancel_for_turn = cancel.clone();
        let turn_task = tokio::spawn(async move {
            let req = UnifiedTurnRequest {
                model: Some("fake-model".into()),
                system: String::new(),
                messages: vec![NormalizedMessage {
                    role: "user".into(),
                    text: "start".into(),
                    images: Vec::new(),
                    ..Default::default()
                }],
                requested_effort: None,
                thinking_disabled: false,
                thinking_budget: None,
                requested_speed: None,
                cwd: Some(std::env::temp_dir().to_string_lossy().to_string()),
                ..Default::default()
            };
            backend_for_turn
                .run_turn("fake-model", &req, Some(sink), Some(cancel_for_turn))
                .await
        });

        let first_event = tokio::time::timeout(std::time::Duration::from_secs(5), stream_rx.recv())
            .await
            .expect("fake ACP did not start streaming")
            .expect("stream closed before the first chunk");
        assert!(matches!(first_event, StreamEvent::Text(ref chunk) if chunk == "working"));

        cancel.cancel();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut saw_notification = false;
        while std::time::Instant::now() < deadline {
            if std::fs::read_to_string(&events_path)
                .map(|contents| contents.lines().any(|line| line == "cancel-notification"))
                .unwrap_or(false)
            {
                saw_notification = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            saw_notification,
            "ACP cancel must be sent as a JSON-RPC notification (without id); events: {:?}",
            std::fs::read_to_string(&events_path).unwrap_or_default()
        );

        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), turn_task)
            .await
            .expect("cancelled turn did not finish")
            .expect("turn task panicked");
        assert!(outcome.is_err(), "cancelled turn unexpectedly succeeded");

        backend.shutdown().await;
    }

    /// Minimal ACP agent that answers a prompt with an approval request
    /// carrying a STRING id — exactly how Antigravity behaves. The prompt is
    /// completed only when the client echoes the same id in reply to the approval request.
    #[test]
    fn fake_acp_permission_child() {
        if std::env::var("AI_PROXY_FAKE_ACP_PERM_CHILD").is_err() {
            return;
        }
        let events_path = std::env::var("AI_PROXY_FAKE_ACP_EVENTS").unwrap_or_default();
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        let mut prompt_id: Option<Value> = None;

        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            let method = msg.get("method").and_then(|v| v.as_str());
            let id = msg.get("id").cloned();
            match method {
                Some("initialize") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({ "protocolVersion": 1, "authMethods": [] }));
                    }
                }
                Some("session/new") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({
                            "sessionId": "fake-session",
                            "configOptions": []
                        }));
                    }
                }
                Some("session/prompt") => {
                    prompt_id = id;
                    append_child_event(&events_path, "prompt");
                    write_json_line(&mut stdout, json!({
                        "jsonrpc": "2.0",
                        "method": "session/request_permission",
                        "params": {
                            "sessionId": "fake-session",
                            "options": [
                                { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
                                { "optionId": "deny", "name": "Deny", "kind": "reject_once" }
                            ]
                        },
                        "id": "perm-string-1"
                    }));
                }
                None => {
                    if id.as_ref().and_then(|v| v.as_str()) == Some("perm-string-1") {
                        let outcome = msg
                            .get("result")
                            .and_then(|r| r.get("outcome"))
                            .cloned()
                            .unwrap_or(json!({}));
                        let selected = outcome.get("outcome").and_then(|v| v.as_str()).unwrap_or("");
                        append_child_event(&events_path, &format!("permission-answered:{selected}"));
                        if let Some(pid) = prompt_id.take() {
                            write_child_response(&mut stdout, pid, json!({ "stopReason": "end_turn" }));
                        }
                    }
                }
                _ => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({}));
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn permission_request_with_string_id_is_answered() {
        let mut env = HashMap::new();
        env.insert("AI_PROXY_FAKE_ACP_PERM_CHILD".to_string(), Some("1".to_string()));
        let events_path = std::env::temp_dir()
            .join(format!("ai-proxy-acp-perm-{}.log", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .to_string();
        env.insert("AI_PROXY_FAKE_ACP_EVENTS".to_string(), Some(events_path.clone()));

        let exe = std::env::current_exe().expect("current test executable");
        let cfg = AcpEndpointConfig {
            key: "fake-acp-perm".into(),
            kind: BackendKind::Custom,
            label: "Fake ACP Perm".into(),
            executable: exe.to_string_lossy().to_string(),
            args: vec![
                "--nocapture".into(),
                "--exact".into(),
                "acp_client::cancel_integration_tests::fake_acp_permission_child".into(),
            ],
            env_overrides: env,
            auth_method_ids: Vec::new(),
            supports_close_session: true,
            close_force_meta: false,
            qualified_prefix: "fake.".into(),
            description_prefix: "Fake".into(),
            opencode_filter: None,
            kilo_filter: None,
            discovery_cwd: None,
            identity_profile_dir: None,
        };

        let app_settings = AppSettings {
            startup_timeout_ms: 5_000,
            request_timeout_ms: 5_000,
            ..Default::default()
        };
        let settings = Arc::new(RwLock::new(app_settings));
        let log: LogFn = Arc::new(|_, _, _| {});
        let backend = AcpBackend::new(cfg, settings, log);
        backend.models.write().await.push(RawModelEntry {
            id: "fake-model".into(),
            name: "Fake Model".into(),
            supports_images: true,
            description: None,
            supported_efforts: Vec::new(),
            effort_wire_values: HashMap::new(),
            default_effort: None,
            supported_speeds: Vec::new(),
        });

        let req = UnifiedTurnRequest {
            model: Some("fake-model".into()),
            system: String::new(),
            messages: vec![NormalizedMessage {
                role: "user".into(),
                text: "run something dangerous".into(),
                images: Vec::new(),
                ..Default::default()
            }],
            requested_effort: None,
            thinking_disabled: false,
            thinking_budget: None,
            requested_speed: None,
            cwd: Some(std::env::temp_dir().to_string_lossy().to_string()),
            ..Default::default()
        };
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            backend.run_turn("fake-model", &req, None, None),
        )
        .await
        .expect("turn with pending permission did not finish in time");
        assert!(
            outcome.is_ok(),
            "turn must complete once the permission is answered, got: {:?}",
            outcome.err()
        );

        let events = std::fs::read_to_string(&events_path).unwrap_or_default();
        assert!(
            events.lines().any(|line| line == "permission-answered:selected"),
            "permission must be answered with a selected outcome; events: {:?}",
            events
        );

        backend.shutdown().await;
    }

    fn seed_test_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ai-proxy-agy-seed-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("seed test dir");
        dir
    }

    #[test]
    fn antigravity_seed_writes_turbo_keys_into_fresh_profile() {
        let dir = seed_test_dir("fresh");
        let settings = dir.join("antigravity-acp").join("settings.json");
        let changed = seed_antigravity_settings(&settings, true).expect("seed");
        assert!(changed, "fresh seed must write the file");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(v.get("toolPermission").and_then(|x| x.as_str()), Some("always-proceed"));
        assert_eq!(v.get("allowNonWorkspaceAccess"), Some(&json!(true)));
        let allow = v
            .get("permissions")
            .and_then(|p| p.get("allow"))
            .and_then(|a| a.as_array())
            .cloned()
            .unwrap_or_default();
        for rule in ANTIGRAVITY_TURBO_ALLOW_RULES {
            assert!(allow.iter().any(|x| x.as_str() == Some(rule)), "missing rule {rule}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn antigravity_seed_preserves_foreign_cli_keys_and_rules() {
        let dir = seed_test_dir("merge");
        let settings = dir.join("antigravity-acp").join("settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            &settings,
            json!({
                "model": "gemini-3-pro",
                "gcpProject": "proj-1",
                "permissions": {
                    "allow": ["command(git status)"],
                    "ask": ["command(git push)"],
                    "deny": ["write_file(.env)"]
                }
            })
            .to_string(),
        )
        .unwrap();
        seed_antigravity_settings(&settings, true).expect("seed");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(v.get("model").and_then(|x| x.as_str()), Some("gemini-3-pro"));
        assert_eq!(v.get("gcpProject").and_then(|x| x.as_str()), Some("proj-1"));
        let perms = v.get("permissions").cloned().unwrap_or(json!({}));
        let allow = perms.get("allow").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        assert!(
            allow.iter().any(|x| x.as_str() == Some("command(git status)")),
            "user allow rule must survive"
        );
        assert_eq!(
            perms.get("ask").and_then(|a| a.as_array()).map(|a| a.len()),
            Some(1),
            "ask rules must survive"
        );
        assert_eq!(
            perms.get("deny").and_then(|a| a.as_array()).map(|a| a.len()),
            Some(1),
            "deny rules must survive"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn antigravity_seed_removal_strips_only_seeded_keys() {
        let dir = seed_test_dir("remove");
        let settings = dir.join("antigravity-acp").join("settings.json");
        seed_antigravity_settings(&settings, true).expect("seed");
        // CLI added its own keys on top of the seed
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        v.as_object_mut().unwrap().insert("model".into(), json!("gemini-3-pro"));
        v.as_object_mut()
            .unwrap()
            .get_mut("permissions")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .get_mut("allow")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(json!("command(git status)"));
        std::fs::write(&settings, v.to_string()).unwrap();

        let changed = seed_antigravity_settings(&settings, false).expect("unseed");
        assert!(changed, "removal must rewrite the file");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert!(v.get("toolPermission").is_none(), "toolPermission must be gone");
        assert!(v.get("allowNonWorkspaceAccess").is_none(), "allowNonWorkspaceAccess must be gone");
        assert_eq!(v.get("model").and_then(|x| x.as_str()), Some("gemini-3-pro"));
        let allow = v
            .get("permissions")
            .and_then(|p| p.get("allow"))
            .and_then(|a| a.as_array())
            .cloned()
            .unwrap_or_default();
        assert_eq!(allow.len(), 1, "only the foreign rule remains: {allow:?}");
        assert_eq!(allow[0].as_str(), Some("command(git status)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn antigravity_seed_is_idempotent_and_noop_without_file() {
        let dir = seed_test_dir("idem");
        let settings = dir.join("antigravity-acp").join("settings.json");
        assert!(seed_antigravity_settings(&settings, true).expect("seed"));
        assert!(!seed_antigravity_settings(&settings, true).expect("re-seed"), "second seed must be a no-op");
        // Ask mode on a clean profile: no file, and it should not be created.
        let dir2 = seed_test_dir("idem-ask");
        let settings2 = dir2.join("antigravity-acp").join("settings.json");
        assert!(!seed_antigravity_settings(&settings2, false).expect("unseed noop"));
        assert!(!settings2.exists(), "unseed on a clean profile must not create the file");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn antigravity_seed_refuses_broken_json_without_clobbering() {
        let dir = seed_test_dir("broken");
        let settings = dir.join("antigravity-acp").join("settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, "{ not json").unwrap();
        assert!(seed_antigravity_settings(&settings, true).is_err());
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{ not json", "broken file must stay untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn antigravity_app_data_dir_resolution_matches_spawn_args() {
        let profile = std::path::Path::new("C:\\profiles\\acc-1");
        let args = vec![
            "acp".to_string(),
            "--gemini-dir=C:\\profiles\\acc-1".to_string(),
            "--app-data-dir=antigravity-acp".to_string(),
        ];
        let resolved = antigravity_app_data_dir(profile, &args).expect("relative dir");
        assert!(resolved.ends_with("antigravity-acp"));
        assert!(resolved.starts_with(profile));

        let args_space = vec!["acp".to_string(), "--app-data-dir".to_string(), "custom-data".to_string()];
        let resolved = antigravity_app_data_dir(profile, &args_space).expect("space-separated form");
        assert!(resolved.ends_with("custom-data"));

        let abs = if cfg!(windows) { "C:\\abs\\data" } else { "/abs/data" };
        let args_abs = vec![format!("--app-data-dir={abs}")];
        assert_eq!(antigravity_app_data_dir(profile, &args_abs), Some(std::path::PathBuf::from(abs)));

        assert!(antigravity_app_data_dir(profile, &["acp".to_string()]).is_none(), "no flag — no guessing");
    }

    #[test]
    fn antigravity_turbo_enabled_only_for_permissive_modes() {
        assert!(antigravity_turbo_enabled(DevinMode::Bypass));
        assert!(antigravity_turbo_enabled(DevinMode::AcceptEdits));
        assert!(antigravity_turbo_enabled(DevinMode::Smart));
        assert!(!antigravity_turbo_enabled(DevinMode::Ask));
        assert!(!antigravity_turbo_enabled(DevinMode::Plan));
    }
}

#[cfg(test)]
mod offload_integration_tests {
    use super::*;
    use crate::types::NormalizedMessage;
    use std::io::{BufRead as StdBufRead, Write as StdWrite};

    fn write_json_line(stdout: &mut impl StdWrite, value: Value) {
        let mut line = value.to_string();
        line.push('\n');
        let _ = stdout.write_all(line.as_bytes());
        let _ = stdout.flush();
    }

    fn write_child_response(stdout: &mut impl StdWrite, id: Value, result: Value) {
        write_json_line(stdout, json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    /// Auxiliary entry point in the test binary: with the env variable set,
    /// the process acts as a minimal ACP agent that dumps every session/prompt
    /// params object as one JSON line into the events file and completes the
    /// turn immediately.
    #[test]
    fn fake_acp_dump_child() {
        if std::env::var("AI_PROXY_FAKE_ACP_DUMP_CHILD").is_err() {
            return;
        }
        let events_path = std::env::var("AI_PROXY_FAKE_ACP_EVENTS").unwrap_or_default();
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();

        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            let method = msg.get("method").and_then(|v| v.as_str());
            let id = msg.get("id").cloned();
            match method {
                Some("initialize") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({ "protocolVersion": 1, "authMethods": [] }));
                    }
                }
                Some("session/new") => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({
                            "sessionId": "fake-session",
                            "configOptions": []
                        }));
                    }
                }
                Some("session/prompt") => {
                    if let Some(params) = msg.get("params") {
                        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&events_path) {
                            let _ = writeln!(file, "PROMPT {params}");
                            let _ = file.flush();
                        }
                    }
                    if let Some(sid) = msg
                        .get("params")
                        .and_then(|p| p.get("sessionId"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                    {
                        let chunk = |text: &str| {
                            json!({
                                "jsonrpc": "2.0",
                                "method": "session/update",
                                "params": {
                                    "sessionId": sid,
                                    "update": {
                                        "sessionUpdate": "agent_message_chunk",
                                        "content": { "type": "text", "text": text }
                                    }
                                }
                            })
                        };
                        if std::env::var("AI_PROXY_FAKE_ACP_BREAKS").is_ok() {
                            // Status text, a tool round, then more text — the
                            // shape that used to arrive glued into one blob.
                            write_json_line(&mut stdout, chunk("First status."));
                            write_json_line(&mut stdout, json!({
                                "jsonrpc": "2.0",
                                "method": "session/update",
                                "params": {
                                    "sessionId": sid,
                                    "update": {
                                        "sessionUpdate": "tool_call",
                                        "toolCallId": "t1",
                                        "title": "Run tests",
                                        "status": "in_progress"
                                    }
                                }
                            }));
                            write_json_line(&mut stdout, json!({
                                "jsonrpc": "2.0",
                                "method": "session/update",
                                "params": {
                                    "sessionId": sid,
                                    "update": {
                                        "sessionUpdate": "tool_call_update",
                                        "toolCallId": "t1",
                                        "status": "completed"
                                    }
                                }
                            }));
                            write_json_line(&mut stdout, chunk("Second status."));
                            write_json_line(&mut stdout, chunk(" Continues."));
                        } else {
                            write_json_line(&mut stdout, chunk("done"));
                        }
                    }
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({ "stopReason": "end_turn" }));
                    }
                }
                _ => {
                    if let Some(id) = id {
                        write_child_response(&mut stdout, id, json!({}));
                    }
                }
            }
        }
    }

    async fn run_dump_turn(kind: BackendKind) -> String {
        run_dump_turn_with(kind, &[]).await.0
    }

    async fn run_dump_turn_with(kind: BackendKind, extra_env: &[(&str, &str)]) -> (String, crate::types::TurnResult) {
        let mut env = HashMap::new();
        env.insert("AI_PROXY_FAKE_ACP_DUMP_CHILD".to_string(), Some("1".to_string()));
        for (k, v) in extra_env {
            env.insert((*k).to_string(), Some((*v).to_string()));
        }
        let events_path = std::env::temp_dir()
            .join(format!("ai-proxy-acp-dump-{}.log", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .to_string();
        env.insert("AI_PROXY_FAKE_ACP_EVENTS".to_string(), Some(events_path.clone()));

        let exe = std::env::current_exe().expect("current test executable");
        let cfg = AcpEndpointConfig {
            key: format!("dump-{kind:?}"),
            kind,
            label: "Dump ACP".into(),
            executable: exe.to_string_lossy().to_string(),
            args: vec![
                "--nocapture".into(),
                "--exact".into(),
                "acp_client::offload_integration_tests::fake_acp_dump_child".into(),
            ],
            env_overrides: env,
            auth_method_ids: Vec::new(),
            supports_close_session: false,
            close_force_meta: false,
            qualified_prefix: "fake.".into(),
            description_prefix: "Fake".into(),
            opencode_filter: None,
            kilo_filter: None,
            discovery_cwd: None,
            identity_profile_dir: None,
        };

        let app_settings = AppSettings {
            startup_timeout_ms: 5_000,
            request_timeout_ms: 5_000,
            ..Default::default()
        };
        let settings = Arc::new(RwLock::new(app_settings));
        let log: LogFn = Arc::new(|_, _, _| {});
        let backend = AcpBackend::new(cfg, settings, log);
        backend.models.write().await.push(RawModelEntry {
            id: "fake-model".into(),
            name: "Fake Model".into(),
            supports_images: true,
            description: None,
            supported_efforts: Vec::new(),
            effort_wire_values: HashMap::new(),
            default_effort: None,
            supported_speeds: Vec::new(),
        });

        let big_system = format!("system-rule-{}", "x".repeat(6_000));
        let req = UnifiedTurnRequest {
            model: Some("fake-model".into()),
            system: big_system.clone(),
            messages: vec![
                NormalizedMessage {
                    role: "user".into(),
                    text: "first question".into(),
                    images: Vec::new(),
                    ..Default::default()
                },
                NormalizedMessage {
                    role: "assistant".into(),
                    text: "first answer".into(),
                    images: Vec::new(),
                    ..Default::default()
                },
                NormalizedMessage {
                    role: "user".into(),
                    text: "second question".into(),
                    images: Vec::new(),
                    ..Default::default()
                },
            ],
            requested_effort: None,
            thinking_disabled: false,
            thinking_budget: None,
            requested_speed: None,
            cwd: Some(std::env::temp_dir().to_string_lossy().to_string()),
            ..Default::default()
        };
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            backend.run_turn("fake-model", &req, None, None),
        )
        .await
        .expect("turn did not finish");
        let result = outcome.expect("turn failed");
        backend.shutdown().await;

        (std::fs::read_to_string(&events_path).unwrap_or_default(), result)
    }

    fn prompt_params(events: &str) -> Value {
        let line = events
            .lines()
            .find(|l| l.starts_with("PROMPT "))
            .expect("session/prompt was never sent");
        serde_json::from_str(line.trim_start_matches("PROMPT ")).expect("prompt params are not JSON")
    }

    #[tokio::test]
    async fn verified_backend_offloads_large_fresh_replay_to_resource_link() {
        let events = run_dump_turn(BackendKind::Devin).await;
        let params = prompt_params(&events);
        let blocks = params
            .get("prompt")
            .and_then(|v| v.as_array())
            .expect("prompt blocks missing");

        let link = blocks
            .iter()
            .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("resource_link"))
            .expect("verified backend must offload the replay into a resource_link");
        let uri = link.get("uri").and_then(|v| v.as_str()).unwrap_or_default();
        assert!(uri.starts_with("file:///"), "resource link must be a file uri: {uri}");
        assert!(uri.ends_with(".txt"), "resource link must point at the txt file: {uri}");

        let text_block = blocks
            .iter()
            .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .expect("inline text block missing");
        let text = text_block.get("text").and_then(|v| v.as_str()).unwrap_or_default();
        assert!(text.contains("second question"), "the live user message stays inline: {text}");
        assert!(
            text.contains("attached file"),
            "the inline text must tell the agent to read the attachment: {text}"
        );
        assert!(
            !text.contains("system-rule-"),
            "the bulky system instructions must not be inlined when offloaded"
        );
        assert!(
            !text.contains("first question"),
            "the history replay must not be inlined when offloaded"
        );
    }

    #[tokio::test]
    async fn unverified_backend_keeps_replay_inline() {
        let events = run_dump_turn(BackendKind::Custom).await;
        let params = prompt_params(&events);
        let blocks = params
            .get("prompt")
            .and_then(|v| v.as_array())
            .expect("prompt blocks missing");
        assert!(
            blocks
                .iter()
                .all(|b| b.get("type").and_then(|t| t.as_str()) != Some("resource_link")),
            "unverified backend must not receive resource links: {blocks:?}"
        );
        let text = blocks
            .iter()
            .find(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .and_then(|b| b.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        assert!(text.contains("system-rule-"), "system instructions stay inline");
        assert!(text.contains("[User]\nfirst question"), "history stays inline");
        assert!(text.contains("[Assistant]\nfirst answer"), "assistant turns stay inline");
        assert!(text.contains("[User]\nsecond question"), "final user message keeps its label inline");
    }

    #[tokio::test]
    async fn agent_statuses_are_separated_by_paragraph_breaks() {
        let (_events, result) =
            run_dump_turn_with(BackendKind::Devin, &[("AI_PROXY_FAKE_ACP_BREAKS", "1")]).await;
        assert_eq!(
            result.assistant_text,
            "First status.\n\nSecond status. Continues.",
            "text around a tool round must not glue together"
        );
    }

    #[test]
    fn file_uri_for_path_encodes_windows_and_unix_paths() {
        if cfg!(windows) {
            let p = std::path::Path::new("C:\\Users\\John Smith\\AppData\\Local\\Temp\\ai-proxy-replay\\replay-ab.txt");
            assert_eq!(
                file_uri_for_path(p),
                "file:///C:/Users/John%20Smith/AppData/Local/Temp/ai-proxy-replay/replay-ab.txt"
            );
        } else {
            let p = std::path::Path::new("/tmp/ai-proxy-replay/replay-ab.txt");
            assert_eq!(file_uri_for_path(p), "file:///tmp/ai-proxy-replay/replay-ab.txt");
        }
    }
}
