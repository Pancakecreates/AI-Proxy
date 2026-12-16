use crate::acp_client::{LogFn, StreamEvent, StreamSink};
use crate::cancel::CancelToken;
use crate::models::{external_gateway_model_id, infer_max_input_tokens, infer_model_brand};
use crate::net::{build_client, effective_proxy_for, normalize_base_url};
use crate::types::{
    AppSettings, BackendHealthStatus, BackendKind, BackendModelEntry, ExternalApiFormat,
    ExternalProviderConfig, NormalizedMessage, NormalizedToolCall, NormalizedToolChoice,
    ThoughtLevel, TurnResult, TurnUsage, UnifiedTurnRequest, THINKING_SIGNATURE_PLACEHOLDER,
};
use futures::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

/// Backend reasoning memory: assistant response text -> its reasoning.
/// Clients (Codex and others) don't send reasoning_content back in the history,
/// while thinking-upstreams render a template with this field — without it the exact
/// upstream prefix cache misses on every turn. The key is the response text itself:
/// it's unique per turn, collisions are impossible, sessions aren't needed.
const REASONING_MEM_CAP: usize = 256;

#[derive(Default)]
struct ReasoningMem {
    map: std::collections::HashMap<String, String>,
    order: std::collections::VecDeque<String>,
}

/// Canonical JSON form: objects with sorted keys, compact
/// serialization. Clients (Codex) re-serialize tool arguments
/// when returning them to history — whitespace and key order may differ from
/// the generated stream, though the semantics are the same. Not JSON — as-is.
fn canonical_json_str(s: &str) -> String {
    fn write_canonical(v: &Value, out: &mut String) {
        match v {
            Value::Object(map) => {
                out.push('{');
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push(':');
                    write_canonical(&map[*k], out);
                }
                out.push('}');
            }
            Value::Array(arr) => {
                out.push('[');
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_canonical(item, out);
                }
                out.push(']');
            }
            _ => out.push_str(&serde_json::to_string(v).unwrap_or_default()),
        }
    }
    match serde_json::from_str::<Value>(s) {
        Ok(v) => {
            let mut out = String::with_capacity(s.len());
            write_canonical(&v, &mut out);
            out
        }
        Err(_) => s.to_string(),
    }
}

/// Memory key: response text + canonicalized call arguments
/// of tools. A pure text response is keyed by the text; for a turn with
/// calls the text is often empty, but each call's input_json was generated
/// upstream and returned by the client with the same semantics — unique per turn.
fn reasoning_key(content: &str, tool_input_jsons: &[String]) -> Option<String> {
    if content.is_empty() && tool_input_jsons.is_empty() {
        return None;
    }
    let mut key = content.to_string();
    for input in tool_input_jsons {
        key.push('\u{0}');
        key.push_str(&canonical_json_str(input));
    }
    Some(key)
}

/// A model is free only when the provider advertises pricing and every known
/// price field is zero. Gateways list hundreds of models whose promos change
/// weekly, so this reads the live payload instead of a hardcoded list. Unknown
/// pricing counts as paid: the filter must never surface something that
/// silently bills.
fn is_zero_priced(item: &Value) -> bool {
    fn as_number(v: &Value) -> Option<f64> {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    }
    let mut seen = false;
    let mut nonzero = false;
    {
        let mut scan = |v: Option<&Value>| {
            if let Some(v) = v {
                if let Some(n) = as_number(v) {
                    seen = true;
                    if n > 0.0 {
                        nonzero = true;
                    }
                }
            }
        };
        if let Some(p) = item.get("pricing") {
            for key in ["input", "prompt", "output", "completion", "input_per_1m", "output_per_1m"] {
                scan(p.get(key));
            }
        }
        for key in ["input_price", "output_price", "cost"] {
            scan(item.get(key));
        }
    }
    seen && !nonzero
}

/// Speech-to-text, TTS and embedding models are priced at zero in gateway
/// catalogs but cannot serve a coding agent; the free filter must not list them.
fn is_chat_model(item: &Value) -> bool {
    match item.get("type").and_then(|v| v.as_str()) {
        Some(kind) => kind.eq_ignore_ascii_case("language"),
        None => true,
    }
}

impl ReasoningMem {
    fn store(&mut self, key: String, reasoning: &str) {
        if reasoning.is_empty() {
            return;
        }
        if self.map.contains_key(&key) {
            return;
        }
        while self.order.len() >= REASONING_MEM_CAP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, reasoning.to_string());
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(|s| s.as_str())
    }
}


const CONV_CHAIN_CAP: usize = 32;

/// Byte ceiling for a single chain: beyond it — reset, otherwise a long dialogue
/// with heavy tool-outputs will bloat process memory indefinitely.
const CONV_CHAIN_MAX_BYTES: usize = 1_000_000;

/// Dialogue chains by prompt_cache_key: exact upstream messages in the final
/// format, appended to the end after each turn. Clients like Codex
/// reshape the history window and compact it — the exact prefix upstream cache
/// then cannot hit at all. The proxy assembles the request from its own copy:
/// the upstream history is strictly append-only, the prefix unchanged.
#[derive(Default)]
struct ConvChains {
    map: std::collections::HashMap<String, Vec<Value>>,
    order: std::collections::VecDeque<String>,
}

impl ConvChains {
    fn get(&self, key: &str) -> Option<&Vec<Value>> {
        self.map.get(key)
    }

    fn store(&mut self, key: &str, msgs: Vec<Value>) {
        let size: usize = msgs
            .iter()
            .map(|m| serde_json::to_string(m).map(|s| s.len()).unwrap_or(0))
            .sum();
        if size > CONV_CHAIN_MAX_BYTES {
            // Cap exceeded — the chain is reset, the dialogue continues
            // as before (the client window), just without server-side assembly.
            self.map.remove(key);
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            return;
        }
        if self.map.contains_key(key) {
            self.map.insert(key.to_string(), msgs);
            return;
        }
        while self.order.len() >= CONV_CHAIN_CAP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key.to_string());
        self.map.insert(key.to_string(), msgs);
    }
}

/// Reduced canonical message fingerprint for comparing the client window
/// with the chain: role, text, calls (id, name, canonicalized arguments),
/// reasoning. Insensitive to serialization form (null vs "", extra keys),
/// sensitive to content.
fn canonical_msg(v: &Value) -> String {
    let role = v.get("role").and_then(|r| r.as_str()).unwrap_or("");
    let mut out = String::from(role);
    out.push('\u{0}');
    match v.get("content") {
        Some(Value::String(s)) => out.push_str(s),
        Some(other) => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
        None => {}
    }
    if let Some(arr) = v.get("tool_calls").and_then(|t| t.as_array()) {
        for c in arr {
            out.push('\u{0}');
            out.push_str(c.get("id").and_then(|x| x.as_str()).unwrap_or(""));
            out.push('\u{1}');
            out.push_str(
                c.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|x| x.as_str())
                    .unwrap_or(""),
            );
            out.push('\u{1}');
            let args = c
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            out.push_str(&canonical_json_str(args));
        }
    }
    out.push('\u{0}');
    if let Some(r) = v.get("reasoning_content").and_then(|x| x.as_str()) {
        out.push_str(r);
    }
    out
}


/// Strict UUID form (8-4-4-4-12 hex): keys of that form are practically
/// unique per dialogue — only they earn the right to a chain.
fn looks_like_uuid(k: &str) -> bool {
    let parts: Vec<&str> = k.split('-').collect();
    if parts.len() != 5 {
        return false;
    }
    let lens = [8, 4, 4, 4, 12];
    parts
        .iter()
        .zip(lens)
        .all(|(p, l)| p.len() == l && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Assembles the upstream history from the chain: the client window — only the source of new
/// messages. Known window elements — the old history in reshaped form, its
/// full version already in the chain; unknown elements to the left of the last known one
/// known — the rearranged old ones (new in an append-only dialogue can't
/// sit before the old), discard them. The tail after the last known one —
/// new, append it. If there's no known one at all (compaction rewrote everything,
/// other branch) — window as is, chain will be rebuilt from scratch after the turn.
fn reconstruct_window(chain: &[Value], incoming: Vec<Value>) -> (Vec<Value>, bool) {
    let known: std::collections::HashSet<String> = chain.iter().map(canonical_msg).collect();
    // The anchor can only be the echo of one of the latest messages in the chain:
    // a continuing dialogue always carries the tail of recent turns. An old echo
    // without a tail — a foreign dialogue with the same cache key (prompt_cache_key is
    // a routing key, not a conversation id) or a branch that was rolled back:
    // in both cases the chain can't be mixed in, the window goes as is.
    let tail: std::collections::HashSet<String> = chain
        .iter()
        .filter(|m| m.get("role").and_then(|r| r.as_str()) != Some("system"))
        .rev()
        .take(3)
        .map(canonical_msg)
        .collect();
    // The anchor must be substantive: a short generic echo ("done", "ok")
    // can accidentally match in a foreign dialogue even in the tail. We count as an anchor
    // an echo with a fingerprint of at least 48 characters of material, or require two distinct
    // matches from the tail — a pair of generic echoes in one order is no longer accidental.
    let mut last_known: Option<usize> = None;
    let mut substantive = false;
    let mut matches = std::collections::HashSet::new();
    for (i, m) in incoming.iter().enumerate() {
        if m.get("role").and_then(|r| r.as_str()) == Some("system") {
            continue;
        }
        let fp = canonical_msg(m);
        if tail.contains(&fp) {
            last_known = Some(i);
            matches.insert(fp.clone());
            if fp.len() >= 48 {
                substantive = true;
            }
        }
    }
    let Some(anchor) = last_known else {
        return (incoming, false);
    };
    if !substantive && matches.len() < 2 {
        return (incoming, false);
    }
    // History rewritten (edit/rerun) if the same call id occurs
    // with other arguments or output: an exact echo of the tail is then a lie about
    // immutability; you can't trust the chain — the window as it is.
    let mut chain_calls: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut chain_outputs: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for m in chain {
        if let Some(arr) = m.get("tool_calls").and_then(|t| t.as_array()) {
            for c in arr {
                let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("");
                let args = c
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if !id.is_empty() {
                    chain_calls.insert(id.to_string(), canonical_json_str(args));
                }
            }
        }
        if m.get("role").and_then(|r| r.as_str()) == Some("tool") {
            if let Some(id) = m.get("tool_call_id").and_then(|x| x.as_str()) {
                chain_outputs.insert(
                    id.to_string(),
                    m.get("content").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                );
            }
        }
    }
    for m in &incoming {
        if let Some(arr) = m.get("tool_calls").and_then(|t| t.as_array()) {
            for c in arr {
                let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("");
                let args = c
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if let Some(orig) = chain_calls.get(id) {
                    if *orig != canonical_json_str(args) {
                        return (incoming, false);
                    }
                }
            }
        }
        if m.get("role").and_then(|r| r.as_str()) == Some("tool") {
            if let Some(id) = m.get("tool_call_id").and_then(|x| x.as_str()) {
                if let Some(orig) = chain_outputs.get(id) {
                    if *orig != m.get("content").and_then(|x| x.as_str()).unwrap_or("") {
                        return (incoming, false);
                    }
                }
            }
        }
    }
    // The echo in the window must follow the chain order: a swap is a sign
    // of a rewritten story, not a harmless reshuffle.
    let chain_pos: std::collections::HashMap<String, usize> = chain
        .iter()
        .enumerate()
        .map(|(i, m)| (canonical_msg(m), i))
        .collect();
    let mut last_pos = 0usize;
    for m in &incoming {
        if let Some(pos) = chain_pos.get(&canonical_msg(m)) {
            if *pos < last_pos {
                return (incoming, false);
            }
            last_pos = *pos;
        }
    }
    let mut out: Vec<Value> = chain.to_vec();
    // the current request's system prompt matters more than one frozen in the chain — instructions
    // may have been updated; a mismatch costs one re-read, while in return the model
    // sees the current ones.
    if let Some(sys) = incoming
        .iter()
        .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("system"))
    {
        if out.first().and_then(|m| m.get("role")).and_then(|r| r.as_str()) == Some("system") {
            out[0] = sys.clone();
        } else {
            out.insert(0, sys.clone());
        }
    }
    for m in incoming.into_iter().skip(anchor + 1) {
        if m.get("role").and_then(|r| r.as_str()) == Some("system") {
            continue;
        }
        if known.contains(&canonical_msg(&m)) {
            continue;
        }
        out.push(m);
    }
    (out, true)
}

/// Backend for a third-party compatible API: model list from /models, and
/// generation through whichever protocol `api_format` selects — Chat Completions
/// or the Anthropic Messages API.
pub struct ExternalBackend {
    pub key: String,
    pub cfg: ExternalProviderConfig,
    settings: Arc<RwLock<AppSettings>>,
    log: LogFn,
    models: Arc<RwLock<Vec<BackendModelEntry>>>,
    last_error: Arc<RwLock<Option<String>>>,
    warmup_lock: Arc<Mutex<()>>,
    in_flight: Arc<AtomicUsize>,
    /// Models the gateway lists at zero price but refuses for this account
    /// (Vercel answers 403 "Free tier users do not have access to this model").
    /// The catalog carries no such flag, so the set is filled from real failures
    /// and keeps the free filter honest on the next refresh.
    free_blocked: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    reasoning_mem: Arc<std::sync::Mutex<ReasoningMem>>,
    conv_chains: Arc<std::sync::Mutex<ConvChains>>,
}

impl ExternalBackend {
    pub fn new(
        cfg: ExternalProviderConfig,
        settings: Arc<RwLock<AppSettings>>,
        log: LogFn,
    ) -> Arc<Self> {
        let key = format!("ext:{}", cfg.id);
        Arc::new(Self {
            key,
            cfg,
            settings,
            log,
            models: Arc::new(RwLock::new(Vec::new())),
            last_error: Arc::new(RwLock::new(None)),
            warmup_lock: Arc::new(Mutex::new(())),
            in_flight: Arc::new(AtomicUsize::new(0)),
            free_blocked: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            reasoning_mem: Arc::new(std::sync::Mutex::new(ReasoningMem::default())),
            conv_chains: Arc::new(std::sync::Mutex::new(ConvChains::default())),
        })
    }

    fn base_url(&self) -> Result<String, String> {
        normalize_base_url(&self.cfg.base_url)
    }

    async fn client(&self) -> Result<reqwest::Client, String> {
        let global = self.settings.read().await.proxy_url.clone();
        let proxy = effective_proxy_for(&self.cfg, global.as_deref()).map(|s| s.to_string());
        build_client(proxy.as_deref(), None, None)
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut out = req;
        let key = self
            .cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty());
        match self.cfg.api_format {
            ExternalApiFormat::Openai => {
                if let Some(k) = key {
                    out = out.header("Authorization", format!("Bearer {k}"));
                }
            }
            ExternalApiFormat::Anthropic => {
                if let Some(k) = key {
                    out = out.header("x-api-key", k);
                }
                let has_version = self
                    .cfg
                    .extra_headers
                    .keys()
                    .any(|h| h.trim().eq_ignore_ascii_case("anthropic-version"));
                if !has_version {
                    out = out.header("anthropic-version", "2023-06-01");
                }
            }
        }
        // Header order is deterministic: HashMap doesn't guarantee traversal,
        // and for reproducible requests (and caching upstreams) the order
        // must not depend on the random state of the hash table.
        let mut extra: Vec<(&String, &String)> = self.cfg.extra_headers.iter().collect();
        extra.sort_by(|a, b| a.0.cmp(b.0));
        for (k, v) in extra {
            if !k.trim().is_empty() {
                out = out.header(k.trim(), v.trim());
            }
        }
        out
    }

    fn build_entry(
        &self,
        id: String,
        name: String,
        model_desc: Option<&str>,
        ctx: u64,
        ctx_inferred: bool,
        supported_efforts: Vec<ThoughtLevel>,
    ) -> BackendModelEntry {
        let gateway_id = external_gateway_model_id(&self.cfg.id, &id);
        let display = crate::models::prettify_external_model_name(&id, &name);
        let description = match model_desc {
            Some(d) => format!("{}: {d}", self.cfg.display_name),
            None => format!("{}: {id}", self.cfg.display_name),
        };
        BackendModelEntry {
            id: id.clone(),
            name: display.clone(),
            display_name: display,
            gateway_id,
            supports_images: true,
            description,
            backend_key: self.key.clone(),
            backend_kind: BackendKind::External,
            backend_label: self.cfg.display_name.clone(),
            native_id: id.clone(),
            qualified_id: format!("{}/{id}", self.key),
            brand: infer_model_brand(&id, BackendKind::External).to_string(),
            max_input_tokens: ctx,
            max_tokens: 8192,
            supported_efforts,
            supported_speeds: Vec::new(),
            is_free: false,
            context_inferred: ctx_inferred,
        }
    }

    fn manual_entries(&self) -> Vec<BackendModelEntry> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for m in &self.cfg.manual_models {
            let id = m.id.trim().to_string();
            if id.is_empty() || !seen.insert(id.to_lowercase()) {
                continue;
            }
            let name = m
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&id)
                .to_string();
            let ctx = infer_max_input_tokens(&id);
            let efforts = crate::models::infer_external_efforts(&id, false);
            out.push(self.build_entry(id, name, None, ctx, true, efforts));
        }
        out
    }

    async fn fetch_remote_models(&self, base: &str, client: &reqwest::Client) -> Result<Vec<BackendModelEntry>, String> {
        let url = format!("{base}/models");
        let resp = self
            .apply_auth(client.get(&url))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("{e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let detail = extract_api_error(&body)
                .unwrap_or_else(|| body.chars().take(200).collect::<String>());
        return Err(format!("HTTP {status} when requesting the model list: {detail}"));
        }
        let payload: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid JSON of the model list: {e}"))?;
        let data = payload
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if data.is_empty() {
            return Err("The provider returned an empty model list".to_string());
        }

        let entries: Vec<BackendModelEntry> = data
            .iter()
            .filter_map(|item| {
                let id = item.get("id").and_then(|v| v.as_str())?.trim().to_string();
                if id.is_empty() {
                    return None;
                }
                if self.cfg.free_only {
                    let blocked = self
                        .free_blocked
                        .lock()
                        .map(|set| set.contains(&id))
                        .unwrap_or(false);
                    if blocked || !(is_zero_priced(item) && is_chat_model(item)) {
                        return None;
                    }
                }
                let name = item
                    .get("display_name")
                    .or_else(|| item.get("name"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&id)
                    .to_string();
                let advertised_ctx = item
                    .get("context_length")
                    .or_else(|| item.get("context_window"))
                    .or_else(|| item.get("max_input_tokens"))
                    .or_else(|| item.get("top_provider").and_then(|tp| tp.get("context_length")))
                    .and_then(|v| v.as_u64());
                let (ctx, ctx_inferred) = match advertised_ctx {
                    Some(v) => (v, false),
                    None => (infer_max_input_tokens(&id), true),
                };
                let model_desc = item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let supports_reasoning = item
                    .get("supported_parameters")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| {
                        arr.iter().any(|p| {
                            matches!(
                                p.as_str(),
                                Some("reasoning") | Some("include_reasoning")
                            )
                        })
                    });
                let efforts = crate::models::infer_external_efforts(&id, supports_reasoning);
                Some(self.build_entry(id, name, model_desc, ctx, ctx_inferred, efforts))
            })
            .collect();

        if entries.is_empty() {
            return Err("Could not recognize any model in the provider response".to_string());
        }
        Ok(entries)
    }

    pub async fn warm_up(&self, force: bool) -> Result<Vec<BackendModelEntry>, String> {
        if !force && !self.models.read().await.is_empty() {
            return Ok(self.models.read().await.clone());
        }
        let _lock = self.warmup_lock.lock().await;
        if !force && !self.models.read().await.is_empty() {
            return Ok(self.models.read().await.clone());
        }

        let base = self.base_url()?;
        let client = self.client().await?;
        let manual = self.manual_entries();

        let (entries, used_manual_fallback) = match self.fetch_remote_models(&base, &client).await {
            Ok(mut remote) => {
                for m in manual {
                    if !remote
                        .iter()
                        .any(|r| r.native_id.eq_ignore_ascii_case(&m.native_id))
                    {
                        remote.push(m);
                    }
                }
                (remote, false)
            }
            Err(err) => {
                if manual.is_empty() {
                    *self.last_error.write().await = Some(err.clone());
                    return Err(err);
                }
                (self.manual_entries(), true)
            }
        };

        *self.last_error.write().await = None;
        let count = entries.len();
        *self.models.write().await = entries.clone();
        let suffix = if used_manual_fallback { " (manual)" } else { "" };
        (self.log)(
            "info",
            &self.key,
            &format!("Catalog {}: {} models{suffix}", self.cfg.display_name, count),
        );
        Ok(entries)
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        self.models.read().await.clone()
    }

    pub async fn get_status(&self) -> BackendHealthStatus {
        let models = self.models.read().await.len();
        let err = self.last_error.read().await.clone();
        BackendHealthStatus {
            key: self.key.clone(),
            kind: BackendKind::External,
            label: self.cfg.display_name.clone(),
            ready: err.is_none() && models > 0,
            models_count: models,
            active_sessions: self.in_flight.load(Ordering::Relaxed),
            error: err,
            executable: self.base_url().ok(),
            // The external API is available if a valid base URL and key are set.
            // The check is local — no test request to the provider.
            available: self
                .base_url()
                .map(|b| !b.trim().is_empty())
                .unwrap_or(false)
                && self
                    .cfg
                    .api_key
                    .as_deref()
                    .map(|k| !k.trim().is_empty())
                    .unwrap_or(false),
        }
    }

    pub async fn run_turn(
        &self,
        native_model_id: &str,
        req: &UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<TurnResult, String> {
        let base = self.base_url()?;
        let client = self.client().await?;
        // The client's max_tokens is capped from above by the provider setting — it is
        // a deliberate spending ceiling, while the client value is the harness' expectation.
        // 0/empty in the setting — no limit: the client value passes through as is,
        // and if it is absent the field is not sent at all; the exception is
        // Anthropic, where max_tokens is required, there we take a large reserve.
        let cfg_cap = self.cfg.max_output_tokens.filter(|v| *v > 0);
        let max_tokens = match (req.max_tokens, cfg_cap) {
            (Some(client), Some(cap)) => Some(client.min(cap)),
            (Some(client), None) => Some(client),
            (None, Some(cap)) => Some(cap),
            (None, None) => None,
        };

        let mut chain_base: Option<(String, Vec<Value>)> = None;
        let (endpoint, body) = match self.cfg.api_format {
            ExternalApiFormat::Openai => {
                let mut messages: Vec<Value> = Vec::new();
                if !req.system.trim().is_empty() {
                    messages.push(json!({ "role": "system", "content": req.system }));
                }
                for m in &req.messages {
                    messages.extend(openai_messages(m));
                }
                // Reasoning memory: the client does not return reasoning_content,
                // while upstream with exact prefix caching renders the template with it —
                // we insert the remembered reasoning by the response text.
                // We don't touch the client's own field, if it sent one.
                if let Ok(mem) = self.reasoning_mem.lock() {
                    for msg in messages.iter_mut() {
                        if msg.get("role").and_then(|r| r.as_str()) != Some("assistant") {
                            continue;
                        }
                        if msg.get("reasoning_content").is_some() {
                            continue;
                        }
                        let content = msg.get("content").and_then(|c| c.as_str()).unwrap_or("");
                        let inputs: Vec<String> = msg
                            .get("tool_calls")
                            .and_then(|t| t.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|c| {
                                        c.get("function")?.get("arguments")?.as_str().map(|s| s.to_string())
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let Some(key) = reasoning_key(content, &inputs) else {
                            continue;
                        };
                        if let Some(reasoning) = mem.get(&key) {
                            msg["reasoning_content"] = json!(reasoning);
                        }
                    }
                }
                // Dialogue chain: the client window serves as the source of the new tail,
                // upstream history is strictly append-only — otherwise the exact-prefix
                // cache never hits on rewrites/compaction on the client side.
                // Chains are an explicit opt-in by the provider (conversation_memory) and
                // only for UUID-shaped keys: such keys are practically
                // unique per dialogue (verified on live traffic at Codex).
                // Without the flag the proxy is transparent as before, whatever the client sent.
                if let Some(key) = req
                    .prompt_cache_key
                    .as_deref()
                    .filter(|k| self.cfg.conversation_memory && !k.is_empty() && looks_like_uuid(k))
                {
                    let short_key: String = key.chars().take(8).collect();
                    if let Ok(chains) = self.conv_chains.lock() {
                        if let Some(chain) = chains.get(key) {
                            let chain_len = chain.len();
                            let window_len = messages.len();
                            let (rebuilt, reconstructed) = reconstruct_window(chain, messages);
                            messages = rebuilt;
                            if reconstructed {
                                (self.log)(
                                    "info",
                                    &self.key,
                                    &format!(
                                        "Chain {short_key}: window of {window_len} reconstructed into {} messages (chain had {chain_len}) — upstream stays append-only",
                                        messages.len()
                                    ),
                                );
                            } else {
                                (self.log)(
                                    "info",
                                    &self.key,
                                    &format!(
                                        "Chain {short_key}: no anchor in window of {window_len} (rewrite/rerun or foreign dialogue) — falling back to the client window, cache broken for this turn"
                                    ),
                                );
                            }
                        } else {
                            (self.log)(
                                "info",
                                &self.key,
                                &format!("Chain {short_key}: new dialogue, starting append-only chain"),
                            );
                        }
                    }
                    chain_base = Some((key.to_string(), messages.clone()));
                }
                let mut body = json!({
                    "model": native_model_id,
                    "messages": messages,
                    "stream": true,
                    "stream_options": { "include_usage": true },
                });
                if let Some(key) = req.prompt_cache_key.as_deref().filter(|k| !k.is_empty()) {
                    body["prompt_cache_key"] = json!(key);
                }
                if let Some(mt) = max_tokens {
                    body["max_tokens"] = json!(mt);
                }
                if !req.tools.is_empty() {
                    body["tools"] = json!(req
                        .tools
                        .iter()
                        .map(|t| json!({
                            "type": "function",
                            "function": {
                                "name": t.name,
                                "description": t.description,
                                "parameters": t.input_schema,
                            }
                        }))
                        .collect::<Vec<_>>());
                    if let Some(choice) = &req.tool_choice {
                        body["tool_choice"] = match choice {
                            NormalizedToolChoice::Auto => json!("auto"),
                            NormalizedToolChoice::None => json!("none"),
                            NormalizedToolChoice::Any => json!("required"),
                            NormalizedToolChoice::Tool(name) => {
                                json!({ "type": "function", "function": { "name": name } })
                            }
                        };
                    }
                }
                if !req.thinking_disabled {
                    if let Some(effort) = req.requested_effort {
                        let mapped = match effort {
                            ThoughtLevel::Minimal => Some("minimal"),
                            ThoughtLevel::Low => Some("low"),
                            ThoughtLevel::Medium => Some("medium"),
                            ThoughtLevel::High | ThoughtLevel::Xhigh | ThoughtLevel::Max => Some("high"),
                            ThoughtLevel::None => None,
                        };
                        if let Some(val) = mapped {
                            body["reasoning_effort"] = json!(val);
                        }
                    }
                }
                ("chat/completions", body)
            }
            ExternalApiFormat::Anthropic => {
                let messages: Vec<Value> =
                    merge_anthropic_messages(req.messages.iter().map(anthropic_message).collect());
                // The Anthropic API always requires max_tokens, so in unlimited
                // mode we take a large reserve — upstream will trim it if needed
                // or return a clear error stating its own maximum.
                let effective_max = max_tokens.unwrap_or(64000);
                let mut body = json!({
                    "model": native_model_id,
                    "messages": messages,
                    "stream": true,
                    "max_tokens": effective_max,
                });
                if !req.system.trim().is_empty() {
                    body["system"] = match &req.system_cache_control {
                        Some(cc) => json!([{
                            "type": "text",
                            "text": req.system,
                            "cache_control": cc,
                        }]),
                        None => json!(req.system),
                    };
                }
                if !req.tools.is_empty() {
                    body["tools"] = json!(req
                        .tools
                        .iter()
                        .map(|t| {
                            let mut tool = json!({
                                "name": t.name,
                                "description": t.description,
                                "input_schema": t.input_schema,
                            });
                            if let Some(cc) = &t.cache_control {
                                tool["cache_control"] = cc.clone();
                            }
                            tool
                        })
                        .collect::<Vec<_>>());
                    if let Some(choice) = &req.tool_choice {
                        body["tool_choice"] = match choice {
                            NormalizedToolChoice::Auto => json!({ "type": "auto" }),
                            NormalizedToolChoice::None => json!({ "type": "none" }),
                            NormalizedToolChoice::Any => json!({ "type": "any" }),
                            NormalizedToolChoice::Tool(name) => {
                                json!({ "type": "tool", "name": name })
                            }
                        };
                    }
                }
                if !req.thinking_disabled {
                    let budget = req.thinking_budget.or_else(|| match req.requested_effort {
                        Some(ThoughtLevel::Minimal) => Some(1024),
                        Some(ThoughtLevel::Low) => Some(2048),
                        Some(ThoughtLevel::Medium) => Some(4096),
                        Some(ThoughtLevel::High) => Some(8192),
                        Some(ThoughtLevel::Xhigh) => Some(16384),
                        Some(ThoughtLevel::Max) => Some(32768),
                        Some(ThoughtLevel::None) | None => None,
                    });
                    if let Some(raw_budget) = budget {
                        if effective_max > 2048 {
                            let clamped = raw_budget.clamp(1024, (effective_max as u64) - 1024);
                            body["thinking"] = json!({
                                "type": "enabled",
                                "budget_tokens": clamped,
                            });
                        }
                    }
                }
                ("messages", body)
            }
        };

        self.in_flight.fetch_add(1, Ordering::Relaxed);
        let result = self
            .stream_completion(&client, &base, endpoint, &body, native_model_id, sink, cancel)
            .await;
        self.in_flight.fetch_sub(1, Ordering::Relaxed);
        // Turn finished — we append the answer to the dialogue chain in the same format
        // that the client history passes through openai_messages: the chain is
        // self-consistent and byte-stable between turns. An interrupted turn is not
        // written: its continuation will arrive in the next request window as new.
        if let (Ok(turn), Some((key, mut msgs))) = (&result, chain_base) {
            if self.cfg.api_format == ExternalApiFormat::Openai {
                let mut amsg = json!({ "role": "assistant", "content": turn.assistant_text });
                if !turn.tool_calls.is_empty() {
                    amsg["tool_calls"] = json!(turn
                        .tool_calls
                        .iter()
                        .map(|c| json!({
                            "id": c.id,
                            "type": "function",
                            "function": {
                                "name": c.name,
                                "arguments": if c.input_json.is_empty() { "{}" } else { c.input_json.as_str() },
                            }
                        }))
                        .collect::<Vec<_>>());
                }
                if !turn.thinking_text.is_empty() {
                    amsg["reasoning_content"] = json!(turn.thinking_text);
                }
                msgs.push(amsg);
                if let Ok(mut chains) = self.conv_chains.lock() {
                    chains.store(&key, msgs);
                }
            }
        }
        if let Ok(turn) = &result {
            let u = &turn.usage;
            if u.cache_read_tokens > 0 {
                let total = u.input_tokens + u.cache_read_tokens;
                (self.log)(
                    "info",
                    &self.key,
                    &format!(
                        "Upstream cache hit: {} of {total} prompt tokens read from cache ({}% — only {} read cold)",
                        u.cache_read_tokens,
                        u.cache_read_tokens * 100 / total.max(1),
                        u.input_tokens
                    ),
                );
            } else if u.measured {
                (self.log)(
                    "info",
                    &self.key,
                    &format!("Upstream cache miss: all {} prompt tokens read cold", u.input_tokens),
                );
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn stream_completion(
        &self,
        client: &reqwest::Client,
        base: &str,
        endpoint: &str,
        body: &Value,
        native_model_id: &str,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<TurnResult, String> {
        let url = format!("{base}/{endpoint}");
        if cancel.as_ref().map(|c| c.is_cancelled()).unwrap_or(false) {
            return Err("Request cancelled".to_string());
        }
        let send_fut = self.apply_auth(client.post(&url).json(body)).send();
        let resp = if let Some(c) = &cancel {
            tokio::select! {
                _ = c.cancelled() => return Err("Request cancelled".to_string()),
                r = send_fut => r,
            }
        } else {
            send_fut.await
        }
        .map_err(|e| format!("{e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::FORBIDDEN
                && text.to_lowercase().contains("free tier")
            {
                if let Ok(mut set) = self.free_blocked.lock() {
                    set.insert(native_model_id.to_string());
                }
            }
            let detail =
                extract_api_error(&text).unwrap_or_else(|| text.chars().take(240).collect());
            return Err(format!("HTTP {status}: {detail}"));
        }

        let idle_ms = self.settings.read().await.request_timeout_ms.max(60_000);
        let idle = Duration::from_millis(idle_ms);

        let mut byte_stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::with_capacity(8192);
        let mut assistant = String::new();
        let mut thinking = String::new();
        let mut finish_reason = String::new();
        let mut usage_in: u64 = 0;
        let mut usage_out: u64 = 0;
        let mut cache_read: u64 = 0;
        let mut reasoning_tokens: u64 = 0;
        let mut usage_seen = false;
        // Completed tool calls in generation order. OpenAI delivers
        // tool_calls positionally without an explicit end — buffer until stream end;
        // Anthropic closes the block explicitly and emits it immediately.
        let mut tool_calls: Vec<NormalizedToolCall> = Vec::new();
        let mut openai_tool_parts: Vec<(String, String, String)> = Vec::new();
        let mut anth_state = AnthropicStreamState::default();
        let mut thinking_signature: Option<String> = None;

        loop {
            let timed = tokio::time::timeout(idle, byte_stream.next());
            let item = if let Some(c) = &cancel {
                tokio::select! {
                    _ = c.cancelled() => return Err("Request cancelled".to_string()),
                    r = timed => r,
                }
            } else {
                timed.await
            };

            let chunk = match item {
                Err(_) => {
                    return Err(format!(
                        "Provider sent no data for {} sec — connection reset due to timeout",
                        idle_ms / 1000
                    ))
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => return Err(format!("Stream read error: {e}")),
                Ok(Some(Ok(bytes))) => bytes,
            };

            buf.extend_from_slice(&chunk);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line_bytes);
                let line = line.trim_end_matches(['\r', '\n']);
                if line.is_empty() {
                    continue;
                }
                let Some(payload) = line.strip_prefix("data:") else {
                    continue;
                };
                let payload = payload.trim();
                if payload == "[DONE]" {
                    continue;
                }
                let Ok(event) = serde_json::from_str::<Value>(payload) else {
                    continue;
                };
                match self.cfg.api_format {
                    ExternalApiFormat::Openai => {
                        process_event(
                            &event,
                            &mut assistant,
                            &mut thinking,
                            &mut finish_reason,
                            &mut usage_in,
                            &mut usage_out,
                            &mut cache_read,
                            &mut reasoning_tokens,
                            &mut usage_seen,
                            &mut openai_tool_parts,
                            &sink,
                        );
                    }
                    ExternalApiFormat::Anthropic => {
                        if let Some(err_msg) = process_anthropic_event(
                            &event,
                            &mut assistant,
                            &mut thinking,
                            &mut finish_reason,
                            &mut usage_in,
                            &mut usage_out,
                            &mut cache_read,
                            &mut usage_seen,
                            &mut anth_state,
                            &mut tool_calls,
                            &mut thinking_signature,
                            &sink,
                        ) {
                            if assistant.is_empty() && thinking.is_empty() {
                                return Err(err_msg);
                            }
                        }
                    }
                }
            }
        }

        // OpenAI format: calls are gathered positionally — at stream end all of them
        // are complete (no explicit call-end event in the protocol).
        for (id, name, input_json) in openai_tool_parts {
            if name.is_empty() {
                continue;
            }
            let call = NormalizedToolCall { id, name, input_json };
            if let Some(s) = &sink {
                let _ = s.send(StreamEvent::ToolUse {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    input_json: call.input_json.clone(),
                });
            }
            tool_calls.push(call);
        }

        if assistant.is_empty() && thinking.is_empty() && tool_calls.is_empty() {
            return Err("Provider ended the stream without a single response chunk".to_string());
        }

        if let Some(s) = &sink {
            let _ = s.send(StreamEvent::Usage {
                input_tokens: usage_in,
                output_tokens: usage_out,
                cache_read_tokens: cache_read,
                acu: 0.0,
            });
        }

        // Canonical stop_reason vocabulary inside the proxy — Anthropic style:
        // OpenAI's "tool_calls" is normalized to "tool_use".
        let stop_reason = match finish_reason.as_str() {
            "stop" | "end_turn" | "" if tool_calls.is_empty() => "end_turn",
            "stop" | "end_turn" | "" if !tool_calls.is_empty() => "tool_use",
            "length" | "max_tokens" => "max_tokens",
            "tool_calls" | "tool_use" => "tool_use",
            other => other,
        };

        if self.cfg.api_format == ExternalApiFormat::Openai {
            let inputs: Vec<String> = tool_calls.iter().map(|c| c.input_json.clone()).collect();
            if let Some(key) = reasoning_key(&assistant, &inputs) {
                if let Ok(mut mem) = self.reasoning_mem.lock() {
                    mem.store(key, &thinking);
                }
            }
        }

        Ok(TurnResult {
            model_id: native_model_id.to_string(),
            stop_reason: stop_reason.to_string(),
            usage: TurnUsage {
                input_tokens: usage_in,
                output_tokens: usage_out,
                cache_read_tokens: cache_read,
                thinking_tokens: reasoning_tokens,
                measured: usage_seen,
                acu: 0.0,
            },
            assistant_text: assistant,
            thinking_text: thinking,
            tool_calls,
            thinking_signature,
        })
    }

    pub async fn shutdown(&self) {}
}

#[allow(clippy::too_many_arguments)]
fn process_event(
    event: &Value,
    assistant: &mut String,
    thinking: &mut String,
    finish_reason: &mut String,
    usage_in: &mut u64,
    usage_out: &mut u64,
    cache_read: &mut u64,
    reasoning_tokens: &mut u64,
    usage_seen: &mut bool,
    tool_parts: &mut Vec<(String, String, String)>,
    sink: &Option<StreamSink>,
) {
    if let Some(usage) = event.get("usage") {
        let cached = usage
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        if let Some(v) = usage.get("prompt_tokens").and_then(|x| x.as_u64()) {
            // For OpenAI prompt_tokens includes cached_tokens. Normalize to
            // "uncached input" — like Anthropic's input_tokens: otherwise
            // the cached part is billed at full price twice.
            *usage_in = v.saturating_sub(cached);
            *usage_seen = true;
        }
        if let Some(v) = usage.get("completion_tokens").and_then(|x| x.as_u64()) {
            *usage_out = v;
            *usage_seen = true;
        }
        if cached > 0 {
            *cache_read = cached;
        }
        if let Some(v) = usage
            .get("completion_tokens_details")
            .and_then(|d| d.get("reasoning_tokens"))
            .and_then(|x| x.as_u64())
        {
            *reasoning_tokens = v;
        }
    }

    let choices = match event.get("choices").and_then(|c| c.as_array()) {
        Some(c) if !c.is_empty() => c,
        _ => return,
    };
    let first = &choices[0];

    if let Some(fr) = first.get("finish_reason").and_then(|v| v.as_str()) {
        if finish_reason.is_empty() {
            *finish_reason = fr.to_string();
        }
    }

    let Some(delta) = first.get("delta") else {
        return;
    };

    for key in ["reasoning_content", "reasoning"] {
        if let Some(text) = delta.get(key).and_then(|v| v.as_str()) {
            if !text.is_empty() {
                thinking.push_str(text);
                if let Some(s) = sink {
                    let _ = s.send(StreamEvent::Thinking(text.to_string()));
                }
            }
        }
    }

    if let Some(text) = delta.get("content").and_then(|v| v.as_str()) {
        if !text.is_empty() {
            assistant.push_str(text);
            if let Some(s) = sink {
                let _ = s.send(StreamEvent::Text(text.to_string()));
            }
        }
    }

    // delta.tool_calls: id and name arrive in the first chunk of the position, arguments
    // streamed as a string in chunks. The protocol has no call end — the positions
    // are accumulated and flagged after the stream ends.
    if let Some(calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
        for call in calls {
            let idx = call.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            while tool_parts.len() <= idx {
                tool_parts.push((String::new(), String::new(), String::new()));
            }
            let slot = &mut tool_parts[idx];
            if let Some(id) = call.get("id").and_then(|v| v.as_str()) {
                slot.0.push_str(id);
            }
            if let Some(f) = call.get("function") {
                if let Some(name) = f.get("name").and_then(|v| v.as_str()) {
                    slot.1.push_str(name);
                }
                if let Some(args) = f.get("arguments").and_then(|v| v.as_str()) {
                    slot.2.push_str(args);
                }
            }
        }
    }
}

/// Parsing state of the Anthropic stream: which content block is open and what
/// has been accumulated in it. content_block_stop doesn't carry the type — the type is known only
/// from content_block_start.
#[derive(Default)]
struct AnthropicStreamState {
    block_kind: String,
    tool_id: String,
    tool_name: String,
    tool_input: String,
    sig_buffer: String,
}

#[allow(clippy::too_many_arguments)]
fn process_anthropic_event(
    event: &Value,
    assistant: &mut String,
    thinking: &mut String,
    finish_reason: &mut String,
    usage_in: &mut u64,
    usage_out: &mut u64,
    cache_read: &mut u64,
    usage_seen: &mut bool,
    state: &mut AnthropicStreamState,
    tool_calls: &mut Vec<NormalizedToolCall>,
    thinking_signature: &mut Option<String>,
    sink: &Option<StreamSink>,
) -> Option<String> {
    let kind = event.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "message_start" => {
            if let Some(usage) = event.get("message").and_then(|m| m.get("usage")) {
                if let Some(v) = usage.get("input_tokens").and_then(|x| x.as_u64()) {
                    *usage_in = v;
                    *usage_seen = true;
                }
                if let Some(v) = usage.get("cache_read_input_tokens").and_then(|x| x.as_u64()) {
                    *cache_read = v;
                }
            }
        }
        "content_block_start" => {
            if let Some(block) = event.get("content_block") {
                let bk = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
                state.block_kind = bk.to_string();
                state.sig_buffer.clear();
                if bk == "tool_use" {
                    state.tool_id = block
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    state.tool_name = block
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    state.tool_input.clear();
                    // Some compatible APIs deliver the whole input right in start.
                    if let Some(input) = block.get("input") {
                        if let Some(obj) = input.as_object() {
                            if !obj.is_empty() {
                                state.tool_input = input.to_string();
                            }
                        }
                    }
                }
            }
        }
        "content_block_delta" => {
            if let Some(delta) = event.get("delta") {
                let delta_type = delta.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match delta_type {
                    "text_delta" => {
                        if let Some(text) = delta.get("text").and_then(|v| v.as_str()) {
                            if !text.is_empty() {
                                assistant.push_str(text);
                                if let Some(s) = sink {
                                    let _ = s.send(StreamEvent::Text(text.to_string()));
                                }
                            }
                        }
                    }
                    "thinking_delta" => {
                        if let Some(text) = delta.get("thinking").and_then(|v| v.as_str()) {
                            if !text.is_empty() {
                                thinking.push_str(text);
                                if let Some(s) = sink {
                                    let _ = s.send(StreamEvent::Thinking(text.to_string()));
                                }
                            }
                        }
                    }
                    "input_json_delta" => {
                        if let Some(chunk) = delta.get("partial_json").and_then(|v| v.as_str()) {
                            state.tool_input.push_str(chunk);
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig) = delta.get("signature").and_then(|v| v.as_str()) {
                            state.sig_buffer.push_str(sig);
                        }
                    }
                    _ => {}
                }
            }
        }
        "content_block_stop" => {
            if state.block_kind == "tool_use" && !state.tool_name.is_empty() {
                let input_json = if state.tool_input.is_empty() {
                    "{}".to_string()
                } else {
                    std::mem::take(&mut state.tool_input)
                };
                let call = NormalizedToolCall {
                    id: std::mem::take(&mut state.tool_id),
                    name: std::mem::take(&mut state.tool_name),
                    input_json,
                };
                if let Some(s) = sink {
                    let _ = s.send(StreamEvent::ToolUse {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        input_json: call.input_json.clone(),
                    });
                }
                tool_calls.push(call);
            }
            if state.block_kind == "thinking" && !state.sig_buffer.is_empty() {
                let sig = std::mem::take(&mut state.sig_buffer);
                // The real upstream signature goes to the client instead of a stub —
                // then the history returned to them is valid for reverse
                // proxying. We keep the first one in TurnResult: thinking blocks
                // in the response are almost always one.
                if thinking_signature.is_none() {
                    *thinking_signature = Some(sig.clone());
                }
                if let Some(s) = sink {
                    let _ = s.send(StreamEvent::ThinkingSignature(sig));
                }
            }
            state.block_kind.clear();
        }
        "message_delta" => {
            if let Some(sr) = event
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(|v| v.as_str())
            {
                if finish_reason.is_empty() {
                    *finish_reason = sr.to_string();
                }
            }
            if let Some(usage) = event.get("usage") {
                if let Some(v) = usage.get("output_tokens").and_then(|x| x.as_u64()) {
                    *usage_out = v;
                    *usage_seen = true;
                }
            }
        }
        "error" => {
            let msg = event
                .get("error")
                .and_then(|e| e.get("message").and_then(|m| m.as_str()))
                .unwrap_or("Anthropic stream error");
            return Some(msg.to_string());
        }
        _ => {}
    }
    None
}

/// OpenAI format: tool results — separate role:"tool" messages,
/// calls — a tool_calls array in the assistant message. Hence one
/// normalized message may split into several provider-specific ones.
fn openai_messages(m: &NormalizedMessage) -> Vec<Value> {
    let role = if m.role == "assistant" { "assistant" } else { "user" };
    let mut out: Vec<Value> = Vec::new();
    for res in &m.tool_results {
        out.push(json!({
            "role": "tool",
            "tool_call_id": res.tool_use_id,
            "content": res.text,
        }));
    }

    let mut msg = if m.images.is_empty() {
        json!({ "role": role, "content": m.text })
    } else {
        let mut parts: Vec<Value> = Vec::new();
        if !m.text.is_empty() {
            parts.push(json!({ "type": "text", "text": m.text }));
        }
        for img in &m.images {
            parts.push(json!({
                "type": "image_url",
                "image_url": { "url": format!("data:{};base64,{}", img.mime_type, img.data) },
            }));
        }
        if parts.is_empty() {
            parts.push(json!({ "type": "text", "text": "" }));
        }
        json!({ "role": role, "content": parts })
    };
    if role == "assistant" && !m.tool_calls.is_empty() {
        msg["tool_calls"] = json!(m
            .tool_calls
            .iter()
            .map(|c| json!({
                "id": c.id,
                "type": "function",
                "function": {
                    "name": c.name,
                    "arguments": if c.input_json.is_empty() { "{}" } else { c.input_json.as_str() },
                }
            }))
            .collect::<Vec<_>>());
    }
    if role == "assistant" && !m.thinking_blocks.is_empty() {
        let reasoning: String = m
            .thinking_blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !reasoning.trim().is_empty() {
            // the client's thinking blocks (if it returned them) — the original source,
            // they are more precise than memory: we substitute it right away when assembling the message.
            msg["reasoning_content"] = json!(reasoning);
        }
    }

    let has_content = !m.text.is_empty() || !m.images.is_empty() || !m.tool_calls.is_empty();
    if has_content {
        out.push(msg);
    }
    if out.is_empty() {
        out.push(json!({ "role": role, "content": m.text }));
    }
    out
}

/// Anthropic format: everything travels as content blocks inside the message. Thinking blocks
/// with a placeholder signature (the generated ones don't come from Anthropic upstream) get thrown away —
/// they won't pass the signature check, and validators tolerate a missing block
/// better than a broken signature.
fn anthropic_message(m: &NormalizedMessage) -> Value {
    let role = if m.role == "assistant" { "assistant" } else { "user" };
    let mut parts: Vec<Value> = Vec::new();
    if role == "assistant" {
        for tb in &m.thinking_blocks {
            if tb.signature.is_empty() || tb.signature == THINKING_SIGNATURE_PLACEHOLDER {
                continue;
            }
            parts.push(json!({
                "type": "thinking",
                "thinking": tb.text,
                "signature": tb.signature,
            }));
        }
        if !m.text.is_empty() {
            parts.push(json!({ "type": "text", "text": m.text }));
        }
        for img in &m.images {
            parts.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": img.mime_type,
                    "data": img.data,
                }
            }));
        }
        for c in &m.tool_calls {
            let input = serde_json::from_str::<Value>(&c.input_json).unwrap_or(json!({}));
            parts.push(json!({
                "type": "tool_use",
                "id": c.id,
                "name": c.name,
                "input": input,
            }));
        }
    } else {
        for r in &m.tool_results {
            parts.push(json!({
                "type": "tool_result",
                "tool_use_id": r.tool_use_id,
                "content": r.text,
                "is_error": r.is_error,
            }));
        }
        for img in &m.images {
            parts.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": img.mime_type,
                    "data": img.data,
                }
            }));
        }
        if !m.text.is_empty() {
            parts.push(json!({ "type": "text", "text": m.text }));
        }
    }
    if parts.is_empty() {
        parts.push(json!({ "type": "text", "text": " " }));
    }
    // cache_control is returned to where the client placed it. The marker means
    // "cache the prefix up to the end of this block": on the last block we would
    // cache more than we were asked to, and pay for writing an extra prefix.
    // The block type comes from normalization; if it's absent (an OpenAI client sets
    // the marker on the whole message), we fall back to the last block.
    if let Some(cc) = &m.cache_control {
        let target = m.cache_control_target.as_deref();
        let idx = target
            .and_then(|t| {
                parts.iter().rposition(|b| {
                    b.get("type").and_then(|v| v.as_str()) == Some(t)
                })
            })
            .unwrap_or_else(|| parts.len().saturating_sub(1));
        if let Some(block) = parts.get_mut(idx) {
            block["cache_control"] = cc.clone();
        }
    }
    json!({ "role": role, "content": parts })
}

/// Anthropic requires alternating roles and a single user message with all
/// tool_results after the assistant message with tool_use. OpenAI-like clients
/// send the results as separate messages — we glue consecutive
/// messages of the same role into one.
fn merge_anthropic_messages(msgs: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for msg in msgs {
        let merged = match out.last_mut() {
            Some(last)
                if last.get("role").and_then(|r| r.as_str())
                    == msg.get("role").and_then(|r| r.as_str()) =>
            {
                if let (Some(lc), Some(mc)) = (
                    last.get_mut("content").and_then(|c| c.as_array_mut()),
                    msg.get("content").and_then(|c| c.as_array()),
                ) {
                    lc.extend(mc.iter().cloned());
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if !merged {
            out.push(msg);
        }
    }
    out
}

fn extract_api_error(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let take = |s: &str| s.chars().take(240).collect::<String>();
    v.get("error")
        .and_then(|e| {
            e.get("message")
                .and_then(|m| m.as_str())
                .or_else(|| e.as_str())
        })
        .map(take)
        .or_else(|| v.get("message").and_then(|m| m.as_str()).map(take))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_filter_keeps_only_chat_models() {
        assert!(is_chat_model(&json!({"id": "a", "type": "language"})));
        assert!(is_chat_model(&json!({"id": "a"})));
        assert!(!is_chat_model(&json!({"id": "a", "type": "transcription"})));
        assert!(!is_chat_model(&json!({"id": "a", "type": "speech"})));
    }

    #[test]
    fn zero_priced_detects_free_models_only() {
        assert!(is_zero_priced(&json!({"pricing": {"input": "0", "output": "0"}})));
        assert!(is_zero_priced(&json!({"pricing": {"prompt": "0", "completion": "0"}})));
        assert!(!is_zero_priced(&json!({"pricing": {"input": "0", "output": "2.5"}})));
        assert!(!is_zero_priced(&json!({"pricing": {"input": 0.5}})));
        assert!(!is_zero_priced(&json!({"id": "x"})));
        assert!(!is_zero_priced(&json!({"pricing": {}})));
    }
    use crate::types::{AppSettings, UnifiedTurnRequest};

    #[test]
    fn parses_openai_delta_event() {
        let event = json!({
            "choices": [{ "delta": { "content": "Hello" }, "finish_reason": null }]
        });
        let mut assistant = String::new();
        let mut thinking = String::new();
        let mut finish = String::new();
        let (mut ui, mut uo, mut cr, mut rt) = (0, 0, 0, 0);
        let mut seen = false;
        let mut tools = Vec::new();
        process_event(
            &event, &mut assistant, &mut thinking, &mut finish,
            &mut ui, &mut uo, &mut cr, &mut rt, &mut seen, &mut tools, &None,
        );
        assert_eq!(assistant, "Hello");
        assert!(thinking.is_empty());
        assert!(!seen);
    }

    #[test]
    fn parses_reasoning_and_usage_event() {
        let event = json!({
            "choices": [{ "delta": { "reasoning_content": "thinking" }, "finish_reason": "stop" }],
            "usage": {
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "prompt_tokens_details": { "cached_tokens": 3 },
                "completion_tokens_details": { "reasoning_tokens": 2 }
            }
        });
        let mut assistant = String::new();
        let mut thinking = String::new();
        let mut finish = String::new();
        let (mut ui, mut uo, mut cr, mut rt) = (0, 0, 0, 0);
        let mut seen = false;
        let mut tools = Vec::new();
        process_event(
            &event, &mut assistant, &mut thinking, &mut finish,
            &mut ui, &mut uo, &mut cr, &mut rt, &mut seen, &mut tools, &None,
        );
        assert_eq!(thinking, "thinking");
        assert_eq!(finish, "stop");
        // OpenAI's prompt_tokens includes cached_tokens — input is normalized
        // to the non-cached part, cache is accounted for separately.
        assert_eq!(ui, 7);
        assert_eq!(uo, 5);
        assert_eq!(cr, 3);
        assert_eq!(rt, 2);
        assert!(seen);
    }

    #[test]
    fn pricing_bills_cache_read_at_reduced_rate() {
        let settings = AppSettings::default();
        // qwen → 0.50 USD per 1M input. 1M non-cached input = 0.50;
        // 1M cache read = 0.05 (0.1x).
        let (cost, eq) = crate::pricing::calculate_costs(
            &settings,
            BackendKind::External,
            "qwen3-coder",
            1_000_000,
            0,
            1_000_000,
        );
        assert!((eq - 0.55).abs() < 1e-9, "0.5 + 0.05, got {eq}");
        // Without cache — as before.
        let (_, eq_nocache) = crate::pricing::calculate_costs(&settings, BackendKind::External, "qwen3-coder", 1_000_000, 0, 0);
        assert!((eq_nocache - 0.5).abs() < 1e-9);
        let _ = cost;
    }

    async fn spawn_mock_openai() -> String {
        use axum::{routing::{get, post}, Json, Router};

        async fn models() -> Json<Value> {
            Json(json!({
                "data": [
                    { "id": "mock-model-1", "context_length": 128000 },
                    { "id": "vendor/mock-model-2" }
                ]
            }))
        }

        async fn completions() -> impl axum::response::IntoResponse {
            let events = [
                json!({"choices":[{"delta":{"reasoning_content":"rea"}}]}),
                json!({"choices":[{"delta":{"reasoning_content":"son"}}]}),
                json!({"choices":[{"delta":{"content":"Hel"}}]}),
                json!({"choices":[{"delta":{"content":"lo"},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":4}}),
            ];
            let mut body = String::new();
            for e in events {
                body.push_str(&format!("data: {}

", e));
            }
            body.push_str("data: [DONE]

");
            (
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                body,
            )
        }

        let app = Router::new()
            .route("/v1/models", get(models))
            .route("/v1/chat/completions", post(completions));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn test_backend(base_url: &str) -> Arc<ExternalBackend> {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        ExternalBackend::new(
            ExternalProviderConfig {
                id: "mock".into(),
                display_name: "Mock".into(),
                base_url: base_url.into(),
                api_key: Some("test-key".into()),
                enabled: true,
                api_format: ExternalApiFormat::Openai,
                manual_models: Vec::new(),
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: Default::default(),
                max_output_tokens: None,
                conversation_memory: true,
                free_only: false,
            },
            settings,
            log,
        )
    }

    #[tokio::test]
    async fn warm_up_lists_models_from_mock() {
        let base = spawn_mock_openai().await;
        let backend = test_backend(&base);
        let models = backend.warm_up(true).await.expect("warm up");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].native_id, "mock-model-1");
        assert!(models[0].gateway_id.starts_with("claude-fable-acp-"));
        assert!(crate::models::is_claude_desktop_compatible_id(&models[0].gateway_id));
        assert_eq!(models[0].max_input_tokens, 128000);
        assert!(models.iter().any(|m| m.native_id == "vendor/mock-model-2"));
        assert!(models.iter().all(|m| m.gateway_id.starts_with("claude-fable-acp-")));
        assert!(backend.get_status().await.ready);
    }

    #[tokio::test]
    async fn warm_up_falls_back_to_manual_models_when_endpoint_missing() {
        use axum::{http::StatusCode, routing::get, Router};
        let app = Router::new().route("/v1/models", get(|| async { StatusCode::NOT_FOUND }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let backend = ExternalBackend::new(
            ExternalProviderConfig {
                id: "manual".into(),
                display_name: "Manual".into(),
                base_url: format!("http://{addr}"),
                api_key: None,
                enabled: true,
                api_format: ExternalApiFormat::Anthropic,
                manual_models: vec![crate::types::ExternalManualModel {
                    id: "claude-sonnet-4-5".into(),
                    name: Some("My Sonnet".into()),
                }],
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: Default::default(),
                max_output_tokens: None,
                conversation_memory: false,
                free_only: false,
            },
            settings,
            log,
        );
        let models = backend.warm_up(true).await.expect("manual fallback");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].native_id, "claude-sonnet-4-5");
        assert_eq!(models[0].display_name, "My Sonnet");
        assert!(models[0].gateway_id.starts_with("claude-fable-acp-"));
        assert!(crate::models::decode_gateway_model_id(&models[0].gateway_id).is_some());
    }

    #[tokio::test]
    async fn anthropic_warm_up_and_streaming_turn() {
        use axum::{http::HeaderMap, routing::{get, post}, Json, Router};

        async fn models(headers: HeaderMap) -> Json<Value> {
            assert_eq!(headers.get("x-api-key").and_then(|v| v.to_str().ok()), Some("ant-key"));
            assert_eq!(headers.get("anthropic-version").and_then(|v| v.to_str().ok()), Some("2023-06-01"));
            Json(json!({
                "data": [
                    { "id": "claude-opus-4-6", "display_name": "Claude Opus 4.6" }
                ]
            }))
        }

        async fn messages(headers: HeaderMap) -> impl axum::response::IntoResponse {
            assert_eq!(headers.get("x-api-key").and_then(|v| v.to_str().ok()), Some("ant-key"));
            let events = [
                json!({"type":"message_start","message":{"usage":{"input_tokens":20,"cache_read_input_tokens":5}}}),
                json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"think"}}),
                json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"Done"}}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}),
                json!({"type":"message_stop"}),
            ];
            let mut body = String::new();
            for e in events {
                body.push_str(&format!("data: {e}\n\n"));
            }
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], body)
        }

        let app = Router::new()
            .route("/v1/models", get(models))
            .route("/v1/messages", post(messages));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let backend = ExternalBackend::new(
            ExternalProviderConfig {
                id: "ant".into(),
                display_name: "Anthropic Custom".into(),
                base_url: format!("http://{addr}"),
                api_key: Some("ant-key".into()),
                enabled: true,
                api_format: ExternalApiFormat::Anthropic,
                manual_models: Vec::new(),
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: Default::default(),
                max_output_tokens: None,
                conversation_memory: false,
                free_only: false,
            },
            settings,
            log,
        );

        let listed = backend.warm_up(true).await.expect("anthropic warm_up");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].display_name, "Claude Opus 4.6");
        assert!(listed[0].gateway_id.starts_with("claude-fable-acp-"));

        let req = UnifiedTurnRequest {
            model: Some("claude-opus-4-6".into()),
            system: "sys".into(),
            messages: vec![NormalizedMessage {
                role: "user".into(),
                text: "hi".into(),
                images: vec![],
                ..Default::default()
            }],
            requested_effort: Some(ThoughtLevel::Medium),
            thinking_disabled: false,
            thinking_budget: None,
            requested_speed: None,
            cwd: None,
            ..Default::default()
        };
        let turn = backend
            .run_turn("claude-opus-4-6", &req, None, None)
            .await
            .expect("anthropic turn");
        assert_eq!(turn.assistant_text, "Done");
        assert_eq!(turn.thinking_text, "think");
        assert_eq!(turn.usage.input_tokens, 20);
        assert_eq!(turn.usage.output_tokens, 7);
        assert_eq!(turn.usage.cache_read_tokens, 5);
    }

    #[tokio::test]
    async fn run_turn_streams_sse_end_to_end() {
        let base = spawn_mock_openai().await;
        let backend = test_backend(&base);
        backend.warm_up(true).await.expect("warm up");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let req = UnifiedTurnRequest {
            model: Some("mock-model-1".into()),
            system: "sys".into(),
            messages: vec![NormalizedMessage {
                role: "user".into(),
                text: "hi".into(),
                images: vec![],
                ..Default::default()
            }],
            requested_effort: None,
            thinking_disabled: false,
            thinking_budget: None,
            requested_speed: None,
            cwd: None,
            ..Default::default()
        };
        let turn = backend
            .run_turn("mock-model-1", &req, Some(tx), None)
            .await
            .expect("run turn");
        assert_eq!(turn.assistant_text, "Hello");
        assert_eq!(turn.thinking_text, "reason");
        assert_eq!(turn.stop_reason, "end_turn");
        assert_eq!(turn.usage.input_tokens, 12);
        assert_eq!(turn.usage.output_tokens, 4);
        assert!(turn.usage.measured);

        let mut streamed = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let StreamEvent::Text(t) = ev {
                streamed.push_str(&t);
            }
        }
        assert_eq!(streamed, "Hello");
    }

    #[test]
    fn extracts_error_message() {
        let body = r#"{"error":{"message":"Invalid API key","type":"auth"}}"#;
        assert_eq!(extract_api_error(body).as_deref(), Some("Invalid API key"));
        assert!(extract_api_error("not json").is_none());
    }

    fn msg(role: &str, text: &str) -> NormalizedMessage {
        NormalizedMessage { role: role.into(), text: text.into(), ..Default::default() }
    }

    #[test]
    fn openai_messages_split_tool_results_and_attach_calls() {
        let mut assistant = msg("assistant", "watching");
        assistant.tool_calls.push(NormalizedToolCall {
            id: "call_1".into(),
            name: "Read".into(),
            input_json: "{\"path\":\"a.rs\"}".into(),
        });
        let out = openai_messages(&assistant);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["role"], "assistant");
        assert_eq!(out[0]["tool_calls"][0]["id"], "call_1");
        assert_eq!(out[0]["tool_calls"][0]["function"]["name"], "Read");
        assert_eq!(out[0]["tool_calls"][0]["function"]["arguments"], "{\"path\":\"a.rs\"}");

        let mut user = msg("user", "");
        user.tool_results.push(crate::types::NormalizedToolResult {
            tool_use_id: "call_1".into(),
            text: "file body".into(),
            is_error: false,
        });
        let out = openai_messages(&user);
        assert_eq!(out.len(), 1, "tool-only message becomes one role:tool message");
        assert_eq!(out[0]["role"], "tool");
        assert_eq!(out[0]["tool_call_id"], "call_1");
        assert_eq!(out[0]["content"], "file body");
    }

    #[test]
    fn anthropic_message_serializes_blocks_and_drops_placeholder_thinking() {
        let mut assistant = msg("assistant", "text");
        assistant.thinking_blocks.push(crate::types::NormalizedThinkingBlock {
            text: "thought".into(),
            signature: THINKING_SIGNATURE_PLACEHOLDER.into(),
        });
        assistant.thinking_blocks.push(crate::types::NormalizedThinkingBlock {
            text: "real".into(),
            signature: "real-sig".into(),
        });
        assistant.tool_calls.push(NormalizedToolCall {
            id: "toolu_1".into(),
            name: "Bash".into(),
            input_json: "{\"cmd\":\"ls\"}".into(),
        });
        let v = anthropic_message(&assistant);
        let content = v["content"].as_array().unwrap();
        let thinking: Vec<_> = content.iter().filter(|b| b["type"] == "thinking").collect();
        assert_eq!(thinking.len(), 1, "placeholder-signed thinking must be dropped");
        assert_eq!(thinking[0]["signature"], "real-sig");
        assert!(content.iter().any(|b| b["type"] == "tool_use" && b["id"] == "toolu_1" && b["input"]["cmd"] == "ls"));
        assert!(content.iter().any(|b| b["type"] == "text"));

        let mut user = msg("user", "and question");
        user.tool_results.push(crate::types::NormalizedToolResult {
            tool_use_id: "toolu_1".into(),
            text: "out".into(),
            is_error: true,
        });
        let v = anthropic_message(&user);
        let content = v["content"].as_array().unwrap();
        let tr = content.iter().find(|b| b["type"] == "tool_result").expect("tool_result block");
        assert_eq!(tr["tool_use_id"], "toolu_1");
        assert_eq!(tr["is_error"], true);
    }

    #[test]
    fn merge_anthropic_messages_glues_consecutive_same_role() {
        let mut u1 = msg("user", "");
        u1.tool_results.push(crate::types::NormalizedToolResult { tool_use_id: "a".into(), text: "r1".into(), is_error: false });
        let mut u2 = msg("user", "");
        u2.tool_results.push(crate::types::NormalizedToolResult { tool_use_id: "b".into(), text: "r2".into(), is_error: false });
        let merged = merge_anthropic_messages(vec![
            anthropic_message(&msg("user", "question")),
            anthropic_message(&msg("assistant", "answer")),
            anthropic_message(&u1),
            anthropic_message(&u2),
        ]);
        assert_eq!(merged.len(), 3);
        let results: Vec<_> = merged[2]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["type"] == "tool_result")
            .collect();
        assert_eq!(results.len(), 2, "split tool results merge into one user message");
    }

    #[test]
    fn openai_sse_tool_calls_accumulate_by_index() {
        let events = [
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"Read","arguments":""}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"pa"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"x\"}"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
        ];
        let mut assistant = String::new();
        let mut thinking = String::new();
        let mut finish = String::new();
        let (mut ui, mut uo, mut cr, mut rt) = (0, 0, 0, 0);
        let mut seen = false;
        let mut tools = Vec::new();
        for event in events {
            process_event(
                &event, &mut assistant, &mut thinking, &mut finish,
                &mut ui, &mut uo, &mut cr, &mut rt, &mut seen, &mut tools, &None,
            );
        }
        assert_eq!(finish, "tool_calls");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].0, "call_1");
        assert_eq!(tools[0].1, "Read");
        assert_eq!(tools[0].2, "{\"path\":\"x\"}");
    }

    #[test]
    fn anthropic_sse_tool_use_and_signature_collected() {
        let events = [
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-real"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_9","name":"Bash","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"ls\"}"}}),
            json!({"type":"content_block_stop","index":1}),
        ];
        let mut assistant = String::new();
        let mut thinking = String::new();
        let mut finish = String::new();
        let (mut ui, mut uo, mut cr) = (0, 0, 0);
        let mut seen = false;
        let mut state = AnthropicStreamState::default();
        let mut calls = Vec::new();
        let mut sig = None;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        for event in events {
            assert!(process_anthropic_event(
                &event, &mut assistant, &mut thinking, &mut finish,
                &mut ui, &mut uo, &mut cr, &mut seen, &mut state, &mut calls, &mut sig,
                &Some(tx.clone()),
            ).is_none());
        }
        assert_eq!(thinking, "hmm");
        assert_eq!(sig.as_deref(), Some("sig-real"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "toolu_9");
        assert_eq!(calls[0].input_json, "{\"cmd\":\"ls\"}");
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        let sig_event = events.iter().find_map(|ev| match ev {
            StreamEvent::ThinkingSignature(s) => Some(s.clone()),
            _ => None,
        });
        assert_eq!(sig_event.as_deref(), Some("sig-real"));
    }

    #[tokio::test]
    async fn anthropic_tool_call_round_trip_end_to_end() {
        use axum::{extract::State as AxState, http::HeaderMap, routing::post, Router};
        use tokio::sync::Mutex as TokMutex;

        type SharedBody = Arc<TokMutex<Option<Value>>>;

        async fn messages(
            AxState(shared): AxState<SharedBody>,
            headers: HeaderMap,
            body: axum::body::Bytes,
        ) -> impl axum::response::IntoResponse {
            assert_eq!(headers.get("x-api-key").and_then(|v| v.to_str().ok()), Some("ant-key"));
            *shared.lock().await = serde_json::from_slice(&body).ok();
            let events = [
                json!({"type":"message_start","message":{"usage":{"input_tokens":30}}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_new","name":"Read","input":{}}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"x\"}"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}),
                json!({"type":"message_stop"}),
            ];
            let mut body = String::new();
            for e in events {
                body.push_str(&format!("data: {e}\n\n"));
            }
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], body)
        }

        let shared: SharedBody = Arc::new(TokMutex::new(None));
        let app = Router::new()
            .route("/v1/messages", post(messages))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let backend = ExternalBackend::new(
            ExternalProviderConfig {
                id: "ant".into(),
                display_name: "Anthropic Custom".into(),
                base_url: format!("http://{addr}"),
                api_key: Some("ant-key".into()),
                enabled: true,
                api_format: ExternalApiFormat::Anthropic,
                manual_models: Vec::new(),
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: Default::default(),
                max_output_tokens: None,
                conversation_memory: false,
                free_only: false,
            },
            settings,
            log,
        );

        let mut prior_assistant = msg("assistant", "");
        prior_assistant.tool_calls.push(NormalizedToolCall {
            id: "toolu_old".into(),
            name: "Read".into(),
            input_json: "{\"path\":\"a\"}".into(),
        });
        let mut user = msg("user", "");
        user.tool_results.push(crate::types::NormalizedToolResult {
            tool_use_id: "toolu_old".into(),
            text: "content".into(),
            is_error: false,
        });
        let req = UnifiedTurnRequest {
            model: Some("claude-opus-4-6".into()),
            system: "sys".into(),
            messages: vec![prior_assistant, user],
            tools: vec![crate::types::NormalizedTool {
                name: "Read".into(),
                description: "read a file".into(),
                input_schema: json!({"type":"object","properties":{"path":{"type":"string"}}}),
                cache_control: None,
            }],
            max_tokens: Some(8192),
            ..Default::default()
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let turn = backend
            .run_turn("claude-opus-4-6", &req, Some(tx), None)
            .await
            .expect("anthropic tool turn");
        assert_eq!(turn.stop_reason, "tool_use");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].id, "toolu_new");
        assert_eq!(turn.tool_calls[0].input_json, "{\"path\":\"x\"}");
        let streamed = rx.try_recv().expect("streamed tool use");
        match streamed {
            StreamEvent::ToolUse { id, name, .. } => {
                assert_eq!(id, "toolu_new");
                assert_eq!(name, "Read");
            }
            other => panic!("expected ToolUse event, got {:?}", std::mem::discriminant(&other)),
        }

        let sent = shared.lock().await.clone().expect("captured request body");
        assert_eq!(sent["max_tokens"], 8192, "client max_tokens passes through");
        assert_eq!(sent["tools"][0]["name"], "Read");
        assert_eq!(sent["tools"][0]["input_schema"]["properties"]["path"]["type"], "string");
        let msgs = sent["messages"].as_array().unwrap();
        let has_tool_use = msgs.iter().any(|m| {
            m["content"].as_array().map(|c| c.iter().any(|b| b["type"] == "tool_use" && b["id"] == "toolu_old")).unwrap_or(false)
        });
        let has_tool_result = msgs.iter().any(|m| {
            m["content"].as_array().map(|c| c.iter().any(|b| b["type"] == "tool_result" && b["tool_use_id"] == "toolu_old" && b["content"] == "content")).unwrap_or(false)
        });
        assert!(has_tool_use, "history tool_use serialized upstream: {msgs:?}");
        assert!(has_tool_result, "history tool_result serialized upstream: {msgs:?}");
    }

    #[tokio::test]
    async fn unlimited_max_tokens_omitted_for_openai_and_reserved_for_anthropic() {
        use axum::{extract::State as AxState, routing::post, Router};
        use tokio::sync::Mutex as TokMutex;

        type SharedBodies = Arc<TokMutex<Vec<(String, Value)>>>;

        async fn capture(
            AxState(shared): AxState<SharedBodies>,
            uri: axum::extract::OriginalUri,
            body: axum::body::Bytes,
        ) -> impl axum::response::IntoResponse {
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            shared.lock().await.push((uri.path().to_string(), parsed));
            let mut out = String::new();
            if uri.path().ends_with("chat/completions") {
                out.push_str("data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
            } else {
                for e in [
                    json!({"type":"message_start","message":{"usage":{"input_tokens":1}}}),
                    json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"ok"}}),
                    json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
                    json!({"type":"message_stop"}),
                ] {
                    out.push_str(&format!("data: {e}\n\n"));
                }
            }
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], out)
        }

        let shared: SharedBodies = Arc::new(TokMutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/chat/completions", post(capture))
            .route("/v1/messages", post(capture))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mk = |format: ExternalApiFormat, cap: Option<u32>| {
            let settings = Arc::new(RwLock::new(AppSettings::default()));
            let log: LogFn = Arc::new(|_, _, _| {});
            ExternalBackend::new(
                ExternalProviderConfig {
                    id: "cap-test".into(),
                    display_name: "Cap Test".into(),
                    base_url: format!("http://{addr}"),
                    api_key: None,
                    enabled: true,
                    api_format: format,
                    manual_models: Vec::new(),
                    proxy_mode: crate::types::ProxyMode::Disabled,
                    proxy_url: None,
                    extra_headers: Default::default(),
                    max_output_tokens: cap,
                    conversation_memory: false,
                    free_only: false,
                },
                settings,
                log,
            )
        };
        let req = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![msg("user", "hi")],
            max_tokens: None,
            ..Default::default()
        };

        // No limit: OpenAI — the field isn't sent at all.
        mk(ExternalApiFormat::Openai, None)
            .run_turn("m", &req, None, None)
            .await
            .expect("openai unlimited turn");
        // No limit: Anthropic — a required field, large headroom.
        mk(ExternalApiFormat::Anthropic, None)
            .run_turn("m", &req, None, None)
            .await
            .expect("anthropic unlimited turn");
        // Explicit provider config still works as the ceiling.
        mk(ExternalApiFormat::Openai, Some(4096))
            .run_turn("m", &req, None, None)
            .await
            .expect("openai capped turn");
        // 0 in config means no limit.
        mk(ExternalApiFormat::Openai, Some(0))
            .run_turn("m", &req, None, None)
            .await
            .expect("openai zero-cap turn");

        let bodies = shared.lock().await;
        let openai_unlimited = &bodies[0].1;
        assert!(
            openai_unlimited.get("max_tokens").is_none(),
            "unlimited OpenAI omits max_tokens: {openai_unlimited:?}"
        );
        let anthropic_unlimited = &bodies[1].1;
        assert_eq!(
            anthropic_unlimited["max_tokens"], 64000,
            "unlimited Anthropic uses large reserve: {anthropic_unlimited:?}"
        );
        let openai_capped = &bodies[2].1;
        assert_eq!(openai_capped["max_tokens"], 4096, "provider cap applies: {openai_capped:?}");
        let openai_zero = &bodies[3].1;
        assert!(
            openai_zero.get("max_tokens").is_none(),
            "zero cap behaves as unlimited: {openai_zero:?}"
        );
    }

    #[test]
    fn reasoning_mem_keys_and_eviction() {
        assert!(reasoning_key("", &[]).is_none());
        assert_eq!(reasoning_key("text", &[]).as_deref(), Some("text"));
        let inputs = vec!["{\"a\":1}".to_string()];
        assert_eq!(reasoning_key("", &inputs).as_deref(), Some("\u{0}{\"a\":1}"));

        // Canonicalization: whitespace and key order don't affect the key.
        let streamed = vec!["{\"cmd\":\"ls\",\"workdir\":\"/tmp\"}".to_string()];
        let reserialized = vec!["{\"workdir\":\"/tmp\",\"cmd\":\"ls\"}".to_string()];
        let spaced = vec!["{ \"cmd\": \"ls\", \"workdir\": \"/tmp\" }".to_string()];
        assert_eq!(
            reasoning_key("", &streamed),
            reasoning_key("", &reserialized),
            "reordered keys give the same key"
        );
        assert_eq!(reasoning_key("", &streamed), reasoning_key("", &spaced), "whitespace doesn't affect");
        // Semantically different args — different key.
        let other = vec!["{\"cmd\":\"ls -la\"}".to_string()];
        assert_ne!(reasoning_key("", &streamed), reasoning_key("", &other));
        // Non-JSON string — as-is.
        let raw = vec!["not json".to_string()];
        assert!(reasoning_key("", &raw).is_some());

        let mut mem = ReasoningMem::default();
        mem.store("k1".into(), "r1");
        mem.store("k1".into(), "different");
        assert_eq!(mem.get("k1"), Some("r1"), "first value isn't overwritten");
        mem.store("k2".into(), "");
        assert_eq!(mem.get("k2"), None, "empty reasoning is not stored");
        for i in 0..REASONING_MEM_CAP * 2 {
            mem.store(format!("key{i}"), "r");
        }
        assert!(mem.order.len() <= REASONING_MEM_CAP, "cap is held");
        assert!(mem.get("k1").is_none(), "old ones get evicted");
    }

    #[test]
    fn openai_messages_injects_client_thinking_as_reasoning() {
        let mut assistant = msg("assistant", "response");
        assistant.thinking_blocks.push(crate::types::NormalizedThinkingBlock {
            text: "customer's thought".into(),
            signature: THINKING_SIGNATURE_PLACEHOLDER.into(),
        });
        let out = openai_messages(&assistant);
        assert_eq!(out[0]["reasoning_content"], "customer's thought");

        let plain = openai_messages(&msg("assistant", "response"));
        assert!(plain[0].get("reasoning_content").is_none(), "no thinking field");

        let user = openai_messages(&msg("user", "question"));
        assert!(user[0].get("reasoning_content").is_none(), "user without reasoning");
    }

    #[tokio::test]
    async fn reasoning_memory_reinjected_on_next_turn() {
        use axum::{extract::State as AxState, routing::post, Router};
        use tokio::sync::Mutex as TokMutex;

        type SharedBodies = Arc<TokMutex<Vec<Value>>>;

        async fn capture(
            AxState(shared): AxState<SharedBodies>,
            body: axum::body::Bytes,
        ) -> impl axum::response::IntoResponse {
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            shared.lock().await.push(parsed);
            let events = [
                json!({"choices":[{"delta":{"reasoning_content":"part"}}]}),
                json!({"choices":[{"delta":{"reasoning_content":"thought"}}]}),
                json!({"choices":[{"delta":{"content":"Response"},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":3}}),
            ];
            let mut out = String::new();
            for e in events {
                out.push_str(&format!("data: {e}\n\n"));
            }
            out.push_str("data: [DONE]\n\n");
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], out)
        }

        let shared: SharedBodies = Arc::new(TokMutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/chat/completions", post(capture))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let backend = test_backend(&format!("http://{addr}"));
        let turn1 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![msg("user", "hello")],
            max_tokens: None,
            ..Default::default()
        };
        backend.run_turn("m", &turn1, None, None).await.expect("turn 1");

        // Turn 2 as Codex sends it: reply text in history, no reasoning.
        let turn2 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![
                msg("user", "hello"),
                msg("assistant", "Response"),
                msg("user", "continue"),
            ],
            max_tokens: None,
            ..Default::default()
        };
        backend.run_turn("m", &turn2, None, None).await.expect("turn 2");

        let bodies = shared.lock().await;
        assert_eq!(bodies.len(), 2);
        let first_history = bodies[0]["messages"].as_array().unwrap();
        assert!(
            first_history.iter().all(|m| m.get("reasoning_content").is_none()),
            "first turn without reasoning: {first_history:?}"
        );
        let second_history = bodies[1]["messages"].as_array().unwrap();
        let assistant_msg = second_history
            .iter()
            .find(|m| m["role"] == "assistant")
            .expect("assistant in history");
        assert_eq!(
            assistant_msg["reasoning_content"], "partthought",
            "recalled reasoning substituted: {assistant_msg:?}"
        );
    }



    #[test]
    fn reconstruct_window_appends_only_new_tail() {
        // Chain: sys, u1, a1(reasoning), no tool-result pair. Client window
        // reshaped: a1 without a text part never exists — exact echo; junk
        // bridge before it is unknown and sits left of the anchor — discarded.
        let chain = vec![
            json!({"role":"system","content":"sys"}),
            json!({"role":"user","content":"question1"}),
            json!({"role":"assistant","content":"answer1","reasoning_content":"long reasoning about question number one, more than forty characters"}),
        ];
        let incoming = vec![
            json!({"role":"system","content":"sys"}),
            json!({"role":"user","content":"junk bridge, unknown"}),
            json!({"role":"assistant","content":"answer1","reasoning_content":"long reasoning about question number one, more than forty characters"}),
            json!({"role":"user","content":"question2"}),
        ];
        let (out, _) = reconstruct_window(&chain, incoming);
        let roles_text: Vec<String> = out
            .iter()
            .map(|m| format!("{}:{}", m["role"].as_str().unwrap(), m["content"].as_str().unwrap_or("")))
            .collect();
        assert_eq!(
            roles_text,
            vec!["system:sys", "user:question1", "assistant:answer1", "user:question2"],
            "bridge discarded, tail appended, chain order preserved: {roles_text:?}"
        );
    }

    #[test]
    fn reconstruct_window_falls_back_when_nothing_known() {
        let chain = vec![
            json!({"role":"user","content":"old"}),
            json!({"role":"assistant","content":"old answer"}),
        ];
        let incoming = vec![
            json!({"role":"user","content":"all rewritten compactly"}),
        ];
        let (out, _) = reconstruct_window(&chain, incoming.clone());
        assert_eq!(out, incoming, "no anchor — window as is, chain will be reassembled");
    }

    #[test]
    fn reconstruct_window_known_duplicates_in_tail_dropped() {
        // Re-receiving the same tool-output in the tail (retry re-send)
        // must not duplicate it in the chain.
        let chain = vec![
            json!({"role":"user","content":"u"}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"exec","arguments":"{\"cmd\":\"ls\"}"}}]}),
            json!({"role":"tool","tool_call_id":"c1","content":"output"}),
        ];
        let incoming = vec![
            json!({"role":"assistant","content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"exec","arguments":"{\"cmd\": \"ls\"}"}}]}),
            json!({"role":"tool","tool_call_id":"c1","content":"output"}),
            json!({"role":"user","content":"new"}),
        ];
        let (out, _) = reconstruct_window(&chain, incoming);
        let kinds: Vec<&str> = out.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(kinds, vec!["user", "assistant", "tool", "user"], "no duplication: {kinds:?}");
    }


    #[test]
    fn reconstruct_window_rejects_foreign_dialog_same_key() {
        // Two independent dialogues with one prompt_cache_key (routing key,
        // not a conversation id): a foreign window only has an old echo ("hi"),
        // The chain tail is missing — the chain must not be mixed in, window as is.
        let chain = vec![
            json!({"role":"user","content":"hi"}),
            json!({"role":"assistant","content":"expanded answer from the first dialogue"}),
            json!({"role":"user","content":"continuation of the first dialogue"}),
            json!({"role":"assistant","content":"another answer from the first dialogue"}),
        ];
        let incoming = vec![
            json!({"role":"user","content":"hi"}),
            json!({"role":"assistant","content":"ok"}),
            json!({"role":"user","content":"a completely different question"}),
        ];
        let (out, _) = reconstruct_window(&chain, incoming.clone());
        assert_eq!(out, incoming, "a foreign dialogue is not mixed with the chain");
    }

    #[test]
    fn conv_chains_store_drops_oversized_chain() {
        let mut chains = ConvChains::default();
        let big = vec![json!({"role":"user","content":"x".repeat(CONV_CHAIN_MAX_BYTES + 10)})];
        chains.store("k", big);
        assert!(chains.get("k").is_none(), "the chain that outgrew its limit was reset");
        let small = vec![json!({"role":"user","content":"ok"})];
        chains.store("k", small.clone());
        assert_eq!(chains.get("k"), Some(&small));
    }


    #[test]
    fn reconstruct_window_falls_back_on_rewritten_tool_output() {
        // Same call id, but different output — history rewritten (rerun/edit):
        // Exact echo of the tail doesn't prove immutability, we trust the client window.
        let chain = vec![
            json!({"role":"user","content":"u"}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"exec","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"c1","content":"old output"}),
        ];
        let incoming = vec![
            json!({"role":"tool","tool_call_id":"c1","content":"new output"}),
            json!({"role":"assistant","content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"exec","arguments":"{}"}}]}),
            json!({"role":"user","content":"continue"}),
        ];
        let (out, _) = reconstruct_window(&chain, incoming.clone());
        assert_eq!(out, incoming, "rewritten tool-output — fallback");
    }

    #[test]
    fn reconstruct_window_falls_back_on_reordered_echoes() {
        let chain = vec![
            json!({"role":"user","content":"u1"}),
            json!({"role":"assistant","content":"a1"}),
            json!({"role":"user","content":"u2"}),
            json!({"role":"assistant","content":"a2"}),
        ];
        let incoming = vec![
            json!({"role":"assistant","content":"a2"}),
            json!({"role":"assistant","content":"a1"}),
            json!({"role":"user","content":"new"}),
        ];
        let (out, _) = reconstruct_window(&chain, incoming.clone());
        assert_eq!(out, incoming, "rearranged echo — fallback");
    }

    #[tokio::test]
    async fn conversation_chain_survives_restructured_window() {
        use axum::{extract::State as AxState, routing::post, Router};
        use tokio::sync::Mutex as TokMutex;

        type SharedBodies = Arc<TokMutex<Vec<Value>>>;

        async fn capture(
            AxState(shared): AxState<SharedBodies>,
            body: axum::body::Bytes,
        ) -> impl axum::response::IntoResponse {
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            shared.lock().await.push(parsed);
            let events = [
                json!({"choices":[{"delta":{"reasoning_content":"expanded reasoning about the response to the greeting, long"}}]}),
                json!({"choices":[{"delta":{"content":"Response"},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":3}}),
            ];
            let mut out = String::new();
            for e in events {
                out.push_str(&format!("data: {e}\n\n"));
            }
            out.push_str("data: [DONE]\n\n");
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], out)
        }

        let shared: SharedBodies = Arc::new(TokMutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/chat/completions", post(capture))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let backend = test_backend(&format!("http://{addr}"));
        let turn1 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![msg("user", "hi")],
            max_tokens: None,
            prompt_cache_key: Some("01a24ef3-615a-72b1-9801-e164d519f73f".into()),
            ..Default::default()
        };
        backend.run_turn("m", &turn1, None, None).await.expect("turn 1");

        // Turn 2 as in Codex: the window is restructured — instead of the original "hi"
        // a bridge retelling, then exact echo of the response, then a new question.
        let mut bridge = msg("user", "previously the user asked hi");
        bridge.text = "previously the user asked hi".into();
        let turn2 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![
                bridge,
                msg("assistant", "Response"),
                msg("user", "continue"),
            ],
            max_tokens: None,
            prompt_cache_key: Some("01a24ef3-615a-72b1-9801-e164d519f73f".into()),
            ..Default::default()
        };
        backend.run_turn("m", &turn2, None, None).await.expect("turn 2");

        let bodies = shared.lock().await;
        assert_eq!(bodies.len(), 2);
        let h1 = bodies[0]["messages"].as_array().unwrap();
        let h2 = bodies[1]["messages"].as_array().unwrap();
        // First messages of turn 2 — exact copy of turn 1 plus
        // the generated response: strict append-only continuation.
        assert_eq!(h2.len(), h1.len() + 2, "chain + assistant + new tail: {h2:?}");
        for (i, m) in h1.iter().enumerate() {
            assert_eq!(&h2[i], m, "prefix unchanged at position {i}");
        }
        assert_eq!(h2[h1.len()]["role"], "assistant");
        assert_eq!(h2[h1.len()]["content"], "Response");
        assert_eq!(h2[h1.len()]["reasoning_content"], "expanded reasoning about the response to the greeting, long");
        let last = h2.last().unwrap();
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"], "continue", "new question at the end: {last:?}");
        // The bridge didn't make it upstream — it was a reworked version of the old one.
        assert!(
            !h2.iter().any(|m| m["content"].as_str().unwrap_or("").contains("retelling") || m["content"].as_str().unwrap_or("").contains("previous user")),
            "bridge thrown out: {h2:?}"
        );
    }

    #[tokio::test]
    async fn conversation_chain_reset_after_full_rewrite() {
        use axum::{extract::State as AxState, routing::post, Router};
        use tokio::sync::Mutex as TokMutex;

        type SharedBodies = Arc<TokMutex<Vec<Value>>>;

        async fn capture(
            AxState(shared): AxState<SharedBodies>,
            body: axum::body::Bytes,
        ) -> impl axum::response::IntoResponse {
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            shared.lock().await.push(parsed);
            let events = [
                json!({"choices":[{"delta":{"content":"Answer"},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":3}}),
            ];
            let mut out = String::new();
            for e in events {
                out.push_str(&format!("data: {e}\n\n"));
            }
            out.push_str("data: [DONE]\n\n");
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], out)
        }

        let shared: SharedBodies = Arc::new(TokMutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/chat/completions", post(capture))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let backend = test_backend(&format!("http://{addr}"));
        let turn1 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![msg("user", "hi")],
            max_tokens: None,
            prompt_cache_key: Some("01a24c78-be92-7de1-9eb5-3a4edf6c8b42".into()),
            ..Default::default()
        };
        backend.run_turn("m", &turn1, None, None).await.expect("turn 1");

        // Compaction rewrote everything: nothing known — the flow proceeds as is,
        // the chain is reassembled on the new base and keeps growing.
        let turn2 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![
                msg("user", "Compressed conversation summary"),
                msg("user", "go on"),
            ],
            max_tokens: None,
            prompt_cache_key: Some("01a24c78-be92-7de1-9eb5-3a4edf6c8b42".into()),
            ..Default::default()
        };
        backend.run_turn("m", &turn2, None, None).await.expect("turn 2");

        let turn3 = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![
                msg("user", "Compressed conversation summary"),
                msg("assistant", "Response"),
                msg("user", "next"),
                msg("assistant", "Response"),
                msg("user", "and more"),
            ],
            max_tokens: None,
            prompt_cache_key: Some("01a24c78-be92-7de1-9eb5-3a4edf6c8b42".into()),
            ..Default::default()
        };
        backend.run_turn("m", &turn3, None, None).await.expect("turn 3");

        let bodies = shared.lock().await;
        let h2 = bodies[1]["messages"].as_array().unwrap();
        let h3 = bodies[2]["messages"].as_array().unwrap();
        assert_eq!(h2[0]["content"], "Compressed conversation summary", "the rewritten window passed unchanged");
        assert!(
            h3.len() >= h2.len(),
            "after rebuilding the chain grows again: h2={} h3={}",
            h2.len(),
            h3.len()
        );
    }

    #[test]
    fn anthropic_message_attaches_cache_control_to_last_block() {
        let mut m = msg("user", "text");
        m.cache_control = Some(json!({"type": "ephemeral"}));
        let v = anthropic_message(&m);
        let blocks = v["content"].as_array().unwrap();
        let last = blocks.last().unwrap();
        assert_eq!(last["cache_control"], json!({"type": "ephemeral"}), "marker on the last block: {v:?}");
        assert_eq!(last["text"], "text");

        // Without a marker — the field never appears at all.
        let plain = anthropic_message(&msg("user", "text"));
        assert!(plain["content"][0].get("cache_control").is_none());
    }

    #[test]
    fn cache_control_lands_on_the_block_client_marked() {
        // The client marked the image block, and text comes after it. The marker
        // must stay on the image: otherwise we cache text beyond
        // the requested prefix and overpay for writing it.
        let mut m = msg("user", "");
        m.images.push(crate::types::ImageAttachment {
            data: "AAA".into(),
            mime_type: "image/png".into(),
        });
        m.text = "caption after the image".into();
        m.cache_control = Some(json!({"type": "ephemeral"}));
        m.cache_control_target = Some("image".into());

        let v = anthropic_message(&m);
        let blocks = v["content"].as_array().unwrap();
        let image = blocks.iter().find(|b| b["type"] == "image").unwrap();
        assert_eq!(
            image["cache_control"],
            json!({"type": "ephemeral"}),
            "marker on the marked block, not on the last one: {v:?}"
        );
        let text = blocks.iter().find(|b| b["type"] == "text").unwrap();
        assert!(text.get("cache_control").is_none(), "extra block is not cached");

        // Unknown/missing type — previous behavior (last block).
        let mut fallback = msg("user", "text");
        fallback.cache_control = Some(json!({"type": "ephemeral"}));
        fallback.cache_control_target = Some("no-such".into());
        let fv = anthropic_message(&fallback);
        assert_eq!(fv["content"][0]["cache_control"], json!({"type": "ephemeral"}));
    }

    #[test]
    fn anthropic_message_cache_control_survives_tool_result_merge() {
        let mut m = NormalizedMessage {
            role: "user".into(),
            ..Default::default()
        };
        m.tool_results.push(crate::types::NormalizedToolResult {
            tool_use_id: "t1".into(),
            text: "result".into(),
            is_error: false,
        });
        m.text = "tail".into();
        m.cache_control = Some(json!({"type": "ephemeral"}));
        let v = anthropic_message(&m);
        let blocks = v["content"].as_array().unwrap();
        let last = blocks.last().unwrap();
        assert_eq!(last["cache_control"], json!({"type": "ephemeral"}));
        // The marker is exactly on the last block (text), not on tool_result.
        assert!(blocks[0].get("cache_control").is_none());
    }

    #[tokio::test]
    async fn openai_body_carries_prompt_cache_key() {
        use axum::{extract::State as AxState, routing::post, Router};
        use tokio::sync::Mutex as TokMutex;

        type SharedBodies = Arc<TokMutex<Vec<Value>>>;

        async fn capture(
            AxState(shared): AxState<SharedBodies>,
            body: axum::body::Bytes,
        ) -> impl axum::response::IntoResponse {
            let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            shared.lock().await.push(parsed);
            let out = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_string();
            ([(axum::http::header::CONTENT_TYPE, "text/event-stream")], out)
        }

        let shared: SharedBodies = Arc::new(TokMutex::new(Vec::new()));
        let app = Router::new()
            .route("/v1/chat/completions", post(capture))
            .with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let backend = test_backend(&format!("http://{addr}"));
        let mut turn = UnifiedTurnRequest {
            model: Some("m".into()),
            messages: vec![msg("user", "hello")],
            max_tokens: None,
            ..Default::default()
        };
        turn.prompt_cache_key = Some("conv-42".into());
        backend.run_turn("m", &turn, None, None).await.expect("turn");

        let bodies = shared.lock().await;
        assert_eq!(bodies[0]["prompt_cache_key"], "conv-42", "key passed through to the body: {:?}", bodies[0]);
    }

    #[test]
    fn extra_headers_reach_request() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let mut extra = std::collections::HashMap::new();
        extra.insert("x-zeta".to_string(), "1".to_string());
        extra.insert("x-alpha".to_string(), "2".to_string());
        let backend = ExternalBackend::new(
            ExternalProviderConfig {
                id: "mock".into(),
                display_name: "Mock".into(),
                base_url: "http://localhost:1".into(),
                api_key: None,
                enabled: true,
                api_format: ExternalApiFormat::Openai,
                manual_models: Vec::new(),
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: extra,
                max_output_tokens: None,
                conversation_memory: false,
                free_only: false,
            },
            settings,
            log,
        );
        let req = backend.apply_auth(reqwest::Client::new().get("http://localhost:1/"));
        let built = req.build().expect("request");
        assert_eq!(built.headers().get("x-zeta").unwrap(), "1");
        assert_eq!(built.headers().get("x-alpha").unwrap(), "2");
    }
}
