//! System tray, close-to-tray, eager shutdown, bridge lifecycle, and background task helpers.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{CornerRadius, Frame, Margin, Order, Stroke, vec2};
use skylatch_core::TunnelConfig;
use skylatch_server::{BridgeSnapshot, probe_mcp_endpoint, run_toolchain_doctor};
use skylatch_ui::{Palette, TextRole, Tone, radius};

use super::{SkylatchApp, Toast, non_empty};
use crate::tray::{CloseDecision, TrayAction};

impl SkylatchApp {
    /// Shows a transient status toast in the bottom-right corner.
    pub fn show_toast(&mut self, message: impl Into<String>, tone: Tone) {
        self.toast = Some(Toast {
            message: message.into(),
            tone,
            expires_at: Instant::now() + Duration::from_secs(3),
        });
    }

    /// Spawns an asynchronous bridge start.
    pub fn start_bridge(&self, ctx: &egui::Context) {
        let ctrl = self.controller.clone();
        let repaint = ctx.clone();
        self.runtime.spawn(async move {
            ctrl.start().await;
            repaint.request_repaint();
        });
    }

    /// Spawns an asynchronous bridge stop.
    pub fn stop_bridge(&self, ctx: &egui::Context) {
        let ctrl = self.controller.clone();
        let repaint = ctx.clone();
        self.runtime.spawn(async move {
            ctrl.stop().await;
            repaint.request_repaint();
        });
    }

    /// Runs a live end-to-end `initialize` + `tools/list` probe against the active MCP URL.
    pub fn run_probe(&self, ctx: &egui::Context, mcp_url: String, bearer_token: String) {
        let target = Arc::clone(&self.probe_result);
        let repaint = ctx.clone();
        self.runtime.spawn(async move {
            let result = probe_mcp_endpoint(&mcp_url, &bearer_token).await;
            if let Ok(mut guard) = target.lock() {
                *guard = Some(result);
            }
            repaint.request_repaint();
        });
    }

    /// Re-runs the local CLI toolchain doctor asynchronously.
    pub fn refresh_doctor(&self, ctx: &egui::Context) {
        let target = Arc::clone(&self.doctor_results);
        let repaint = ctx.clone();
        self.runtime.spawn(async move {
            let checks = run_toolchain_doctor().await;
            if let Ok(mut guard) = target.lock() {
                *guard = checks;
            }
            repaint.request_repaint();
        });
    }

    /// Spawns an isolated Git worktree `<repo>--wt-<slug>` asynchronously.
    pub fn spawn_create_worktree(&mut self, ctx: &egui::Context, repo: String) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let slug = format!("agent-{:04x}", secs & 0xffff);
        let ctrl = self.controller.clone();
        let notice = Arc::clone(&self.async_notice);
        let repaint = ctx.clone();
        self.show_toast(
            format!("Creating isolated worktree for '{repo}'…"),
            Tone::Primary,
        );
        self.runtime.spawn(async move {
            let outcome = match ctrl.create_worktree(&repo, &slug).await {
                Ok(alias) => (
                    format!("Created isolated worktree '{alias}'"),
                    Tone::Success,
                ),
                Err(err) => (format!("Worktree error: {err}"), Tone::Danger),
            };
            if let Ok(mut guard) = notice.lock() {
                *guard = Some(outcome);
            }
            repaint.request_repaint();
        });
    }

    /// Removes a managed isolated Git worktree `<parent_repo>--wt-<slug>` asynchronously.
    pub fn spawn_remove_worktree(
        &mut self,
        ctx: &egui::Context,
        parent_repo: String,
        slug: String,
    ) {
        let ctrl = self.controller.clone();
        let notice = Arc::clone(&self.async_notice);
        let repaint = ctx.clone();
        self.show_toast(
            format!("Removing worktree '{parent_repo}--wt-{slug}'…"),
            Tone::Warning,
        );
        self.runtime.spawn(async move {
            let outcome = match ctrl.remove_worktree(&parent_repo, &slug).await {
                Ok(()) => (
                    format!("Discarded worktree '{parent_repo}--wt-{slug}'"),
                    Tone::Success,
                ),
                Err(err) => (format!("Remove worktree error: {err}"), Tone::Danger),
            };
            if let Ok(mut guard) = notice.lock() {
                *guard = Some(outcome);
            }
            repaint.request_repaint();
        });
    }

    /// Copies the live MCP URL, opens the 90-second one-shot OAuth auto-pairing window,
    /// and launches the target cloud AI provider's connector settings in the default browser.
    pub fn launch_one_click_pair(
        &mut self,
        ctx: &egui::Context,
        mcp_url: &str,
        provider_name: &str,
        provider_url: &str,
    ) {
        ctx.copy_text(mcp_url.to_owned());
        self.controller.open_pairing_window(90);
        ctx.open_url(egui::OpenUrl::new_tab(provider_url));
        self.show_toast(
            format!("URL copied & 90s Auto-Pairing opened — paste into {provider_name}!"),
            Tone::Success,
        );
    }

    /// Persists settings from [`Self::settings`] and optionally restarts the bridge.
    pub fn apply_settings(&mut self, ctx: &egui::Context, restart: bool) {
        let Ok(mcp_port) = self.settings.mcp_port.trim().parse::<u16>() else {
            self.show_toast("Invalid MCP port number", Tone::Danger);
            return;
        };
        if mcp_port == 0 {
            self.show_toast("MCP port must be between 1 and 65535", Tone::Danger);
            return;
        }
        let Ok(dashboard_port) = self.settings.dashboard_port.trim().parse::<u16>() else {
            self.show_toast("Invalid Dashboard port number", Tone::Danger);
            return;
        };
        if dashboard_port == 0 {
            self.show_toast("Dashboard port must be between 1 and 65535", Tone::Danger);
            return;
        }
        if self.settings.dashboard_enabled && mcp_port == dashboard_port {
            self.show_toast(
                "MCP port and Dashboard port must be different",
                Tone::Danger,
            );
            return;
        }
        let Ok(timeout_secs) = self.settings.timeout_secs.trim().parse::<u64>() else {
            self.show_toast("Invalid command timeout", Tone::Danger);
            return;
        };
        if timeout_secs == 0 {
            self.show_toast("Command timeout must be at least 1 second", Tone::Danger);
            return;
        }

        let existing = self.controller.snapshot().config.tunnel;
        let tunnel = TunnelConfig {
            kind: self.settings.tunnel_kind,
            public_url: non_empty(&self.settings.public_url),
            cloudflare_token: non_empty(&self.settings.cloudflare_token),
            cloudflared_bin: existing.cloudflared_bin,
            tailscale_bin: existing.tailscale_bin,
        };

        match self.controller.save_tunnel_and_server_settings(
            tunnel,
            mcp_port,
            dashboard_port,
            self.settings.dashboard_enabled,
            timeout_secs,
        ) {
            Ok(()) => {
                if restart {
                    let ctrl = self.controller.clone();
                    let repaint = ctx.clone();
                    self.runtime.spawn(async move {
                        ctrl.stop().await;
                        ctrl.start().await;
                        repaint.request_repaint();
                    });
                    self.show_toast("Settings saved — restarting bridge", Tone::Success);
                } else {
                    self.show_toast("Settings saved to config.toml", Tone::Success);
                }
            }
            Err(err) => self.show_toast(format!("Failed to save settings: {err}"), Tone::Danger),
        }
    }

    pub(super) fn stop_and_clear_tray(&mut self) {
        self.tray = None;
        if !self.shutdown_started {
            self.shutdown_started = true;
            self.runtime.block_on(self.controller.stop());
        }
    }

    pub(super) fn handle_tray_and_close(&mut self, ctx: &egui::Context, snap: &BridgeSnapshot) {
        let mut copy_url_toast = false;
        let mut quit_requested = false;
        if let Some(tray) = &mut self.tray {
            tray.sync(&snap.phase, &snap.mcp_url, snap.pending_approvals.len());
            for action in tray.poll_actions() {
                match action {
                    TrayAction::ShowWindow => {
                        self.tray_close.on_show_requested();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    TrayAction::CopyConnectorUrl => {
                        if !snap.mcp_url.trim().is_empty() {
                            ctx.copy_text(snap.mcp_url.clone());
                            copy_url_toast = true;
                        }
                    }
                    TrayAction::Quit => {
                        quit_requested = true;
                    }
                }
            }
        }
        if quit_requested {
            self.stop_and_clear_tray();
            self.tray_close.on_quit_requested();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if copy_url_toast {
            self.show_toast("Copied MCP Endpoint URL", Tone::Success);
        }

        if ctx.input(|i| i.viewport().close_requested())
            && self.tray_close.on_close_requested() == CloseDecision::HideToTray
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    pub(super) fn render_toast(&mut self, ctx: &egui::Context, palette: Palette) {
        let Some(toast) = &self.toast else {
            return;
        };
        if Instant::now() >= toast.expires_at {
            self.toast = None;
            return;
        }
        let (fg, bg) = toast.tone.colors(palette);
        egui::Area::new(egui::Id::new("skylatch_toast"))
            .order(Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-22.0, -22.0))
            .show(ctx, |ui| {
                Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, fg))
                    .corner_radius(CornerRadius::same(radius::WELL))
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.label(TextRole::LabelStrong.text(&toast.message).color(fg));
                    });
            });
    }
}
