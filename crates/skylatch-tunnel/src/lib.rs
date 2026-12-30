//! Pluggable HTTPS tunneling backends for exposing `Skylatch` to cloud AI agents.
//!
//! Supported providers:
//! - [`TunnelKind::CloudflareQuick`] — Zero-account ephemeral `*.trycloudflare.com` URL via `cloudflared`
//! - [`TunnelKind::CloudflareNamed`] — Permanent custom-domain Cloudflare Tunnel using a tunnel token
//! - [`TunnelKind::TailscaleFunnel`] — Permanent `*.ts.net` HTTPS URL via Tailscale Funnel
//! - [`TunnelKind::None`] — Direct local HTTP or user-managed reverse proxy URL

#![forbid(unsafe_code)]

pub mod provision;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use provision::{
    find_existing_cloudflared, install_managed_cloudflared, managed_cloudflared_path,
    resolve_or_install_cloudflared,
};

use regex::Regex;
use skylatch_core::{TunnelConfig, TunnelKind};
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, Command};
use tracing::{debug, info, warn};

const CLOUDFLARED_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const CLOUDFLARED_READY_MARKER: &str = "Registered tunnel connection";
const TAILSCALE_STARTUP_GRACE: Duration = Duration::from_millis(750);
const TAILSCALE_FUNNEL_ENABLE_PREFIX: &str = "https://login.tailscale.com/f/funnel";

/// Convenience result alias for tunnel operations.
pub type TunnelResult<T> = Result<T, TunnelError>;

/// Errors produced when starting or managing a tunnel provider.
#[derive(Debug, Error)]
pub enum TunnelError {
    /// Required tunnel CLI binary (`cloudflared` or `tailscale`) is missing from `PATH`.
    #[error("required binary '{binary}' was not found on PATH. {hint}")]
    BinaryNotFound {
        /// Binary name that could not be located.
        binary: String,
        /// Actionable install guidance for the user.
        hint: String,
    },

    /// Required configuration (such as a tunnel token or public URL) is missing.
    #[error("tunnel configuration error: {0}")]
    InvalidConfig(String),

    /// Failed to spawn or communicate with the tunnel process.
    #[error("failed to launch tunnel process: {0}")]
    ProcessFailed(String),

    /// Timed out waiting for the tunnel daemon to report its public HTTPS URL.
    #[error("timed out waiting for {provider} to publish a public HTTPS URL")]
    StartupTimeout {
        /// Provider name.
        provider: &'static str,
    },
}

/// A live, running tunnel exposing the local MCP port to the internet (or localhost).
#[derive(Debug)]
pub struct ActiveTunnel {
    kind: TunnelKind,
    public_url: String,
    child: Option<Child>,
    exited: Arc<AtomicBool>,
    shutting_down: Arc<AtomicBool>,
}

impl ActiveTunnel {
    /// Returns the public base URL (without trailing slash) pointing to the MCP server.
    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    /// Returns the full MCP Streamable HTTP endpoint URL (`<public_url>/mcp`).
    pub fn mcp_endpoint_url(&self) -> String {
        format!("{}/mcp", self.public_url.trim_end_matches('/'))
    }

    /// Returns the active [`TunnelKind`].
    pub const fn kind(&self) -> TunnelKind {
        self.kind
    }

    /// Returns `true` if the background monitor observed the tunnel subprocess exit.
    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// Cleanly shuts down the underlying tunnel subprocess, if any.
    pub async fn shutdown(mut self) {
        self.shutting_down.store(true, Ordering::Release);
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
}

const fn cloudflare_quick_args(target: &str) -> [&str; 6] {
    [
        "tunnel",
        "--no-autoupdate",
        "--protocol",
        "http2",
        "--url",
        target,
    ]
}

const fn cloudflare_named_args() -> [&'static str; 5] {
    ["tunnel", "--no-autoupdate", "--protocol", "http2", "run"]
}

fn is_cloudflared_connection_registered(line: &str) -> bool {
    line.contains(CLOUDFLARED_READY_MARKER)
}

async fn wait_for_cloudflared_url<R: AsyncBufRead + Unpin>(
    lines: &mut Lines<R>,
    url_regex: &Regex,
    timeout: Duration,
) -> TunnelResult<String> {
    tokio::time::timeout(timeout, async {
        while let Ok(Some(line)) = lines.next_line().await {
            debug!(cloudflared = %line);
            if let Some(matched) = url_regex.find(&line) {
                return Some(matched.as_str().to_owned());
            }
        }
        None
    })
    .await
    .map_err(|_| TunnelError::StartupTimeout {
        provider: "Cloudflare Quick Tunnel",
    })?
    .ok_or_else(|| {
        TunnelError::ProcessFailed(
            "cloudflared exited before publishing a trycloudflare.com URL".to_owned(),
        )
    })
}

async fn wait_for_cloudflared_registered<R: AsyncBufRead + Unpin>(
    lines: &mut Lines<R>,
    timeout: Duration,
) -> TunnelResult<()> {
    let registered = tokio::time::timeout(timeout, async {
        while let Ok(Some(line)) = lines.next_line().await {
            debug!(cloudflared = %line);
            if is_cloudflared_connection_registered(&line) {
                return true;
            }
        }
        false
    })
    .await
    .map_err(|_| {
        TunnelError::ProcessFailed(
            "timed out waiting for cloudflared to register a tunnel connection".to_owned(),
        )
    })?;

    if registered {
        Ok(())
    } else {
        Err(TunnelError::ProcessFailed(
            "cloudflared exited before registering a tunnel connection".to_owned(),
        ))
    }
}

/// Launches the configured tunnel backend targeting `http://127.0.0.1:<local_port>`.
///
/// # Errors
///
/// Returns [`TunnelError`] if the provider binary is missing, misconfigured, or
/// fails to initialize before the startup timeout expires.
pub async fn start_tunnel(config: &TunnelConfig, local_port: u16) -> TunnelResult<ActiveTunnel> {
    match config.kind {
        TunnelKind::CloudflareQuick => start_cloudflare_quick(config, local_port).await,
        TunnelKind::CloudflareNamed => start_cloudflare_named(config).await,
        TunnelKind::TailscaleFunnel => start_tailscale_funnel(config, local_port).await,
        TunnelKind::None => Ok(start_direct(config, local_port)),
    }
}

fn start_direct(config: &TunnelConfig, local_port: u16) -> ActiveTunnel {
    let url = config
        .public_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || format!("http://127.0.0.1:{local_port}"),
            |s| s.trim_end_matches('/').to_owned(),
        );

    ActiveTunnel {
        kind: TunnelKind::None,
        public_url: url,
        child: None,
        exited: Arc::new(AtomicBool::new(false)),
        shutting_down: Arc::new(AtomicBool::new(false)),
    }
}

async fn start_cloudflare_quick(
    config: &TunnelConfig,
    local_port: u16,
) -> TunnelResult<ActiveTunnel> {
    let bin = resolve_or_install_cloudflared(config.cloudflared_bin.as_deref()).await?;

    let target = format!("http://127.0.0.1:{local_port}");
    info!(binary = %bin.display(), target = %target, "Starting Cloudflare Quick Tunnel (zero-account)");

    let mut child = Command::new(&bin)
        .args(cloudflare_quick_args(&target))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                TunnelError::BinaryNotFound {
                    binary: bin.display().to_string(),
                    hint: "Install cloudflared or run with `--tunnel none`.".to_owned(),
                }
            } else {
                TunnelError::ProcessFailed(err.to_string())
            }
        })?;

    let stderr = child.stderr.take().ok_or_else(|| {
        TunnelError::ProcessFailed("failed to capture cloudflared stderr".to_owned())
    })?;

    let url_regex = Regex::new(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com")
        .map_err(|e| TunnelError::ProcessFailed(e.to_string()))?;

    let mut lines = BufReader::new(stderr).lines();
    let url = match wait_for_cloudflared_url(&mut lines, &url_regex, CLOUDFLARED_STARTUP_TIMEOUT)
        .await
    {
        Ok(url) => url,
        Err(err) => {
            let _ = child.kill().await;
            return Err(err);
        }
    };

    if let Err(err) = wait_for_cloudflared_registered(&mut lines, CLOUDFLARED_STARTUP_TIMEOUT).await
    {
        let _ = child.kill().await;
        return Err(err);
    }

    let exited = Arc::new(AtomicBool::new(false));
    let shutting_down = Arc::new(AtomicBool::new(false));
    let exited_flag = Arc::clone(&exited);
    let shutting_down_flag = Arc::clone(&shutting_down);

    // Drain remaining stderr in background so the pipe buffer never blocks cloudflared.
    tokio::spawn(async move {
        while let Ok(Some(line)) = lines.next_line().await {
            debug!(cloudflared = %line);
        }
        exited_flag.store(true, Ordering::Release);
        if !shutting_down_flag.load(Ordering::Acquire) {
            warn!(
                provider = "Cloudflare Quick Tunnel",
                "cloudflared stderr closed unexpectedly; tunnel process may have exited"
            );
        }
    });

    Ok(ActiveTunnel {
        kind: TunnelKind::CloudflareQuick,
        public_url: url,
        child: Some(child),
        exited,
        shutting_down,
    })
}

async fn start_cloudflare_named(config: &TunnelConfig) -> TunnelResult<ActiveTunnel> {
    let bin = resolve_or_install_cloudflared(config.cloudflared_bin.as_deref()).await?;

    let token = config
        .cloudflare_token
        .clone()
        .or_else(|| std::env::var("CLOUDFLARE_TUNNEL_TOKEN").ok())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            TunnelError::InvalidConfig(
                "Cloudflare Named Tunnel requires `tunnel.cloudflare_token` or `CLOUDFLARE_TUNNEL_TOKEN`"
                    .to_owned(),
            )
        })?;

    let public_url = config
        .public_url
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))
        .map(|s| s.trim_end_matches('/').to_owned())
        .ok_or_else(|| {
            TunnelError::InvalidConfig(
                "Cloudflare Named Tunnel requires an https:// `tunnel.public_url` (your configured hostname)"
                    .to_owned(),
            )
        })?;

    let mut child = Command::new(&bin)
        .args(cloudflare_named_args())
        .env("TUNNEL_TOKEN", &token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                TunnelError::BinaryNotFound {
                    binary: bin.display().to_string(),
                    hint: "Install cloudflared from https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/".to_owned(),
                }
            } else {
                TunnelError::ProcessFailed(err.to_string())
            }
        })?;

    let exited = Arc::new(AtomicBool::new(false));
    let shutting_down = Arc::new(AtomicBool::new(false));
    if let Some(stderr) = child.stderr.take() {
        let exited_flag = Arc::clone(&exited);
        let shutting_down_flag = Arc::clone(&shutting_down);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                debug!(cloudflared = %line);
            }
            exited_flag.store(true, Ordering::Release);
            if !shutting_down_flag.load(Ordering::Acquire) {
                warn!(
                    provider = "Cloudflare Named Tunnel",
                    "cloudflared stderr closed unexpectedly; tunnel process may have exited"
                );
            }
        });
    }

    Ok(ActiveTunnel {
        kind: TunnelKind::CloudflareNamed,
        public_url,
        child: Some(child),
        exited,
        shutting_down,
    })
}

#[cfg(any(windows, test))]
fn windows_tailscale_candidates(
    program_files: Option<&str>,
    program_files_x86: Option<&str>,
    local_app_data: Option<&str>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for base in [program_files, program_files_x86, local_app_data]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        candidates.push(PathBuf::from(base).join("Tailscale").join("tailscale.exe"));
    }
    candidates.push(PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"));
    candidates
}

fn find_in_path(bin_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{bin_name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn resolve_tailscale_from(
    configured: Option<&str>,
    path_hit: Option<PathBuf>,
    fallback_candidates: &[PathBuf],
) -> PathBuf {
    if let Some(explicit) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(explicit);
    }

    if let Some(found) = path_hit {
        return found;
    }

    if let Some(existing) = fallback_candidates.iter().find(|p| p.is_file()) {
        return existing.clone();
    }

    PathBuf::from("tailscale")
}

fn resolve_tailscale_binary(configured: Option<&str>) -> PathBuf {
    let path_hit = find_in_path("tailscale");
    #[cfg(windows)]
    let fallbacks = windows_tailscale_candidates(
        std::env::var("ProgramFiles").ok().as_deref(),
        std::env::var("ProgramFiles(x86)").ok().as_deref(),
        std::env::var("LOCALAPPDATA").ok().as_deref(),
    );
    #[cfg(not(windows))]
    let fallbacks: Vec<PathBuf> = Vec::new();

    resolve_tailscale_from(configured, path_hit, &fallbacks)
}

fn extract_tailscale_funnel_approval_url(output: &str) -> Option<String> {
    let start = output.find(TAILSCALE_FUNNEL_ENABLE_PREFIX)?;
    let rest = &output[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']'))
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(['.', ',', ';']);
    if url.is_empty() {
        None
    } else {
        Some(url.to_owned())
    }
}

fn format_tailscale_funnel_error(stderr: &str, stdout: &str) -> TunnelError {
    let combined = format!("{stderr}\n{stdout}");
    if let Some(url) = extract_tailscale_funnel_approval_url(&combined) {
        return TunnelError::ProcessFailed(format!(
            "Tailscale Funnel is not enabled on this tailnet. Enable it at: {url}"
        ));
    }

    let err_detail = stderr.trim();
    if !err_detail.is_empty() {
        return TunnelError::ProcessFailed(format!("tailscale funnel failed: {err_detail}"));
    }

    let out_detail = stdout.trim();
    if !out_detail.is_empty() {
        return TunnelError::ProcessFailed(format!("tailscale funnel failed: {out_detail}"));
    }

    TunnelError::ProcessFailed("tailscale funnel exited unexpectedly".to_owned())
}

fn append_captured_line(buffer: &Arc<Mutex<String>>, line: &str) {
    if let Ok(mut buf) = buffer.lock() {
        if !buf.is_empty() {
            buf.push('\n');
        }
        buf.push_str(line);
    }
}

fn read_captured_output(buffer: &Arc<Mutex<String>>) -> String {
    buffer.lock().map(|b| b.clone()).unwrap_or_default()
}

async fn start_tailscale_funnel(
    config: &TunnelConfig,
    local_port: u16,
) -> TunnelResult<ActiveTunnel> {
    let bin = resolve_tailscale_binary(config.tailscale_bin.as_deref());

    let public_url = if let Some(explicit) = config
        .public_url
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("https://"))
    {
        explicit.trim_end_matches('/').to_owned()
    } else {
        discover_tailscale_dns_name(&bin).await?
    };

    let port_arg = local_port.to_string();
    let mut child = Command::new(&bin)
        .args(["funnel", &port_arg])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                TunnelError::BinaryNotFound {
                    binary: bin.display().to_string(),
                    hint: "Install Tailscale from https://tailscale.com/download and enable Funnel on your tailnet.".to_owned(),
                }
            } else {
                TunnelError::ProcessFailed(err.to_string())
            }
        })?;

    let exited = Arc::new(AtomicBool::new(false));
    let shutting_down = Arc::new(AtomicBool::new(false));
    let stderr_buf = Arc::new(Mutex::new(String::new()));
    let stdout_buf = Arc::new(Mutex::new(String::new()));

    let stderr_task = child.stderr.take().map(|stderr| {
        let exited_flag = Arc::clone(&exited);
        let shutting_down_flag = Arc::clone(&shutting_down);
        let buf = Arc::clone(&stderr_buf);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                warn!(tailscale = %line);
                append_captured_line(&buf, &line);
            }
            exited_flag.store(true, Ordering::Release);
            if !shutting_down_flag.load(Ordering::Acquire) {
                warn!(
                    provider = "Tailscale Funnel",
                    "tailscale stderr closed unexpectedly; tunnel process may have exited"
                );
            }
        })
    });

    let stdout_task = child.stdout.take().map(|stdout| {
        let buf = Arc::clone(&stdout_buf);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                debug!(tailscale = %line);
                append_captured_line(&buf, &line);
            }
        })
    });

    if let Ok(wait_result) = tokio::time::timeout(TAILSCALE_STARTUP_GRACE, child.wait()).await {
        if let Some(task) = stderr_task {
            let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
        }
        if let Some(task) = stdout_task {
            let _ = tokio::time::timeout(Duration::from_millis(200), task).await;
        }

        let stderr_text = read_captured_output(&stderr_buf);
        let stdout_text = read_captured_output(&stdout_buf);
        return match wait_result {
            Ok(status) if status.success() => Err(TunnelError::ProcessFailed(
                "tailscale funnel exited before establishing a tunnel".to_owned(),
            )),
            Ok(_) => Err(format_tailscale_funnel_error(&stderr_text, &stdout_text)),
            Err(err) => Err(TunnelError::ProcessFailed(err.to_string())),
        };
    }

    Ok(ActiveTunnel {
        kind: TunnelKind::TailscaleFunnel,
        public_url,
        child: Some(child),
        exited,
        shutting_down,
    })
}

async fn discover_tailscale_dns_name(bin: &Path) -> TunnelResult<String> {
    let output = Command::new(bin)
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                TunnelError::BinaryNotFound {
                    binary: bin.display().to_string(),
                    hint: "Install Tailscale from https://tailscale.com/download.".to_owned(),
                }
            } else {
                TunnelError::ProcessFailed(err.to_string())
            }
        })?;

    if !output.status.success() {
        return Err(TunnelError::ProcessFailed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }

    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| TunnelError::ProcessFailed(format!("invalid tailscale status JSON: {e}")))?;

    let dns_name = parsed
        .pointer("/Self/DNSName")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim_end_matches('.'))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            TunnelError::InvalidConfig(
                "could not determine Tailscale MagicDNS hostname; set `tunnel.public_url` explicitly"
                    .to_owned(),
            )
        })?;

    Ok(format!("https://{dns_name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn direct_tunnel_defaults_to_localhost() {
        let cfg = TunnelConfig {
            kind: TunnelKind::None,
            ..TunnelConfig::default()
        };
        let active = start_tunnel(&cfg, 7878).await;
        assert!(active.is_ok());
        if let Ok(active) = active {
            assert_eq!(active.public_url(), "http://127.0.0.1:7878");
            assert_eq!(active.mcp_endpoint_url(), "http://127.0.0.1:7878/mcp");
            assert!(!active.has_exited());
        }
    }

    #[tokio::test]
    async fn direct_tunnel_respects_custom_public_url() {
        let cfg = TunnelConfig {
            kind: TunnelKind::None,
            public_url: Some("https://forge.example.com/".to_owned()),
            ..TunnelConfig::default()
        };
        let active = start_tunnel(&cfg, 7878).await;
        assert!(active.is_ok());
        if let Ok(active) = active {
            assert_eq!(active.public_url(), "https://forge.example.com");
            assert_eq!(active.mcp_endpoint_url(), "https://forge.example.com/mcp");
        }
    }

    #[test]
    fn cloudflare_quick_args_include_http2_protocol() {
        let args = cloudflare_quick_args("http://127.0.0.1:7878");
        assert_eq!(
            args,
            [
                "tunnel",
                "--no-autoupdate",
                "--protocol",
                "http2",
                "--url",
                "http://127.0.0.1:7878",
            ]
        );
    }

    #[test]
    fn cloudflare_named_args_include_http2_protocol() {
        let args = cloudflare_named_args();
        assert_eq!(
            args,
            ["tunnel", "--no-autoupdate", "--protocol", "http2", "run"]
        );
    }

    #[test]
    fn readiness_marker_matches_registered_connection_line() {
        assert!(is_cloudflared_connection_registered(
            "2026-12-30T10:00:00Z INF Registered tunnel connection connIndex=0 protocol=http2"
        ));
        assert!(!is_cloudflared_connection_registered(
            "2026-12-30T10:00:00Z INF Requesting new quick Tunnel on trycloudflare.com..."
        ));
    }

    #[tokio::test]
    async fn wait_for_cloudflared_url_and_registration_succeed() {
        let log = concat!(
            "INF Requesting new quick Tunnel\n",
            "INF |  https://example-test-123.trycloudflare.com  |\n",
            "INF Initializing tunnel\n",
            "INF Registered tunnel connection connIndex=0 protocol=http2\n",
        );
        let mut lines = BufReader::new(log.as_bytes()).lines();
        let url_regex = Regex::new(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com");
        assert!(url_regex.is_ok());
        if let Ok(url_regex) = url_regex {
            let url = wait_for_cloudflared_url(&mut lines, &url_regex, Duration::from_secs(1)).await;
            assert!(url.is_ok());
            assert_eq!(
                url.ok().as_deref(),
                Some("https://example-test-123.trycloudflare.com")
            );

            let registered =
                wait_for_cloudflared_registered(&mut lines, Duration::from_secs(1)).await;
            assert!(registered.is_ok());
        }
    }

    #[tokio::test]
    async fn wait_for_cloudflared_registered_fails_on_early_eof() {
        let log = "INF Initializing tunnel\n";
        let mut lines = BufReader::new(log.as_bytes()).lines();
        let res = wait_for_cloudflared_registered(&mut lines, Duration::from_secs(1)).await;
        assert!(matches!(
            res,
            Err(TunnelError::ProcessFailed(msg)) if msg.contains("exited before registering")
        ));
    }

    #[tokio::test]
    async fn wait_for_cloudflared_registered_fails_on_timeout() {
        let (mut writer, reader) = tokio::io::duplex(64);
        let mut lines = BufReader::new(reader).lines();
        let write_result = writer.write_all(b"INF Still connecting...\n").await;
        assert!(write_result.is_ok());

        let res = wait_for_cloudflared_registered(&mut lines, Duration::from_millis(50)).await;
        assert!(matches!(
            res,
            Err(TunnelError::ProcessFailed(msg)) if msg.contains("timed out waiting")
        ));
    }

    #[test]
    fn windows_tailscale_candidates_include_standard_locations() {
        let candidates = windows_tailscale_candidates(
            Some(r"D:\Apps"),
            Some(r"D:\Apps (x86)"),
            Some(r"C:\Users\dev\AppData\Local"),
        );
        assert_eq!(
            candidates,
            vec![
                PathBuf::from(r"D:\Apps").join("Tailscale").join("tailscale.exe"),
                PathBuf::from(r"D:\Apps (x86)")
                    .join("Tailscale")
                    .join("tailscale.exe"),
                PathBuf::from(r"C:\Users\dev\AppData\Local")
                    .join("Tailscale")
                    .join("tailscale.exe"),
                PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"),
            ]
        );
    }

    #[test]
    fn resolve_tailscale_prefers_explicit_then_path_then_fallback() {
        let dir = std::env::temp_dir().join(format!("skylatch-ts-test-{}", uuid::Uuid::new_v4()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let fallback = dir.join("tailscale.exe");
        assert!(std::fs::write(&fallback, b"").is_ok());
        let missing = dir.join("missing.exe");

        assert_eq!(
            resolve_tailscale_from(
                Some("/custom/tailscale"),
                Some(PathBuf::from("/usr/bin/tailscale")),
                std::slice::from_ref(&fallback),
            ),
            PathBuf::from("/custom/tailscale")
        );
        assert_eq!(
            resolve_tailscale_from(
                None,
                Some(PathBuf::from("/usr/bin/tailscale")),
                std::slice::from_ref(&fallback),
            ),
            PathBuf::from("/usr/bin/tailscale")
        );
        assert_eq!(
            resolve_tailscale_from(None, None, &[missing, fallback.clone()]),
            fallback
        );
        assert_eq!(
            resolve_tailscale_from(None, None, &[]),
            PathBuf::from("tailscale")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_tailscale_funnel_approval_url_parses_link_from_output() {
        let stderr = "Funnel is not enabled on your tailnet.\nTo enable, visit:\n\n\thttps://login.tailscale.com/f/funnel?node=n123abc456.\n";
        let url = extract_tailscale_funnel_approval_url(stderr);
        assert_eq!(
            url.as_deref(),
            Some("https://login.tailscale.com/f/funnel?node=n123abc456")
        );

        let err = format_tailscale_funnel_error("", stderr);
        assert!(matches!(
            err,
            TunnelError::ProcessFailed(msg)
                if msg.contains("https://login.tailscale.com/f/funnel?node=n123abc456")
        ));

        assert!(extract_tailscale_funnel_approval_url("generic failure").is_none());
    }
}
