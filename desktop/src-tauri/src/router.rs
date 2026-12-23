use crate::acp_client::{AcpBackend, AcpEndpointConfig, LogFn, StreamSink};
use crate::cancel::CancelToken;
use crate::codex_client::CodexBackend;
use crate::external_client::ExternalBackend;
use crate::discovery::{resolve_cursor_executable, resolve_runtime_executable, ANTIGRAVITY_BINARY_NAMES};
use crate::models::{
    assign_unique_display_names, decode_gateway_model_id, peel_effort_and_speed_suffixes,
    strip_revision_date_suffix, to_gateway_model_id,
};
use crate::pricing::{default_api_pricing, estimate_tokens_from_chars, uses_per_token_billing};
use crate::types::{
    AccountQuotaReport, AppSettings, BackendHealthStatus, BackendKind, BackendModelEntry, SpeedMode,
    ThoughtLevel, TurnResult, UnifiedTurnRequest,
};
use futures::future::join_all;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

enum TitleRoute {
    /// Explicit model id/alias from the settings — single shot, old behavior.
    Pinned(String),
    /// Ordered free candidates, best first; rotation crosses backend boundaries.
    FreePool(Vec<BackendModelEntry>),
}

#[derive(Clone)]
pub enum BackendInstance {
    Acp(Arc<AcpBackend>),
    Codex(Arc<CodexBackend>),
    External(Arc<ExternalBackend>),
}

impl BackendInstance {
    pub fn key(&self) -> &str {
        match self {
            Self::Acp(a) => &a.cfg.key,
            Self::Codex(c) => &c.key,
            Self::External(e) => &e.key,
        }
    }

    pub fn kind(&self) -> BackendKind {
        match self {
            Self::Acp(a) => a.cfg.kind,
            Self::Codex(_) => BackendKind::Codex,
            Self::External(_) => BackendKind::External,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Acp(a) => &a.cfg.label,
            Self::Codex(c) => &c.label,
            Self::External(e) => &e.cfg.display_name,
        }
    }

    pub async fn warm_up(&self, force: bool) -> Result<usize, String> {
        match self {
            Self::Acp(a) => a.warm_up(force).await.map(|v| v.len()),
            Self::Codex(c) => c.warm_up(force).await.map(|v| v.len()),
            Self::External(e) => e.warm_up(force).await.map(|v| v.len()),
        }
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        match self {
            Self::Acp(a) => a.list_models().await,
            Self::Codex(c) => c.list_models().await,
            Self::External(e) => e.list_models().await,
        }
    }

    pub async fn get_status(&self) -> BackendHealthStatus {
        match self {
            Self::Acp(a) => a.get_status().await,
            Self::Codex(c) => c.get_status().await,
            Self::External(e) => e.get_status().await,
        }
    }

    pub async fn run_turn(
        &self,
        native_model_id: &str,
        req: &UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<TurnResult, String> {
        match self {
            Self::Acp(a) => a.run_turn(native_model_id, req, sink, cancel).await,
            Self::Codex(c) => c.run_turn(native_model_id, req, sink, cancel).await,
            Self::External(e) => e.run_turn(native_model_id, req, sink, cancel).await,
        }
    }

    pub async fn shutdown(&self) {
        match self {
            Self::Acp(a) => a.shutdown().await,
            Self::Codex(c) => c.shutdown().await,
            Self::External(e) => e.shutdown().await,
        }
    }
}

/// Service requests that ask for a chat title. Clients send them over the same
/// protocol and to the same model as regular turns, but this is not user work:
/// Claude Code uses "You are a helpful assistant… short title for a task",
/// Codex uses "Generate a concise, single-line task title". Such turns drag the
/// whole context along just to produce one short line, so they can be routed to
/// a free model.
pub fn is_title_generation_request(req: &UnifiedTurnRequest) -> bool {
    const MARKERS: [&str; 5] = [
        "short title for a task that will be created",
        "Generate a concise, single-line task title",
        "job is to provide a short title",
        // OpenCode title agent.
        "You name conversations so the user can find them later",
        "Reply with only a different title.",
    ];
    if MARKERS.iter().any(|marker| req.system.contains(marker)) {
        return true;
    }
    // A service prompt opens with its instruction ("You are a helpful
    // assistant...", "Generate a concise..."), so only the head of the last
    // user turns is inspected. Marker text deeper in an ordinary message is a
    // quote — an annotation citing this function, a pasted transcript — and
    // intercepting it silently reroutes the user's work to a free model.
    const MESSAGE_WINDOW_CHARS: usize = 160;
    req.messages
        .iter()
        .rev()
        .take(2)
        .filter(|m| m.role.eq_ignore_ascii_case("user"))
        .any(|m| {
            let head: String = m.text.chars().take(MESSAGE_WINDOW_CHARS).collect();
            MARKERS.iter().any(|marker| head.contains(marker))
        })
}

/// Model slug without its provider prefix and free marker, used to share a
/// context window between providers that publish the same model.
fn context_slug(native_id: &str) -> String {
    let mut slug = native_id.trim().to_lowercase();
    if let Some(pos) = slug.rfind('/') {
        slug = slug[pos + 1..].to_string();
    }
    for suffix in ["-free", ":free"] {
        if let Some(stripped) = slug.strip_suffix(suffix) {
            slug = stripped.to_string();
        }
    }
    slug
}

pub fn is_model_disabled(settings: &AppSettings, m: &BackendModelEntry) -> bool {    settings.disabled_models.iter().any(|d| {
        d.eq_ignore_ascii_case(&m.qualified_id) || d.eq_ignore_ascii_case(&m.gateway_id)
    })
}

/// Replacing incoming id per user rules: exact match,
/// then lowercase, then without the [1m] suffix, then without the revision date.
fn lookup_model_map<'a>(
    map: &'a HashMap<String, String>,
    raw: &str,
    stripped_1m: &str,
) -> Option<&'a str> {
    map.get(raw)
        .or_else(|| map.get(&raw.to_lowercase()))
        .or_else(|| map.get(stripped_1m))
        .or_else(|| strip_revision_date_suffix(stripped_1m).and_then(|u| map.get(u)))
        .map(|v| v.as_str())
}

const FLEX_MODEL_ID: &str = "flex";
const FLEX_ALT_MODEL_ID: &str = "ai-proxy-flex";

fn is_flex_model_slug(slug: &str) -> bool {
    slug.eq_ignore_ascii_case(FLEX_MODEL_ID) || slug.eq_ignore_ascii_case(FLEX_ALT_MODEL_ID)
}

/// Catalog aliases with an effort/speed suffix (like the free SWE ones at
/// `<base>-max`) keep the base native_id: when the probe matches the entry
/// exactly but carries a suffix beyond its id, the suffix becomes a hint.
fn implied_effort_speed_for_entry(probe: &str, m: &BackendModelEntry) -> (Option<ThoughtLevel>, Option<SpeedMode>) {
    let probe_slug = decode_gateway_model_id(probe).unwrap_or_else(|| probe.to_string());
    let (probe_base, probe_eff, probe_spd) = peel_effort_and_speed_suffixes(&probe_slug);
    let implies = probe_base != probe_slug
        && (probe_base.eq_ignore_ascii_case(&m.native_id)
            || probe_base.eq_ignore_ascii_case(&m.qualified_id));
    (
        if implies { probe_eff } else { None },
        if implies { probe_spd } else { None },
    )
}

fn flex_catalog_entry(max_input_tokens: u64) -> BackendModelEntry {
    BackendModelEntry {
        id: FLEX_MODEL_ID.to_string(),
        name: "AI Proxy Flex".to_string(),
        display_name: "AI Proxy Flex".to_string(),
        gateway_id: to_gateway_model_id(FLEX_MODEL_ID),
        supports_images: true,
        description: "Cost-aware routing across enabled models".to_string(),
        backend_key: "flex".to_string(),
        backend_kind: BackendKind::Flex,
        backend_label: "AI Proxy".to_string(),
        native_id: FLEX_MODEL_ID.to_string(),
        qualified_id: FLEX_MODEL_ID.to_string(),
        brand: "flex".to_string(),
        max_input_tokens,
        max_tokens: 16_384,
        supported_efforts: ThoughtLevel::SCALE.to_vec(),
        // Flex — a meta-model over the whole pool: fast modes it can always do,
        // because it routes to backends that support them
        // (or to deliberately fast flash/lightning classes).
        supported_speeds: vec![SpeedMode::Standard, SpeedMode::Fast, SpeedMode::Ultrafast],
        is_free: true,
        context_inferred: false,
    }
}

/// Provider errors do not share one shape, so quota/rate-limit exhaustion is
/// detected by the usual markers across vendors. False positives only cost a
/// deprioritization until the next snapshot refresh, never a hard exclusion.
pub fn looks_like_quota_exhaustion(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("429")
        || m.contains("rate limit")
        || m.contains("rate_limit")
        || m.contains("ratelimit")
        || m.contains("too many requests")
        || m.contains("resource_exhausted")
        || m.contains("resource exhausted")
        || m.contains("quota")
        || m.contains("insufficient")
        || m.contains("limit_reached")
        // «Free usage limit reached» in OpenCode and similar — with spaces,
        // and not snake_case: without them the backend's entire free pool stayed in the pool
        // after the fatal limit error.
        || m.contains("limit reached")
        || m.contains("usage limit")
        || m.contains("credits")
}

/// Weak free endpoint of the openrouter pool: kilo hands them out under its own
/// prefix (`kilo/...:free`, `kilo/kilo-auto/free`, `kilo/openrouter/free`),
/// and the `:free` suffix is a common openrouter marker in any backend. The models are weak,
/// and the transport itself, from observation, works or doesn't — not needed for real tasks,
/// at most for greetings in the low tier, and even there after all
/// the other free ones. Paid/strong kilo models (All filter) don't end up here:
/// they are marked non-free.
pub fn is_weak_free_endpoint(m: &BackendModelEntry) -> bool {
    if !m.is_free {
        return false;
    }
    let id = m.native_id.to_lowercase();
    id.starts_with("kilo/") || id.ends_with(":free")
}

/// Reflection of the own catalog: a backend whose provider points back
/// at this proxy (typical case — Codex CLI with `base_url = 127.0.0.1:8788`),
/// reports in model/list our own gateway aliases as its models. Such an entry —
/// not a new model, but a proxy→agent→proxy loop: it duplicates the direct entry
/// with an extra hop, the intermediary agent context, and the ID masked twice.
/// A real upstream cannot appear with such a prefix — it is our own invention.
fn is_reflected_catalog_echo(native_id: &str) -> bool {
    decode_gateway_model_id(native_id).is_some()
}

/// Model speed class by name: flash/lightning/nano/mini/haiku — these are
/// intentionally fast variants regardless of whether the backend has explicit
/// fast/ultrafast modes. Comparison by tokens, not by substring: «minimax»
/// — a vendor, not a mini-model.
pub fn is_fast_class_model(m: &BackendModelEntry) -> bool {
    const FAST_TOKENS: &[&str] = &["flash", "lightning", "nano", "mini", "haiku"];
    m.native_id
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|tok| FAST_TOKENS.contains(&tok))
}

/// The model is suitable for fast mode: either it is speed-classed by name,
/// or the backend supports fast/ultrafast for it.
fn speed_capable(m: &BackendModelEntry) -> bool {
    is_fast_class_model(m)
        || m.supported_speeds
            .iter()
            .any(|s| matches!(s, SpeedMode::Fast | SpeedMode::Ultrafast))
}

/// Size token in billions of parameters: `30b`, `1.7b`, `a3b` (active).
/// A weight class, not a generation: without trimming «7b» it would lose to «14b»,
/// as if it were an older version.
fn is_param_size_token(tok: &str) -> bool {
    let t = tok.strip_prefix('a').unwrap_or(tok);
    let Some(num) = t.strip_suffix('b') else {
        return false;
    };
    !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && num.bytes().any(|b| b.is_ascii_digit())
}

/// Removes size tokens from id, preserving dot separators inside versions
/// (`gemini-3.8` doesn't fall apart), but re-glues tokens back with a hyphen.
fn strip_param_size_tokens(lower: &str) -> String {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .filter(|tok| !tok.is_empty())
        .filter(|tok| !is_param_size_token(tok))
        .collect::<Vec<_>>()
        .join("-")
}

fn digit_group_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\d+").expect("valid digit regex"))
}

/// Model family and version for comparing generations in flex. Effort/speed-pins
/// and the `-1m` context suffix are stripped — they aren't about generation. Key is only
/// letters: `gemini-3-8-flash` (devin) and `gemini-3.8-flash` (antigravity) —
/// one family, though vendors use different separators. Models without digits at all
/// (adaptive, copilot.auto) have no version and never drop out.
fn generation_key_version(native_id: &str) -> (String, Vec<u32>) {
    let (base, _, _) = peel_effort_and_speed_suffixes(native_id);
    let lower = base.to_lowercase();
    let lower = lower.strip_suffix("-1m").unwrap_or(&lower).to_string();
    let no_sizes = strip_param_size_tokens(&lower);
    let key: String = no_sizes.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let version: Vec<u32> = digit_group_re()
        .find_iter(&no_sizes)
        .filter_map(|m| m.as_str().parse::<u32>().ok())
        .collect();
    (key, version)
}

fn version_lt(a: &[u32], b: &[u32]) -> bool {
    let len = a.len().max(b.len());
    for i in 0..len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x < y;
        }
    }
    false
}

/// Old generations don't take part in auto-selection: within each family
/// only records with the maximum version remain (`swe-1.x` lose)
/// `swe-2.1`, `gemini-3.5/3.6/3.7` — `3.8`, `gpt-5.x` — `gpt-6.x`).
/// Manual selection of old models is untouched — the filter lives only in flex.
/// The pool never empties: each family's max always survives, and versionless
/// records are never filtered at all.
fn filter_current_generations(pool: Vec<BackendModelEntry>) -> Vec<BackendModelEntry> {
    let mut max_per_family: HashMap<String, Vec<u32>> = HashMap::new();
    let keyed: Vec<(String, Vec<u32>)> = pool
        .iter()
        .map(|m| generation_key_version(&m.native_id))
        .collect();
    for (key, ver) in &keyed {
        if ver.is_empty() {
            continue;
        }
        let update = match max_per_family.get(key) {
            Some(cur) => version_lt(cur, ver),
            None => true,
        };
        if update {
            max_per_family.insert(key.clone(), ver.clone());
        }
    }
    let filtered: Vec<BackendModelEntry> = pool
        .into_iter()
        .zip(keyed.iter())
        .filter(|(_, (key, ver))| {
            ver.is_empty()
                || max_per_family
                    .get(key)
                    .map(|max| !version_lt(ver, max))
                    .unwrap_or(true)
        })
        .map(|(m, _)| m)
        .collect();
    filtered
}

/// Geo-blocked providers fail with an opaque precondition error; tell the
/// user exactly which knob fixes it instead of letting the raw message bubble
/// up unexplained.
fn annotate_geo_block(message: String, backend_label: &str) -> String {
    if crate::net::is_geo_block_error(&message) {
        format!(
            "{message} — looks like the provider is unavailable from your region. Set up a proxy for «{backend_label}» in Settings → Network and proxies."
        )
    } else {
        message
    }
}

/// Wrapper over stream-sink for flex rotation: events are forwarded to the client
/// live with no delays, and the counter marks the commit moment — the first visible
/// content (text or thoughts). While the counter is zero, a backend error is invisible
/// from the outside and safe to retry on another candidate. Usage is not
/// considered content: the final attempt's token counters simply overwrite
/// the intermediate ones. Without a sink (non-streaming client) the counter stays at zero —
/// any error is rotatable.
///
/// The third element is the forwarder's handle. The counter can be read only after it
/// is drained: by the time run_turn returns, the backend has already emitted everything it meant to
/// (its collector is joined before returning in all three clients), but the forwarder
/// drains the queue asynchronously — without waiting, a race could show zero
/// while content has already been sent, and rotation would print a second answer.
fn counting_sink(
    sink: &Option<StreamSink>,
) -> (Option<StreamSink>, Arc<AtomicUsize>, Option<tokio::task::JoinHandle<()>>) {
    let counter = Arc::new(AtomicUsize::new(0));
    let Some(real) = sink else {
        return (None, counter, None);
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<crate::acp_client::StreamEvent>();
    let real = real.clone();
    let counting = counter.clone();
    let handle = tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let is_content = match &ev {
                crate::acp_client::StreamEvent::Text(t) => !t.is_empty(),
                crate::acp_client::StreamEvent::Thinking(t) => !t.is_empty(),
                crate::acp_client::StreamEvent::Usage { .. } => false,
                crate::acp_client::StreamEvent::ThinkingSignature(_) => false,
                crate::acp_client::StreamEvent::ToolUse { .. } => true,
            };
            if is_content {
                counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            if real.send(ev).is_err() {
                break;
            }
        }
    });
    (Some(tx), counter, Some(handle))
}

fn effort_scale_rank(level: ThoughtLevel) -> usize {
    ThoughtLevel::SCALE.iter().position(|&v| v == level).unwrap_or(0)
}

/// On a truly-free model, saving reasoning tokens is pointless — the marginal
/// price is zero, and a hard task at low effort noticeably gets dumber. So the
/// classifier's High raises the effort to that model's maximum, but never
/// lowers it, and with client thinking disabled there is no escalation at all.
/// Paid and quota-based models keep the requested level — reasoning there costs
/// real resources. A model without effort support (empty supported_efforts:
/// copilot.auto, the OpenCode free pool) has nowhere to escalate to, so the
/// log must not claim «thinking max» where nothing changed.
fn escalate_effort_for_free_complex_task(
    effort: Option<ThoughtLevel>,
    classified: ThoughtLevel,
    is_free: bool,
    thinking_disabled: bool,
    supported_efforts: &[ThoughtLevel],
) -> Option<ThoughtLevel> {
    if !is_free || thinking_disabled || classified != ThoughtLevel::High {
        return effort;
    }
    let current = effort.unwrap_or(ThoughtLevel::Medium);
    // Explicitly disabled reasoning — a stronger signal than «even on Low»:
    // whoever chose None asked not to think at all, not to think weakly.
    if current == ThoughtLevel::None || effort_scale_rank(current) >= effort_scale_rank(ThoughtLevel::High) {
        return effort;
    }
    // Goal — the maximum the model really can do: for most it is Max,
    // but if the ceiling is lower, escalation still goes to the ceiling, not into the void.
    // A model without adjustable levels has nowhere to escalate — leave it as is.
    let Some(target) = supported_efforts
        .iter()
        .copied()
        .filter(|l| *l != ThoughtLevel::None)
        .max_by_key(|l| effort_scale_rank(*l))
    else {
        return effort;
    };
    if effort_scale_rank(target) <= effort_scale_rank(current) {
        return effort;
    }
    Some(target)
}

/// Subscription cost multiplier by remaining quota. Windows without a model
/// list apply to all models of the account; otherwise — only if the name from
/// the list matches the model id. Takes the worst (minimum) remaining
/// window: if at least one window is used up, it limits the whole account.
///
/// Grading: with a large reserve the quota is nearly free (already paid), toward
/// exhaustion the price grows, and a nearly empty window makes the account the last
/// selection — requests into it will soon just fail.
pub fn quota_cost_factor(report: &AccountQuotaReport, native_id: &str) -> Option<(f64, f64)> {
    if !report.signed_in || report.windows.is_empty() {
        return None;
    }
    let native = native_id.to_lowercase();
    let mut worst_remaining: Option<f64> = None;
    for w in &report.windows {
        let applies = w.models.is_empty()
            || w.models.iter().any(|pat| {
                let p = pat.trim().to_lowercase();
                !p.is_empty() && (native.contains(&p) || p.contains(&native))
            });
        if applies {
            worst_remaining = Some(match worst_remaining {
                None => w.remaining_percent,
                Some(x) => x.min(w.remaining_percent),
            });
        }
    }
    let remaining = worst_remaining?;
    let factor = if remaining < 5.0 {
        1.2
    } else if remaining < 20.0 {
        0.45
    } else if remaining < 50.0 {
        0.15
    } else {
        0.03
    };
    Some((factor, remaining))
}

fn flex_costs(
    settings: &AppSettings,
    m: &BackendModelEntry,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> (f64, f64) {
    let pricing = settings
        .custom_pricing
        .get(&m.native_id)
        .or_else(|| settings.custom_pricing.get(&m.qualified_id))
        .or_else(|| settings.custom_pricing.get(&m.gateway_id))
        .cloned()
        .unwrap_or_else(|| default_api_pricing(&m.native_id));
    let api_price = (pricing.input_per_1m_usd + pricing.output_per_1m_usd) / 2.0;
    let effective_cost = if uses_per_token_billing(settings, m.backend_kind, &pricing) {
        api_price
    } else if m.is_free {
        0.0
    } else {
        // Subscription CLI accounts are not free capacity, but they do not bill per token.
        // With fresh quota data the factor follows the remaining headroom.
        let factor = quotas
            .get(&m.backend_key)
            .and_then(|r| quota_cost_factor(r, &m.native_id))
            .map(|(f, _)| f)
            .unwrap_or(0.15);
        api_price * factor
    };
    (api_price, effective_cost)
}

fn flex_tier_rank(level: ThoughtLevel) -> u8 {
    match level {
        ThoughtLevel::None | ThoughtLevel::Minimal | ThoughtLevel::Low => 0,
        ThoughtLevel::Medium => 1,
        ThoughtLevel::High | ThoughtLevel::Xhigh | ThoughtLevel::Max => 2,
    }
}

/// Flex picks a tier from the actual request when the client did not ask for a
/// specific effort. This is a deterministic classifier, not a hidden model call:
/// it keeps latency and cost predictable while still sending small mechanical
/// edits to cheap models and long, multi-step work to stronger ones.
/// A greeting or short smalltalk without a task. We check by words, not
/// by substring: then «hello» is low, but «hello, add a button» stays
/// a working request and doesn't drop into the cheap tier just because of a polite
/// prefix.
fn is_trivial_smalltalk(prompt: &str) -> bool {
    const WORDS: &[&str] = &[
        "hello", "greetings", "hi", "hello there", "good", "good", "day", "morning", "evening",
        "how", "doing", "you", "you", "which", "which", "model", "who", "what", "can", "can",
        "thanks", "thank you", "bye",
        "hi", "hello", "hey", "there", "how", "are", "you", "what", "model", "who", "thanks", "thank", "bye",
    ];
    let words: Vec<&str> = prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    !words.is_empty() && words.iter().all(|w| WORDS.contains(w))
}

/// Keyword match on word starts: «test» must not fire on «latest», while
/// «debug» still matches «debugging». Keywords carrying punctuation
/// (multi-word phrases, «end-to-end», «one-liner») match as substrings.
fn mentions_keyword(prompt: &str, keyword: &str) -> bool {
    if keyword.chars().any(|c| !c.is_alphanumeric()) {
        return prompt.contains(keyword);
    }
    prompt
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(keyword))
}

fn classify_flex_task(request: Option<&UnifiedTurnRequest>) -> ThoughtLevel {
    let Some(req) = request else {
        return ThoughtLevel::Medium;
    };
    let last_user = req
        .messages
        .iter()
        .rev()
        .find(|m| m.role.eq_ignore_ascii_case("user"))
        .map(|m| m.text.as_str())
        .unwrap_or("");
    let prompt = last_user.to_lowercase();
    // The system prompt isn't counted toward task size: for agentic clients
    // (Copilot CLI, OpenBot, Devin itself) it invariably takes up tens of
    // kilobytes, and with it every request in total — including «hello» — crosses
    // the complexity threshold. Only messages carry the signal: both the user's text there,
    // and the materials inserted into the conversation.
    let total_chars = req
        .messages
        .iter()
        .map(|m| m.text.len())
        .sum::<usize>();
    let has_images = req.messages.iter().any(|m| !m.images.is_empty());
    let multi_turn = req.messages.len() > 8;

    const COMPLEX: &[&str] = &[
        "architecture",
        "refactor",
        "redesign",
        "design",
        "debug",
        "why it doesn't work",
        "fix the bug",
        "find the cause",
        "optimize",
        "secure",
        "insecure",
        "migration",
        "test",
        "untested",
        "implement",
        "root cause",
        "security",
        "performance",
        "end-to-end",
        "concurrency",
        "race condition",
    ];
    const SIMPLE: &[&str] = &[
        "translate",
        "rename",
        "reformat",
        "format",
        "in one line",
        "briefly",
        "what is",
        "how much will it be",
        "typo",
        "one-liner",
        "summarize",
        "shorten",
    ];

    if has_images {
        return ThoughtLevel::High;
    }
    // Pure smalltalk of the last message — a trivial task, no matter how many
    // no replies had been in the conversation: answer «hello» in a dialog context
    // is no harder than without context. Images above were already cut off: «hello»
    // with an image — that's a vision task, not smalltalk.
    if is_trivial_smalltalk(&prompt) {
        return ThoughtLevel::Low;
    }
    if multi_turn || total_chars > 4_000 || COMPLEX.iter().any(|k| mentions_keyword(&prompt, k)) {
        return ThoughtLevel::High;
    }
    if total_chars < 1_200 && SIMPLE.iter().any(|k| mentions_keyword(&prompt, k)) {
        return ThoughtLevel::Low;
    }
    ThoughtLevel::Medium
}

fn context_bonus(m: &BackendModelEntry) -> f64 {
    (m.max_input_tokens.max(1) as f64).ln() / 20.0
}

fn flex_score(
    settings: &AppSettings,
    m: &BackendModelEntry,
    tier: ThoughtLevel,
    median_api_price: f64,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> f64 {
    let (api_price, effective_cost) = flex_costs(settings, m, quotas);
    let ctx = context_bonus(m);
    match flex_tier_rank(tier) {
        // Low tier: real marginal cost only. The api_price of subscription/free
        // models is a fiction (what the model *would* cost per token), and using
        // it here made free capacity lose to cheap-looking quota consumption —
        // e.g. a free SWE model fell into the generic pricing bucket and lost to
        // gemini-flash even though the flash burns a finite quota window while
        // the SWE burns nothing. Context size is no bonus either: candidates are
        // pre-filtered to fit the prompt, and a trivial task gains nothing from
        // a bigger window. Weak openrouter-pool free endpoints carry a small
        // penalty: they lose to every other free model (ties at exactly zero)
        // and to a healthy-quota cheap subscription, but still beat burning
        // real quota — they are the greeting-grade last resort, not a target.
        0 => {
            // Speed class — a clear plus in low tier: tasks there are simple,
            // and a flash/nano model's one-second answer is worth more than a mythical
            // in quality, which isn't visible on «hello» anyway. Bonus is smaller
            // than the penalty of weak endpoints and doesn't outweigh the real cost
            // of paid ones — it only sorts the free ones among themselves: fast
            // reliable free, then fast kilo-free, then slow free.
            let fast_bonus = if is_fast_class_model(m) { 0.02 } else { 0.0 };
            effective_cost * 3.0 + if is_weak_free_endpoint(m) { 0.015 } else { 0.0 } - fast_bonus
        }
        1 => (api_price - median_api_price).abs() + effective_cost * 0.7 - ctx * 0.1,
        _ => -api_price + effective_cost * 1.5 - ctx * 0.2,
    }
}

fn choose_flex_model(
    settings: &AppSettings,
    candidates: &[BackendModelEntry],
    tier: ThoughtLevel,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> Option<BackendModelEntry> {
    if candidates.is_empty() {
        return None;
    }
    let mut prices: Vec<f64> = candidates
        .iter()
        .map(|m| flex_costs(settings, m, quotas).0)
        .collect();
    prices.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let median = prices.get(prices.len() / 2).copied().unwrap_or(0.0);

    let mut best: Option<(BackendModelEntry, f64)> = None;
    for candidate in candidates {
        let score = flex_score(settings, candidate, tier, median, quotas);
        let replace = match &best {
            None => true,
            Some((current, current_score)) => {
                score < *current_score - 0.000_001
                    || ((score - *current_score).abs() <= 0.000_001
                        && (candidate.max_input_tokens > current.max_input_tokens
                            || (candidate.max_input_tokens == current.max_input_tokens
                                && candidate.qualified_id < current.qualified_id)))
            }
        };
        if replace {
            best = Some((candidate.clone(), score));
        }
    }
    best.map(|(m, _)| m)
}

fn flex_candidates(
    all_models: &[BackendModelEntry],
    settings: &AppSettings,
    request: Option<&UnifiedTurnRequest>,
    tier: ThoughtLevel,
    speed: Option<SpeedMode>,
) -> Vec<BackendModelEntry> {
    let has_images = request
        .map(|r| r.messages.iter().any(|m| !m.images.is_empty()))
        .unwrap_or(false);
    let prompt_chars = request
        .map(|r| {
            r.system.len()
                + r.messages
                    .iter()
                    .map(|m| m.text.len())
                    .sum::<usize>()
        })
        .unwrap_or(0);
    let needed_tokens = if prompt_chars > 0 {
        estimate_tokens_from_chars(prompt_chars) + 1_024
    } else {
        0
    };

    let mut pool: Vec<BackendModelEntry> = all_models
        .iter()
        .filter(|m| {
            m.backend_kind != BackendKind::Flex
                && !is_model_disabled(settings, m)
                && (!has_images || m.supports_images)
        })
        .cloned()
        .collect();
    // Weak openrouter kilo endpoints — not for real tasks: from medium and
    // high they are excluded entirely; in low they remain a fallback option for
    // greetings. If the filter would have emptied the pool entirely (the user only
    // kilo), it isn't applied — an empty choice is worse than a weak one.
    if flex_tier_rank(tier) > 0 {
        let filtered: Vec<BackendModelEntry> = pool
            .iter()
            .filter(|m| !is_weak_free_endpoint(m))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            pool = filtered;
        }
    }
    // Older generations of each family drop out of auto-selection — manual
    // selection in the catalog, they don't touch it.
    pool = filter_current_generations(pool);
    // An explicitly requested fast mode narrows the pool to speed-focused models —
    // otherwise «fast» in the flex address would pick a random slow model,
    // which this mode doesn't even support. Fallback to the full pool if there are no fast
    // ones at all: a slow answer beats no answer.
    if matches!(speed, Some(SpeedMode::Fast) | Some(SpeedMode::Ultrafast)) {
        let filtered: Vec<BackendModelEntry> = pool
            .iter()
            .filter(|m| speed_capable(m))
            .cloned()
            .collect();
        if !filtered.is_empty() {
            pool = filtered;
        }
    }
    if needed_tokens == 0 {
        return pool;
    }
    let fitting: Vec<BackendModelEntry> = pool
        .iter()
        .filter(|m| m.max_input_tokens >= needed_tokens)
        .cloned()
        .collect();
    if fitting.is_empty() { pool } else { fitting }
}

pub struct RunTurnOutput {
    pub turn: TurnResult,
    pub backend_key: String,
    pub backend_label: String,
    pub backend_kind: BackendKind,
    pub effective_effort: Option<String>,
}

/// Result of resolving the target model. Direct — a concrete backend and model,
/// selected explicitly; Flex — auto-selection parameters, and the model itself is recomputed
/// on every rotation attempt (quotas degrade as errors occur).
pub enum ResolvedTarget {
    Direct {
        backend: BackendInstance,
        native_id: String,
        hint_effort: Option<ThoughtLevel>,
        hint_speed: Option<SpeedMode>,
    },
    Flex {
        tier: ThoughtLevel,
        classified: ThoughtLevel,
        speed: Option<SpeedMode>,
        client_pinned_tier: bool,
    },
}

#[derive(Debug, Clone)]
pub struct RunTurnError {
    pub message: String,
    pub backend_key: Option<String>,
    pub backend_label: Option<String>,
    pub backend_kind: Option<BackendKind>,
    pub resolved_model: Option<String>,
    pub effort: Option<String>,
    pub cancelled: bool,
}

impl From<String> for RunTurnError {
    fn from(message: String) -> Self {
        Self {
            message,
            backend_key: None,
            backend_label: None,
            backend_kind: None,
            resolved_model: None,
            effort: None,
            cancelled: false,
        }
    }
}

pub struct BackendRouter {
    backends: RwLock<Vec<BackendInstance>>,
    /// Last known non-empty catalog per backend key. Rebuilding backends (any
    /// settings save) constructs cold instances whose warm-up takes seconds —
    /// without this cache the whole catalog and the API blink out for that
    /// window. Persisted on disk so cold app starts serve models immediately.
    model_cache: RwLock<HashMap<String, Vec<BackendModelEntry>>>,
    /// Latest quota snapshots by account key (`provider` or
    /// `provider:account-id` — same scheme as backend keys). Updated by
    /// UI requests and a background task; Flex reads them when choosing a model.
    quota_snapshots: Arc<RwLock<HashMap<String, AccountQuotaReport>>>,
    /// Sticky flex choice per conversation: key — fingerprint of the first
    /// of the user message (+ cwd), the value — (backend_key,
    /// native_id, tier_rank, moment of choice). Without it, every dialog turn is a new
    /// auto-pick, and the interlocutor changes the model right in the middle of the conversation:
    /// on «which model are you» one backend answers SWE, and a reply later
    /// another confidently calls itself Claude. Stickiness is consistent, but not
    /// permanent: if the task tier grew, the quota dropped (<5%), the candidate failed
    /// or an hour passed — the choice is recomputed.
    flex_sticky: Mutex<HashMap<String, (String, String, u8, std::time::Instant)>>,
    settings: Arc<RwLock<AppSettings>>,
    log: LogFn,
    warmup_lock: Mutex<()>,
}

fn flex_sticky_still_valid(
    saved_rank: u8,
    current_rank: u8,
    backend_key: &str,
    native_id: &str,
    saved_at: std::time::Instant,
    quotas: &HashMap<String, AccountQuotaReport>,
) -> bool {
    if saved_at.elapsed() >= std::time::Duration::from_secs(3600) {
        return false;
    }
    // If the dialog started with «hello» (Low) and then moved to a real task
    // (Medium/High), we don't keep the whole conversation on a weak/greeting model.
    if current_rank > saved_rank {
        return false;
    }
    // If the sticky account's quota fell below 5%, we recompute the choice in advance,
    // without waiting for a real 429 on the next turn.
    if quotas
        .get(backend_key)
        .and_then(|r| quota_cost_factor(r, native_id))
        .is_some_and(|(factor, _)| factor >= 1.0)
    {
        return false;
    }
    true
}

/// Conversation stickiness key. The first user message stays stable
/// throughout the whole dialog — agentic clients send the history in full, — and cwd
/// separates parallel projects from one another. Collisions of identical openers
/// («hello» in two different chats) are harmless: such dialogs still got
/// would be identical auto-selection.
fn flex_conversation_key(req: &UnifiedTurnRequest) -> Option<String> {
    let first_user = req
        .messages
        .iter()
        .find(|m| m.role.eq_ignore_ascii_case("user"))?;
    if first_user.text.trim().is_empty() {
        return None;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if let Some(cwd) = &req.cwd {
        cwd.hash(&mut h);
    }
    first_user.text.trim().to_lowercase().hash(&mut h);
    Some(format!("{:x}", h.finish()))
}

fn model_cache_path() -> std::path::PathBuf {
    crate::discovery::ai_proxy_data_dir().join("model-cache.json")
}

fn load_model_cache() -> HashMap<String, Vec<BackendModelEntry>> {
    let path = model_cache_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    let mut cache: HashMap<String, Vec<BackendModelEntry>> = serde_json::from_str(&raw).unwrap_or_else(|e| {
        eprintln!("model-cache.json is corrupted, ignoring: {e}");
        HashMap::new()
    });
    // is_free in the cache is a snapshot of the rules of the app version that
    // recorded. Rules change (subscription CLI stopped being «free»),
    // and the cache fingerprint doesn't cover this field — so on load the field
    // is recomputed from the current rules of (kind, id, name). Otherwise
    // stale is_free=true (e.g. copilot.auto from an old version's cache)
    // would win the flex giveaway forever over honest free models.
    for entries in cache.values_mut() {
        for m in entries.iter_mut() {
            m.is_free = crate::models::infer_is_free(m.backend_kind, &m.native_id, &m.name);
            // gateway_id — also a snapshot of old rules: recomputing is idempotent
            // and reproduces the same id as the producer (for external
            // backends — via the shared helper `external_gateway_model_id`).
            m.gateway_id = if m.backend_kind == crate::types::BackendKind::External {
                let cfgid = m.backend_key.strip_prefix("ext:").unwrap_or(&m.backend_key);
                crate::models::external_gateway_model_id(cfgid, &m.native_id)
            } else {
                crate::models::to_gateway_model_id(&m.qualified_id)
            };
        }
    }
    cache
}

fn persist_model_cache(cache: &HashMap<String, Vec<BackendModelEntry>>) {
    let path = model_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string(cache) {
        Ok(json) => {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        Err(_) => {}
    }
}

/// Cheap change detector for cached catalogs: ids plus the fields that affect
/// routing and display. Counts alone miss in-place refreshes.
fn model_list_fingerprint(entries: &[BackendModelEntry]) -> String {
    let mut parts: Vec<String> = entries
        .iter()
        .map(|m| {
            format!(
                "{}|{}|{}|{}|{}",
                m.qualified_id,
                m.native_id,
                m.max_input_tokens,
                m.supported_efforts.len(),
                m.display_name
            )
        })
        .collect();
    parts.sort();
    parts.join(";")
}

/// Builds the backend instance for one custom ACP agent entry. Shared by the
/// full rebuild and the single-backend restart used after login/logout.
fn build_custom_acp_backend(
    custom: crate::types::CustomAcpAgentConfig,
    kilo_filter: crate::types::KiloFilterMode,
    settings: &Arc<RwLock<AppSettings>>,
    log: &LogFn,
) -> BackendInstance {
    let is_kilo = custom.id.to_lowercase().contains("kilo")
        || custom.name.to_lowercase().contains("kilo")
        || custom.command.to_lowercase().contains("kilo")
        || custom.args.iter().any(|a| a.to_lowercase().contains("kilocode"));
    let mut env = HashMap::new();
    for (k, v) in custom.env {
        env.insert(k, Some(v));
    }
    let auth = custom.auth_method_id.filter(|a| !a.trim().is_empty()).into_iter().collect();
    BackendInstance::Acp(AcpBackend::new(
        AcpEndpointConfig {
            key: format!("custom:{}", custom.id),
            kind: BackendKind::Custom,
            label: custom.name.clone(),
            executable: custom.command,
            args: custom.args,
            env_overrides: env,
            auth_method_ids: auth,
            supports_close_session: false,
            close_force_meta: false,
            qualified_prefix: format!("acp-{}.", custom.id),
            description_prefix: custom.name,
            opencode_filter: None,
            kilo_filter: is_kilo.then_some(kilo_filter),
            discovery_cwd: custom.cwd.filter(|c| !c.trim().is_empty()),
            identity_profile_dir: None,
        },
        settings.clone(),
        log.clone(),
    ))
}

impl BackendRouter {
    pub fn new(settings: Arc<RwLock<AppSettings>>, log: LogFn) -> Arc<Self> {
        Arc::new(Self {
            backends: RwLock::new(Vec::new()),
            model_cache: RwLock::new(load_model_cache()),
            quota_snapshots: Arc::new(RwLock::new(HashMap::new())),
            flex_sticky: Mutex::new(HashMap::new()),
            settings,
            log,
            warmup_lock: Mutex::new(()),
        })
    }

    pub async fn store_quota_snapshots(&self, reports: &[AccountQuotaReport]) {
        let mut cache = self.quota_snapshots.write().await;
        cache.clear();
        for r in reports {
            cache.insert(r.account_key.clone(), r.clone());
        }
    }

    /// A hard quota/rate-limit failure is fresher than any snapshot: degrade the
    /// cached windows of the failing account so flex stops feeding it right away
    /// instead of rediscovering the dead account on every request until the next
    /// background refresh (up to 10 minutes) overwrites the cache with the truth.
    /// Only windows applicable to the failed model are degraded — a dead Claude
    /// window says nothing about the Gemini one. The account stays selectable
    /// as a last resort — a transient 429 is not proof of exhaustion — but it
    /// becomes the most expensive choice.
    pub async fn note_quota_failure(&self, backend_key: &str, native_id: &str) {
        let mut cache = self.quota_snapshots.write().await;
        if let Some(report) = cache.get_mut(backend_key) {
            let native = native_id.to_lowercase();
            let mut matched = false;
            for w in &mut report.windows {
                let applies = w.models.is_empty()
                    || w.models.iter().any(|pat| {
                        let p = pat.trim().to_lowercase();
                        !p.is_empty() && (native.contains(&p) || p.contains(&native))
                    });
                if applies {
                    w.remaining_percent = 0.0;
                    w.used_percent = 100.0;
                    matched = true;
                }
            }
            if !matched {
                for w in &mut report.windows {
                    w.remaining_percent = 0.0;
                    w.used_percent = 100.0;
                }
            }
            return;
        }
        cache.insert(
            backend_key.to_string(),
            AccountQuotaReport {
                account_key: backend_key.to_string(),
                provider: String::new(),
                label: String::new(),
                email: None,
                signed_in: true,
                windows: vec![crate::types::QuotaWindowInfo {
                    label: "failure signal".to_string(),
                    used_percent: 100.0,
                    remaining_percent: 0.0,
                    resets_at: None,
                    window_minutes: None,
                    models: Vec::new(),
                }],
                error: None,
                verification_url: None,
                checked_at: String::new(),
            },
        );
    }

    pub async fn rebuild_backends(&self) {
        let old = {
            let mut g = self.backends.write().await;
            std::mem::take(&mut *g)
        };
        for b in old {
            b.shutdown().await;
        }

        let s = self.settings.read().await.clone();
        let mut next: Vec<BackendInstance> = Vec::new();

        struct AcpBase {
            provider: &'static str,
            kind: BackendKind,
            label: &'static str,
            args: Vec<String>,
            env: HashMap<String, Option<String>>,
            auth: Vec<String>,
            close_session: bool,
            close_force: bool,
            prefix: &'static str,
            desc: &'static str,
            opencode_filter: Option<(crate::types::OpenCodeFilterMode, Vec<String>)>,
        }

        fn push_acp(
            next: &mut Vec<BackendInstance>,
            settings_arc: &Arc<RwLock<AppSettings>>,
            log: &LogFn,
            s: &AppSettings,
            exe: Option<String>,
            base: AcpBase,
        ) {
            let Some(exe) = exe else { return };
            let accounts: Vec<crate::types::ProviderAccountConfig> =
                crate::accounts::accounts_for_provider(s, base.provider)
                    .into_iter()
                    .filter(|a| a.enabled)
                    .collect();
            if accounts.is_empty() && base.provider == "antigravity" {
                return;
            }
            // Default profile (user entering the CLI outside the app) — also
            // a full account: it stays active alongside managed accounts,
            // otherwise adding a second account would silently disable the main one.
            // Antigravity has no default profile — there are only managed accounts.
            let variants: Vec<Option<crate::types::ProviderAccountConfig>> = if base.provider == "antigravity" {
                accounts.into_iter().map(Some).collect()
            } else {
                let mut v: Vec<Option<crate::types::ProviderAccountConfig>> = vec![None];
                v.extend(accounts.into_iter().map(Some));
                v
            };
            let multi = variants.len() > 1;
            let default_first = base.provider != "antigravity";
            for (i, acc) in variants.into_iter().enumerate() {
                // Index among accounts (not among variants): with an active default
                // profile the first managed account must still be «1», not «2».
                let acc_i = if default_first { i.saturating_sub(1) } else { i };
                let mut env = base.env.clone();
                let mut args = base.args.clone();
                let mut prefix = base.prefix.to_string();
                if let Some(a) = &acc {
                    if base.provider == "antigravity" {
                        let app_data = a
                            .app_data_dir
                            .clone()
                            .filter(|v| !v.trim().is_empty())
                            .unwrap_or_else(|| "antigravity-acp".into());
                        args = vec![
                            "acp".into(),
                            format!("--gemini-dir={}", a.profile_dir),
                            format!("--app-data-dir={app_data}"),
                        ];
                        prefix = format!("agy-{}.", a.id);
                    } else {
                        env.extend(crate::accounts::profile_env_overrides(base.provider, a));
                        prefix = crate::accounts::account_model_prefix(base.provider, acc.as_ref(), base.prefix);
                    }
                }
                let key = crate::accounts::account_backend_key(base.provider, acc.as_ref());
                let label = if acc.is_some() {
                    crate::accounts::account_backend_label(base.label, acc_i, acc.as_ref())
                } else {
                    base.label.to_string()
                };
                let desc = if multi && acc.is_some() {
                    format!("{} {}", base.desc, acc_i + 1)
                } else {
                    base.desc.to_string()
                };
                next.push(BackendInstance::Acp(AcpBackend::new(
                    AcpEndpointConfig {
                        key,
                        kind: base.kind,
                        label,
                        executable: exe.clone(),
                        args,
                        env_overrides: env,
                        auth_method_ids: base.auth.clone(),
                        supports_close_session: base.close_session,
                        close_force_meta: base.close_force,
                        qualified_prefix: prefix,
                        description_prefix: desc,
                        opencode_filter: base.opencode_filter.clone(),
                        kilo_filter: None,
                        discovery_cwd: None,
                        identity_profile_dir: acc
                            .as_ref()
                            .filter(|a| a.managed)
                            .map(|a| std::path::PathBuf::from(&a.profile_dir)),
                    },
                    settings_arc.clone(),
                    log.clone(),
                )));
            }
        }

        if s.enable_devin {
            let exe = resolve_runtime_executable("devin", &["devin"], s.devin_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "devin",
                kind: BackendKind::Devin,
                label: "Devin",
                args: vec!["acp".into(), "--process-model".into(), s.process_model.as_str().into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: true,
                close_force: true,
                prefix: "",
                desc: "Devin",
                opencode_filter: None,
            });
        }

        if s.enable_antigravity {
            let exe = resolve_runtime_executable("antigravity", ANTIGRAVITY_BINARY_NAMES, s.antigravity_path.as_deref());
            let mut env = HashMap::new();
            env.insert("WSL_DISTRO_NAME".into(), Some("OpenBot".into()));
            env.insert("ANTIGRAVITY_CLI_NO_AUTO_UPDATE".into(), Some("1".into()));
            env.insert("AGY_CLI_NONINTERACTIVE_HEADLESS".into(), Some("true".into()));
            for k in [
                "ANTIGRAVITY_AGENT",
                "ANTIGRAVITY_AGENTAPI_EXE",
                "ANTIGRAVITY_APP_DATA_DIR",
                "ANTIGRAVITY_CONVERSATION_ID",
                "ANTIGRAVITY_CSRF_TOKEN",
                "ANTIGRAVITY_LS_ADDRESS",
                "ANTIGRAVITY_LS_VERSION",
                "ANTIGRAVITY_SOURCE_METADATA",
                "ANTIGRAVITY_TRAJECTORY_ID",
                "GEMINI_HOME",
            ] {
                env.insert(k.into(), None);
            }
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "antigravity",
                kind: BackendKind::Antigravity,
                label: "Antigravity",
                args: Vec::new(),
                env,
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "agy.",
                desc: "Antigravity",
                opencode_filter: None,
            });
        }

        if s.enable_opencode {
            let exe = resolve_runtime_executable("opencode", &["opencode"], s.opencode_path.as_deref());
            let mut env = HashMap::new();
            env.insert("OPENCODE_DISABLE_AUTOUPDATE".into(), Some("1".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "opencode",
                kind: BackendKind::Opencode,
                label: "OpenCode",
                args: vec!["acp".into()],
                env,
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "oc.",
                desc: "OpenCode",
                opencode_filter: Some((s.opencode_filter, s.opencode_providers.clone())),
            });
        }

        if s.enable_grok {
            let exe = resolve_runtime_executable("grok", &["grok"], s.grok_path.as_deref());
            let mut env = HashMap::new();
            env.insert("GROK_OAUTH2_REFERRER".into(), Some("openbot".into()));
            if std::env::var("GROK_MCP_STARTUP_TIMEOUT_SECS").map(|v| v.trim().is_empty()).unwrap_or(true)
                && std::env::var("MCP_TIMEOUT").map(|v| v.trim().is_empty()).unwrap_or(true)
            {
                env.insert("GROK_MCP_STARTUP_TIMEOUT_SECS".into(), Some("60".into()));
            }
            let mut auth_methods = Vec::new();
            if let Some(key) = s.xai_api_key.as_deref().map(|k| k.trim()).filter(|k| !k.is_empty()) {
                env.insert("XAI_API_KEY".into(), Some(key.to_string()));
                auth_methods.push("xai.api_key".to_string());
            }
            auth_methods.push("cached_token".to_string());
            let perm = if s.mode == crate::types::DevinMode::Ask {
                "default"
            } else {
                "bypassPermissions"
            };
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "grok",
                kind: BackendKind::Grok,
                label: "Grok Build",
                args: vec![
                    "--no-auto-update".into(),
                    "--permission-mode".into(),
                    perm.into(),
                    "agent".into(),
                    "stdio".into(),
                ],
                env,
                auth: auth_methods,
                close_session: false,
                close_force: false,
                prefix: "grok.",
                desc: "Grok",
                opencode_filter: None,
            });
        }

        if s.enable_codex {
            if let Some(exe) = resolve_runtime_executable("codex", &["codex"], s.codex_path.as_deref()) {
                let accounts: Vec<crate::types::ProviderAccountConfig> =
                    crate::accounts::accounts_for_provider(&s, "codex")
                        .into_iter()
                        .filter(|a| a.enabled)
                        .collect();
                // Just like in push_acp: the default Codex profile stays active
                // alongside managed accounts.
                let variants: Vec<Option<crate::types::ProviderAccountConfig>> = {
                    let mut v: Vec<Option<crate::types::ProviderAccountConfig>> = vec![None];
                    v.extend(accounts.into_iter().map(Some));
                    v
                };
                for (i, acc) in variants.into_iter().enumerate() {
                    let acc_i = i.saturating_sub(1);
                    let env = acc
                        .as_ref()
                        .map(|a| crate::accounts::profile_env_overrides("codex", a))
                        .unwrap_or_default();
                    next.push(BackendInstance::Codex(CodexBackend::new_with_profile(
                        exe.clone(),
                        crate::accounts::account_backend_key("codex", acc.as_ref()),
                        if acc.is_some() {
                            crate::accounts::account_backend_label("Codex", acc_i, acc.as_ref())
                        } else {
                            "Codex".to_string()
                        },
                        crate::accounts::account_model_prefix("codex", acc.as_ref(), "codex."),
                        env,
                        acc.as_ref()
                            .filter(|a| a.managed)
                            .map(|a| std::path::PathBuf::from(&a.profile_dir)),
                        self.settings.clone(),
                        self.log.clone(),
                    )));
                }
            }
        }

        if s.enable_copilot {
            let exe = resolve_runtime_executable("copilot", &["copilot"], s.copilot_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "copilot",
                kind: BackendKind::Copilot,
                label: "Copilot",
                args: vec!["--acp".into(), "--no-auto-update".into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "copilot.",
                desc: "GitHub Copilot",
                opencode_filter: None,
            });
        }

        if s.enable_cursor {
            let exe = resolve_cursor_executable(s.cursor_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "cursor",
                kind: BackendKind::Cursor,
                label: "Cursor",
                args: vec!["acp".into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "cursor.",
                desc: "Cursor",
                opencode_filter: None,
            });
        }

        if s.enable_cline {
            let exe = resolve_runtime_executable("cline", &["cline"], s.cline_path.as_deref());
            let mut env = HashMap::new();
            env.insert("CLINE_SESSION_BACKEND_MODE".into(), Some("local".into()));
            env.insert("CLINE_NO_AUTO_UPDATE".into(), Some("1".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "cline",
                kind: BackendKind::Cline,
                label: "Cline",
                args: vec!["--acp".into()],
                env,
                auth: vec!["cline".into()],
                close_session: false,
                close_force: false,
                prefix: "cline.",
                desc: "Cline",
                opencode_filter: None,
            });
        }

        if s.enable_mistral {
            let exe = resolve_runtime_executable("mistral", &["vibe-acp", "vibe"], s.mistral_path.as_deref());
            let mut env = HashMap::new();
            env.insert("VIBE_ENABLE_TELEMETRY".into(), Some("false".into()));
            env.insert("VIBE_EXPERIMENTAL_ENABLE_MODEL_CATALOG".into(), Some("true".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "mistral",
                kind: BackendKind::Mistral,
                label: "Mistral Vibe",
                args: Vec::new(),
                env,
                auth: vec!["browser-auth".into()],
                close_session: false,
                close_force: false,
                prefix: "mistral.",
                desc: "Mistral",
                opencode_filter: None,
            });
        }

        if s.enable_kimi {
            let exe = resolve_runtime_executable("kimi", &["kimi"], s.kimi_path.as_deref());
            let mut env = HashMap::new();
            env.insert("KIMI_CLI_NO_AUTO_UPDATE".into(), Some("1".into()));
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "kimi",
                kind: BackendKind::Kimi,
                label: "Kimi",
                args: vec!["acp".into()],
                env,
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "kimi.",
                desc: "Kimi",
                opencode_filter: None,
            });
        }

        if s.enable_hermes {
            let exe = resolve_runtime_executable("hermes", &["hermes"], s.hermes_path.as_deref());
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "hermes",
                kind: BackendKind::Hermes,
                label: "Hermes",
                args: vec!["acp".into()],
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "hermes.",
                desc: "Hermes",
                opencode_filter: None,
            });
        }

        if s.enable_claude {
            let exe = crate::discovery::resolve_claude_acp_executable(s.claude_path.as_deref());
            let via_npx = exe
                .as_deref()
                .map(|e| {
                    let lower = e.to_lowercase();
                    lower.ends_with("npx") || lower.ends_with("npx.cmd") || lower.ends_with("npx.exe")
                })
                .unwrap_or(false);
            let args = if via_npx {
                vec!["-y".into(), crate::discovery::CLAUDE_ACP_NPX_PACKAGE.into()]
            } else {
                Vec::new()
            };
            push_acp(&mut next, &self.settings, &self.log, &s, exe, AcpBase {
                provider: "claude",
                kind: BackendKind::Claude,
                label: "Claude Code",
                args,
                env: HashMap::new(),
                auth: Vec::new(),
                close_session: false,
                close_force: false,
                prefix: "claude.",
                desc: "Claude Code",
                opencode_filter: None,
            });
        }

        let kilo_filter = s.kilo_filter;
        for custom in s.custom_acp_agents.into_iter().filter(|c| c.enabled && !c.command.trim().is_empty()) {
            next.push(build_custom_acp_backend(custom, kilo_filter, &self.settings, &self.log));
        }

        for ext in s
            .external_providers
            .into_iter()
            .filter(|e| e.enabled && !e.base_url.trim().is_empty())
        {
            next.push(BackendInstance::External(ExternalBackend::new(
                ext,
                self.settings.clone(),
                self.log.clone(),
            )));
        }

        *self.backends.write().await = next;
    }

    /// Restarts one custom ACP backend in place: the running agent process is
    /// shut down and a cold replacement built from current settings takes its
    /// slot. CLI agents read their credentials once at process start, so after
    /// login/logout the running process keeps using whatever token (or lack of
    /// it) it started with — the user sees a valid login in the UI while every
    /// turn keeps failing auth. Returns true when a backend entry was cycled.
    pub async fn restart_custom_acp_backend(&self, agent_id: &str) -> bool {
        let key = format!("custom:{}", agent_id);
        let (old, pos) = {
            let mut g = self.backends.write().await;
            let Some(pos) = g.iter().position(|b| b.key() == key) else {
                return false;
            };
            (g.remove(pos), pos)
        };
        old.shutdown().await;
        // The shutdown can interleave with a concurrent full rebuild, which
        // already constructs a fresh instance for this key — don't duplicate.
        let already_rebuilt = self.backends.read().await.iter().any(|b| b.key() == key);
        if already_rebuilt {
            return true;
        }

        let s = self.settings.read().await.clone();
        let kilo_filter = s.kilo_filter;
        if let Some(custom) = s
            .custom_acp_agents
            .into_iter()
            .find(|c| c.id == agent_id && c.enabled && !c.command.trim().is_empty())
        {
            let fresh = build_custom_acp_backend(custom, kilo_filter, &self.settings, &self.log);
            let mut g = self.backends.write().await;
            let idx = pos.min(g.len());
            g.insert(idx, fresh);
        }
        // The cached catalog for this key deliberately stays: the fresh
        // backend re-fetches within seconds, and meanwhile the previous list
        // is a far better approximation than an empty gap.
        true
    }

    pub async fn warm_up(&self, force: bool) -> Vec<BackendModelEntry> {
        // No skip-when-non-empty fast path: it leaves cold backends un-warmed
        // whenever any other backend already had models. Warm backends answer
        // from their own cache and cost nothing, and the lock only prevents
        // concurrent stampedes.
        let _lock = self.warmup_lock.lock().await;
        let snapshot = self.backends.read().await.clone();
        let tasks = snapshot.iter().map(|b| async move {
            if let Err(e) = b.warm_up(force).await {
                (self.log)("warn", b.key(), &format!("Warm-up error: {e}"));
            }
        });
        join_all(tasks).await;
        self.list_models().await
    }

    pub async fn warm_up_one(&self, backend_key: &str, force: bool) -> Result<Vec<BackendModelEntry>, String> {
        let _lock = self.warmup_lock.lock().await;
        let target = self
            .backends
            .read()
            .await
            .iter()
            .find(|b| b.key() == backend_key)
            .cloned()
            .ok_or_else(|| format!("Backend «{backend_key}» not found"))?;
        if let Err(e) = target.warm_up(force).await {
            (self.log)("warn", target.key(), &format!("Warm-up error: {e}"));
        }
        Ok(self.list_models().await)
    }

    /// Startup warm-up that never spawns a CLI. Every ACP backend starts its
    /// agent process, and that agent spawns the MCP servers from its own config,
    /// so warming all backends at launch put dozens of node/python processes in
    /// memory before the first request. External providers are plain HTTP, so
    /// they are still refreshed; ACP/Codex stay cold until a request needs them
    /// and serve the persisted catalog meanwhile.
    pub async fn warm_up_at_startup(&self) -> Vec<BackendModelEntry> {
        let snapshot = self.backends.read().await.clone();
        for b in &snapshot {
            if b.kind() == BackendKind::External {
                let _ = b.warm_up(false).await;
            }
        }
        self.list_models().await
    }

    pub async fn list_models(&self) -> Vec<BackendModelEntry> {
        let snapshot = self.backends.read().await.clone();
        let cached_fallback = self.model_cache.read().await.clone();
        let mut all = Vec::new();
        let mut updates: Vec<(String, Vec<BackendModelEntry>)> = Vec::new();
        for b in &snapshot {
            let live = b.list_models().await;
            if live.is_empty() {
                if let Some(cached) = cached_fallback.get(b.key()) {
                    all.extend(cached.clone());
                }
            } else {
                updates.push((b.key().to_string(), live.clone()));
                all.extend(live);
            }
        }
        if !updates.is_empty() {
            let mut cache = self.model_cache.write().await;
            let mut dirty = false;
            for (key, entries) in updates {
                let changed = match cache.get(&key) {
                    Some(existing) => model_list_fingerprint(existing) != model_list_fingerprint(&entries),
                    None => true,
                };
                if changed {
                    cache.insert(key, entries);
                    dirty = true;
                }
            }
            if dirty {
                persist_model_cache(&cache);
            }
        }
        // Reflecting entries from our own catalog are dropped entirely: a backend
        // whose provider looks back at this proxy reports our own
        // aliases as its models — a hundred looped records duplicating direct
        // models with an extra hop through the intermediary agent.
        let before = all.len();
        all.retain(|m| !is_reflected_catalog_echo(&m.native_id));
        let echoed = before - all.len();
        if echoed > 0 {
            (self.log)(
                "info",
                "catalog",
                &format!("Dropped {echoed} reflected catalog entries (our own aliases returned through the backend loop)"),
            );
        }
        let settings = self.settings.read().await.clone();
        if settings.flex_enabled && !all.is_empty() {
            let max_input = all
                .iter()
                .map(|m| m.max_input_tokens)
                .max()
                .unwrap_or(262_144);
            all.push(flex_catalog_entry(max_input));
        }
        // Duplicates from the cache (ACP clients hand one model out across several
        // selection groups) are collapsed into name numbering, otherwise /v1/models gives
        // two identical ids with «#2» suffixes.
        // Agents that expose no context metadata (OpenCode, Codex) borrow the
        // window from a provider that reports it for the same model slug, e.g.
        // opencode/subq-savant-1.4-free from subquadratic/subq-savant-1.4.
        let mut by_slug: HashMap<String, u64> = HashMap::new();
        for m in &all {
            if !m.context_inferred && m.max_input_tokens > 0 {
                by_slug.insert(context_slug(&m.native_id), m.max_input_tokens);
            }
        }
        if !by_slug.is_empty() {
            for m in all.iter_mut() {
                if !m.context_inferred {
                    continue;
                }
                if let Some(tokens) = by_slug.get(&context_slug(&m.native_id)) {
                    m.max_input_tokens = *tokens;
                }
            }
        }

        crate::models::dedupe_model_entries(&mut all);
        assign_unique_display_names(&mut all);
        all
    }

    /// Models from the in-memory/persisted catalog without warming any backend.
    pub async fn cached_models(&self) -> Vec<BackendModelEntry> {
        let cached = self.model_cache.read().await.clone();
        let mut all: Vec<BackendModelEntry> = cached.into_values().flatten().collect();
        crate::models::dedupe_model_entries(&mut all);
        assign_unique_display_names(&mut all);
        all
    }

    pub async fn get_health_statuses(&self) -> Vec<BackendHealthStatus> {
        let snapshot = self.backends.read().await.clone();
        let cached = self.model_cache.read().await.clone();
        let mut out = Vec::new();
        for b in snapshot {
            let mut status = b.get_status().await;
            // Backend with no running process returns an empty list, although the models
            // are in the cache. We show their count, otherwise the UI lies «0 models» until
            // the first warm-up. The counter is taken read-only — the process is not
            // launched and no request is made to the provider.
            if status.models_count == 0 {
                if let Some(entries) = cached.get(b.key()) {
                    status.models_count = entries.len();
                }
            }
            out.push(status);
        }
        out
    }

    pub async fn active_session_count(&self) -> usize {
        let mut total = 0;
        for s in self.get_health_statuses().await {
            total += s.active_sessions;
        }
        total
    }

    #[allow(dead_code)]
    pub async fn resolve_target(
        &self,
        requested_model: Option<&str>,
    ) -> Result<(BackendInstance, String, Option<ThoughtLevel>, Option<SpeedMode>, String), String> {
        match self.resolve_target_inner(requested_model, None).await? {
            ResolvedTarget::Direct { backend, native_id, hint_effort, hint_speed } => {
                let qid = native_id.clone();
                Ok((backend, native_id, hint_effort, hint_speed, qid))
            }
            ResolvedTarget::Flex { tier, speed, .. } => {
                // Test input without a request: pick the best candidate once,
                // without rotation — the rotation itself lives in run_turn.
                let s = self.settings.read().await.clone();
                let all_models: Vec<_> = self
                    .list_models()
                    .await
                    .into_iter()
                    .filter(|m| !is_model_disabled(&s, m))
                    .collect();
                let pool = flex_candidates(&all_models, &s, None, tier, speed);
                let quotas = self.quota_snapshots.read().await.clone();
                let choice = choose_flex_model(&s, &pool, tier, &quotas)
                    .ok_or_else(|| "Flex found no available models: enable at least one model in the catalog.".to_string())?;
                let backend = self
                    .backends
                    .read()
                    .await
                    .iter()
                    .find(|b| b.key() == choice.backend_key)
                    .cloned()
                    .ok_or_else(|| format!("Flex chose «{}» but its backend is unavailable", choice.display_name))?;
                Ok((backend, choice.native_id.clone(), Some(tier), speed, choice.qualified_id.clone()))
            }
        }
    }

    async fn resolve_target_inner(
        &self,
        requested_model: Option<&str>,
        request: Option<&UnifiedTurnRequest>,
    ) -> Result<ResolvedTarget, String> {
        if self.list_models().await.is_empty() {
            self.warm_up(false).await;
        }
        let all_models_full = self.list_models().await;
        let backends = self.backends.read().await.clone();
        let s = self.settings.read().await.clone();

        let raw = requested_model.unwrap_or("").trim();
        if !raw.is_empty() {
            if let Some(m) = all_models_full.iter().find(|m| {
                (m.qualified_id.eq_ignore_ascii_case(raw) || m.gateway_id.eq_ignore_ascii_case(raw))
                    && is_model_disabled(&s, m)
            }) {
                return Err(format!(
                    "Model «{}» is disabled in the proxy settings. Enable it in the model catalog or choose another.",
                    m.display_name
                ));
            }
        }
        let stripped_1m = raw.strip_suffix("[1m]").or_else(|| raw.strip_suffix("[1M]")).unwrap_or(raw).trim();
        let all_models: Vec<_> = all_models_full
            .iter()
            .filter(|m| !is_model_disabled(&s, m))
            .cloned()
            .collect();

        // User override of the id. Clients like Claude Code send
        // dated revisions (`claude-sonnet-4-5-20250929`), and in the rules
        // it's more convenient to keep the base id — so we also try the stripped variant.
        let mapped = lookup_model_map(&s.model_map, raw, stripped_1m).unwrap_or(raw);

        if mapped.is_empty() {
            let b = backends
                .iter()
                .find(|b| b.kind() == BackendKind::Devin)
                .or_else(|| backends.first())
                .cloned()
                .ok_or("No active backends")?;
            return Ok(ResolvedTarget::Direct {
                backend: b,
                native_id: s.default_model.clone(),
                hint_effort: None,
                hint_speed: None,
            });
        }

        let flex_slug = decode_gateway_model_id(mapped).unwrap_or_else(|| mapped.to_string());
        let flex_slug = flex_slug
            .strip_suffix("[1m]")
            .or_else(|| flex_slug.strip_suffix("[1M]"))
            .unwrap_or(&flex_slug)
            .to_string();
        let (flex_base, flex_effort, flex_speed) = peel_effort_and_speed_suffixes(&flex_slug);
        if is_flex_model_slug(&flex_base) {
            let explicit_tier = flex_effort
                .or_else(|| request.and_then(|r| r.requested_effort))
                .or(s.thought_level);
            let classified = classify_flex_task(request);
            let tier = explicit_tier.unwrap_or(classified);
            if all_models.is_empty() {
                return Err("Flex found no available models: enable at least one model in the catalog.".to_string());
            }
            return Ok(ResolvedTarget::Flex {
                tier,
                classified,
                speed: flex_speed,
                client_pinned_tier: explicit_tier.is_some(),
            });
        }

        let mut candidates = vec![mapped.to_string()];
        if raw.to_lowercase().ends_with("[1m]") {
            candidates.push(format!("{stripped_1m}-1m"));
            candidates.push(stripped_1m.to_string());
        }

        for cand in &candidates {
            let decoded = decode_gateway_model_id(cand);
            let mut probes = vec![cand.as_str()];
            if let Some(ref d) = decoded {
                probes.push(d.as_str());
            }
            for probe in probes {
                if let Some(m) = all_models.iter().find(|m| {
                    m.qualified_id.eq_ignore_ascii_case(probe) || m.gateway_id.eq_ignore_ascii_case(probe)
                }) {
                    if let Some(b) = backends.iter().find(|b| b.key() == m.backend_key) {
                        let (hint_eff, hint_spd) = implied_effort_speed_for_entry(probe, m);
                        return Ok(ResolvedTarget::Direct {
                            backend: b.clone(),
                            native_id: m.native_id.clone(),
                            hint_effort: hint_eff,
                            hint_speed: hint_spd,
                        });
                    }
                }
            }
        }

        let last = candidates.last().map(|s| s.as_str()).unwrap_or(mapped);
        let eff_slug = decode_gateway_model_id(last).unwrap_or_else(|| last.to_string());
        let (base_slug, eff, spd) = peel_effort_and_speed_suffixes(&eff_slug);

        for probe in [&eff_slug, &base_slug] {
            if probe.is_empty() {
                continue;
            }
            if let Some(m) = all_models.iter().find(|m| {
                m.qualified_id.eq_ignore_ascii_case(probe)
                    || m.native_id.eq_ignore_ascii_case(probe)
            }) {
                if let Some(b) = backends.iter().find(|b| b.key() == m.backend_key) {
                    let exact = probe == &eff_slug;
                    return Ok(ResolvedTarget::Direct {
                        backend: b.clone(),
                        native_id: m.native_id.clone(),
                        hint_effort: if exact { None } else { eff },
                        hint_speed: if exact { None } else { spd },
                    });
                }
            }
        }

        Err(format!(
            "Model «{raw}» is unavailable: no exact match was found in the catalog of active backends. Update the catalog or enable the selected backend. The request is not redirected to another model."
        ))
    }

    /// Ordering group for free title-generation candidates. A title is a dozen
    /// trivial tokens — speed is the whole cost, quality differences invisible.
    /// Fast-class free endpoints (the opencode flash pool, kilo lightning/nano)
    /// go first, then the rest of the opencode/kilo free pools, then any other
    /// free capacity. Devin's free SWE line is last: reliable, but an agentic
    /// harness that spins for tens of seconds before printing one line — exactly
    /// what this setting exists to avoid.
    fn title_free_group(m: &BackendModelEntry) -> u8 {
        if m.backend_kind == BackendKind::Devin {
            return 3;
        }
        if is_fast_class_model(m) {
            return 0;
        }
        let kilo = m.brand.eq_ignore_ascii_case("kilo") || m.native_id.to_lowercase().starts_with("kilo/");
        if m.backend_kind == BackendKind::Opencode || kilo {
            1
        } else {
            2
        }
    }

    /// Free-model candidates for a chat-title service request, best first.
    /// One per backend: rotation value is in crossing backend boundaries (a dead
    /// free pool fails every model of it), not in sibling models of one pool.
    /// Within a group the weak openrouter-pool endpoints yield to reliable ones:
    /// a transport that hangs rather than errors would otherwise re-create the
    /// very latency this route exists to kill.
    fn order_title_free_candidates(models: Vec<BackendModelEntry>) -> Vec<BackendModelEntry> {
        let mut models = models;
        models.sort_by(|a, b| {
            Self::title_free_group(a)
                .cmp(&Self::title_free_group(b))
                .then_with(|| is_weak_free_endpoint(a).cmp(&is_weak_free_endpoint(b)))
                .then_with(|| a.qualified_id.cmp(&b.qualified_id))
        });
        let mut seen = HashSet::new();
        models.retain(|m| seen.insert(m.backend_key.clone()));
        models.truncate(4);
        models
    }

    /// What to do with a chat-title service request.
    /// `None` means "do not intercept": the setting is off or the request does
    /// not look like title generation.
    async fn auto_title_route(&self, req: &UnifiedTurnRequest) -> Option<TitleRoute> {
        let setting = self.settings.read().await.auto_title_model.clone()?;
        let setting = setting.trim().to_string();
        if setting.is_empty() || !is_title_generation_request(req) {
            return None;
        }
        if !setting.eq_ignore_ascii_case("free") {
            return Some(TitleRoute::Pinned(setting));
        }
        let settings = self.settings.read().await.clone();
        let models = self.list_models().await;
        // Flex is a meta-model that is free only in name: its own routing can
        // pick a paid backend, which is exactly what this setting avoids.
        let free: Vec<BackendModelEntry> = models
            .into_iter()
            .filter(|m| m.backend_kind != BackendKind::Flex && m.is_free && !is_model_disabled(&settings, m))
            .collect();
        let candidates = Self::order_title_free_candidates(free);
        if candidates.is_empty() {
            // No free model was found: running the turn as before beats failing it.
            None
        } else {
            Some(TitleRoute::FreePool(candidates))
        }
    }

    pub async fn run_turn(
        &self,
        mut req: UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        match self.auto_title_route(&req).await {
            Some(TitleRoute::Pinned(target)) => {
                req.model = Some(target);
            }
            Some(TitleRoute::FreePool(candidates)) => {
                match self.run_title_rotation(&candidates, &req, sink.clone(), cancel.clone()).await {
                    Ok(out) => return Ok(out),
                    Err(err) if err.cancelled => return Err(err),
                    Err(err) => {
                        // The rotation only reaches this point when every attempt
                        // died before the first content — falling back to the
                        // originally requested model cannot duplicate output, and
                        // a paid title beats a failed one.
                        (self.log)(
                            "info",
                            "flex",
                            &format!(
                                "Auto-title: all free candidates failed before content — falling back to the requested model. Last error: {}",
                                err.message.chars().take(160).collect::<String>()
                            ),
                        );
                    }
                }
            }
            None => {}
        }
        match self.resolve_target_inner(req.model.as_deref(), Some(&req)).await? {
            ResolvedTarget::Direct {
                backend,
                native_id,
                hint_effort,
                hint_speed,
            } => self.run_direct_turn(backend, native_id, hint_effort, hint_speed, req, sink, cancel).await,
            ResolvedTarget::Flex {
                tier,
                classified,
                speed,
                client_pinned_tier,
            } => self.run_flex_turn(tier, classified, speed, client_pinned_tier, req, sink, cancel).await,
        }
    }

    /// Chat-title rotation over the ordered free candidates. Same pre-content
    /// failover rule as flex: once the client has seen text or thinking, the
    /// response is committed and the error goes out as-is. Reaching the end of
    /// the candidate list therefore means no content was ever emitted and the
    /// caller may safely fall back to the originally requested model.
    async fn run_title_rotation(
        &self,
        candidates: &[BackendModelEntry],
        req: &UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        let backends = self.backends.read().await.clone();
        let mut last_err: Option<RunTurnError> = None;
        // A title is a dozen trivial tokens — reasoning effort only inflates the
        // latency this route exists to cut. An explicit client effort wins.
        let mut req = req.clone();
        if req.requested_effort.is_none() {
            req.requested_effort = Some(ThoughtLevel::Low);
        }

        for choice in candidates {
            if cancel.as_ref().map(|c| c.is_cancelled()).unwrap_or(false) {
                let mut err = last_err.unwrap_or_else(|| RunTurnError::from("Request cancelled by user".to_string()));
                err.cancelled = true;
                return Err(err);
            }
            let Some(backend) = backends.iter().find(|b| b.key() == choice.backend_key).cloned() else {
                continue;
            };
            let kind = backend.kind();
            let bkey = backend.key().to_string();
            let blabel = backend.label().to_string();
            let native_id = choice.native_id.clone();
            let effective_effort = req
                .requested_effort
                .or(self.settings.read().await.thought_level)
                .map(|e| e.as_str().to_string());
            (self.log)(
                "info",
                "flex",
                &format!("Auto-title: trying «{}» ({blabel})", choice.display_name),
            );
            let (attempt_sink, content_events, forwarder) = counting_sink(&sink);
            let cancel_state = cancel.clone();
            match backend.run_turn(&native_id, &req, attempt_sink, cancel.clone()).await {
                Ok(turn) => {
                    return Ok(RunTurnOutput {
                        turn,
                        backend_key: bkey,
                        backend_label: blabel,
                        backend_kind: kind,
                        effective_effort,
                    });
                }
                Err(message) => {
                    let cancelled = cancel_state
                        .as_ref()
                        .map(|c| c.is_cancelled())
                        .unwrap_or(false);
                    if cancelled {
                        return Err(RunTurnError {
                            message,
                            backend_key: Some(bkey),
                            backend_label: Some(blabel),
                            backend_kind: Some(kind),
                            resolved_model: Some(native_id),
                            effort: effective_effort,
                            cancelled: true,
                        });
                    }
                    if looks_like_quota_exhaustion(&message) {
                        self.note_quota_failure(&bkey, &native_id).await;
                    }
                    let committed = if let Some(handle) = forwarder {
                        match tokio::time::timeout(std::time::Duration::from_millis(500), handle).await {
                            Ok(_) => content_events.load(std::sync::atomic::Ordering::SeqCst) > 0,
                            Err(_) => true,
                        }
                    } else {
                        false
                    };
                    if committed {
                        return Err(RunTurnError {
                            message: annotate_geo_block(message, &blabel),
                            backend_key: Some(bkey),
                            backend_label: Some(blabel),
                            backend_kind: Some(kind),
                            resolved_model: Some(native_id),
                            effort: effective_effort,
                            cancelled: false,
                        });
                    }
                    (self.log)(
                        "info",
                        "flex",
                        &format!(
                            "Auto-title: «{}» ({blabel}) fell before the response started — trying the next candidate. Error: {}",
                            choice.display_name,
                            message.chars().take(160).collect::<String>()
                        ),
                    );
                    last_err = Some(RunTurnError {
                        message: annotate_geo_block(message, &blabel),
                        backend_key: Some(bkey),
                        backend_label: Some(blabel),
                        backend_kind: Some(kind),
                        resolved_model: Some(native_id),
                        effort: effective_effort,
                        cancelled: false,
                    });
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            RunTurnError::from("Auto-title found no runnable free backend.".to_string())
        }))
    }

    /// Explicitly chosen model: one attempt, no rotation — the client asked for
    /// something specific, and you can't silently swap their choice for another backend.
    async fn run_direct_turn(
        &self,
        backend: BackendInstance,
        native_id: String,
        hint_effort: Option<ThoughtLevel>,
        hint_speed: Option<SpeedMode>,
        mut req: UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        if req.requested_effort.is_none() {
            req.requested_effort = hint_effort;
        }
        if req.requested_speed.is_none() {
            req.requested_speed = hint_speed;
        }
        let effective_effort = req
            .requested_effort
            .or(self.settings.read().await.thought_level)
            .map(|e| e.as_str().to_string());
        let kind = backend.kind();
        let bkey = backend.key().to_string();
        let blabel = backend.label().to_string();
        let cancel_state = cancel.clone();
        match backend.run_turn(&native_id, &req, sink, cancel).await {
            Ok(turn) => Ok(RunTurnOutput {
                turn,
                backend_key: bkey,
                backend_label: blabel,
                backend_kind: kind,
                effective_effort,
            }),
            Err(message) => {
                let cancelled = cancel_state
                    .as_ref()
                    .map(|c| c.is_cancelled())
                    .unwrap_or(false);
                if !cancelled && looks_like_quota_exhaustion(&message) {
                    self.note_quota_failure(&bkey, &native_id).await;
                    (self.log)(
                        "info",
                        "flex",
                        &format!("Quota «{blabel}» marked as exhausted due to a request error — flex will bypass it until the next snapshots update"),
                    );
                }
                Err(RunTurnError {
                    message: annotate_geo_block(message, &blabel),
                    backend_key: Some(bkey),
                    backend_label: Some(blabel),
                    backend_kind: Some(kind),
                    resolved_model: Some(native_id),
                    effort: effective_effort,
                    cancelled,
                })
            }
        }
    }

    /// Flex mode: picks the best candidate and rotates on error to
    /// the next one. Rotation is safe only before the first content — once
    /// the client has seen text or reasoning, the response is committed to the current backend, and
    /// the error goes out as-is (a retry would have printed a second
    /// response on top of the first). The vast majority of failures — auth, quota,
    /// geo-block, dead endpoint — happen before the first chunk, so
    /// pre-content failover fully covers them, without touching streaming.
    async fn run_flex_turn(
        &self,
        tier: ThoughtLevel,
        classified: ThoughtLevel,
        speed: Option<SpeedMode>,
        client_pinned_tier: bool,
        mut req: UnifiedTurnRequest,
        sink: Option<StreamSink>,
        cancel: Option<Arc<CancelToken>>,
    ) -> Result<RunTurnOutput, RunTurnError> {
        // Hard cap on attempts: every error before content costs a session handshake,
        // and in a mass failure it's better to return the error in reasonable time
        // than to cycle through the whole catalog. Real surviving candidates are usually
        // fewer than the cap — the loop ends when the pool is exhausted.
        const MAX_ATTEMPTS: usize = 4;

        let s = self.settings.read().await.clone();
        if req.requested_speed.is_none() {
            req.requested_speed = speed;
        }
        let client_effort = req.requested_effort;
        let convo_key = flex_conversation_key(&req);
        let all_models: Vec<_> = self
            .list_models()
            .await
            .into_iter()
            .filter(|m| !is_model_disabled(&s, m))
            .collect();
        let backends = self.backends.read().await.clone();

        let mut excluded_pairs: Vec<(String, String)> = Vec::new();
        let mut excluded_keys: Vec<String> = Vec::new();
        let mut key_failures: HashMap<String, usize> = HashMap::new();
        let mut last_err: Option<RunTurnError> = None;
        let mut attempts = 0usize;

        while attempts < MAX_ATTEMPTS {
            if cancel.as_ref().map(|c| c.is_cancelled()).unwrap_or(false) {
                break;
            }
            let mut pool = flex_candidates(&all_models, &s, Some(&req), tier, req.requested_speed);
            pool.retain(|m| {
                !excluded_keys.contains(&m.backend_key)
                    && !excluded_pairs
                        .iter()
                        .any(|(k, n)| k == &m.backend_key && n.eq_ignore_ascii_case(&m.native_id))
            });
            // Quotas are re-read on every attempt: note_quota_failure from
            // the previous error has already degraded the failing account's windows, and
            // the recount honestly pushes the whole family of models away from it.
            let quotas = self.quota_snapshots.read().await.clone();
            // The sticky conversation choice comes before auto-selection: if the previous
            // turn's model is still in the pool (not disabled, not rotated out, holding context),
            // the conversation continues on it — the counterpart doesn't switch models mid-
            // conversation. A failed sticky candidate is rotated out as usual, and
            // the winner overwrites the entry below.
            let current_rank = flex_tier_rank(tier);
            let sticky_choice = if let Some(key) = &convo_key {
                let sticky = self.flex_sticky.lock().await;
                sticky.get(key).and_then(|(bk, nid, saved_rank, at)| {
                    if flex_sticky_still_valid(*saved_rank, current_rank, bk, nid, *at, &quotas) {
                        pool.iter()
                            .find(|m| &m.backend_key == bk && m.native_id.eq_ignore_ascii_case(nid))
                            .cloned()
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let Some(choice) = sticky_choice.or_else(|| choose_flex_model(&s, &pool, tier, &quotas)) else {
                break;
            };
            let Some(backend) = backends.iter().find(|b| b.key() == choice.backend_key).cloned() else {
                excluded_pairs.push((choice.backend_key.clone(), choice.native_id.clone()));
                continue;
            };
            attempts += 1;

            // Effort is computed per candidate: the tier is the same for all, but escalation
            // for difficulty is applied only to truly-free models and only
            // if the model can even regulate reasoning.
            let base_effort = client_effort.or(Some(tier));
            let eff = escalate_effort_for_free_complex_task(
                base_effort,
                classified,
                choice.is_free,
                req.thinking_disabled,
                &choice.supported_efforts,
            );
            req.requested_effort = eff;

            let quota_note = quotas
                .get(&choice.backend_key)
                .and_then(|r| quota_cost_factor(r, &choice.native_id))
                .map(|(_, remaining)| format!(", account quota: {remaining:.0}% left"))
                .unwrap_or_default();
            let escalate_note = if eff != base_effort {
                format!(
                    ", hard task + free model → reasoning {}",
                    eff.map(|e| e.as_str()).unwrap_or("max")
                )
            } else {
                String::new()
            };
            (self.log)(
                "info",
                "flex",
                &format!(
                    "Flex: task → {}, selected «{}» ({}){}{}{}{}",
                    tier.as_str(),
                    choice.display_name,
                    choice.qualified_id,
                    if client_pinned_tier { ", effort set by the client" } else { ", heuristic by task" },
                    quota_note,
                    escalate_note,
                    if attempts > 1 { format!(", attempt {attempts} after rotation") } else { String::new() },
                ),
            );

            let kind = backend.kind();
            let bkey = backend.key().to_string();
            let blabel = backend.label().to_string();
            let native_id = choice.native_id.clone();
            let effective_effort = eff
                .or(self.settings.read().await.thought_level)
                .map(|e| e.as_str().to_string());
            let (attempt_sink, content_events, forwarder) = counting_sink(&sink);
            let cancel_state = cancel.clone();

            match backend.run_turn(&native_id, &req, attempt_sink, cancel.clone()).await {
                Ok(turn) => {
                    // The winner is remembered for the next conversation turns —
                    // including after rotation, so the dialog wouldn't jump back
                    // to the model that has already failed in it.
                    if let Some(key) = &convo_key {
                        let mut sticky = self.flex_sticky.lock().await;
                        if sticky.len() >= 512 {
                            sticky.retain(|_, (_, _, _, at)| at.elapsed() < std::time::Duration::from_secs(3600));
                            if sticky.len() >= 512 {
                                sticky.clear();
                            }
                        }
                        sticky.insert(
                            key.clone(),
                            (bkey.clone(), native_id.clone(), flex_tier_rank(tier), std::time::Instant::now()),
                        );
                    }
                    return Ok(RunTurnOutput {
                        turn,
                        backend_key: bkey,
                        backend_label: blabel,
                        backend_kind: kind,
                        effective_effort,
                    });
                }
                Err(message) => {
                    let cancelled = cancel_state
                        .as_ref()
                        .map(|c| c.is_cancelled())
                        .unwrap_or(false);
                    if cancelled {
                        return Err(RunTurnError {
                            message,
                            backend_key: Some(bkey),
                            backend_label: Some(blabel),
                            backend_kind: Some(kind),
                            resolved_model: Some(native_id),
                            effort: effective_effort,
                            cancelled: true,
                        });
                    }
                    if looks_like_quota_exhaustion(&message) {
                        self.note_quota_failure(&bkey, &native_id).await;
                        (self.log)(
                            "info",
                            "flex",
                            &format!("«{blabel}» quota marked as exhausted due to a request error — flex will skip it until the next snapshot refresh"),
                        );
                    }
                    // Before reading the counter, the forwarder finalizes the queue: all
                    // attempt events have already been sent by the backend, but may not yet
                    // have passed the counter. Timeout is insurance against a backend that delayed
                    // the sink clone; then we conservatively consider the response delivered
                    // (better not to rotate than to duplicate content).
                    let committed = if let Some(handle) = forwarder {
                        match tokio::time::timeout(std::time::Duration::from_millis(500), handle).await {
                            Ok(_) => content_events.load(std::sync::atomic::Ordering::SeqCst) > 0,
                            Err(_) => true,
                        }
                    } else {
                        false
                    };
                    if committed {
                        // The response has already been delivered to the client — rotation would print
                        // a second response on top of the first. The error goes out.
                        return Err(RunTurnError {
                            message: annotate_geo_block(message, &blabel),
                            backend_key: Some(bkey),
                            backend_label: Some(blabel),
                            backend_kind: Some(kind),
                            resolved_model: Some(native_id),
                            effort: effective_effort,
                            cancelled: false,
                        });
                    }
                    let short: String = message.chars().take(160).collect();
                    (self.log)(
                        "info",
                        "flex",
                        &format!("Flex: «{}» ({blabel}) fell before the response started — excluding it from this request. Error: {short}", choice.display_name),
                    );
                    let failures = key_failures.entry(bkey.clone()).or_insert(0);
                    *failures += 1;
                    if *failures >= 2 && !excluded_keys.contains(&bkey) {
                        // Two different models of one backend failed one after another — this
                        // is no longer about the model, but about the backend: from here on it only
                        // burns attempts. A systemic failure (auth, process,
                        // network) is caught right here.
                        excluded_keys.push(bkey.clone());
                    }
                    excluded_pairs.push((bkey.clone(), native_id.clone()));
                    last_err = Some(RunTurnError {
                        message: annotate_geo_block(message, &blabel),
                        backend_key: Some(bkey),
                        backend_label: Some(blabel),
                        backend_kind: Some(kind),
                        resolved_model: Some(native_id),
                        effort: effective_effort,
                        cancelled: false,
                    });
                }
            }
        }

        let mut err = last_err.unwrap_or_else(|| {
            RunTurnError::from(
                "Flex found no available models: enable at least one model in the catalog.".to_string(),
            )
        });
        if attempts >= MAX_ATTEMPTS {
            err.message = format!(
                "{} (flex exhausted {MAX_ATTEMPTS} candidates — all failed; details in the rotation logs above)",
                err.message
            );
        }
        Err(err)
    }

    pub async fn shutdown(&self) {
        let snapshot = self.backends.read().await.clone();
        for b in snapshot {
            b.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn unavailable_router() -> Arc<BackendRouter> {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log.clone());
        let backend = AcpBackend::new(
            AcpEndpointConfig {
                key: "devin".into(),
                kind: BackendKind::Devin,
                label: "Devin".into(),
                executable: "ai-proxy-nonexistent-test-backend".into(),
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
        );
        router.backends.write().await.push(BackendInstance::Acp(backend));
        router
    }

    #[test]
    fn model_map_lookup_matches_dated_and_undated_claude_ids() {
        let mut map = HashMap::new();
        map.insert("claude-sonnet-4-5".to_string(), "swe-2-1-medium-max".to_string());
        map.insert("exact-case".to_string(), "flex".to_string());

        // dated customer revision matches the base rule
        assert_eq!(
            lookup_model_map(&map, "claude-sonnet-4-5-20250929", "claude-sonnet-4-5-20250929"),
            Some("swe-2-1-medium-max")
        );
        // exact match and lowercasing of the input to the rule's lowercase key
        assert_eq!(lookup_model_map(&map, "claude-sonnet-4-5", "claude-sonnet-4-5"), Some("swe-2-1-medium-max"));
        assert_eq!(lookup_model_map(&map, "Exact-Case", "Exact-Case"), Some("flex"));
        // [1m] is trimmed before lookup — the dated revision is tried without it
        assert_eq!(
            lookup_model_map(&map, "claude-sonnet-4-5-20250929[1m]", "claude-sonnet-4-5-20250929"),
            Some("swe-2-1-medium-max")
        );
        // an unknown id is not substituted
        assert_eq!(lookup_model_map(&map, "claude-opus-4-6", "claude-opus-4-6"), None);
    }

    #[tokio::test]
    async fn unavailable_explicit_model_never_uses_another_backend_default() {
        let router = unavailable_router().await;
        for requested in [
            "claude-fable-acp-agy-a3f9ab07.g--emini-4-hydrogen[1m]",
            "missing-model",
            "agy-a3f9ab07.gemini-4-hydrogen-high",
        ] {
            let result = router.resolve_target(Some(requested)).await;
            assert!(result.is_err(), "unavailable model {requested} was silently replaced");
            assert!(result.err().unwrap().contains(requested));
        }
    }

    fn custom_agent(id: &str) -> crate::types::CustomAcpAgentConfig {
        crate::types::CustomAcpAgentConfig {
            id: id.into(),
            name: format!("Agent {id}"),
            command: "ai-proxy-nonexistent-test-agent".into(),
            args: vec!["acp".into()],
            env: HashMap::new(),
            cwd: None,
            auth_method_id: None,
            enabled: true,
        }
    }

    #[tokio::test]
    async fn restart_custom_acp_backend_cycles_instance_and_keeps_slot() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        settings.write().await.custom_acp_agents = vec![custom_agent("kilo-test"), custom_agent("other")];
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings, log);
        router.rebuild_backends().await;

        async fn custom_keys(router: &BackendRouter) -> Vec<String> {
            // Other providers may or may not build depending on machine state;
            // only the custom entries are deterministic here.
            router
                .backends
                .read()
                .await
                .iter()
                .map(|b| b.key().to_string())
                .filter(|k| k.starts_with("custom:"))
                .collect()
        }

        let before = custom_keys(&router).await;
        assert_eq!(before, vec!["custom:kilo-test".to_string(), "custom:other".to_string()]);
        let first_ptr = {
            let g = router.backends.read().await;
            let pos = g.iter().position(|b| b.key() == "custom:kilo-test").expect("kilo backend present");
            match &g[pos] {
                BackendInstance::Acp(a) => Arc::as_ptr(a),
                _ => panic!("expected acp backend"),
            }
        };

        assert!(router.restart_custom_acp_backend("kilo-test").await);

        // Slot order among the custom entries is preserved across the restart.
        let after = custom_keys(&router).await;
        assert_eq!(after, before);
        let second_ptr = {
            let g = router.backends.read().await;
            let pos = g.iter().position(|b| b.key() == "custom:kilo-test").expect("kilo backend present");
            match &g[pos] {
                BackendInstance::Acp(a) => Arc::as_ptr(a),
                _ => panic!("expected acp backend"),
            }
        };
        assert_ne!(first_ptr, second_ptr, "restart must produce a fresh backend instance");
    }

    #[tokio::test]
    async fn restart_custom_acp_backend_drops_disabled_or_removed_agent() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        settings.write().await.custom_acp_agents = vec![custom_agent("kilo-test")];
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log);
        router.rebuild_backends().await;
        assert!(router.backends.read().await.iter().any(|b| b.key() == "custom:kilo-test"));

        // Agent deleted from settings between rebuild and restart: the old
        // process is shut down and nothing takes its place.
        settings.write().await.custom_acp_agents.clear();
        assert!(router.restart_custom_acp_backend("kilo-test").await);
        assert!(!router.backends.read().await.iter().any(|b| b.key() == "custom:kilo-test"));
    }

    #[tokio::test]
    async fn restart_custom_acp_backend_unknown_agent_is_noop() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings, log);
        assert!(!router.restart_custom_acp_backend("missing").await);
    }


    fn flex_test_model(id: &str, backend: BackendKind, free: bool, context: u64) -> BackendModelEntry {
        BackendModelEntry {
            id: id.into(),
            name: id.into(),
            display_name: id.into(),
            gateway_id: id.into(),
            supports_images: true,
            description: String::new(),
            backend_key: format!("{backend:?}"),
            backend_kind: backend,
            backend_label: format!("{backend:?}"),
            native_id: id.into(),
            qualified_id: id.into(),
            brand: "test".into(),
            max_input_tokens: context,
            max_tokens: 8192,
            supported_efforts: vec![],
            supported_speeds: vec![],
            is_free: free,
            context_inferred: false,
        }
    }

    #[test]
    fn context_slug_matches_across_providers() {
        assert_eq!(context_slug("opencode/subq-savant-1.4-free"), "subq-savant-1.4");
        assert_eq!(context_slug("subquadratic/subq-savant-1.4"), "subq-savant-1.4");
        assert_eq!(context_slug("nvidia/nemotron-3.5-lightning-free"), "nemotron-3.5-lightning");
        assert_eq!(context_slug("gpt-6-luna"), "gpt-6-luna");
        assert_eq!(context_slug("vendor/thing:free"), "thing");
    }

    #[test]
    fn title_generation_requests_are_recognized() {
        let mk = |text: &str| UnifiedTurnRequest {
            model: Some("adaptive".into()),
            messages: vec![crate::types::NormalizedMessage {
                role: "user".into(),
                text: text.into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        // Codex 0.174.
        assert!(is_title_generation_request(&mk(
            "Generate a concise, single-line task title of at most 36 characters and under five words"
        )));
        // Claude Code.
        assert!(is_title_generation_request(&mk(
            "You are a helpful assistant. You will be presented with a user prompt, and your job is to provide a short title for a task that will be created from that prompt."
        )));
        // OpenCode title agent: the instruction sits in the system prompt.
        let mut opencode = mk("Here is the first message of the conversation: <message>hello</message>");
        opencode.system = "You name conversations so the user can find them later in a list of past sessions.".into();
        assert!(is_title_generation_request(&opencode));
        // A regular turn must not be intercepted, otherwise the user would
        // silently lose the model they picked.
        assert!(!is_title_generation_request(&mk("почини роутер и сделай релиз")));
        // Marker text quoted deep inside an ordinary message (a Codex response
        // annotation citing this function, a pasted transcript) is not a
        // service prompt: intercepting it rerouted a real turn to a free model.
        let quoted = format!(
            "{}«Generate a concise, single-line task title…» {} short title for a task that will be created",
            "x".repeat(200),
            "y".repeat(200)
        );
        assert!(!is_title_generation_request(&mk(&quoted)));
        assert!(!is_title_generation_request(&Default::default()));

        // The instruction is recognised in the system prompt too.
        let mut sys = mk("привет");
        sys.system = "Generate a concise, single-line task title".into();
        assert!(is_title_generation_request(&sys));
    }

    #[test]
    fn auto_title_free_candidates_put_fast_free_first_and_swe_last() {
        let mut kilo_lightning = flex_test_model("kilo/nvidia/nemotron-3.5-lightning:free", BackendKind::Custom, true, 262_144);
        kilo_lightning.backend_key = "custom:kilo".into();
        let mut kilo_plain = flex_test_model("kilo/z-ai/glm-5.3:free", BackendKind::Custom, true, 262_144);
        kilo_plain.backend_key = "custom:kilo".into();
        let oc_flash = flex_test_model("opencode/deepseek-v4.1-flash-free", BackendKind::Opencode, true, 262_144);
        let oc_plain = flex_test_model("opencode/big-pickle", BackendKind::Opencode, true, 262_144);
        let copilot_free = flex_test_model("copilot.auto", BackendKind::Copilot, true, 128_000);
        let swe = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);

        // Input order is deliberately hostile: swe first, slow entries interleaved.
        let ordered = BackendRouter::order_title_free_candidates(vec![
            swe, oc_plain, kilo_plain, copilot_free, kilo_lightning, oc_flash,
        ]);
        let ids: Vec<&str> = ordered.iter().map(|m| m.native_id.as_str()).collect();

        // One candidate per backend: kilo dedupes to its fast entry, opencode to its flash.
        assert_eq!(ids.len(), 4, "dedupe must keep one per backend: {ids:?}");
        assert!(
            ids[..2].iter().all(|id| id.contains("flash") || id.contains("lightning")),
            "fast-class free endpoints lead the list: {ids:?}"
        );
        assert!(
            ids[0].contains("flash"),
            "a reliable fast endpoint outranks the transport-flaky kilo pool: {ids:?}"
        );
        assert!(ids.contains(&"copilot.auto"), "other free capacity stays ahead of swe: {ids:?}");
        assert_eq!(*ids.last().unwrap(), "swe-2-1-medium", "devin swe is the last resort: {ids:?}");
    }

    #[test]
    fn auto_title_non_fast_devin_free_is_also_last() {
        // Even a flash-named devin free entry must not jump the queue: the group
        // key looks at the backend first, because the agentic devin harness is
        // what makes titles slow, not the model size.
        let swe_flash = flex_test_model("swe-2-flash-medium", BackendKind::Devin, true, 262_144);
        let oc_plain = flex_test_model("opencode/big-pickle", BackendKind::Opencode, true, 262_144);
        let ordered = BackendRouter::order_title_free_candidates(vec![swe_flash, oc_plain]);
        let ids: Vec<&str> = ordered.iter().map(|m| m.native_id.as_str()).collect();
        assert_eq!(ids, vec!["opencode/big-pickle", "swe-2-flash-medium"]);
    }

    #[test]
    fn flex_gateway_id_is_claude_compatible_and_decodes_to_flex() {
        let entry = flex_catalog_entry(262_144);
        assert_eq!(entry.gateway_id, "claude-fable-acp-flex");
        assert!(crate::models::is_claude_desktop_compatible_id(&entry.gateway_id));
        assert_eq!(decode_gateway_model_id(&entry.gateway_id).as_deref(), Some(FLEX_MODEL_ID));
    }

    #[test]
    fn effort_alias_implies_hint_but_base_variant_does_not() {
        // The SWE-max alias entry: qualified carries the suffix, native is the base.
        let mut alias = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        alias.qualified_id = "swe-2-1-medium-max".into();
        alias.id = alias.qualified_id.clone();
        alias.gateway_id = crate::models::to_gateway_model_id("swe-2-1-medium-max");
        let (eff, spd) = implied_effort_speed_for_entry(&alias.qualified_id, &alias);
        assert_eq!(eff, Some(ThoughtLevel::Max));
        assert_eq!(spd, None);
        // the hint also comes through the gateway id (claude-fable-acp- prefix)
        let (eff2, _) = implied_effort_speed_for_entry(&alias.gateway_id, &alias);
        assert_eq!(eff2, Some(ThoughtLevel::Max));
        // the base entry does NOT imply effort: -medium is part of the id itself
        let base = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        let (eff3, spd3) = implied_effort_speed_for_entry("swe-2-1-medium", &base);
        assert_eq!(eff3, None);
        assert_eq!(spd3, None);
        // and neither does a native model that already is an effort variant
        let variant = flex_test_model("claude-sonnet-5-5-high", BackendKind::Devin, false, 200_000);
        let (eff4, _) = implied_effort_speed_for_entry("claude-sonnet-5-5-high", &variant);
        assert_eq!(eff4, None);
    }

    #[test]
    fn flex_low_prefers_free_or_cheap_models() {
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("claude-opus-5", BackendKind::Devin, false, 1_000_000),
            flex_test_model("opencode-go/kimi-k2.5", BackendKind::Opencode, true, 262_144),
            flex_test_model("expensive-api-model", BackendKind::External, false, 128_000),
        ];
        let chosen = choose_flex_model(&settings, &candidates, ThoughtLevel::Low, &HashMap::new()).expect("low choice");
        assert_eq!(chosen.native_id, "opencode-go/kimi-k2.5");
    }

    #[test]
    fn flex_low_prefers_truly_free_over_quota_burning_flash() {
        // A real operational scenario: «hello» in low mode went to
        // gemini-flash on Antigravity, because the fake flash price is lower,
        // even though free SWE burns nothing at all, while flash eats the quota window.
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("gemini-3.8-flash", BackendKind::Antigravity, false, 1_000_000),
        ];
        let mut quotas = HashMap::new();
        quotas.insert(
            format!("{:?}", BackendKind::Antigravity),
            quota_report(&format!("{:?}", BackendKind::Antigravity), 95.0, Vec::new()),
        );
        for tier in [ThoughtLevel::None, ThoughtLevel::Minimal, ThoughtLevel::Low] {
            let chosen = choose_flex_model(&settings, &candidates, tier, &quotas).expect("low choice");
            assert_eq!(chosen.native_id, "swe-2-1-medium", "tier {}", tier.as_str());
        }
    }

    #[test]
    fn flex_low_free_models_never_lose_to_each_other_on_fiction_price() {
        // Two free models with different fake prices: the choice between them
        // must not depend on how much they «would have cost» in a paid API.
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("opencode-go/deepseek-v4.1-flash", BackendKind::Opencode, true, 262_144),
        ];
        let chosen = choose_flex_model(&settings, &candidates, ThoughtLevel::Low, &HashMap::new()).expect("low choice");
        assert!(chosen.is_free, "a free model must win among free models");
        let (_, cost) = flex_costs(&settings, &chosen, &HashMap::new());
        assert_eq!(cost, 0.0);
    }

    #[test]
    fn flex_high_prefers_strong_subscription_model_over_paying_twice() {
        let settings = AppSettings::default();
        let candidates = vec![
            flex_test_model("gemini-4-flash", BackendKind::Antigravity, false, 1_000_000),
            flex_test_model("claude-opus-5", BackendKind::Devin, false, 1_000_000),
            flex_test_model("small-paid-api", BackendKind::External, false, 128_000),
        ];
        let chosen = choose_flex_model(&settings, &candidates, ThoughtLevel::High, &HashMap::new()).expect("high choice");
        assert_eq!(chosen.native_id, "claude-opus-5");
    }

    fn quota_report(key: &str, remaining: f64, models: Vec<String>) -> AccountQuotaReport {
        AccountQuotaReport {
            account_key: key.into(),
            provider: key.into(),
            label: key.into(),
            email: None,
            signed_in: true,
            windows: vec![crate::types::QuotaWindowInfo {
                label: "w".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                resets_at: None,
                window_minutes: None,
                models,
            }],
            error: None,
            verification_url: None,
            checked_at: String::new(),
        }
    }

    #[test]
    fn quota_cost_factor_bands_follow_remaining_headroom() {
        for (remaining, expected) in [(90.0, 0.03), (50.0, 0.03), (49.9, 0.15), (20.0, 0.15), (19.9, 0.45), (5.0, 0.45), (4.9, 1.2), (0.0, 1.2)] {
            let r = quota_report("devin", remaining, Vec::new());
            let (factor, rem) = quota_cost_factor(&r, "anything").expect("factor");
            assert_eq!(factor, expected, "remaining {remaining}");
            assert_eq!(rem, remaining);
        }
        // without input or without data windows there is nothing — routing on the base factor
        let mut unsigned = quota_report("devin", 90.0, Vec::new());
        unsigned.signed_in = false;
        assert!(quota_cost_factor(&unsigned, "x").is_none());
        let mut empty = quota_report("devin", 90.0, Vec::new());
        empty.windows.clear();
        assert!(quota_cost_factor(&empty, "x").is_none());
    }

    #[test]
    fn quota_windows_bind_to_listed_models_only() {
        let r = quota_report("antigravity:a1", 80.0, vec!["gemini-3-pro".into()]);
        assert!(quota_cost_factor(&r, "gemini-3-pro-high").is_some(), "window model is a substring of the native id");
        assert!(quota_cost_factor(&r, "claude-sonnet-5-5").is_none(), "other families are not limited by this window");
        // the worst of the applicable windows wins
        let mut r2 = quota_report("antigravity:a1", 90.0, Vec::new());
        r2.windows.push(crate::types::QuotaWindowInfo {
            label: "w2".into(),
            used_percent: 97.0,
            remaining_percent: 3.0,
            resets_at: None,
            window_minutes: None,
            models: vec!["gemini".into()],
        });
        let (_, rem) = quota_cost_factor(&r2, "gemini-3-pro").expect("factor");
        assert_eq!(rem, 3.0);
    }

    #[test]
    fn flex_prefers_subscription_with_headroom_over_exhausted_one() {
        let settings = AppSettings::default();
        let mut fresh = flex_test_model("claude-opus-5", BackendKind::Antigravity, false, 1_000_000);
        fresh.backend_key = "antigravity:fresh".into();
        fresh.qualified_id = "agy-fresh.claude-opus-5".into();
        let mut exhausted = flex_test_model("claude-opus-5", BackendKind::Antigravity, false, 1_000_000);
        exhausted.backend_key = "antigravity:tired".into();
        exhausted.qualified_id = "agy-tired.claude-opus-5".into();
        // identical models on two accounts: without quota the choice is almost arbitrary,
        // with snapshots it must go to an account with spare capacity
        let mut quotas = HashMap::new();
        quotas.insert("antigravity:fresh".to_string(), quota_report("antigravity:fresh", 95.0, Vec::new()));
        quotas.insert("antigravity:tired".to_string(), quota_report("antigravity:tired", 2.0, Vec::new()));
        for tier in [ThoughtLevel::Low, ThoughtLevel::Medium, ThoughtLevel::High] {
            let chosen = choose_flex_model(&settings, &[fresh.clone(), exhausted.clone()], tier, &quotas)
                .expect("choice");
            assert_eq!(chosen.backend_key, "antigravity:fresh", "tier {}", tier.as_str());
        }
    }

    #[test]
    fn flex_without_quota_data_keeps_baseline_subscription_cost() {
        let settings = AppSettings::default();
        let mut m = flex_test_model("claude-opus-5", BackendKind::Devin, false, 1_000_000);
        m.backend_key = "devin".into();
        let (_, baseline) = flex_costs(&settings, &m, &HashMap::new());
        let mut quotas = HashMap::new();
        quotas.insert("devin".to_string(), quota_report("devin", 100.0, Vec::new()));
        let (_, quota_aware) = flex_costs(&settings, &m, &quotas);
        assert!(quota_aware < baseline, "full headroom is cheaper than the baseline: {quota_aware} vs {baseline}");
        let mut tired = HashMap::new();
        tired.insert("devin".to_string(), quota_report("devin", 1.0, Vec::new()));
        let (_, exhausted_cost) = flex_costs(&settings, &m, &tired);
        assert!(exhausted_cost > baseline, "near-exhausted is pricier than the baseline: {exhausted_cost} vs {baseline}");
        // per-token billing ignores quotas entirely: real money is real money
        let api = flex_test_model("gpt-5", BackendKind::External, false, 400_000);
        let (_, api_empty) = flex_costs(&settings, &api, &HashMap::new());
        let (_, api_quota) = flex_costs(&settings, &api, &quotas);
        assert_eq!(api_empty, api_quota);
    }

    fn flex_request(text: &str) -> UnifiedTurnRequest {
        UnifiedTurnRequest {
            model: Some("flex".into()),
            system: String::new(),
            messages: vec![crate::types::NormalizedMessage {
                role: "user".into(),
                text: text.into(),
                images: vec![],
                ..Default::default()
            }],
            requested_effort: None,
            thinking_disabled: false,
            thinking_budget: None,
            requested_speed: None,
            cwd: None,
            ..Default::default()
        }
    }

    #[test]
    fn flex_task_classifier_uses_complexity_signals() {
        assert_eq!(
            classify_flex_task(Some(&flex_request("hello"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("hello"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("translate this to English"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("rename the variable"))),
            ThoughtLevel::Low
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("design the service architecture"))),
            ThoughtLevel::High
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("fix the race condition bug on write"))),
            ThoughtLevel::High
        );
        assert_eq!(
            classify_flex_task(Some(&flex_request("add a button in settings"))),
            ThoughtLevel::Medium
        );
    }

    #[test]
    fn quota_exhaustion_detection_covers_vendor_shapes() {
        for msg in [
            "HTTP 429 Too Many Requests",
            "rate limit exceeded for model",
            "error: resource_exhausted",
            "Quota exceeded for quota metric 'requests'",
            "insufficient credits on account",
            "you have reached your usage limit_reached",
            "RateLimitError: slow down",
        ] {
            assert!(looks_like_quota_exhaustion(msg), "should detect: {msg}");
        }
        for msg in [
            "connection reset by peer",
            "backend exited with code 1",
            "authentication failed: invalid token",
            "model not found",
            "context length exceeded",
        ] {
            assert!(!looks_like_quota_exhaustion(msg), "should not detect: {msg}");
        }
    }

    #[tokio::test]
    async fn quota_failure_degrades_only_matching_windows() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings, log);

        let mut report = quota_report("agy:main", 80.0, vec!["claude".into()]);
        report.windows.push(crate::types::QuotaWindowInfo {
            label: "gemini".into(),
            used_percent: 10.0,
            remaining_percent: 90.0,
            resets_at: None,
            window_minutes: None,
            models: vec!["gemini".into()],
        });
        router.store_quota_snapshots(&[report]).await;

        router.note_quota_failure("agy:main", "claude-opus-5").await;
        let cache = router.quota_snapshots.read().await;
        let r = cache.get("agy:main").expect("report");
        let claude = r.windows.iter().find(|w| w.models.contains(&"claude".to_string())).unwrap();
        let gemini = r.windows.iter().find(|w| w.models.contains(&"gemini".to_string())).unwrap();
        assert_eq!(claude.remaining_percent, 0.0, "failed model window is exhausted");
        assert_eq!(gemini.remaining_percent, 90.0, "other family window is untouched");
        drop(cache);

        // an account without a snapshot gets a synthetic entry — flex will see it as the last selection
        router.note_quota_failure("devin:main", "swe-2").await;
        let cache = router.quota_snapshots.read().await;
        let synth = cache.get("devin:main").expect("synthetic report");
        let (factor, _) = quota_cost_factor(synth, "swe-2").expect("factor for synthetic");
        assert_eq!(factor, 1.2, "synthetic exhaustion is the last-resort band");
    }

    #[test]
    fn weak_free_endpoints_cover_kilo_and_openrouter_free_shapes() {
        for (id, free, expected) in [
            ("kilo/kilo-auto/free", true, true),
            ("kilo/openrouter/free", true, true),
            ("kilo/nvidia/nemotron-3.5-lightning:free", true, true),
            ("kilo/reflection/beam-free", true, true),
            ("baidu/ernie-5.5-flash-preview:free", true, true),
            // strong paid kilo models under the All filter — not weak endpoints
            ("kilo/anthropic/claude-opus-4.5", false, false),
            // free ones, but not the openrouter pool: own working free models
            ("swe-2-1-medium", true, false),
            ("opencode-go/glm-5.3", true, false),
            ("opencode/big-pickle", true, false),
            // a paid one that happened to match by shape doesn't suffer
            ("kilo/openrouter/free", false, false),
        ] {
            let m = flex_test_model(id, BackendKind::Custom, free, 128_000);
            assert_eq!(is_weak_free_endpoint(&m), expected, "id {id}");
        }
    }

    #[test]
    fn flex_candidates_drop_weak_free_above_low_but_keep_them_in_low() {
        let settings = AppSettings::default();
        let pool = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("kilo/openrouter/free", BackendKind::Custom, true, 128_000),
            flex_test_model("kilo/nvidia/nemotron:free", BackendKind::Custom, true, 128_000),
        ];
        for tier in [ThoughtLevel::None, ThoughtLevel::Minimal, ThoughtLevel::Low] {
            let got = flex_candidates(&pool, &settings, None, tier, None);
            assert_eq!(got.len(), 3, "tier {} keeps weak free for greetings", tier.as_str());
        }
        for tier in [ThoughtLevel::Medium, ThoughtLevel::High, ThoughtLevel::Max] {
            let got = flex_candidates(&pool, &settings, None, tier, None);
            assert_eq!(got.len(), 1, "tier {} drops weak openrouter endpoints", tier.as_str());
            assert_eq!(got[0].native_id, "swe-2-1-medium");
        }
        // if kilo is the only thing available, the filter isn't applied: a weak choice is better than empty
        let only_kilo = vec![flex_test_model("kilo/openrouter/free", BackendKind::Custom, true, 128_000)];
        let got = flex_candidates(&only_kilo, &settings, None, ThoughtLevel::High, None);
        assert_eq!(got.len(), 1, "weak endpoint survives when it is the only capacity");
    }

    #[test]
    fn flex_low_ranks_weak_free_below_other_free_capacity() {
        let settings = AppSettings::default();
        let weak = flex_test_model("kilo/openrouter/free", BackendKind::Custom, true, 262_144);
        let strong_free = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        let weak_score = flex_score(&settings, &weak, ThoughtLevel::Low, 0.0, &HashMap::new());
        let strong_score = flex_score(&settings, &strong_free, ThoughtLevel::Low, 0.0, &HashMap::new());
        assert!(strong_score < weak_score, "working free capacity beats weak openrouter free: {strong_score} vs {weak_score}");
        let chosen = choose_flex_model(&settings, &[weak, strong_free], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "swe-2-1-medium");
    }

    #[test]
    fn free_complex_task_escalates_effort_to_max_only_when_truly_free() {
        let full = &ThoughtLevel::SCALE;
        // free model + complex task + low requested level → Max
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::Max)
        );
        // same without an explicitly requested level
        assert_eq!(
            escalate_effort_for_free_complex_task(None, ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::Max)
        );
        // paid/quota model — we leave the level alone, reasoning burns resources
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, false, false, full),
            Some(ThoughtLevel::Low)
        );
        // simple task — no escalation
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::Low, true, false, full),
            Some(ThoughtLevel::Low)
        );
        // already high effort isn't lowered and isn't rewritten
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Xhigh), ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::Xhigh)
        );
        // thinking disabled by client — no escalation at all
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, true, full),
            Some(ThoughtLevel::Low)
        );
        // explicit None — ask to not think at all, not to think weakly: don't touch it
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::None), ThoughtLevel::High, true, false, full),
            Some(ThoughtLevel::None)
        );
    }

    #[test]
    fn free_complex_task_escalation_uses_real_model_effort_ceiling() {
        // copilot.auto and OpenCode's free pool don't accept a thinking level:
        // empty supported_efforts means there's nowhere to escalate to.
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, false, &[]),
            Some(ThoughtLevel::Low)
        );
        // if the model's ceiling is High, escalation goes to High, not to a nonexistent Max
        let capped = [ThoughtLevel::Medium, ThoughtLevel::High];
        assert_eq!(
            escalate_effort_for_free_complex_task(Some(ThoughtLevel::Low), ThoughtLevel::High, true, false, &capped),
            Some(ThoughtLevel::High)
        );
    }

    #[tokio::test]
    async fn counting_sink_commits_on_text_and_thinking_but_not_usage() {
        let (real_tx, mut real_rx) = tokio::sync::mpsc::unbounded_channel::<crate::acp_client::StreamEvent>();
        let (sink, counter, handle) = counting_sink(&Some(real_tx));
        let sink = sink.expect("wrapped sink");
        sink.send(crate::acp_client::StreamEvent::Usage { input_tokens: 5, output_tokens: 5, cache_read_tokens: 0, acu: 0.0 }).unwrap();
        sink.send(crate::acp_client::StreamEvent::Text("hi".into())).unwrap();
        drop(sink);
        handle.expect("forwarder").await.expect("drained");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 1, "usage is not a commit, text is");
        // events happened live and in send order
        assert!(matches!(real_rx.recv().await, Some(crate::acp_client::StreamEvent::Usage { .. })));
        assert!(matches!(real_rx.recv().await, Some(crate::acp_client::StreamEvent::Text(_))));
    }

    fn fake_backend(settings: &Arc<RwLock<AppSettings>>, log: &LogFn, key: &str) -> BackendInstance {
        BackendInstance::Acp(AcpBackend::new(
            AcpEndpointConfig {
                key: key.into(),
                kind: BackendKind::Devin,
                label: format!("Fake {key}"),
                executable: "ai-proxy-nonexistent-test-backend".into(),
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
            settings.clone(),
            log.clone(),
        ))
    }

    #[tokio::test]
    async fn flex_rotates_through_candidates_on_precontent_failures() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let logs2 = logs.clone();
        let log: LogFn = Arc::new(move |_, _, msg| logs2.lock().unwrap().push(msg.to_string()));
        let router = BackendRouter::new(settings.clone(), log);

        // Two backends with nonexistent binaries fail before the first content —
        // perfect rotating failures. We feed the catalog via the cache mechanism,
        // because live warm-up for dead binaries is empty. The developer's disk cache
        // we clean up — otherwise its phantom models will also land in the pool.
        router.model_cache.write().await.clear();
        for key in ["bk-a", "bk-b"] {
            router.backends.write().await.push(fake_backend(&settings, &router.log, key));
            let mut entry = flex_test_model(&format!("free-model-{key}"), BackendKind::Devin, true, 262_144);
            entry.backend_key = key.into();
            entry.qualified_id = format!("free-model-{key}");
            router.model_cache.write().await.insert(key.to_string(), vec![entry]);
        }

        let result = router.run_turn(flex_request("hello"), None, None).await;
        assert!(result.is_err(), "all candidates are dead, the turn must fail");
        let collected = logs.lock().unwrap();
        let picks = collected.iter().filter(|m| m.contains("selected «")).count();
        assert_eq!(picks, 2, "both candidates get a real attempt: {collected:?}");
        let rotations = collected.iter().filter(|m| m.contains("attempt 2 after rotation")).count();
        assert_eq!(rotations, 1, "the second candidate is reached through rotation: {collected:?}");
        let precontent = collected.iter().filter(|m| m.contains("fell before the response started")).count();
        assert_eq!(precontent, 2, "every dead candidate fails before any content: {collected:?}");
    }

    #[tokio::test]
    async fn flex_rotation_respects_attempt_ceiling_with_many_dead_candidates() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let logs2 = logs.clone();
        let log: LogFn = Arc::new(move |_, _, msg| logs2.lock().unwrap().push(msg.to_string()));
        let router = BackendRouter::new(settings.clone(), log);
        router.model_cache.write().await.clear();

        // Letter suffixes instead of digits: digits in id would be read as
        // generations of one family, and a fresh-generation filter would leave
        // only one of six candidates — the test needs the full pool.
        for i in 0..6u8 {
            let key = format!("bk-{i}");
            let suffix = (b'a' + i) as char;
            router.backends.write().await.push(fake_backend(&settings, &router.log, &key));
            let mut entry = flex_test_model(&format!("free-model-{suffix}"), BackendKind::Devin, true, 262_144);
            entry.backend_key = key.clone();
            entry.qualified_id = format!("free-model-{suffix}");
            router.model_cache.write().await.insert(key, vec![entry]);
        }

        let result = router.run_turn(flex_request("hello"), None, None).await;
        let err = result.err().expect("everything dead");
        let picks = logs.lock().unwrap().iter().filter(|m| m.contains("selected «")).count();
        assert_eq!(picks, 4, "rotation stops at the attempt ceiling, not at the pool size");
        assert!(err.message.contains("exhausted 4 candidates"), "the ceiling note reaches the client: {}", err.message);
    }

    #[tokio::test]
    async fn title_rotation_orders_fast_free_first_and_falls_back_to_requested_model() {
        let settings = Arc::new(RwLock::new(AppSettings::default()));
        settings.write().await.auto_title_model = Some("free".into());
        let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let logs2 = logs.clone();
        let log: LogFn = Arc::new(move |_, _, msg| logs2.lock().unwrap().push(msg.to_string()));
        let router = BackendRouter::new(settings.clone(), log);
        router.model_cache.write().await.clear();

        // All backends dead: every attempt fails before content, so the rotation
        // walks the whole priority list and then falls back to the requested model.
        let mut swe = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        swe.backend_key = "devin".into();
        swe.qualified_id = "swe-2-1-medium".into();
        let mut oc_flash = flex_test_model("opencode/deepseek-v4.1-flash-free", BackendKind::Opencode, true, 262_144);
        oc_flash.backend_key = "opencode".into();
        oc_flash.qualified_id = "oc.opencode/deepseek-v4.1-flash-free".into();
        let mut oc_plain = flex_test_model("opencode/big-pickle", BackendKind::Opencode, true, 262_144);
        oc_plain.backend_key = "opencode".into();
        oc_plain.qualified_id = "oc.opencode/big-pickle".into();
        for (key, entries) in [
            ("devin", vec![swe]),
            ("opencode", vec![oc_flash, oc_plain]),
        ] {
            router.backends.write().await.push(fake_backend(&settings, &router.log, key));
            router.model_cache.write().await.insert(key.to_string(), entries);
        }

        let mut req = flex_request("Generate a concise, single-line task title of at most 36 characters");
        req.model = Some("adaptive".into());
        let result = router.run_turn(req, None, None).await;

        let collected = logs.lock().unwrap();
        let tries: Vec<&str> = collected
            .iter()
            .filter(|m| m.contains("Auto-title: trying"))
            .map(|m| m.as_str())
            .collect();
        assert_eq!(tries.len(), 2, "one attempt per backend — the opencode pool dedupes: {collected:?}");
        assert!(
            tries[0].contains("flash"),
            "the fast free endpoint leads the rotation: {tries:?}"
        );
        // The devin swe entry is tried only after the fast pool is exhausted.
        assert!(tries[1].contains("swe-2-1-medium"), "swe is the last resort: {tries:?}");
        assert!(
            collected.iter().any(|m| m.contains("falling back to the requested model")),
            "exhausted free pool falls back instead of failing the title: {collected:?}"
        );

        // adaptive is not in the catalog — the fallback surfaces its resolution
        // error, proving the turn went through the normal path after rotation.
        let err = result.err().expect("dead backends and an unknown model must fail");
        assert!(err.message.contains("adaptive"), "fallback error names the requested model: {}", err.message);
    }

    #[test]
    fn reflected_catalog_echo_detected_by_gateway_prefix() {
        assert!(is_reflected_catalog_echo("claude-fable-acp-de--epseek-v4-flash-high"));
        assert!(is_reflected_catalog_echo("claude-fable-acp-swe-2-1-medium"));
        assert!(!is_reflected_catalog_echo("swe-2-1-medium"));
        assert!(!is_reflected_catalog_echo("deepseek-v4-flash-high"));
        assert!(!is_reflected_catalog_echo("kilo/openrouter/free"));
    }

    #[test]
    fn generation_filter_drops_old_generations_but_keeps_newest() {
        let settings = AppSettings::default();
        let pool = vec![
            flex_test_model("swe-1-6", BackendKind::Devin, true, 262_144),
            flex_test_model("swe-1-7-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("gemini-3-5-flash-medium", BackendKind::Devin, false, 262_144),
            flex_test_model("gemini-3-8-flash-medium", BackendKind::Devin, false, 262_144),
            flex_test_model("adaptive", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, None);
        let ids: Vec<&str> = got.iter().map(|m| m.native_id.as_str()).collect();
        assert!(ids.contains(&"swe-2-1-medium"), "newest generation stays: {ids:?}");
        assert!(!ids.contains(&"swe-1-6"), "swe-1.6 is an old generation: {ids:?}");
        assert!(!ids.contains(&"swe-1-7-medium"), "swe-1.7 is an old generation: {ids:?}");
        assert!(ids.contains(&"gemini-3-8-flash-medium"), "newest flash stays: {ids:?}");
        assert!(!ids.contains(&"gemini-3-5-flash-medium"), "gemini-3.5 is old: {ids:?}");
        assert!(ids.contains(&"adaptive"), "versionless entries never drop: {ids:?}");
    }

    #[test]
    fn generation_filter_treats_dotted_and_dashed_versions_as_one_family() {
        let (key_a, ver_a) = generation_key_version("gemini-3-8-flash-medium");
        let (key_b, ver_b) = generation_key_version("gemini-3.8-flash");
        assert_eq!(key_a, key_b, "dash and dot separators are the same family");
        assert_eq!(ver_a, ver_b, "same version regardless of separators");
    }

    #[test]
    fn generation_filter_ignores_param_sizes() {
        // `30b`/`a3b` is a weight class, not a generation: without trimming, nano would have
        // it would be more «new» as 550b, though it's just a bigger model from the same line.
        let (key, ver) = generation_key_version("kilo/nvidia/nemotron-3-ultra-550b-a55b:free");
        assert_eq!(ver, vec![3], "only the real generation digit remains, got {ver:?} for key {key}");
        let (_, ver_lfm) = generation_key_version("kilo/liquid/lfm-3-1.7b:free");
        assert_eq!(ver_lfm, vec![3], "1.7b is a size, not a version: {ver_lfm:?}");
    }

    #[test]
    fn generation_filter_keeps_speed_variants_as_separate_families() {
        // flash is a separate class: although swe-2-flash is older than swe-2-1 by version,
        // it's a different family key, and the only fast SWE isn't eliminated.
        let settings = AppSettings::default();
        let pool = vec![
            flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("swe-2-flash-medium", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, None);
        assert_eq!(got.len(), 2, "flash variant is a separate family and survives");
    }

    #[test]
    fn fast_class_detection_uses_tokens_not_substrings() {
        for (id, expected) in [
            ("swe-2-flash-medium", true),
            ("gemini-3-8-flash-medium", true),
            ("nemotron-3-5-lightning-high", true),
            ("nemotron-3-nano-omni:free", true),
            ("gpt-5-4-mini-low", true),
            ("claude-haiku-5-5-medium", true),
            ("minimax-m2", false),
            ("swe-2-1-medium", false),
            ("claude-opus-5-5-medium", false),
        ] {
            let m = flex_test_model(id, BackendKind::Devin, true, 262_144);
            assert_eq!(is_fast_class_model(&m), expected, "id {id}");
        }
    }

    #[test]
    fn flex_candidates_filter_to_speed_capable_when_fast_requested() {
        let settings = AppSettings::default();
        let mut speedster = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        speedster.supported_speeds = vec![SpeedMode::Standard, SpeedMode::Fast];
        let pool = vec![
            speedster,
            flex_test_model("big-slow-model", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, Some(SpeedMode::Fast));
        assert_eq!(got.len(), 1, "only the fast-capable model survives");
        assert_eq!(got[0].native_id, "swe-2-1-medium");
        // with no speed request, there is no filter
        let got = flex_candidates(&pool, &settings, None, ThoughtLevel::Low, None);
        assert_eq!(got.len(), 2);
        // the flash model is fast by class, even without explicit fast backend modes
        let flashy = vec![
            flex_test_model("gemini-3-8-flash-medium", BackendKind::Devin, true, 262_144),
            flex_test_model("big-slow-model", BackendKind::Devin, true, 262_144),
        ];
        let got = flex_candidates(&flashy, &settings, None, ThoughtLevel::Low, Some(SpeedMode::Fast));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].native_id, "gemini-3-8-flash-medium");
        // an empty filter result isn't applied: a slow answer beats an empty one
        let slow_only = vec![flex_test_model("big-slow-model", BackendKind::Devin, true, 262_144)];
        let got = flex_candidates(&slow_only, &settings, None, ThoughtLevel::Low, Some(SpeedMode::Fast));
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn low_tier_prefers_fast_free_over_slow_free_and_fast_kilo_over_slow_free() {
        let settings = AppSettings::default();
        let fast_free = flex_test_model("swe-2-flash-medium", BackendKind::Devin, true, 262_144);
        let slow_free = flex_test_model("swe-2-1-medium", BackendKind::Devin, true, 262_144);
        let kilo_fast_free = flex_test_model("kilo/nvidia/nemotron-3-nano:free", BackendKind::Custom, true, 128_000);

        let chosen = choose_flex_model(&settings, &[fast_free.clone(), slow_free.clone()], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "swe-2-flash-medium", "fast free beats slow free in low tier");

        let chosen = choose_flex_model(&settings, &[kilo_fast_free.clone(), slow_free.clone()], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "kilo/nvidia/nemotron-3-nano:free", "fast kilo free beats slow free for greetings");

        let chosen = choose_flex_model(&settings, &[fast_free.clone(), kilo_fast_free.clone()], ThoughtLevel::Low, &HashMap::new()).expect("choice");
        assert_eq!(chosen.native_id, "swe-2-flash-medium", "reliable fast free still beats flaky fast free");
    }

    #[test]
    fn flex_conversation_key_is_stable_across_turns() {
        fn req_with(msgs: &[&str]) -> UnifiedTurnRequest {
            UnifiedTurnRequest {
                model: Some("flex".into()),
                system: String::new(),
                messages: msgs
                    .iter()
                    .map(|t| crate::types::NormalizedMessage {
                        role: "user".into(),
                        text: t.to_string(),
                        images: vec![],
                        ..Default::default()
                    })
                    .collect(),
                requested_effort: None,
                thinking_disabled: false,
                thinking_budget: None,
                requested_speed: None,
                cwd: None,
                ..Default::default()
            }
        }
        let turn1 = flex_conversation_key(&req_with(&["hello"]));
        let turn2 = flex_conversation_key(&req_with(&["hello", "and now the task"]));
        let turn3 = flex_conversation_key(&req_with(&["hello", "and now the task", "and one more"]));
        assert_eq!(turn1, turn2, "same first user message means same conversation");
        assert_eq!(turn2, turn3, "key stays stable as the conversation grows");
        let other = flex_conversation_key(&req_with(&["do the refactoring"]));
        assert_ne!(turn1, other, "different opener is a different conversation");
    }

    #[test]
    fn flex_sticky_invalidates_on_tier_escalation_or_low_quota() {
        let now = std::time::Instant::now();
        let empty = HashMap::new();
        assert!(flex_sticky_still_valid(0, 0, "opencode", "big-pickle", now, &empty));
        assert!(flex_sticky_still_valid(2, 1, "antigravity", "claude-opus-4-6", now, &empty));
        assert!(
            !flex_sticky_still_valid(0, 2, "opencode", "big-pickle", now, &empty),
            "escalating from Low greeting to High task must re-score instead of sticking to greeting model"
        );

        let mut low_quota = HashMap::new();
        low_quota.insert(
            "antigravity".to_string(),
            quota_report("antigravity", 3.0, vec!["claude".into()]),
        );
        assert!(
            !flex_sticky_still_valid(2, 2, "antigravity", "claude-opus-4-6", now, &low_quota),
            "sticky entry must yield when remaining quota drops below 5%"
        );
    }
}
