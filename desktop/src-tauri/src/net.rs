use crate::types::{ExternalProviderConfig, ProxyMode};
use std::time::Duration;

/// Builds a reqwest client with an explicit proxy (or without one).
/// An empty proxy string is treated as no proxy.
pub fn build_client(proxy_url: Option<&str>, timeout: Option<Duration>, spoof_seed: Option<&str>) -> Result<reqwest::Client, String> {
    // Proxy usage is explicit in this application. In particular, "disabled"
    // must mean direct even when Windows/VPN software configures a system proxy.
    // When UA spoofing is enabled, it must not be handed to the app and must stay stable
    // for a specific account key — rotating on every request would be a bot signal.
    let ua = spoof_seed
        .map(spoofed_user_agent)
        .unwrap_or_else(|| "AI-Proxy-Desktop".to_string());
    let mut builder = reqwest::Client::builder()
        .user_agent(ua)
        .no_proxy();
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if let Some(url) = proxy_url.and_then(normalize_proxy_url) {
        let proxy = reqwest::Proxy::all(&url)
            .map_err(|e| format!("Invalid proxy address «{url}»: {e}"))?
            .no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1"));
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|e| format!("Failed to create the HTTP client: {e}"))
}

/// Effective proxy for a specific external provider:
/// inherit — global from settings, disabled — direct, custom — own address.
pub fn effective_proxy_for<'a>(
    provider: &'a ExternalProviderConfig,
    global: Option<&'a str>,
) -> Option<&'a str> {
    match provider.proxy_mode {
        ProxyMode::Inherit => global.map(str::trim).filter(|u| !u.is_empty()),
        ProxyMode::Disabled => None,
        ProxyMode::Custom => provider.proxy_url.as_deref().map(str::trim).filter(|u| !u.is_empty()),
    }
}

/// Normalizes the base_url of an OpenAI-compatible API: strips trailing slashes,
/// adds /v1 if the path is empty (a common input mistake) and removes
/// the endpoint if the user pasted it into the base URL field.
///
/// The latter matters: the client appends the path itself (`{base}/chat/completions`,
/// `{base}/messages`, `{base}/models`). A baked-in `…/v1/chat/completions` gave
/// `…/v1/chat/completions/chat/completions` → 404, and `{base}/models` —
/// `…/v1/chat/completions/models`, which made the catalog fall back to manual models.
pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Empty base URL".to_string());
    }
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err(format!("Base URL must start with http:// or https://: «{trimmed}»"));
    }
    let normalized = strip_endpoint_suffix(trimmed);
    let without_scheme = normalized.split_once("://").map(|(_, rest)| rest).unwrap_or("");
    let has_path = without_scheme.contains('/');
    if has_path {
        Ok(normalized.to_string())
    } else {
        Ok(format!("{normalized}/v1"))
    }
}

/// Strips the known endpoint suffix that the client appends itself.
/// Path with other segments (proxy gateway, region) is left untouched.
fn strip_endpoint_suffix(base: &str) -> &str {
    const SUFFIXES: [&str; 5] = [
        "/chat/completions",
        "/completions",
        "/messages",
        "/responses",
        "/models",
    ];
    for suffix in SUFFIXES {
        if let Some(head) = base.strip_suffix(suffix) {
            let head = head.trim_end_matches('/');
            if !head.is_empty() {
                return head;
            }
        }
    }
    base
}


/// One level of proxy override: either answers definitively
/// (disabled → direct, custom with an address → that address), or defers
/// the decision further down the chain (inherit or custom with an empty address).
fn proxy_level_answer<'a>(cfg: &'a crate::types::ProviderProxyConfig) -> Option<Option<&'a str>> {
    match cfg.mode {
        crate::types::ProxyMode::Disabled => Some(None),
        crate::types::ProxyMode::Custom => cfg
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(Some),
        crate::types::ProxyMode::Inherit => None,
    }
}

/// Effective proxy by backend key, chain:
/// account override (antigravity:abc) → provider override
/// (antigravity) → global proxy → direct.
pub fn resolve_provider_proxy<'a>(
    provider_key: &str,
    overrides: &'a std::collections::HashMap<String, crate::types::ProviderProxyConfig>,
    global: Option<&'a str>,
) -> Option<&'a str> {
    let provider_part = provider_key.split(':').next().unwrap_or(provider_key);
    let account_scoped = provider_part.len() != provider_key.len();
    if account_scoped {
        if let Some(cfg) = overrides.get(provider_key) {
            if let Some(answer) = proxy_level_answer(cfg) {
                return answer;
            }
        }
    }
    if let Some(cfg) = overrides.get(provider_part) {
        if let Some(answer) = proxy_level_answer(cfg) {
            return answer;
        }
    }
    global.map(str::trim).filter(|u| !u.is_empty())
}

/// Whether identifier spoofing is enabled for the backend key.
/// Same chain as the proxy: account → provider → disabled.
/// Inherit at any level defers the decision further down.
pub fn resolve_identity_mode(
    provider_key: &str,
    overrides: &std::collections::HashMap<String, crate::types::ProviderProxyConfig>,
) -> bool {
    use crate::types::IdentityMode;
    let provider_part = provider_key.split(':').next().unwrap_or(provider_key);
    let account_scoped = provider_part.len() != provider_key.len();
    let decided = |cfg: &crate::types::ProviderProxyConfig| -> Option<bool> {
        match cfg.identity_mode {
            IdentityMode::Enabled => Some(true),
            IdentityMode::Disabled => Some(false),
            IdentityMode::Inherit => None,
        }
    };
    if account_scoped {
        if let Some(cfg) = overrides.get(provider_key) {
            if let Some(v) = decided(cfg) {
                return v;
            }
        }
    }
    if let Some(cfg) = overrides.get(provider_part) {
        if let Some(v) = decided(cfg) {
            return v;
        }
    }
    false
}

/// A plausible User-Agent, stable for the key, instead of «AI-Proxy-Desktop».
/// Determinism matters: rotating UA on every request is itself a bot signal,
/// whereas the real client's fingerprint is stable. Different accounts get
/// different UA thanks to the seed from the backend key.
pub fn spoofed_user_agent(seed: &str) -> String {
    // FNV-1a — sufficient for uniform selection, without external dependencies.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in seed.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let chrome_major = 120 + (h % 12) as u32;
    let chrome_build = 5000 + ((h >> 8) % 1300) as u32;
    let safari_patch = (h >> 20) % 500;
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{chrome_major}.0.{chrome_build}.{safari_patch} Safari/537.36"
    )
}

/// Detects provider geo-block signatures in upstream error text. These are
/// the exact phrases Google and OpenAI return when the account region or the
/// request IP is not served (the common case for RU users without a proxy).
pub fn is_geo_block_error(message: &str) -> bool {
    let m = message.to_lowercase();
    (m.contains("user location is not supported") && m.contains("api use"))
        || m.contains("unsupported_country_region_territory")
        || (m.contains("failed_precondition") && m.contains("location"))
        || m.contains("unsupported country, region, or territory")
        || m.contains("country, region, or territory not supported")
        || m.contains("service is not available in your region")
}

/// Provider hosts worth probing when validating a proxy for a specific
/// provider. Reachability is what matters: any non-5xx response proves the
/// host is reachable through the proxy, and a geo-block body is detected
/// explicitly even when the status is 200/4xx. Hosts verified against vendor
/// docs and the CLIs' own configurations (2026-11).
pub fn provider_probe_url(provider_key: &str) -> Option<&'static str> {
    let key = provider_key.split(':').next().unwrap_or(provider_key);
    match key {
        "antigravity" | "gemini" => Some("https://cloudcode-pa.googleapis.com/"),
        "codex" | "openai" => Some("https://api.openai.com/v1/models"),
        "claude" | "anthropic" => Some("https://api.anthropic.com/v1/models"),
        "grok" | "xai" => Some("https://api.x.ai/v1/models"),
        "copilot" | "github" => Some("https://api.githubcopilot.com/"),
        "kimi" => Some("https://api.kimi.com/"),
        "mistral" => Some("https://api.mistral.ai/"),
        "devin" => Some("https://api.devin.ai/"),
        "opencode" => Some("https://opencode.ai/zen/v1/models"),
        "kilo" | "kilocode" => Some("https://api.kilo.ai/"),
        "hermes" | "nous" => Some("https://inference-api.nousresearch.com/v1/models"),
        "cursor" => Some("https://api2.cursor.sh/"),
        "cline" => Some("https://api.cline.bot/"),
        _ => None,
    }
}

/// Sets HTTP(S)_PROXY for the child process if a global proxy is specified
/// and the user did not explicitly override these variables in the backend config.
/// Local addresses always go directly via NO_PROXY.
/// Proxy address in a format understood by HTTP clients and the CLI.
///
/// Users often insert strings like `user:pass@host:port` without a scheme.
/// Without `http://` such a URL is parsed with scheme `user`, and Node/reqwest go
/// to resolve the host as a login — hence `getaddrinfo ENOTFOUND <login>` and the
/// silent provider through the proxy.
pub fn normalize_proxy_url(raw: &str) -> Option<String> {
    // Trailing slash is trimmed: proxy env variables are written as a bare address,
    // and `http://host:port/` in HTTP_PROXY looks like a different proxy in the logs.
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let has_scheme = trimmed
        .split_once("://")
        .map(|(scheme, _)| {
            !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        })
        .unwrap_or(false);
    Some(if has_scheme {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    })
}

pub fn apply_proxy_env(
    cmd: &mut tokio::process::Command,
    proxy_url: Option<&str>,
    env_overrides: &std::collections::HashMap<String, Option<String>>,
) {
    let Some(url) = proxy_url.and_then(normalize_proxy_url) else {
        return;
    };
    let overridden = |name: &str| {
        env_overrides.keys().any(|k| k.eq_ignore_ascii_case(name))
    };
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
        if !overridden(key) {
            cmd.env(key, &url);
        }
    }
    if !overridden("NO_PROXY") {
        cmd.env("NO_PROXY", "localhost,127.0.0.1,::1");
        cmd.env("no_proxy", "localhost,127.0.0.1,::1");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geo_block_signatures_detected() {
        assert!(is_geo_block_error("FAILED_PRECONDITION (code 400): User location is not supported for the API use."));
        assert!(is_geo_block_error(r##"{"error":{"code":"unsupported_country_region_territory"}}"##));
        assert!(is_geo_block_error("You are accessing the API from an unsupported country, region, or territory"));
        assert!(!is_geo_block_error("rate limit exceeded"));
        assert!(!is_geo_block_error("individual quota reached"));
        assert!(!is_geo_block_error(""));
    }

    #[test]
    fn provider_probe_urls_cover_geo_blocked_providers() {
        assert_eq!(provider_probe_url("antigravity"), Some("https://cloudcode-pa.googleapis.com/"));
        assert_eq!(provider_probe_url("codex"), Some("https://api.openai.com/v1/models"));
        // account-suffixed keys fall back to the provider part
        assert_eq!(provider_probe_url("antigravity:abc123"), Some("https://cloudcode-pa.googleapis.com/"));
    }

    #[test]
    fn provider_probe_urls_cover_every_cli_provider() {
        for key in [
            "devin", "antigravity", "opencode", "grok", "codex", "copilot",
            "cursor", "cline", "mistral", "kimi", "hermes", "kilo",
        ] {
            assert!(provider_probe_url(key).is_some(), "probe url missing for {key}");
        }
        // custom ACP — a third-party unknown backend, nothing to try
        assert!(provider_probe_url("custom").is_none());
    }

    #[test]
    fn normalizes_base_urls() {
        assert_eq!(normalize_base_url("https://api.openai.com").unwrap(), "https://api.openai.com/v1");
        assert_eq!(
            normalize_base_url("https://openrouter.ai/api/v1/").unwrap(),
            "https://openrouter.ai/api/v1"
        );
        assert_eq!(
            normalize_base_url("http://localhost:11434/v1").unwrap(),
            "http://localhost:11434/v1"
        );
        assert!(normalize_base_url("api.openai.com").is_err());
        assert!(normalize_base_url("  ").is_err());
    }

    #[test]
    fn base_url_with_endpoint_suffix_does_not_double_the_path() {
        // Real case: NVIDIA Build was inserted as the full endpoint URL,
        // The client appended the path again and got a 404.
        for (raw, want) in [
            (
                "https://integrate.api.nvidia.com/v1/chat/completions",
                "https://integrate.api.nvidia.com/v1",
            ),
            ("https://api.openai.com/v1/chat/completions", "https://api.openai.com/v1"),
            ("https://api.anthropic.com/v1/messages", "https://api.anthropic.com/v1"),
            ("https://api.openai.com/v1/models", "https://api.openai.com/v1"),
            ("https://api.tokenrouter.com/v1/", "https://api.tokenrouter.com/v1"),
        ] {
            assert_eq!(normalize_base_url(raw).unwrap(), want, "for {raw}");
        }
        // Other paths (gateway, region) are not trimmed.
        assert_eq!(
            normalize_base_url("https://gw.example.com/openai/v1").unwrap(),
            "https://gw.example.com/openai/v1"
        );
    }

    #[test]
    fn proxy_url_gets_scheme_when_missing() {
        // Real case: the proxy was inserted as `user:pass@host:port` without a scheme;
        // Node parsed the login as the host → getaddrinfo ENOTFOUND, the provider stayed silent.
        assert_eq!(
            normalize_proxy_url("user:pass@45.38.107.97:6014").as_deref(),
            Some("http://user:pass@45.38.107.97:6014")
        );
        assert_eq!(
            normalize_proxy_url("http://user:pass@host:8080").as_deref(),
            Some("http://user:pass@host:8080")
        );
        assert_eq!(
            normalize_proxy_url("socks5://127.0.0.1:1080").as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(normalize_proxy_url("   "), None);
    }

    fn proxy_cfg(mode: crate::types::ProxyMode, url: Option<&str>) -> crate::types::ProviderProxyConfig {
        crate::types::ProviderProxyConfig {
            mode,
            proxy_url: url.map(str::to_string),
            identity_mode: crate::types::IdentityMode::Inherit,
        }
    }

    #[test]
    fn provider_proxy_resolution_priority_chain() {
        use crate::types::ProxyMode;
        let global = Some("http://global:8080");
        let empty: std::collections::HashMap<String, crate::types::ProviderProxyConfig> = Default::default();

        // No override at all -> global
        assert_eq!(resolve_provider_proxy("devin", &empty, global), global);
        // No override and no global -> direct
        assert_eq!(resolve_provider_proxy("devin", &empty, None), None);
        assert_eq!(resolve_provider_proxy("devin", &empty, Some("  ")), None);

        let mut overrides: std::collections::HashMap<String, crate::types::ProviderProxyConfig> = Default::default();
        // Inherit explicitly -> still global
        overrides.insert("devin".into(), proxy_cfg(ProxyMode::Inherit, None));
        assert_eq!(resolve_provider_proxy("devin", &overrides, global), global);

        // Disabled beats global
        overrides.insert("devin".into(), proxy_cfg(ProxyMode::Disabled, None));
        assert_eq!(resolve_provider_proxy("devin", &overrides, global), None);

        // Custom beats global
        overrides.insert("devin".into(), proxy_cfg(ProxyMode::Custom, Some("http://custom:1080")));
        assert_eq!(resolve_provider_proxy("devin", &overrides, global), Some("http://custom:1080"));

        // Custom with a blank url is an incomplete override, not intent to go direct:
        // fall back to global rather than silently bypassing it.
        overrides.insert("devin".into(), proxy_cfg(ProxyMode::Custom, Some("   ")));
        assert_eq!(resolve_provider_proxy("devin", &overrides, global), global);

        // Exact account-scoped key beats the provider-wide key
        overrides.insert("antigravity".into(), proxy_cfg(ProxyMode::Custom, Some("http://provider:1")));
        overrides.insert("antigravity:acc1".into(), proxy_cfg(ProxyMode::Custom, Some("http://account:2")));
        assert_eq!(
            resolve_provider_proxy("antigravity:acc1", &overrides, global),
            Some("http://account:2")
        );
        // Sibling account without its own override uses the provider-wide one
        assert_eq!(
            resolve_provider_proxy("antigravity:acc2", &overrides, global),
            Some("http://provider:1")
        );
    }

    #[test]
    fn account_level_deferral_falls_to_provider_not_global() {
        use crate::types::ProxyMode;
        let global = Some("http://global:8080");
        let mut overrides: std::collections::HashMap<String, crate::types::ProviderProxyConfig> = Default::default();
        overrides.insert("antigravity".into(), proxy_cfg(ProxyMode::Custom, Some("http://provider:1")));

        // Account marked Inherit must defer to the provider override, not skip to global.
        overrides.insert("antigravity:acc1".into(), proxy_cfg(ProxyMode::Inherit, None));
        assert_eq!(
            resolve_provider_proxy("antigravity:acc1", &overrides, global),
            Some("http://provider:1")
        );

        // Account custom with blank url is incomplete: also defers to provider.
        overrides.insert("antigravity:acc1".into(), proxy_cfg(ProxyMode::Custom, Some("  ")));
        assert_eq!(
            resolve_provider_proxy("antigravity:acc1", &overrides, global),
            Some("http://provider:1")
        );

        // Account Disabled is definitive: direct even when provider has custom.
        overrides.insert("antigravity:acc1".into(), proxy_cfg(ProxyMode::Disabled, None));
        assert_eq!(resolve_provider_proxy("antigravity:acc1", &overrides, global), None);
    }

    #[test]
    fn identity_mode_resolution_chain() {
        use crate::types::IdentityMode;
        let mut overrides: std::collections::HashMap<String, crate::types::ProviderProxyConfig> = Default::default();
        // Default: off
        assert!(!resolve_identity_mode("devin", &overrides));

        let mut provider_on = proxy_cfg(crate::types::ProxyMode::Inherit, None);
        provider_on.identity_mode = IdentityMode::Enabled;
        overrides.insert("antigravity".into(), provider_on);
        // Provider-level enabled applies to accounts
        assert!(resolve_identity_mode("antigravity", &overrides));
        assert!(resolve_identity_mode("antigravity:acc1", &overrides));

        // Account-level disabled beats provider-level enabled
        let mut acc_off = proxy_cfg(crate::types::ProxyMode::Inherit, None);
        acc_off.identity_mode = IdentityMode::Disabled;
        overrides.insert("antigravity:acc1".into(), acc_off);
        assert!(!resolve_identity_mode("antigravity:acc1", &overrides));
        assert!(resolve_identity_mode("antigravity:acc2", &overrides));

        // Account-level inherit defers to provider
        let mut acc_inherit = proxy_cfg(crate::types::ProxyMode::Inherit, None);
        acc_inherit.identity_mode = IdentityMode::Inherit;
        overrides.insert("antigravity:acc1".into(), acc_inherit);
        assert!(resolve_identity_mode("antigravity:acc1", &overrides));
    }

    #[test]
    fn spoofed_user_agent_is_stable_per_key_and_distinct_across_keys() {
        let a1 = spoofed_user_agent("antigravity:acc1");
        let a2 = spoofed_user_agent("antigravity:acc1");
        let b = spoofed_user_agent("antigravity:acc2");
        assert_eq!(a1, a2, "same key must yield the same fingerprint");
        assert_ne!(a1, b, "different accounts must not share a fingerprint");
        assert!(a1.starts_with("Mozilla/5.0"), "must look like a real browser UA");
        assert!(!a1.contains("AI-Proxy"), "must not identify the app");
    }

    /// End-to-end proof that build_client actually routes traffic through the
    /// given proxy: a real TCP listener plays a minimal forward proxy, records
    /// the request line, and answers without any upstream. If the client
    /// ignored the proxy setting the listener would never see a connection.
    #[tokio::test]
    async fn http_traffic_verifiably_transits_configured_proxy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let seen_writer = seen.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let seen = seen_writer.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first_line = text.lines().next().unwrap_or("").to_string();
                    seen.lock().await.push(first_line.clone());
                    if first_line.starts_with("CONNECT ") {
                        // TLS cannot complete without certs; the CONNECT line
                        // itself already proves the client tunnels via the proxy.
                        let _ = sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await;
                    } else {
                        let body = b"proxied-ok";
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(head.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                    }
                });
            }
        });

        let proxy_url = format!("http://127.0.0.1:{port}");

        // 1. Plain HTTP: response comes from the proxy, request line is absolute-form.
        let client = build_client(Some(&proxy_url), Some(Duration::from_secs(5)), None).unwrap();
        let body = client
            .get("http://example.com/index")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body, "proxied-ok");
        {
            let lines = seen.lock().await;
            assert!(
                lines.iter().any(|l| l.starts_with("GET http://example.com/index")),
                "proxy must receive absolute-form request line, got: {lines:?}"
            );
        }

        // 2. HTTPS: client must attempt CONNECT tunneling through the proxy.
        //    The TLS handshake cannot finish against our stub; the connection
        //    error is expected — the recorded CONNECT line is the proof.
        let before = seen.lock().await.len();
        let _ = client.get("https://example.com/secure").send().await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        {
            let lines = seen.lock().await;
            assert!(lines.len() > before, "proxy must see the CONNECT attempt");
            assert!(
                lines.iter().any(|l| l.starts_with("CONNECT example.com:443")),
                "proxy must receive CONNECT for https, got: {lines:?}"
            );
        }

        // 3. Control: without a proxy the listener sees nothing new.
        let before = seen.lock().await.len();
        let direct = build_client(None, Some(Duration::from_millis(700)), None).unwrap();
        let _ = direct.get("http://example.com/index").send().await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            seen.lock().await.len(),
            before,
            "direct client must not touch the proxy listener"
        );

        server.abort();
    }
}
