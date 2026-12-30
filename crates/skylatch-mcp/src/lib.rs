//! Model Context Protocol (MCP) JSON-RPC 2.0 server engine and stdio transport.
//!
//! Implements the MCP Streamable HTTP & stdio specification (`2025-03-26` and
//! `2025-06-18`, with backward compatibility for `2024-11-05`), including Tools,
//! Resources, Resource Templates, Prompts, and stateful session tracking.

#![forbid(unsafe_code)]

pub mod client;
pub mod error;
pub mod protocol;
pub mod server;
pub mod stdio;

pub use client::{
    ClientLimits, DEFAULT_MAX_STDERR_BYTES, DEFAULT_MAX_STDOUT_LINE_BYTES, DEFAULT_REQUEST_TIMEOUT,
    DownstreamMcpManager, DownstreamServerStatus, McpStdioClient, NAMESPACE_SEPARATOR,
    ProxiedToolHandler, namespaced_tool_name,
};
pub use error::{McpError, McpResult};
pub use protocol::{
    CallToolResult, ContentBlock, GetPromptResult, JsonRpcError, JsonRpcNotification,
    JsonRpcRequest, JsonRpcResponse, PromptArgument, PromptDefinition, PromptMessage,
    ReadResourceResult, RequestId, ResourceContents, ResourceDefinition, ResourceTemplate,
    ToolAnnotations, ToolDefinition,
};
pub use server::{
    BoxFuture, McpServer, PromptHandler, ResourceHandler, SessionInfo, ToolContext, ToolHandler,
};
pub use stdio::run_stdio;
