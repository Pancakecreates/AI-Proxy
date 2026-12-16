use crate::types::{AccountQuotaReport, QuotaWindowInfo};
use chrono::Utc;
use serde_json::Value;
use std::path::Path;

/// Direct reading of limits via provider usage endpoints (bb/account-pool approach):
/// CLI OAuth tokens are used to call official usage APIs without launching the CLI.
///
/// Codex:  GET https://chatgpt.com/backend-api/wham/usage
/// Claude: GET https://api.anthropic.com/api/oauth/usage

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const CLAUDE_OAUTH_BETA: &str = "oauth-2025-04-20";

// helpers

fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for &b in input.as_bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

/// exp-claim JWT payload in unix seconds, without signature verification
/// (the signature is verified by the server; we only need to know whether the token is stale locally).
fn jwt_exp_unix(token: &str) -> Option<i64> {
    let payload = token.split('.').nth(1)?;
    let raw = b64url_decode(payload)?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    v.get("exp").and_then(|e| e.as_i64())
}

fn token_expired(exp_unix: Option<i64>, margin_secs: i64) -> bool {
    match exp_unix {
        Some(exp) => exp - margin_secs <= Utc::now().timestamp(),
        // Unknown duration — try using it as-is: the server will answer 401 itself.
        None => false,
    }
}

pub(crate) fn window_label(minutes: Option<u64>) -> String {
    match minutes {
        Some(300) => "5h window".to_string(),
        Some(1440) => "Daily limit".to_string(),
        Some(10080) => "Weekly limit".to_string(),
        // Codex Go: primary_window comes with limit_window_seconds = 2592000,
        // i.e. 30 days. Without an explicit case the signature would be «Limit 30 days».
        Some(43200) => "Monthly limit".to_string(),
        Some(m) if m % 1440 == 0 => format!("{}-day limit", m / 1440),
        Some(m) if m % 60 == 0 => format!("Window {} h", m / 60),
        Some(m) => format!("Window {} min", m),
        None => "Limit".to_string(),
    }
}

fn reset_iso_from_unix(ts: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())
}

fn parse_reset_value(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::Number(n)) => n.as_i64().and_then(|ts| {
            // reset_at arrives in seconds or milliseconds.
            let secs = if ts > 1_000_000_000_000 { ts / 1000 } else { ts };
            reset_iso_from_unix(secs)
        }),
        Some(Value::String(s)) => {
            if let Ok(n) = s.parse::<i64>() {
                let secs = if n > 1_000_000_000_000 { n / 1000 } else { n };
                reset_iso_from_unix(secs)
            } else {
                chrono::DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|dt| dt.to_rfc3339())
            }
        }
        _ => None,
    }
}

// Codex

struct CodexTokens {
    access_token: String,
    #[allow(dead_code)]
    refresh_token: Option<String>,
    account_id: Option<String>,
}

fn read_codex_tokens(codex_home: &Path) -> Option<CodexTokens> {
    let raw = std::fs::read_to_string(codex_home.join("auth.json")).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let tokens = v.get("tokens")?;
    let access = tokens.get("access_token")?.as_str()?.trim().to_string();
    if access.is_empty() {
        return None;
    }
    Some(CodexTokens {
        access_token: access,
        refresh_token: tokens
            .get("refresh_token")
            .and_then(|t| t.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty()),
        account_id: tokens
            .get("account_id")
            .and_then(|t| t.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty()),
    })
}


/// Parsing of the wham/usage response into quota windows. Pure function for tests.
pub fn parse_codex_usage(payload: &Value) -> (Vec<QuotaWindowInfo>, Option<String>) {
    let mut windows = Vec::new();
    let plan = payload
        .get("plan_type")
        .and_then(|p| p.as_str())
        .map(|s| s.to_string());
    let now = Utc::now().timestamp();
    if let Some(rl) = payload.get("rate_limit") {
        for key in ["primary_window", "secondary_window"] {
            let Some(win) = rl.get(key).filter(|w| !w.is_null()) else { continue };
            let Some(used) = win.get("used_percent").and_then(|u| u.as_f64()) else { continue };
            let secs = win.get("limit_window_seconds").and_then(|s| s.as_u64());
            let resets = parse_reset_value(win.get("reset_at")).or_else(|| {
                win.get("reset_after_seconds")
                    .and_then(|s| s.as_i64())
                    .and_then(|delta| reset_iso_from_unix(now + delta))
            });
            windows.push(QuotaWindowInfo {
                label: window_label(secs.map(|s| s / 60)),
                used_percent: (used * 10.0).round() / 10.0,
                remaining_percent: ((100.0 - used).clamp(0.0, 100.0) * 10.0).round() / 10.0,
                resets_at: resets,
                window_minutes: secs.map(|s| s / 60),
                models: Vec::new(),
            });
        }
    }
    (windows, plan)
}

/// Reads Codex limits directly via the usage API. Returns None if there are no OAuth tokens
/// (then the calling code can fall back to the codex app-server RPC).
pub async fn fetch_codex_usage_direct(
    codex_home: &Path,
    proxy: Option<&str>,
    spoof_seed: Option<&str>,
) -> Option<(Vec<QuotaWindowInfo>, Option<String>, Option<String>)> {
    let tokens = read_codex_tokens(codex_home)?;
    let client = crate::net::build_client(proxy, Some(std::time::Duration::from_secs(10)), spoof_seed).ok()?;

    // IMPORTANT: refresh tokens are single-use and belong to the CLI. We only read them;
    // expired token — honest status «needs a re-login via codex login».
    if token_expired(jwt_exp_unix(&tokens.access_token), 120) {
        return Some((Vec::new(), None, Some("__expired__".to_string())));
    }
    let _ = &client;

    let account_id = tokens.account_id.clone().or_else(|| {
        // account_id is also present in the id_token/access_token JWT claims of some issuances.
        jwt_account_id(&tokens.access_token)
    })?;

    let res = client
        .get(CODEX_USAGE_URL)
        .header("authorization", format!("Bearer {}", tokens.access_token))
        .header("chatgpt-account-id", &account_id)
        .header("accept", "application/json")
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let payload: Value = res.json().await.ok()?;
    let (windows, plan) = parse_codex_usage(&payload);
    if windows.is_empty() && plan.is_none() {
        return None;
    }
    Some((windows, plan, Some(account_id)))
}

fn jwt_account_id(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let raw = b64url_decode(payload)?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    v.get("chatgpt_account_id")
        .or_else(|| v.get("account_id"))
        .and_then(|x| x.as_str())
        .map(str::to_string)
}

// Claude

struct ClaudeOauth {
    access_token: String,
    #[allow(dead_code)]
    refresh_token: Option<String>,
    expires_at_ms: Option<i64>,
    subscription_type: Option<String>,
}

fn read_claude_oauth(config_dir: &Path) -> Option<ClaudeOauth> {
    let raw = std::fs::read_to_string(config_dir.join(".credentials.json")).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let oauth = v.get("claudeAiOauth")?;
    let access = oauth.get("accessToken")?.as_str()?.trim().to_string();
    if access.is_empty() {
        return None;
    }
    Some(ClaudeOauth {
        access_token: access,
        refresh_token: oauth
            .get("refreshToken")
            .and_then(|t| t.as_str())
            .map(str::to_string)
            .filter(|s| !s.is_empty()),
        expires_at_ms: oauth.get("expiresAt").and_then(|t| t.as_i64()),
        subscription_type: oauth
            .get("subscriptionType")
            .and_then(|t| t.as_str())
            .map(str::to_string),
    })
}


fn percent_fraction(v: Option<&Value>) -> Option<f64> {
    let raw = match v {
        Some(Value::Number(n)) => n.as_f64()?,
        Some(Value::String(s)) => s.parse::<f64>().ok()?,
        _ => return None,
    };
    // utilization in the response is a fraction (0..1) or percentages (0..100) in different fields.
    Some(if raw <= 1.0 { raw * 100.0 } else { raw })
}

/// Parsing of the api/oauth/usage response. Pure function for tests.
pub fn parse_claude_usage(payload: &Value) -> Vec<QuotaWindowInfo> {
    let mut windows = Vec::new();
    let buckets = [
        ("five_hour", Some(300u64)),
        ("seven_day", Some(10080u64)),
        ("seven_day_opus", Some(10080u64)),
        ("seven_day_sonnet", Some(10080u64)),
        ("seven_day_haiku", Some(10080u64)),
        ("seven_day_fable", Some(10080u64)),
    ];
    for (key, minutes) in buckets {
        let Some(bucket) = payload.get(key).filter(|b| !b.is_null()) else { continue };
        let used = percent_fraction(
            bucket
                .get("utilization")
                .or_else(|| bucket.get("used_percentage"))
                .or_else(|| bucket.get("usedPercentage")),
        );
        let Some(used) = used else { continue };
        let label = match key {
            "five_hour" => window_label(minutes),
            "seven_day" => "Weekly limit".to_string(),
            other => {
                let fam = other.trim_start_matches("seven_day_");
                format!("Week · {}", fam)
            }
        };
        windows.push(QuotaWindowInfo {
            label,
            used_percent: (used * 10.0).round() / 10.0,
            remaining_percent: ((100.0 - used).clamp(0.0, 100.0) * 10.0).round() / 10.0,
            resets_at: parse_reset_value(
                bucket
                    .get("resets_at")
                    .or_else(|| bucket.get("reset_at"))
                    .or_else(|| bucket.get("resetAt")),
            ),
            window_minutes: minutes,
            models: Vec::new(),
        });
    }
    windows
}

/// Reads Claude subscription limits via the oauth usage API.
/// Returns (windows, email, subscription), None if there is no login or a network error.
pub async fn fetch_claude_usage_direct(
    config_dir: &Path,
    proxy: Option<&str>,
    spoof_seed: Option<&str>,
) -> Option<(Vec<QuotaWindowInfo>, Option<String>, Option<String>)> {
    let oauth = read_claude_oauth(config_dir)?;
    let client = crate::net::build_client(proxy, Some(std::time::Duration::from_secs(10)), spoof_seed).ok()?;

    // Read-only: refresh tokens are single-use and belong to Claude Code.
    let expired = oauth
        .expires_at_ms
        .map(|ms| ms - 120_000 <= Utc::now().timestamp_millis())
        .unwrap_or(false);
    if expired {
        return Some((Vec::new(), None, Some("__expired__".to_string())));
    }

    let auth = format!("Bearer {}", oauth.access_token);
    let res = client
        .get(CLAUDE_USAGE_URL)
        .header("authorization", &auth)
        .header("anthropic-beta", CLAUDE_OAUTH_BETA)
        .header("accept", "application/json")
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let payload: Value = res.json().await.ok()?;
    let windows = parse_claude_usage(&payload);

    // email and plan — from the profile (best effort).
    let mut email = None;
    let mut subscription = oauth.subscription_type.clone();
    if let Ok(profile_res) = client
        .get(CLAUDE_PROFILE_URL)
        .header("authorization", &auth)
        .header("anthropic-beta", CLAUDE_OAUTH_BETA)
        .header("accept", "application/json")
        .send()
        .await
    {
        if profile_res.status().is_success() {
            if let Ok(p) = profile_res.json::<Value>().await {
                email = p
                    .get("account")
                    .and_then(|a| a.get("email"))
                    .and_then(|e| e.as_str())
                    .map(str::to_string);
                if subscription.is_none() {
                    subscription = p
                        .get("account")
                        .and_then(|a| a.get("subscription_type"))
                        .and_then(|e| e.as_str())
                        .map(str::to_string);
                }
            }
        }
    }

    if windows.is_empty() && email.is_none() {
        return None;
    }
    Some((windows, email, subscription))
}

/// Checks whether a Claude OAuth login exists in standard locations,
/// without revealing secrets: returns config directory path.
pub fn find_claude_config_dir() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
        if !dir.trim().is_empty() {
            candidates.push(std::path::PathBuf::from(dir));
        }
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".claude"));
    }
    candidates
        .into_iter()
        .find(|dir| dir.join(".credentials.json").is_file())
}

pub fn claude_oauth_present(config_dir: &Path) -> bool {
    read_claude_oauth(config_dir).is_some()
}

// reports

pub fn codex_report_from_usage(
    account_key: &str,
    label: &str,
    usage: (Vec<QuotaWindowInfo>, Option<String>, Option<String>),
) -> AccountQuotaReport {
    let (windows, plan, _account_id) = usage;
    let mut report = AccountQuotaReport {
        account_key: account_key.to_string(),
        provider: "codex".to_string(),
        label: match &plan {
            Some(p) => format!("{label} · {p}"),
            None => label.to_string(),
        },
        email: None,
        signed_in: true,
        windows,
        error: None,
        verification_url: None,
        checked_at: Utc::now().to_rfc3339(),
    };
    if report.windows.is_empty() {
        report.error = Some("Usage API did not return limit windows.".to_string());
    }
    report
}

pub fn claude_report_from_usage(
    usage: (Vec<QuotaWindowInfo>, Option<String>, Option<String>),
) -> AccountQuotaReport {
    let (windows, email, subscription) = usage;
    let mut report = AccountQuotaReport {
        account_key: "claude".to_string(),
        provider: "claude".to_string(),
        label: match &subscription {
            Some(s) => format!("Claude (subscription) · {s}"),
            None => "Claude (subscription)".to_string(),
        },
        email,
        signed_in: true,
        windows,
        error: None,
        verification_url: None,
        checked_at: Utc::now().to_rfc3339(),
    };
    if report.windows.is_empty() {
        report.error = Some("Usage API did not return limit windows.".to_string());
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn b64url_roundtrip_and_jwt_exp() {
        // header {"alg":"none"}, payload {"exp":2000000000}
        let payload = b64url_encode(br#"{"exp":2000000000}"#);
        let token = format!("e30.{payload}.sig");
        assert_eq!(jwt_exp_unix(&token), Some(2_000_000_000));
        assert_eq!(jwt_exp_unix("not-a-jwt"), None);
    }

    fn b64url_encode(data: &[u8]) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = *chunk.get(1).unwrap_or(&0) as u32;
            let b2 = *chunk.get(2).unwrap_or(&0) as u32;
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(ABC[(n >> 18) as usize & 63] as char);
            out.push(ABC[(n >> 12) as usize & 63] as char);
            if chunk.len() > 1 {
                out.push(ABC[(n >> 6) as usize & 63] as char);
            }
            if chunk.len() > 2 {
                out.push(ABC[n as usize & 63] as char);
            }
        }
        out
    }

    #[test]
    fn codex_usage_parses_windows_and_plan() {
        let payload = json!({
            "plan_type": "plus",
            "rate_limit": {
                "allowed": true,
                "primary_window": { "used_percent": 41.0, "reset_at": 1_800_000_000, "limit_window_seconds": 18000 },
                "secondary_window": { "used_percent": 18.0, "reset_after_seconds": 360000, "limit_window_seconds": 604800 }
            }
        });
        let (windows, plan) = parse_codex_usage(&payload);
        assert_eq!(plan.as_deref(), Some("plus"));
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].label, "5h window");
        assert_eq!(windows[0].used_percent, 41.0);
        assert_eq!(windows[0].remaining_percent, 59.0);
        assert!(windows[0].resets_at.is_some());
        assert_eq!(windows[1].label, "Weekly limit");
        assert!(windows[1].resets_at.is_some());
    }

    #[test]
    fn codex_usage_empty_without_windows() {
        let payload = json!({ "plan_type": "pro" });
        let (windows, plan) = parse_codex_usage(&payload);
        assert!(windows.is_empty());
        assert_eq!(plan.as_deref(), Some("pro"));
    }

    #[test]
    fn claude_usage_parses_buckets() {
        let payload = json!({
            "five_hour": { "utilization": 0.34, "resets_at": "2026-11-28T20:00:00Z" },
            "seven_day": { "utilization": 0.12, "resets_at": 1_800_000_000 },
            "seven_day_opus": { "utilization": 0.55 },
            "extra_usage": { "is_enabled": true, "utilization": 10.0 }
        });
        let windows = parse_claude_usage(&payload);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].label, "5h window");
        assert_eq!(windows[0].used_percent, 34.0);
        assert_eq!(windows[1].label, "Weekly limit");
        assert_eq!(windows[2].label, "Week · opus");
        assert_eq!(windows[2].used_percent, 55.0);
    }

    #[test]
    fn claude_usage_handles_percent_scale() {
        // used_percentage arrives as percent 0..100, not as a fraction.
        let payload = json!({
            "five_hour": { "used_percentage": 41.0 }
        });
        let windows = parse_claude_usage(&payload);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].used_percent, 41.0);
    }

    #[test]
    fn reset_value_accepts_epoch_and_rfc3339() {
        assert!(parse_reset_value(Some(&json!(1_800_000_000))).is_some());
        assert!(parse_reset_value(Some(&json!("2026-11-28T20:00:00Z"))).is_some());
        assert!(parse_reset_value(Some(&json!(1_800_000_000_000i64))).is_some());
        assert!(parse_reset_value(None).is_none());
    }

    #[test]
    fn window_labels_are_human() {
        assert_eq!(window_label(Some(300)), "5h window");
        assert_eq!(window_label(Some(43200)), "Monthly limit");
        assert_eq!(window_label(Some(10080)), "Weekly limit");
        assert_eq!(window_label(Some(1440)), "Daily limit");
        assert_eq!(window_label(Some(2880)), "2-day limit");
    }
}

// GitHub Copilot

/// GET https://api.github.com/copilot_internal/user — Copilot quota snapshots.
pub fn parse_copilot_usage(payload: &Value) -> (Vec<QuotaWindowInfo>, Option<String>) {
    let mut windows = Vec::new();
    let plan = payload.get("copilot_plan").and_then(|p| p.as_str()).map(str::to_string);
    let reset = parse_reset_value(payload.get("quota_reset_date_utc"));
    if let Some(snaps) = payload.get("quota_snapshots").and_then(|q| q.as_object()) {
        for (name, snap) in snaps {
            if snap.get("unlimited").and_then(|u| u.as_bool()).unwrap_or(false) {
                continue;
            }
            let entitlement = snap.get("entitlement").and_then(|e| e.as_f64()).unwrap_or(0.0);
            let remaining = snap.get("remaining").and_then(|r| r.as_f64()).unwrap_or(0.0);
            if entitlement <= 0.0 {
                continue;
            }
            let used = ((entitlement - remaining) / entitlement * 100.0).clamp(0.0, 100.0);
            let label = match name.as_str() {
                "premium_interactions" => "Premium requests".to_string(),
                "chat" => "Chat".to_string(),
                "completions" => "Auto-completion".to_string(),
                other => other.to_string(),
            };
            windows.push(QuotaWindowInfo {
                label,
                used_percent: (used * 10.0).round() / 10.0,
                remaining_percent: ((100.0 - used) * 10.0).round() / 10.0,
                resets_at: reset.clone(),
                window_minutes: None,
                models: Vec::new(),
            });
        }
    }
    (windows, plan)
}

pub async fn fetch_copilot_usage_direct(
    token: &str,
    proxy: Option<&str>,
    spoof_seed: Option<&str>,
) -> Option<(Vec<QuotaWindowInfo>, Option<String>)> {
    let client = crate::net::build_client(proxy, Some(std::time::Duration::from_secs(12)), spoof_seed).ok()?;
    let res = client
        .get("https://api.github.com/copilot_internal/user")
        .header("authorization", format!("Bearer {token}"))
        .header("accept", "application/json")
        .header("user-agent", "GitHub-Copilot-Chat/0.30")
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let payload: Value = res.json().await.ok()?;
    let (windows, plan) = parse_copilot_usage(&payload);
    if windows.is_empty() && plan.is_none() {
        return None;
    }
    Some((windows, plan))
}

/// Copilot token: env → `gh auth token` → hosts.json legacy.
pub fn resolve_copilot_token(copilot_home: Option<&Path>) -> Option<String> {
    for var in ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(t) = std::env::var(var) {
            if !t.trim().is_empty() {
                return Some(t.trim().to_string());
            }
        }
    }
    // legacy hosts.json/apps.json from the old Copilot CLI
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(home) = copilot_home {
        candidates.push(home.join("hosts.json"));
        candidates.push(home.join("apps.json"));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".config/github-copilot/hosts.json"));
        candidates.push(home.join(".config/github-copilot/apps.json"));
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if let Some(obj) = v.as_object() {
                    for (_host, entry) in obj {
                        if let Some(token) = entry.get("oauth_token").and_then(|t| t.as_str()) {
                            if !token.trim().is_empty() {
                                return Some(token.trim().to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    // gh CLI as last source
    if let Ok(out) = crate::procenv::hidden_std_command("gh")
        .args(["auth", "token"])
        .output()
    {
        if out.status.success() {
            let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

// Kimi

/// GET https://api.kimi.com/coding/v1/usages — Kimi for Coding limits.
pub fn parse_kimi_usage(payload: &Value) -> Vec<QuotaWindowInfo> {
    let mut windows = Vec::new();
    let num = |v: Option<&Value>| -> Option<f64> {
        match v {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.parse::<f64>().ok(),
            _ => None,
        }
    };
    if let Some(limits) = payload.get("limits").and_then(|l| l.as_array()) {
        for row in limits {
            let detail = row.get("detail").unwrap_or(&Value::Null);
            let limit = num(detail.get("limit")).unwrap_or(0.0);
            if limit <= 0.0 {
                continue;
            }
            let remaining = num(detail.get("remaining")).unwrap_or(limit);
            let used = ((limit - remaining) / limit * 100.0).clamp(0.0, 100.0);
            let minutes = row
                .get("window")
                .and_then(|w| w.get("duration"))
                .and_then(|d| d.as_u64())
                .filter(|_| {
                    row.get("window")
                        .and_then(|w| w.get("timeUnit"))
                        .and_then(|u| u.as_str())
                        .map(|u| u.contains("MINUTE"))
                        .unwrap_or(false)
                });
            windows.push(QuotaWindowInfo {
                label: window_label(minutes),
                used_percent: (used * 10.0).round() / 10.0,
                remaining_percent: ((100.0 - used) * 10.0).round() / 10.0,
                resets_at: parse_reset_value(detail.get("resetTime")),
                window_minutes: minutes,
                models: Vec::new(),
            });
        }
    }
    if windows.is_empty() {
        // new format: usages.<key>.used_ratio (0..1)
        if let Some(usages) = payload.get("usages").and_then(|u| u.as_object()) {
            for (key, row) in usages {
                let Some(ratio) = num(row.get("used_ratio")) else { continue };
                let used = (ratio * 100.0).clamp(0.0, 100.0);
                let label = if key.contains("5h") {
                    "5h window".to_string()
                } else if key.contains("week") {
                    "Weekly limit".to_string()
                } else {
                    key.clone()
                };
                windows.push(QuotaWindowInfo {
                    label,
                    used_percent: (used * 10.0).round() / 10.0,
                    remaining_percent: ((100.0 - used) * 10.0).round() / 10.0,
                    resets_at: parse_reset_value(row.get("reset_time")),
                    window_minutes: None,
                    models: Vec::new(),
                });
            }
        }
    }
    windows
}

pub fn read_kimi_token(kimi_home: &Path) -> Option<String> {
    let mut candidates: Vec<std::path::PathBuf> = ["credentials/kimi-code.json", "kimi-code.json", "credentials.json"]
        .iter()
        .map(|rel| kimi_home.join(rel))
        .collect();
    // The CLI writes the credentials file per environment:
    // credentials/kimi-code-env-<hash>.json. Sorted so the pick is stable.
    if let Ok(entries) = std::fs::read_dir(kimi_home.join("credentials")) {
        let mut extra: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        extra.sort();
        candidates.extend(extra);
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                for key in ["access_token", "accessToken", "token", "api_key", "key"] {
                    if let Some(t) = v.get(key).and_then(|t| t.as_str()) {
                        if !t.trim().is_empty() {
                            return Some(t.trim().to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

pub async fn fetch_kimi_usage_direct(
    token: &str,
    proxy: Option<&str>,
    spoof_seed: Option<&str>,
) -> Option<Vec<QuotaWindowInfo>> {
    let client = crate::net::build_client(proxy, Some(std::time::Duration::from_secs(12)), spoof_seed).ok()?;
    let res = client
        .get("https://api.kimi.com/coding/v1/usages")
        .header("authorization", format!("Bearer {token}"))
        .header("accept", "application/json")
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        return None;
    }
    let payload: Value = res.json().await.ok()?;
    let windows = parse_kimi_usage(&payload);
    if windows.is_empty() {
        return None;
    }
    Some(windows)
}

// Grok

pub struct GrokCred {
    pub key: String,
    pub user_id: Option<String>,
    pub email: Option<String>,
    #[allow(dead_code)]
    pub expires_at: Option<String>,
}

/// grok auth.json: entries like "<oidc_issuer>::<client_id>" with key/user_id.
pub fn read_grok_cred(grok_home: &Path) -> Option<GrokCred> {
    let raw = std::fs::read_to_string(grok_home.join("auth.json")).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let obj = v.as_object()?;
    let mut fallback: Option<&Value> = None;
    for (_k, entry) in obj {
        if entry.get("auth_mode").and_then(|m| m.as_str()) == Some("api_key") {
            continue; // xAI API key — not a SuperGrok subscription
        }
        if entry.get("key").and_then(|t| t.as_str()).is_some() {
            fallback = Some(entry);
            if entry.get("user_id").is_some() {
                break;
            }
        }
    }
    let entry = fallback?;
    let key = entry.get("key")?.as_str()?.trim().to_string();
    if key.is_empty() {
        return None;
    }
    Some(GrokCred {
        key,
        user_id: entry.get("user_id").and_then(|u| u.as_str()).map(str::to_string),
        email: entry.get("email").and_then(|u| u.as_str()).map(str::to_string),
        expires_at: entry.get("expires_at").and_then(|u| u.as_str()).map(str::to_string),
    })
}

fn grok_period_window(cfg: &Value, used: f64) -> QuotaWindowInfo {
    let used = used.clamp(0.0, 100.0);
    let period = cfg
        .get("currentPeriod")
        .and_then(|p| p.get("type"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    let minutes = if period.contains("WEEKLY") {
        Some(10080u64)
    } else if period.contains("DAILY") {
        Some(1440)
    } else {
        None
    };
    let resets = parse_reset_value(cfg.get("currentPeriod").and_then(|p| p.get("end")))
        .or_else(|| parse_reset_value(cfg.get("billingPeriodEnd")));
    QuotaWindowInfo {
        label: window_label(minutes),
        used_percent: (used * 10.0).round() / 10.0,
        remaining_percent: ((100.0 - used) * 10.0).round() / 10.0,
        resets_at: resets,
        window_minutes: minutes,
        models: Vec::new(),
    }
}

pub fn parse_grok_billing(payload: &Value) -> Vec<QuotaWindowInfo> {
    let mut windows = Vec::new();
    let Some(cfg) = payload.get("config") else { return windows };
    // Current format: weekly credits percent
    if let Some(used) = cfg.get("creditUsagePercent").and_then(|p| p.as_f64()) {
        windows.push(grok_period_window(cfg, used));
    }
    // Legacy: monthlyLimit/used in cents
    if windows.is_empty() {
        let limit = cfg.get("monthlyLimit").and_then(|v| v.get("val")).and_then(|v| v.as_f64());
        let used_v = cfg.get("used").and_then(|v| v.get("val")).and_then(|v| v.as_f64());
        if let (Some(limit), Some(used_v)) = (limit, used_v) {
            if limit > 0.0 {
                let used = (used_v / limit * 100.0).clamp(0.0, 100.0);
                windows.push(QuotaWindowInfo {
                    label: "Monthly limit".to_string(),
                    used_percent: (used * 10.0).round() / 10.0,
                    remaining_percent: ((100.0 - used) * 10.0).round() / 10.0,
                    resets_at: parse_reset_value(cfg.get("billingPeriodEnd")),
                    window_minutes: None,
                    models: Vec::new(),
                });
            }
        }
    }
    // Proto3 JSON / unified billing drops the zero scalar field creditUsagePercent at 0% usage.
    if windows.is_empty() && cfg.get("currentPeriod").and_then(|p| p.as_object()).is_some() {
        windows.push(grok_period_window(cfg, 0.0));
    }
    windows
}

pub async fn fetch_grok_usage_direct(
    cred_key: &str,
    user_id: Option<&str>,
    proxy: Option<&str>,
    spoof_seed: Option<&str>,
) -> Result<Vec<QuotaWindowInfo>, String> {
    let client = crate::net::build_client(proxy, Some(std::time::Duration::from_secs(12)), spoof_seed)
        .map_err(|e| format!("Grok HTTP client error: {e}"))?;
    let mut req = client
        .get("https://cli-chat-proxy.grok.com/v1/billing?format=credits")
        .header("authorization", format!("Bearer {cred_key}"))
        .header("x-xai-token-auth", "xai-grok-cli")
        .header("accept", "application/json");
    if let Some(uid) = user_id {
        req = req.header("x-userid", uid);
    }
    let res = req
        .send()
        .await
        .map_err(|e| format!("Failed to reach the Grok limits server: {}", e.without_url()))?;
    let status = res.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("Grok token is stale or rejected — log into grok again.".to_string());
    }
    if !status.is_success() {
        return Err(format!("Failed to read Grok limits (HTTP {}).", status.as_u16()));
    }
    let payload: Value = res
        .json()
        .await
        .map_err(|_| "Failed to parse the Grok billing response.".to_string())?;
    let windows = parse_grok_billing(&payload);
    if windows.is_empty() {
        return Err("The Grok billing server returned no limit data.".to_string());
    }
    Ok(windows)
}

#[cfg(test)]
mod extra_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn copilot_usage_parses_snapshots() {
        let payload = json!({
            "copilot_plan": "individual",
            "quota_reset_date_utc": "2026-12-01T00:00:00.000Z",
            "quota_snapshots": {
                "premium_interactions": { "entitlement": 1500, "remaining": 1158, "unlimited": false },
                "chat": { "entitlement": 200, "remaining": 200, "unlimited": false },
                "completions": { "entitlement": 0, "remaining": 0, "unlimited": true }
            }
        });
        let (windows, plan) = parse_copilot_usage(&payload);
        assert_eq!(plan.as_deref(), Some("individual"));
        assert_eq!(windows.len(), 2);
        let premium = windows.iter().find(|w| w.label == "Premium requests").unwrap();
        assert_eq!(premium.used_percent, 22.8);
        assert!(premium.resets_at.is_some());
    }

    #[test]
    fn kimi_usage_parses_string_numbers() {
        let payload = json!({
            "limits": [
                {
                    "window": { "duration": 300, "timeUnit": "TIME_UNIT_MINUTE" },
                    "detail": { "limit": "100", "remaining": "95", "resetTime": "2026-11-28T20:00:00Z" }
                }
            ]
        });
        let windows = parse_kimi_usage(&payload);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "5h window");
        assert_eq!(windows[0].used_percent, 5.0);
    }

    #[test]
    fn kimi_usage_ratio_format() {
        let payload = json!({
            "usages": { "limit_5h": { "used_ratio": 0.4, "reset_time": "2026-11-28T20:00:00Z" } }
        });
        let windows = parse_kimi_usage(&payload);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].used_percent, 40.0);
    }

    #[test]
    fn grok_billing_weekly_credits() {
        let payload = json!({
            "config": {
                "currentPeriod": { "type": "USAGE_PERIOD_TYPE_WEEKLY", "end": "2026-12-05T10:00:00+00:00" },
                "creditUsagePercent": 75.0
            }
        });
        let windows = parse_grok_billing(&payload);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Weekly limit");
        assert_eq!(windows[0].used_percent, 75.0);
    }

    #[test]
    fn grok_billing_unified_without_percent_defaults_to_zero() {
        let payload = json!({
            "config": {
                "currentPeriod": {
                    "type": "USAGE_PERIOD_TYPE_WEEKLY",
                    "start": "2026-11-30T13:57:10.951+00:00",
                    "end": "2026-12-07T13:57:10.951+00:00"
                },
                "isUnifiedBillingUser": true,
                "prepaidBalance": { "val": 0 }
            }
        });
        let windows = parse_grok_billing(&payload);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Weekly limit");
        assert_eq!(windows[0].used_percent, 0.0);
        assert_eq!(windows[0].remaining_percent, 100.0);
        assert!(windows[0].resets_at.is_some());
    }
}
