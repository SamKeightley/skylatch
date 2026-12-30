//! Top-level `eframe::App` state, embedded Tokio runtime, architectural shell,
//! persistent top command bar, and global `Ctrl+K` Command Palette.

mod chrome;
mod commands;
mod lifecycle;
mod types;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Align, Frame, Layout, Margin, vec2};
use skylatch_core::PermissionTier;
use skylatch_server::{BridgeController, ProbeResult, ToolCheck, run_toolchain_doctor};
use skylatch_ui::{ThemeMode, Tone, apply_theme, install_fonts, space};

pub use self::types::{AddRepoForm, AuditFilter, ConnectTab, NavTab, SettingsDraft, Toast};
use crate::tray::{SystemTray, TrayCloseState};
use crate::views;

/// Maximum comfortable reading width for the centered main canvas.
const MAX_CONTENT_WIDTH: f32 = 940.0;

/// Main `Skylatch` desktop application implementing [`eframe::App`].
#[allow(clippy::struct_excessive_bools)]
pub struct SkylatchApp {
    /// Multi-threaded Tokio runtime hosting the embedded MCP server and tunnel.
    pub runtime: tokio::runtime::Runtime,
    /// Thread-safe bridge controller shared with async background tasks.
    pub controller: BridgeController,
    /// Current light/dark theme mode.
    pub theme: ThemeMode,
    /// Active sidebar tab.
    pub tab: NavTab,
    /// Whether the persistent Bearer token is revealed in plaintext.
    pub reveal_token: bool,
    /// Draft inputs for the Add Repository drawer.
    pub add_repo: AddRepoForm,
    /// Filter for the Activity tab.
    pub audit_filter: AuditFilter,
    /// Search substring for the Activity tab.
    pub audit_search: String,
    /// Currently selected audit event ID for the Master-Detail Event Inspector.
    pub selected_audit_id: Option<String>,
    /// Draft inputs for Settings.
    pub settings: SettingsDraft,
    /// Active Quick Connect sub-tab on Overview.
    pub connect_tab: ConnectTab,
    /// Whether manual OAuth Client ID & Secret are expanded.
    pub show_manual_oauth: bool,
    /// Whether the `Ctrl+K` Command Palette overlay is currently open.
    pub palette_open: bool,
    /// Live search query inside the Command Palette.
    pub palette_query: String,
    /// Highlighted row index inside the filtered Command Palette results.
    pub palette_selected: usize,
    /// Whether the Command Palette text field should grab focus on this frame.
    palette_focus_pending: bool,
    /// Latest live end-to-end MCP endpoint probe result.
    pub probe_result: Arc<Mutex<Option<ProbeResult>>>,
    /// Cached toolchain doctor checks populated asynchronously.
    pub doctor_results: Arc<Mutex<Vec<ToolCheck>>>,
    /// Pending approval IDs already surfaced via OS window-attention notification.
    pub seen_approval_ids: HashSet<String>,
    /// Per-approval draft feedback notes entered by the local owner.
    pub approval_notes: HashMap<String, String>,
    /// Toast messages queued by background async tasks (e.g. Git worktree operations).
    pub async_notice: Arc<Mutex<Option<(String, Tone)>>>,
    /// Currently visible toast message.
    pub toast: Option<Toast>,
    /// Native system tray controller (`cfg(windows)` active, stub elsewhere).
    tray: Option<SystemTray>,
    /// Hide-to-tray vs exit state machine for OS window close events.
    tray_close: TrayCloseState,
    /// Guards eager tray-quit and `on_exit` shutdown so `controller.stop()` runs once.
    shutdown_started: bool,
}

impl SkylatchApp {
    /// Initializes native fonts, loads `config.toml`, launches the background
    /// bridge automatically, and configures the initial **Obsidian Slate** theme.
    ///
    /// # Errors
    ///
    /// Returns an error string if the Tokio runtime or configuration fails to load.
    pub fn new(cc: &eframe::CreationContext<'_>, config_path: PathBuf) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .build()
            .map_err(|e| format!("failed to build Tokio runtime: {e}"))?;

        let controller = BridgeController::load(config_path).map_err(|e| e.to_string())?;
        let snap = controller.snapshot();

        let settings = SettingsDraft {
            tunnel_kind: snap.config.tunnel.kind,
            public_url: snap.config.tunnel.public_url.unwrap_or_default(),
            cloudflare_token: snap.config.tunnel.cloudflare_token.unwrap_or_default(),
            mcp_port: snap.config.server.mcp_port.to_string(),
            dashboard_port: snap.config.server.dashboard_port.to_string(),
            dashboard_enabled: snap.config.server.dashboard_enabled,
            timeout_secs: snap.config.commands.timeout_secs.to_string(),
        };

        install_fonts(&cc.egui_ctx);
        let theme = ThemeMode::Dark;
        apply_theme(&cc.egui_ctx, theme.palette());

        let start_ctrl = controller.clone();
        let ctx_for_start = cc.egui_ctx.clone();
        runtime.spawn(async move {
            start_ctrl.start().await;
            ctx_for_start.request_repaint();
        });

        let doctor_results = Arc::new(Mutex::new(Vec::new()));
        let doc_target = Arc::clone(&doctor_results);
        let ctx_for_doc = cc.egui_ctx.clone();
        runtime.spawn(async move {
            let checks = run_toolchain_doctor().await;
            if let Ok(mut guard) = doc_target.lock() {
                *guard = checks;
            }
            ctx_for_doc.request_repaint();
        });

        let tray = match SystemTray::new() {
            Ok(t) => Some(t),
            Err(err) => {
                eprintln!("warning: system tray unavailable: {err}");
                None
            }
        };
        let tray_active = tray.as_ref().is_some_and(SystemTray::is_active);
        let tray_close = TrayCloseState::new(tray_active);

        Ok(Self {
            runtime,
            controller,
            theme,
            tab: NavTab::Overview,
            reveal_token: false,
            add_repo: AddRepoForm {
                open: false,
                tier: PermissionTier::Dev,
                ..AddRepoForm::default()
            },
            audit_filter: AuditFilter::All,
            audit_search: String::new(),
            selected_audit_id: None,
            settings,
            connect_tab: ConnectTab::WebChat,
            show_manual_oauth: false,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            palette_focus_pending: false,
            probe_result: Arc::new(Mutex::new(None)),
            doctor_results,
            seen_approval_ids: HashSet::new(),
            approval_notes: HashMap::new(),
            async_notice: Arc::new(Mutex::new(None)),
            toast: None,
            tray,
            tray_close,
            shutdown_started: false,
        })
    }
}

impl eframe::App for SkylatchApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(250));

        self.handle_keyboard_shortcuts(ctx);

        let palette = self.theme.palette();
        let snap = self.controller.snapshot();

        self.handle_tray_and_close(ctx, &snap);

        if let Some((msg, tone)) = self.async_notice.lock().ok().and_then(|mut g| g.take()) {
            self.show_toast(msg, tone);
        }

        // Request OS taskbar/dock user attention whenever new pending approvals arrive.
        let active_ids: HashSet<String> = snap
            .pending_approvals
            .iter()
            .map(|a| a.id.to_string())
            .collect();
        self.seen_approval_ids.retain(|id| active_ids.contains(id));
        self.approval_notes.retain(|id, _| active_ids.contains(id));
        let mut newly_arrived = 0_usize;
        for item in &snap.pending_approvals {
            if self.seen_approval_ids.insert(item.id.to_string()) {
                newly_arrived += 1;
            }
        }
        if newly_arrived > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
            self.show_toast(
                format!("{newly_arrived} new agent action(s) awaiting approval"),
                Tone::Warning,
            );
        }

        self.render_sidebar(ctx, palette, &snap);
        self.render_top_bar(ctx, palette, &snap);

        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(palette.bg)
                    .inner_margin(Margin::symmetric(28, 22)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let width = avail.clamp(320.0, MAX_CONTENT_WIDTH);
                        let left_pad = ((avail - width) * 0.5).max(0.0);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if left_pad > 0.0 {
                                ui.add_space(left_pad);
                            }
                            ui.allocate_ui_with_layout(
                                vec2(width, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_min_width(width);
                                    ui.set_max_width(width);
                                    match self.tab {
                                        NavTab::Overview => {
                                            views::overview(self, ui, ctx, palette, &snap);
                                        }
                                        NavTab::Approvals => {
                                            views::approvals(self, ui, palette, &snap);
                                        }
                                        NavTab::Repositories => {
                                            views::repositories(self, ui, ctx, palette, &snap);
                                        }
                                        NavTab::Activity => {
                                            views::activity(self, ui, ctx, palette, &snap);
                                        }
                                        NavTab::Clients => {
                                            views::clients(self, ui, palette, &snap);
                                        }
                                        NavTab::Settings => {
                                            views::settings(self, ui, ctx, palette, &snap);
                                        }
                                    }
                                    ui.add_space(space::XL);
                                },
                            );
                        });
                    });
            });

        self.render_command_palette(ctx, palette, &snap);
        self.render_toast(ctx, palette);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_and_clear_tray();
    }
}

fn non_empty(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}
