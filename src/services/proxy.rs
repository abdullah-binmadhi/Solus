//! Built-in SOCKS5 / HTTP Proxy & Tunnel service for Solus:
//! - Unified `reqwest::ClientBuilder` proxy wiring (SOCKS5h / SOCKS5 / HTTP / HTTPS + `no_proxy`)
//! - Hot-synced runtime proxy registry consumed by AniList, MAL, subtitle providers, `hls_proxy`,
//!   `yt-dlp` offline downloader, and the auto-updater
//! - In-process Tokio HTTP CONNECT -> SOCKS5 local bridge (`127.0.0.1:<port>`) so `mpv` works
//!   natively with SOCKS5 on direct streams while `hls_proxy` uses SOCKS5 upstream directly
//! - One-click local/OS proxy auto-detection & live AniList connectivity tester

use crate::config::{parse_proxy_url, ParsedProxyUrl, ProxyConfig, ProxyProtocol};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

const ANILIST_PROBE_URL: &str = "https://graphql.anilist.co";

#[derive(Debug, Clone, Default)]
struct ActiveRuntimeProxies {
    app_proxy: Option<String>,
    mpv_proxy: Option<String>,
    no_proxy: String,
    ytdlp_proxy: Option<String>,
    force_direct_app: bool,
    force_direct_stream: bool,
}

static PROXY_GENERATION: AtomicU64 = AtomicU64::new(0);

fn runtime_proxy_store() -> &'static RwLock<ActiveRuntimeProxies> {
    static STORE: OnceLock<RwLock<ActiveRuntimeProxies>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(ActiveRuntimeProxies::default()))
}

pub fn proxy_generation() -> u64 {
    PROXY_GENERATION.load(Ordering::Acquire)
}

/// Publish the active runtime proxies so API clients, `hls_proxy`, `yt-dlp`, and the updater
/// stay hot-synced with `cfg.proxy` without restarting Solus.
pub fn set_active_runtime_proxies(cfg: &ProxyConfig) {
    let app_proxy = resolve_app_proxy_with_env(cfg);
    let mpv_proxy = resolve_mpv_proxy_with_env(cfg);
    let ytdlp_proxy = resolve_ytdlp_proxy_with_env(cfg);
    let force_direct_app = cfg.enabled && !cfg.scope.includes_app();
    let force_direct_stream = cfg.enabled && !cfg.scope.includes_mpv();
    if let Ok(mut guard) = runtime_proxy_store().write() {
        guard.app_proxy = app_proxy;
        guard.mpv_proxy = mpv_proxy;
        guard.no_proxy = cfg.no_proxy.clone();
        guard.ytdlp_proxy = ytdlp_proxy;
        guard.force_direct_app = force_direct_app;
        guard.force_direct_stream = force_direct_stream;
    }
    PROXY_GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub fn active_ytdlp_proxy() -> Option<String> {
    runtime_proxy_store()
        .read()
        .ok()
        .and_then(|g| g.ytdlp_proxy.clone())
}

pub fn active_app_proxy() -> (Option<String>, String) {
    runtime_proxy_store()
        .read()
        .ok()
        .map(|g| (g.app_proxy.clone(), g.no_proxy.clone()))
        .unwrap_or_default()
}

pub fn active_stream_proxy() -> (Option<String>, String) {
    runtime_proxy_store()
        .read()
        .ok()
        .map(|g| (g.mpv_proxy.clone(), g.no_proxy.clone()))
        .unwrap_or_default()
}

/// Apply the active runtime App proxy (with loopback/LAN `no_proxy` guard) to any `reqwest::ClientBuilder`.
pub fn apply_runtime_app_proxy(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let snapshot = runtime_proxy_store()
        .read()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default();
    if let Some(ref proxy_url) = snapshot.app_proxy {
        if let Ok(mut proxy) = reqwest::Proxy::all(proxy_url) {
            let effective_no_proxy = ensure_loopback_in_no_proxy(&snapshot.no_proxy);
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&effective_no_proxy));
            return builder.proxy(proxy);
        }
    } else if snapshot.force_direct_app {
        return builder.no_proxy();
    }
    builder
}

/// Apply the active runtime Stream proxy (for `hls_proxy` upstream fetches) to a `reqwest::ClientBuilder`.
pub fn apply_runtime_stream_proxy(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let snapshot = runtime_proxy_store()
        .read()
        .ok()
        .map(|g| g.clone())
        .unwrap_or_default();
    if let Some(ref proxy_url) = snapshot.mpv_proxy {
        if let Ok(mut proxy) = reqwest::Proxy::all(proxy_url) {
            let effective_no_proxy = ensure_loopback_in_no_proxy(&snapshot.no_proxy);
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&effective_no_proxy));
            return builder.proxy(proxy);
        }
    } else if snapshot.force_direct_stream {
        return builder.no_proxy();
    }
    builder
}

fn ensure_loopback_in_no_proxy(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "localhost,127.0.0.1,::1,*.local".to_string();
    }
    let mut parts: Vec<String> = trimmed
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    for must in ["localhost", "127.0.0.1", "::1"] {
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(must)) {
            parts.push(must.to_string());
        }
    }
    parts.join(",")
}

/// A detected local/OS proxy candidate returned by One-Click Auto-Detect.
#[derive(Debug, Clone)]
pub struct DetectedProxy {
    pub label: String,
    pub url: String,
    pub protocol: ProxyProtocol,
    pub latency_ms: u64,
    pub source: String,
}

/// Live connectivity & diagnostic report returned by `[t] Test`.
#[derive(Debug, Clone)]
pub struct ProxyTestResult {
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub protocol_label: String,
    pub dns_mode: &'static str,
    pub message: String,
}

/// Build an arbitrary `reqwest::Client` configured with `ProxyConfig`.
pub fn build_configured_client(
    cfg: &ProxyConfig,
    timeout: Duration,
    connect_timeout: Option<Duration>,
    user_agent: &str,
) -> std::result::Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(user_agent);
    if let Some(ct) = connect_timeout {
        builder = builder.connect_timeout(ct);
    }

    let resolved_url = resolve_app_proxy_with_env(cfg);
    if let Some(ref proxy_url) = resolved_url {
        let mut proxy = reqwest::Proxy::all(proxy_url)
            .map_err(|e| format!("Invalid proxy URL: {e}"))?;
        let no_proxy = ensure_loopback_in_no_proxy(&cfg.no_proxy);
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&no_proxy));
        builder = builder.proxy(proxy);
    } else if cfg.enabled && !cfg.scope.includes_app() {
        builder = builder.no_proxy();
    }

    builder
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))
}

pub fn resolve_app_proxy_with_env(cfg: &ProxyConfig) -> Option<String> {
    if let Some(u) = cfg.effective_app_proxy_url() {
        return Some(u);
    }
    if cfg.enabled && cfg.scope.includes_app() && cfg.follow_system_env {
        return detect_env_proxy_url(cfg.remote_dns);
    }
    None
}

pub fn resolve_mpv_proxy_with_env(cfg: &ProxyConfig) -> Option<String> {
    if let Some(u) = cfg.effective_mpv_proxy_url() {
        return Some(u);
    }
    if cfg.enabled && cfg.scope.includes_mpv() && cfg.follow_system_env {
        return detect_env_proxy_url(cfg.remote_dns);
    }
    None
}

pub fn resolve_ytdlp_proxy_with_env(cfg: &ProxyConfig) -> Option<String> {
    if let Some(u) = cfg.effective_ytdlp_proxy_url() {
        return Some(u);
    }
    if cfg.enabled && cfg.follow_system_env {
        return match cfg.ytdlp_route {
            crate::config::YtdlpProxyRoute::FollowApp => resolve_app_proxy_with_env(cfg),
            crate::config::YtdlpProxyRoute::FollowMpv => resolve_mpv_proxy_with_env(cfg),
            crate::config::YtdlpProxyRoute::Direct => None,
        };
    }
    None
}

fn detect_env_proxy_url(remote_dns: bool) -> Option<String> {
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                if let Ok(parsed) = parse_proxy_url(trimmed, remote_dns) {
                    return Some(parsed.to_uri(true));
                }
            }
        }
    }
    None
}

// ============================================================================
// In-Process HTTP CONNECT -> SOCKS5 Bridge for mpv / FFmpeg
// ============================================================================

/// Lightweight local HTTP proxy (`127.0.0.1:<port>`) forwarding CONNECT & HTTP traffic
/// through a SOCKS5/SOCKS5h upstream so `mpv`/FFmpeg works with SOCKS5 natively.
pub struct SocksToHttpBridge {
    local_addr: SocketAddr,
    upstream_key: String,
    requested_port: u16,
    connect_timeout: Duration,
    task: JoinHandle<()>,
}

impl SocksToHttpBridge {
    pub async fn start(
        upstream: ParsedProxyUrl,
        bind_port: u16,
        connect_timeout: Duration,
    ) -> std::result::Result<Self, String> {
        if !upstream.protocol.is_socks5() {
            return Err("Bridge is only needed for SOCKS5 upstreams".to_string());
        }
        let listener = TcpListener::bind(("127.0.0.1", bind_port))
            .await
            .map_err(|e| format!("Failed to bind local mpv bridge on 127.0.0.1:{bind_port}: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("Failed to inspect local bridge address: {e}"))?;

        let upstream_key = upstream.to_uri(true);
        let shared_upstream = Arc::new(upstream);

        let task = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _peer)) => {
                        let up = Arc::clone(&shared_upstream);
                        tokio::spawn(async move {
                            let _ = handle_bridge_client(stream, up, connect_timeout).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            upstream_key,
            requested_port: bind_port,
            connect_timeout,
            task,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn mpv_http_proxy_url(&self) -> String {
        format!("http://{}", self.local_addr)
    }

    pub fn matches(&self, upstream_uri: &str, bind_port: u16, connect_timeout: Duration) -> bool {
        self.upstream_key == upstream_uri
            && self.requested_port == bind_port
            && self.connect_timeout == connect_timeout
    }
}

impl Drop for SocksToHttpBridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_http_head(stream: &mut TcpStream) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "EOF before HTTP headers completed",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head_end = pos + 4;
            let rest = buf.split_off(head_end);
            return Ok((buf, rest));
        }
        if buf.len() > 16 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP header too large",
            ));
        }
    }
}

async fn handle_bridge_client(
    mut client: TcpStream,
    upstream: Arc<ParsedProxyUrl>,
    timeout: Duration,
) -> std::io::Result<()> {
    let _ = client.set_nodelay(true);
    let (head_bytes, leftover) = tokio::time::timeout(timeout, read_http_head(&mut client))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "client read timeout"))??;

    let head_str = String::from_utf8_lossy(&head_bytes);
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = parse_host_port(target, 443) else {
            let _ = client
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        let mut remote = match tokio::time::timeout(timeout, socks5_connect(&upstream, &host, port)).await {
            Ok(Ok(s)) => s,
            _ => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                    .await;
                return Ok(());
            }
        };
        let _ = remote.set_nodelay(true);
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !leftover.is_empty() {
            remote.write_all(&leftover).await?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
        return Ok(());
    }

    let Some((host, port, origin_path)) = parse_http_proxy_target(target) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };

    let mut remote = match tokio::time::timeout(timeout, socks5_connect(&upstream, &host, port)).await {
        Ok(Ok(s)) => s,
        _ => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };
    let _ = remote.set_nodelay(true);

    let mut rebuilt = format!("{method} {origin_path} {version}\r\n");
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:")
            || lower.starts_with("proxy-authorization:")
            || lower.starts_with("connection:")
        {
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    rebuilt.push_str("Connection: close\r\n\r\n");

    remote.write_all(rebuilt.as_bytes()).await?;
    if !leftover.is_empty() {
        remote.write_all(&leftover).await?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut remote).await;
    Ok(())
}

fn parse_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = authority.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('[') {
        let end = trimmed.find(']')?;
        let host = trimmed[1..end].to_string();
        let rest = &trimmed[end + 1..];
        let port = match rest.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok()?,
            None => default_port,
        };
        return Some((host, port));
    }
    if let Some((h, p)) = trimmed.rsplit_once(':') {
        let port = p.parse::<u16>().ok()?;
        return Some((h.to_string(), port));
    }
    Some((trimmed.to_string(), default_port))
}

fn parse_http_proxy_target(target: &str) -> Option<(String, u16, String)> {
    let rest = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))?;
    let (authority, path) = match rest.find(['/', '?']) {
        Some(idx) if rest.as_bytes()[idx] == b'?' => (&rest[..idx], format!("/{}", &rest[idx..])),
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = parse_host_port(authority, 80)?;
    Some((host, port, path))
}

async fn socks5_connect(
    upstream: &ParsedProxyUrl,
    target_host: &str,
    target_port: u16,
) -> std::io::Result<TcpStream> {
    let mut stream = TcpStream::connect((upstream.host.as_str(), upstream.port)).await?;
    let _ = stream.set_nodelay(true);

    let has_auth = upstream
        .username
        .as_deref()
        .map(|u| !u.is_empty())
        .unwrap_or(false);

    if has_auth {
        stream.write_all(&[0x05, 0x02, 0x00, 0x02]).await?;
    } else {
        stream.write_all(&[0x05, 0x01, 0x00]).await?;
    }

    let mut method_resp = [0u8; 2];
    stream.read_exact(&mut method_resp).await?;
    if method_resp[0] != 0x05 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid SOCKS5 version in server reply",
        ));
    }

    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let user = upstream.username.as_deref().unwrap_or("");
            let pass = upstream.password.as_deref().unwrap_or("");
            if user.len() > 255 || pass.len() > 255 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "SOCKS5 credentials exceed 255 bytes",
                ));
            }
            let mut auth_req = Vec::with_capacity(3 + user.len() + pass.len());
            auth_req.push(0x01);
            auth_req.push(user.len() as u8);
            auth_req.extend_from_slice(user.as_bytes());
            auth_req.push(pass.len() as u8);
            auth_req.extend_from_slice(pass.as_bytes());
            stream.write_all(&auth_req).await?;

            let mut auth_resp = [0u8; 2];
            stream.read_exact(&mut auth_resp).await?;
            if auth_resp[0] != 0x01 || auth_resp[1] != 0x00 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "SOCKS5 username/password authentication rejected",
                ));
            }
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "SOCKS5 server rejected authentication method",
            ));
        }
    }

    let mut req = Vec::with_capacity(6 + target_host.len() + 1);
    req.extend_from_slice(&[0x05, 0x01, 0x00]);

    if let Ok(ip) = target_host.parse::<IpAddr>() {
        push_socks5_ip(&mut req, ip);
    } else if upstream.protocol == ProxyProtocol::Socks5 {
        if let Ok(mut addrs) = tokio::net::lookup_host((target_host, target_port)).await {
            if let Some(first) = addrs.next() {
                push_socks5_ip(&mut req, first.ip());
            } else {
                push_socks5_domain(&mut req, target_host)?;
            }
        } else {
            push_socks5_domain(&mut req, target_host)?;
        }
    } else {
        push_socks5_domain(&mut req, target_host)?;
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req).await?;

    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 CONNECT failed (0x{:02x})", head[1]),
        ));
    }
    match head[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            stream.read_exact(&mut skip).await?;
        }
        0x03 => {
            let mut len_b = [0u8; 1];
            stream.read_exact(&mut len_b).await?;
            let mut skip = vec![0u8; len_b[0] as usize + 2];
            stream.read_exact(&mut skip).await?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            stream.read_exact(&mut skip).await?;
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Invalid SOCKS5 ATYP in reply",
            ));
        }
    }

    Ok(stream)
}

fn push_socks5_ip(buf: &mut Vec<u8>, ip: IpAddr) {
    match ip {
        IpAddr::V4(v4) => {
            buf.push(0x01);
            buf.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            buf.push(0x04);
            buf.extend_from_slice(&v6.octets());
        }
    }
}

fn push_socks5_domain(buf: &mut Vec<u8>, domain: &str) -> std::io::Result<()> {
    let bytes = domain.as_bytes();
    if bytes.is_empty() || bytes.len() > 255 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid SOCKS5 domain length",
        ));
    }
    buf.push(0x03);
    buf.push(bytes.len() as u8);
    buf.extend_from_slice(bytes);
    Ok(())
}

// ============================================================================
// One-Click Auto-Detect & Live Connection Tester
// ============================================================================

const COMMON_LOCAL_PORTS: &[(u16, &str, ProxyProtocol)] = &[
    (7890, "Clash / Mihomo", ProxyProtocol::Socks5h),
    (7897, "Clash Verge", ProxyProtocol::Socks5h),
    (10808, "V2Ray / Xray / v2rayN", ProxyProtocol::Socks5h),
    (10809, "V2Ray HTTP", ProxyProtocol::Http),
    (2080, "Sing-box / Nekoray", ProxyProtocol::Socks5h),
    (12334, "Hiddify", ProxyProtocol::Socks5h),
    (9050, "Tor Daemon", ProxyProtocol::Socks5h),
    (9150, "Tor Browser", ProxyProtocol::Socks5h),
    (1080, "SSH / SOCKS5 Tunnel", ProxyProtocol::Socks5h),
    (8080, "Local HTTP Proxy", ProxyProtocol::Http),
    (8118, "Privoxy", ProxyProtocol::Http),
];

/// Probe AniList reachability through a specific proxy URL, returning latency in ms.
async fn probe_proxy_reachability(proxy_url: &str, timeout: Duration) -> std::result::Result<u64, String> {
    let proxy = reqwest::Proxy::all(proxy_url).map_err(|e| format!("Invalid proxy URL: {e}"))?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .connect_timeout(timeout)
        .timeout(timeout)
        .user_agent(concat!("solus/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Client build failed: {e}"))?;

    let started = Instant::now();
    let resp = client
        .post(ANILIST_PROBE_URL)
        .json(&serde_json::json!({"query": "{ SiteStatistics { anime(perPage: 1) { nodes { count } } } }"}))
        .send()
        .await
        .map_err(|e| format!("Connection failed: {e}"))?;
    let elapsed = started.elapsed().as_millis() as u64;
    if resp.status().as_u16() < 500 {
        Ok(elapsed.max(1))
    } else {
        Err(format!("Upstream returned HTTP {}", resp.status().as_u16()))
    }
}

/// Scan OS environment variables and common local proxy ports in parallel and return the
/// fastest reachable proxy for Solus.
pub async fn auto_detect_best_proxy(remote_dns: bool) -> Option<DetectedProxy> {
    let mut candidates: Vec<(String, String, ProxyProtocol, String)> = Vec::new();

    if let Some(env_url) = detect_env_proxy_url(remote_dns) {
        if let Ok(parsed) = parse_proxy_url(&env_url, remote_dns) {
            candidates.push((
                "System / Env Proxy".to_string(),
                parsed.to_uri(true),
                parsed.protocol,
                "Environment Variable".to_string(),
            ));
        }
    }

    // Fast TCP port check on 127.0.0.1 for common local proxy apps
    let mut tcp_handles = Vec::new();
    for &(port, label, proto) in COMMON_LOCAL_PORTS {
        let eff_proto = if proto == ProxyProtocol::Socks5h && !remote_dns {
            ProxyProtocol::Socks5
        } else {
            proto
        };
        tcp_handles.push(tokio::spawn(async move {
            let ok = tokio::time::timeout(
                Duration::from_millis(180),
                TcpStream::connect(("127.0.0.1", port)),
            )
            .await
            .is_ok_and(|r| r.is_ok());
            if ok {
                Some((
                    label.to_string(),
                    format!("{}://127.0.0.1:{port}", eff_proto.scheme()),
                    eff_proto,
                    format!("{label} (:{port})"),
                ))
            } else {
                None
            }
        }));
    }

    for h in tcp_handles {
        if let Ok(Some(cand)) = h.await {
            if !candidates.iter().any(|(_, u, _, _)| u == &cand.1) {
                candidates.push(cand);
            }
        }
    }

    if candidates.is_empty() {
        return None;
    }

    let mut probe_handles = Vec::new();
    for (label, url, protocol, source) in candidates {
        probe_handles.push(tokio::spawn(async move {
            match probe_proxy_reachability(&url, Duration::from_secs(4)).await {
                Ok(latency_ms) => Some(DetectedProxy {
                    label,
                    url,
                    protocol,
                    latency_ms,
                    source,
                }),
                Err(_) => None,
            }
        }));
    }

    let mut best: Option<DetectedProxy> = None;
    for h in probe_handles {
        if let Ok(Some(found)) = h.await {
            if best.as_ref().map(|b| found.latency_ms < b.latency_ms).unwrap_or(true) {
                best = Some(found);
            }
        }
    }
    best
}

/// Test the user's configured proxy against AniList and return latency + diagnostic details.
pub async fn test_proxy_connection(cfg: &ProxyConfig) -> ProxyTestResult {
    let proto_label = cfg.protocol().label().to_string();
    let dns_mode = if cfg.remote_dns { "Remote DNS" } else { "Local DNS" };

    let target_url = cfg
        .parsed_primary()
        .map(|p| p.to_uri(true))
        .or_else(|| {
            if cfg.follow_system_env {
                detect_env_proxy_url(cfg.remote_dns)
            } else {
                None
            }
        });

    let Some(proxy_url) = target_url else {
        return ProxyTestResult {
            ok: false,
            latency_ms: None,
            protocol_label: proto_label,
            dns_mode,
            message: "No proxy address configured (press [a] Auto-Setup or [Enter] to type one)"
                .to_string(),
        };
    };

    let timeout = Duration::from_millis(cfg.connect_timeout_ms.clamp(2000, 15_000));
    match probe_proxy_reachability(&proxy_url, timeout).await {
        Ok(ms) => ProxyTestResult {
            ok: true,
            latency_ms: Some(ms),
            protocol_label: proto_label,
            dns_mode,
            message: format!("AniList reachable ({dns_mode})"),
        },
        Err(err) => ProxyTestResult {
            ok: false,
            latency_ms: None,
            protocol_label: proto_label,
            dns_mode,
            message: err,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_proxy_url_and_redaction() {
        let mut cfg = ProxyConfig::default();
        cfg.apply_raw_url("socks5://alice:secret123@127.0.0.1:7890").unwrap();
        assert_eq!(cfg.username, "alice");
        assert_eq!(cfg.password, "secret123");
        assert_eq!(cfg.redacted_display_url(), "socks5://127.0.0.1:7890");
        assert!(!cfg.redacted_display_url().contains("secret123"));

        cfg.enabled = true;
        let eff = cfg.effective_app_proxy_url().unwrap();
        assert!(eff.contains("alice:secret123@127.0.0.1:7890"));
    }

    #[test]
    fn test_loopback_always_present_in_no_proxy() {
        let out = ensure_loopback_in_no_proxy("*.internal.lan");
        assert!(out.contains("localhost"));
        assert!(out.contains("127.0.0.1"));
        assert!(out.contains("::1"));
        assert!(out.contains("*.internal.lan"));
    }

    #[test]
    fn test_parse_http_proxy_target_handles_query_without_slash() {
        assert_eq!(
            parse_http_proxy_target("http://example.com?foo=bar"),
            Some(("example.com".to_string(), 80, "/?foo=bar".to_string()))
        );
        assert_eq!(
            parse_http_proxy_target("http://example.com:8080/watch?ep=1"),
            Some(("example.com".to_string(), 8080, "/watch?ep=1".to_string()))
        );
        assert_eq!(
            parse_http_proxy_target("http://example.com"),
            Some(("example.com".to_string(), 80, "/".to_string()))
        );
    }

    #[tokio::test]
    async fn test_socks_bridge_binds_ephemeral_loopback() {
        let upstream = parse_proxy_url("socks5h://127.0.0.1:10808", true).unwrap();
        let bridge = SocksToHttpBridge::start(upstream, 0, Duration::from_secs(2))
            .await
            .unwrap();
        assert!(bridge.local_addr().ip().is_loopback());
        assert!(bridge.local_addr().port() > 0);
        assert!(bridge.mpv_http_proxy_url().starts_with("http://127.0.0.1:"));
    }
}
