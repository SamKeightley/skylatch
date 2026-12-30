//! Shared UI navigation, filter, draft form, and notification types for `SkylatchApp`.

use std::time::Instant;

use skylatch_core::{AuditOutcome, PermissionTier, TunnelKind};
use skylatch_ui::{Icon, Tone};

/// Primary navigation sections in the desktop sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    /// Live bridge hero banner, setup checklist, KPIs, and Quick Connect.
    Overview,
    /// Interactive approval queue for mutating agent tool calls.
    Approvals,
    /// Repository registration, segmented permission tiers, and animated safety switches.
    Repositories,
    /// Live searchable Master-Detail audit trail of every agent tool invocation.
    Activity,
    /// Active MCP sessions and authorized OAuth 2.1 clients.
    Clients,
    /// Tunnel, server ports, theme, and local toolchain doctor.
    Settings,
}

impl NavTab {
    /// Returns the human-readable title and vector icon for this screen.
    pub const fn meta(self) -> (&'static str, Icon) {
        match self {
            Self::Overview => ("Overview", Icon::Overview),
            Self::Approvals => ("Approvals", Icon::Shield),
            Self::Repositories => ("Repositories", Icon::Folder),
            Self::Activity => ("Activity", Icon::Activity),
            Self::Clients => ("Clients & Auth", Icon::Link),
            Self::Settings => ("Settings & Doctor", Icon::Settings),
        }
    }
}

/// Quick-Connect mode shown on the Overview screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectTab {
    /// Cloud web chat connectors (Gemini, Claude, `ChatGPT` via OAuth 2.1).
    WebChat,
    /// Gemini CLI / IDE HTTP JSON config.
    CliHttp,
    /// Local stdio JSON config (zero ports).
    Stdio,
}

/// Filter applied to the live activity log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditFilter {
    /// Show all audit events.
    All,
    /// Show only successful actions.
    Success,
    /// Show only policy-denied actions.
    Denied,
    /// Show only failed actions.
    Error,
}

impl AuditFilter {
    /// Returns `true` if `outcome` matches this filter.
    pub const fn matches(self, outcome: AuditOutcome) -> bool {
        match self {
            Self::All => true,
            Self::Success => matches!(outcome, AuditOutcome::Success),
            Self::Denied => matches!(outcome, AuditOutcome::Denied),
            Self::Error => matches!(outcome, AuditOutcome::Error),
        }
    }
}

/// Editable form state for registering a new local repository.
#[derive(Debug, Default)]
pub struct AddRepoForm {
    /// Whether the inline Add Repository drawer is expanded.
    pub open: bool,
    /// Repository alias.
    pub name: String,
    /// Local filesystem directory path.
    pub path: String,
    /// Selected permission tier.
    pub tier: PermissionTier,
    /// Optional human-readable description.
    pub description: String,
}

/// Editable form state for server & tunnel settings.
#[derive(Debug, Clone)]
pub struct SettingsDraft {
    /// Selected tunnel provider kind.
    pub tunnel_kind: TunnelKind,
    /// Optional explicit public HTTPS URL.
    pub public_url: String,
    /// Optional Cloudflare Named Tunnel token.
    pub cloudflare_token: String,
    /// MCP Streamable HTTP port.
    pub mcp_port: String,
    /// Local-only Web Dashboard port.
    pub dashboard_port: String,
    /// Whether the Web Dashboard listener is enabled alongside the desktop app.
    pub dashboard_enabled: bool,
    /// Command timeout in seconds.
    pub timeout_secs: String,
}

/// Ephemeral bottom-right toast banner.
#[derive(Debug, Clone)]
pub struct Toast {
    /// Message text.
    pub message: String,
    /// Semantic tone.
    pub tone: Tone,
    /// Instant after which the toast disappears.
    pub expires_at: Instant,
}
