//! Local forward proxy for third-party applications (Antigravity IDE and others).
//!
//! What it does and what it doesn't do — honestly:
//! - TLS is never decrypted: no certificates, no MITM. Inside the CONNECT-
//!   tunnel the bytes are unreadable and unmodifiable, so HTTPS request
//!   headers/bodies cannot be altered here in principle — and don't need to: geo-block
//!   providers check the external IP, not the traffic content.
//! - Only the route is substituted: domains from the rules are tunneled through the upstream
//!   proxy (its external IP becomes yours), the rest go directly.
//! - If the rule says «via proxy» but the upstream is unset or unavailable,
//!   the connection is SEVERED rather than going direct: a silent direct-fallback
//!   it would «expose» the user's real IP to a geo-blocked service.
//!
//! Listens only on 127.0.0.1: there's no authentication at the entrance, so the socket
//!   can't be exposed to the LAN — that would be an open relay for the whole network.

use crate::types::{RouteAction, RouteRule};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const MAX_HEAD_BYTES: usize = 64 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------
// Routing rules
// ---------------------------------------------------------------------------

/// `*.example.com` covers the domain itself and all subdomains; exact pattern —
/// only exact host. Case and trailing dot are insignificant.
pub fn pattern_matches(pattern: &str, host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let pat = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat.is_empty() || host.is_empty() {
        return false;
    }
    if let Some(suffix) = pat.strip_prefix("*.") {
        host == suffix || host.ends_with(&format!(".{suffix}"))
    } else {
        host == pat
    }
}

/// Selects an action for the host: the longest matching rule wins,
/// at equal length direct is considered stronger than proxy (exceptions matter more
/// than coverage rules). Nothing matched — default action from the working mode.
pub fn decide_route(rules: &[RouteRule], host: &str, default_action: RouteAction) -> RouteAction {
    let mut best: Option<&RouteRule> = None;
    for rule in rules.iter().filter(|r| r.enabled) {
        if !pattern_matches(&rule.pattern, host) {
            continue;
        }
        let better = match best {
            None => true,
            Some(b) => {
                let bl = b.pattern.trim().len();
                let rl = rule.pattern.trim().len();
                rl > bl
                    || (rl == bl
                        && rule.action == RouteAction::Direct
                        && b.action == RouteAction::Proxy)
            }
        };
        if better {
            best = Some(rule);
        }
    }
    best.map(|r| r.action).unwrap_or(default_action)
}

// ---------------------------------------------------------------------------
// Upstream proxy
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Upstream {
    /// HTTP proxy with CONNECT. auth — ready base64(user:pass) for the header.
    Http { host: String, port: u16, auth: Option<String> },
    /// SOCKS5 proxy (typical local v2ray/clash input on 1080/10808).
    Socks5 {
        host: String,
        port: u16,
        user: Option<String>,
        pass: Option<String>,
    },
}

fn base64_encode(data: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = data.as_bytes();
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Parses `host[:port]` with support for IPv6 literals in brackets.
fn split_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    let authority = authority.trim();
    if authority.is_empty() {
        return Err("The proxy address has no host".to_string());
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| format!("Unclosed IPv6 bracket in «{authority}»"))?;
        let host = &rest[..end];
        let tail = &rest[end + 1..];
        return match tail.strip_prefix(':') {
            Some(p) => {
                let port = p.parse::<u16>().map_err(|_| format!("Invalid port in «{authority}»"))?;
                Ok((host.to_string(), port))
            }
            None if tail.is_empty() => Ok((host.to_string(), default_port)),
            _ => Err(format!("Junk after the IPv6 literal in «{authority}»")),
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            let port = port.parse::<u16>().map_err(|_| format!("Invalid port in «{authority}»"))?;
            if host.is_empty() {
                return Err("The proxy address has no host".to_string());
            }
            Ok((host.to_string(), port))
        }
        // Multiple colons without brackets — bare IPv6 without a port.
        _ if authority.matches(':').count() > 1 => Ok((authority.to_string(), default_port)),
        _ => Ok((authority.to_string(), default_port)),
    }
}

/// Parses upstream URLs of the form `http://[user:pass@]host:port` or
/// `socks5://[user:pass@]host:port`. TLS wrapping of the proxy itself (https://)
/// is not supported — a proper error instead of silent degradation.
pub fn parse_upstream(url: &str) -> Result<Upstream, String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| "Upstream proxy address must start with http:// or socks5://".to_string())?;
    let rest = rest.split('/').next().unwrap_or("").trim();
    if rest.is_empty() {
        return Err("The upstream proxy address has no host".to_string());
    }
    let (userinfo, hostport) = match rest.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, rest),
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" => {
            let (host, port) = split_host_port(hostport, 80)?;
            let auth = userinfo.map(base64_encode);
            Ok(Upstream::Http { host, port, auth })
        }
        "https" => Err(
            "TLS wrapping of the proxy itself is not supported: use http:// or socks5://"
                .to_string(),
        ),
        "socks5" | "socks5h" | "socks" => {
            let (host, port) = split_host_port(hostport, 1080)?;
            let (user, pass) = match userinfo {
                Some(u) => match u.split_once(':') {
                    Some((name, pw)) => (
                        if name.is_empty() { None } else { Some(name.to_string()) },
                        Some(pw.to_string()),
                    ),
                    None => (Some(u.to_string()), None),
                },
                None => (None, None),
            };
            Ok(Upstream::Socks5 { host, port, user, pass })
        }
        other => Err(format!("Unsupported upstream proxy scheme: {other}")),
    }
}

// ---------------------------------------------------------------------------
// Setting up tunnels
// ---------------------------------------------------------------------------

async fn tcp_connect(host: &str, port: u16) -> Result<TcpStream, String> {
    tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| format!("Timeout connecting to {host}:{port}"))?
        .map_err(|e| format!("Failed to connect to {host}:{port}: {e}"))
}

/// Reads from the socket up to and including the double CRLF. Returns the header
/// block and already-read body bytes / next request bytes, which cannot be
/// lost before relaying starts.
async fn read_head(stream: &mut TcpStream) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        if buf.len() >= MAX_HEAD_BYTES {
            return Err("Request header exceeds 64 KB".to_string());
        }
        let n = tokio::time::timeout(HEAD_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| "Timeout reading header".to_string())?
            .map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            return Err("Connection closed before header was fully read".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_double_crlf(&buf) {
            let leftover = buf.split_off(pos + 4);
            return Ok((buf, leftover));
        }
    }
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// Read exactly buf.len() bytes with a timeout.
async fn read_exact_timeout(stream: &mut TcpStream, buf: &mut [u8]) -> Result<(), String> {
    tokio::time::timeout(HEAD_TIMEOUT, stream.read_exact(buf))
        .await
        .map_err(|_| "Read timeout".to_string())?
        .map_err(|e| format!("Read error: {e}"))?;
    Ok(())
}

/// CONNECT tunnel via HTTP upstream: send our CONNECT to the upstream and wait for
/// 2xx. DNS resolves on the upstream side — this is important for domains that are
/// blocked or poisoned on the local network.
async fn tunnel_via_http_upstream(
    upstream_host: &str,
    upstream_port: u16,
    auth: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = tcp_connect(upstream_host, upstream_port).await?;
    let mut req = format!("CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n");
    if let Some(auth) = auth {
        req.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
    }
    req.push_str("Proxy-Connection: keep-alive\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("Failed to send CONNECT to upstream: {e}"))?;
    let (head, _leftover) = read_head(&mut stream).await?;
    let first_line = String::from_utf8_lossy(&head).lines().next().unwrap_or("").to_string();
    let status = first_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if (200..300).contains(&status) {
        Ok(stream)
    } else {
        Err(format!("Upstream refused the tunnel: {first_line}"))
    }
}

/// CONNECT tunnel via SOCKS5 upstream (RFC 1928 + optional
/// authentication per RFC 1929). The domain is passed as ATYP=0x03 — resolution
/// also happens on the upstream side.
async fn tunnel_via_socks5_upstream(
    upstream_host: &str,
    upstream_port: u16,
    user: Option<&str>,
    pass: Option<&str>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let mut stream = tcp_connect(upstream_host, upstream_port).await?;

    // Greeting: offer no-auth always, and user/pass when a login exists.
    let with_auth = user.is_some();
    let methods: &[u8] = if with_auth { &[0x00, 0x02] } else { &[0x00] };
    let mut greeting = vec![0x05u8, methods.len() as u8];
    greeting.extend_from_slice(methods);
    stream.write_all(&greeting).await.map_err(|e| format!("SOCKS5: {e}"))?;
    let mut choice = [0u8; 2];
    read_exact_timeout(&mut stream, &mut choice).await?;
    if choice[0] != 0x05 {
        return Err("SOCKS5 upstream replied with a protocol version other than its own".to_string());
    }
    match choice[1] {
        0x00 => {}
        0x02 => {
            let user = user.ok_or("SOCKS5 upstream requires a username, but none was set in the address")?;
            let pass = pass.unwrap_or("");
            if user.len() > 255 || pass.len() > 255 {
                return Err("SOCKS5: username or password longer than 255 bytes".to_string());
            }
            let mut auth_req = vec![0x01u8, user.len() as u8];
            auth_req.extend_from_slice(user.as_bytes());
            auth_req.push(pass.len() as u8);
            auth_req.extend_from_slice(pass.as_bytes());
            stream.write_all(&auth_req).await.map_err(|e| format!("SOCKS5 auth: {e}"))?;
            let mut auth_reply = [0u8; 2];
            read_exact_timeout(&mut stream, &mut auth_reply).await?;
            if auth_reply[1] != 0x00 {
                return Err("SOCKS5 upstream rejected username/password".to_string());
            }
        }
        other => return Err(format!("SOCKS5 upstream did not accept authentication methods (0x{other:02x})")),
    }

    // CONNECT request. Domains are not resolved locally — pass them through as-is.
    let host_bytes = target_host.as_bytes();
    if host_bytes.len() > 255 {
        return Err("SOCKS5: hostname longer than 255 bytes".to_string());
    }
    let mut req = vec![0x05u8, 0x01, 0x00, 0x03, host_bytes.len() as u8];
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req).await.map_err(|e| format!("SOCKS5 connect: {e}"))?;

    let mut reply_head = [0u8; 4];
    read_exact_timeout(&mut stream, &mut reply_head).await?;
    if reply_head[0] != 0x05 {
        return Err("SOCKS5 upstream: invalid response".to_string());
    }
    if reply_head[1] != 0x00 {
        return Err(format!("SOCKS5 upstream refused the connection (code 0x{:02x})", reply_head[1]));
    }
    // Skip BND.ADDR/BND.PORT based on the address type.
    let skip = match reply_head[3] {
        0x01 => 4 + 2,
        0x04 => 16 + 2,
        0x03 => {
            let mut len = [0u8; 1];
            read_exact_timeout(&mut stream, &mut len).await?;
            len[0] as usize + 2
        }
        other => return Err(format!("SOCKS5 upstream: unknown ATYP 0x{other:02x}")),
    };
    let mut skip_buf = vec![0u8; skip];
    read_exact_timeout(&mut stream, &mut skip_buf).await?;
    Ok(stream)
}

pub enum RouteTarget {
    Direct,
    ViaProxy,
}

/// Opens the outbound tunnel to target according to the router's decision.
/// Critical: with ViaProxy and no working upstream — an error, rather than a
/// direct exit that would «expose» the user's real IP.
pub async fn open_tunnel(
    route: RouteTarget,
    upstream: Option<&Upstream>,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    match route {
        RouteTarget::Direct => tcp_connect(target_host, target_port).await,
        RouteTarget::ViaProxy => {
            let upstream = upstream.ok_or_else(|| {
                "Domain routed through a proxy, but no global proxy is set — connection severed so the real IP isn't revealed".to_string()
            })?;
            match upstream {
                Upstream::Http { host, port, auth } => {
                    tunnel_via_http_upstream(host, *port, auth.as_deref(), target_host, target_port).await
                }
                Upstream::Socks5 { host, port, user, pass } => {
                    tunnel_via_socks5_upstream(host, *port, user.as_deref(), pass.as_deref(), target_host, target_port).await
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration and server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ForwardProxyConfig {
    pub upstream_url: Option<String>,
    pub rules: Vec<RouteRule>,
    pub all_traffic: bool,
}

pub struct ForwardProxyState {
    pub shutdown_tx: Option<oneshot::Sender<()>>,
    pub last_error: Option<String>,
}

impl Default for ForwardProxyState {
    fn default() -> Self {
        Self { shutdown_tx: None, last_error: None }
    }
}

fn default_action(all_traffic: bool) -> RouteAction {
    if all_traffic { RouteAction::Proxy } else { RouteAction::Direct }
}

fn route_decision(config: &ForwardProxyConfig, host: &str) -> RouteTarget {
    match decide_route(&config.rules, host, default_action(config.all_traffic)) {
        RouteAction::Proxy => RouteTarget::ViaProxy,
        RouteAction::Direct => RouteTarget::Direct,
    }
}

/// Starts or restarts the forward proxy according to current settings.
/// The single source of truth about the lifecycle — called both at startup
/// of the app and at every settings save.
pub async fn sync_with_settings(state: &crate::commands::AppState) {
    let settings = state.settings.read().await.clone();
    let mut fp = state.forward_proxy.lock().await;
    if let Some(tx) = fp.shutdown_tx.take() {
        let _ = tx.send(());
    }
    fp.last_error = None;
    if !settings.router_proxy_enabled {
        return;
    }

    // Loopback only: no inbound authentication, the open LAN socket would be
    // an anonymous relay for the entire local network.
    let bind_addr = format!("127.0.0.1:{}", settings.router_proxy_port);
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("Local proxy: failed to listen on {bind_addr}: {e}");
            (state.log)("error", "router-proxy", &msg);
            fp.last_error = Some(msg);
            return;
        }
    };

    let config = ForwardProxyConfig {
        upstream_url: settings.proxy_url.clone(),
        rules: settings.router_rules.clone(),
        all_traffic: settings.router_proxy_all_traffic,
    };
    if let Some(url) = config.upstream_url.as_deref() {
        match parse_upstream(url) {
            Ok(_) => {}
            Err(e) => {
                (state.log)("error", "router-proxy", &format!("Upstream-proxy fails to parse, domains with the «via proxy» rule will be broken: {e}"));
            }
        }
    }

    let (tx, rx) = oneshot::channel::<()>();
    let log = state.log.clone();
    let port = settings.router_proxy_port;
    tokio::spawn(async move {
        serve(listener, config, rx, log).await;
    });
    fp.shutdown_tx = Some(tx);
    (state.log)("info", "router-proxy", &format!("Local proxy is listening on 127.0.0.1:{port}"));
}

async fn serve(
    listener: TcpListener,
    config: ForwardProxyConfig,
    mut shutdown: oneshot::Receiver<()>,
    log: crate::acp_client::LogFn,
) {
    let upstream = config
        .upstream_url
        .as_deref()
        .and_then(|u| parse_upstream(u).ok());
    let config = std::sync::Arc::new(config);
    let upstream = std::sync::Arc::new(upstream);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let config = config.clone();
                        let upstream = upstream.clone();
                        let log = log.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_connection(stream, config, upstream).await {
                                log("debug", "router-proxy", &format!("Connection terminated: {e}"));
                            }
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
}

async fn handle_connection(
    client: TcpStream,
    config: std::sync::Arc<ForwardProxyConfig>,
    upstream: std::sync::Arc<Option<Upstream>>,
) -> Result<(), String> {
    let _ = client.set_nodelay(true);

    // SOCKS5 starts with the version byte 0x05; HTTP methods — with ASCII letters.
    // Peek doesn't consume a byte from the stream, the handshake reads it normally.
    let mut first = [0u8; 1];
    let n = client
        .peek(&mut first)
        .await
        .map_err(|e| format!("Failed to peek at the stream: {e}"))?;
    if n == 0 {
        return Err("Client closed an empty connection".to_string());
    }
    if first[0] == 0x05 {
        handle_socks5_client(client, config, upstream).await
    } else {
        handle_http_client(client, config, upstream).await
    }
}

// ---------------------------------------------------------------------------
// HTTP inbound (CONNECT and plain-HTTP forwarding)
// ---------------------------------------------------------------------------

fn parse_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    split_host_port(authority, default_port)
}

async fn reply_simple(client: &mut TcpStream, status: u16, reason: &str) {
    let body = reason.as_bytes();
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = client.write_all(head.as_bytes()).await;
    let _ = client.write_all(body).await;
}

async fn pipe_bidirectional(mut a: TcpStream, mut b: TcpStream) {
    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
}

async fn handle_http_client(
    mut client: TcpStream,
    config: std::sync::Arc<ForwardProxyConfig>,
    upstream: std::sync::Arc<Option<Upstream>>,
) -> Result<(), String> {
    let (head, leftover) = read_head(&mut client).await?;
    let head_text = String::from_utf8_lossy(&head).to_string();
    let mut lines = head_text.lines();
    let request_line = lines.next().ok_or("Empty request")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    if method.is_empty() || target.is_empty() {
        reply_simple(&mut client, 400, "Bad Request").await;
        return Err("Invalid request line".to_string());
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        return handle_connect_method(client, &config, &upstream, target).await;
    }

    // Plain HTTP: absolute-form (http://host/path) or origin-form + Host.
    let (authority, origin_form) = if let Some(rest) = target.strip_prefix("http://") {
        let slash = rest.find('/').unwrap_or(rest.len());
        (rest[..slash].to_string(), rest[slash..].to_string())
    } else if target.starts_with('/') {
        let host_header = lines
            .clone()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("host")).map(|(_, v)| v.trim().to_string()))
            .ok_or("Origin-form request without a Host header")?;
        (host_header, target.to_string())
    } else {
        reply_simple(&mut client, 400, "Bad Request").await;
        return Err(format!("Unsupported target form: {target}"));
    };
    if authority.is_empty() {
        reply_simple(&mut client, 400, "Bad Request").await;
        return Err("Empty host in request".to_string());
    }

    let (host, port) = parse_host_port(&authority, 80)?;
    let route = route_decision(&config, &host);

    // Rewriting the header: removing incoming Proxy-authorization (it's ours,
    // not the upstream's) and hop-by-hop Proxy-Connection. In upstream over HTTP
    // target stays absolute-form, on direct output and via socks5 —
    // origin-form, as regular servers expect.
    let use_absolute_form = matches!(route, RouteTarget::ViaProxy)
        && matches!(upstream.as_ref(), Some(Upstream::Http { .. }))
        && target.starts_with("http://");
    let mut out_head = String::with_capacity(head_text.len() + 64);
    if use_absolute_form {
        out_head.push_str(&format!("{method} {target} HTTP/1.1\r\n"));
    } else {
        let path = if origin_form.is_empty() { "/".to_string() } else { origin_form };
        out_head.push_str(&format!("{method} {path} HTTP/1.1\r\n"));
    }
    let mut saw_host = false;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-authorization:") || lower.starts_with("proxy-connection:") {
            continue;
        }
        if lower.starts_with("host:") {
            saw_host = true;
        }
        out_head.push_str(line);
        out_head.push_str("\r\n");
    }
    if !saw_host {
        out_head.push_str(&format!("Host: {authority}\r\n"));
    }
    if let (RouteTarget::ViaProxy, Some(Upstream::Http { auth: Some(auth), .. })) = (&route, upstream.as_ref()) {
        out_head.push_str(&format!("Proxy-Authorization: Basic {auth}\r\n"));
    }
    out_head.push_str("\r\n");

    let mut outbound = match open_tunnel(route, upstream.as_ref().as_ref(), &host, port).await {
        Ok(stream) => stream,
        Err(e) => {
            reply_simple(&mut client, 502, "Bad Gateway").await;
            return Err(e);
        }
    };
    if let Err(e) = async {
        outbound
            .write_all(out_head.as_bytes())
            .await
            .map_err(|e| format!("Failed to forward the request: {e}"))?;
        if !leftover.is_empty() {
            outbound
                .write_all(&leftover)
                .await
                .map_err(|e| format!("Failed to forward the body: {e}"))?;
        }
        Ok::<(), String>(())
    }
    .await
    {
        reply_simple(&mut client, 502, "Bad Gateway").await;
        return Err(e);
    }
    pipe_bidirectional(client, outbound).await;
    Ok(())
}

async fn handle_connect_method(
    mut client: TcpStream,
    config: &ForwardProxyConfig,
    upstream: &Option<Upstream>,
    target: &str,
) -> Result<(), String> {
    let (host, port) = parse_host_port(target, 443)?;
    let route = route_decision(config, &host);
    match open_tunnel(route, upstream.as_ref(), &host, port).await {
        Ok(outbound) => {
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .map_err(|e| format!("Client disconnected before tunnel setup: {e}"))?;
            pipe_bidirectional(client, outbound).await;
            Ok(())
        }
        Err(e) => {
            reply_simple(&mut client, 502, "Bad Gateway").await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// SOCKS5 input
// ---------------------------------------------------------------------------

async fn socks5_reply(client: &mut TcpStream, code: u8) {
    // BND.ADDR=0.0.0.0:0 — clients don't check it for CONNECT.
    let reply = [0x05u8, code, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
    let _ = client.write_all(&reply).await;
}

async fn handle_socks5_client(
    mut client: TcpStream,
    config: std::sync::Arc<ForwardProxyConfig>,
    upstream: std::sync::Arc<Option<Upstream>>,
) -> Result<(), String> {
    // Greeting.
    let mut head = [0u8; 2];
    read_exact_timeout(&mut client, &mut head).await?;
    if head[0] != 0x05 {
        return Err("SOCKS: not version 5".to_string());
    }
    let mut methods = vec![0u8; head[1] as usize];
    read_exact_timeout(&mut client, &mut methods).await?;
    if !methods.contains(&0x00) {
        client.write_all(&[0x05, 0xFF]).await.ok();
        return Err("SOCKS5 client did not offer no-auth".to_string());
    }
    client.write_all(&[0x05, 0x00]).await.map_err(|e| format!("SOCKS5: {e}"))?;

    // Request: VER CMD RSV ATYP DST.ADDR DST.PORT
    let mut req_head = [0u8; 4];
    read_exact_timeout(&mut client, &mut req_head).await?;
    if req_head[0] != 0x05 {
        return Err("SOCKS5: invalid request".to_string());
    }
    if req_head[1] != 0x01 {
        socks5_reply(&mut client, 0x07).await;
        return Err("SOCKS5: only CONNECT is supported".to_string());
    }
    let (host, addr_len_extra) = match req_head[3] {
        0x01 => {
            let mut ip = [0u8; 4];
            read_exact_timeout(&mut client, &mut ip).await?;
            (format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3]), 0)
        }
        0x04 => {
            let mut ip = [0u8; 16];
            read_exact_timeout(&mut client, &mut ip).await?;
            (std::net::Ipv6Addr::from(ip).to_string(), 0)
        }
        0x03 => {
            let mut len = [0u8; 1];
            read_exact_timeout(&mut client, &mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            read_exact_timeout(&mut client, &mut name).await?;
            (String::from_utf8_lossy(&name).to_string(), 0)
        }
        other => {
            socks5_reply(&mut client, 0x08).await;
            return Err(format!("SOCKS5: unknown ATYP 0x{other:02x}"));
        }
    };
    let _ = addr_len_extra;
    let mut port_buf = [0u8; 2];
    read_exact_timeout(&mut client, &mut port_buf).await?;
    let port = u16::from_be_bytes(port_buf);

    let route = route_decision(&config, &host);
    match open_tunnel(route, upstream.as_ref().as_ref(), &host, port).await {
        Ok(outbound) => {
            socks5_reply(&mut client, 0x00).await;
            pipe_bidirectional(client, outbound).await;
            Ok(())
        }
        Err(e) => {
            socks5_reply(&mut client, 0x05).await;
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc as StdArc;

    fn noop_log() -> crate::acp_client::LogFn {
        StdArc::new(|_, _, _| {})
    }

    async fn spawn_proxy(config: ForwardProxyConfig) -> (u16, oneshot::Sender<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = oneshot::channel();
        tokio::spawn(serve(listener, config, rx, noop_log()));
        (port, tx)
    }

    /// TCP echo: everything sent is returned back. Returns the port and a counter
    /// of accepted connections, so the test can prove both the contact and its absence.
    async fn spawn_echo() -> (u16, StdArc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = StdArc::new(AtomicUsize::new(0));
        let accepts_writer = accepts.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                accepts_writer.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    loop {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if sock.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });
        (port, accepts)
    }

    async fn read_line_timeout(stream: &mut TcpStream) -> String {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte))
                .await
                .expect("timeout reading line")
                .expect("read line");
            if n == 0 {
                break;
            }
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
        }
        String::from_utf8_lossy(&line).to_string()
    }

    /// The CONNECT response is not a single line, but the whole header block up to
    /// the double CRLF: an unread CRLF would otherwise remain in the stream.
    async fn read_connect_reply(stream: &mut TcpStream) -> String {
        let mut out = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte))
                .await
                .expect("timeout reading connect reply")
                .expect("read connect reply");
            if n == 0 {
                break;
            }
            out.push(byte[0]);
            if out.len() >= 4 && out[out.len() - 4..] == *b"\r\n\r\n" {
                break;
            }
        }
        String::from_utf8_lossy(&out).to_string()
    }

    async fn read_exact_len(stream: &mut TcpStream, len: usize) -> Vec<u8> {
        let mut buf = vec![0u8; len];
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut buf))
            .await
            .expect("timeout reading bytes")
            .expect("read bytes");
        buf
    }

    fn rule(pattern: &str, action: RouteAction) -> RouteRule {
        RouteRule { pattern: pattern.to_string(), action, enabled: true }
    }

    #[test]
    fn wildcard_covers_domain_and_subdomains() {
        assert!(pattern_matches("*.example.com", "example.com"));
        assert!(pattern_matches("*.example.com", "api.example.com"));
        assert!(pattern_matches("*.example.com", "deep.api.example.com"));
        assert!(!pattern_matches("*.example.com", "notexample.com"));
        assert!(!pattern_matches("*.example.com", "example.com.evil.org"));
        assert!(pattern_matches("api.example.com", "api.example.com"));
        assert!(!pattern_matches("api.example.com", "example.com"));
        assert!(pattern_matches("*.EXAMPLE.com", "API.example.COM."));
    }

    #[test]
    fn longest_rule_wins_and_direct_beats_proxy_on_tie() {
        let rules = vec![
            rule("*.example.com", RouteAction::Proxy),
            rule("fonts.example.com", RouteAction::Direct),
        ];
        assert_eq!(decide_route(&rules, "fonts.example.com", RouteAction::Direct), RouteAction::Direct);
        assert_eq!(decide_route(&rules, "api.example.com", RouteAction::Direct), RouteAction::Proxy);
        assert_eq!(decide_route(&rules, "other.org", RouteAction::Direct), RouteAction::Direct);
        assert_eq!(decide_route(&rules, "other.org", RouteAction::Proxy), RouteAction::Proxy);

        let tie = vec![
            rule("a.example.com", RouteAction::Proxy),
            rule("a.example.com", RouteAction::Direct),
        ];
        assert_eq!(decide_route(&tie, "a.example.com", RouteAction::Proxy), RouteAction::Direct);

        let mut disabled = rule("*.example.com", RouteAction::Proxy);
        disabled.enabled = false;
        assert_eq!(decide_route(&[disabled], "api.example.com", RouteAction::Direct), RouteAction::Direct);
    }

    #[test]
    fn upstream_parsing_covers_real_world_shapes() {
        let http = parse_upstream("http://user:pass@proxy.local:8080").unwrap();
        assert_eq!(
            http,
            Upstream::Http {
                host: "proxy.local".into(),
                port: 8080,
                auth: Some(base64_encode("user:pass")),
            }
        );
        assert_eq!(base64_encode("user:pass"), "dXNlcjpwYXNz");

        let socks = parse_upstream("socks5://127.0.0.1:10808").unwrap();
        assert_eq!(
            socks,
            Upstream::Socks5 { host: "127.0.0.1".into(), port: 10808, user: None, pass: None }
        );

        match parse_upstream("http://proxy.local").unwrap() {
            Upstream::Http { port, .. } => assert_eq!(port, 80),
            other => panic!("expected http, got {other:?}"),
        }
        match parse_upstream("socks5://proxy.local").unwrap() {
            Upstream::Socks5 { port, .. } => assert_eq!(port, 1080),
            other => panic!("expected socks5, got {other:?}"),
        }

        match parse_upstream("http://[2001:db8::1]:3128").unwrap() {
            Upstream::Http { host, port, .. } => {
                assert_eq!(host, "2001:db8::1");
                assert_eq!(port, 3128);
            }
            other => panic!("expected http, got {other:?}"),
        }

        assert!(parse_upstream("https://proxy.local:8443").is_err());
        assert!(parse_upstream("ftp://proxy.local").is_err());
        assert!(parse_upstream("proxy.local:8080").is_err());
    }

    #[tokio::test]
    async fn connect_unmatched_goes_direct_and_bypasses_upstream() {
        let (echo_port, echo_accepts) = spawn_echo().await;

        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let upstream_hits = StdArc::new(AtomicUsize::new(0));
        let hits_writer = upstream_hits.clone();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = upstream_listener.accept().await else { break };
                hits_writer.fetch_add(1, Ordering::SeqCst);
                drop(sock);
            }
        });

        let config = ForwardProxyConfig {
            upstream_url: Some(format!("http://127.0.0.1:{upstream_port}")),
            rules: vec![rule("*.example.com", RouteAction::Proxy)],
            all_traffic: false,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client
            .write_all(format!("CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let reply = read_connect_reply(&mut client).await;
        assert!(reply.contains("200"), "CONNECT must be accepted, received: {reply}");

        client.write_all(b"ping").await.unwrap();
        let echoed = read_exact_len(&mut client, 4).await;
        assert_eq!(echoed, b"ping", "bytes must pass through the tunnel to the echo server");

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(echo_accepts.load(Ordering::SeqCst), 1, "the echo server must receive a direct connection");
        assert_eq!(upstream_hits.load(Ordering::SeqCst), 0, "upstream must not see direct traffic");
    }

    #[tokio::test]
    async fn connect_matched_chains_through_http_upstream() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let connect_lines = StdArc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let lines_writer = connect_lines.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = upstream_listener.accept().await else { break };
                let lines = lines_writer.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    lines.lock().await.push(text.lines().next().unwrap_or("").to_string());
                    let has_auth = text.to_ascii_lowercase().contains("proxy-authorization: basic");
                    lines.lock().await.push(format!("auth={has_auth}"));
                    sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await.ok();
                    let mut b2 = [0u8; 8192];
                    loop {
                        match sock.read(&mut b2).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if sock.write_all(&b2[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });

        let config = ForwardProxyConfig {
            upstream_url: Some(format!("http://user:pass@127.0.0.1:{upstream_port}")),
            rules: vec![rule("*.example.com", RouteAction::Proxy)],
            all_traffic: false,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client
            .write_all(b"CONNECT api.example.com:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let reply = read_connect_reply(&mut client).await;
        assert!(reply.contains("200"), "the tunnel through upstream must be established: {reply}");

        client.write_all(b"through-upstream").await.unwrap();
        let echoed = read_exact_len(&mut client, 16).await;
        assert_eq!(echoed, b"through-upstream");

        let lines = connect_lines.lock().await;
        assert!(
            lines.iter().any(|l| l == "CONNECT api.example.com:443 HTTP/1.1"),
            "upstream must receive a CONNECT with the target host, received: {lines:?}"
        );
        assert!(
            lines.iter().any(|l| l == "auth=true"),
            "upstream must receive Proxy-Authorization from the URL, got: {lines:?}"
        );
    }

    #[tokio::test]
    async fn connect_matched_chains_through_socks5_upstream() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let seen_hosts = StdArc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let hosts_writer = seen_hosts.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = upstream_listener.accept().await else { break };
                let hosts = hosts_writer.clone();
                tokio::spawn(async move {
                    let mut head = [0u8; 2];
                    if sock.read_exact(&mut head).await.is_err() {
                        return;
                    }
                    let mut methods = vec![0u8; head[1] as usize];
                    if sock.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if sock.write_all(&[0x05, 0x00]).await.is_err() {
                        return;
                    }
                    let mut req = [0u8; 4];
                    if sock.read_exact(&mut req).await.is_err() {
                        return;
                    }
                    if req[3] == 0x03 {
                        let mut len = [0u8; 1];
                        sock.read_exact(&mut len).await.ok();
                        let mut name = vec![0u8; len[0] as usize];
                        sock.read_exact(&mut name).await.ok();
                        hosts.lock().await.push(String::from_utf8_lossy(&name).to_string());
                        let mut port = [0u8; 2];
                        sock.read_exact(&mut port).await.ok();
                    }
                    sock.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]).await.ok();
                    let mut b = [0u8; 8192];
                    loop {
                        match sock.read(&mut b).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if sock.write_all(&b[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });

        let config = ForwardProxyConfig {
            upstream_url: Some(format!("socks5://127.0.0.1:{upstream_port}")),
            rules: vec![rule("*.example.com", RouteAction::Proxy)],
            all_traffic: false,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client
            .write_all(b"CONNECT api.example.com:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let reply = read_connect_reply(&mut client).await;
        assert!(reply.contains("200"), "tunnel through socks5 upstream: {reply}");

        client.write_all(b"socks-ping").await.unwrap();
        let echoed = read_exact_len(&mut client, 10).await;
        assert_eq!(echoed, b"socks-ping");

        let hosts = seen_hosts.lock().await;
        assert!(
            hosts.iter().any(|h| h == "api.example.com"),
            "socks5 upstream must get the domain to resolve on its side, got: {hosts:?}"
        );
    }

    #[tokio::test]
    async fn proxy_route_without_upstream_fails_closed() {
        let (echo_port, echo_accepts) = spawn_echo().await;

        let config = ForwardProxyConfig {
            upstream_url: None,
            rules: vec![rule("127.0.0.1", RouteAction::Proxy)],
            all_traffic: false,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client
            .write_all(format!("CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let reply = read_connect_reply(&mut client).await;
        assert!(reply.contains("502"), "without upstream there must be a refusal, got: {reply}");

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            echo_accepts.load(Ordering::SeqCst),
            0,
            "echo server must not get a connection: no silent direct"
        );
    }

    #[tokio::test]
    async fn plain_http_direct_rewrites_to_origin_form() {
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target_listener.local_addr().unwrap().port();
        let requests = StdArc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let req_writer = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = target_listener.accept().await else { break };
                let reqs = req_writer.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    reqs.lock().await.push(text);
                    let body = b"target-ok";
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    sock.write_all(head.as_bytes()).await.ok();
                    sock.write_all(body).await.ok();
                });
            }
        });

        let config = ForwardProxyConfig {
            upstream_url: None,
            rules: vec![],
            all_traffic: false,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client
            .write_all(
                format!(
                    "GET http://127.0.0.1:{target_port}/path?q=1 HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\nProxy-Connection: keep-alive\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let first = read_line_timeout(&mut client).await;
        assert!(first.contains("200"), "client must get the target's response: {first}");

        tokio::time::sleep(Duration::from_millis(100)).await;
        let reqs = requests.lock().await;
        assert_eq!(reqs.len(), 1);
        let recorded = &reqs[0];
        assert!(
            recorded.starts_with("GET /path?q=1 HTTP/1.1"),
            "direct forwarding must rewrite the target in origin-form, got: {}",
            recorded.lines().next().unwrap_or("")
        );
        assert!(
            !recorded.to_ascii_lowercase().contains("proxy-connection:"),
            "hop-by-hop headers must not be sent to the target"
        );
    }

    #[tokio::test]
    async fn socks5_inbound_connects_and_pipes() {
        let (echo_port, _) = spawn_echo().await;
        let config = ForwardProxyConfig {
            upstream_url: None,
            rules: vec![],
            all_traffic: false,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
        let choice = read_exact_len(&mut client, 2).await;
        assert_eq!(choice, vec![0x05, 0x00], "proxy must pick no-auth");

        let mut req = vec![0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1];
        req.extend_from_slice(&echo_port.to_be_bytes());
        client.write_all(&req).await.unwrap();
        let reply = read_exact_len(&mut client, 10).await;
        assert_eq!(reply[1], 0x00, "CONNECT must succeed: {reply:?}");

        client.write_all(b"ping").await.unwrap();
        let echoed = read_exact_len(&mut client, 4).await;
        assert_eq!(echoed, b"ping");
    }

    #[tokio::test]
    async fn all_traffic_mode_routes_unmatched_through_proxy() {
        let (echo_port, echo_accepts) = spawn_echo().await;
        let config = ForwardProxyConfig {
            upstream_url: None,
            rules: vec![rule("127.0.0.1", RouteAction::Direct)],
            all_traffic: true,
        };
        let (port, _shutdown) = spawn_proxy(config).await;

        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client
            .write_all(format!("CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let reply = read_connect_reply(&mut client).await;
        assert!(reply.contains("200"), "direct-exception must connect directly: {reply}");
        drop(client);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(echo_accepts.load(Ordering::SeqCst), 1);

        let mut client2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        client2
            .write_all(format!("CONNECT localhost:{echo_port} HTTP/1.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let reply2 = read_connect_reply(&mut client2).await;
        assert!(reply2.contains("502"), "all traffic without upstream — fail-closed: {reply2}");
    }
}
