use crate::acp_client::{hash_system, message_fingerprint, LogFn, StreamEvent, StreamSink};
use crate::activity::ToolActivityTracker;
use crate::cancel::CancelToken;
use crate::models::{
    infer_max_input_tokens, normalize_effort_value, resolve_speed, resolve_thought_level,
    to_gateway_model_id,
};
use crate::types::{
    AppSettings, BackendHealthStatus, BackendKind, BackendModelEntry, DevinMode, RawModelEntry,
    SpeedMode, TurnResult, TurnUsage, UnifiedTurnRequest,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{oneshot, Mutex, RwLock};

struct CodexInner {
    child: Option<Child>,
    stdin: Option<Box<dyn AsyncWrite + Unpin + Send>>,
    initialized: bool,
}

#[derive(Clone)]
struct ThreadRecord {
    thread_id: String,
    cwd: String,
    system_hash: String,
    fingerprints: Vec<String>,
    busy: bool,
    last_used_ms: u64,
}

struct TurnState {
    turn_id: Option<String>,
    assistant_text: String,
    thinking_text: String,
    commentary_items: HashSet<String>,
    /// Source of the last thought (reasoning/commentary item). Each such
    /// item — a finished status or section: when the next one begins,
    /// without a separator its text is glued to the previous one into a single sentence
    /// («there. There is a folder»), and the client's markdown renderer can no longer split it apart.
    last_thinking_source: Option<String>,
    tool_activity: ToolActivityTracker,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    measured: bool,
    sink: Option<StreamSink>,
    done_tx: Option<oneshot::Sender<Result<(), String>>>,
}

/// Separator before a new reasoning section. A single \n in markdown
/// collapses into a space or is dropped entirely, so the paragraph boundary —
/// a blank line; missing newlines are padded up to \n\n.
fn thinking_break(existing: &str) -> &'static str {
    if existing.is_empty() || existing.ends_with("\n\n") {
        ""
    } else if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    }
}

fn push_thinking(active: &mut TurnState, text: &str) {
    if text.is_empty() {
        return;
    }
    active.thinking_text.push_str(text);
    if let Some(s) = &active.sink {
        let _ = s.send(StreamEvent::Thinking(text.to_string()));
    }
}

/// Switches the active reasoning source: when the item changes it inserts
/// a paragraph boundary so statuses of different steps don't get glued together.
fn switch_thinking_source(active: &mut TurnState, key: &str) {
    if key.is_empty() || active.last_thinking_source.as_deref() == Some(key) {
        return;
    }
    let br = thinking_break(&active.thinking_text);
    if !br.is_empty() {
        push_thinking(active, br);
    }
    active.last_thinking_source = Some(key.to_string());
}

pub struct CodexBackend {
    pub executable: String,
    pub key: String,
    pub label: String,
    pub qualified_prefix: String,
    pub env_overrides: HashMap<String, Option<String>>,
    /// Configurable account profile directory for rotating machine-identity.
    pub identity_profile_dir: Option<std::path::PathBuf>,
    settings: Arc<RwLock<AppSettings>>,
    log: LogFn,
    proc_state: Arc<Mutex<CodexInner>>,
    ready_lock: Arc<Mutex<()>>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    models: Arc<RwLock<Vec<RawModelEntry>>>,
    threads: Arc<Mutex<HashMap<String, ThreadRecord>>>,
    active_turns: Arc<Mutex<HashMap<String, TurnState>>>,
    warmup_lock: Arc<Mutex<()>>,
    last_error: Arc<RwLock<Option<String>>>,
    stopping: AtomicBool,
    last_msg_ms: Arc<AtomicU64>,
    tools_in_flight: Arc<AtomicUsize>,
    running_tools: Arc<Mutex<HashMap<String, ()>>>,
}

/// While the tool is running (build, tests, a long command), Codex
/// is legitimately silent. The silence limit for this duration is no less than half an hour.
const TOOL_IDLE_FLOOR_MS: u64 = 30 * 60_000;

fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

fn map_codex_sandbox(mode: DevinMode) -> (&'static str, &'static str) {
    match mode {
        DevinMode::Ask => ("read-only", "on-request"),
        DevinMode::Plan => ("read-only", "never"),
        DevinMode::AcceptEdits | DevinMode::Smart => ("workspace-write", "never"),
        DevinMode::Bypass => ("danger-full-access", "never"),
    }
}

/// Where the home Codex directory actually points for the spawned process:
/// explicit CODEX_HOME from overrides, then inherited from the app's environment,
/// otherwise `<home>/.codex`, accounting for home-isolation of managed accounts.
fn effective_codex_home(env_overrides: &HashMap<String, Option<String>>) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    match env_overrides.get("CODEX_HOME") {
        Some(Some(v)) if !v.trim().is_empty() => return Some(PathBuf::from(v)),
        Some(_) => {}
        None => {
            if let Some(v) = std::env::var_os("CODEX_HOME") {
                if !v.is_empty() {
                    return Some(PathBuf::from(v));
                }
            }
        }
    }
    let pick_home = |key: &str| match env_overrides.get(key) {
        Some(Some(v)) if !v.trim().is_empty() => Some(PathBuf::from(v)),
        Some(_) => None,
        None => std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from),
    };
    let base = pick_home("USERPROFILE")
        .or_else(|| pick_home("HOME"))
        .or_else(dirs::home_dir)?;
    Some(base.join(".codex"))
}

/// Minimal parse of Codex config.toml: top-level `model_provider` and
/// `base_url` of its `[model_providers.<name>]` section. A full TOML parser
/// is not needed — exactly two keys matter; on any ambiguity we honestly
/// return None (same behavior as before, no override).
fn parse_codex_provider_base_url(config_text: &str) -> Option<(String, String)> {
    fn unquote(v: &str) -> Option<String> {
        let v = v.trim();
        if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
            Some(v[1..v.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\"))
        } else if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
            Some(v[1..v.len() - 1].to_string())
        } else {
            None
        }
    }
    fn strip_comment(line: &str) -> &str {
        let mut in_dq = false;
        let mut in_sq = false;
        let mut prev = '\0';
        for (i, c) in line.char_indices() {
            match c {
                '"' if !in_sq && prev != '\\' => in_dq = !in_dq,
                '\'' if !in_dq => in_sq = !in_sq,
                '#' if !in_dq && !in_sq => return &line[..i],
                _ => {}
            }
            prev = c;
        }
        line
    }

    let mut provider: Option<String> = None;
    let mut section = String::new();
    let mut base_urls: HashMap<String, String> = HashMap::new();
    for raw in config_text.lines() {
        let line = strip_comment(raw).trim().to_string();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = line.trim_matches(|c| c == '[' || c == ']').trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        let value = value.trim();
        if section.is_empty() && key == "model_provider" {
            provider = unquote(value);
            continue;
        }
        if let Some(name) = section.strip_prefix("model_providers.") {
            if key == "base_url" {
                if let Some(url) = unquote(value) {
                    let name = name.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
                    base_urls.insert(name, url);
                }
            }
        }
    }
    let provider = provider?;
    let url = base_urls.get(&provider).cloned()?;
    Some((provider, url))
}

/// Port, if the URL points to loopback (127.0.0.1 / localhost / ::1).
fn loopback_url_port(url: &str) -> Option<u16> {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = after_scheme.split('/').next()?;
    let (host, port_s) = if authority.starts_with('[') {
        let end = authority.find(']')?;
        let host = &authority[..=end];
        let port_s = authority[end + 1..].strip_prefix(':')?;
        (host, port_s)
    } else {
        let (host, port_s) = authority.rsplit_once(':')?;
        (host, port_s)
    };
    let host_l = host.to_lowercase();
    let loopback = host_l == "127.0.0.1" || host_l == "localhost" || host_l == "::1" || host_l == "[::1]";
    if !loopback {
        return None;
    }
    port_s.trim().parse::<u16>().ok()
}

/// If the Codex profile config routes the provider back to the proxy itself
/// (the user deliberately routed interactive Codex through AI-Proxy),
/// the backend self-loops: model/list and all turns return to the proxy, not to
/// OpenAI. Returns the name of the self-looping provider so the backend process
/// can be surgically switched to direct `openai` — the user's interactive config
/// is left untouched in the meantime.
fn detect_upstream_loop(codex_home: &std::path::Path, proxy_ports: &[u16]) -> Option<String> {
    let config = std::fs::read_to_string(codex_home.join("config.toml")).ok()?;
    let (provider, base_url) = parse_codex_provider_base_url(&config)?;
    let port = loopback_url_port(&base_url)?;
    if proxy_ports.contains(&port) {
        Some(provider)
    } else {
        None
    }
}

impl CodexBackend {
    #[allow(dead_code)]
    pub fn new(executable: String, settings: Arc<RwLock<AppSettings>>, log: LogFn) -> Arc<Self> {
        Self::new_with_profile(executable, "codex".into(), "Codex".into(), "codex.".into(), HashMap::new(), None, settings, log)
    }

    pub fn new_with_profile(
        executable: String,
        key: String,
        label: String,
        qualified_prefix: String,
        env_overrides: HashMap<String, Option<String>>,
        identity_profile_dir: Option<std::path::PathBuf>,
        settings: Arc<RwLock<AppSettings>>,
        log: LogFn,
    ) -> Arc<Self> {
        Arc::new(Self {
            executable,
            key,
            label,
            qualified_prefix,
            env_overrides,
            identity_profile_dir,
            settings,
            log,
            proc_state: Arc::new(Mutex::new(CodexInner {
                child: None,
                stdin: None,
                initialized: false,
            })),
            ready_lock: Arc::new(Mutex::new(())),
            next_id: AtomicU64::new(1),
            pending: Arc::new(Mutex::new(HashMap::new())),
            models: Arc::new(RwLock::new(Vec::new())),
            threads: Arc::new(Mutex::new(HashMap::new())),
            active_turns: Arc::new(Mutex::new(HashMap::new())),
            warmup_lock: Arc::new(Mutex::new(())),
            last_error: Arc::new(RwLock::new(None)),
            stopping: AtomicBool::new(false),
            last_msg_ms: Arc::new(AtomicU64::new(0)),
            tools_in_flight: Arc::new(AtomicUsize::new(0)),
            running_tools: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub async fn is_ready(&self) -> bool {
        let g = self.proc_state.lock().await;
        g.initialized && g.stdin.is_some()
    }

    pub async fn active_session_count(&self) -> usize {
        self.threads.lock().await.len()
    }

    async fn ensure_ready(self: &Arc<Self>) -> Result<(), String> {
        if self.is_ready().await {
            return Ok(());
        }
        let _g = self.ready_lock.lock().await;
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
            "codex",
            &format!("Running {} app-server --listen stdio://", self.executable),
        );

        let mut cmd = crate::procenv::hidden_tokio_command(&self.executable);
        cmd.args(["app-server", "--listen", "stdio://"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Breaking the loop: if this profile's config routes Codex back to the
        // proxy itself, the backend must go to OpenAI directly — otherwise
        // model/list and turns re-import the proxy's own catalog instead of ChatGPT-plan models.
        {
            let (proxy_ports, codex_home) = {
                let s = self.settings.read().await;
                (
                    vec![s.anthropic_port, s.openai_port, s.router_proxy_port],
                    effective_codex_home(&self.env_overrides),
                )
            };
            if let Some(home) = codex_home {
                if let Some(provider) = detect_upstream_loop(&home, &proxy_ports) {
                    (self.log)(
                        "info",
                        "codex",
                        &format!(
                            "The profile routes provider «{provider}» back to the proxy — \
                             backend process is switched to direct openai, user config unchanged"
                        ),
                    );
                    cmd.args(["-c", "model_provider=\"openai\""]);
                }
            }
        }
        for (k, v_opt) in &self.env_overrides {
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
                    crate::net::resolve_provider_proxy(&self.key, &s.provider_proxies, s.proxy_url.as_deref())
                        .map(str::to_string),
                    crate::net::resolve_identity_mode(&self.key, &s.provider_proxies),
                )
            };
            crate::net::apply_proxy_env(&mut cmd, proxy.as_deref(), &self.env_overrides);
            if spoof_identity {
                if let Some(dir) = &self.identity_profile_dir {
                    let rotated = crate::accounts::enforce_stable_profile_identity(dir);
                    if rotated > 0 {
                        (self.log)(
                            "info",
                            "codex",
                            &format!("Identifier swap: stable machine-id: files updated: {rotated}"),
                        );
                    }
                }
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    format!("Failed to launch Codex: {}", crate::procenv::spawn_hint(&self.executable))
                } else {
                    format!("Failed to launch Codex: {e}")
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
            let settings = self.settings.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && settings.read().await.debug {
                        log("debug", "codex", trimmed);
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
                if let Ok(msg) = serde_json::from_str::<Value>(trimmed) {
                    this.last_msg_ms.store(now_ms(), Ordering::SeqCst);
                    this.handle_incoming(msg).await;
                }
            }
            this.handle_exit("Codex stdout closed").await;
        });

        self.rpc_request(
            "initialize",
            json!({
                "clientInfo": { "name": "ai-proxy-desktop", "title": "AI Proxy", "version": "0.1.0" },
                "capabilities": { "experimentalApi": true }
            }),
            startup_ms,
        )
        .await?;

        self.proc_state.lock().await.initialized = true;
        Ok(())
    }

    async fn handle_incoming(&self, msg: Value) {
        let id = msg.get("id").and_then(|v| v.as_u64());
        let method = msg.get("method").and_then(|v| v.as_str());

        if let (Some(req_id), None) = (id, method) {
            if let Some(tx) = self.pending.lock().await.remove(&req_id) {
                if let Some(err) = msg.get("error") {
                    let m = err.get("message").and_then(|x| x.as_str()).unwrap_or("Codex RPC error");
                    let _ = tx.send(Err(m.to_string()));
                } else {
                    let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(json!({}))));
                }
            }
            return;
        }

        if let (Some(req_id), Some(m)) = (id, method) {
            let allow = self.settings.read().await.mode != DevinMode::Ask;
            let result = match m {
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    json!({ "decision": if allow { "accept" } else { "decline" } })
                }
                "execCommandApproval" | "applyPatchApproval" => {
                    json!({ "decision": if allow { "approved" } else { "denied" } })
                }
                "item/tool/requestUserInput" => json!({ "answers": {} }),
                "mcpServer/elicitation/request" => json!({ "action": "decline" }),
                _ => json!({}),
            };
            let reply = format!("{}\n", json!({ "jsonrpc": "2.0", "id": req_id, "result": result }));
            if let Some(stdin) = self.proc_state.lock().await.stdin.as_mut() {
                let _ = stdin.write_all(reply.as_bytes()).await;
            }
            return;
        }

        if let Some(m) = method {
            let params = msg.get("params").cloned().unwrap_or(json!({}));
            self.handle_notification(m, &params).await;
        }
    }

    async fn track_tool_item(&self, method: &str, params: &Value) {
        if method != "item/started" && method != "item/completed" {
            return;
        }
        let Some(item) = params.get("item") else {
            return;
        };
        let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if item_type.is_empty() || item_type == "agentMessage" || item_type == "reasoning" {
            return;
        }
        let key = item
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or(item_type)
            .to_string();
        let mut map = self.running_tools.lock().await;
        if method == "item/started" {
            map.insert(key, ());
        } else {
            map.remove(&key);
        }
        self.tools_in_flight.store(map.len(), Ordering::SeqCst);
    }

    async fn handle_notification(&self, method: &str, params: &Value) {
        self.track_tool_item(method, params).await;
        let Some(thread_id) = params.get("threadId").and_then(|v| v.as_str()) else {
            return;
        };
        let show_tools = self.settings.read().await.show_tools;
        let backend_label = self.label.clone();
        let mut turns = self.active_turns.lock().await;
        let Some(active) = turns.get_mut(thread_id) else {
            return;
        };

        match method {
            "turn/started" => {
                if let Some(tid) = params.get("turn").and_then(|t| t.get("id")).and_then(|v| v.as_str()) {
                    active.turn_id = Some(tid.to_string());
                }
            }
            "item/reasoning/summaryPartAdded" => {
                // summary-part boundary: paragraph separator, but not at the start
                // of the stream — otherwise the first section opens with an empty line.
                let br = thinking_break(&active.thinking_text);
                if !br.is_empty() {
                    push_thinking(active, br);
                }
                let key = format!("rs:{}", params.get("itemId").and_then(|v| v.as_str()).unwrap_or(""));
                active.last_thinking_source = Some(key);
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                if let Some(delta) = params.get("delta").and_then(|v| v.as_str()) {
                    let key = format!("rs:{}", params.get("itemId").and_then(|v| v.as_str()).unwrap_or(""));
                    switch_thinking_source(active, &key);
                    push_thinking(active, delta);
                }
            }
            "item/agentMessage/delta" => {
                if let Some(delta) = params.get("delta").and_then(|v| v.as_str()) {
                    let item_id = params.get("itemId").and_then(|v| v.as_str()).unwrap_or("");
                    if !item_id.is_empty() && active.commentary_items.contains(item_id) {
                        switch_thinking_source(active, item_id);
                        push_thinking(active, delta);
                    } else {
                        active.assistant_text.push_str(delta);
                        if let Some(s) = &active.sink {
                            let _ = s.send(StreamEvent::Text(delta.to_string()));
                        }
                    }
                }
            }
            "item/commandExecution/outputDelta" | "item/fileChange/outputDelta" => {
                if show_tools != crate::types::ShowToolsMode::None {
                    let item_id = params.get("itemId").and_then(|v| v.as_str()).unwrap_or("");
                    if let Some(delta) = params.get("delta").and_then(|v| v.as_str()) {
                        active.tool_activity.note_codex_output(item_id, delta);
                    }
                }
            }
            "item/mcpToolCall/progress" => {
                if show_tools != crate::types::ShowToolsMode::None {
                    let item_id = params.get("itemId").and_then(|v| v.as_str()).unwrap_or("");
                    if let Some(message) = params.get("message").and_then(|v| v.as_str()) {
                        if let Some(line) = active.tool_activity.codex_progress_line(&backend_label, item_id, message) {
                            if show_tools == crate::types::ShowToolsMode::Text {
                                active.assistant_text.push_str(&line);
                                if let Some(s) = &active.sink {
                                    let _ = s.send(StreamEvent::Text(line));
                                }
                            } else {
                                push_thinking(active, &line);
                            }
                        }
                    }
                }
            }
            "item/started" | "item/completed" => {
                if let Some(item) = params.get("item") {
                    let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    let item_id = item.get("id").and_then(|v| v.as_str()).unwrap_or(item_type);
                    if item_type == "agentMessage" {
                        if item.get("phase").and_then(|v| v.as_str()) == Some("commentary") {
                            active.commentary_items.insert(item_id.to_string());
                        } else if method == "item/completed" && active.assistant_text.is_empty() {
                            if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
                                active.assistant_text = txt.to_string();
                                if let Some(s) = &active.sink {
                                    let _ = s.send(StreamEvent::Text(txt.to_string()));
                                }
                            }
                        }
                    } else if show_tools != crate::types::ShowToolsMode::None
                        && matches!(
                            item_type,
                            "commandExecution" | "fileChange" | "mcpToolCall" | "webSearch" | "dynamicToolCall"
                        )
                    {
                        if let Some(line) = active.tool_activity.codex_tool_line(&backend_label, item, method == "item/started") {
                            if show_tools == crate::types::ShowToolsMode::Text {
                                active.assistant_text.push_str(&line);
                                if let Some(s) = &active.sink {
                                    let _ = s.send(StreamEvent::Text(line));
                                }
                            } else {
                                push_thinking(active, &line);
                            }
                        }
                    }
                }
            }
            "thread/tokenUsage/updated" => {
                if let Some(total) = params.get("tokenUsage").and_then(|t| t.get("total")) {
                    let inp = total.get("inputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let out = total.get("outputTokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    let cached = total
                        .get("cachedInputTokens")
                        .or_else(|| {
                            total
                                .get("inputTokensDetails")
                                .and_then(|d| d.get("cachedTokens"))
                        })
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    active.input_tokens = inp;
                    active.output_tokens = out;
                    active.cache_read_tokens = cached;
                    active.measured = true;
                    if let Some(s) = &active.sink {
                        let _ = s.send(StreamEvent::Usage {
                            input_tokens: inp,
                            output_tokens: out,
                            cache_read_tokens: cached,
                            acu: 0.0,
                        });
                    }
                }
            }
            "turn/completed" => {
                let turn = params.get("turn");
                let cid = turn.and_then(|t| t.get("id")).and_then(|v| v.as_str());
                if let (Some(expected), Some(actual)) = (&active.turn_id, cid) {
                    if expected != actual {
                        return;
                    }
                }
                let status = turn.and_then(|t| t.get("status")).and_then(|v| v.as_str()).unwrap_or("completed");
                if let Some(tx) = active.done_tx.take() {
                    if status == "failed" {
                        let msg = turn
                            .and_then(|t| t.get("error"))
                            .and_then(|e| e.get("message"))
                            .and_then(|m| m.as_str())
                            .unwrap_or("Codex turn failed");
                        let _ = tx.send(Err(msg.to_string()));
                    } else {
                        let _ = tx.send(Ok(()));
                    }
                }
            }
            _ => {}
        }
    }

    async fn handle_exit(&self, reason: &str) {
        {
            let mut st = self.proc_state.lock().await;
            st.stdin = None;
            st.initialized = false;
            if let Some(mut c) = st.child.take() {
                let _ = c.kill().await;
            }
        }
        self.threads.lock().await.clear();
        self.running_tools.lock().await.clear();
        self.tools_in_flight.store(0, Ordering::SeqCst);
        for (_, tx) in self.pending.lock().await.drain() {
            let _ = tx.send(Err(reason.to_string()));
        }
        for (_, mut turn) in self.active_turns.lock().await.drain() {
            if let Some(tx) = turn.done_tx.take() {
                let _ = tx.send(Err(reason.to_string()));
            }
        }
        if !self.stopping.load(Ordering::SeqCst) {
            (self.log)("warn", "codex", reason);
        }
    }

    async fn interrupt_active_turn(&self, thread_id: &str) {
        let turn_id = self
            .active_turns
            .lock()
            .await
            .get(thread_id)
            .and_then(|active| active.turn_id.clone());
        if let Some(tid) = turn_id {
            let _ = self
                .rpc_request(
                    "turn/interrupt",
                    json!({ "threadId": thread_id, "turnId": tid }),
                    5_000,
                )
                .await;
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
                return Err("Codex app-server is not running".to_string());
            };
            if let Err(e) = stdin.write_all(line.as_bytes()).await {
                self.pending.lock().await.remove(&id);
                return Err(e.to_string());
            }
        }

        match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("Codex RPC channel closed".to_string()),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!("Codex RPC \"{method}\" timeout {timeout_ms}ms"))
            }
        }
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
            let startup_ms = self.settings.read().await.startup_timeout_ms;
            let raw = self.rpc_request("model/list", json!({ "limit": 100 }), startup_ms).await?;
            let mut parsed = Vec::new();
            if let Some(arr) = raw.get("data").and_then(|v| v.as_array()) {
                for item in arr {
                    let Some(id) = item
                        .get("model")
                        .or_else(|| item.get("id"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                    else {
                        continue;
                    };
                    let display = item
                        .get("displayName")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&id)
                        .to_string();
                    let desc = item
                        .get("description")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    let supports_images = item
                        .get("inputModalities")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().any(|x| x.as_str() == Some("image")))
                        .unwrap_or(true);
                    let mut efforts = Vec::new();
                    let mut wire_map = HashMap::new();
                    if let Some(raw_effs) = item.get("supportedReasoningEfforts").and_then(|v| v.as_array()) {
                        for e in raw_effs {
                            if let Some(wire) = e.get("reasoningEffort").and_then(|v| v.as_str()) {
                                if let Some(norm) = normalize_effort_value(Some(wire)) {
                                    if !efforts.contains(&norm) {
                                        efforts.push(norm);
                                    }
                                    // First wire value wins: ultra normalizes to the same Max
                                    // as max, otherwise a later ultra would have erased the exact match
                                    // and the client would have asked for something stronger
                                    // than it chose.
                                    wire_map.entry(norm).or_insert_with(|| wire.to_string());
                                }
                            }
                        }
                    }
                    let mut speeds = vec![SpeedMode::Standard];
                    if let Some(raw_spd) = item.get("additionalSpeedTiers").and_then(|v| v.as_array()) {
                        for s in raw_spd {
                            match s.as_str() {
                                Some("fast") => speeds.push(SpeedMode::Fast),
                                Some("ultrafast") => speeds.push(SpeedMode::Ultrafast),
                                _ => {}
                            }
                        }
                    }
                    parsed.push(RawModelEntry {
                        id,
                        name: display,
                        supports_images,
                        description: desc,
                        supported_efforts: efforts,
                        effort_wire_values: wire_map,
                        default_effort: normalize_effort_value(
                            item.get("defaultReasoningEffort").and_then(|v| v.as_str()),
                        ),
                        supported_speeds: speeds,
                    });
                }
            }
            if !parsed.is_empty() {
                *self.models.write().await = parsed.clone();
            }
            *self.last_error.write().await = None;
            Ok(parsed)
        }
        .await;

        if let Err(ref e) = res {
            *self.last_error.write().await = Some(e.clone());
        }
        res
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        self.models
            .read()
            .await
            .iter()
            .map(|m| {
                let qid = format!("{}{}", self.qualified_prefix, m.id);
                let display = crate::models::strip_effort_display_noise(&crate::models::normalize_tier_display_name(&m.name));
                BackendModelEntry {
                    id: qid.clone(),
                    name: display.clone(),
                    display_name: display,
                    gateway_id: to_gateway_model_id(&qid),
                    supports_images: m.supports_images,
                    description: format!("ChatGPT: {}", m.id).chars().take(100).collect(),
                    backend_key: self.key.clone(),
                    backend_kind: BackendKind::Codex,
                    backend_label: self.label.clone(),
                    native_id: m.id.clone(),
                    qualified_id: qid,
                    brand: "openai".to_string(),
                    max_input_tokens: infer_max_input_tokens(&format!("{} {}", m.id, m.name)),
                    max_tokens: 64_000,
                    supported_efforts: m.supported_efforts.clone(),
                    supported_speeds: m.supported_speeds.clone(),
                    // ChatGPT-plan capacity is finite (weekly caps), not free:
                    // flex must treat it through the quota cost factor.
                    is_free: false,
                    context_inferred: true,
                }
            })
            .collect()
    }

    pub async fn get_status(&self) -> BackendHealthStatus {
        BackendHealthStatus {
            key: self.key.clone(),
            kind: BackendKind::Codex,
            label: self.label.clone(),
            ready: self.is_ready().await,
            models_count: self.models.read().await.len(),
            active_sessions: self.active_session_count().await,
            error: self.last_error.read().await.clone(),
            executable: Some(self.executable.clone()),
            available: std::path::Path::new(&self.executable).exists(),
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
            let _ = self.warm_up(false).await;
        } else {
            self.ensure_ready().await?;
        }

        let settings = self.settings.read().await.clone();
        let cwd = req.cwd.clone().unwrap_or_else(|| settings.cwd.clone());
        let sys_hash = hash_system(&req.system);
        let fingerprints: Vec<String> = req
            .messages
            .iter()
            .map(|m| message_fingerprint(&m.role, &m.flattened_text(), m.images.len()))
            .collect();

        let model_rec = self
            .models
            .read()
            .await
            .iter()
            .find(|m| m.id == native_model_id)
            .cloned()
            .unwrap_or_else(|| RawModelEntry {
                id: native_model_id.to_string(),
                name: native_model_id.to_string(),
                supports_images: true,
                description: None,
                supported_efforts: Vec::new(),
                effort_wire_values: HashMap::new(),
                default_effort: None,
                supported_speeds: Vec::new(),
            });

        let target_effort = resolve_thought_level(
            req.requested_effort,
            None,
            req.thinking_disabled,
            req.thinking_budget,
            settings.thought_level.or(model_rec.default_effort),
            &model_rec.supported_efforts,
        );
        let effort_wire = target_effort.map(|e| {
            model_rec
                .effort_wire_values
                .get(&e)
                .cloned()
                .unwrap_or_else(|| e.as_str().to_string())
        });
        let target_speed = resolve_speed(req.requested_speed, settings.speed, &model_rec.supported_speeds);

        let matched_tid = {
            let mut threads = self.threads.lock().await;
            let now = now_ms();
            let expired: Vec<String> = threads
                .iter()
                .filter(|(_, t)| !t.busy && now.saturating_sub(t.last_used_ms) > settings.idle_session_ttl_ms)
                .map(|(k, _)| k.clone())
                .collect();
            for k in expired {
                threads.remove(&k);
            }
            let mut best: Option<(String, usize)> = None;
            for (tid, t) in threads.iter() {
                if t.busy || t.cwd != cwd || t.system_hash != sys_hash {
                    continue;
                }
                let len = t.fingerprints.len();
                if len == 0 || len >= fingerprints.len() {
                    continue;
                }
                if t.fingerprints.iter().zip(fingerprints.iter()).all(|(a, b)| a == b) {
                    if best.as_ref().map(|(_, bl)| len > *bl).unwrap_or(true) {
                        best = Some((tid.clone(), len));
                    }
                }
            }
            best.map(|(id, _)| id)
        };

        let (mut thread, is_fresh) = if let Some(tid) = matched_tid {
            let mut threads = self.threads.lock().await;
            if let Some(t) = threads.get_mut(&tid) {
                t.busy = true;
                t.last_used_ms = now_ms();
                (t.clone(), false)
            } else {
                drop(threads);
                (self.start_thread(&model_rec.id, &cwd, &sys_hash, &req.system, &settings).await?, true)
            }
        } else {
            (self.start_thread(&model_rec.id, &cwd, &sys_hash, &req.system, &settings).await?, true)
        };

        let delta = if is_fresh {
            &req.messages[..]
        } else {
            &req.messages[thread.fingerprints.len()..]
        };

        let mut text_chunks = Vec::new();
        let mut images = Vec::new();
        if delta.len() == 1 && delta[0].role == "user" {
            let flat = delta[0].flattened_text();
            if !flat.is_empty() {
                text_chunks.push(flat);
            }
            images.extend(delta[0].images.clone());
        } else {
            for m in delta {
                let lbl = if m.role == "assistant" { "Assistant" } else { "User" };
                let flat = m.flattened_text();
                if !flat.is_empty() {
                    text_chunks.push(format!("[{lbl}]\n{flat}"));
                }
                images.extend(m.images.clone());
            }
        }
        if !images.is_empty() && !model_rec.supports_images {
            text_chunks.push(format!(
                "[{} image attachment(s) omitted because selected model does not support images]",
                images.len()
            ));
            images.clear();
        }
        let mut input = Vec::new();
        let combined = text_chunks.join("\n\n").trim().to_string();
        if !combined.is_empty() || images.is_empty() {
            let t = if combined.is_empty() { "Continue." } else { &combined };
            input.push(json!({ "type": "text", "text": t, "text_elements": [] }));
        }
        for img in images {
            input.push(json!({ "type": "image", "url": format!("data:{};base64,{}", img.mime_type, img.data) }));
        }

        let (done_tx, done_rx) = oneshot::channel();
        self.active_turns.lock().await.insert(
            thread.thread_id.clone(),
            TurnState {
                turn_id: None,
                assistant_text: String::new(),
                thinking_text: String::new(),
                commentary_items: HashSet::new(),
                last_thinking_source: None,
                tool_activity: ToolActivityTracker::new(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                measured: false,
                sink,
                done_tx: Some(done_tx),
            },
        );

        let mut turn_params = json!({
            "threadId": thread.thread_id,
            "input": input,
            "cwd": cwd,
            "model": model_rec.id,
            "summary": "auto"
        });
        if let Some(ew) = effort_wire {
            turn_params["effort"] = json!(ew);
        }
        if let Some(spd) = target_speed {
            if spd != SpeedMode::Standard {
                turn_params["serviceTierForTurn"] = json!(spd.as_str());
            }
        }

        self.last_msg_ms.store(now_ms(), Ordering::SeqCst);
        let start_fut = self.rpc_request("turn/start", turn_params, settings.startup_timeout_ms);
        tokio::pin!(start_fut);
        let start_res = if let Some(notify) = &cancel_notify {
            tokio::select! {
                res = &mut start_fut => res,
                _ = notify.cancelled() => {
                    self.interrupt_active_turn(&thread.thread_id).await;
                    self.active_turns.lock().await.remove(&thread.thread_id);
                    self.threads.lock().await.remove(&thread.thread_id);
                    return Err("Request cancelled by the user".to_string());
                }
            }
        } else {
            start_fut.await
        };

        if let Err(e) = start_res {
            self.active_turns.lock().await.remove(&thread.thread_id);
            self.threads.lock().await.remove(&thread.thread_id);
            return Err(e);
        }

        if let Ok(sr) = start_res {
            if let Some(tid) = sr.get("turn").and_then(|t| t.get("id")).and_then(|v| v.as_str()) {
                if let Some(a) = self.active_turns.lock().await.get_mut(&thread.thread_id) {
                    if a.turn_id.is_none() {
                        a.turn_id = Some(tid.to_string());
                    }
                }
            }
        }

        let wait_fut = {
            let last = self.last_msg_ms.clone();
            let tools = self.tools_in_flight.clone();
            let idle_ms = settings.request_timeout_ms;
            let mut done_rx = done_rx;
            async move {
                loop {
                    match tokio::time::timeout(std::time::Duration::from_millis(1_000), &mut done_rx).await {
                        Ok(Ok(r)) => return r,
                        Ok(Err(_)) => return Err("Codex turn channel closed".to_string()),
                        Err(_) => {
                            let busy = tools.load(Ordering::SeqCst);
                            let limit = if busy > 0 { idle_ms.max(TOOL_IDLE_FLOOR_MS) } else { idle_ms };
                            let silent = now_ms().saturating_sub(last.load(Ordering::SeqCst));
                            if silent >= limit {
                                let hint = if busy > 0 {
                                    format!(", the tool never completed within {} min", limit / 60_000)
                                } else {
                                    String::new()
                                };
                                return Err(format!(
                                    "Codex has been silent {} s{hint}: looks like it hung — try again",
                                    silent / 1000
                                ));
                            }
                        }
                    }
                }
            }
        };

        let outcome = if let Some(notify) = cancel_notify {
            tokio::select! {
                res = wait_fut => res,
                _ = notify.cancelled() => {
                    self.interrupt_active_turn(&thread.thread_id).await;
                    Err("Request cancelled by user".to_string())
                }
            }
        } else {
            wait_fut.await
        };

        let turn_state = self.active_turns.lock().await.remove(&thread.thread_id);
        self.running_tools.lock().await.clear();
        self.tools_in_flight.store(0, Ordering::SeqCst);
        match outcome {
            Ok(()) => {
                let st = turn_state.unwrap();
                let mut new_fps = fingerprints;
                new_fps.push(message_fingerprint("assistant", &st.assistant_text, 0));
                thread.fingerprints = new_fps;
                thread.busy = false;
                thread.last_used_ms = now_ms();
                self.threads.lock().await.insert(thread.thread_id.clone(), thread);

                let thinking_tokens = crate::pricing::estimate_tokens_from_chars(st.thinking_text.len());
                Ok(TurnResult {
                    model_id: model_rec.id,
                    stop_reason: "end_turn".to_string(),
                    usage: TurnUsage {
                        input_tokens: st.input_tokens,
                        output_tokens: st.output_tokens,
                        cache_read_tokens: st.cache_read_tokens,
                        thinking_tokens,
                        measured: st.measured,
                        acu: 0.0,
                    },
                    assistant_text: st.assistant_text,
                    thinking_text: st.thinking_text,
                    tool_calls: Vec::new(),
                    thinking_signature: None,
                })
            }
            Err(e) => {
                self.threads.lock().await.remove(&thread.thread_id);
                Err(e)
            }
        }
    }

    async fn start_thread(
        &self,
        model_id: &str,
        cwd: &str,
        sys_hash: &str,
        system_text: &str,
        settings: &AppSettings,
    ) -> Result<ThreadRecord, String> {
        let (sandbox, approval) = map_codex_sandbox(settings.mode);
        let mut params = json!({
            "model": model_id,
            "cwd": cwd,
            "approvalPolicy": approval,
            "sandbox": sandbox,
            "ephemeral": false
        });
        if !system_text.trim().is_empty() {
            params["developerInstructions"] = json!(system_text.trim());
        }
        let started = self
            .rpc_request("thread/start", params, settings.startup_timeout_ms)
            .await?;
        let tid = started
            .get("thread")
            .and_then(|t| t.get("id"))
            .and_then(|v| v.as_str())
            .ok_or("Codex thread/start missing thread.id")?
            .to_string();
        let rec = ThreadRecord {
            thread_id: tid.clone(),
            cwd: cwd.to_string(),
            system_hash: sys_hash.to_string(),
            fingerprints: Vec::new(),
            busy: true,
            last_used_ms: now_ms(),
        };
        self.threads.lock().await.insert(tid, rec.clone());
        Ok(rec)
    }

    pub async fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.threads.lock().await.clear();
        let mut st = self.proc_state.lock().await;
        st.stdin = None;
        st.initialized = false;
        if let Some(mut c) = st.child.take() {
            let _ = c.kill().await;
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::NormalizedMessage;
    use tokio::io::DuplexStream;
    use tokio::sync::mpsc;

    #[test]
    fn provider_base_url_parses_top_level_provider_and_section() {
        let config = r#"
model_provider = "aiproxy"
model = "claude-fable-acp-flex"

[model_providers.aiproxy]
base_url = "http://127.0.0.1:8788/v1" # comment doesn't get in the way
wire_api = "responses"

[model_providers.other]
base_url = "https://api.example.com/v1"
"#;
        let (provider, url) = parse_codex_provider_base_url(config).expect("parsed");
        assert_eq!(provider, "aiproxy");
        assert_eq!(url, "http://127.0.0.1:8788/v1");
    }

    #[test]
    fn provider_base_url_none_without_section_match() {
        let config = "model_provider = \"missing\"\n[model_providers.other]\nbase_url = \"http://127.0.0.1:8788/v1\"\n";
        assert!(parse_codex_provider_base_url(config).is_none());
        assert!(parse_codex_provider_base_url("").is_none());
    }

    #[test]
    fn provider_base_url_ignores_commented_keys() {
        let config = "# model_provider = \"decoy\"\nmodel_provider = \"real\"\n[model_providers.real]\nbase_url = \"http://localhost:8788/v1\"\n";
        let (provider, url) = parse_codex_provider_base_url(config).expect("parsed");
        assert_eq!(provider, "real");
        assert_eq!(url, "http://localhost:8788/v1");
    }

    #[tokio::test]
    async fn commentary_items_are_separated_by_paragraph_breaks() {
        let backend = test_backend();
        let (tx, _rx) = oneshot::channel();
        backend.active_turns.lock().await.insert(
            "thread-1".to_string(),
            TurnState {
                turn_id: None,
                assistant_text: String::new(),
                thinking_text: String::new(),
                commentary_items: HashSet::new(),
                last_thinking_source: None,
                tool_activity: ToolActivityTracker::new(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                measured: false,
                sink: None,
                done_tx: Some(tx),
            },
        );
        // Two commentary items — these are two different agent statuses. Previously their
        // deltas were glued together without any separator («there. There is a folder»),
        // and the client's markdown could no longer break them apart.
        backend
            .handle_incoming(json!({
                "method": "item/started",
                "params": { "threadId": "thread-1", "item": { "id": "c1", "type": "agentMessage", "phase": "commentary" } }
            }))
            .await;
        backend
            .handle_incoming(json!({
                "method": "item/agentMessage/delta",
                "params": { "threadId": "thread-1", "itemId": "c1", "delta": "First status." }
            }))
            .await;
        backend
            .handle_incoming(json!({
                "method": "item/started",
                "params": { "threadId": "thread-1", "item": { "id": "c2", "type": "agentMessage", "phase": "commentary" } }
            }))
            .await;
        backend
            .handle_incoming(json!({
                "method": "item/agentMessage/delta",
                "params": { "threadId": "thread-1", "itemId": "c2", "delta": "Second status." }
            }))
            .await;
        // a continuation of the same item doesn't add a separator
        backend
            .handle_incoming(json!({
                "method": "item/agentMessage/delta",
                "params": { "threadId": "thread-1", "itemId": "c2", "delta": " continues." }
            }))
            .await;
        let turns = backend.active_turns.lock().await;
        let st = turns.get("thread-1").unwrap();
        assert_eq!(st.thinking_text, "First status.\n\nSecond status. continues.");
    }

    #[test]
    fn loopback_port_detection() {
        assert_eq!(loopback_url_port("http://127.0.0.1:8788/v1"), Some(8788));
        assert_eq!(loopback_url_port("http://localhost:8787/v1"), Some(8787));
        assert_eq!(loopback_url_port("http://[::1]:8788/v1"), Some(8788));
        assert_eq!(loopback_url_port("https://api.openai.com/v1"), None);
        assert_eq!(loopback_url_port("http://192.168.1.5:8788/v1"), None);
        assert_eq!(loopback_url_port("http://127.0.0.1/v1"), None);
    }

    #[test]
    fn upstream_loop_detected_only_for_proxy_ports() {
        let dir = std::env::temp_dir().join(format!("aipx-loop-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "model_provider = \"aiproxy\"\n[model_providers.aiproxy]\nbase_url = \"http://127.0.0.1:8788/v1\"\n",
        )
        .unwrap();
        assert_eq!(
            detect_upstream_loop(&dir, &[8787, 8788, 8789]),
            Some("aiproxy".to_string())
        );
        // A different local port — not a loop: it may be an honest local server.
        assert!(detect_upstream_loop(&dir, &[1234]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upstream_loop_not_detected_for_remote_provider() {
        let dir = std::env::temp_dir().join(format!("aipx-loop-test-remote-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "model_provider = \"relay\"\n[model_providers.relay]\nbase_url = \"https://relay.example.com/v1\"\n",
        )
        .unwrap();
        assert!(detect_upstream_loop(&dir, &[8787, 8788]).is_none());
        // A missing config — also not a loop.
        let missing = dir.join("nope");
        assert!(detect_upstream_loop(&missing, &[8788]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct FakeCodexServer {
        task: tokio::task::JoinHandle<()>,
        turn_starts: mpsc::UnboundedReceiver<()>,
        interrupts: mpsc::UnboundedReceiver<Value>,
    }

    fn test_backend() -> Arc<CodexBackend> {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        CodexBackend::new("fake-codex".into(), settings, log)
    }

    async fn prepare_backend() -> (Arc<CodexBackend>, DuplexStream) {
        let backend = test_backend();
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

        let (backend_write, server_read) = tokio::io::duplex(8192);
        {
            let mut st = backend.proc_state.lock().await;
            st.stdin = Some(Box::new(backend_write));
            st.initialized = true;
        }
        (backend, server_read)
    }

    fn spawn_fake_server(
        backend: Arc<CodexBackend>,
        server_read: DuplexStream,
        delay_turn_start_response: bool,
    ) -> FakeCodexServer {
        let (turn_start_tx, turn_starts) = mpsc::unbounded_channel::<()>();
        let (interrupt_tx, interrupts) = mpsc::unbounded_channel::<Value>();
        let server_backend = backend.clone();
        let task = tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let id = msg.get("id").cloned();
                match method {
                    "thread/start" => {
                        if let Some(id) = id {
                            server_backend
                                .handle_incoming(json!({
                                    "id": id,
                                    "result": { "thread": { "id": "thread-1" } }
                                }))
                                .await;
                        }
                    }
                    "turn/start" => {
                        let _ = turn_start_tx.send(());
                        let thread_id = msg
                            .get("params")
                            .and_then(|p| p.get("threadId"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("thread-1")
                            .to_string();
                        server_backend
                            .handle_incoming(json!({
                                "method": "turn/started",
                                "params": {
                                    "threadId": thread_id,
                                    "turn": { "id": "turn-1" }
                                }
                            }))
                            .await;
                        if !delay_turn_start_response {
                            if let Some(id) = id {
                                server_backend
                                    .handle_incoming(json!({
                                        "id": id,
                                        "result": { "turn": { "id": "turn-1" } }
                                    }))
                                    .await;
                            }
                            server_backend
                                .handle_incoming(json!({
                                    "method": "item/agentMessage/delta",
                                    "params": {
                                        "threadId": thread_id,
                                        "itemId": "message-1",
                                        "delta": "working"
                                    }
                                }))
                                .await;
                        }
                    }
                    "turn/interrupt" => {
                        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                        let _ = interrupt_tx.send(params);
                        if let Some(id) = id {
                            server_backend
                                .handle_incoming(json!({ "id": id, "result": {} }))
                                .await;
                        }
                    }
                    _ => {
                        if let Some(id) = id {
                            server_backend
                                .handle_incoming(json!({ "id": id, "result": {} }))
                                .await;
                        }
                    }
                }
            }
        });
        FakeCodexServer {
            task,
            turn_starts,
            interrupts,
        }
    }

    fn spawn_turn(
        backend: Arc<CodexBackend>,
        cancel: Arc<CancelToken>,
        sink: Option<StreamSink>,
    ) -> tokio::task::JoinHandle<Result<TurnResult, String>> {
        tokio::spawn(async move {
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
            backend.run_turn("fake-model", &req, sink, Some(cancel)).await
        })
    }

    async fn expect_interrupt(server: &mut FakeCodexServer) -> Value {
        tokio::time::timeout(std::time::Duration::from_secs(2), server.interrupts.recv())
            .await
            .expect("turn/interrupt was not sent")
            .expect("interrupt channel closed")
    }

    async fn expect_cancelled_turn(
        turn_task: tokio::task::JoinHandle<Result<TurnResult, String>>,
    ) {
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), turn_task)
            .await
            .expect("cancelled Codex turn did not finish")
            .expect("turn task panicked");
        assert!(outcome.is_err(), "cancelled turn unexpectedly succeeded");
    }

    #[tokio::test]
    async fn cancel_token_sends_turn_interrupt_for_active_turn() {
        let (backend, server_read) = prepare_backend().await;
        let mut server = spawn_fake_server(backend.clone(), server_read, false);

        let (sink, mut stream_rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = CancelToken::new();
        let turn_task = spawn_turn(backend.clone(), cancel.clone(), Some(sink));

        let first_event = tokio::time::timeout(std::time::Duration::from_secs(2), stream_rx.recv())
            .await
            .expect("fake Codex did not start streaming")
            .expect("stream closed before the first chunk");
        assert!(matches!(first_event, StreamEvent::Text(ref chunk) if chunk == "working"));

        cancel.cancel();
        let interrupt_params = expect_interrupt(&mut server).await;
        assert_eq!(interrupt_params["threadId"], "thread-1");
        assert_eq!(interrupt_params["turnId"], "turn-1");
        expect_cancelled_turn(turn_task).await;

        backend.shutdown().await;
        server.task.abort();
    }

    #[tokio::test]
    async fn cancel_token_interrupts_turn_while_start_response_is_pending() {
        let (backend, server_read) = prepare_backend().await;
        let mut server = spawn_fake_server(backend.clone(), server_read, true);

        let cancel = CancelToken::new();
        let turn_task = spawn_turn(backend.clone(), cancel.clone(), None);
        tokio::time::timeout(std::time::Duration::from_secs(2), server.turn_starts.recv())
            .await
            .expect("fake Codex did not receive turn/start")
            .expect("turn/start channel closed");

        cancel.cancel();
        let interrupt_params = expect_interrupt(&mut server).await;
        assert_eq!(interrupt_params["threadId"], "thread-1");
        assert_eq!(interrupt_params["turnId"], "turn-1");
        expect_cancelled_turn(turn_task).await;

        backend.shutdown().await;
        server.task.abort();
    }
}
