use crate::types::{
    BackendKind, BackendModelEntry, KiloFilterMode, OpenCodeFilterMode, RawModelEntry, SpeedMode,
    ThoughtConfigId, ThoughtLevel,
};
use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const CREATED_AT_ISO: &str = "2026-01-01T00:00:00Z";
const GATEWAY_ALIAS_PREFIX: &str = "claude-fable-acp-";
const GATEWAY_SAFE_HEX_PREFIX: &str = "h-";
const SAFE_HEX_ALPHABET: &[u8; 16] = b"0123456789cfjquw";

fn non_anthropic_blocklist_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"ark-code|astron|command-r|deepseek|doubao|gemini|gemma|glm|gpt|grok|hermes|hy3|kimi|lfm|\bling\b|llama|longcat|mimo|minimax|mistral|mixtral|moonshot|nemotron|openai|phi-|qianfan|qwen|tc-code|\bunic\b|yi-|stepfun|step-3|seed-|bytedance|hunyuan|granite|amazon\.nova|nova-|devstral|ministral|ernie|codex|arcee|trinity|abab|phi\d|\bk2\.|\bm2\.|jamba|arctic|solar|mercury|zamba|kat-coder|\bds-|dpsk")
            .expect("valid blocklist regex")
    })
}

fn gateway_tier_exact_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(sonnet|opus|haiku|fable|mythos)(-[\d.]+)?$").expect("valid tier regex"))
}

fn claude_tier_display_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(opus|sonnet|haiku|fable|mythos)\b").expect("valid tier display regex"))
}

fn effort_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)-(none|minimal|low|medium|high|xhigh|max)$").expect("valid effort suffix regex"))
}

fn speed_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)-(lightning|ultrafast|fast)$").expect("valid speed suffix regex"))
}

pub fn normalize_tier_display_name(name: &str) -> String {
    let trimmed = name.trim();
    if claude_tier_display_re().is_match(trimmed) && !trimmed.to_lowercase().starts_with("claude") {
        let mut chars = trimmed.chars();
        let capitalized = match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => trimmed.to_string(),
        };
        format!("Claude {capitalized}")
    } else {
        trimmed.to_string()
    }
}

/// Trims effort noise from display names: on some backends the effort level
/// baked into the model name ("GLM-5.2 High", "GPT-OSS 120B (Medium)",
/// "GLM-5.2 High 1M"), although effort is adjusted separately — in the picker this
/// shows up as effort scattered across names. Removes tokens consisting entirely
/// of level words (including ones in parentheses), except for fusion names:
/// there effort is part of the composition's identity, and by them upstream
/// variants are distinguished. Speed words (flash/lightning) are left alone — they
/// are not effort, but part of the name.
pub fn strip_effort_display_noise(name: &str) -> String {
    if name.to_lowercase().contains("fusion") {
        return name.trim().to_string();
    }
    fn is_effort_token(tok: &str) -> bool {
        let inner = tok
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')')
            .trim();
        parse_thought_level_name(inner).is_some()
    }
    let kept: Vec<&str> = name
        .split_whitespace()
        .filter(|tok| !is_effort_token(tok))
        .collect();
    if kept.is_empty() {
        return name.trim().to_string();
    }
    kept.join(" ")
}

fn format_model_token(tok: &str) -> String {
    let lower = tok.to_ascii_lowercase();
    match lower.as_str() {
        "gpt" => "GPT".to_string(),
        "glm" => "GLM".to_string(),
        "llm" => "LLM".to_string(),
        "ai" => "AI".to_string(),
        "api" => "API".to_string(),
        "oss" => "OSS".to_string(),
        "deepseek" => "DeepSeek".to_string(),
        "openai" => "OpenAI".to_string(),
        "nvidia" => "NVIDIA".to_string(),
        "qwen" => "Qwen".to_string(),
        "claude" => "Claude".to_string(),
        "gemini" => "Gemini".to_string(),
        "llama" => "Llama".to_string(),
        "grok" => "Grok".to_string(),
        "kimi" => "Kimi".to_string(),
        "mistral" => "Mistral".to_string(),
        "devstral" => "Devstral".to_string(),
        "ministral" => "Ministral".to_string(),
        "nemotron" => "Nemotron".to_string(),
        "omni" => "Omni".to_string(),
        "nano" => "Nano".to_string(),
        "flash" => "Flash".to_string(),
        "pro" => "Pro".to_string(),
        "ultra" => "Ultra".to_string(),
        "mini" => "Mini".to_string(),
        "turbo" => "Turbo".to_string(),
        "instruct" => "Instruct".to_string(),
        "reasoning" => "Reasoning".to_string(),
        "thinking" => "Thinking".to_string(),
        "chat" => "Chat".to_string(),
        "coder" => "Coder".to_string(),
        "z-ai" | "z.ai" => "Z.ai".to_string(),
        _ => {
            if let Some(rest) = lower.strip_prefix('v') {
                if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    return format!("V{rest}");
                }
            }
            if let Some(rest) = lower.strip_prefix('r') {
                if rest.chars().next().is_some_and(|c| c.is_ascii_digit()) && rest.len() <= 3 {
                    return format!("R{rest}");
                }
            }
            if (lower.ends_with('b') || lower.ends_with('m'))
                && lower.len() >= 2
                && lower[..lower.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == 'a')
                && lower.chars().any(|c| c.is_ascii_digit())
            {
                return lower.to_ascii_uppercase();
            }
            let mut chars = tok.chars();
            match chars.next() {
                Some(first) if first.is_ascii_alphabetic() => {
                    format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                }
                _ => tok.to_string(),
            }
        }
    }
}

/// Converts raw slug IDs returned by OpenAI/OpenRouter-style `/models` endpoints
/// (e.g. `deepseek/deepseek-v4.1-flash-1017-free`) into readable titles while
/// leaving already-formatted human names untouched.
pub fn prettify_external_model_name(id: &str, raw_name: &str) -> String {
    let cleaned = strip_effort_display_noise(raw_name).trim().to_string();
    let candidate = if cleaned.is_empty() { id.trim() } else { cleaned.as_str() };
    if candidate.contains(' ') && !candidate.contains('/') {
        return candidate.to_string();
    }

    let mut is_free = false;
    let mut base = candidate;
    if let Some((head, tag)) = base.rsplit_once(':') {
        if tag.eq_ignore_ascii_case("free") {
            is_free = true;
            base = head;
        } else if tag.eq_ignore_ascii_case("thinking") {
            base = head;
        }
    }

    let (vendor, model_slug) = match base.split_once('/') {
        Some((v, m)) if !v.is_empty() && !m.is_empty() => (Some(v), m),
        _ => (None, base),
    };

    let mut raw_tokens: Vec<&str> = model_slug
        .split(['-', '_'])
        .filter(|s| !s.is_empty())
        .collect();
    if raw_tokens
        .last()
        .is_some_and(|t| t.eq_ignore_ascii_case("free"))
    {
        is_free = true;
        raw_tokens.pop();
    }

    let mut out: Vec<String> = Vec::new();
    if let Some(v) = vendor {
        let v_fmt = format_model_token(v);
        let first_matches_vendor = raw_tokens
            .first()
            .is_some_and(|t| t.eq_ignore_ascii_case(v) || v.eq_ignore_ascii_case("z-ai") && t.eq_ignore_ascii_case("glm"));
        if !first_matches_vendor {
            out.push(v_fmt);
        }
    }
    for tok in raw_tokens {
        out.push(format_model_token(tok));
    }

    let mut result = if out.is_empty() {
        candidate.to_string()
    } else {
        out.join(" ")
    };
    if is_free {
        result.push_str(" (free)");
    }
    result
}

pub fn infer_external_efforts(id: &str, supports_reasoning_param: bool) -> Vec<ThoughtLevel> {
    let lower = id.to_ascii_lowercase();
    let is_reasoning = supports_reasoning_param
        || lower.contains("o1")
        || lower.contains("o3")
        || lower.contains("o4")
        || lower.contains("gpt-5")
        || lower.contains("claude")
        || lower.contains("gemini-2.5")
        || lower.contains("gemini-3")
        || lower.contains("deepseek-r1")
        || lower.contains("reasoning")
        || lower.contains("thinking")
        || lower.contains("qwq")
        || lower.contains("grok-3-mini")
        || lower.contains("grok-4")
        || lower.contains("glm-4.5")
        || lower.contains("glm-5");
    if is_reasoning {
        vec![ThoughtLevel::Low, ThoughtLevel::Medium, ThoughtLevel::High]
    } else {
        Vec::new()
    }
}

pub fn parse_thought_level_name(value: &str) -> Option<ThoughtLevel> {
    match value.trim().to_lowercase().as_str() {
        "none" => Some(ThoughtLevel::None),
        "minimal" => Some(ThoughtLevel::Minimal),
        "low" => Some(ThoughtLevel::Low),
        "medium" => Some(ThoughtLevel::Medium),
        "high" => Some(ThoughtLevel::High),
        "xhigh" => Some(ThoughtLevel::Xhigh),
        "max" => Some(ThoughtLevel::Max),
        _ => None,
    }
}

pub fn split_effort_suffix(id: &str) -> Option<(String, ThoughtLevel)> {
    let caps = effort_suffix_re().captures(id)?;
    let whole = caps.get(0)?;
    let eff = parse_thought_level_name(caps.get(1)?.as_str())?;
    let base = id[..id.len() - whole.as_str().len()].to_string();
    if base.is_empty() {
        return None;
    }
    Some((base, eff))
}

/// Devin exposes some effort levels as separate model ids (`<base>-<effort>`).
/// Populate the base entry's supported_efforts from sibling variants so the UI
/// can offer effort selection for the base model.
pub fn apply_devin_variant_efforts(entries: &mut [BackendModelEntry]) {
    use std::collections::HashMap;
    let mut variants: HashMap<String, Vec<ThoughtLevel>> = HashMap::new();
    for e in entries.iter() {
        if let Some((base, eff)) = split_effort_suffix(&e.native_id) {
            variants.entry(base).or_default().push(eff);
        }
    }
    if variants.is_empty() {
        return;
    }
    for e in entries.iter_mut() {
        if split_effort_suffix(&e.native_id).is_some() {
            continue;
        }
        if let Some(effs) = variants.get(&e.native_id) {
            for eff in effs {
                if !e.supported_efforts.contains(eff) {
                    e.supported_efforts.push(*eff);
                }
            }
            e.supported_efforts
                .sort_by_key(|l| ThoughtLevel::SCALE.iter().position(|s| s == l).unwrap_or(usize::MAX));
        }
    }
}

pub fn is_free_opencode_model(id: &str, name: &str) -> bool {
    let norm_id = id.trim().to_lowercase();
    if norm_id == "opencode/big-pickle" || norm_id.ends_with("-free") {
        return true;
    }
    let norm_name = name.trim().to_lowercase();
    norm_name == "free" || norm_name.ends_with(" free")
}

/// SWE families Cognition offers at no cost: swe-2*, except the lightning
/// speed variants, which are billed. swe-1.x and the fusion leads are billed
/// too. Checked against `devin models list` (CLI 3000.x, 2026-11).
pub fn is_free_devin_model_id(id: &str) -> bool {
    let lower = id.trim().to_lowercase();
    if lower.contains("lightning") {
        return false;
    }
    lower == "swe-2" || lower.starts_with("swe-2-")
}

// Legacy catalog aliases `<base>-max` ("SWE x Max" as separate
// entries) were removed: they duplicated models in the picker and produced ids like
// `swe-2-1-medium-max`. Backward compatibility with old configs is not
// needed in the catalog code — the router allows such ids by peeling off the suffix
// in the effort hint (see resolve_target_inner), separate entries are not needed.
pub fn filter_opencode_models(
    models: &[RawModelEntry],
    mode: OpenCodeFilterMode,
    custom_providers: &[String],
) -> Vec<RawModelEntry> {
    match mode {
        OpenCodeFilterMode::All => models.to_vec(),
        OpenCodeFilterMode::Custom if !custom_providers.is_empty() => {
            let prefixes: Vec<String> = custom_providers
                .iter()
                .map(|p| p.trim().to_lowercase())
                .filter(|p| !p.is_empty())
                .collect();
            models
                .iter()
                .filter(|m| {
                    let lower = m.id.to_lowercase();
                    prefixes.iter().any(|prefix| {
                        if prefix.ends_with('/') {
                            lower.starts_with(prefix)
                        } else {
                            lower.starts_with(&format!("{prefix}/")) || lower == *prefix
                        }
                    })
                })
                .cloned()
                .collect()
        }
        _ => models
            .iter()
            .filter(|m| {
                let lower = m.id.to_lowercase();
                lower.starts_with("opencode-go/")
                    || (lower.starts_with("opencode/") && is_free_opencode_model(&m.id, &m.name))
            })
            .cloned()
            .collect(),
    }
}

pub fn is_free_kilo_model(id: &str, name: &str) -> bool {
    let lower = id.trim().to_lowercase();
    let gateway_id = lower.strip_prefix("kilo/").unwrap_or(&lower);
    if gateway_id == "kilo-auto/free"
        || gateway_id == "openrouter/free"
        || gateway_id.ends_with(":free")
        || gateway_id.ends_with("-free")
    {
        return true;
    }
    let norm_name = name.trim().to_lowercase();
    norm_name.contains("(free)") || norm_name.ends_with(" free")
}

pub fn filter_kilo_models(models: &[RawModelEntry], mode: KiloFilterMode) -> Vec<RawModelEntry> {
    match mode {
        KiloFilterMode::All => models.to_vec(),
        KiloFilterMode::FreeOnly => models
            .iter()
            .filter(|m| is_free_kilo_model(&m.id, &m.name))
            .cloned()
            .collect(),
    }
}

/// Unified "freeness" rule for a model across all backends. Truly-free means
/// zero marginal price and no quota consumption: free SWE at
/// Devin, opencode-go and the free OpenCode pool, self-labeled free endpoints
/// kilo/openrouter. Subscription CLI (Copilot, Antigravity, Kimi, ...) don't land here:
/// there's no money per token, but the final quota window still burns out — their price
/// is set by the quota multiplier, not by zero.
///
/// The function is clean of (kind, id, name), so it also applies to the live
/// catalog and to disk-cache records on load: the is_free field in the cache
/// may have been computed by an older app version with different rules, and
/// cannot be trusted — otherwise a stale "free" status (for example,
/// copilot.auto from the `_ => true` era cache) would forever win the flex giveaway.
pub fn infer_is_free(kind: BackendKind, id: &str, name: &str) -> bool {
    match kind {
        BackendKind::Grok => false,
        BackendKind::Opencode => {
            is_free_opencode_model(id, name) || id.to_lowercase().starts_with("opencode-go/")
        }
        BackendKind::Devin => is_free_devin_model_id(id),
        BackendKind::Codex | BackendKind::External | BackendKind::Flex => false,
        _ => is_free_kilo_model(id, name),
    }
}

pub fn is_claude_desktop_compatible_id(id: &str) -> bool {
    let lower = id.trim().to_lowercase();
    if lower.is_empty() || non_anthropic_blocklist_re().is_match(&lower) {
        return false;
    }
    if gateway_tier_exact_re().is_match(&lower) {
        return true;
    }
    ["claude", "sonnet", "opus", "haiku", "fable", "mythos", "anthropic"]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn encode_safe_hex(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.as_bytes() {
        out.push(SAFE_HEX_ALPHABET[((byte >> 4) & 0x0f) as usize] as char);
        out.push(SAFE_HEX_ALPHABET[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_safe_hex(encoded: &str) -> Option<String> {
    if encoded.is_empty() || encoded.len() % 2 != 0 {
        return None;
    }
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(encoded.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = SAFE_HEX_ALPHABET.iter().position(|&c| c == pair[0])?;
        let lo = SAFE_HEX_ALPHABET.iter().position(|&c| c == pair[1])?;
        out.push(((hi << 4) | lo) as u8);
    }
    String::from_utf8(out).ok()
}

/// Names of the Anthropic first-party families. They are disguised in the alias body
/// just like non-anthropic vendor words, but for a different reason:
/// Claude clients recognize the original ids of their models (`claude-sonnet-5-5`,
/// `claude-fable-5-2`, ...) and switch to hardwired first-party
/// behavior — the effort switch disappears (the real sonnet has none),
/// flags and beta features turn on that the backend behind the proxy doesn't understand.
/// The request «breaks» precisely because the client thinks it is talking to
/// a real sonnet, while the proxy is actually Devin or another CLI.
/// The `s--onnet` masking breaks both exact-match and substring `claude-sonnet`;
/// «claude»/«anthropic» are left untouched — they are already present in the prefix itself
/// `claude-fable-acp-`, so the client cannot key on them.
fn anthropic_family_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"sonnet|opus|haiku|fable|mythos").expect("valid family regex"))
}

fn mask_double_dash(re: &Regex, body: &str) -> String {
    re.replace(body, |caps: &regex::Captures| {
        let m = &caps[0];
        // Insert after the second character, not the first: `haiku` -> `ha--iku`.
        // The `h--aiku` variant would begin with `h-` — the hex-encoding prefix —
        // and decode would take a readable alias for hex, while validation would
        // then drop it into an unreadable hex fallback. All maskable words
        // are longer than two characters, so the split is always inside a word.
        let split = m.char_indices().nth(2).map(|(i, _)| i).unwrap_or(m.len());
        format!("{}--{}", &m[..split], &m[split..])
    })
    .to_string()
}

/// Substitute gateway id for the catalog. Applied to ALL models without
/// exceptions — including real claude-*: the client should see
/// only the substitute id and work with the model as a generic custom one,
/// while the original id is allowed at the router's input as before.
/// Round-trip is exact: decode_gateway_model_id strips the prefix and all `--`.
pub fn to_gateway_model_id(native_id: &str) -> String {
    let valid_chars = !native_id.is_empty()
        && !native_id.contains("--")
        && native_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'));

    if valid_chars {
        let mut body = native_id.to_string();
        for _ in 0..32 {
            if !non_anthropic_blocklist_re().is_match(&body) && !anthropic_family_re().is_match(&body) {
                break;
            }
            let next = mask_double_dash(
                anthropic_family_re(),
                &mask_double_dash(non_anthropic_blocklist_re(), &body),
            );
            if next == body {
                break;
            }
            body = next;
        }

        let readable = format!("{GATEWAY_ALIAS_PREFIX}{body}");
        if readable.len() <= 245
            && !body.starts_with(GATEWAY_SAFE_HEX_PREFIX)
            && is_claude_desktop_compatible_id(&readable)
            && decode_gateway_model_id(&readable).as_deref() == Some(native_id)
        {
            return readable;
        }
    }

    format!(
        "{GATEWAY_ALIAS_PREFIX}{GATEWAY_SAFE_HEX_PREFIX}{}",
        encode_safe_hex(native_id)
    )
}

/// Unified gateway id for external API provider models (`ExternalBackend` and the model cache).
///
/// Slugs of external models contain `/` and `:` (`deepseek/deepseek-v4.1-flash-free`,
/// `…-reasoning:free`), which made `to_gateway_model_id` fall back to hex and
/// the catalog show an unreadable `…-h-657874…`. For external providers, disguising
/// families isn't needed: it's enough to replace invalid characters (`/` → `.`,
/// `:` → `-`), and the id stays readable.
pub fn external_gateway_model_id(provider_id: &str, native_id: &str) -> String {
    let raw = format!("ext-{provider_id}.{native_id}");
    let mut sanitized = String::with_capacity(raw.len());
    let mut replaced = false;
    for c in raw.chars() {
        match c {
            '/' => {
                sanitized.push('.');
                replaced = true;
            }
            ':' => {
                sanitized.push('-');
                replaced = true;
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') => sanitized.push(c),
            _ => {
                sanitized.push('-');
                replaced = true;
            }
        }
    }
    // Character replacement loses information (`a/x:free` and `a/x-free` would give one
    // id), so on any replacement we add a short deterministic
    // suffix from the original slug — the id stays readable and unique.
    if replaced {
        let mut h = Sha256::new();
        h.update(raw.as_bytes());
        let digest = format!("{:x}", h.finalize());
        sanitized.push('-');
        sanitized.push_str(&digest[..6]);
    }
    if sanitized.len() > 240 {
        sanitized.truncate(240);
    }
    to_gateway_model_id(&sanitized)
}

pub fn decode_gateway_model_id(id: &str) -> Option<String> {
    let trimmed = id.trim();
    if !trimmed.to_lowercase().starts_with(GATEWAY_ALIAS_PREFIX) {
        return None;
    }
    let body = &trimmed[GATEWAY_ALIAS_PREFIX.len()..];
    if body.is_empty() {
        return None;
    }
    if body.to_lowercase().starts_with(GATEWAY_SAFE_HEX_PREFIX) {
        return decode_safe_hex(&body[GATEWAY_SAFE_HEX_PREFIX.len()..].to_lowercase());
    }
    Some(body.replace("--", ""))
}

fn revision_date_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"-\d{8}$").expect("valid date suffix regex"))
}

/// Trims the trailing revision date (`-20250929`) — clients like Claude Code
/// send dated ids, while the replacement rules set it by the base name.
/// Returns None if there's no date or nothing remains without it.
pub fn strip_revision_date_suffix(id: &str) -> Option<&str> {
    let m = revision_date_suffix_re().find(id)?;
    let base = &id[..m.start()];
    if base.is_empty() { None } else { Some(base) }
}

pub fn normalize_effort_value(raw: Option<&str>) -> Option<ThoughtLevel> {
    let norm = raw?.trim().to_lowercase().replace('-', "_");
    match norm.as_str() {
        "none" | "off" => Some(ThoughtLevel::None),
        "minimal" => Some(ThoughtLevel::Minimal),
        "low" => Some(ThoughtLevel::Low),
        "medium" => Some(ThoughtLevel::Medium),
        "high" | "on" => Some(ThoughtLevel::High),
        "xhigh" | "extra" | "extra_high" | "very_high" => Some(ThoughtLevel::Xhigh),
        "max" | "ultra" => Some(ThoughtLevel::Max),
        _ => None,
    }
}

pub fn fit_supported_effort(
    desired: Option<ThoughtLevel>,
    supported: &[ThoughtLevel],
) -> Option<ThoughtLevel> {
    let desired = desired?;
    if supported.is_empty() || supported.contains(&desired) {
        return Some(desired);
    }
    let desired_idx = ThoughtLevel::SCALE.iter().position(|&v| v == desired)? as isize;
    let mut best: Option<ThoughtLevel> = None;
    let mut best_dist = isize::MAX;
    let mut best_idx = -1isize;

    for &cand in supported {
        let Some(idx) = ThoughtLevel::SCALE.iter().position(|&v| v == cand) else {
            continue;
        };
        let idx = idx as isize;
        let dist = (idx - desired_idx).abs();
        if dist < best_dist || (dist == best_dist && idx > best_idx) {
            best = Some(cand);
            best_dist = dist;
            best_idx = idx;
        }
    }
    best.or_else(|| supported.first().copied())
}

pub fn resolve_thought_level(
    requested_effort: Option<ThoughtLevel>,
    output_config_effort: Option<&str>,
    thinking_disabled: bool,
    thinking_budget: Option<u64>,
    default_level: Option<ThoughtLevel>,
    supported: &[ThoughtLevel],
) -> Option<ThoughtLevel> {
    let mut desired = requested_effort.or_else(|| normalize_effort_value(output_config_effort));

    if desired.is_none() {
        if thinking_disabled {
            desired = Some(ThoughtLevel::None);
        } else if let Some(budget) = thinking_budget {
            desired = Some(if budget < 2_048 {
                ThoughtLevel::Low
            } else if budget < 8_192 {
                ThoughtLevel::Medium
            } else if budget < 16_000 {
                ThoughtLevel::High
            } else if budget < 32_000 {
                ThoughtLevel::Xhigh
            } else {
                ThoughtLevel::Max
            });
        }
    }

    if desired.is_none() {
        desired = default_level;
    }

    fit_supported_effort(desired, supported)
}

pub fn resolve_speed(
    requested: Option<SpeedMode>,
    default_speed: Option<SpeedMode>,
    supported: &[SpeedMode],
) -> Option<SpeedMode> {
    let desired = requested.or(default_speed)?;
    if supported.is_empty() {
        return None;
    }
    if supported.contains(&desired) {
        return Some(desired);
    }
    if desired == SpeedMode::Fast && supported.contains(&SpeedMode::Ultrafast) {
        return Some(SpeedMode::Ultrafast);
    }
    if desired == SpeedMode::Ultrafast && supported.contains(&SpeedMode::Fast) {
        return Some(SpeedMode::Fast);
    }
    None
}

pub fn peel_effort_and_speed_suffixes(slug: &str) -> (String, Option<ThoughtLevel>, Option<SpeedMode>) {
    let mut base = slug.to_string();
    let mut speed = None;
    let mut effort = None;

    if let Some(m) = speed_suffix_re().find(&base) {
        let token = m.as_str()[1..].to_lowercase();
        speed = Some(if token == "fast" { SpeedMode::Fast } else { SpeedMode::Ultrafast });
        base.truncate(m.start());
    }

    if let Some(m) = effort_suffix_re().find(&base) {
        effort = normalize_effort_value(Some(&m.as_str()[1..]));
        base.truncate(m.start());
    }

    (base, effort, speed)
}

pub fn infer_model_line(id: &str) -> Option<&'static str> {
    let lower = id.to_lowercase();
    if lower.contains("opus") {
        Some("opus")
    } else if lower.contains("sonnet") {
        Some("sonnet")
    } else if lower.contains("haiku") {
        Some("haiku")
    } else if lower.contains("fable") {
        Some("fable")
    } else {
        None
    }
}

/// Explicit "1m"/"2m"/"4m" tokens win over the vendor heuristics: catalogues
/// like the Vercel gateway ship 4M-context models, and ACP agents expose no
/// metadata at all, so the name is the only signal available.
fn explicit_context_marker(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    for (needle, tokens) in [("4m", 4_000_000u64), ("2m", 2_000_000), ("1m", 1_000_000)] {
        let mut from = 0;
        while let Some(pos) = text[from..].find(needle) {
            let i = from + pos;
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let after = i + needle.len();
            let after_ok = after >= text.len() || !bytes[after].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return Some(tokens);
            }
            from = i + 1;
        }
    }
    None
}

pub fn infer_max_input_tokens(id: &str) -> u64 {
    let lower = id.to_lowercase();
    if let Some(tokens) = explicit_context_marker(&lower) {
        return tokens;
    }
    if lower.ends_with("-1m")
        || lower.contains("gemini")
        || lower.contains("deepseek")
        || lower.contains("claude-fable")
        || lower.contains("claude-opus-5")
        || lower.contains("claude-sonnet-5")
    {
        1_000_000
    } else if lower.contains("gpt-") || lower.contains("codex") || lower.contains("grok") {
        400_000
    } else {
        262_144
    }
}

pub fn infer_model_brand(id: &str, backend_kind: BackendKind) -> &'static str {
    let lower = id.to_lowercase();
    if lower.contains("claude") || lower.contains("opus") || lower.contains("sonnet") || lower.contains("haiku") || lower.contains("fable") || lower.contains("mythos") {
        "claude"
    } else if lower.contains("gemini") || lower.contains("gemma") || backend_kind == BackendKind::Antigravity {
        "gemini"
    } else if lower.contains("gpt") || lower.contains("codex") || lower.contains("o1") || lower.contains("o3") || lower.contains("o4") || backend_kind == BackendKind::Codex {
        "openai"
    } else if lower.contains("grok") || backend_kind == BackendKind::Grok {
        "grok"
    } else if lower.contains("deepseek") {
        "deepseek"
    } else if lower.contains("glm") || lower.contains("zhipu") || lower.contains("chatglm") || lower.contains("z-ai") {
        "glm"
    } else if lower.contains("openrouter") {
        "openrouter"
    } else if lower.contains("tokenrouter") {
        "tokenrouter"
    } else if lower.contains("mistral") || lower.contains("mixtral") || lower.contains("devstral") || lower.contains("ministral") || backend_kind == BackendKind::Mistral {
        "mistral"
    } else if lower.contains("llama") || lower.contains("meta") {
        "meta"
    } else if lower.contains("qwen") {
        "qwen"
    } else if lower.contains("cohere") || lower.contains("command-r") {
        "cohere"
    } else if lower.contains("nemotron") || lower.contains("nvidia") {
        "nvidia"
    } else if lower.contains("sonar") || lower.contains("perplexity") {
        "perplexity"
    } else if lower.contains("swe") {
        "devin"
    } else if backend_kind == BackendKind::Opencode {
        "opencode"
    } else if backend_kind == BackendKind::Copilot {
        "copilot"
    } else if backend_kind == BackendKind::Cursor {
        "cursor"
    } else if backend_kind == BackendKind::Cline {
        "cline"
    } else if backend_kind == BackendKind::Kimi || lower.contains("kimi") {
        "kimi"
    } else if backend_kind == BackendKind::Hermes || lower.contains("hermes") {
        "hermes"
    } else if lower.starts_with("kilo/") {
        "kilo"
    } else {
        "devin"
    }
}

#[derive(Debug, Clone)]
pub struct ParsedConfigCatalog {
    pub models: Vec<RawModelEntry>,
    pub modes: Vec<String>,
    pub thought_levels: Vec<ThoughtLevel>,
    pub thought_config_id: Option<ThoughtConfigId>,
    pub thought_wire_values: HashMap<ThoughtLevel, String>,
    pub speeds: Vec<SpeedMode>,
    pub current_model: Option<String>,
    pub current_mode: Option<String>,
    pub current_thought_level: Option<ThoughtLevel>,
    pub current_speed: Option<SpeedMode>,
}

fn flatten_select_options(options: Option<&Value>) -> Vec<&Value> {
    let mut flat = Vec::new();
    let Some(arr) = options.and_then(|v| v.as_array()) else {
        return flat;
    };
    for entry in arr {
        if let Some(nested) = entry.get("options").and_then(|v| v.as_array()) {
            for item in nested {
                if item.get("value").and_then(|v| v.as_str()).is_some() {
                    flat.push(item);
                }
            }
        } else if entry.get("value").and_then(|v| v.as_str()).is_some() {
            flat.push(entry);
        }
    }
    flat
}

/// ACP clients group the same models into several selection sections
/// (e.g., Copilot shows Auto both in the recommended and in the full list).
/// After flatten the groups disappear, so a repeated value turns into the second
/// record with the same id. We keep the first one: the duplicate carries neither a different backend,
/// nor any other parameters, but it breaks id uniqueness in /v1/models.
fn dedupe_raw_models(models: &mut Vec<RawModelEntry>) {
    let mut seen = HashSet::new();
    models.retain(|m| seen.insert(m.id.trim().to_lowercase()));
}

pub fn parse_config_catalog(config_options: Option<&Value>, fallback_models: Option<&Value>) -> ParsedConfigCatalog {
    let mut catalog = ParsedConfigCatalog {
        models: Vec::new(),
        modes: Vec::new(),
        thought_levels: Vec::new(),
        thought_config_id: None,
        thought_wire_values: HashMap::new(),
        speeds: Vec::new(),
        current_model: None,
        current_mode: None,
        current_thought_level: None,
        current_speed: None,
    };

    if let Some(opts) = config_options.and_then(|v| v.as_array()) {
        for option in opts {
            let id = option.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let category = option.get("category").and_then(|v| v.as_str()).unwrap_or("");
            let current = option.get("currentValue").and_then(|v| v.as_str()).map(|s| s.to_string());
            let entries = flatten_select_options(option.get("options"));

            if id == "model" {
                catalog.current_model = current;
                catalog.models = entries
                    .into_iter()
                    .filter_map(|e| {
                        let val = e.get("value")?.as_str()?.to_string();
                        let display_name = normalize_tier_display_name(e.get("name").and_then(|v| v.as_str()).unwrap_or(&val));
                        let supports_images = e
                            .get("_meta")
                            .and_then(|m| m.get("cognition.ai/supportsImages"))
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        let desc = e.get("description").and_then(|v| v.as_str()).map(|s| s.to_string());
                        Some(RawModelEntry {
                            id: val,
                            name: display_name,
                            supports_images,
                            description: desc,
                            supported_efforts: Vec::new(),
                            effort_wire_values: HashMap::new(),
                            default_effort: None,
                            supported_speeds: Vec::new(),
                        })
                    })
                    .collect();
            } else if id == "mode" {
                catalog.current_mode = current;
                catalog.modes = entries
                    .into_iter()
                    .filter_map(|e| e.get("value").and_then(|v| v.as_str()).map(|s| s.to_string()))
                    .collect();
            } else if id == "speed" {
                catalog.current_speed = current.as_deref().and_then(|s| match s {
                    "standard" => Some(SpeedMode::Standard),
                    "fast" => Some(SpeedMode::Fast),
                    "ultrafast" => Some(SpeedMode::Ultrafast),
                    _ => None,
                });
                catalog.speeds = entries
                    .into_iter()
                    .filter_map(|e| match e.get("value").and_then(|v| v.as_str())? {
                        "standard" => Some(SpeedMode::Standard),
                        "fast" => Some(SpeedMode::Fast),
                        "ultrafast" => Some(SpeedMode::Ultrafast),
                        _ => None,
                    })
                    .collect();
            } else if id == "thought_level" || id == "effort" || id == "reasoning_effort" || category == "thought_level" {
                catalog.thought_config_id = Some(match id {
                    "effort" => ThoughtConfigId::Effort,
                    "reasoning_effort" => ThoughtConfigId::ReasoningEffort,
                    _ => ThoughtConfigId::ThoughtLevel,
                });
                catalog.current_thought_level = normalize_effort_value(current.as_deref());
                let mut levels = Vec::new();
                for e in entries {
                    if let Some(wire) = e.get("value").and_then(|v| v.as_str()) {
                        if let Some(norm) = normalize_effort_value(Some(wire)) {
                            if !levels.contains(&norm) {
                                levels.push(norm);
                            }
                            catalog.thought_wire_values.insert(norm, wire.to_string());
                        }
                    }
                }
                catalog.thought_levels = levels;
            }
        }
    }

    if catalog.models.is_empty() {
        if let Some(fallbacks) = fallback_models.and_then(|v| v.as_array()) {
            catalog.models = fallbacks
                .iter()
                .filter_map(|m| {
                    let id = m.get("modelId")?.as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    let raw_name = m.get("name").and_then(|v| v.as_str()).unwrap_or(id);
                    let desc = m.get("description").and_then(|v| v.as_str()).map(|s| s.to_string());
                    Some(RawModelEntry {
                        id: id.to_string(),
                        name: normalize_tier_display_name(raw_name),
                        supports_images: true,
                        description: desc,
                        supported_efforts: Vec::new(),
                        effort_wire_values: HashMap::new(),
                        default_effort: None,
                        supported_speeds: Vec::new(),
                    })
                })
                .collect();
        }
    }

    dedupe_raw_models(&mut catalog.models);

    catalog
}

/// Removes duplicate records of the same backend from the full catalog with the
/// same `native_id`. ACP clients (for example, Copilot) send the same
/// model in multiple sections of the selector; `dedupe_raw_models` collapses them
/// within a single warm-up, but the cache written by another version of the app or
/// before collapsing keeps the duplicates — and `/v1/models` returns two `copilot.auto`
/// entries with different display_name. We keep the first record: the rest carry neither
/// another backend nor other parameters.
pub fn dedupe_model_entries(entries: &mut Vec<BackendModelEntry>) {
    let mut seen = HashSet::new();
    entries.retain(|m| seen.insert((m.backend_key.to_lowercase(), m.native_id.trim().to_lowercase())));
}

pub fn assign_unique_display_names(entries: &mut [BackendModelEntry]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for m in entries.iter() {
        *counts.entry(m.name.clone()).or_insert(0) += 1;
    }

    let mut used = HashSet::new();
    for m in entries.iter_mut() {
        let is_devin = m.backend_kind == BackendKind::Devin;
        let provider_tag = m
            .description
            .split(':')
            .next()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(&m.backend_label);

        let mut display = m.name.clone();
        if counts.get(&m.name).copied().unwrap_or(0) > 1 {
            if is_devin && !used.contains(&display) {
                // Keep Devin primary copy clean
            } else {
                display = format!("{} ({})", m.name, provider_tag);
            }
        }
        if used.contains(&display) {
            let mut n = 2usize;
            while used.contains(&format!("{display} #{n}")) {
                n += 1;
            }
            display = format!("{display} #{n}");
        }
        used.insert(display.clone());
        m.display_name = display;
    }
}

pub fn format_anthropic_models_list(models: &[BackendModelEntry], gateway_aliases: bool) -> Value {
    let data: Vec<Value> = models
        .iter()
        .map(|m| {
            let id = if gateway_aliases {
                &m.gateway_id
            } else {
                &m.qualified_id
            };
            let max_effort = m
                .supported_efforts
                .iter()
                .max_by_key(|level| {
                    ThoughtLevel::SCALE
                        .iter()
                        .position(|candidate| candidate == *level)
                        .unwrap_or(0)
                })
                .map(ThoughtLevel::as_str)
                .unwrap_or("max");
            let mut obj = json!({
                "type": "model",
                "id": id,
                "display_name": m.display_name,
                "description": m.description,
                "max_effort_level": max_effort,
                "created_at": CREATED_AT_ISO,
                "max_input_tokens": m.max_input_tokens,
                "max_tokens": m.max_tokens,
                "capabilities": {
                    "thinking": {
                        "types": {
                            "enabled": { "supported": true },
                            "adaptive": { "supported": true },
                            "disabled": { "supported": true }
                        }
                    }
                }
            });
            if let Some(line) = infer_model_line(&m.native_id) {
                obj["line"] = json!(line);
            }
            obj
        })
        .collect();

    let first_id = data.first().and_then(|v| v.get("id")).cloned().unwrap_or(Value::Null);
    let last_id = data.last().and_then(|v| v.get("id")).cloned().unwrap_or(Value::Null);

    json!({
        "data": data,
        "has_more": false,
        "first_id": first_id,
        "last_id": last_id
    })
}

pub fn format_openai_models_list(models: &[BackendModelEntry]) -> Value {
    let data: Vec<Value> = models
        .iter()
        .map(|m| {
            let input_modalities: Vec<&str> = if m.supports_images {
                vec!["text", "image"]
            } else {
                vec!["text"]
            };
            let modality = if m.supports_images { "text+image->text" } else { "text->text" };
            let efforts: Vec<&str> = m.supported_efforts.iter().map(|e| e.as_str()).collect();
            let speeds: Vec<&str> = m.supported_speeds.iter().map(|s| s.as_str()).collect();
            let mut supported_parameters: Vec<&str> = vec![
                "max_tokens",
                "temperature",
                "top_p",
                "stop",
                "stream",
                "tools",
                "tool_choice",
            ];
            if !efforts.is_empty() {
                supported_parameters.extend(["reasoning", "reasoning_effort", "include_reasoning"]);
            }
            let reasoning = if efforts.is_empty() {
                json!({ "supported": false })
            } else {
                json!({ "supported": true, "effort": &efforts })
            };
            let supported_features: Vec<&str> = vec!["tools"];
            json!({
                "id": m.qualified_id,
                "object": "model",
                "created": 1767225600u64,
                "owned_by": m.backend_kind.as_str(),
                "name": m.display_name,
                "display_name": m.display_name,
                "description": m.description,
                "max_input_tokens": m.max_input_tokens,
                "max_tokens": m.max_tokens,
                "context_window": m.max_input_tokens,
                "max_output_tokens": m.max_tokens,
                "context_length": m.max_input_tokens,
                "max_output_length": m.max_tokens,
                "architecture": {
                    "modality": modality,
                    "input_modalities": &input_modalities,
                    "output_modalities": ["text"]
                },
                "input_modalities": &input_modalities,
                "output_modalities": ["text"],
                "top_provider": {
                    "context_length": m.max_input_tokens,
                    "max_completion_tokens": m.max_tokens,
                    "is_moderated": false
                },
                "supported_parameters": supported_parameters,
                "supported_features": supported_features,
                "supported_sampling_parameters": ["temperature", "top_p", "max_tokens", "stop"],
                "reasoning": reasoning,
                "supported_efforts": &efforts,
                "supported_speeds": &speeds,
                "is_free": m.is_free,
                "brand": m.brand,
                "backend": m.backend_key,
                "backend_kind": m.backend_kind.as_str(),
                "backend_label": m.backend_label,
                "native_id": m.native_id,
                "gateway_id": m.gateway_id,
                "context_inferred": m.context_inferred
            })
        })
        .collect();

    json!({
        "object": "list",
        "data": data
    })
}

/// Reasoning effort level labels for the Codex catalog — custom wording,
/// shown in the Codex effort selector.
fn codex_reasoning_description(level: ThoughtLevel) -> &'static str {
    match level {
        ThoughtLevel::None => "No explicit reasoning",
        ThoughtLevel::Minimal => "Bare minimum of reasoning for trivial tasks",
        ThoughtLevel::Low => "Faster answers with lighter reasoning",
        ThoughtLevel::Medium => "Balanced speed and reasoning depth",
        ThoughtLevel::High => "Deeper reasoning for complex problems",
        ThoughtLevel::Xhigh => "Extra deep reasoning for hard problems",
        ThoughtLevel::Max => "Maximum reasoning depth for the hardest problems",
    }
}

/// Codex-native model catalog (the `model_catalog_url` of a custom provider).
/// Codex takes instructions, context windows, modalities and reasoning levels
/// from it; without it, unfamiliar slugs run on generic settings and a stream
/// with no done events is never assembled into a response. The catalog is built
/// from the live router model list.
///
/// instructions_template — the Codex agent instructions, extracted from Codex's
/// own cache of the OpenAI catalog (see http_server). When there is no cache the
/// model_messages field is left out, and Codex falls back to its built-in
/// default instructions.
pub fn format_codex_catalog(
    models: &[BackendModelEntry],
    instructions_template: Option<&str>,
    gateway_aliases: bool,
) -> Value {
    // A single effort ladder for all entries — in the form of the native OpenAI
    // catalog (low/medium/high/xhigh/max). Previously each model advertised
    // its own set from the backend: Devin has medium/high/max, Antigravity low…xhigh,
    // and some have nothing at all — so the effort switcher in Codex looked different
    // for each model ("scattered"). Normalization is the proxy's job: the router
    // fits the requested level to the backend's real capabilities via
    // fit_supported_effort (xhigh on Devin goes up to max via tie-break upward,
    // max on Antigravity settles down into xhigh). minimal/none aren't in the ladder:
    // the cheap tier is covered by low. ultra is deliberately not advertised: in Codex
    // this is a separate multi-agent mode, not ordinary reasoning effort, and the proxy
    // does not implement it as a mode.
    const UNIFORM_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for m in models {
        let slug = if gateway_aliases { &m.gateway_id } else { &m.qualified_id };
        if !seen.insert(slug.clone()) {
            continue;
        }
        let reasoning: Vec<Value> = UNIFORM_LEVELS
            .iter()
            .map(|l| {
                json!({
                    "effort": l,
                    "description": codex_reasoning_description(
                        normalize_effort_value(Some(l)).unwrap_or(ThoughtLevel::Medium)
                    ),
                })
            })
            .collect();
        let default_level = "medium";
        let tokens = if m.max_input_tokens > 0 { m.max_input_tokens } else { 272_000 };
        // Speed tiers in the native OpenAI catalog format: app-server
        // emits additional_speed_tiers in model/list, and the client shows
        // a speed switch. Without the field there's no way to select fast/ultrafast in the UI.
        let speed_tiers: Vec<&str> = m
            .supported_speeds
            .iter()
            .filter(|s| **s != SpeedMode::Standard)
            .map(|s| s.as_str())
            .collect();
        let mut entry = json!({
            "slug": slug,
            "display_name": if m.display_name.is_empty() { slug } else { &m.display_name },
            "description": m.description,
            "default_reasoning_level": default_level,
            "supported_reasoning_levels": reasoning,
            "shell_type": "unified_exec",
            "visibility": "list",
            "supported_in_api": true,
            "priority": out.len() + 1,
            "support_verbosity": false,
            "truncation_policy": { "mode": "tokens", "limit": 10_000 },
            "experimental_supported_tools": [],
            "context_window": tokens,
            "max_context_window": tokens,
            "additional_speed_tiers": speed_tiers,
            "input_modalities": if m.supports_images { json!(["text", "image"]) } else { json!(["text"]) },
        });
        if let Some(tpl) = instructions_template {
            entry["model_messages"] = json!({ "instructions_template": tpl });
        }
        out.push(entry);
    }

    json!({ "models": out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_alias_round_trip() {
        let samples = [
            "agy-primary.claude-opus-5-5",
            "agy-a3f9ab07.gemini-4-hydrogen",
            "oc-go.kimi-k2.5",
            "oc-free.big-pickle",
            "grok.grok-4.7",
            "codex.gpt-5.4",
            "deepseek-v4-pro-high",
            "claude-sonnet-5-5-medium",
            "claude-fable-5-2-medium",
            "claude-opus-5-5",
            "fusion-claude-sonnet-5-5-high-sidekick-swe-2-medium",
        ];
        for s in samples {
            let aliased = to_gateway_model_id(s);
            assert!(is_claude_desktop_compatible_id(&aliased), "failed for {s} -> {aliased}");
            assert!(!aliased.contains("-h-"), "expected readable alias for {s}, got {aliased}");
            assert_eq!(decode_gateway_model_id(&aliased).as_deref(), Some(s));
        }
    }

    #[test]
    fn gateway_alias_hides_first_party_claude_patterns() {
        // The client recognizes native ids of its models and enables
        // first-party behavior — the alias body must not retain any
        // exact id, substring `claude-<family>`, or bare family.
        for (native, family) in [
            ("claude-sonnet-5-5-medium", "sonnet"),
            ("claude-opus-5-5", "opus"),
            ("claude-haiku-5-5-medium", "haiku"),
            ("claude-fable-5-2-medium", "fable"),
        ] {
            let aliased = to_gateway_model_id(native);
            assert_ne!(aliased, native, "native id must not survive: {native}");
            let body = aliased.strip_prefix(GATEWAY_ALIAS_PREFIX).unwrap();
            assert!(!body.contains(family), "{family} is not masked in {aliased}");
        // adjacency is checked in the body, not in the full id: the prefix itself
        // `claude-fable-acp-` legitimately contains `claude-fable` — the client
        // must tolerate it, otherwise it would accept no alias at all.
            assert!(!body.contains(&format!("claude-{family}")), "adjacency survives in {aliased}");
            assert_eq!(decode_gateway_model_id(&aliased).as_deref(), Some(native));
        }
        // Legacy aliases from the era without family masking remain valid:
        // decode strips the prefix and all `--` regardless of whether they were.
        assert_eq!(
            decode_gateway_model_id("claude-fable-acp-claude-sonnet-5-5-medium").as_deref(),
            Some("claude-sonnet-5-5-medium")
        );
        assert_eq!(
            decode_gateway_model_id("claude-fable-acp-agy-primary.claude-opus-5-5").as_deref(),
            Some("agy-primary.claude-opus-5-5")
        );
    }

    #[test]
    fn config_catalog_dedupes_repeated_model_values_from_groups() {
        // Copilot ACP shows Auto both in the recommended group and in
        // the full options group. After flatten it's the same value twice;
        // in the catalog it must stay as one entry, otherwise /v1/models
        // returns a duplicate id.
        let config = serde_json::json!([
            {
                "id": "model",
                "currentValue": "auto",
                "options": [
                    {
                        "name": "Recommended",
                        "options": [
                            { "value": "auto", "name": "Auto" },
                            { "value": "gpt-5", "name": "GPT 5" }
                        ]
                    },
                    {
                        "name": "All models",
                        "options": [
                            { "value": "auto", "name": "Auto" },
                            { "value": "claude-sonnet-5-5", "name": "Claude Sonnet" }
                        ]
                    }
                ]
            }
        ]);
        let parsed = parse_config_catalog(Some(&config), None);
        let ids: Vec<&str> = parsed.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["auto", "gpt-5", "claude-sonnet-5-5"]);
    }

    #[test]
    fn revision_date_suffix_stripped_only_when_trailing() {
        assert_eq!(strip_revision_date_suffix("claude-sonnet-4-5-20250929"), Some("claude-sonnet-4-5"));
        assert_eq!(strip_revision_date_suffix("claude-haiku-4-5-20251001"), Some("claude-haiku-4-5"));
        assert_eq!(strip_revision_date_suffix("claude-sonnet-4-5"), None);
        // date not at the end — not a revision
        assert_eq!(strip_revision_date_suffix("claude-20250929-fast"), None);
        // nothing to trim — return nothing
        assert_eq!(strip_revision_date_suffix("-20250929"), None);
        assert_eq!(strip_revision_date_suffix(""), None);
    }

    #[test]
    fn codex_catalog_shape_dedupe_and_levels() {
        fn entry(qualified: &str, efforts: Vec<ThoughtLevel>, images: bool, ctx: u64) -> BackendModelEntry {
            BackendModelEntry {
                id: qualified.to_string(),
                name: qualified.to_string(),
                display_name: format!("Display {qualified}"),
                gateway_id: format!("claude-fable-acp-{qualified}"),
                supports_images: images,
                description: format!("Desc {qualified}"),
                backend_key: "devin".to_string(),
                backend_kind: BackendKind::Devin,
                backend_label: "Devin".to_string(),
                native_id: qualified.to_string(),
                qualified_id: qualified.to_string(),
                brand: "devin".to_string(),
                max_input_tokens: ctx,
                max_tokens: 64_000,
                supported_efforts: efforts,
                supported_speeds: vec![],
                is_free: true,
                context_inferred: false,
            }
        }
        let models = vec![
            entry("swe-2-1-medium", vec![ThoughtLevel::Medium, ThoughtLevel::High, ThoughtLevel::Max], true, 262_144),
            entry("copilot.auto", vec![], false, 128_000),
            // a duplicate slug must collapse — otherwise catalog uniqueness breaks
            entry("copilot.auto", vec![], false, 128_000),
        ];
        let catalog = format_codex_catalog(&models, Some("INSTRUCTIONS"), true);
        let entries = catalog["models"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "duplicate slugs must collapse");

        let first = &entries[0];
        // slug aliases — gateway id, which also goes back into requests
        assert_eq!(first["slug"], "claude-fable-acp-swe-2-1-medium");
        assert_eq!(first["display_name"], "Display swe-2-1-medium");
        assert_eq!(first["shell_type"], "unified_exec");
        assert_eq!(first["visibility"], "list");
        assert_eq!(first["supported_in_api"], true);
        assert_eq!(first["priority"], 1);
        assert_eq!(first["context_window"], 262_144);
        assert_eq!(first["input_modalities"], json!(["text", "image"]));
        assert_eq!(first["model_messages"]["instructions_template"], "INSTRUCTIONS");
        // one single ladder for all records, regardless of backend capabilities:
        // the switch in Codex must look the same, while adapting to the
        // real backend is the router's job (fit_supported_effort)
        let efforts: Vec<&str> = first["supported_reasoning_levels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["effort"].as_str().unwrap())
            .collect();
        assert_eq!(efforts, vec!["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(first["default_reasoning_level"], "medium");
        // each level has a human-readable label
        assert!(first["supported_reasoning_levels"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["description"].as_str().map(|d| !d.is_empty()).unwrap_or(false)));

        let second = &entries[1];
        // a model without effort tuning gets the same single ladder
        let fallback: Vec<&str> = second["supported_reasoning_levels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["effort"].as_str().unwrap())
            .collect();
        assert_eq!(fallback, vec!["low", "medium", "high", "xhigh", "max"]);
        assert_eq!(second["input_modalities"], json!(["text"]));
        // without slug aliases — qualified id
        let plain = format_codex_catalog(&models, None, false);
        let plain_entries = plain["models"].as_array().unwrap();
        assert_eq!(plain_entries[0]["slug"], "swe-2-1-medium");
        // if there are no instructions, model_messages is absent entirely — Codex uses built-in
        assert!(plain_entries[0].get("model_messages").is_none());
        // the zero context window is replaced by a sensible default
        let zero_ctx = vec![entry("x", vec![], false, 0)];
        let zero_cat = format_codex_catalog(&zero_ctx, None, false);
        assert_eq!(zero_cat["models"][0]["context_window"], 272_000);

        // speed tiers are advertised in the form of the native OpenAI catalog —
        // otherwise the client has nothing to show for the speed switcher
        let mut speedy = entry("speedy", vec![], false, 128_000);
        speedy.supported_speeds = vec![SpeedMode::Standard, SpeedMode::Fast, SpeedMode::Ultrafast];
        let mut plain_entry = entry("plain", vec![], false, 128_000);
        plain_entry.supported_speeds = vec![SpeedMode::Standard];
        let cat = format_codex_catalog(&[speedy, plain_entry], None, false);
        assert_eq!(cat["models"][0]["additional_speed_tiers"], json!(["fast", "ultrafast"]));
        assert_eq!(cat["models"][1]["additional_speed_tiers"], json!([]));
    }

    #[test]
    fn opencode_go_free_filter() {
        let models = vec![
            RawModelEntry {
                id: "opencode-go/kimi-k2.5".into(),
                name: "Kimi K2.5".into(),
                supports_images: true,
                description: None,
                supported_efforts: vec![],
                effort_wire_values: HashMap::new(),
                default_effort: None,
                supported_speeds: vec![],
            },
            RawModelEntry {
                id: "opencode/big-pickle".into(),
                name: "Big Pickle".into(),
                supports_images: false,
                description: None,
                supported_efforts: vec![],
                effort_wire_values: HashMap::new(),
                default_effort: None,
                supported_speeds: vec![],
            },
            RawModelEntry {
                id: "openai/gpt-5".into(),
                name: "GPT 5".into(),
                supports_images: true,
                description: None,
                supported_efforts: vec![],
                effort_wire_values: HashMap::new(),
                default_effort: None,
                supported_speeds: vec![],
            },
        ];
        let filtered = filter_opencode_models(&models, OpenCodeFilterMode::GoFree, &[]);
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].id, "opencode-go/kimi-k2.5");
        assert_eq!(filtered[1].id, "opencode/big-pickle");
    }

    #[test]
    fn kilo_free_filter_keeps_only_zero_cost_ids() {
        // Real ids observed from the Kilo ACP catalog probe (2026-11).
        let cases: Vec<(&str, bool)> = vec![
            ("kilo/kilo-auto/free", true),
            ("kilo/openrouter/free", true),
            ("kilo/baidu/ernie-5.5-flash-preview:free", true),
            ("kilo/nvidia/llama-3.1-nemotron-70b-instruct:free", true),
            ("kilo/liquid/lfm-3-1.7b:free", true),
            ("kilo/particle-ai/particle-1:free", true),
            ("kilo/recursive/flint-v1.0:free", true),
            ("kilo/reflection/beam-free", true),
            ("kilo/google/gemini-3-pro-image", false),
            ("kilo/anthropic/claude-opus-4.5", false),
            ("kilo/openai/gpt-5.2", false),
            ("github-copilot/claude-sonnet-4.5", false),
        ];
        for (id, expected) in cases.iter().copied() {
            assert_eq!(is_free_kilo_model(id, id), expected, "id {id}");
        }
        let models: Vec<RawModelEntry> = cases
            .iter()
            .map(|(id, _)| RawModelEntry {
                id: (*id).into(),
                name: (*id).into(),
                supports_images: false,
                description: None,
                supported_efforts: vec![],
                effort_wire_values: HashMap::new(),
                default_effort: None,
                supported_speeds: vec![],
            })
            .collect();
        let filtered = filter_kilo_models(&models, KiloFilterMode::FreeOnly);
        assert!(filtered.iter().all(|m| is_free_kilo_model(&m.id, &m.name)));
        assert_eq!(filtered.len(), 8);
        assert_eq!(filter_kilo_models(&models, KiloFilterMode::All).len(), 12);
    }

    #[test]
    fn effort_fitting_picks_nearest_supported() {
        let supported = [ThoughtLevel::Medium, ThoughtLevel::High, ThoughtLevel::Max];
        assert_eq!(fit_supported_effort(Some(ThoughtLevel::Xhigh), &supported), Some(ThoughtLevel::Max));
        assert_eq!(fit_supported_effort(Some(ThoughtLevel::Low), &supported), Some(ThoughtLevel::Medium));
    }

    #[test]
    fn free_devin_models_cover_only_swe2_without_lightning() {
        for (id, expected) in [
            ("swe-2-1-medium", true),
            ("swe-2-1-max", true),
            ("swe-2-high", true),
            ("swe-2-flash-medium", true),
            ("swe-2", true),
            ("swe-2-1-lightning", false),
            ("swe-2-lightning-medium", false),
            ("swe-1-7-medium", false),
            ("swe-1-6", false),
            ("fusion-claude-opus-5-5-medium-sidekick-swe-2-1-medium", false),
            ("claude-sonnet-5-5", false),
        ] {
            assert_eq!(is_free_devin_model_id(id), expected, "id {id}");
        }
    }

    #[test]
    fn legacy_max_catalog_id_peels_to_base_with_max_hint() {
        // Old configs may have saved the id of a removed catalog entry
        // `swe-2-1-medium-max`. That entry no longer exists, but the router must
        // resolve it to the base model with effort hint max.
        let (base, effort, speed) = peel_effort_and_speed_suffixes("swe-2-1-medium-max");
        assert_eq!(base, "swe-2-1-medium");
        assert_eq!(effort, Some(ThoughtLevel::Max));
        assert_eq!(speed, None);
    }

    #[test]
    fn strip_effort_display_noise_drops_bare_effort_tokens() {
        assert_eq!(strip_effort_display_noise("GLM-5.2 High"), "GLM-5.2");
        assert_eq!(strip_effort_display_noise("GPT-OSS 120B (Medium)"), "GPT-OSS 120B");
        assert_eq!(strip_effort_display_noise("GLM-5.2 High 1M"), "GLM-5.2 1M");
        assert_eq!(strip_effort_display_noise("GLM-5.2"), "GLM-5.2");
        assert_eq!(strip_effort_display_noise("Nemotron 3.5 Lightning"), "Nemotron 3.5 Lightning");
        assert_eq!(strip_effort_display_noise("Claude Sonnet 4.6 (Thinking)"), "Claude Sonnet 4.6 (Thinking)");
        // fusion: effort is part of the composition's identity, don't touch
        let fusion = "Fusion (Opus High + GPT Max)";
        assert_eq!(strip_effort_display_noise(fusion), fusion);
        // don't cut into the void
        assert_eq!(strip_effort_display_noise("High"), "High");
        assert_eq!(strip_effort_display_noise("(Medium)"), "(Medium)");
    }

    #[test]
    fn claude_tier_names_get_the_family_prefix_once() {
        assert_eq!(normalize_tier_display_name("Opus 4.6"), "Claude Opus 4.6");
        assert_eq!(normalize_tier_display_name("Sonnet 5.5"), "Claude Sonnet 5.5");
        assert_eq!(normalize_tier_display_name("opus 4.6"), "Claude Opus 4.6");
        assert_eq!(normalize_tier_display_name("sonnet 5.5"), "Claude Sonnet 5.5");
        assert_eq!(normalize_tier_display_name("haiku 4.5"), "Claude Haiku 4.5");
        assert_eq!(normalize_tier_display_name("Haiku 4.6"), "Claude Haiku 4.6");
        assert_eq!(normalize_tier_display_name("Claude Opus 4.6"), "Claude Opus 4.6");
        assert_eq!(normalize_tier_display_name("GPT-5.4"), "GPT-5.4");
        assert_eq!(normalize_tier_display_name("  Opus 4.6  "), "Claude Opus 4.6");
    }

    #[test]
    fn explicit_context_markers_beat_vendor_heuristics() {
        // Gateway catalogues ship 4M models; ACP agents give no metadata, so the
        // name is the only signal.
        assert_eq!(infer_max_input_tokens("subquadratic/subq-savant-1.4 4M"), 4_000_000);
        assert_eq!(infer_max_input_tokens("vendor/thing-4m"), 4_000_000);
        assert_eq!(infer_max_input_tokens("vendor/thing 2M context"), 2_000_000);
        // "1mb"/"4ms" must not be read as context sizes.
        assert_eq!(infer_max_input_tokens("vendor/model-1mb"), 262_144);
        assert_eq!(infer_max_input_tokens("vendor/model-4ms"), 262_144);
        // Existing vendor heuristics still apply.
        assert_eq!(infer_max_input_tokens("gemini-4-argon"), 1_000_000);
        assert_eq!(infer_max_input_tokens("gpt-6-luna"), 400_000);
    }

    #[test]
    fn prettify_external_model_name_formats_slugs_cleanly() {
        assert_eq!(
            prettify_external_model_name(
                "deepseek/deepseek-v4.1-flash-1017-free",
                "deepseek/deepseek-v4.1-flash-1017-free"
            ),
            "DeepSeek V4.1 Flash 1017 (free)"
        );
        assert_eq!(
            prettify_external_model_name(
                "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free",
                "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free"
            ),
            "NVIDIA Nemotron 3 Nano Omni 30B A3B Reasoning (free)"
        );
        assert_eq!(
            prettify_external_model_name("anthropic/claude-sonnet-4.6", "Claude Sonnet 4.6"),
            "Claude Sonnet 4.6"
        );
    }

    #[test]
    fn external_model_ids_stay_readable_instead_of_hex() {
        // Slugs with `/` and `:` must not fall back to hex (`…-h-657874…`):
        // in the model catalog that reads as noise.
        for native in [
            "deepseek/deepseek-v4.1-flash-1017-free",
            "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free",
            "anthropic/claude-sonnet-4.6",
        ] {
            let id = external_gateway_model_id("tokenrouter", native);
            assert!(!id.contains("-h-"), "hex fallback came back for {native}: {id}");
            assert!(id.starts_with("claude-fable-acp-ext-tokenrouter."), "unexpected prefix: {id}");
            assert!(is_claude_desktop_compatible_id(&id), "id incompatible with the client: {id}");
            assert!(!id.contains('/'), "slash must not survive: {id}");
        }
        // Different slugs don't collapse into one ID.
        let a = external_gateway_model_id("tokenrouter", "deepseek/x:free");
        let b = external_gateway_model_id("tokenrouter", "deepseek/x-free");
        assert_ne!(a, b);
    }

    #[test]
    fn duplicate_backend_models_collapse_before_naming() {
        let entry = |native: &str, name: &str| BackendModelEntry {
            id: format!("copilot.{native}"),
            name: name.into(),
            display_name: name.into(),
            gateway_id: format!("claude-fable-acp-copilot.{native}"),
            supports_images: true,
            description: "GitHub Copilot: auto".into(),
            backend_key: "copilot".into(),
            backend_kind: BackendKind::Copilot,
            backend_label: "Copilot".into(),
            native_id: native.into(),
            qualified_id: format!("copilot.{native}"),
            brand: "copilot".into(),
            max_input_tokens: 262_144,
            max_tokens: 64_000,
            supported_efforts: Vec::new(),
            supported_speeds: Vec::new(),
            is_free: false,
                context_inferred: false,
        };
        let mut entries = vec![entry("auto", "Auto"), entry("auto", "Auto"), entry("gpt-5", "GPT-5")];
        dedupe_model_entries(&mut entries);
        assert_eq!(entries.len(), 2);
        assign_unique_display_names(&mut entries);
        assert!(entries.iter().all(|m| !m.display_name.contains("#2")));
    }

    #[test]
    fn devin_variant_efforts_merge_into_base() {
        fn entry(native: &str, efforts: Vec<ThoughtLevel>) -> BackendModelEntry {
            BackendModelEntry {
                id: native.to_string(),
                name: native.to_string(),
                display_name: native.to_string(),
                gateway_id: native.to_string(),
                supports_images: false,
                description: String::new(),
                backend_key: "devin".to_string(),
                backend_kind: BackendKind::Devin,
                backend_label: "Devin".to_string(),
                native_id: native.to_string(),
                qualified_id: native.to_string(),
                brand: "claude".to_string(),
                max_input_tokens: 0,
                max_tokens: 0,
                supported_efforts: efforts,
                supported_speeds: vec![],
                is_free: false,
                context_inferred: false,
            }
        }
        let mut entries = vec![
            entry("claude-sonnet-5-5", vec![ThoughtLevel::Medium]),
            entry("claude-sonnet-5-5-low", vec![]),
            entry("claude-sonnet-5-5-high", vec![]),
            entry("swe-2-1-medium", vec![]),
        ];
        apply_devin_variant_efforts(&mut entries);
        let base = entries.iter().find(|e| e.native_id == "claude-sonnet-5-5").unwrap();
        assert_eq!(
            base.supported_efforts,
            vec![ThoughtLevel::Low, ThoughtLevel::Medium, ThoughtLevel::High]
        );
        // Variant entries themselves are left untouched.
        let variant = entries.iter().find(|e| e.native_id == "swe-2-1-medium").unwrap();
        assert!(variant.supported_efforts.is_empty());
    }

    #[test]
    fn split_effort_suffix_parses() {
        assert_eq!(
            split_effort_suffix("claude-sonnet-5-5-high"),
            Some(("claude-sonnet-5-5".to_string(), ThoughtLevel::High))
        );
        assert_eq!(split_effort_suffix("claude-sonnet-5-5"), None);
        assert_eq!(
            split_effort_suffix("deepseek-v4-1-flash-1017-xhigh"),
            Some(("deepseek-v4-1-flash-1017".to_string(), ThoughtLevel::Xhigh))
        );
    }

    #[test]
    fn openai_models_list_reports_capabilities_and_efforts() {
        let entry = |qualified: &str, efforts: Vec<ThoughtLevel>, images: bool, free: bool| BackendModelEntry {
            id: qualified.to_string(),
            name: qualified.to_string(),
            display_name: format!("Display {qualified}"),
            gateway_id: format!("gw-{qualified}"),
            supports_images: images,
            description: format!("Desc {qualified}"),
            backend_key: "ext:tokenrouter".to_string(),
            backend_kind: BackendKind::External,
            backend_label: "TokenRouter".to_string(),
            native_id: qualified.to_string(),
            qualified_id: qualified.to_string(),
            brand: "deepseek".to_string(),
            max_input_tokens: 1_000_000,
            max_tokens: 8_192,
            supported_efforts: efforts,
            supported_speeds: vec![SpeedMode::Standard, SpeedMode::Fast],
            is_free: free,
            context_inferred: false,
        };
        let models = vec![
            entry("ext:tokenrouter/deepseek-v4.1-flash-1214-free", vec![ThoughtLevel::Low, ThoughtLevel::High], true, true),
            entry("oc-free.text-only", vec![], false, false),
        ];
        let list = format_openai_models_list(&models);
        let data = list["data"].as_array().unwrap();
        assert_eq!(data.len(), 2);

        let vision = &data[0];
        assert_eq!(vision["input_modalities"], json!(["text", "image"]));
        assert_eq!(vision["architecture"]["modality"], "text+image->text");
        assert_eq!(vision["architecture"]["input_modalities"], json!(["text", "image"]));
        assert_eq!(vision["context_length"], 1_000_000);
        assert_eq!(vision["top_provider"]["max_completion_tokens"], 8_192);
        assert_eq!(vision["max_output_length"], 8_192);
        assert_eq!(vision["reasoning"]["supported"], true);
        assert_eq!(vision["reasoning"]["effort"], json!(["low", "high"]));
        assert_eq!(vision["supported_efforts"], json!(["low", "high"]));
        assert_eq!(vision["supported_speeds"], json!(["standard", "fast"]));
        assert!(vision["supported_parameters"].as_array().unwrap().contains(&json!("reasoning_effort")));
        assert_eq!(vision["is_free"], true);
        assert_eq!(vision["backend_kind"], "external");

        let text_only = &data[1];
        assert_eq!(text_only["input_modalities"], json!(["text"]));
        assert_eq!(text_only["architecture"]["modality"], "text->text");
        assert_eq!(text_only["reasoning"]["supported"], false);
        assert!(!text_only["supported_parameters"].as_array().unwrap().contains(&json!("reasoning")));
    }
}
