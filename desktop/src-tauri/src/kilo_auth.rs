//! Kilo Gateway device authorization flow — pure HTTP, no terminal needed.
//!
//! Protocol reverse-engineered from the open-source Kilo CLI
//! (github.com/Kilo-Org/kilocode, packages/kilo-gateway/src/auth):
//! 1. POST api.kilo.ai/api/device-auth/codes → { code, verificationUrl, expiresIn }
//! 2. User opens verificationUrl in a browser and enters the code
//! 3. GET api.kilo.ai/api/device-auth/codes/{code} every 3s:
//!    202 pending / 403 denied / 410 expired / 200 { status: "approved", token, userEmail }
//! 4. Credentials are stored in ~/.local/share/kilo/auth.json in the exact
//!    format the Kilo CLI reads, so the CLI picks them up without any terminal login.

use serde_json::{json, Value};
use std::path::PathBuf;

const KILO_API_BASE: &str = "https://api.kilo.ai";
/// Kilo CLI stores one token valid for a year; mirror that.
const TOKEN_TTL_MS: u64 = 365 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
pub struct DeviceAuthInitiate {
    /// Long device code — the polling key, never shown to the user.
    pub code: String,
    /// Short human-readable code (e.g. "YJT5-KNCN") the user enters on the
    /// verification page. Falls back to the long code when absent.
    pub user_code: String,
    pub verification_url: String,
    pub expires_in: u64,
}

#[derive(Debug)]
pub enum DevicePollOutcome {
    Pending,
    Denied,
    Expired,
    Approved { token: String, email: Option<String> },
}

#[derive(Debug, Clone)]
pub struct KiloStoredAuth {
    pub present: bool,
    pub expired: bool,
}

#[derive(Debug, Clone)]
pub struct KiloProfile {
    pub email: Option<String>,
    pub default_org_id: Option<String>,
}

/// Detects whether a custom ACP agent command line is the Kilo CLI
/// (`@kilocode/cli` npm package or a `kilo`/`kilocode` binary).
pub fn is_kilo_agent(command: &str, args: &[String]) -> bool {
    let cmd_base = command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .to_lowercase();
    if cmd_base == "kilo" || cmd_base == "kilocode" {
        return true;
    }
    args.iter().any(|a| a.contains("@kilocode/cli"))
}

pub fn auth_json_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".local")
        .join("share")
        .join("kilo")
        .join("auth.json")
}

pub async fn initiate_device_auth(client: &reqwest::Client) -> Result<DeviceAuthInitiate, String> {
    let resp = client
        .post(format!("{KILO_API_BASE}/api/device-auth/codes"))
        .header("Content-Type", "application/json")
        .body("{}")
        .send()
        .await
        .map_err(|e| format!("Could not reach Kilo: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 429 {
        return Err("Too many pending authorization requests — try again later".to_string());
    }
    if !status.is_success() {
        return Err(format!("Kilo rejected the authorization request (HTTP {status})"));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let code = data
        .get("code")
        .and_then(|v| v.as_str())
        .ok_or("Kilo returned a response without an authorization code")?
        .to_string();
    let verification_url = data
        .get("verificationUrl")
        .or_else(|| data.get("verification_url"))
        .and_then(|v| v.as_str())
        .ok_or("Kilo returned a response without a confirmation link")?
        .to_string();
    let expires_in = data
        .get("expiresIn")
        .or_else(|| data.get("expires_in"))
        .and_then(|v| v.as_u64())
        .unwrap_or(600);
    let user_code = data
        .get("user_code")
        .or_else(|| data.get("userCode"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| code.clone());
    Ok(DeviceAuthInitiate {
        code,
        user_code,
        verification_url,
        expires_in,
    })
}

pub async fn poll_device_auth(client: &reqwest::Client, code: &str) -> Result<DevicePollOutcome, String> {
    let resp = client
        .get(format!("{KILO_API_BASE}/api/device-auth/codes/{code}"))
        .send()
        .await
        .map_err(|e| format!("Network error while checking authorization: {e}"))?;
    match resp.status().as_u16() {
        202 => return Ok(DevicePollOutcome::Pending),
        403 => return Ok(DevicePollOutcome::Denied),
        410 => return Ok(DevicePollOutcome::Expired),
        s if !(200..300).contains(&s) => {
            return Err(format!("Kilo returned HTTP {s} during the authorization check"));
        }
        _ => {}
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    if data.get("status").and_then(|v| v.as_str()) == Some("approved") {
        let token = data
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or("Kilo confirmed the login but returned no token")?
            .to_string();
        let email = data
            .get("userEmail")
            .or_else(|| data.get("user_email"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        return Ok(DevicePollOutcome::Approved { token, email });
    }
    Ok(DevicePollOutcome::Pending)
}

/// Reads the stored Kilo auth entry without exposing the token.
pub fn read_stored_auth() -> KiloStoredAuth {
    read_stored_auth_at(&auth_json_path())
}

/// Internal: the stored token itself, for validation against the profile API.
/// Never leaves the backend process — nothing of it is logged or emitted.
pub(crate) fn read_stored_token() -> Option<String> {
    let raw = std::fs::read_to_string(auth_json_path()).ok()?;
    let value = serde_json::from_str::<Value>(&raw).ok()?;
    let entry = value.get("kilo")?;
    entry
        .get("access")
        .or_else(|| entry.get("key"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Removes the Kilo entry from auth.json, preserving other providers.
/// Returns false when there was nothing to remove.
pub fn remove_credentials() -> Result<bool, String> {
    let path = auth_json_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Ok(false);
    };
    let Ok(mut root) = serde_json::from_str::<Value>(&raw) else {
        return Ok(false);
    };
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    if obj.remove("kilo").is_none() {
        return Ok(false);
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(true)
}

fn read_stored_auth_at(path: &PathBuf) -> KiloStoredAuth {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return KiloStoredAuth { present: false, expired: false };
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return KiloStoredAuth { present: false, expired: false };
    };
    let Some(entry) = value.get("kilo") else {
        return KiloStoredAuth { present: false, expired: false };
    };
    let has_token = entry
        .get("access")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || entry
            .get("key")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
    if !has_token {
        return KiloStoredAuth { present: false, expired: false };
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let expired = entry
        .get("expires")
        .and_then(|v| v.as_u64())
        .map(|exp| exp <= now_ms)
        .unwrap_or(false);
    KiloStoredAuth { present: true, expired }
}

/// Merges the Kilo oauth entry into ~/.local/share/kilo/auth.json, preserving
/// any other providers the CLI stored there. Atomic write via temp + rename.
pub fn write_credentials(token: &str, account_id: Option<&str>) -> Result<(), String> {
    write_credentials_at(&auth_json_path(), token, account_id)
}

fn write_credentials_at(path: &PathBuf, token: &str, account_id: Option<&str>) -> Result<(), String> {
    let mut root = match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({})),
        Err(_) => json!({}),
    };
    if !root.is_object() {
        root = json!({});
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let mut entry = json!({
        "type": "oauth",
        "access": token,
        "refresh": token,
        "expires": now_ms + TOKEN_TTL_MS,
    });
    if let Some(org) = account_id.filter(|s| !s.trim().is_empty()) {
        entry["accountId"] = json!(org);
    }
    root["kilo"] = entry;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Validates a token against the Kilo profile endpoint and resolves the
/// login-time default organization exactly like the CLI does: the cloud's
/// selected org when valid, the first org when there is no personal account,
/// otherwise a personal account (None).
pub async fn fetch_profile(client: &reqwest::Client, token: &str) -> Result<KiloProfile, String> {
    let resp = client
        .get(format!("{KILO_API_BASE}/api/profile"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| format!("Network error while reading the Kilo profile: {e}"))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err("Kilo token is invalid or revoked".to_string());
    }
    if !status.is_success() {
        return Err(format!("Kilo returned HTTP {status} while reading the profile"));
    }
    let data: Value = resp.json().await.map_err(|e| e.to_string())?;
    let email = data
        .get("user")
        .and_then(|u| u.get("email"))
        .or_else(|| data.get("email"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let orgs: Vec<&str> = data
        .get("organizations")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|o| o.get("id").and_then(|i| i.as_str()))
                .collect()
        })
        .unwrap_or_default();
    let selected = data
        .get("selectedOrganizationId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let has_personal = data.get("hasPersonalAccount").and_then(|v| v.as_bool());
    let selected_valid = selected.filter(|sel| orgs.contains(sel));
    let default_org = selected_valid
        .map(|s| s.to_string())
        .or_else(|| {
            if has_personal == Some(false) {
                orgs.first().map(|s| s.to_string())
            } else {
                None
            }
        });
    Ok(KiloProfile {
        email,
        default_org_id: default_org,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_kilo_agent_commands() {
        assert!(is_kilo_agent("kilo", &[]));
        assert!(is_kilo_agent("kilocode", &[]));
        assert!(is_kilo_agent("kilo.exe", &[]));
        assert!(is_kilo_agent("C:\\tools\\kilo.cmd", &[]));
        assert!(is_kilo_agent(
            "npx",
            &["-y".into(), "@kilocode/cli@7.8.32".into(), "acp".into()]
        ));
        assert!(!is_kilo_agent("npx", &["-y".into(), "opencode-ai".into()]));
        assert!(!is_kilo_agent("devin", &["acp".into()]));
    }

    #[test]
    fn write_credentials_merges_and_preserves_other_providers() {
        let dir = std::env::temp_dir().join(format!("aipx-kilo-auth-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auth.json");
        std::fs::write(
            &path,
            r#"{ "openrouter": { "type": "api", "key": "x" }, "kilo": { "type": "oauth", "access": "old", "refresh": "old", "expires": 1 } }"#,
        )
        .unwrap();

        write_credentials_at(&path, "new-token", Some("org-1")).unwrap();

        let parsed: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["openrouter"]["key"], "x");
        assert_eq!(parsed["kilo"]["access"], "new-token");
        assert_eq!(parsed["kilo"]["type"], "oauth");
        assert_eq!(parsed["kilo"]["accountId"], "org-1");
        assert!(parsed["kilo"]["expires"].as_u64().unwrap() > 1);

        let stored = read_stored_auth_at(&path);
        assert!(stored.present);
        assert!(!stored.expired);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_credentials_creates_file_and_dirs() {
        let dir = std::env::temp_dir().join(format!("aipx-kilo-auth-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("nested").join("auth.json");
        write_credentials_at(&path, "tok", None).unwrap();
        let parsed: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["kilo"]["access"], "tok");
        assert!(parsed["kilo"].get("accountId").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_stored_auth_handles_missing_and_expired() {
        let dir = std::env::temp_dir().join(format!("aipx-kilo-auth-test-{}", uuid::Uuid::new_v4()));
        let missing = dir.join("nope.json");
        assert!(!read_stored_auth_at(&missing).present);

        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auth.json");
        std::fs::write(&path, r#"{ "kilo": { "type": "oauth", "access": "x", "refresh": "x", "expires": 1 } }"#).unwrap();
        let stored = read_stored_auth_at(&path);
        assert!(stored.present);
        assert!(stored.expired);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
