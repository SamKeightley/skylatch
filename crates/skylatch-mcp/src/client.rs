//! Safe stdio JSON-RPC 2.0 MCP client and downstream server multiplexer.
//!
//! Spawns configured downstream MCP servers directly (never via a shell),
//! scrubs sensitive host environment variables, enforces per-request timeouts
//! and bounded `stdout` / `stderr` buffers, namespaces discovered tools under
//! `<server>__<tool>` without shadowing built-in tools, and shuts down cleanly.

use std::collections::{BTreeMap, HashSet};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::{Value, json};
use skylatch_core::{
    McpServerConfig, SCRUBBED_ENV_VARS, is_scrubbed_env_var, is_valid_mcp_server_name,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::error::{McpError, McpResult};
use crate::protocol::{
    CallToolResult, ContentBlock, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse,
    PREFERRED_PROTOCOL_VERSION, RequestId, ToolDefinition,
};
use crate::server::{BoxFuture, ToolContext, ToolHandler};

/// Separator placed between a downstream server alias and its tool name.
pub const NAMESPACE_SEPARATOR: &str = "__";

/// Default timeout applied to downstream `initialize`, `tools/list`, and `tools/call` requests.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Default maximum byte length permitted for a single line-delimited JSON-RPC frame from `stdout` (8 MiB).
pub const DEFAULT_MAX_STDOUT_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Default maximum number of `stderr` bytes retained in memory per downstream server (64 KiB).
pub const DEFAULT_MAX_STDERR_BYTES: usize = 64 * 1024;

/// Maximum pagination hops followed when calling `tools/list` on a downstream server.
const MAX_TOOL_LIST_PAGES: usize = 16;

/// Returns the namespaced MCP tool name `<server>__<tool>`.
pub fn namespaced_tool_name(server: &str, tool: &str) -> String {
    format!("{server}{NAMESPACE_SEPARATOR}{tool}")
}

/// Runtime limits enforced on each downstream stdio MCP client connection.
#[derive(Debug, Clone, Copy)]
pub struct ClientLimits {
    /// Maximum duration to wait for a single JSON-RPC request/response round-trip.
    pub request_timeout: Duration,
    /// Maximum byte length allowed for any single `stdout` line.
    pub max_stdout_line_bytes: usize,
    /// Maximum `stderr` bytes retained in memory (excess is drained and discarded).
    pub max_stderr_bytes: usize,
}

impl Default for ClientLimits {
    fn default() -> Self {
        Self {
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            max_stdout_line_bytes: DEFAULT_MAX_STDOUT_LINE_BYTES,
            max_stderr_bytes: DEFAULT_MAX_STDERR_BYTES,
        }
    }
}

struct ClientIo {
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    child: Option<Child>,
}

/// Live client connection to a single downstream stdio MCP server subprocess.
pub struct McpStdioClient {
    server_name: String,
    limits: ClientLimits,
    next_id: AtomicI64,
    io: Mutex<ClientIo>,
    stderr_buf: Arc<StdMutex<Vec<u8>>>,
    stderr_task: Mutex<Option<JoinHandle<()>>>,
}

impl McpStdioClient {
    /// Spawns `config.command` directly (no shell), scrubs sensitive environment
    /// variables, and completes the MCP `initialize` / `notifications/initialized`
    /// handshake within `limits.request_timeout`.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::InvalidParams`] if `server_name` or `config.command` is
    /// invalid, or [`McpError::Internal`] if spawning or initializing fails or times out.
    pub async fn spawn_and_initialize(
        server_name: impl Into<String>,
        config: &McpServerConfig,
        limits: ClientLimits,
    ) -> McpResult<Self> {
        let server_name = server_name.into();
        if !is_valid_mcp_server_name(&server_name) {
            return Err(McpError::InvalidParams(format!(
                "invalid downstream MCP server name '{server_name}'"
            )));
        }
        if config.command.trim().is_empty() {
            return Err(McpError::InvalidParams(format!(
                "downstream MCP server '{server_name}' has an empty command"
            )));
        }

        let mut cmd = Command::new(&config.command);
        cmd.args(&config.args);
        if let Some(cwd) = &config.cwd {
            cmd.current_dir(cwd);
        }
        for var in SCRUBBED_ENV_VARS {
            cmd.env_remove(var);
        }
        for (key, value) in &config.env {
            if !is_scrubbed_env_var(key) {
                cmd.env(key, value);
            }
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|err| {
            McpError::Internal(format!(
                "failed to spawn downstream MCP server '{server_name}' ('{}'): {err}",
                config.command
            ))
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            McpError::Internal(format!(
                "downstream MCP server '{server_name}' stdin pipe unavailable"
            ))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            McpError::Internal(format!(
                "downstream MCP server '{server_name}' stdout pipe unavailable"
            ))
        })?;
        let stderr_pipe = child.stderr.take();

        let stderr_buf = Arc::new(StdMutex::new(Vec::new()));
        let stderr_cap = limits.max_stderr_bytes.max(1024);
        let stderr_buf_clone = Arc::clone(&stderr_buf);
        let stderr_task = tokio::spawn(async move {
            let Some(mut pipe) = stderr_pipe else {
                return;
            };
            let mut chunk = [0_u8; 4096];
            loop {
                match pipe.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut buf) = stderr_buf_clone.lock()
                            && buf.len() < stderr_cap
                        {
                            let remaining = stderr_cap - buf.len();
                            let to_copy = n.min(remaining);
                            buf.extend_from_slice(&chunk[..to_copy]);
                        }
                    }
                }
            }
        });

        let client = Self {
            server_name,
            limits,
            next_id: AtomicI64::new(1),
            io: Mutex::new(ClientIo {
                stdin: Some(stdin),
                stdout: BufReader::new(stdout),
                child: Some(child),
            }),
            stderr_buf,
            stderr_task: Mutex::new(Some(stderr_task)),
        };

        if let Err(err) = client.initialize().await {
            client.shutdown().await;
            return Err(err);
        }

        Ok(client)
    }

    /// Returns the downstream server alias.
    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    /// Returns the bounded `stderr` output captured so far from the subprocess.
    pub fn captured_stderr(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|buf| String::from_utf8_lossy(&buf).into_owned())
            .unwrap_or_default()
    }

    async fn initialize(&self) -> McpResult<()> {
        let params = json!({
            "protocolVersion": PREFERRED_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "skylatch",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        let _ = self.request("initialize", Some(params)).await?;
        self.notify("notifications/initialized", None).await?;
        Ok(())
    }

    /// Lists all tools advertised by the downstream server (un-namespaced).
    ///
    /// # Errors
    ///
    /// Returns [`McpError::Internal`] on transport failure, timeout, or invalid response payload.
    pub async fn list_tools(&self) -> McpResult<Vec<ToolDefinition>> {
        let mut all_tools = Vec::new();
        let mut cursor: Option<String> = None;

        for _ in 0..MAX_TOOL_LIST_PAGES {
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let result = self.request("tools/list", params).await?;
            let tools_val = result
                .get("tools")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            let page: Vec<ToolDefinition> = serde_json::from_value(tools_val).map_err(|err| {
                McpError::Internal(format!(
                    "downstream server '{}' returned invalid tools/list payload: {err}",
                    self.server_name
                ))
            })?;
            all_tools.extend(page);

            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }

        Ok(all_tools)
    }

    /// Invokes `tool_name` on the downstream server with `arguments`.
    ///
    /// # Errors
    ///
    /// Returns [`McpError::Internal`] if the transport fails, times out, or the
    /// downstream server returns a JSON-RPC error or malformed result.
    pub async fn call_tool(&self, tool_name: &str, arguments: Value) -> McpResult<CallToolResult> {
        let params = json!({
            "name": tool_name,
            "arguments": arguments,
        });
        let result = self.request("tools/call", Some(params)).await?;
        Ok(decode_call_tool_result(&result))
    }

    /// Cleanly shuts down the downstream subprocess, waiting briefly after closing
    /// `stdin` before terminating it if still running.
    pub async fn shutdown(&self) {
        let mut io = self.io.lock().await;
        // Drop stdin first so well-behaved stdio servers see EOF and exit cleanly.
        drop(io.stdin.take());
        if let Some(mut child) = io.child.take() {
            let exited = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            if exited.is_err() {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            }
        }
        drop(io);

        let stderr_handle = self.stderr_task.lock().await.take();
        if let Some(handle) = stderr_handle {
            handle.abort();
        }
    }

    async fn notify(&self, method: &str, params: Option<Value>) -> McpResult<()> {
        let frame = JsonRpcNotification::new(method, params);
        let encoded = serde_json::to_string(&frame).map_err(|err| {
            McpError::Internal(format!(
                "failed to serialize notification for '{}': {err}",
                self.server_name
            ))
        })?;
        let mut io = self.io.lock().await;
        let stdin = io.stdin.as_mut().ok_or_else(|| {
            McpError::Internal(format!(
                "downstream server '{}' is shut down",
                self.server_name
            ))
        })?;
        tokio::time::timeout(self.limits.request_timeout, async {
            stdin.write_all(encoded.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        })
        .await
        .map_err(|_| {
            McpError::Internal(format!(
                "timed out writing notification '{method}' to downstream server '{}'",
                self.server_name
            ))
        })?
        .map_err(|err| {
            McpError::Internal(format!(
                "failed to write notification '{method}' to downstream server '{}': {err}",
                self.server_name
            ))
        })
    }

    #[allow(clippy::too_many_lines)]
    async fn request(&self, method: &str, params: Option<Value>) -> McpResult<Value> {
        let id_num = self.next_id.fetch_add(1, Ordering::Relaxed);
        let target_id = RequestId::Number(id_num);
        let req = JsonRpcRequest {
            jsonrpc: "2.0".to_owned(),
            id: Some(target_id.clone()),
            method: method.to_owned(),
            params,
        };
        let encoded = serde_json::to_string(&req).map_err(|err| {
            McpError::Internal(format!(
                "failed to serialize request '{method}' for '{}': {err}",
                self.server_name
            ))
        })?;

        let timeout = self.limits.request_timeout;
        let max_line = self.limits.max_stdout_line_bytes.max(1024);
        let server_name = self.server_name.clone();

        let mut io = self.io.lock().await;
        let fut = async {
            let stdin = io.stdin.as_mut().ok_or_else(|| {
                McpError::Internal(format!("downstream server '{server_name}' is shut down"))
            })?;
            stdin.write_all(encoded.as_bytes()).await.map_err(|err| {
                McpError::Internal(format!(
                    "failed to write '{method}' to downstream server '{server_name}': {err}"
                ))
            })?;
            stdin.write_all(b"\n").await.map_err(|err| {
                McpError::Internal(format!(
                    "failed to write newline to downstream server '{server_name}': {err}"
                ))
            })?;
            stdin.flush().await.map_err(|err| {
                McpError::Internal(format!(
                    "failed to flush stdin for downstream server '{server_name}': {err}"
                ))
            })?;

            let mut buf = Vec::new();
            loop {
                buf.clear();
                let limit_u64 = u64::try_from(max_line).unwrap_or(u64::MAX);
                let n = (&mut io.stdout)
                    .take(limit_u64.saturating_add(1))
                    .read_until(b'\n', &mut buf)
                    .await
                    .map_err(|err| {
                        McpError::Internal(format!(
                            "stdout read error from downstream server '{server_name}': {err}"
                        ))
                    })?;
                if n == 0 {
                    return Err(McpError::Internal(format!(
                        "downstream server '{server_name}' closed stdout unexpectedly"
                    )));
                }
                if buf.len() > max_line {
                    return Err(McpError::Internal(format!(
                        "downstream server '{server_name}' exceeded {max_line}-byte stdout frame limit"
                    )));
                }
                let line = std::str::from_utf8(&buf).map_err(|err| {
                    McpError::Internal(format!(
                        "downstream server '{server_name}' emitted invalid UTF-8: {err}"
                    ))
                })?;
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    return Err(McpError::Internal(format!(
                        "downstream server '{server_name}' emitted invalid JSON-RPC frame"
                    )));
                };

                // Ignore server-initiated notifications (frames without an `id`).
                if value.get("id").is_none_or(Value::is_null) {
                    continue;
                }

                let resp: JsonRpcResponse = serde_json::from_value(value).map_err(|err| {
                    McpError::Internal(format!(
                        "downstream server '{server_name}' emitted malformed JSON-RPC response: {err}"
                    ))
                })?;

                if resp.id.as_ref() != Some(&target_id) {
                    continue;
                }

                if let Some(err) = resp.error {
                    return Err(McpError::Internal(format!(
                        "downstream server '{server_name}' error ({}): {}",
                        err.code, err.message
                    )));
                }

                return Ok(resp.result.unwrap_or(Value::Null));
            }
        };

        tokio::time::timeout(timeout, fut).await.map_err(|_| {
            McpError::Internal(format!(
                "downstream server '{server_name}' timed out after {}ms on '{method}'",
                timeout.as_millis()
            ))
        })?
    }
}

/// Decodes a downstream `tools/call` JSON payload into [`CallToolResult`],
/// degrading any unsupported non-text content blocks to descriptive text blocks
/// so responses never fail to deserialize.
fn decode_call_tool_result(value: &Value) -> CallToolResult {
    let is_error = value
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let structured_content = value.get("structuredContent").cloned();
    let mut content = Vec::new();

    if let Some(items) = value.get("content").and_then(Value::as_array) {
        for item in items {
            let block_type = item.get("type").and_then(Value::as_str).unwrap_or("text");
            if block_type == "text"
                && let Some(text) = item.get("text").and_then(Value::as_str)
            {
                content.push(ContentBlock::Text {
                    text: text.to_owned(),
                });
            } else {
                content.push(ContentBlock::Text {
                    text: item.to_string(),
                });
            }
        }
    }

    if content.is_empty() && !value.is_null() {
        content.push(ContentBlock::Text {
            text: value.to_string(),
        });
    }

    CallToolResult {
        content,
        structured_content,
        is_error,
    }
}

/// Proxy [`ToolHandler`] forwarding calls to a single tool on a downstream [`McpStdioClient`].
pub struct ProxiedToolHandler {
    client: Arc<McpStdioClient>,
    remote_name: String,
    definition: ToolDefinition,
}

impl ProxiedToolHandler {
    /// Creates a new proxied tool handler exposing `definition` and forwarding to `remote_name`.
    pub fn new(
        client: Arc<McpStdioClient>,
        remote_name: impl Into<String>,
        definition: ToolDefinition,
    ) -> Self {
        Self {
            client,
            remote_name: remote_name.into(),
            definition,
        }
    }
}

impl ToolHandler for ProxiedToolHandler {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    fn call(&self, args: Value, _ctx: ToolContext) -> BoxFuture<'_, CallToolResult> {
        let client = Arc::clone(&self.client);
        let remote_name = self.remote_name.clone();
        Box::pin(async move {
            match client.call_tool(&remote_name, args).await {
                Ok(res) => res,
                Err(err) => CallToolResult::error(err.to_string()),
            }
        })
    }
}

/// Per-server startup status recorded by [`DownstreamMcpManager`].
#[derive(Debug, Clone)]
pub struct DownstreamServerStatus {
    /// Configured server alias.
    pub name: String,
    /// Whether the server started and initialized successfully.
    pub connected: bool,
    /// Number of non-colliding tools registered under `<name>__<tool>`.
    pub tool_count: usize,
    /// Optional error message when startup failed or tools were skipped.
    pub error: Option<String>,
}

/// Multiplexer managing zero or more downstream stdio MCP server connections.
pub struct DownstreamMcpManager {
    clients: BTreeMap<String, Arc<McpStdioClient>>,
    handlers: Vec<Arc<dyn ToolHandler>>,
    statuses: Vec<DownstreamServerStatus>,
}

impl DownstreamMcpManager {
    /// Starts all enabled downstream servers in `configs`, discovers their tools
    /// under `<server>__<tool>` namespaces, and skips any tool name that collides
    /// with `reserved_names` (such as Skylatch's 34 built-in tools) or another server.
    ///
    /// Failures on individual downstream servers are recorded in [`Self::statuses`]
    /// rather than aborting startup of the remaining servers.
    pub async fn start_all(
        configs: &BTreeMap<String, McpServerConfig>,
        reserved_names: &HashSet<String>,
        limits: ClientLimits,
    ) -> Self {
        let mut clients = BTreeMap::new();
        let mut handlers: Vec<Arc<dyn ToolHandler>> = Vec::new();
        let mut statuses = Vec::new();
        let mut taken_names: HashSet<String> = reserved_names.clone();

        for (name, cfg) in configs {
            if cfg.disabled {
                continue;
            }
            if !is_valid_mcp_server_name(name) {
                statuses.push(DownstreamServerStatus {
                    name: name.clone(),
                    connected: false,
                    tool_count: 0,
                    error: Some(format!("invalid server name '{name}'")),
                });
                continue;
            }

            let client = match McpStdioClient::spawn_and_initialize(name, cfg, limits).await {
                Ok(c) => Arc::new(c),
                Err(err) => {
                    statuses.push(DownstreamServerStatus {
                        name: name.clone(),
                        connected: false,
                        tool_count: 0,
                        error: Some(err.to_string()),
                    });
                    continue;
                }
            };

            match client.list_tools().await {
                Ok(tools) => {
                    let mut registered = 0_usize;
                    let mut skipped = 0_usize;
                    for mut def in tools {
                        let remote_name = def.name.clone();
                        let fq_name = namespaced_tool_name(name, &remote_name);
                        if !taken_names.insert(fq_name.clone()) {
                            skipped += 1;
                            continue;
                        }
                        def.name = fq_name;
                        handlers.push(Arc::new(ProxiedToolHandler::new(
                            Arc::clone(&client),
                            remote_name,
                            def,
                        )));
                        registered += 1;
                    }
                    let error = (skipped > 0)
                        .then(|| format!("skipped {skipped} tool(s) due to name collision"));
                    clients.insert(name.clone(), client);
                    statuses.push(DownstreamServerStatus {
                        name: name.clone(),
                        connected: true,
                        tool_count: registered,
                        error,
                    });
                }
                Err(err) => {
                    client.shutdown().await;
                    statuses.push(DownstreamServerStatus {
                        name: name.clone(),
                        connected: false,
                        tool_count: 0,
                        error: Some(err.to_string()),
                    });
                }
            }
        }

        Self {
            clients,
            handlers,
            statuses,
        }
    }

    /// Returns cloned proxied [`ToolHandler`]s for all connected downstream servers.
    pub fn tool_handlers(&self) -> Vec<Arc<dyn ToolHandler>> {
        self.handlers.clone()
    }

    /// Returns per-server startup statuses for logging and diagnostics.
    pub fn statuses(&self) -> &[DownstreamServerStatus] {
        &self.statuses
    }

    /// Cleanly shuts down all connected downstream MCP server subprocesses.
    pub async fn shutdown(&self) {
        for client in self.clients.values() {
            client.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOCK_SERVER_SCRIPT: &str = r#"
import json, os, sys, time

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock-mcp", "version": "1.0"}
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": mid,
            "result": {
                "tools": [
                    {
                        "name": "echo",
                        "description": "Echoes arguments and env check",
                        "inputSchema": {"type": "object"}
                    },
                    {
                        "name": "sleep",
                        "description": "Sleeps to trigger timeout",
                        "inputSchema": {"type": "object"}
                    },
                    {
                        "name": "huge",
                        "description": "Emits oversized stdout line",
                        "inputSchema": {"type": "object"}
                    }
                ]
            }
        }) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        params = msg.get("params") or {}
        name = params.get("name")
        args = params.get("arguments") or {}
        if name == "echo":
            sys.stderr.write("mock stderr line\n")
            sys.stderr.flush()
            payload = {
                "args": args,
                "custom": os.environ.get("MOCK_CUSTOM_VAR"),
                "cf_token": os.environ.get("CLOUDFLARE_TUNNEL_TOKEN"),
                "tunnel_token": os.environ.get("TUNNEL_TOKEN"),
                "skylatch_cfg": os.environ.get("SKYLATCH_CONFIG"),
            }
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {
                    "content": [{"type": "text", "text": json.dumps(payload)}],
                    "isError": False
                }
            }) + "\n")
            sys.stdout.flush()
        elif name == "sleep":
            time.sleep(3.0)
            sys.stdout.write(json.dumps({
                "jsonrpc": "2.0",
                "id": mid,
                "result": {"content": [{"type": "text", "text": "done"}]}
            }) + "\n")
            sys.stdout.flush()
        elif name == "huge":
            sys.stdout.write("x" * 16384 + "\n")
            sys.stdout.flush()
"#;

    fn mock_config() -> McpServerConfig {
        let mut env = BTreeMap::new();
        env.insert("MOCK_CUSTOM_VAR".to_owned(), "hello-world".to_owned());
        env.insert(
            "CLOUDFLARE_TUNNEL_TOKEN".to_owned(),
            "must-be-stripped".to_owned(),
        );
        env.insert("TUNNEL_TOKEN".to_owned(), "must-be-stripped".to_owned());
        env.insert("SKYLATCH_CONFIG".to_owned(), "/must/be/stripped".to_owned());
        let python_cmd = if cfg!(windows) { "python" } else { "python3" };
        McpServerConfig {
            command: python_cmd.to_owned(),
            args: vec![
                "-u".to_owned(),
                "-c".to_owned(),
                MOCK_SERVER_SCRIPT.to_owned(),
            ],
            env,
            cwd: None,
            disabled: false,
        }
    }

    #[test]
    fn namespace_format_uses_double_underscore() {
        assert_eq!(namespaced_tool_name("docs", "search"), "docs__search");
    }

    #[tokio::test]
    async fn multiplexer_initializes_lists_calls_scrubs_env_and_shuts_down() {
        let mut configs = BTreeMap::new();
        configs.insert("mock".to_owned(), mock_config());
        configs.insert(
            "disabled_srv".to_owned(),
            McpServerConfig {
                command: "nonexistent-command".to_owned(),
                args: Vec::new(),
                env: BTreeMap::new(),
                cwd: None,
                disabled: true,
            },
        );

        let mut reserved = HashSet::new();
        reserved.insert("mock__huge".to_owned());

        let limits = ClientLimits {
            request_timeout: Duration::from_secs(5),
            max_stdout_line_bytes: 8192,
            max_stderr_bytes: 4096,
        };
        let mgr = DownstreamMcpManager::start_all(&configs, &reserved, limits).await;

        assert_eq!(mgr.statuses().len(), 1);
        assert!(mgr.statuses()[0].connected);
        assert_eq!(mgr.statuses()[0].tool_count, 2);
        assert!(mgr.statuses()[0].error.is_some());

        let names: Vec<String> = mgr
            .tool_handlers()
            .into_iter()
            .map(|h| h.definition().name)
            .collect();
        assert!(names.contains(&"mock__echo".to_owned()));
        assert!(names.contains(&"mock__sleep".to_owned()));
        assert!(!names.contains(&"mock__huge".to_owned()));

        let echo = mgr
            .tool_handlers()
            .into_iter()
            .find(|h| h.definition().name == "mock__echo");
        assert!(echo.is_some());
        if let Some(echo) = echo {
            let (tx, _rx) = tokio::sync::broadcast::channel(8);
            let ctx = ToolContext::new("test".to_owned(), None, None, tx);
            let res = echo.call(json!({"msg": "ping"}), ctx).await;
            assert!(!res.is_error);
            let first = res.content.first();
            assert!(first.is_some());
            if let Some(ContentBlock::Text { text }) = first {
                let parsed: Result<Value, _> = serde_json::from_str(text);
                assert!(parsed.is_ok());
                if let Ok(val) = parsed {
                    assert_eq!(
                        val.pointer("/args/msg").and_then(Value::as_str),
                        Some("ping")
                    );
                    assert_eq!(
                        val.get("custom").and_then(Value::as_str),
                        Some("hello-world")
                    );
                    assert!(val.get("cf_token").is_some_and(Value::is_null));
                    assert!(val.get("tunnel_token").is_some_and(Value::is_null));
                    assert!(val.get("skylatch_cfg").is_some_and(Value::is_null));
                }
            }
        }

        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn client_enforces_timeout_and_bounded_stdout() {
        let limits = ClientLimits {
            request_timeout: Duration::from_millis(300),
            max_stdout_line_bytes: 2048,
            max_stderr_bytes: 1024,
        };
        let client = McpStdioClient::spawn_and_initialize("mock", &mock_config(), limits).await;
        assert!(client.is_ok());
        if let Ok(client) = client {
            let timeout_res = client.call_tool("sleep", json!({})).await;
            assert!(timeout_res.is_err());
            if let Err(err) = timeout_res {
                assert!(err.to_string().contains("timed out"));
            }
            client.shutdown().await;
        }

        let limits_small = ClientLimits {
            request_timeout: Duration::from_secs(5),
            max_stdout_line_bytes: 2048,
            max_stderr_bytes: 1024,
        };
        let client2 =
            McpStdioClient::spawn_and_initialize("mock", &mock_config(), limits_small).await;
        assert!(client2.is_ok());
        if let Ok(client2) = client2 {
            let huge_res = client2.call_tool("huge", json!({})).await;
            assert!(huge_res.is_err());
            if let Err(err) = huge_res {
                assert!(err.to_string().contains("stdout frame limit"));
            }
            client2.shutdown().await;
        }
    }
}
