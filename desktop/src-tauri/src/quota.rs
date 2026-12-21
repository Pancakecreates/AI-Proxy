use crate::discovery::{read_antigravity_account_email, resolve_runtime_executable};
use crate::types::{AccountQuotaReport, AntigravityAccountConfig, AppSettings, QuotaWindowInfo};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const CODE_ASSIST_URL: &str = "https://cloudcode-pa.googleapis.com/v1internal";
const DAILY_CODE_ASSIST_URL: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal";

fn antigravity_user_agent() -> String {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "x86_64") {
        "amd64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86"
    };
    format!("antigravity/hub/2.24.0 (aidev_client; os_type={os}; arch={arch}; cl=963137146)")
}

fn spawn_hidden_cmd(exe: &str, args: &[String], envs: &[(&str, &str)]) -> Command {
    let mut cmd = crate::procenv::hidden_tokio_command(exe);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd
}

fn parse_group_models(desc: &str) -> Vec<String> {
    desc.strip_prefix("Models within this group:")
        .or_else(|| desc.strip_prefix("models within this group:"))
        .map(|rest| {
            rest.trim_end_matches('.')
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn window_minutes_for(window: &str) -> Option<u64> {
    match window {
        "5h" => Some(300),
        "weekly" => Some(10_080),
        _ => None,
    }
}

/// Parses `antigravity usage --json`. The CLI owns token refresh, so calling
/// it is what makes quota reads survive an expired access token.
fn parse_antigravity_usage_json(stdout: &str) -> Option<Vec<QuotaWindowInfo>> {
    let mut candidates: Vec<&str> = vec![stdout.trim()];
    candidates.extend(stdout.lines().map(str::trim).filter(|l| l.starts_with('{')));
    for text in candidates {
        let Ok(v) = serde_json::from_str::<Value>(text) else { continue };
        let Some(groups) = v
            .get("command")
            .and_then(|c| c.get("data"))
            .and_then(|d| d.get("groups"))
            .and_then(|g| g.as_array())
        else {
            continue;
        };
        let mut windows = Vec::new();
        for group in groups {
            let group_name = group.get("name").and_then(|n| n.as_str()).unwrap_or("Quota").to_string();
            let models = parse_group_models(group.get("description").and_then(|d| d.as_str()).unwrap_or(""));
            let Some(buckets) = group.get("buckets").and_then(|b| b.as_array()) else { continue };
            for bucket in buckets {
                if bucket.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false) {
                    continue;
                }
                let window = bucket.get("window").and_then(|w| w.as_str()).unwrap_or("");
                let b_name = bucket
                    .get("name")
                    .and_then(|n| n.as_str())
                    .or_else(|| bucket.get("window").and_then(|n| n.as_str()))
                    .or_else(|| bucket.get("id").and_then(|n| n.as_str()))
                    .unwrap_or("Window");
                let rem_frac = bucket
                    .get("remaining_fraction")
                    .and_then(|f| f.as_f64())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                windows.push(QuotaWindowInfo {
                    label: format!("{group_name} · {b_name}"),
                    used_percent: ((1.0 - rem_frac) * 1000.0).round() / 10.0,
                    remaining_percent: (rem_frac * 1000.0).round() / 10.0,
                    resets_at: bucket.get("reset_time").and_then(|t| t.as_str()).map(String::from),
                    window_minutes: window_minutes_for(window),
                    models: models.clone(),
                });
            }
        }
        return Some(windows);
    }
    None
}

async fn fetch_antigravity_usage_via_cli(
    exe: &str,
    token_file: &Path,
    proxy: Option<&str>,
) -> Result<Vec<QuotaWindowInfo>, String> {
    // The CLI reads its credentials from `<HOME>/.gemini/antigravity-cli`; a
    // private temp home keeps the user's real profile untouched. The token is
    // hard-linked so a refreshed token lands back in the account profile.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let home = std::env::temp_dir().join(format!("ai-proxy-agy-usage-{}-{nanos}", std::process::id()));
    let state_dir = home.join(".gemini").join("antigravity-cli");
    let prepare = async {
        tokio::fs::create_dir_all(&state_dir).await?;
        let target = state_dir.join("antigravity-oauth-token");
        if tokio::fs::hard_link(token_file, &target).await.is_err() {
            tokio::fs::copy(token_file, &target).await?;
        }
        Ok::<(), std::io::Error>(())
    };
    if let Err(e) = prepare.await {
        let _ = tokio::fs::remove_dir_all(&home).await;
        return Err(format!("Cannot prepare a token copy: {e}"));
    }

    let mut cmd = crate::procenv::hidden_tokio_command(exe);
    cmd.args(["usage", "--json"])
        .current_dir(&home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let dropped_prefixes = ["AGY_", "ANTIGRAVITY_", "GEMINI_", "GOOGLE_", "GCLOUD_", "CLOUDSDK_", "SSH_"];
    let dropped_names = [
        "BROWSER",
        "ELECTRON_RUN_AS_NODE",
        "WSL_DISTRO_NAME",
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
    ];
    for (key, _) in std::env::vars() {
        let upper = key.to_uppercase();
        if dropped_prefixes.iter().any(|p| upper.starts_with(p)) || dropped_names.contains(&upper.as_str()) {
            cmd.env_remove(&key);
        }
    }
    cmd.env("HOME", &home);
    cmd.env("USERPROFILE", &home);
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    cmd.env("ANTIGRAVITY_CLI_NO_AUTO_UPDATE", "1");
    cmd.env("AGY_CLI_NONINTERACTIVE_HEADLESS", "true");
    cmd.env("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0");
    crate::net::apply_proxy_env(&mut cmd, proxy, &HashMap::new());

    let output = match tokio::time::timeout(std::time::Duration::from_secs(40), cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            let _ = tokio::fs::remove_dir_all(&home).await;
            return Err(e.to_string());
        }
        Err(_) => {
            let _ = tokio::fs::remove_dir_all(&home).await;
            return Err("usage command timed out".to_string());
        }
    };
    let _ = tokio::fs::remove_dir_all(&home).await;

    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(windows) = parse_antigravity_usage_json(&stdout) {
        return Ok(windows);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail: String = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(200)
        .collect();
    Err(if detail.is_empty() {
        format!("usage command gave no data (exit {})", output.status)
    } else {
        format!("usage command failed: {detail}")
    })
}

pub async fn fetch_antigravity_quota(
    account: &AntigravityAccountConfig,
    exe: Option<&str>,
    proxy: Option<&str>,
    spoof_seed: Option<&str>,
) -> AccountQuotaReport {
    let now = Utc::now().to_rfc3339();
    let app_data_path = Path::new(&account.gemini_dir).join(&account.app_data_dir);
    let token_file = app_data_path.join("antigravity-oauth-token");
    let email = read_antigravity_account_email(&app_data_path).or_else(|| account.email.clone());

    let mut report = AccountQuotaReport {
        account_key: format!("antigravity:{}", account.id),
        provider: "antigravity".to_string(),
        label: account.label.clone(),
        email,
        signed_in: false,
        windows: Vec::new(),
        error: None,
        verification_url: None,
        checked_at: now,
    };

    let Ok(raw) = tokio::fs::read_to_string(&token_file).await else {
        report.error = Some("Login token not found".to_string());
        return report;
    };
    let Ok(parsed): Result<Value, _> = serde_json::from_str(&raw) else {
        report.error = Some("Corrupted token file".to_string());
        return report;
    };
    let Some(access_token) = parsed
        .get("token")
        .and_then(|t| t.get("access_token"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        report.error = Some("Re-login required".to_string());
        return report;
    };

    report.signed_in = true;

    let mut cli_error: Option<String> = None;
    if let Some(exe) = exe {
        match fetch_antigravity_usage_via_cli(exe, &token_file, proxy).await {
            Ok(windows) if !windows.is_empty() => {
                report.windows = windows;
                return report;
            }
            Ok(_) => cli_error = Some("usage command returned no quota windows".to_string()),
            Err(e) => cli_error = Some(e),
        }
    }

    let client = match crate::net::build_client(
        proxy.as_deref(),
        Some(std::time::Duration::from_secs(10)),
        spoof_seed,
    ) {
        Ok(c) => c,
        Err(e) => {
            report.error = Some(e.to_string());
            return report;
        }
    };

    let ua = antigravity_user_agent();
    let load_res = client
        .post(format!("{CODE_ASSIST_URL}:loadCodeAssist"))
        .header("Authorization", format!("Bearer {access_token}"))
        .header("User-Agent", &ua)
        .json(&json!({}))
        .send()
        .await;

    let load_json: Value = match load_res {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or(Value::Null),
        Ok(r) => {
            report.error = Some(cli_error.unwrap_or_else(|| {
                format!("HTTP {} from Code Assist (token may require refresh via chat)", r.status())
            }));
            return report;
        }
        Err(e) => {
            report.error = Some(cli_error.unwrap_or_else(|| e.to_string()));
            return report;
        }
    };

    if let Some(tiers) = load_json.get("ineligibleTiers").and_then(|v| v.as_array()) {
        for tier in tiers {
            if tier.get("reasonCode").and_then(|v| v.as_str()) == Some("VALIDATION_REQUIRED") {
                if let Some(url) = tier.get("validationUrl").and_then(|v| v.as_str()) {
                    report.verification_url = Some(url.to_string());
                }
            }
        }
    }

    let Some(project) = load_json
        .get("cloudaicompanionProject")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
    else {
        return report;
    };

    let quota_res = client
        .post(format!("{DAILY_CODE_ASSIST_URL}:retrieveUserQuotaSummary"))
        .header("Authorization", format!("Bearer {access_token}"))
        .header("User-Agent", &ua)
        .json(&json!({ "project": project }))
        .send()
        .await;

    let quota_json: Value = match quota_res {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or(Value::Null),
        Ok(r) => {
            report.error = Some(format!("HTTP {} while reading quota", r.status()));
            return report;
        }
        Err(e) => {
            report.error = Some(e.to_string());
            return report;
        }
    };

    if let Some(groups) = quota_json.get("groups").and_then(|v| v.as_array()) {
        for group in groups {
            let group_name = group
                .get("displayName")
                .and_then(|v| v.as_str())
                .unwrap_or("Quota")
                .to_string();
            let desc = group.get("description").and_then(|v| v.as_str()).unwrap_or("");
            let models: Vec<String> = desc
                .strip_prefix("Models within this group:")
                .or_else(|| desc.strip_prefix("models within this group:"))
                .map(|rest| {
                    rest.trim_end_matches('.')
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();

            if let Some(buckets) = group.get("buckets").and_then(|v| v.as_array()) {
                for bucket in buckets {
                    let b_name = bucket
                        .get("displayName")
                        .or_else(|| bucket.get("window"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Window");
                    let rem_frac = bucket
                        .get("remainingFraction")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0)
                        .clamp(0.0, 1.0);
                    let remaining_percent = (rem_frac * 1000.0).round() / 10.0;
                    let used_percent = ((1.0 - rem_frac) * 1000.0).round() / 10.0;
                    let resets_at = bucket
                        .get("resetTime")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());

                    report.windows.push(QuotaWindowInfo {
                        label: format!("{group_name} · {b_name}"),
                        used_percent,
                        remaining_percent,
                        resets_at,
                        window_minutes: None,
                        models: models.clone(),
                    });
                }
            }
        }
    }

    report
}

pub fn devin_status_windows_to_quota(windows: Vec<crate::devin_status::DevinStatusWindow>) -> Vec<QuotaWindowInfo> {
    windows
        .into_iter()
        .map(|window| {
            let remaining = window.remaining_percent.clamp(0.0, 100.0);
            QuotaWindowInfo {
                label: window.label,
                used_percent: ((100.0 - remaining) * 10.0).round() / 10.0,
                remaining_percent: (remaining * 10.0).round() / 10.0,
                resets_at: window.reset_at_unix.and_then(|secs| {
                    chrono::DateTime::from_timestamp(secs as i64, 0).map(|dt| dt.to_rfc3339())
                }),
                window_minutes: window.window_minutes,
                models: Vec::new(),
            }
        })
        .collect()
}

pub async fn fetch_devin_plan(settings: &AppSettings) -> AccountQuotaReport {
    let now = Utc::now().to_rfc3339();
    let mut report = AccountQuotaReport {
        account_key: "devin".to_string(),
        provider: "devin".to_string(),
        label: "Devin".to_string(),
        email: None,
        signed_in: check_simple_auth_status(settings)
            .get("devin")
            .copied()
            .unwrap_or(false),
        windows: Vec::new(),
        error: None,
        verification_url: None,
        checked_at: now,
    };

    let Some(exe) = resolve_runtime_executable("devin", &["devin"], settings.devin_path.as_deref()) else {
        report.error = Some("Devin CLI not found".to_string());
        return report;
    };

    let args = vec!["auth".to_string(), "status".to_string()];
    let mut cmd = spawn_hidden_cmd(&exe, &args, &[]);
    // Without this a timeout drops the future and leaves the CLI running.
    cmd.kill_on_drop(true);
    let proxy = crate::net::resolve_provider_proxy(
        "devin",
        &settings.provider_proxies,
        settings.proxy_url.as_deref(),
    )
    .map(str::to_string);
    crate::net::apply_proxy_env(&mut cmd, proxy.as_deref(), &std::collections::HashMap::new());
    let output = match tokio::time::timeout(std::time::Duration::from_secs(10), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => Some(out),
        _ => None,
    };
    let auth_status_failed = output.is_none();

    let text = output
        .as_ref()
        .map(|out| {
            format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        })
        .unwrap_or_default();
    let mut tier: Option<String> = None;
    let mut plan: Option<String> = None;
    let mut email: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("Tier:") {
            let value = value.trim();
            if !value.is_empty() {
                tier = Some(value.to_string());
            }
        } else if let Some(value) = trimmed.strip_prefix("Plan:") {
            let value = value.trim();
            if !value.is_empty() {
                plan = Some(value.to_string());
            }
        } else if let Some(value) = trimmed.strip_prefix("Email:") {
            let value = value.trim();
            if !value.is_empty() {
                email = Some(value.to_string());
            }
        }
    }
    report.email = email.clone();

    let cache = crate::devin_status::read_latest_status_cache(email.as_deref(), &[]);
    if let Some(cache) = cache {
        if report.email.is_none() {
            report.email = cache.status.email.clone();
        }
        if tier.is_none() && plan.is_none() {
            if let Some(cache_tier) = cache.status.tier_label.clone() {
                tier = Some(cache_tier);
            }
        }
        let age_secs = Utc::now().timestamp().saturating_sub(cache.fetched_at_secs as i64);
        report.windows = devin_status_windows_to_quota(cache.status.windows);
        if age_secs > 15 * 60 {
            let age_text = if age_secs >= 90 * 60 {
                format!("{} h", age_secs / 3600)
            } else {
                format!("{} min", age_secs / 60)
            };
            report.error = Some(format!(
                "Devin limits were last updated {age_text} ago — run Devin CLI for fresh values."
            ));
        }
    }

    if let Some(value) = tier.or(plan) {
        report.signed_in = true;
        report.label = if value.to_lowercase().starts_with("devin") {
            value
        } else {
            format!("Devin · {value}")
        };
    }
    if report.windows.is_empty() && report.signed_in {
        report.error = Some(if auth_status_failed {
            "Failed to read Devin CLI status, and local limit cache not found.".to_string()
        } else {
            "Devin local limit cache not found — run Devin CLI to refresh the status.".to_string()
        });
    }
    report
}

pub async fn fetch_codex_quota(settings: &AppSettings) -> AccountQuotaReport {
    let now = Utc::now().to_rfc3339();
    let mut report = AccountQuotaReport {
        account_key: "codex".to_string(),
        provider: "codex".to_string(),
        label: "Codex (ChatGPT)".to_string(),
        email: None,
        signed_in: false,
        windows: Vec::new(),
        error: None,
        verification_url: None,
        checked_at: now,
    };

    let Some(exe) = resolve_runtime_executable("codex", &["codex"], settings.codex_path.as_deref()) else {
        report.error = Some("codex CLI not found".to_string());
        return report;
    };

    let args = vec!["app-server".into(), "--listen".into(), "stdio://".into()];
    let mut cmd = spawn_hidden_cmd(&exe, &args, &[]);
    let proxy = crate::net::resolve_provider_proxy(
        "codex",
        &settings.provider_proxies,
        settings.proxy_url.as_deref(),
    )
    .map(str::to_string);
    crate::net::apply_proxy_env(&mut cmd, proxy.as_deref(), &std::collections::HashMap::new());
    let Ok(mut child) = cmd.spawn() else {
        report.error = Some("Failed to launch codex app-server".to_string());
        return report;
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill().await;
        return report;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        return report;
    };
    let mut reader = BufReader::new(stdout).lines();

    async fn send_codex_rpc(stdin: &mut tokio::process::ChildStdin, id: u64, method: &str, params: Value) -> std::io::Result<()> {
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        stdin.write_all(line.as_bytes()).await
    }

    let res = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        send_codex_rpc(
            &mut stdin,
            1,
            "initialize",
            json!({
                "clientInfo": { "name": "ai-proxy-desktop", "title": "AI Proxy", "version": "0.1.0" },
                "capabilities": { "experimentalApi": true }
            }),
        )
        .await
        .map_err(|e| e.to_string())?;

        // Wait id=1
        while let Ok(Some(line)) = reader.next_line().await {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("id").and_then(|x| x.as_u64()) == Some(1) {
                    break;
                }
            }
        }

        send_codex_rpc(&mut stdin, 2, "account/read", json!({})).await.map_err(|e| e.to_string())?;
        send_codex_rpc(&mut stdin, 3, "account/rateLimits/read", json!({})).await.map_err(|e| e.to_string())?;

        let mut got_acc = false;
        let mut got_rl = false;
        while let Ok(Some(line)) = reader.next_line().await {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                let id = v.get("id").and_then(|x| x.as_u64());
                if id == Some(2) {
                    got_acc = true;
                    if let Some(acc) = v.get("result").and_then(|r| r.get("account")) {
                        report.signed_in = true;
                        report.email = acc.get("email").and_then(|e| e.as_str()).map(|s| s.to_string());
                    }
                } else if id == Some(3) {
                    got_rl = true;
                    if let Some(rl) = v.get("result").and_then(|r| r.get("rateLimits")) {
                        for (w_key, w_label) in [("primary", "5-hour window"), ("secondary", "Weekly limit")] {
                            if let Some(win) = rl.get(w_key).filter(|x| !x.is_null()) {
                                let used = win.get("usedPercent").and_then(|x| x.as_f64()).unwrap_or(0.0);
                                let rem = (100.0 - used).clamp(0.0, 100.0);
                                let mins = win.get("windowDurationMins").and_then(|x| x.as_u64());
                                let label = mins
                                    .map(|m| crate::usage_api::window_label(Some(m)))
                                    .unwrap_or_else(|| w_label.to_string());
                                let resets = win.get("resetsAt").and_then(|x| x.as_i64()).and_then(|ts| {
                                    chrono::DateTime::from_timestamp(ts, 0).map(|dt| dt.to_rfc3339())
                                });
                                report.windows.push(QuotaWindowInfo {
                                    label,
                                    used_percent: (used * 10.0).round() / 10.0,
                                    remaining_percent: (rem * 10.0).round() / 10.0,
                                    resets_at: resets,
                                    window_minutes: mins,
                                    models: Vec::new(),
                                });
                            }
                        }
                    }
                }
                if got_acc && got_rl {
                    break;
                }
            }
        }
        Ok::<(), String>(())
    })
    .await;

    let _ = child.kill().await;
    if let Err(_) = res {
        report.error = Some("Codex limits read timeout".to_string());
    }
    report
}

/// Reads Grok limits via the `_x.ai/billing` ACP extension (like in OpenBot):
/// the CLI itself refreshes the OAuth token via `refresh_token` and uses its own transport.
/// Returns `(windows, email, subscription_tier)`.
pub async fn fetch_grok_quota_acp(
    settings: &AppSettings,
    env_overrides: &HashMap<String, Option<String>>,
    proxy: Option<&str>,
) -> Result<(Vec<QuotaWindowInfo>, Option<String>, Option<String>), String> {
    let exe = resolve_runtime_executable("grok", &["grok"], settings.grok_path.as_deref())
        .ok_or_else(|| "grok CLI not found".to_string())?;

    let args = vec!["--no-auto-update".into(), "agent".into(), "stdio".into()];
    let mut cmd = spawn_hidden_cmd(&exe, &args, &[]);
    crate::net::apply_proxy_env(&mut cmd, proxy, env_overrides);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch grok agent stdio: {e}"))?;

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill().await;
        return Err("Failed to open stdin of the grok process".to_string());
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        return Err("Failed to open stdout of the grok process".to_string());
    };
    let _stderr_task = child.stderr.take().map(drain_stderr);
    let mut reader = BufReader::new(stdout).lines();

    async fn send_rpc(stdin: &mut tokio::process::ChildStdin, id: u64, method: &str, params: Value) -> Result<(), String> {
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        stdin.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())
    }

    async fn read_response(
        reader: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        target_id: u64,
    ) -> Result<Value, String> {
        while let Ok(Some(line)) = reader.next_line().await {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v.get("id").and_then(|x| x.as_u64()) == Some(target_id) {
                    if let Some(err) = v.get("error") {
                        let msg = err
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("ACP error");
                        return Err(msg.to_string());
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
            }
        }
        Err("The grok process exited before responding".to_string())
    }

    let res = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        send_rpc(
            &mut stdin,
            1,
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
        )
        .await?;
        let _ = read_response(&mut reader, 1).await?;

        send_rpc(
            &mut stdin,
            2,
            "authenticate",
            json!({ "methodId": "cached_token" }),
        )
        .await?;
        let auth_res = read_response(&mut reader, 2).await?;
        let email = auth_res
            .pointer("/_meta/email")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut tier = auth_res
            .pointer("/_meta/subscription_tier")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        send_rpc(&mut stdin, 3, "_x.ai/billing", json!({})).await?;
        let billing_res = read_response(&mut reader, 3).await?;
        if tier.is_none() {
            tier = billing_res
                .get("subscription_tier")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        let windows = crate::usage_api::parse_grok_billing(&billing_res);
        if windows.is_empty() {
            // An account without a subscription returns empty billing — that's an honest status
            // «Free», not a failure: we don't show a fake «token expired».
            if tier.as_deref().map(|t| t.eq_ignore_ascii_case("free")).unwrap_or(false) {
                return Ok((Vec::new(), email, tier));
            }
            return Err("Grok ACP _x.ai/billing returned no limits data.".to_string());
        }
        Ok((windows, email, tier))
    })
    .await;

    let _ = child.kill().await;
    match res {
        Ok(inner) => inner,
        Err(_) => Err("Timeout reading Grok limits via ACP".to_string()),
    }
}

/// Drains a child stderr pipe into a bounded tail buffer. If stderr is piped
/// but never read, a chatty CLI fills the OS pipe buffer and blocks on write,
/// which deadlocks the whole login handshake.
fn drain_stderr(mut stderr: tokio::process::ChildStderr) -> tokio::task::JoinHandle<Vec<u8>> {
    tokio::spawn(async move {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 8192 {
                        let cut = buf.len() - 8192;
                        buf.drain(..cut);
                    }
                }
            }
        }
        buf
    })
}

fn stderr_tail(buf: &[u8]) -> String {
    let text = String::from_utf8_lossy(buf);
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let start = tail.len().saturating_sub(4);
    tail[start..].join(" | ")
}

pub async fn run_acp_authenticate(
    exe: &str,
    args: &[String],
    envs: &[(&str, &str)],
    method_id: &str,
) -> Result<String, String> {
    let mut cmd = spawn_hidden_cmd(exe, args, envs);
    cmd.env_remove("AGY_CLI_NONINTERACTIVE_HEADLESS");
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("No stdin")?;
    let stdout = child.stdout.take().ok_or("No stdout")?;
    let stderr_task = child.stderr.take().map(drain_stderr);
    let mut reader = BufReader::new(stdout).lines();

    let init_line = format!(
        "{}\n",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
                "clientInfo": { "name": "ai-proxy-desktop", "title": "AI Proxy", "version": "0.1.0" }
            }
        })
    );
    stdin.write_all(init_line.as_bytes()).await.map_err(|e| e.to_string())?;

    let mut auth_sent = false;
    let res = tokio::time::timeout(std::time::Duration::from_secs(180), async {
        // Fast-fail when the CLI never answers `initialize`: wrong binary,
        // wrong args, or a CLI that prints usage instead of speaking ACP.
        let init_deadline = tokio::time::sleep(std::time::Duration::from_secs(20));
        tokio::pin!(init_deadline);
        let mut init_answered = false;
        loop {
            let line = tokio::select! {
                line = reader.next_line() => line,
                _ = &mut init_deadline, if !init_answered => {
                    return Err("CLI didn't respond to initialize in 20s — check the installation".to_string());
                }
            };
            let Ok(Some(line)) = line else {
                return Err("The authorization process exited before confirmation".to_string());
            };
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                let id = v.get("id").and_then(|x| x.as_u64());
                if id == Some(1) && !auth_sent {
                    init_answered = true;
                    // Empty method_id means auto: pick the first method the agent
                    // advertises in its initialize response. Agents without any
                    // auth methods (already signed in or keyless) fail fast here
                    // instead of hanging on a meaningless authenticate call.
                    let picked = if method_id.is_empty() {
                        v.pointer("/result/authMethods")
                            .and_then(|m| m.as_array())
                            .and_then(|arr| arr.first())
                            .and_then(|m| m.get("id"))
                            .and_then(|i| i.as_str())
                            .map(|s| s.to_string())
                    } else {
                        Some(method_id.to_string())
                    };
                    let Some(picked) = picked else {
                        return Err("The agent didn't report authorization methods — sign in manually via its CLI".to_string());
                    };
                    auth_sent = true;
                    let auth_line = format!(
                        "{}\n",
                        json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "authenticate",
                            "params": { "methodId": picked }
                        })
                    );
                    stdin.write_all(auth_line.as_bytes()).await.map_err(|e| e.to_string())?;
                } else if id == Some(2) {
                    if let Some(err) = v.get("error") {
                        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("Auth failed");
                        return Err(msg.to_string());
                    }
                    return Ok("Вход выполнен".to_string());
                }
            }
        }
    })
    .await;

    let _ = child.kill().await;
    let stderr_buf = if let Some(task) = stderr_task {
        task.await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let with_tail = |msg: String| {
        let tail = stderr_tail(&stderr_buf);
        if tail.is_empty() {
            msg
        } else {
            format!("{msg}. stderr: {tail}")
        }
    };
    match res {
        Ok(Err(msg)) => Err(with_tail(msg)),
        Ok(inner) => inner,
        Err(_) => Err(with_tail("Login wait timeout expired (180s)".to_string())),
    }
}

#[cfg(target_os = "windows")]
fn quoted_args(exe: &str, args: &[String]) -> String {
    std::iter::once(exe.to_string())
        .chain(args.iter().cloned())
        .map(|a| format!("\"{}\"", a.replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(target_os = "windows")]
fn windows_interactive_login_tail(exe: &str, args: &[String]) -> String {
    format!("start \"AI Proxy — login\" cmd.exe /K \"{}\"", quoted_args(exe, args))
}

pub async fn run_cli_login_interactive<F>(
    exe: &str,
    args: &[String],
    envs: &[(&str, &str)],
    verify: F,
) -> Result<String, String>
where
    F: Fn() -> bool,
{
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        let mut cmd = std::process::Command::new("cmd.exe");
        let line = windows_interactive_login_tail(exe, args);
        cmd.arg("/C");
        cmd.raw_arg(&line);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        cmd.spawn().map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = spawn_hidden_cmd(exe, args, envs);
        cmd.spawn().map_err(|e| e.to_string())?;
    }

    for _ in 0..90 {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        if verify() {
            return Ok("Вход выполнен и подтверждён".to_string());
        }
    }
    Err("Вход не подтверждён: файл авторизации не появился за 3 минуты. Завершите вход в открытом окне терминала и повторите.".to_string())
}

pub async fn run_cli_login_command(
    exe: &str,
    args: &[String],
    envs: &[(&str, &str)],
) -> Result<String, String> {
    let mut cmd = spawn_hidden_cmd(exe, args, envs);
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    let output = tokio::time::timeout(std::time::Duration::from_secs(180), child.wait_with_output())
        .await
        .map_err(|_| "CLI login wait timeout expired (180s)".to_string())?
        .map_err(|e| e.to_string())?;

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .trim()
    .to_string();

    if output.status.success() {
        Ok(if combined.is_empty() {
            "Login command executed".to_string()
        } else {
            combined
        })
    } else {
        Err(if combined.is_empty() {
            format!("Login error (code {:?})", output.status.code())
        } else {
            combined
        })
    }
}

fn auth_file_has_token(path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    fn contains_nonempty_string(v: &Value, depth: u8) -> bool {
        if depth == 0 {
            return false;
        }
        match v {
            Value::String(s) => !s.trim().is_empty(),
            Value::Object(m) => m.values().any(|x| contains_nonempty_string(x, depth - 1)),
            Value::Array(a) => a.iter().any(|x| contains_nonempty_string(x, depth - 1)),
            _ => false,
        }
    }
    contains_nonempty_string(&value, 4)
}

pub fn check_simple_auth_status(settings: &AppSettings) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    let home = dirs::home_dir().unwrap_or_default();
    let appdata = crate::discovery::openbot_app_data_dir();

    map.insert("codex".into(), auth_file_has_token(&home.join(".codex").join("auth.json")));
    map.insert("grok".into(), auth_file_has_token(&home.join(".grok").join("auth.json")) || settings.xai_api_key.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false));
    map.insert("devin".into(), appdata.join("devin").join("credentials.toml").exists() || home.join(".local").join("share").join("devin").join("credentials.toml").exists());
    map.insert("copilot".into(), home.join(".copilot").join("config.json").exists());
    map.insert("mistral".into(), home.join(".vibe").join(".env").exists() || home.join(".vibe").join("config.toml").exists());
    map
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn antigravity_usage_json_maps_groups_and_skips_disabled() {
        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon","buckets":[
                {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.5,"reset_time":"2026-12-21T21:58:19Z"},
                {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"2026-12-16T20:37:00Z"}
            ]},
            {"name":"Claude and GPT models","buckets":[
                {"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-21T22:35:51Z"},
                {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","disabled":true,"remaining_fraction":1}
            ]}
        ]}}}"#;
        let windows = parse_antigravity_usage_json(raw).expect("parsed usage");
        assert_eq!(windows.len(), 3, "disabled bucket must be skipped");
        let weekly = &windows[0];
        assert_eq!(weekly.label, "Gemini Models · Weekly Limit Remaining");
        assert_eq!(weekly.remaining_percent, 50.0);
        assert_eq!(weekly.used_percent, 50.0);
        assert_eq!(weekly.window_minutes, Some(10_080));
        assert_eq!(weekly.resets_at.as_deref(), Some("2026-12-21T21:58:19Z"));
        assert_eq!(weekly.models, vec!["Gemini 4 Neon".to_string(), "Gemini 4 Carbon".to_string()]);
        assert_eq!(windows[1].window_minutes, Some(300));
        assert_eq!(windows[2].remaining_percent, 0.0);
        assert!(parse_antigravity_usage_json("not json").is_none());
    }

    #[test]
    fn interactive_login_tail_keeps_start_title_and_command_quoted() {
        let tail = windows_interactive_login_tail(
            r"C:\Program Files\Example CLI\agent.exe",
            &["login".to_string(), "arg with space".to_string()],
        );
        assert_eq!(
            tail,
            format!("start \"AI Proxy — login\" cmd.exe /K \"\"C:\\Program Files\\Example CLI\\agent.exe\" \"login\" \"arg with space\"\"")
        );
        assert!(!tail.contains("\\\"AI Proxy"));
    }
}

