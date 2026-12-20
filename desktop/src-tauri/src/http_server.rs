use crate::acp_client::StreamEvent;
use crate::cancel::CancelOnDrop;
use crate::db::AppDb;
use crate::models::{
    format_anthropic_models_list, format_openai_models_list, normalize_effort_value,
};
use crate::pricing::{calculate_costs, error_turn_counters, estimate_tokens_from_chars};
use crate::router::{BackendRouter, RunTurnError, RunTurnOutput};
use crate::types::{
    AppSettings, ImageAttachment, NormalizedMessage, NormalizedThinkingBlock, NormalizedTool,
    NormalizedToolCall, NormalizedToolChoice, NormalizedToolResult, PartialUsage, RequestLogEntry,
    SpeedMode, UnifiedTurnRequest, THINKING_SIGNATURE_PLACEHOLDER,
};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{mpsc, RwLock};
use tower_http::cors::{Any, CorsLayer};

// Stub signature moved out to types.rs: Anthropic thinking blocks carry
// a cryptographic signature from the server. The proxy gives the client the real signature,
// if upstream sent it, and otherwise a stub — it is syntactically valid for
// clients, but when proxied back into the Anthropic format such blocks
// are discarded.

#[derive(Clone)]
pub struct HttpSharedState {
    pub router: Arc<BackendRouter>,
    pub settings: Arc<RwLock<AppSettings>>,
    pub db: Arc<AppDb>,
    pub on_request_log: Option<Arc<dyn Fn(&RequestLogEntry) + Send + Sync>>,
    pub force_openai: bool,
}

#[derive(Deserialize)]
pub struct ModelsQuery {
    pub refresh: Option<String>,
    pub raw: Option<String>,
    pub format: Option<String>,
}

fn check_auth(headers: &HeaderMap, expected: &Option<String>) -> bool {
    let Some(exp) = expected.as_deref().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return true;
    };
    if let Some(v) = headers.get("x-api-key").and_then(|x| x.to_str().ok()) {
        if v.trim() == exp {
            return true;
        }
    }
    if let Some(auth) = headers.get("authorization").and_then(|x| x.to_str().ok()) {
        if let Some(token) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
            if token.trim() == exp {
                return true;
            }
        }
    }
    false
}

fn anthropic_error(status: StatusCode, err_type: &str, message: &str) -> Response {
    (
        status,
        Json(json!({
            "type": "error",
            "error": { "type": err_type, "message": message }
        })),
    )
        .into_response()
}

fn openai_error(status: StatusCode, err_type: &str, message: &str) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "message": message,
                "type": err_type,
                "param": null,
                "code": null
            }
        })),
    )
        .into_response()
}

async fn run_nonstreaming_turn(
    state: &HttpSharedState,
    unified: UnifiedTurnRequest,
) -> Result<RunTurnOutput, RunTurnError> {
    let cancel_token = crate::cancel::CancelToken::new();
    let router = state.router.clone();
    let cancel_for_turn = cancel_token.clone();
    let turn_task = tokio::spawn(async move {
        router
            .run_turn(unified, None, Some(cancel_for_turn))
            .await
    });
    let mut cancel_guard = CancelOnDrop::new(cancel_token);

    let result = match turn_task.await {
        Ok(result) => result,
        Err(err) => Err(RunTurnError::from(format!(
            "Background backend-turn task failed with an error: {err}"
        ))),
    };
    cancel_guard.disarm();
    result
}

fn record_turn_error(
    state: &HttpSharedState,
    request_id: String,
    protocol: &str,
    path: String,
    model: String,
    latency_ms: u64,
    est_in_chars: usize,
    prompt_preview: Option<String>,
    err: &RunTurnError,
    settings: &AppSettings,
    partial: &PartialUsage,
) {
    let backend_started = err.backend_key.is_some();
    let (input_tokens, output_tokens, cache_read_tokens, acu, usage_source) =
        error_turn_counters(backend_started, err.cancelled, partial, est_in_chars);
    let (cost_usd, api_equivalent_usd) = err
        .backend_kind
        .map(|kind| {
            calculate_costs(
                settings,
                kind,
                err.resolved_model.as_deref().unwrap_or(model.as_str()),
                input_tokens,
                output_tokens,
                cache_read_tokens,
            )
        })
        .unwrap_or((0.0, 0.0));
    record_request_log(
        state,
        RequestLogEntry {
            id: 0,
            created_at: Utc::now().to_rfc3339(),
            request_id,
            protocol: protocol.into(),
            method: "POST".into(),
            path,
            model,
            resolved_model: err.resolved_model.clone(),
            effort: err.effort.clone(),
            backend_key: err.backend_key.clone(),
            account_label: err.backend_label.clone(),
            status: if err.cancelled { 499 } else { 502 },
            latency_ms,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            thinking_tokens: 0,
            usage_source: usage_source.into(),
            cost_usd,
            api_equivalent_usd,
            acu,
            error: Some(err.message.clone()),
            prompt_preview,
            response_preview: None,
        },
    );
}

fn extract_anthropic_system_cache_control(val: Option<&Value>) -> Option<Value> {
    let arr = val?.as_array()?;
    let mut out = None;
    for item in arr {
        if let Some(cc) = item.get("cache_control") {
            out = Some(cc.clone());
        }
    }
    out
}

fn extract_anthropic_system(val: Option<&Value>) -> String {
    let Some(v) = val else { return String::new() };
    if let Some(s) = v.as_str() {
        return s.trim().to_string();
    }
    let Some(arr) = v.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            parts.push(s.to_string());
        } else if item.get("type").and_then(|t| t.as_str()) == Some("text") {
            if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                parts.push(t.to_string());
            }
        }
    }
    parts.join("\n\n").trim().to_string()
}

/// Parsing result of an Anthropic message's content: clean text without
/// tool markers plus structured tool data. For backend executors text is restored
/// via NormalizedMessage::flattened_text.
#[derive(Default)]
struct AnthropicContent {
    text: String,
    images: Vec<ImageAttachment>,
    thinking_blocks: Vec<NormalizedThinkingBlock>,
    tool_calls: Vec<NormalizedToolCall>,
    tool_results: Vec<NormalizedToolResult>,
    cache_control: Option<Value>,
    cache_control_target: Option<String>,
}

/// Empty turn: the client pressed Enter on an empty field and sent `.` (Claude Code
/// inserts a dot as minimal text). Such a turn drags the full context
/// (for Devin that's ~94k input tokens) and does nothing — cheaper to cut it off
/// before routing than to pay for an empty response.
///
/// We reject only definitely empty ones: no images, tool blocks, and text
/// longer than a pair of characters. Short meaningful answers («yes», «ok», «1»)
/// pass — they don't exceed the length threshold only if it's a single character.
fn is_empty_turn_text(text: &str) -> bool {
    let t = text.trim();
    t.is_empty() || t == "." || t == ".." || t == "…"
}

/// Checks that the only meaningful message is an empty turn.
/// Returns true only for the last user message with empty text and no
/// attachments: the rest of the history messages don't affect this decision.
fn last_user_message_is_empty(raw_messages: &[Value]) -> bool {
    let Some(last) = raw_messages
        .iter()
        .rev()
        .find(|m| {
            m.get("role").and_then(|r| r.as_str()).map(|r| r == "user").unwrap_or(false)
        })
    else {
        return false;
    };
    let Some(content) = last.get("content") else { return true };
    if let Some(s) = content.as_str() {
        return is_empty_turn_text(s);
    }
    let Some(arr) = content.as_array() else { return true };
    // Any block other than text makes the turn non-empty: image, document, tool.
    for block in arr {
        let kind = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match kind {
            "text" | "input_text" | "output_text" => {
                let text = block.get("text").and_then(|t| t.as_str()).unwrap_or("");
                if !is_empty_turn_text(text) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn normalize_anthropic_content(val: Option<&Value>) -> AnthropicContent {    let mut out = AnthropicContent::default();
    let Some(v) = val else {
        return out;
    };
    if let Some(s) = v.as_str() {
        out.text = s.to_string();
        return out;
    }
    let Some(arr) = v.as_array() else {
        return out;
    };
    let mut text_parts = Vec::new();
    for block in arr {
        if let Some(cc) = block.get("cache_control") {
            out.cache_control = Some(cc.clone());
            // Remember the block type: without it the marker will have to be set on
            // the last block and cache more than the client asked for.
            out.cache_control_target = block
                .get("type")
                .and_then(|t| t.as_str())
                .map(|t| t.to_string());
        }
        let kind = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match kind {
            "text" => {
                if let Some(t) = block.get("text").and_then(|x| x.as_str()) {
                    text_parts.push(t.to_string());
                }
            }
            "image" => {
                if let Some(src) = block.get("source") {
                    if src.get("type").and_then(|t| t.as_str()) == Some("base64") {
                        if let Some(data) = src.get("data").and_then(|d| d.as_str()) {
                            let mime = src
                                .get("media_type")
                                .and_then(|m| m.as_str())
                                .unwrap_or("image/png");
                            out.images.push(ImageAttachment {
                                data: data.to_string(),
                                mime_type: mime.to_string(),
                            });
                        }
                    }
                }
            }
            "thinking" => {
                let text = block.get("thinking").and_then(|x| x.as_str()).unwrap_or("");
                if !text.is_empty() {
                    out.thinking_blocks.push(NormalizedThinkingBlock {
                        text: text.to_string(),
                        signature: block
                            .get("signature")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                    });
                }
            }
            "tool_use" => {
                let name = block.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                let inp = block.get("input").cloned().unwrap_or(json!({}));
                out.tool_calls.push(NormalizedToolCall {
                    id: block
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name: name.to_string(),
                    input_json: inp.to_string(),
                });
            }
            "tool_result" => {
                let is_err = block.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false);
                let nested = normalize_anthropic_content(block.get("content"));
                out.tool_results.push(NormalizedToolResult {
                    tool_use_id: block
                        .get("tool_use_id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    text: nested.text,
                    is_error: is_err,
                });
                out.images.extend(nested.images);
            }
            _ => {}
        }
    }
    out.text = text_parts.join("\n\n").trim().to_string();
    out
}

/// tools from the Anthropic request: array of {name, description?, input_schema}.
fn parse_anthropic_tools(val: Option<&Value>) -> Vec<NormalizedTool> {
    let mut out = Vec::new();
    let Some(arr) = val.and_then(|v| v.as_array()) else {
        return out;
    };
    for t in arr {
        let Some(name) = t.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        out.push(NormalizedTool {
            name: name.to_string(),
            description: t
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string(),
            input_schema: t.get("input_schema").cloned().unwrap_or(json!({ "type": "object" })),
            cache_control: t.get("cache_control").cloned(),
        });
    }
    out
}

/// tools from OpenAI requests. Chat Completions nests the description inside
/// function{}, Responses API — flat, next to type:"function".
fn parse_openai_tools(val: Option<&Value>) -> Vec<NormalizedTool> {
    let mut out = Vec::new();
    let Some(arr) = val.and_then(|v| v.as_array()) else {
        return out;
    };
    for t in arr {
        let f = t.get("function").unwrap_or(t);
        let Some(name) = f.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        out.push(NormalizedTool {
            name: name.to_string(),
            description: f
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string(),
            input_schema: f
                .get("parameters")
                .or_else(|| f.get("input_schema"))
                .cloned()
                .unwrap_or(json!({ "type": "object" })),
            cache_control: None,
        });
    }
    out
}

fn parse_anthropic_tool_choice(val: Option<&Value>) -> Option<NormalizedToolChoice> {
    let v = val?;
    match v.get("type").and_then(|t| t.as_str())? {
        "auto" => Some(NormalizedToolChoice::Auto),
        "none" => Some(NormalizedToolChoice::None),
        "any" => Some(NormalizedToolChoice::Any),
        "tool" => v
            .get("name")
            .and_then(|n| n.as_str())
            .map(|n| NormalizedToolChoice::Tool(n.to_string())),
        _ => None,
    }
}

fn parse_openai_tool_choice(val: Option<&Value>) -> Option<NormalizedToolChoice> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return match s {
            "auto" => Some(NormalizedToolChoice::Auto),
            "none" => Some(NormalizedToolChoice::None),
            "required" => Some(NormalizedToolChoice::Any),
            _ => None,
        };
    }
    // Chat Completions nests the name under "function"; the Responses API puts
    // it at the top level.
    v.get("function")
        .and_then(|f| f.get("name"))
        .and_then(|n| n.as_str())
        .or_else(|| v.get("name").and_then(|n| n.as_str()))
        .map(|n| NormalizedToolChoice::Tool(n.to_string()))
}

fn normalize_openai_content(val: Option<&Value>) -> (String, Vec<ImageAttachment>) {
    let Some(v) = val else {
        return (String::new(), Vec::new());
    };
    if let Some(s) = v.as_str() {
        return (s.to_string(), Vec::new());
    }
    let Some(arr) = v.as_array() else {
        return (String::new(), Vec::new());
    };
    let mut text_parts = Vec::new();
    let mut images = Vec::new();
    for part in arr {
        let kind = part.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match kind {
            "text" | "input_text" | "output_text" => {
                if let Some(t) = part.get("text").and_then(|x| x.as_str()) {
                    text_parts.push(t.to_string());
                }
            }
            "image_url" | "input_image" => {
                let url = part
                    .get("image_url")
                    .and_then(|u| u.get("url").or(Some(u)))
                    .or_else(|| part.get("image_url"))
                    .and_then(|u| u.as_str());
                if let Some(u) = url {
                    if let Some(rest) = u.strip_prefix("data:") {
                        if let Some((meta, b64)) = rest.split_once(";base64,") {
                            images.push(ImageAttachment {
                                data: b64.to_string(),
                                mime_type: meta.to_string(),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (text_parts.join("\n\n").trim().to_string(), images)
}

/// Canonical (Anthropic-style) stop_reason in the OpenAI Chat dictionary.
fn openai_finish_reason(stop_reason: &str) -> &'static str {
    match stop_reason {
        "max_tokens" => "length",
        "tool_use" => "tool_calls",
        _ => "stop",
    }
}

fn estimate_request_chars(req: &UnifiedTurnRequest) -> usize {
    let mut c = req.system.len();
    for m in &req.messages {
        c += m.flattened_text().len() + m.images.len() * 2800;
    }
    for t in &req.tools {
        c += t.name.len() + t.description.len() + t.input_schema.to_string().len();
    }
    c
}

fn record_request_log(
    state: &HttpSharedState,
    entry: RequestLogEntry,
) {
    if let Ok(saved) = state.db.insert_request_log(&entry) {
        if let Some(cb) = &state.on_request_log {
            cb(&saved);
        }
    }
}

async fn health_handler(State(state): State<HttpSharedState>) -> Json<Value> {
    let backends = state.router.get_health_statuses().await;
    let models = state.router.list_models().await;
    let active_sessions = state.router.active_session_count().await;
    let s = state.settings.read().await;
    let devin_ready = backends
        .iter()
        .find(|b| b.kind == crate::types::BackendKind::Devin)
        .map(|b| b.ready)
        .unwrap_or_else(|| backends.iter().any(|b| b.ready));

    Json(json!({
        "ok": true,
        "devinReady": devin_ready,
        "modelsCount": models.len(),
        "activeSessions": active_sessions,
        "mode": s.mode.as_str(),
        "cwd": s.cwd,
        "backends": backends
    }))
}

async fn models_handler(
    State(state): State<HttpSharedState>,
    headers: HeaderMap,
    uri: Uri,
    Query(q): Query<ModelsQuery>,
) -> Response {
    let s = state.settings.read().await.clone();
    if !check_auth(&headers, &s.api_key) {
        return anthropic_error(StatusCode::UNAUTHORIZED, "authentication_error", "Invalid API key.");
    }

    let refresh = q.refresh.as_deref() == Some("1");
    let raw_ids = q.raw.as_deref() == Some("1");
    if refresh || state.router.list_models().await.is_empty() {
        state.router.warm_up(refresh).await;
    }
    let settings_snapshot = state.settings.read().await.clone();
    let models: Vec<_> = state
        .router
        .list_models()
        .await
        .into_iter()
        .filter(|m| !crate::router::is_model_disabled(&settings_snapshot, m))
        .collect();

    let path = uri.path();
    let is_openai = state.force_openai
        || q.format.as_deref() == Some("openai")
        || path.starts_with("/openai/");

    if is_openai {
        Json(format_openai_models_list(&models)).into_response()
    } else {
        Json(format_anthropic_models_list(&models, s.gateway_aliases && !raw_ids)).into_response()
    }
}

/// Looks for instructions_template in the local Codex catalog cache
/// (~/.codex/models_cache*.json). Codex itself downloads this catalog from OpenAI,
/// so the text always matches the version installed on the user's side —
/// and it doesn't need to be embedded in our app. OpenAI's native slugs
/// preferred over the rest: they are guaranteed to be generated by this catalog,
/// and not by our own endpoint (Codex caches that one too).
fn extract_codex_instructions_template() -> Option<String> {
    let home = dirs::home_dir()?;
    let entries = std::fs::read_dir(home.join(".codex")).ok()?;
    let mut best_native: Option<String> = None;
    let mut best_any: Option<String> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("models_cache") || !name.ends_with(".json") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(entry.path()) else { continue };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else { continue };
        let Some(models) = parsed.get("models").and_then(|v| v.as_array()) else { continue };
        for m in models {
            let slug = m.get("slug").and_then(|v| v.as_str()).unwrap_or("");
            let Some(tpl) = m
                .get("model_messages")
                .and_then(|mm| mm.get("instructions_template"))
                .and_then(|v| v.as_str())
            else {
                continue;
            };
            // Codex agent instructions — a long document; short lines
            // are not them.
            if tpl.len() < 5_000 {
                continue;
            }
            let is_native = slug.starts_with("gpt") || slug.starts_with("codex") || slug.starts_with('o');
            let better_any = best_any.as_ref().map(|cur| tpl.len() > cur.len()).unwrap_or(true);
            if better_any {
                best_any = Some(tpl.to_string());
            }
            if is_native {
                let better_native = best_native.as_ref().map(|cur| tpl.len() > cur.len()).unwrap_or(true);
                if better_native {
                    best_native = Some(tpl.to_string());
                }
            }
        }
    }
    best_native.or(best_any)
}

async fn codex_catalog_handler(
    State(state): State<HttpSharedState>,
    headers: HeaderMap,
) -> Response {
    let s = state.settings.read().await.clone();
    if !check_auth(&headers, &s.api_key) {
        return anthropic_error(StatusCode::UNAUTHORIZED, "authentication_error", "Invalid API key.");
    }
    if state.router.list_models().await.is_empty() {
        state.router.warm_up(false).await;
    }
    let settings_snapshot = state.settings.read().await.clone();
    let models: Vec<_> = state
        .router
        .list_models()
        .await
        .into_iter()
        .filter(|m| !crate::router::is_model_disabled(&settings_snapshot, m))
        .collect();
    let template = extract_codex_instructions_template();
    Json(crate::models::format_codex_catalog(&models, template.as_deref(), s.gateway_aliases)).into_response()
}

async fn count_tokens_handler(
    State(state): State<HttpSharedState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let s = state.settings.read().await.clone();
    if !check_auth(&headers, &s.api_key) {
        return anthropic_error(StatusCode::UNAUTHORIZED, "authentication_error", "Invalid API key.");
    }
    let parsed: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let sys_len = extract_anthropic_system(parsed.get("system")).len();
    let mut msg_len = 0usize;
    if let Some(arr) = parsed.get("messages").and_then(|v| v.as_array()) {
        for m in arr {
            let c = normalize_anthropic_content(m.get("content"));
            msg_len += c.text.len()
                + c.images.len() * 2800
                + c.tool_calls.iter().map(|t| t.input_json.len() + t.name.len()).sum::<usize>()
                + c.tool_results.iter().map(|t| t.text.len()).sum::<usize>()
                + c.thinking_blocks.iter().map(|t| t.text.len()).sum::<usize>();
        }
    }
    msg_len += parse_anthropic_tools(parsed.get("tools"))
        .iter()
        .map(|t| t.name.len() + t.description.len() + t.input_schema.to_string().len())
        .sum::<usize>();
    Json(json!({ "input_tokens": estimate_tokens_from_chars(sys_len + msg_len).max(1) })).into_response()
}

async fn anthropic_messages_handler(
    State(state): State<HttpSharedState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let start = Instant::now();
    let req_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    let s = state.settings.read().await.clone();
    if !check_auth(&headers, &s.api_key) {
        return anthropic_error(StatusCode::UNAUTHORIZED, "authentication_error", "Invalid API key.");
    }

    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return anthropic_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Invalid JSON body."),
    };

    let Some(msgs_arr) = parsed.get("messages").and_then(|v| v.as_array()) else {
        return anthropic_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Field 'messages' must be a non-empty array.");
    };
    if msgs_arr.is_empty() {
        return anthropic_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Field 'messages' must be a non-empty array.");
    }
    if last_user_message_is_empty(msgs_arr) {
        return anthropic_error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Empty turn: the last user message has no text, images or tool blocks. Send actual content instead of '.'.",
        );
    }

    let requested_model = parsed
        .get("model")
        .and_then(|v| v.as_str())
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());

    let system = extract_anthropic_system(parsed.get("system"));
    let messages: Vec<NormalizedMessage> = msgs_arr
        .iter()
        .map(|m| {
            let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user").to_string();
            let c = normalize_anthropic_content(m.get("content"));
            NormalizedMessage {
                role,
                text: c.text,
                images: c.images,
                thinking_blocks: c.thinking_blocks,
                tool_calls: c.tool_calls,
                tool_results: c.tool_results,
                cache_control: c.cache_control,
                cache_control_target: c.cache_control_target,
            }
        })
        .collect();

    let tools = parse_anthropic_tools(parsed.get("tools"));
    let tool_choice = parse_anthropic_tool_choice(parsed.get("tool_choice"));
    let max_tokens = parsed
        .get("max_tokens")
        .and_then(|v| v.as_u64())
        .map(|v| v.min(u32::MAX as u64) as u32);

    let prompt_preview = messages
        .last()
        .map(|m| m.text.chars().take(180).collect::<String>());

    let thinking_obj = parsed.get("thinking");
    let thinking_type = thinking_obj.and_then(|t| t.get("type")).and_then(|v| v.as_str());
    let thinking_disabled = thinking_type == Some("disabled");
    let thinking_budget = if thinking_type == Some("enabled") {
        thinking_obj.and_then(|t| t.get("budget_tokens")).and_then(|v| v.as_u64())
    } else {
        None
    };

    let output_effort = parsed
        .get("output_config")
        .and_then(|o| o.get("effort"))
        .and_then(|v| v.as_str());
    let requested_effort = normalize_effort_value(output_effort);

    let cwd_hdr = headers
        .get("x-devin-cwd")
        .or_else(|| headers.get("x-cwd"))
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let unified = UnifiedTurnRequest {
        model: requested_model.clone(),
        system,
        messages,
        requested_effort,
        thinking_disabled,
        thinking_budget,
        requested_speed: None,
        cwd: cwd_hdr,
        tools,
        tool_choice,
        max_tokens,
        system_cache_control: extract_anthropic_system_cache_control(parsed.get("system")),
        prompt_cache_key: None,
    };
    let est_in_chars = estimate_request_chars(&unified);
    let is_stream = parsed.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let path_str = uri.path().to_string();
    let model_label = requested_model.unwrap_or_else(|| s.default_model.clone());

    if !is_stream {
        match run_nonstreaming_turn(&state, unified).await {
            Ok(out) => {
                let res = out.turn;
                let bkey = out.backend_key;
                let blabel = out.backend_label;
                let bkind = out.backend_kind;
                let eff = out.effective_effort;
                let mut content = Vec::new();
                if !thinking_disabled && !res.thinking_text.is_empty() {
                    content.push(json!({
                        "type": "thinking",
                        "thinking": res.thinking_text,
                        "signature": res.thinking_signature.as_deref().unwrap_or(THINKING_SIGNATURE_PLACEHOLDER)
                    }));
                }
                if !res.assistant_text.is_empty() {
                    content.push(json!({ "type": "text", "text": res.assistant_text }));
                }
                for call in &res.tool_calls {
                    content.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": serde_json::from_str::<Value>(&call.input_json).unwrap_or(json!({})),
                    }));
                }

                let in_tok = if res.usage.input_tokens > 0 {
                    res.usage.input_tokens
                } else {
                    estimate_tokens_from_chars(est_in_chars)
                };
                let out_tok = if res.usage.output_tokens > 0 {
                    res.usage.output_tokens
                } else {
                    estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len())
                };
                let (cost_usd, eq_usd) = calculate_costs(&s, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);

                record_request_log(
                    &state,
                    RequestLogEntry {
                        id: 0,
                        created_at: Utc::now().to_rfc3339(),
                        request_id: req_id.clone(),
                        protocol: "anthropic".into(),
                        method: "POST".into(),
                        path: path_str,
                        model: model_label.clone(),
                        resolved_model: Some(res.model_id.clone()),
                        effort: eff.clone(),
                        backend_key: Some(bkey),
                        account_label: Some(blabel),
                        status: 200,
                        latency_ms: start.elapsed().as_millis() as u64,
                        input_tokens: in_tok,
                        output_tokens: out_tok,
                        cache_read_tokens: res.usage.cache_read_tokens,
                        thinking_tokens: res.usage.thinking_tokens,
                        usage_source: if res.usage.measured { "measured" } else { "estimated" }.into(),
                        cost_usd,
                        api_equivalent_usd: eq_usd,
                        acu: res.usage.acu,
                        error: None,
                        prompt_preview,
                        response_preview: Some(res.assistant_text.chars().take(180).collect()),
                    },
                );

                Json(json!({
                    "id": req_id,
                    "type": "message",
                    "role": "assistant",
                    "model": model_label,
                    "content": content,
                    "stop_reason": res.stop_reason,
                    "stop_sequence": null,
                    "usage": { "input_tokens": in_tok, "output_tokens": out_tok }
                }))
                .into_response()
            }
            Err(err) => {
                record_turn_error(
                    &state,
                    req_id,
                    "anthropic",
                    path_str,
                    model_label,
                    start.elapsed().as_millis() as u64,
                    est_in_chars,
                    prompt_preview,
                    &err,
                    &s,
                    &PartialUsage::default(),
                );
                anthropic_error(StatusCode::BAD_GATEWAY, "api_error", &err.message)
            }
        }
    } else {
        let (tx, mut rx) = mpsc::unbounded_channel::<StreamEvent>();
        let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Result<Event, Infallible>>();

        let send_ev = |tx: &mpsc::UnboundedSender<Result<Event, Infallible>>, name: &str, data: Value| {
            let _ = tx.send(Ok(Event::default().event(name).data(data.to_string())));
        };

        send_ev(
            &sse_tx,
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": req_id,
                    "type": "message",
                    "role": "assistant",
                    "model": model_label,
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": { "input_tokens": 0, "output_tokens": 0 }
                }
            }),
        );
        send_ev(&sse_tx, "ping", json!({ "type": "ping" }));

        let state_bg = state.clone();
        let req_id_bg = req_id.clone();
        let model_label_bg = model_label.clone();
        let path_bg = path_str.clone();
        let prompt_bg = prompt_preview.clone();
        let settings_bg = s.clone();

        tokio::spawn(async move {
            let cancel_token = crate::cancel::CancelToken::new();
            let router_fut = state_bg.router.run_turn(unified, Some(tx), Some(cancel_token.clone()));
            tokio::pin!(router_fut);

            let mut next_idx = 0usize;
            let mut active_type: Option<&'static str> = None;
            let mut active_idx = 0usize;
            let mut latest_in = 0u64;
            let mut latest_out = 0u64;
            let mut partial = PartialUsage::default();
            // The real signature of the upstream thinking block; consumed
            // when the block is closed, instead of it — a stub.
            let mut thinking_sig: Option<String> = None;
            let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(15));
            keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            keepalive.tick().await;

            let close_block = |sse_tx: &mpsc::UnboundedSender<Result<Event, Infallible>>,
                               active_type: &mut Option<&'static str>,
                               active_idx: usize,
                               thinking_sig: &mut Option<String>| {
                if let Some(kind) = *active_type {
                    if kind == "thinking" {
                        let sig = thinking_sig
                            .take()
                            .unwrap_or_else(|| THINKING_SIGNATURE_PLACEHOLDER.to_string());
                        let _ = sse_tx.send(Ok(Event::default().event("content_block_delta").data(
                            json!({
                                "type": "content_block_delta",
                                "index": active_idx,
                                "delta": { "type": "signature_delta", "signature": sig }
                            }).to_string()
                        )));
                    }
                    let _ = sse_tx.send(Ok(Event::default().event("content_block_stop").data(
                        json!({ "type": "content_block_stop", "index": active_idx }).to_string(),
                    )));
                    *active_type = None;
                }
            };

            let ensure_block = |kind: &'static str,
                                sse_tx: &mpsc::UnboundedSender<Result<Event, Infallible>>,
                                next_idx: &mut usize,
                                active_type: &mut Option<&'static str>,
                                active_idx: &mut usize,
                                thinking_sig: &mut Option<String>| {
                if *active_type == Some(kind) {
                    return;
                }
                close_block(sse_tx, active_type, *active_idx, thinking_sig);
                *active_idx = *next_idx;
                *next_idx += 1;
                *active_type = Some(kind);
                let cb = if kind == "thinking" {
                    json!({ "type": "thinking", "thinking": "" })
                } else {
                    json!({ "type": "text", "text": "" })
                };
                let _ = sse_tx.send(Ok(Event::default().event("content_block_start").data(
                    json!({
                        "type": "content_block_start",
                        "index": *active_idx,
                        "content_block": cb
                    })
                    .to_string(),
                )));
            };

            // A completed tool call goes out as a whole tool_use block:
            // start with id/name, one input_json_delta with the collected args,
            // stop. No progressive argument assembly — the upstream parser
            // gives the call already whole.
            let emit_tool_use = |sse_tx: &mpsc::UnboundedSender<Result<Event, Infallible>>,
                                 next_idx: &mut usize,
                                 active_type: &mut Option<&'static str>,
                                 active_idx: &mut usize,
                                 thinking_sig: &mut Option<String>,
                                 id: &str,
                                 name: &str,
                                 input_json: &str| {
                close_block(sse_tx, active_type, *active_idx, thinking_sig);
                let idx = *next_idx;
                *next_idx += 1;
                let args = if input_json.is_empty() { "{}" } else { input_json };
                let _ = sse_tx.send(Ok(Event::default().event("content_block_start").data(
                    json!({
                        "type": "content_block_start",
                        "index": idx,
                        "content_block": { "type": "tool_use", "id": id, "name": name }
                    })
                    .to_string(),
                )));
                let _ = sse_tx.send(Ok(Event::default().event("content_block_delta").data(
                    json!({
                        "type": "content_block_delta",
                        "index": idx,
                        "delta": { "type": "input_json_delta", "partial_json": args }
                    }).to_string()
                )));
                let _ = sse_tx.send(Ok(Event::default().event("content_block_stop").data(
                    json!({ "type": "content_block_stop", "index": idx }).to_string(),
                )));
            };

            let turn_result;
            let mut rx_open = true;
            let mut downstream_open = true;
            loop {
                tokio::select! {
                    biased;
                    _ = sse_tx.closed(), if downstream_open => {
                        downstream_open = false;
                        cancel_token.cancel();
                    }
                    res = &mut router_fut => {
                        turn_result = res;
                        break;
                    }
                    ev = rx.recv(), if rx_open => {
                        match ev {
                            Some(StreamEvent::Thinking(chunk)) if !thinking_disabled && !chunk.is_empty() => {
                                partial.note_streamed_text(chunk.len());
                                ensure_block("thinking", &sse_tx, &mut next_idx, &mut active_type, &mut active_idx, &mut thinking_sig);
                                let _ = sse_tx.send(Ok(Event::default().event("content_block_delta").data(
                                    json!({
                                        "type": "content_block_delta",
                                        "index": active_idx,
                                        "delta": { "type": "thinking_delta", "thinking": chunk }
                                    }).to_string()
                                )));
                            }
                            Some(StreamEvent::ThinkingSignature(sig)) if !thinking_disabled => {
                                thinking_sig = Some(sig);
                            }
                            Some(StreamEvent::Text(chunk)) if !chunk.is_empty() => {
                                partial.note_streamed_text(chunk.len());
                                ensure_block("text", &sse_tx, &mut next_idx, &mut active_type, &mut active_idx, &mut thinking_sig);
                                let _ = sse_tx.send(Ok(Event::default().event("content_block_delta").data(
                                    json!({
                                        "type": "content_block_delta",
                                        "index": active_idx,
                                        "delta": { "type": "text_delta", "text": chunk }
                                    }).to_string()
                                )));
                            }
                            Some(StreamEvent::ToolUse { id, name, input_json }) => {
                                partial.note_streamed_text(input_json.len());
                                emit_tool_use(&sse_tx, &mut next_idx, &mut active_type, &mut active_idx, &mut thinking_sig, &id, &name, &input_json);
                            }
                            Some(StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu }) => {
                                latest_in = input_tokens;
                                latest_out = output_tokens;
                                partial.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                            }
                            Some(_) => {}
                            None => { rx_open = false; }
                        }
                    }
                    _ = keepalive.tick(), if downstream_open => {
                        let _ = sse_tx.send(Ok(Event::default().event("ping").data(
                            json!({ "type": "ping" }).to_string(),
                        )));
                    }
                }
            }

            // Drain any remaining buffered events
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    StreamEvent::Thinking(chunk) if !thinking_disabled && !chunk.is_empty() => {
                        partial.note_streamed_text(chunk.len());
                        ensure_block("thinking", &sse_tx, &mut next_idx, &mut active_type, &mut active_idx, &mut thinking_sig);
                        let _ = sse_tx.send(Ok(Event::default().event("content_block_delta").data(
                            json!({
                                "type": "content_block_delta",
                                "index": active_idx,
                                "delta": { "type": "thinking_delta", "thinking": chunk }
                            }).to_string()
                        )));
                    }
                    StreamEvent::ThinkingSignature(sig) => {
                        if !thinking_disabled {
                            thinking_sig = Some(sig);
                        }
                    }
                    StreamEvent::Text(chunk) if !chunk.is_empty() => {
                        partial.note_streamed_text(chunk.len());
                        ensure_block("text", &sse_tx, &mut next_idx, &mut active_type, &mut active_idx, &mut thinking_sig);
                        let _ = sse_tx.send(Ok(Event::default().event("content_block_delta").data(
                            json!({
                                "type": "content_block_delta",
                                "index": active_idx,
                                "delta": { "type": "text_delta", "text": chunk }
                            }).to_string()
                        )));
                    }
                    StreamEvent::ToolUse { id, name, input_json } => {
                        partial.note_streamed_text(input_json.len());
                        emit_tool_use(&sse_tx, &mut next_idx, &mut active_type, &mut active_idx, &mut thinking_sig, &id, &name, &input_json);
                    }
                    StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu } => {
                        latest_in = input_tokens;
                        latest_out = output_tokens;
                        partial.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                    }
                    _ => {}
                }
            }

            match turn_result {
                Ok(out) => {
                    let res = out.turn;
                    let bkey = out.backend_key;
                    let blabel = out.backend_label;
                    let bkind = out.backend_kind;
                    let eff = out.effective_effort;
                    close_block(&sse_tx, &mut active_type, active_idx, &mut thinking_sig);

                    let in_tok = if res.usage.input_tokens > 0 {
                        res.usage.input_tokens
                    } else if latest_in > 0 {
                        latest_in
                    } else {
                        estimate_tokens_from_chars(est_in_chars)
                    };
                    let out_tok = if res.usage.output_tokens > 0 {
                        res.usage.output_tokens
                    } else if latest_out > 0 {
                        latest_out
                    } else {
                        estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len())
                    };
                    let (cost_usd, eq_usd) = calculate_costs(&settings_bg, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);

                    let _ = sse_tx.send(Ok(Event::default().event("message_delta").data(
                        json!({
                            "type": "message_delta",
                            "delta": { "stop_reason": res.stop_reason, "stop_sequence": null },
                            "usage": { "input_tokens": in_tok, "output_tokens": out_tok }
                        }).to_string()
                    )));
                    let _ = sse_tx.send(Ok(Event::default().event("message_stop").data(
                        json!({ "type": "message_stop" }).to_string()
                    )));

                    record_request_log(
                        &state_bg,
                        RequestLogEntry {
                            id: 0,
                            created_at: Utc::now().to_rfc3339(),
                            request_id: req_id_bg,
                            protocol: "anthropic".into(),
                            method: "POST".into(),
                            path: path_bg,
                            model: model_label_bg,
                            resolved_model: Some(res.model_id.clone()),
                            effort: eff.clone(),
                            backend_key: Some(bkey),
                            account_label: Some(blabel),
                            status: 200,
                            latency_ms: start.elapsed().as_millis() as u64,
                            input_tokens: in_tok,
                            output_tokens: out_tok,
                            cache_read_tokens: res.usage.cache_read_tokens,
                            thinking_tokens: res.usage.thinking_tokens,
                            usage_source: if res.usage.measured || latest_in > 0 { "measured" } else { "estimated" }.into(),
                            cost_usd,
                            api_equivalent_usd: eq_usd,
                            acu: res.usage.acu,
                            error: None,
                            prompt_preview: prompt_bg,
                            response_preview: Some(res.assistant_text.chars().take(180).collect()),
                        },
                    );
                }
                Err(err) => {
                    close_block(&sse_tx, &mut active_type, active_idx, &mut thinking_sig);
                    let _ = sse_tx.send(Ok(Event::default().event("error").data(
                        json!({ "type": "error", "error": { "type": "api_error", "message": err.message } }).to_string()
                    )));
                    record_turn_error(
                        &state_bg,
                        req_id_bg,
                        "anthropic",
                        path_bg,
                        model_label_bg,
                        start.elapsed().as_millis() as u64,
                        est_in_chars,
                        prompt_bg,
                        &err,
                        &settings_bg,
                        &partial,
                    );
                }
            }
        });

        let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(sse_rx);
        Sse::new(stream)
            .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
            .into_response()
    }
}

async fn openai_chat_handler(
    State(state): State<HttpSharedState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let start = Instant::now();
    let req_id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
    let s = state.settings.read().await.clone();
    if !check_auth(&headers, &s.api_key) {
        return openai_error(StatusCode::UNAUTHORIZED, "invalid_request_error", "Invalid API key.");
    }

    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return openai_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Invalid JSON body."),
    };
    let Some(msgs_arr) = parsed.get("messages").and_then(|v| v.as_array()) else {
        return openai_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Field 'messages' is required.");
    };
    if msgs_arr.is_empty() {
        return openai_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Field 'messages' is required.");
    }
    if last_user_message_is_empty(msgs_arr) {
        return openai_error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Empty turn: the last user message has no text, images or tool blocks. Send actual content instead of '.'.",
        );
    }

    let requested_model = parsed
        .get("model")
        .and_then(|v| v.as_str())
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());

    let mut sys_parts = Vec::new();
    let mut messages = Vec::new();
    for m in msgs_arr {
        let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("user");
        let (text, images) = normalize_openai_content(m.get("content"));
        if role == "system" || role == "developer" {
            if !text.is_empty() {
                sys_parts.push(text);
            }
        } else if role == "tool" {
            // The tool result — a separate message in OpenAI format;
            // normalized into a user message with tool_results, merging into one
            // happens during serialization to Anthropic format.
            messages.push(NormalizedMessage {
                role: "user".to_string(),
                text: String::new(),
                images,
                thinking_blocks: Vec::new(),
                tool_calls: Vec::new(),
                tool_results: vec![NormalizedToolResult {
                    tool_use_id: m
                        .get("tool_call_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    text,
                    is_error: false,
                }],
                cache_control: None,
                cache_control_target: None,
            });
        } else {
            let tool_calls = if role == "assistant" {
                m.get("tool_calls")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| {
                                let f = c.get("function")?;
                                Some(NormalizedToolCall {
                                    id: c.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                    name: f.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                    input_json: f
                                        .get("arguments")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("{}")
                                        .to_string(),
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            // the client's reasoning_content (non-standard, but widely used
            // DeepSeek/OpenRouter/vLLM field) — we proxy it into thinking blocks,
            // then the external backend will return it upstream as-is.
            let mut thinking_blocks = Vec::new();
            if role == "assistant" {
                let reasoning = m
                    .get("reasoning_content")
                    .or_else(|| m.get("reasoning"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !reasoning.trim().is_empty() {
                    thinking_blocks.push(NormalizedThinkingBlock {
                        text: reasoning.to_string(),
                        signature: THINKING_SIGNATURE_PLACEHOLDER.to_string(),
                    });
                }
            }
            let cache_control = m
                .get("cache_control")
                .cloned()
                .or_else(|| {
                    m.get("content").and_then(|c| c.as_array()).and_then(|arr| {
                        arr.iter()
                            .filter_map(|b| b.get("cache_control"))
                            .last()
                            .cloned()
                    })
                });
            // The OpenAI format doesn't set a block type for the marker: it's set on
            // the message itself. An empty target means «to the last block».
            messages.push(NormalizedMessage {
                role: if role == "assistant" { "assistant" } else { "user" }.to_string(),
                text,
                images,
                thinking_blocks,
                tool_calls,
                tool_results: Vec::new(),
                cache_control,
                cache_control_target: None,
            });
        }
    }
    let tools = parse_openai_tools(parsed.get("tools"));
    let tool_choice = parse_openai_tool_choice(parsed.get("tool_choice"));
    let max_tokens = parsed
        .get("max_tokens")
        .or_else(|| parsed.get("max_completion_tokens"))
        .and_then(|v| v.as_u64())
        .map(|v| v.min(u32::MAX as u64) as u32);
    let prompt_preview = messages.last().map(|m| m.text.chars().take(180).collect::<String>());
    let requested_effort = normalize_effort_value(
        parsed
            .get("reasoning_effort")
            .or_else(|| parsed.get("reasoning").and_then(|r| r.get("effort")))
            .and_then(|v| v.as_str()),
    );
    let unified = UnifiedTurnRequest {
        model: requested_model.clone(),
        system: sys_parts.join("\n\n"),
        messages,
        requested_effort,
        thinking_disabled: false,
        thinking_budget: None,
        requested_speed: None,
        cwd: None,
        tools,
        tool_choice,
        max_tokens,
        system_cache_control: None,
        prompt_cache_key: parsed
            .get("prompt_cache_key")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    };
    let est_in_chars = estimate_request_chars(&unified);
    let is_stream = parsed.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let path_str = uri.path().to_string();
    let model_label = requested_model.unwrap_or_else(|| s.default_model.clone());
    let created = Utc::now().timestamp();

    if !is_stream {
        match run_nonstreaming_turn(&state, unified).await {
            Ok(out) => {
                let res = out.turn;
                let bkey = out.backend_key;
                let blabel = out.backend_label;
                let bkind = out.backend_kind;
                let eff = out.effective_effort;
                let in_tok = if res.usage.input_tokens > 0 { res.usage.input_tokens } else { estimate_tokens_from_chars(est_in_chars) };
                let out_tok = if res.usage.output_tokens > 0 { res.usage.output_tokens } else { estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len()) };
                let (cost_usd, eq_usd) = calculate_costs(&s, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);

                record_request_log(
                    &state,
                    RequestLogEntry {
                        id: 0,
                        created_at: Utc::now().to_rfc3339(),
                        request_id: req_id.clone(),
                        protocol: "openai-chat".into(),
                        method: "POST".into(),
                        path: path_str,
                        model: model_label.clone(),
                        resolved_model: Some(res.model_id.clone()),
                        effort: eff.clone(),
                        backend_key: Some(bkey),
                        account_label: Some(blabel),
                        status: 200,
                        latency_ms: start.elapsed().as_millis() as u64,
                        input_tokens: in_tok,
                        output_tokens: out_tok,
                        cache_read_tokens: res.usage.cache_read_tokens,
                        thinking_tokens: res.usage.thinking_tokens,
                        usage_source: if res.usage.measured { "measured" } else { "estimated" }.into(),
                        cost_usd,
                        api_equivalent_usd: eq_usd,
                        acu: res.usage.acu,
                        error: None,
                        prompt_preview,
                        response_preview: Some(res.assistant_text.chars().take(180).collect()),
                    },
                );

                let mut msg_obj = json!({
                    "role": "assistant",
                    "content": res.assistant_text
                });
                if !res.thinking_text.is_empty() {
                    msg_obj["reasoning_content"] = json!(res.thinking_text);
                }
                if !res.tool_calls.is_empty() {
                    msg_obj["tool_calls"] = json!(res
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

                Json(json!({
                    "id": req_id,
                    "object": "chat.completion",
                    "created": created,
                    "model": model_label,
                    "choices": [{
                        "index": 0,
                        "message": msg_obj,
                        "finish_reason": openai_finish_reason(&res.stop_reason)
                    }],
                    "usage": {
                        "prompt_tokens": in_tok,
                        "completion_tokens": out_tok,
                        "total_tokens": in_tok + out_tok
                    }
                }))
                .into_response()
            }
            Err(err) => {
                record_turn_error(
                    &state,
                    req_id,
                    "openai-chat",
                    path_str,
                    model_label,
                    start.elapsed().as_millis() as u64,
                    est_in_chars,
                    prompt_preview,
                    &err,
                    &s,
                    &PartialUsage::default(),
                );
                openai_error(StatusCode::BAD_GATEWAY, "server_error", &err.message)
            }
        }
    } else {
        let (tx, mut rx) = mpsc::unbounded_channel::<StreamEvent>();
        let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Result<Event, Infallible>>();

        let state_bg = state.clone();
        let req_id_bg = req_id.clone();
        let model_label_bg = model_label.clone();
        let path_bg = path_str.clone();
        let prompt_bg = prompt_preview.clone();
        let settings_bg = s.clone();

        tokio::spawn(async move {
            let cancel_token = crate::cancel::CancelToken::new();
            let router_fut = state_bg.router.run_turn(unified, Some(tx), Some(cancel_token.clone()));
            tokio::pin!(router_fut);
            let mut latest_in = 0u64;
            let mut latest_out = 0u64;
            let mut partial = PartialUsage::default();
            let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(15));
            keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            keepalive.tick().await;
            let mut rx_open = true;
            let mut downstream_open = true;
            let mut tool_idx = 0usize;
            let turn_result;

            let _ = sse_tx.send(Ok(Event::default().data(
                json!({
                    "id": req_id_bg,
                    "object": "chat.completion.chunk",
                    "created": created,
                    "model": model_label_bg,
                    "choices": [{ "index": 0, "delta": { "role": "assistant" }, "finish_reason": null }]
                }).to_string()
            )));

            loop {
                tokio::select! {
                    biased;
                    _ = sse_tx.closed(), if downstream_open => {
                        downstream_open = false;
                        cancel_token.cancel();
                    }
                    res = &mut router_fut => {
                        turn_result = res;
                        break;
                    }
                    ev = rx.recv(), if rx_open => {
                        match ev {
                            Some(StreamEvent::Thinking(chunk)) if !chunk.is_empty() => {
                                partial.note_streamed_text(chunk.len());
                                let _ = sse_tx.send(Ok(Event::default().data(
                                    json!({
                                        "id": req_id_bg,
                                        "object": "chat.completion.chunk",
                                        "created": created,
                                        "model": model_label_bg,
                                        "choices": [{ "index": 0, "delta": { "reasoning_content": chunk }, "finish_reason": null }]
                                    }).to_string()
                                )));
                            }
                            Some(StreamEvent::Text(chunk)) if !chunk.is_empty() => {
                                partial.note_streamed_text(chunk.len());
                                let _ = sse_tx.send(Ok(Event::default().data(
                                    json!({
                                        "id": req_id_bg,
                                        "object": "chat.completion.chunk",
                                        "created": created,
                                        "model": model_label_bg,
                                        "choices": [{ "index": 0, "delta": { "content": chunk }, "finish_reason": null }]
                                    }).to_string()
                                )));
                            }
                            Some(StreamEvent::ToolUse { id, name, input_json }) => {
                                partial.note_streamed_text(input_json.len());
                                let idx = tool_idx;
                                tool_idx += 1;
                                let _ = sse_tx.send(Ok(Event::default().data(
                                    json!({
                                        "id": req_id_bg,
                                        "object": "chat.completion.chunk",
                                        "created": created,
                                        "model": model_label_bg,
                                        "choices": [{
                                            "index": 0,
                                            "delta": {
                                                "tool_calls": [{
                                                    "index": idx,
                                                    "id": id,
                                                    "type": "function",
                                                    "function": {
                                                        "name": name,
                                                        "arguments": if input_json.is_empty() { "{}" } else { input_json.as_str() }
                                                    }
                                                }]
                                            },
                                            "finish_reason": null
                                        }]
                                    }).to_string()
                                )));
                            }
                            Some(StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu }) => {
                                latest_in = input_tokens;
                                latest_out = output_tokens;
                                partial.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                            }
                            Some(_) => {}
                            None => { rx_open = false; }
                        }
                    }
                    _ = keepalive.tick(), if downstream_open => {
                        let _ = sse_tx.send(Ok(Event::default().comment("keepalive")));
                    }
                }
            }

            while let Ok(ev) = rx.try_recv() {
                match ev {
                    StreamEvent::Text(chunk) => {
                        partial.note_streamed_text(chunk.len());
                        if !chunk.is_empty() {
                            let _ = sse_tx.send(Ok(Event::default().data(
                                json!({
                                    "id": req_id_bg,
                                    "object": "chat.completion.chunk",
                                    "created": created,
                                    "model": model_label_bg,
                                    "choices": [{ "index": 0, "delta": { "content": chunk }, "finish_reason": null }]
                                }).to_string()
                            )));
                        }
                    }
                    StreamEvent::Thinking(chunk) => partial.note_streamed_text(chunk.len()),
                    StreamEvent::ToolUse { id, name, input_json } => {
                        partial.note_streamed_text(input_json.len());
                        let idx = tool_idx;
                        tool_idx += 1;
                        let _ = sse_tx.send(Ok(Event::default().data(
                            json!({
                                "id": req_id_bg,
                                "object": "chat.completion.chunk",
                                "created": created,
                                "model": model_label_bg,
                                "choices": [{
                                    "index": 0,
                                    "delta": {
                                        "tool_calls": [{
                                            "index": idx,
                                            "id": id,
                                            "type": "function",
                                            "function": {
                                                "name": name,
                                                "arguments": if input_json.is_empty() { "{}" } else { input_json.as_str() }
                                            }
                                        }]
                                    },
                                    "finish_reason": null
                                }]
                            }).to_string()
                        )));
                    }
                    StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu } => {
                        latest_in = input_tokens;
                        latest_out = output_tokens;
                        partial.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                    }
                    _ => {}
                }
            }

            match turn_result {
                Ok(out) => {
                    let res = out.turn;
                    let bkey = out.backend_key;
                    let blabel = out.backend_label;
                    let bkind = out.backend_kind;
                        let eff = out.effective_effort;
                    let in_tok = if res.usage.input_tokens > 0 { res.usage.input_tokens } else if latest_in > 0 { latest_in } else { estimate_tokens_from_chars(est_in_chars) };
                    let out_tok = if res.usage.output_tokens > 0 { res.usage.output_tokens } else if latest_out > 0 { latest_out } else { estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len()) };
                    let (cost_usd, eq_usd) = calculate_costs(&settings_bg, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);

                    let _ = sse_tx.send(Ok(Event::default().data(
                        json!({
                            "id": req_id_bg,
                            "object": "chat.completion.chunk",
                            "created": created,
                            "model": model_label_bg,
                            "choices": [{ "index": 0, "delta": {}, "finish_reason": openai_finish_reason(&res.stop_reason) }],
                            "usage": { "prompt_tokens": in_tok, "completion_tokens": out_tok, "total_tokens": in_tok + out_tok }
                        }).to_string()
                    )));
                    let _ = sse_tx.send(Ok(Event::default().data("[DONE]")));

                    record_request_log(
                        &state_bg,
                        RequestLogEntry {
                            id: 0,
                            created_at: Utc::now().to_rfc3339(),
                            request_id: req_id_bg,
                            protocol: "openai-chat".into(),
                            method: "POST".into(),
                            path: path_bg,
                            model: model_label_bg,
                            resolved_model: Some(res.model_id.clone()),
                            effort: eff.clone(),
                            backend_key: Some(bkey),
                            account_label: Some(blabel),
                            status: 200,
                            latency_ms: start.elapsed().as_millis() as u64,
                            input_tokens: in_tok,
                            output_tokens: out_tok,
                            cache_read_tokens: res.usage.cache_read_tokens,
                            thinking_tokens: res.usage.thinking_tokens,
                            usage_source: if res.usage.measured || latest_in > 0 { "measured" } else { "estimated" }.into(),
                            cost_usd,
                            api_equivalent_usd: eq_usd,
                            acu: res.usage.acu,
                            error: None,
                            prompt_preview: prompt_bg,
                            response_preview: Some(res.assistant_text.chars().take(180).collect()),
                        },
                    );
                }
                Err(err) => {
                    let _ = sse_tx.send(Ok(Event::default().data(
                        json!({ "error": { "message": err.message, "type": "server_error" } }).to_string()
                    )));
                    let _ = sse_tx.send(Ok(Event::default().data("[DONE]")));
                    record_turn_error(
                        &state_bg,
                        req_id_bg,
                        "openai-chat",
                        path_bg,
                        model_label_bg,
                        start.elapsed().as_millis() as u64,
                        est_in_chars,
                        prompt_bg,
                        &err,
                        &settings_bg,
                        &partial,
                    );
                }
            }
        });

        let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(sse_rx);
        Sse::new(stream)
            .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
            .into_response()
    }
}

/// State machine for assembling the Responses SSE stream.
///
/// codex-core routes reasoning deltas positionally: they reach the UI only
/// when a reasoning output item is open (response.output_item.added with
/// type=reasoning), and the parser silently drops the deltas themselves lacking summary_index.
/// Thinking therefore can't just be dumped into the stream — it must be wrapped into
/// a separate reasoning item per the spec. Thinking that arrives after text has started
/// (interleaving in agent backends) we buffer: two items can't be held open at once,
/// so later thinking goes out as a separate
/// reasoning item after the message is closed.
struct ResponsesStreamAssembler {
    next_index: u32,
    rs_base: String,
    rs_seq: u32,
    rs_id: String,
    rs_index: u32,
    rs_open: bool,
    rs_summary_index: u32,
    rs_part_text: String,
    rs_parts: Vec<String>,
    rs_pending_break: bool,
    msg_id: String,
    msg_index: u32,
    msg_open: bool,
    msg_closed: bool,
    msg_text: String,
    saw_tool_call: bool,
    late_rs_text: String,
    done_items: Vec<(u32, Value)>,
}

impl ResponsesStreamAssembler {
    fn new(msg_id: String, resp_id: &str) -> Self {
        Self {
            next_index: 0,
            rs_base: resp_id.replacen("resp_", "rs_", 1),
            rs_seq: 0,
            rs_id: String::new(),
            rs_index: 0,
            rs_open: false,
            rs_summary_index: 0,
            rs_part_text: String::new(),
            rs_parts: Vec::new(),
            rs_pending_break: false,
            msg_id,
            msg_index: 0,
            msg_open: false,
            msg_closed: false,
            msg_text: String::new(),
            saw_tool_call: false,
            late_rs_text: String::new(),
            done_items: Vec::new(),
        }
    }

    fn open_reasoning(&mut self, emit: &dyn Fn(&str, Value)) {
        self.rs_seq += 1;
        self.rs_id = format!("{}_{}", self.rs_base, self.rs_seq);
        self.rs_index = self.next_index;
        self.next_index += 1;
        self.rs_open = true;
        self.rs_summary_index = 0;
        self.rs_part_text.clear();
        self.rs_parts.clear();
        emit("response.output_item.added", json!({
            "type": "response.output_item.added",
            "output_index": self.rs_index,
            "item": { "id": self.rs_id, "type": "reasoning", "summary": [] }
        }));
        emit("response.reasoning_summary_part.added", json!({
            "type": "response.reasoning_summary_part.added",
            "item_id": self.rs_id,
            "output_index": self.rs_index,
            "summary_index": 0,
            "part": { "type": "summary_text", "text": "" }
        }));
    }

    /// Closes the current summary part and opens the next one inside the same
    /// reasoning item. Backends split thinking into sections (statuses, steps,
    /// tools) — in real OpenAI models each such section goes
    /// separate part, and the client renders them as separate blocks.
    fn advance_reasoning_part(&mut self, emit: &dyn Fn(&str, Value)) {
        self.close_current_part(emit);
        self.rs_summary_index += 1;
        emit("response.reasoning_summary_part.added", json!({
            "type": "response.reasoning_summary_part.added",
            "item_id": self.rs_id,
            "output_index": self.rs_index,
            "summary_index": self.rs_summary_index,
            "part": { "type": "summary_text", "text": "" }
        }));
    }

    fn close_current_part(&mut self, emit: &dyn Fn(&str, Value)) {
        let text = std::mem::take(&mut self.rs_part_text);
        emit("response.reasoning_summary_text.done", json!({
            "type": "response.reasoning_summary_text.done",
            "item_id": self.rs_id,
            "output_index": self.rs_index,
            "summary_index": self.rs_summary_index,
            "text": text
        }));
        emit("response.reasoning_summary_part.done", json!({
            "type": "response.reasoning_summary_part.done",
            "item_id": self.rs_id,
            "output_index": self.rs_index,
            "summary_index": self.rs_summary_index,
            "part": { "type": "summary_text", "text": text }
        }));
        self.rs_parts.push(text);
    }

    fn close_reasoning(&mut self, emit: &dyn Fn(&str, Value)) {
        if !self.rs_open {
            return;
        }
        self.rs_open = false;
        self.close_current_part(emit);
        let summary: Vec<Value> = self
            .rs_parts
            .iter()
            .map(|text| json!({ "type": "summary_text", "text": text }))
            .collect();
        let item = json!({
            "id": self.rs_id,
            "type": "reasoning",
            "summary": summary
        });
        emit("response.output_item.done", json!({
            "type": "response.output_item.done",
            "output_index": self.rs_index,
            "item": item
        }));
        self.done_items.push((self.rs_index, item));
    }

    fn open_message(&mut self, emit: &dyn Fn(&str, Value)) {
        if self.msg_open || self.msg_closed {
            return;
        }
        self.msg_index = self.next_index;
        self.next_index += 1;
        self.msg_open = true;
        emit("response.output_item.added", json!({
            "type": "response.output_item.added",
            "output_index": self.msg_index,
            "item": { "id": self.msg_id, "type": "message", "status": "in_progress", "role": "assistant", "content": [] }
        }));
        emit("response.content_part.added", json!({
            "type": "response.content_part.added",
            "item_id": self.msg_id,
            "output_index": self.msg_index,
            "content_index": 0,
            "part": { "type": "output_text", "text": "", "annotations": [] }
        }));
    }

    fn close_message(&mut self, full_text: &str, emit: &dyn Fn(&str, Value)) {
        if !self.msg_open {
            return;
        }
        self.msg_open = false;
        self.msg_closed = true;
        emit("response.output_text.done", json!({
            "type": "response.output_text.done",
            "item_id": self.msg_id,
            "output_index": self.msg_index,
            "content_index": 0,
            "text": full_text
        }));
        emit("response.content_part.done", json!({
            "type": "response.content_part.done",
            "item_id": self.msg_id,
            "output_index": self.msg_index,
            "content_index": 0,
            "part": { "type": "output_text", "text": full_text, "annotations": [] }
        }));
        let item = json!({
            "id": self.msg_id,
            "type": "message",
            "status": "completed",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": full_text, "annotations": [] }]
        });
        emit("response.output_item.done", json!({
            "type": "response.output_item.done",
            "output_index": self.msg_index,
            "item": item
        }));
        self.done_items.push((self.msg_index, item));
    }

    fn on_thinking(&mut self, chunk: &str, emit: &dyn Fn(&str, Value)) {
        if chunk.is_empty() {
            return;
        }
        if self.msg_open || self.msg_closed {
            self.late_rs_text.push_str(chunk);
            return;
        }
        if !self.rs_open {
            self.open_reasoning(emit);
        }
        self.push_reasoning_text(chunk, emit);
    }

    /// Puts the text into an open reasoning item, splitting it into summary-parts
    /// at paragraph boundaries (\n\n): thinking producers (comments
    /// from codex, Devin status thoughts, tool lines) emit an empty
    /// line exactly at semantic seams, so each section travels
    /// in a separate part — like real OpenAI reasoning summaries.
    fn push_reasoning_text(&mut self, text: &str, emit: &dyn Fn(&str, Value)) {
        let mut rest = text;
        loop {
            match rest.find("\n\n") {
                Some(pos) => {
                    let (segment, tail) = rest.split_at(pos);
                    self.emit_reasoning_segment(segment, emit);
                    // collapse a run of empty lines into one part boundary
                    let mut t = &tail[2..];
                    while let Some(stripped) = t.strip_prefix('\n') {
                        t = stripped;
                    }
                    if t.is_empty() {
                        // Boundary at the very end of the chunk: apply it now
                        // to nothing, but it can't be lost — the next text
                        // must start a new part, otherwise sections will glue together.
                        if !self.rs_part_text.trim().is_empty() {
                            self.rs_pending_break = true;
                        }
                        return;
                    }
                    if !self.rs_part_text.trim().is_empty() {
                        self.advance_reasoning_part(emit);
                    }
                    rest = t;
                }
                None => {
                    self.emit_reasoning_segment(rest, emit);
                    return;
                }
            }
        }
    }

    fn emit_reasoning_segment(&mut self, segment: &str, emit: &dyn Fn(&str, Value)) {
        if segment.is_empty() {
            return;
        }
        if self.rs_pending_break {
            self.rs_pending_break = false;
            if !segment.trim().is_empty() && !self.rs_part_text.trim().is_empty() {
                self.advance_reasoning_part(emit);
            }
        }
        self.rs_part_text.push_str(segment);
        emit("response.reasoning_summary_text.delta", json!({
            "type": "response.reasoning_summary_text.delta",
            "item_id": self.rs_id,
            "output_index": self.rs_index,
            "summary_index": self.rs_summary_index,
            "delta": segment
        }));
    }

    fn on_text(&mut self, chunk: &str, emit: &dyn Fn(&str, Value)) {
        if chunk.is_empty() {
            return;
        }
        if self.rs_open {
            self.close_reasoning(emit);
        }
        if self.msg_closed {
            // A tool round closed the previous message item. Text after it is
            // a new assistant message: deltas into the closed item made Codex
            // append it to the same message with no separator.
            self.msg_closed = false;
            self.msg_text.clear();
            self.msg_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        }
        if !self.msg_open {
            self.open_message(emit);
        }
        if self.msg_open {
            self.msg_text.push_str(chunk);
        }
        emit("response.output_text.delta", json!({
            "type": "response.output_text.delta",
            "item_id": self.msg_id,
            "output_index": self.msg_index,
            "content_index": 0,
            "delta": chunk
        }));
    }

    /// function_call — a standalone output item per the Responses API spec.
    /// Upstream parser returns the call whole, so arguments travel as a single
    /// delta. Open reasoning/message items are closed before it: two items
    /// can't be open at the same time.
    fn on_tool_use(&mut self, id: &str, name: &str, input_json: &str, emit: &dyn Fn(&str, Value)) {
        self.saw_tool_call = true;
        if self.rs_open {
            self.close_reasoning(emit);
        }
        if self.msg_open {
            let text = self.msg_text.clone();
            self.close_message(&text, emit);
        }
        let idx = self.next_index;
        self.next_index += 1;
        let item_id = format!("fc_{}", uuid::Uuid::new_v4().simple());
        let args = if input_json.is_empty() { "{}" } else { input_json };
        emit("response.output_item.added", json!({
            "type": "response.output_item.added",
            "output_index": idx,
            "item": {
                "id": item_id,
                "type": "function_call",
                "status": "in_progress",
                "call_id": id,
                "name": name,
                "arguments": ""
            }
        }));
        emit("response.function_call_arguments.delta", json!({
            "type": "response.function_call_arguments.delta",
            "item_id": item_id,
            "output_index": idx,
            "delta": args
        }));
        emit("response.function_call_arguments.done", json!({
            "type": "response.function_call_arguments.done",
            "item_id": item_id,
            "output_index": idx,
            "arguments": args
        }));
        let item = json!({
            "id": item_id,
            "type": "function_call",
            "status": "completed",
            "call_id": id,
            "name": name,
            "arguments": args
        });
        emit("response.output_item.done", json!({
            "type": "response.output_item.done",
            "output_index": idx,
            "item": item
        }));
        self.done_items.push((idx, item));
    }

    /// Closes everything open at the end of the turn. Message item is guaranteedly
    /// exists — otherwise the client has nothing to build the answer from. Exception —
    /// purely tool answer: there message would be empty, while function_call
    /// item(s) are already present.
    fn finish(&mut self, assistant_text: &str, emit: &dyn Fn(&str, Value)) {
        if self.rs_open {
            self.close_reasoning(emit);
        }
        if !self.msg_open && !self.msg_closed && !(self.saw_tool_call && assistant_text.is_empty()) {
            self.open_message(emit);
        }
        if self.msg_open {
            let text = if self.msg_text.is_empty() {
                assistant_text.to_string()
            } else {
                self.msg_text.clone()
            };
            self.close_message(&text, emit);
        }
    }

    /// Extended thinking goes as a separate reasoning item after the message:
    /// events follow one after another, but it's a valid stream per the spec — the client will show
    /// the trailing reasoning section, and content won't be lost.
    fn flush_late_reasoning(&mut self, emit: &dyn Fn(&str, Value)) {
        if self.late_rs_text.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.late_rs_text);
        self.open_reasoning(emit);
        self.push_reasoning_text(&text, emit);
        self.close_reasoning(emit);
    }

    fn into_output_items(mut self) -> Vec<Value> {
        self.done_items.sort_by_key(|(idx, _)| *idx);
        self.done_items.into_iter().map(|(_, item)| item).collect()
    }
}

async fn openai_responses_handler(
    State(state): State<HttpSharedState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let start = Instant::now();
    let resp_id = format!("resp_{}", uuid::Uuid::new_v4().simple());
    let msg_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
    let s = state.settings.read().await.clone();
    if !check_auth(&headers, &s.api_key) {
        return openai_error(StatusCode::UNAUTHORIZED, "invalid_request_error", "Invalid API key.");
    }

    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return openai_error(StatusCode::BAD_REQUEST, "invalid_request_error", "Invalid JSON body."),
    };

    let requested_model = parsed
        .get("model")
        .and_then(|v| v.as_str())
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());

    let instructions = parsed
        .get("instructions")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let empty_msg = |role: &str| NormalizedMessage {
        role: role.into(),
        text: String::new(),
        images: Vec::new(),
        thinking_blocks: Vec::new(),
        tool_calls: Vec::new(),
        tool_results: Vec::new(),
        cache_control: None,
        cache_control_target: None,
    };
    let mut messages = Vec::new();
    if let Some(inp) = parsed.get("input") {
        if let Some(txt) = inp.as_str() {
            let mut m = empty_msg("user");
            m.text = txt.to_string();
            messages.push(m);
        } else if let Some(arr) = inp.as_array() {
            for item in arr {
                let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("message");
                if item_type == "message" || item.get("role").is_some() {
                    let role = item.get("role").and_then(|r| r.as_str()).unwrap_or("user");
                    let (text, images) = normalize_openai_content(item.get("content"));
                    if !text.is_empty() || !images.is_empty() {
                        let mut m = empty_msg(if role == "assistant" { "assistant" } else { "user" });
                        m.text = text;
                        m.images = images;
                        messages.push(m);
                    }
                } else if item_type == "function_call" {
                    // Tool call — a separate item in the Responses API. Merging consecutive
                    // calls into one assistant message happens
                    // during serialization into the Anthropic format.
                    let mut m = empty_msg("assistant");
                    m.tool_calls.push(NormalizedToolCall {
                        id: item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        name: item.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        input_json: item
                            .get("arguments")
                            .and_then(|v| v.as_str())
                            .unwrap_or("{}")
                            .to_string(),
                    });
                    messages.push(m);
                } else if item_type == "function_call_output" {
                    let out = item.get("output").and_then(|o| o.as_str()).unwrap_or("");
                    let mut m = empty_msg("user");
                    m.tool_results.push(NormalizedToolResult {
                        tool_use_id: item
                            .get("call_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        text: out.to_string(),
                        is_error: false,
                    });
                    messages.push(m);
                }
            }
        }
    }
    if messages.is_empty() {
        // An empty `input` (the client pressed Enter) is not replaced with «Continue.»:
        // it's the same empty turn as `.` in the Messages API, and it would waste
        // the full context.
        return openai_error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Empty turn: 'input' contains no text, images or tool blocks. Send actual content instead of '.'.",
        );
    }

    let tools = parse_openai_tools(parsed.get("tools"));
    let tool_choice = parse_openai_tool_choice(parsed.get("tool_choice"));
    let max_tokens = parsed
        .get("max_output_tokens")
        .and_then(|v| v.as_u64())
        .map(|v| v.min(u32::MAX as u64) as u32);

    let prompt_preview = messages.last().map(|m| m.text.chars().take(180).collect::<String>());
    let requested_effort = normalize_effort_value(
        parsed
            .get("reasoning")
            .and_then(|r| r.get("effort"))
            .and_then(|v| v.as_str()),
    );
    // Speed tier comes as a top-level field service_tier — that's how codex-core
    // serializes the speed choice in the Responses API. OpenAI cloud tiers
    // (auto/default/flex/priority) aren't speeds and are ignored.
    let requested_speed = parsed
        .get("service_tier")
        .or_else(|| parsed.get("serviceTier"))
        .and_then(|v| v.as_str())
        .and_then(|tier| match tier.to_ascii_lowercase().as_str() {
            "fast" => Some(SpeedMode::Fast),
            "ultrafast" => Some(SpeedMode::Ultrafast),
            _ => None,
        });
    let unified = UnifiedTurnRequest {
        model: requested_model.clone(),
        system: instructions,
        messages,
        requested_effort,
        thinking_disabled: false,
        thinking_budget: None,
        requested_speed,
        cwd: None,
        tools,
        tool_choice,
        max_tokens,
        system_cache_control: None,
        prompt_cache_key: parsed
            .get("prompt_cache_key")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    };
    let est_in_chars = estimate_request_chars(&unified);
    let is_stream = parsed.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
    let path_str = uri.path().to_string();
    let model_label = requested_model.unwrap_or_else(|| s.default_model.clone());
    let created_at = Utc::now().timestamp();

    if !is_stream {
        match run_nonstreaming_turn(&state, unified).await {
            Ok(out) => {
                let res = out.turn;
                let bkey = out.backend_key;
                let blabel = out.backend_label;
                let bkind = out.backend_kind;
                let eff = out.effective_effort;
                let in_tok = if res.usage.input_tokens > 0 { res.usage.input_tokens } else { estimate_tokens_from_chars(est_in_chars) };
                let out_tok = if res.usage.output_tokens > 0 { res.usage.output_tokens } else { estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len()) };
                let (cost_usd, eq_usd) = calculate_costs(&s, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);

                record_request_log(
                    &state,
                    RequestLogEntry {
                        id: 0,
                        created_at: Utc::now().to_rfc3339(),
                        request_id: resp_id.clone(),
                        protocol: "openai-responses".into(),
                        method: "POST".into(),
                        path: path_str,
                        model: model_label.clone(),
                        resolved_model: Some(res.model_id.clone()),
                        effort: eff.clone(),
                        backend_key: Some(bkey),
                        account_label: Some(blabel),
                        status: 200,
                        latency_ms: start.elapsed().as_millis() as u64,
                        input_tokens: in_tok,
                        output_tokens: out_tok,
                        cache_read_tokens: res.usage.cache_read_tokens,
                        thinking_tokens: res.usage.thinking_tokens,
                        usage_source: if res.usage.measured { "measured" } else { "estimated" }.into(),
                        cost_usd,
                        api_equivalent_usd: eq_usd,
                        acu: res.usage.acu,
                        error: None,
                        prompt_preview,
                        response_preview: Some(res.assistant_text.chars().take(180).collect()),
                    },
                );

                let mut output = Vec::new();
                if !res.thinking_text.is_empty() {
                    output.push(json!({
                        "id": resp_id.replacen("resp_", "rs_", 1),
                        "type": "reasoning",
                        "status": "completed",
                        "summary": [{ "type": "summary_text", "text": res.thinking_text }]
                    }));
                }
                output.push(json!({
                    "id": msg_id,
                    "type": "message",
                    "status": "completed",
                    "role": "assistant",
                    "content": [{
                        "type": "output_text",
                        "text": res.assistant_text.clone(),
                        "annotations": []
                    }]
                }));
                for call in &res.tool_calls {
                    output.push(json!({
                        "id": format!("fc_{}", uuid::Uuid::new_v4().simple()),
                        "type": "function_call",
                        "status": "completed",
                        "call_id": call.id,
                        "name": call.name,
                        "arguments": if call.input_json.is_empty() { "{}" } else { call.input_json.as_str() },
                    }));
                }

                Json(json!({
                    "id": resp_id,
                    "object": "response",
                    "created_at": created_at,
                    "status": "completed",
                    "model": model_label,
                    "output": output,
                    "output_text": res.assistant_text,
                    "usage": {
                        "input_tokens": in_tok,
                        "output_tokens": out_tok,
                        "total_tokens": in_tok + out_tok
                    }
                }))
                .into_response()
            }
            Err(err) => {
                record_turn_error(
                    &state,
                    resp_id,
                    "openai-responses",
                    path_str,
                    model_label,
                    start.elapsed().as_millis() as u64,
                    est_in_chars,
                    prompt_preview,
                    &err,
                    &s,
                    &PartialUsage::default(),
                );
                openai_error(StatusCode::BAD_GATEWAY, "server_error", &err.message)
            }
        }
    } else {
        let (tx, mut rx) = mpsc::unbounded_channel::<StreamEvent>();
        let (sse_tx, sse_rx) = mpsc::unbounded_channel::<Result<Event, Infallible>>();

        let state_bg = state.clone();
        let resp_id_bg = resp_id.clone();
        let msg_id_bg = msg_id.clone();
        let model_label_bg = model_label.clone();
        let path_bg = path_str.clone();
        let prompt_bg = prompt_preview.clone();
        let settings_bg = s.clone();

        tokio::spawn(async move {
            let emit = |ev_name: &str, data: Value| {
                let _ = sse_tx.send(Ok(Event::default().event(ev_name).data(data.to_string())));
            };

            emit("response.created", json!({
                "type": "response.created",
                "response": { "id": resp_id_bg, "object": "response", "created_at": created_at, "status": "in_progress", "model": model_label_bg, "output": [] }
            }));
            // Don't open the Message item in advance: if reasoning comes first,
            // the reasoning item must take output_index 0 before it.

            let mut asm = ResponsesStreamAssembler::new(msg_id_bg.clone(), &resp_id_bg);
            let cancel_token = crate::cancel::CancelToken::new();
            let router_fut = state_bg.router.run_turn(unified, Some(tx), Some(cancel_token.clone()));
            tokio::pin!(router_fut);
            let mut latest_in = 0u64;
            let mut latest_out = 0u64;
            let mut partial = PartialUsage::default();
            let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(15));
            keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            keepalive.tick().await;
            let mut rx_open = true;
            let mut downstream_open = true;
            let turn_result;

            loop {
                tokio::select! {
                    biased;
                    _ = sse_tx.closed(), if downstream_open => {
                        downstream_open = false;
                        cancel_token.cancel();
                    }
                    res = &mut router_fut => {
                        turn_result = res;
                        break;
                    }
                    ev = rx.recv(), if rx_open => {
                        match ev {
                            Some(StreamEvent::Thinking(chunk)) if !chunk.is_empty() => {
                                partial.note_streamed_text(chunk.len());
                                asm.on_thinking(&chunk, &emit);
                            }
                            Some(StreamEvent::Text(chunk)) if !chunk.is_empty() => {
                                partial.note_streamed_text(chunk.len());
                                asm.on_text(&chunk, &emit);
                            }
                            Some(StreamEvent::ToolUse { id, name, input_json }) => {
                                partial.note_streamed_text(input_json.len());
                                asm.on_tool_use(&id, &name, &input_json, &emit);
                            }
                            Some(StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu }) => {
                                latest_in = input_tokens;
                                latest_out = output_tokens;
                                partial.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                            }
                            Some(_) => {}
                            None => { rx_open = false; }
                        }
                    }
                    _ = keepalive.tick(), if downstream_open => {
                        let _ = sse_tx.send(Ok(Event::default().comment("keepalive")));
                    }
                }
            }

            while let Ok(ev) = rx.try_recv() {
                match ev {
                    StreamEvent::Text(chunk) => {
                        partial.note_streamed_text(chunk.len());
                        asm.on_text(&chunk, &emit);
                    }
                    StreamEvent::Thinking(chunk) => {
                        partial.note_streamed_text(chunk.len());
                        asm.on_thinking(&chunk, &emit);
                    }
                    StreamEvent::ToolUse { id, name, input_json } => {
                        partial.note_streamed_text(input_json.len());
                        asm.on_tool_use(&id, &name, &input_json, &emit);
                    }
                    StreamEvent::Usage { input_tokens, output_tokens, cache_read_tokens, acu } => {
                        latest_in = input_tokens;
                        latest_out = output_tokens;
                        partial.note_usage(input_tokens, output_tokens, cache_read_tokens, acu);
                    }
                    _ => {}
                }
            }

            match turn_result {
                Ok(out) => {
                    let res = out.turn;
                    let bkey = out.backend_key;
                    let blabel = out.backend_label;
                    let bkind = out.backend_kind;
                        let eff = out.effective_effort;
                    let in_tok = if res.usage.input_tokens > 0 { res.usage.input_tokens } else if latest_in > 0 { latest_in } else { estimate_tokens_from_chars(est_in_chars) };
                    let out_tok = if res.usage.output_tokens > 0 { res.usage.output_tokens } else if latest_out > 0 { latest_out } else { estimate_tokens_from_chars(res.assistant_text.len() + res.thinking_text.len()) };
                    let (cost_usd, eq_usd) = calculate_costs(&settings_bg, bkind, &res.model_id, in_tok, out_tok, res.usage.cache_read_tokens);

                    // Terminal per-item events are a Responses API requirement: Codex
                    // assembles the answer from them and waits for done events rather
                    // than for the final snapshot in response.completed.
                    asm.finish(&res.assistant_text, &emit);
                    asm.flush_late_reasoning(&emit);
                    let output_items = asm.into_output_items();
                    emit("response.completed", json!({
                        "type": "response.completed",
                        "response": {
                            "id": resp_id_bg,
                            "object": "response",
                            "created_at": created_at,
                            "status": "completed",
                            "model": model_label_bg,
                            "output": output_items,
                            "usage": { "input_tokens": in_tok, "output_tokens": out_tok, "total_tokens": in_tok + out_tok }
                        }
                    }));

                    record_request_log(
                        &state_bg,
                        RequestLogEntry {
                            id: 0,
                            created_at: Utc::now().to_rfc3339(),
                            request_id: resp_id_bg,
                            protocol: "openai-responses".into(),
                            method: "POST".into(),
                            path: path_bg,
                            model: model_label_bg,
                            resolved_model: Some(res.model_id.clone()),
                            effort: eff.clone(),
                            backend_key: Some(bkey),
                            account_label: Some(blabel),
                            status: 200,
                            latency_ms: start.elapsed().as_millis() as u64,
                            input_tokens: in_tok,
                            output_tokens: out_tok,
                            cache_read_tokens: res.usage.cache_read_tokens,
                            thinking_tokens: res.usage.thinking_tokens,
                            usage_source: if res.usage.measured || latest_in > 0 { "measured" } else { "estimated" }.into(),
                            cost_usd,
                            api_equivalent_usd: eq_usd,
                            acu: res.usage.acu,
                            error: None,
                            prompt_preview: prompt_bg,
                            response_preview: Some(res.assistant_text.chars().take(180).collect()),
                        },
                    );
                }
                Err(err) => {
                    emit("response.failed", json!({
                        "type": "response.failed",
                        "response": { "id": resp_id_bg, "status": "failed", "error": { "message": err.message } }
                    }));
                    record_turn_error(
                        &state_bg,
                        resp_id_bg,
                        "openai-responses",
                        path_bg,
                        model_label_bg,
                        start.elapsed().as_millis() as u64,
                        est_in_chars,
                        prompt_bg,
                        &err,
                        &settings_bg,
                        &partial,
                    );
                }
            }
        });

        let stream = tokio_stream::wrappers::UnboundedReceiverStream::new(sse_rx);
        Sse::new(stream)
            .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
            .into_response()
    }
}

pub fn build_http_router(state: HttpSharedState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_headers(Any)
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS]);

    Router::new()
        .route("/", get(health_handler))
        .route("/health", get(health_handler))
        .route("/v1/models", get(models_handler))
        .route("/models", get(models_handler))
        .route("/openai/v1/models", get(models_handler))
        .route("/v1/messages", post(anthropic_messages_handler))
        .route("/messages", post(anthropic_messages_handler))
        .route("/v1/messages/count_tokens", post(count_tokens_handler))
        .route("/messages/count_tokens", post(count_tokens_handler))
        .route("/v1/chat/completions", post(openai_chat_handler))
        .route("/chat/completions", post(openai_chat_handler))
        .route("/openai/v1/chat/completions", post(openai_chat_handler))
        .route("/v1/responses", post(openai_responses_handler))
        .route("/responses", post(openai_responses_handler))
        .route("/openai/v1/responses", post(openai_responses_handler))
        .route("/codex-catalog.json", get(codex_catalog_handler))
        .route("/v1/codex-catalog.json", get(codex_catalog_handler))
        .layer(DefaultBodyLimit::max(128 * 1024 * 1024))
        .layer(cors)
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp_client::LogFn;
    use crate::types::AppSettings;

    #[test]
    fn openai_tool_choice_accepts_both_shapes() {
        // Chat Completions nests the name; the Responses API puts it on the object.
        let nested = json!({ "type": "function", "function": { "name": "read_file" } });
        let flat = json!({ "type": "function", "name": "read_file" });
        for shape in [&nested, &flat] {
            match parse_openai_tool_choice(Some(shape)) {
                Some(NormalizedToolChoice::Tool(name)) => assert_eq!(name, "read_file"),
                _ => panic!("expected a named tool choice"),
            }
        }
        assert!(matches!(
            parse_openai_tool_choice(Some(&json!("required"))),
            Some(NormalizedToolChoice::Any)
        ));
    }

    #[test]
    fn empty_turn_is_detected_but_real_short_replies_pass() {
        // Claude Code sends `.` when Enter is pressed on an empty field: such a turn
        // drags the full context (~94k tokens for Devin) and should be cut off.
        for empty in ["", "   ", ".", "..", "…", " . "] {
            let msgs = json!([{ "role": "user", "content": empty }]);
            assert!(
                last_user_message_is_empty(msgs.as_array().unwrap()),
                "should count as empty: {empty:?}"
            );
        }
        // We leave meaningful short answers alone.
        for real in ["yes", "ok", "1", "hi", ".no"] {
            let msgs = json!([{ "role": "user", "content": real }]);
            assert!(
                !last_user_message_is_empty(msgs.as_array().unwrap()),
                "should not count as empty: {real:?}"
            );
        }
        // Attachments and tool blocks make a turn non-empty.
        let with_image = json!([{ "role": "user", "content": [
            { "type": "text", "text": "." },
            { "type": "image", "source": { "type": "base64", "data": "AAA" } }
        ]}]);
        assert!(!last_user_message_is_empty(with_image.as_array().unwrap()));
        let with_tool = json!([{ "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "t1", "content": "ok" }
        ]}]);
        assert!(!last_user_message_is_empty(with_tool.as_array().unwrap()));
        // It's the last user message that's checked, not the first.
        let history = json!([
            { "role": "user", "content": "normal request" },
            { "role": "assistant", "content": "response" },
            { "role": "user", "content": "." }
        ]);
        assert!(last_user_message_is_empty(history.as_array().unwrap()));
    }


    #[test]
    fn anthropic_content_captures_cache_control() {
        let content = json!([
            { "type": "text", "text": "block without marker" },
            { "type": "text", "text": "marked", "cache_control": { "type": "ephemeral" } }
        ]);
        let c = normalize_anthropic_content(Some(&content));
        assert_eq!(c.cache_control, Some(json!({"type": "ephemeral"})));
        assert_eq!(c.text, "block without marker\n\nmarked");

        // String content and content without markers — None.
        let plain = json!([{ "type": "text", "text": "just text" }]);
        assert_eq!(normalize_anthropic_content(Some(&plain)).cache_control, None);
        let s = json!("just a string");
        assert_eq!(normalize_anthropic_content(Some(&s)).cache_control, None);
    }

    #[test]
    fn anthropic_system_cache_control_extracted() {
        let sys = json!([
            { "type": "text", "text": "part 1" },
            { "type": "text", "text": "part 2", "cache_control": { "type": "ephemeral" } }
        ]);
        assert_eq!(
            extract_anthropic_system_cache_control(Some(&sys)),
            Some(json!({"type": "ephemeral"}))
        );
        // String system and system without a marker — None.
        let plain_str = json!("just a string");
        assert_eq!(extract_anthropic_system_cache_control(Some(&plain_str)), None);
        let plain_arr = json!([{ "type": "text", "text": "no marker" }]);
        assert_eq!(extract_anthropic_system_cache_control(Some(&plain_arr)), None);
    }

    #[test]
    fn anthropic_tools_capture_cache_control() {
        let tools = json!([
            { "name": "Read", "input_schema": {"type": "object"} },
            { "name": "Write", "input_schema": {"type": "object"}, "cache_control": {"type": "ephemeral"} }
        ]);
        let parsed = parse_anthropic_tools(Some(&tools));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].cache_control, None);
        assert_eq!(parsed[1].cache_control, Some(json!({"type": "ephemeral"})));
    }

    #[test]
    fn anthropic_content_parses_structured_tool_blocks() {
        let content = json!([
            { "type": "thinking", "thinking": "thought", "signature": "sig1" },
            { "type": "text", "text": "I'll take a look" },
            { "type": "tool_use", "id": "toolu_1", "name": "Read", "input": { "path": "a.rs" } }
        ]);
        let c = normalize_anthropic_content(Some(&content));
        assert_eq!(c.text, "I'll take a look");
        assert_eq!(c.tool_calls.len(), 1);
        assert_eq!(c.tool_calls[0].id, "toolu_1");
        assert_eq!(c.tool_calls[0].input_json, "{\"path\":\"a.rs\"}");
        assert_eq!(c.thinking_blocks.len(), 1);
        assert_eq!(c.thinking_blocks[0].signature, "sig1");

        let result_content = json!([
            { "type": "tool_result", "tool_use_id": "toolu_1", "content": "file text", "is_error": false }
        ]);
        let c = normalize_anthropic_content(Some(&result_content));
        assert_eq!(c.tool_results.len(), 1);
        assert_eq!(c.tool_results[0].tool_use_id, "toolu_1");
        assert_eq!(c.tool_results[0].text, "file text");
    }

    #[test]
    fn flattened_text_reconstructs_tool_markers_for_executors() {
        let mut m = NormalizedMessage {
            role: "assistant".into(),
            text: "watching".into(),
            ..Default::default()
        };
        m.tool_calls.push(NormalizedToolCall {
            id: "x".into(),
            name: "Bash".into(),
            input_json: "{\"cmd\":\"ls\"}".into(),
        });
        let flat = m.flattened_text();
        assert!(flat.contains("watching"));
        assert!(flat.contains("[Tool Call: Bash]"));
        assert!(flat.contains("{\"cmd\":\"ls\"}"));

        let mut u = NormalizedMessage { role: "user".into(), ..Default::default() };
        u.tool_results.push(NormalizedToolResult {
            tool_use_id: "x".into(),
            text: "out".into(),
            is_error: true,
        });
        let flat = u.flattened_text();
        assert!(flat.contains("[Tool Error]"));
        assert!(flat.contains("out"));
    }

    #[test]
    fn tool_choice_and_tools_parse_in_both_shapes() {
        let anth = parse_anthropic_tools(Some(&json!([
            { "name": "Read", "description": "d", "input_schema": { "type": "object" } }
        ])));
        assert_eq!(anth.len(), 1);
        assert_eq!(anth[0].name, "Read");

        let chat = parse_openai_tools(Some(&json!([
            { "type": "function", "function": { "name": "Bash", "parameters": { "type": "object" } } }
        ])));
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0].name, "Bash");

        let flat = parse_openai_tools(Some(&json!([
            { "type": "function", "name": "Exec", "parameters": { "type": "object" } }
        ])));
        assert_eq!(flat.len(), 1, "responses flat tool shape parses");
        assert_eq!(flat[0].name, "Exec");

        assert!(matches!(
            parse_anthropic_tool_choice(Some(&json!({ "type": "tool", "name": "Read" }))),
            Some(NormalizedToolChoice::Tool(n)) if n == "Read"
        ));
        assert!(matches!(
            parse_openai_tool_choice(Some(&json!("required"))),
            Some(NormalizedToolChoice::Any)
        ));
        assert!(matches!(
            parse_openai_tool_choice(Some(&json!({ "type": "function", "function": { "name": "X" } }))),
            Some(NormalizedToolChoice::Tool(n)) if n == "X"
        ));
    }

    fn collect_stream(f: impl FnOnce(&mut ResponsesStreamAssembler, &dyn Fn(&str, Value))) -> (Vec<(String, Value)>, Vec<Value>) {
        use std::sync::Mutex;
        let events: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
        let emit = |name: &str, data: Value| {
            events.lock().unwrap().push((name.to_string(), data));
        };
        let mut asm = ResponsesStreamAssembler::new("msg_test".into(), "resp_test");
        f(&mut asm, &emit);
        asm.finish("final text", &emit);
        asm.flush_late_reasoning(&emit);
        let items = asm.into_output_items();
        (events.into_inner().unwrap(), items)
    }

    #[test]
    fn assembler_thinking_first_emits_spec_reasoning_item() {
        let (events, items) = collect_stream(|asm, emit| {
            asm.on_thinking("thinking ", emit);
            asm.on_thinking("deeper", emit);
            asm.on_text("answer", emit);
        });
        let names: Vec<&str> = events.iter().map(|(n, _)| n.as_str()).collect();
        let rs_added = names.iter().position(|n| *n == "response.output_item.added").unwrap();
        assert_eq!(events[rs_added].1["item"]["type"], "reasoning");
        assert_eq!(events[rs_added].1["output_index"], 0);
        // the reasoning item requires a summary array — otherwise serde in codex-core won't parse it
        assert!(events[rs_added].1["item"]["summary"].is_array());
        // the thinking delta carries summary_index/item_id/output_index — without summary_index
        // codex-core silently drops the event, and thinking never reaches the UI
        let delta = events.iter().find(|(n, _)| n == "response.reasoning_summary_text.delta").unwrap();
        assert_eq!(delta.1["summary_index"], 0);
        assert!(delta.1["item_id"].is_string());
        assert!(delta.1["output_index"].is_number());
        // the message follows reasoning and gets the next index
        let msg_added = events.iter().enumerate()
            .filter(|(_, (n, _))| *n == "response.output_item.added")
            .nth(1).unwrap();
        assert_eq!(msg_added.1.1["item"]["type"], "message");
        assert_eq!(msg_added.1.1["output_index"], 1);
        // in the final output, reasoning precedes the message, and the summary is non-empty
        assert_eq!(items[0]["type"], "reasoning");
        assert_eq!(items[0]["summary"][0]["text"], "thinking deeper");
        assert_eq!(items[1]["type"], "message");
    }

    #[test]
    fn assembler_text_only_keeps_message_at_zero() {
        let (events, items) = collect_stream(|asm, emit| {
            asm.on_text("just the answer", emit);
        });
        assert!(events.iter().all(|(n, _)| !n.contains("reasoning")));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["type"], "message");
        let added = events.iter().find(|(n, _)| *n == "response.output_item.added").unwrap();
        assert_eq!(added.1["output_index"], 0);
    }

    #[test]
    fn assembler_late_thinking_becomes_trailing_reasoning_item() {
        let (events, items) = collect_stream(|asm, emit| {
            asm.on_text("text first", emit);
            asm.on_thinking("late thought", emit);
        });
        // late thinking doesn't enter the open message, but becomes a separate reasoning item after it
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["type"], "message");
        assert_eq!(items[1]["type"], "reasoning");
        assert_eq!(items[1]["summary"][0]["text"], "late thought");
        // both output_item.done present, index order is monotonic
        let done_indices: Vec<u64> = events.iter()
            .filter(|(n, _)| *n == "response.output_item.done")
            .map(|(_, v)| v["output_index"].as_u64().unwrap())
            .collect();
        assert_eq!(done_indices, vec![0, 1]);
    }

    #[test]
    fn assembler_text_after_tool_round_opens_a_new_message() {
        let (events, items) = collect_stream(|asm, emit| {
            asm.on_text("first status.", emit);
            asm.on_tool_use("call_1", "shell", "{}", emit);
            asm.on_text("second status.", emit);
        });
        let types: Vec<&str> = items.iter().map(|i| i["type"].as_str().unwrap()).collect();
        assert_eq!(types, vec!["message", "function_call", "message"]);
        assert_eq!(items[0]["content"][0]["text"], "first status.");
        assert_eq!(items[2]["content"][0]["text"], "second status.");
        // the resumed text must not reuse the closed message item, otherwise
        // Codex appends it to the same bubble with no separator
        let msg_ids: Vec<&str> = items
            .iter()
            .filter(|i| i["type"] == "message")
            .map(|i| i["id"].as_str().unwrap())
            .collect();
        assert_ne!(msg_ids[0], msg_ids[1]);
        let first_done = events
            .iter()
            .position(|(n, v)| n == "response.output_item.done" && v["item"]["type"] == "message")
            .unwrap();
        let text_after: Vec<&Value> = events[first_done..]
            .iter()
            .filter(|(n, _)| n == "response.output_text.delta")
            .map(|(_, v)| v)
            .collect();
        assert!(!text_after.is_empty());
        assert!(text_after.iter().all(|v| v["item_id"].as_str() == Some(msg_ids[1])));
    }

    #[test]
    fn assembler_empty_turn_still_emits_message_item() {
        let (_events, items) = collect_stream(|_asm, _emit| {});
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["type"], "message");
    }

    #[test]
    fn assembler_paragraph_boundaries_split_summary_parts() {
        let (events, items) = collect_stream(|asm, emit| {
            asm.on_thinking("first step", emit);
            asm.on_thinking("\n\nsecond step", emit);
            asm.on_text("answer", emit);
        });
        // each thinking section is a separate summary-part with a growing index,
        // like real OpenAI reasoning summary: the client renders them separately
        let indices: Vec<u64> = events.iter()
            .filter(|(n, _)| n == "response.reasoning_summary_text.delta")
            .map(|(_, v)| v["summary_index"].as_u64().unwrap())
            .collect();
        assert_eq!(indices, vec![0, 1], "section deltas must go into different parts: {indices:?}");
        assert_eq!(items[0]["type"], "reasoning");
        let parts: Vec<&str> = items[0]["summary"].as_array().unwrap()
            .iter().map(|p| p["text"].as_str().unwrap()).collect();
        assert_eq!(parts, vec!["first step", "second step"]);
    }

    #[test]
    fn assembler_trailing_boundary_applies_to_next_chunk() {
        let (_events, items) = collect_stream(|asm, emit| {
            // the tool line ends with an empty line — the boundary at the end
            // of a chunk must not be lost, the next status goes into a new part
            asm.on_thinking("\n\n[Codex tool] Run ls...\n\n", emit);
            asm.on_thinking("Looking at the screen", emit);
            asm.on_text("answer", emit);
        });
        let parts: Vec<&str> = items[0]["summary"].as_array().unwrap()
            .iter().map(|p| p["text"].as_str().unwrap()).collect();
        assert_eq!(parts, vec!["[Codex tool] Run ls...", "Looking at the screen"], "parts: {parts:?}");
        // leading boundary at the start of the stream does not spawn an empty first section
        assert!(!parts[0].is_empty());
    }

    #[test]
    fn assembler_collapsed_blank_runs_make_one_boundary() {
        let (_events, items) = collect_stream(|asm, emit| {
            asm.on_thinking("one\n\n\n\n\ntwo", emit);
            asm.on_text("response", emit);
        });
        let parts: Vec<&str> = items[0]["summary"].as_array().unwrap()
            .iter().map(|p| p["text"].as_str().unwrap()).collect();
        assert_eq!(parts, vec!["one", "two"]);
    }

    fn make_test_state(api_key: Option<String>) -> HttpSharedState {
        let dir = std::env::temp_dir().join(format!("ai-proxy-http-test-{}", uuid::Uuid::new_v4()));
        let db = Arc::new(AppDb::open(&dir.join("test.db")).unwrap());
        let mut s = AppSettings::default();
        s.api_key = api_key;
        s.enable_devin = false;
        s.enable_antigravity = false;
        s.enable_opencode = false;
        s.enable_grok = false;
        s.enable_codex = false;
        let settings = Arc::new(RwLock::new(s));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log);
        HttpSharedState {
            router,
            settings,
            db,
            on_request_log: None,
            force_openai: false,
        }
    }

    #[tokio::test]
    async fn http_health_models_auth_and_count_tokens() {
        let state = make_test_state(Some("secret-123".into()));
        let app = build_http_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

        let health = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health.status(), 200);
        let h_json: Value = health.json().await.unwrap();
        assert_eq!(h_json["ok"], true);

        let unauth = client.get(format!("{base}/v1/models")).send().await.unwrap();
        assert_eq!(unauth.status(), 401);

        let anth_models = client
            .get(format!("{base}/v1/models"))
            .header("x-api-key", "secret-123")
            .send()
            .await
            .unwrap();
        assert_eq!(anth_models.status(), 200);
        let am_json: Value = anth_models.json().await.unwrap();
        assert_eq!(am_json["has_more"], false);

        let oai_models = client
            .get(format!("{base}/openai/v1/models"))
            .header("Authorization", "Bearer secret-123")
            .send()
            .await
            .unwrap();
        assert_eq!(oai_models.status(), 200);
        let om_json: Value = oai_models.json().await.unwrap();
        assert_eq!(om_json["object"], "list");

        let count_res = client
            .post(format!("{base}/v1/messages/count_tokens"))
            .header("x-api-key", "secret-123")
            .json(&json!({ "messages": [{ "role": "user", "content": "Hello world from Rust proxy!" }] }))
            .send()
            .await
            .unwrap();
        assert_eq!(count_res.status(), 200);
        let c_json: Value = count_res.json().await.unwrap();
        assert!(c_json["input_tokens"].as_u64().unwrap() >= 1);

        server.abort();
    }

    struct HangingUpstream {
        addr: std::net::SocketAddr,
        disconnects: mpsc::UnboundedReceiver<()>,
        task: tokio::task::JoinHandle<()>,
    }

    async fn start_hanging_upstream(continuous: bool) -> HangingUpstream {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (disconnect_tx, disconnects) = mpsc::unbounded_channel::<()>();

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let disconnect_tx = disconnect_tx.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        match socket.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                if let Some(pos) = buf
                                    .windows(4)
                                    .position(|w| w == b"\r\n\r\n")
                                    .map(|p| p + 4)
                                {
                                    break pos;
                                }
                                if buf.len() > 64 * 1024 {
                                    return;
                                }
                            }
                        }
                    };

                    let header = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let path = header
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("");

                    if path.ends_with("/models") {
                        let body = r#"{"object":"list","data":[{"id":"slow-model","object":"model","created":0,"owned_by":"test"}]}"#;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }

                    if !path.ends_with("/chat/completions") {
                        let body = "not found";
                        let response = format!(
                            "HTTP/1.1 404 Not Found\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }

                    let content_len = header
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            if name.eq_ignore_ascii_case("content-length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + content_len {
                        match socket.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        }
                    }

                    let sse = concat!(
                        "data: {\"id\":\"up\",\"object\":\"chat.completion.chunk\",\"created\":0,",
                        "\"model\":\"slow-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n"
                    );
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n";
                    if socket.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let first_chunk = format!("{:X}\r\n{}\r\n", sse.len(), sse);
                    if socket.write_all(first_chunk.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = socket.flush().await;

                    if continuous {
                        let mut seq = 0u64;
                        loop {
                            seq += 1;
                            let event = format!(
                                "data: {{\"id\":\"up\",\"object\":\"chat.completion.chunk\",\"created\":0,\"model\":\"slow-model\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\".{seq}\"}},\"finish_reason\":null}}]}}\n\n"
                            );
                            let chunk = format!("{:X}\r\n{}\r\n", event.len(), event);
                            if socket.write_all(chunk.as_bytes()).await.is_err() {
                                let _ = disconnect_tx.send(());
                                return;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                        }
                    }

                    loop {
                        match socket.read(&mut tmp).await {
                            Ok(0) | Err(_) => {
                                let _ = disconnect_tx.send(());
                                return;
                            }
                            Ok(_) => {}
                        }
                    }
                });
            }
        });

        HangingUpstream {
            addr,
            disconnects,
            task,
        }
    }

    /// External mock upstream that completes the response: content, finish and usage.
    /// Needed to check terminal events of a successful stream — a hanging-
    /// upstream never reaches response.completed.
    async fn start_completing_upstream() -> std::net::SocketAddr {
        use axum::{routing::{get, post}, Json as AxumJson, Router as AxumRouter};

        async fn models() -> AxumJson<Value> {
            AxumJson(json!({
                "data": [
                    { "id": "done-model", "context_length": 128000 }
                ]
            }))
        }

        async fn completions() -> impl axum::response::IntoResponse {
            let events = [
                json!({"choices":[{"delta":{"content":"He"}}]}),
                json!({"choices":[{"delta":{"content":"llo"},"finish_reason":"stop"}]}),
                json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":4}}),
            ];
            let mut body = String::new();
            for e in events {
                body.push_str(&format!("data: {}\n\n", e));
            }
            body.push_str("data: [DONE]\n\n");
            (
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                body,
            )
        }

        let app = AxumRouter::new()
            .route("/v1/models", get(models))
            .route("/v1/chat/completions", post(completions));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    async fn start_proxy_with_completing_upstream() -> (std::net::SocketAddr, String, tokio::task::JoinHandle<()>) {
        let upstream_addr = start_completing_upstream().await;

        let s = AppSettings {
            api_key: Some("secret-123".into()),
            enable_devin: false,
            enable_antigravity: false,
            enable_opencode: false,
            enable_grok: false,
            enable_codex: false,
            enable_copilot: false,
            enable_cursor: false,
            enable_cline: false,
            enable_mistral: false,
            enable_kimi: false,
            enable_hermes: false,
            external_providers: vec![crate::types::ExternalProviderConfig {
                id: "test".into(),
                display_name: "Test upstream".into(),
                base_url: format!("http://{upstream_addr}"),
                api_key: None,
                enabled: true,
                api_format: crate::types::ExternalApiFormat::Openai,
                manual_models: Vec::new(),
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: Default::default(),
                max_output_tokens: None,
                conversation_memory: false,
                free_only: false,
            }],
            ..Default::default()
        };

        let settings = Arc::new(RwLock::new(s));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log);
        router.rebuild_backends().await;
        let models = router.warm_up(true).await;
        assert!(!models.is_empty(), "test upstream did not expose models");
        let model = models[0].gateway_id.clone();

        let dir = std::env::temp_dir().join(format!("ai-proxy-http-test-{}", uuid::Uuid::new_v4()));
        let db = Arc::new(AppDb::open(&dir.join("test.db")).unwrap());
        let state = HttpSharedState {
            router,
            settings,
            db,
            on_request_log: None,
            force_openai: false,
        };
        let app = build_http_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (addr, model, server)
    }

    #[tokio::test]
    async fn responses_streaming_emits_terminal_done_events_before_completed() {
        let (addr, model, server) = start_proxy_with_completing_upstream().await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/v1/responses"))
            .header("Authorization", "Bearer secret-123")
            .json(&json!({
                "model": model,
                "input": "hi",
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let body = tokio::time::timeout(std::time::Duration::from_secs(10), resp.text())
            .await
            .expect("stream did not finish")
            .unwrap();

        // Codex assembles the response from done-events, so they must be sent in
        // the stream strictly before response.completed and in spec order.
        let pos_text_done = body.find("response.output_text.done").expect("no output_text.done");
        let pos_part_done = body.find("response.content_part.done").expect("no content_part.done");
        let pos_item_done = body.find("response.output_item.done").expect("no output_item.done");
        let pos_completed = body.find("response.completed").expect("no response.completed");
        assert!(
            pos_text_done < pos_part_done && pos_part_done < pos_item_done && pos_item_done < pos_completed,
            "terminal events out of order: text={pos_text_done} part={pos_part_done} item={pos_item_done} completed={pos_completed}"
        );
        // done-events carry the final state, not empty placeholders: otherwise the client
        // would assemble an empty response.
        let part_pos = body[pos_part_done..].find("\"part\"").map(|p| pos_part_done + p).expect("no part payload");
        let part_tail: String = body[part_pos..].chars().take(200).collect();
        assert!(part_tail.contains("Hello"), "content_part.done missing final text: {part_tail}");

        server.abort();
    }

    #[tokio::test]
    async fn codex_catalog_endpoint_serves_native_catalog() {
        let (addr, _model, server) = start_proxy_with_completing_upstream().await;

        let client = reqwest::Client::new();
        let unauth = client.get(format!("http://{addr}/codex-catalog.json")).send().await.unwrap();
        assert_eq!(unauth.status(), 401);

        let resp = client
            .get(format!("http://{addr}/codex-catalog.json"))
            .header("Authorization", "Bearer secret-123")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: Value = resp.json().await.unwrap();
        let models = body["models"].as_array().expect("models array");
        assert!(!models.is_empty(), "catalog is empty");
        let entry = &models[0];
        assert!(entry["slug"].as_str().unwrap().contains("done-model"));
        assert_eq!(entry["shell_type"], "unified_exec");
        assert_eq!(entry["visibility"], "list");
        assert_eq!(entry["supported_in_api"], true);
        assert_eq!(entry["context_window"], 128000);
        let levels = entry["supported_reasoning_levels"].as_array().unwrap();
        assert!(!levels.is_empty(), "reasoning levels missing");
        assert!(levels.iter().all(|l| l["effort"].is_string() && l["description"].is_string()));

        server.abort();
    }

    async fn start_proxy_with_hanging_upstream() -> (
        HangingUpstream,
        std::net::SocketAddr,
        String,
        tokio::task::JoinHandle<()>,
        Arc<AppDb>,
    ) {
        let upstream = start_hanging_upstream(true).await;

        let s = AppSettings {
            api_key: Some("secret-123".into()),
            enable_devin: false,
            enable_antigravity: false,
            enable_opencode: false,
            enable_grok: false,
            enable_codex: false,
            enable_copilot: false,
            enable_cursor: false,
            enable_cline: false,
            enable_mistral: false,
            enable_kimi: false,
            enable_hermes: false,
            external_providers: vec![crate::types::ExternalProviderConfig {
                id: "test".into(),
                display_name: "Test upstream".into(),
                base_url: format!("http://{}", upstream.addr),
                api_key: None,
                enabled: true,
                api_format: crate::types::ExternalApiFormat::Openai,
                manual_models: Vec::new(),
                proxy_mode: crate::types::ProxyMode::Disabled,
                proxy_url: None,
                extra_headers: Default::default(),
                max_output_tokens: None,
                conversation_memory: false,
                free_only: false,
            }],
            ..Default::default()
        };

        let settings = Arc::new(RwLock::new(s));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log);
        router.rebuild_backends().await;
        let models = router.warm_up(true).await;
        assert!(!models.is_empty(), "test upstream did not expose models");
        let model = models[0].gateway_id.clone();

        let dir = std::env::temp_dir().join(format!("ai-proxy-http-test-{}", uuid::Uuid::new_v4()));
        let db = Arc::new(AppDb::open(&dir.join("test.db")).unwrap());
        let state = HttpSharedState {
            router,
            settings,
            db: db.clone(),
            on_request_log: None,
            force_openai: false,
        };
        let app = build_http_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        (upstream, addr, model, server, db)
    }

    async fn read_until_stream_content<S, B, E>(stream: &mut S, needle: &str)
    where
        S: futures::Stream<Item = Result<B, E>> + Unpin,
        B: AsRef<[u8]>,
        E: std::fmt::Debug,
    {
        use futures::StreamExt;
        let mut saw_content = false;
        for _ in 0..10 {
            let chunk = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                .await
                .expect("proxy did not emit an SSE chunk")
                .expect("SSE stream ended before upstream content")
                .expect("SSE chunk read failed");
            let text = String::from_utf8_lossy(chunk.as_ref());
            if text.contains(&format!("\"{needle}\"")) {
                saw_content = true;
                break;
            }
        }
        assert!(saw_content, "proxy did not forward expected streaming content: {needle}");
    }

    async fn read_until_upstream_content<S, B, E>(stream: &mut S)
    where
        S: futures::Stream<Item = Result<B, E>> + Unpin,
        B: AsRef<[u8]>,
        E: std::fmt::Debug,
    {
        read_until_stream_content(stream, "hi").await;
    }

    async fn assert_upstream_disconnects(mut upstream: HangingUpstream) {
        tokio::time::timeout(std::time::Duration::from_secs(4), upstream.disconnects.recv())
            .await
            .expect("upstream connection stayed open after the downstream SSE client disconnected")
            .expect("upstream disconnect channel closed");
        upstream.task.abort();
    }

    #[tokio::test]
    async fn cancelled_streaming_request_is_logged_as_499_not_502() {
        let (upstream, addr, model, server, db) = start_proxy_with_hanging_upstream().await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/v1/chat/completions"))
            .header("Authorization", "Bearer secret-123")
            .json(&json!({
                "model": model,
                "messages": [{ "role": "user", "content": "hi" }],
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let mut stream = resp.bytes_stream();
        read_until_upstream_content(&mut stream).await;
        drop(stream);

        assert_upstream_disconnects(upstream).await;

        let mut entry = None;
        for _ in 0..30 {
            let logs = db.query_request_logs(10, None).expect("log query failed");
            if let Some(found) = logs.into_iter().next() {
                entry = Some(found);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let entry = entry.expect("cancelled request was never written to the log");
        assert_eq!(
            entry.status, 499,
            "user-cancelled request must be logged as 499, got {} ({:?})",
            entry.status, entry.error
        );
        assert!(
            entry.input_tokens > 0,
            "cancelled in-flight request consumed input tokens and must not be logged as zero"
        );
        assert!(
            entry.output_tokens > 0,
            "the partial streamed answer was already generated and must not be logged as zero"
        );
        server.abort();
    }

    #[tokio::test]
    async fn streaming_client_disconnect_cancels_upstream_turn() {
        let (upstream, addr, model, server, _db) = start_proxy_with_hanging_upstream().await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/v1/chat/completions"))
            .header("Authorization", "Bearer secret-123")
            .json(&json!({
                "model": model,
                "messages": [{ "role": "user", "content": "hi" }],
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let mut stream = resp.bytes_stream();
        read_until_upstream_content(&mut stream).await;
        drop(stream);

        assert_upstream_disconnects(upstream).await;
        server.abort();
    }

    #[tokio::test]
    async fn anthropic_streaming_client_disconnect_cancels_upstream_turn() {
        let (upstream, addr, model, server, _db) = start_proxy_with_hanging_upstream().await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/v1/messages"))
            .header("x-api-key", "secret-123")
            .json(&json!({
                "model": model,
                "max_tokens": 1024,
                "messages": [{ "role": "user", "content": "hi" }],
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let mut stream = resp.bytes_stream();
        read_until_upstream_content(&mut stream).await;
        drop(stream);

        assert_upstream_disconnects(upstream).await;
        server.abort();
    }

    #[tokio::test]
    async fn responses_streaming_client_disconnect_cancels_upstream_turn() {
        let (upstream, addr, model, server, _db) = start_proxy_with_hanging_upstream().await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/v1/responses"))
            .header("Authorization", "Bearer secret-123")
            .json(&json!({
                "model": model,
                "input": "hi",
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let mut stream = resp.bytes_stream();
        read_until_upstream_content(&mut stream).await;
        drop(stream);

        assert_upstream_disconnects(upstream).await;
        server.abort();
    }
    async fn wait_for_fake_acp_event(path: &str, event: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if std::fs::read_to_string(path)
                .map(|contents| contents.lines().any(|line| line == event))
                .unwrap_or(false)
            {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "fake ACP event {event} did not appear; events: {:?}",
                std::fs::read_to_string(path).unwrap_or_default()
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    async fn start_proxy_with_fake_acp(events_path: String) -> (std::net::SocketAddr, String, tokio::task::JoinHandle<()>) {
        let mut env = std::collections::HashMap::new();
        env.insert("AI_PROXY_FAKE_ACP_CHILD".to_string(), "1".to_string());
        env.insert("AI_PROXY_FAKE_ACP_EVENTS".to_string(), events_path);
        let exe = std::env::current_exe().expect("current test executable");

        let s = AppSettings {
            api_key: Some("secret-123".into()),
            enable_devin: false,
            enable_antigravity: false,
            enable_opencode: false,
            enable_grok: false,
            enable_codex: false,
            enable_copilot: false,
            enable_cursor: false,
            enable_cline: false,
            enable_mistral: false,
            enable_kimi: false,
            enable_hermes: false,
            startup_timeout_ms: 5_000,
            request_timeout_ms: 5_000,
            custom_acp_agents: vec![crate::types::CustomAcpAgentConfig {
                id: "fake".into(),
                name: "Fake ACP".into(),
                command: exe.to_string_lossy().to_string(),
                args: vec![
                    "--nocapture".into(),
                    "--exact".into(),
                    "acp_client::cancel_integration_tests::fake_acp_cancel_child".into(),
                ],
                env,
                cwd: Some(std::env::temp_dir().to_string_lossy().to_string()),
                auth_method_id: None,
                enabled: true,
            }],
            ..Default::default()
        };

        let settings = Arc::new(RwLock::new(s));
        let log: LogFn = Arc::new(|_, _, _| {});
        let router = BackendRouter::new(settings.clone(), log);
        router.rebuild_backends().await;
        let models = router.warm_up(true).await;
        assert!(!models.is_empty(), "fake ACP did not expose models");
        let model = models[0].gateway_id.clone();

        let dir = std::env::temp_dir().join(format!("ai-proxy-http-test-{}", uuid::Uuid::new_v4()));
        let db = Arc::new(AppDb::open(&dir.join("test.db")).unwrap());
        let state = HttpSharedState {
            router,
            settings,
            db,
            on_request_log: None,
            force_openai: false,
        };
        let app = build_http_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (addr, model, server)
    }


    #[tokio::test]
    async fn anthropic_streaming_client_disconnect_cancels_acp_turn() {
        let events_path = std::env::temp_dir()
            .join(format!("ai-proxy-http-acp-stream-cancel-{}.log", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .to_string();
        let (addr, model, server) = start_proxy_with_fake_acp(events_path.clone()).await;

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/v1/messages"))
            .header("x-api-key", "secret-123")
            .json(&json!({
                "model": model,
                "max_tokens": 1024,
                "messages": [{ "role": "user", "content": "hi" }],
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);

        let mut stream = resp.bytes_stream();
        read_until_stream_content(&mut stream, "working").await;
        drop(stream);

        wait_for_fake_acp_event(&events_path, "cancel-notification").await;
        server.abort();
    }

    #[tokio::test]
    async fn anthropic_nonstreaming_client_disconnect_cancels_acp_turn() {
        let events_path = std::env::temp_dir()
            .join(format!("ai-proxy-http-acp-cancel-{}.log", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .to_string();
        let (addr, model, server) = start_proxy_with_fake_acp(events_path.clone()).await;

        use tokio::io::AsyncWriteExt;
        let body = json!({
            "model": model,
            "max_tokens": 1024,
            "messages": [{ "role": "user", "content": "hi" }]
        })
        .to_string();
        let request = format!(
            "POST /v1/messages HTTP/1.1\r\nhost: {addr}\r\nx-api-key: secret-123\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let mut socket = tokio::net::TcpStream::connect(addr)
            .await
            .expect("failed to connect to the test proxy");
        socket
            .write_all(request.as_bytes())
            .await
            .expect("failed to write the test request");

        wait_for_fake_acp_event(&events_path, "prompt").await;
        drop(socket);

        wait_for_fake_acp_event(&events_path, "cancel-notification").await;
        server.abort();
    }

}

