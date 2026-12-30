//! Global `Ctrl+K` Command Palette definitions, keyboard shortcuts, and action dispatch.

use egui::{Align, CornerRadius, Frame, Key, Layout, Margin, Order, Sense, Stroke, Vec2, pos2};
use skylatch_server::{BridgePhase, BridgeSnapshot};
use skylatch_ui::{
    Icon, Palette, TextRole, Tone, apply_theme, command_row, divider, kbd_chip, radius, space,
};

use super::{NavTab, SkylatchApp};

/// Command identifiers executed from the `Ctrl+K` Command Palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommandId {
    GoTab(NavTab),
    CopyMcpUrl,
    PairGemini,
    PairClaude,
    PairChatGpt,
    TestConnection,
    OpenAddRepo,
    RotatePairingCode,
    ToggleBridge,
    ToggleTheme,
    RunDoctor,
}

#[derive(Debug, Clone, Copy)]
struct CommandSpec {
    id: CommandId,
    icon: Icon,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static str,
    shortcut: Option<&'static str>,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::PairGemini,
        icon: Icon::Sparkle,
        title: "Connect to Gemini (1-Click Auto-Pair)",
        subtitle: "Copy MCP URL, open 90s auto-pairing, and launch Gemini Connectors",
        keywords: "gemini google connect pair auto mcp",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::CopyMcpUrl,
        icon: Icon::Copy,
        title: "Copy MCP Endpoint URL",
        subtitle: "Copy the live public HTTPS or local MCP URL to clipboard",
        keywords: "copy url endpoint mcp tunnel",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::TestConnection,
        icon: Icon::Activity,
        title: "Test Live MCP Connection",
        subtitle: "Run an end-to-end initialize + tools/list health probe",
        keywords: "test probe ping health check connection",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::OpenAddRepo,
        icon: Icon::Plus,
        title: "Add Local Repository",
        subtitle: "Register a sandboxed project folder for AI agents",
        keywords: "add repo folder workspace register",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::PairClaude,
        icon: Icon::ExternalLink,
        title: "Connect to Claude",
        subtitle: "Copy MCP URL and open Claude Connectors settings",
        keywords: "claude anthropic connect pair",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::PairChatGpt,
        icon: Icon::ExternalLink,
        title: "Connect to ChatGPT",
        subtitle: "Copy MCP URL and open ChatGPT Connectors settings",
        keywords: "chatgpt openai connect pair",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::ToggleBridge,
        icon: Icon::Refresh,
        title: "Start / Stop Skylatch Bridge",
        subtitle: "Toggle the embedded MCP server and HTTPS tunnel",
        keywords: "start stop bridge tunnel server power",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::RotatePairingCode,
        icon: Icon::Refresh,
        title: "Rotate Fallback OAuth Pairing Code",
        subtitle: "Generate a fresh LATCH-XXXX-XXXX pairing code",
        keywords: "rotate code pairing oauth security",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::ToggleTheme,
        icon: Icon::Sun,
        title: "Toggle Obsidian Dark / Alabaster Light Theme",
        subtitle: "Switch between dark and daylight appearance immediately",
        keywords: "theme dark light appearance mode color",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::RunDoctor,
        icon: Icon::Tools,
        title: "Re-run Toolchain Doctor",
        subtitle: "Verify git, gh, cloudflared, and tailscale availability",
        keywords: "doctor check tools git gh cloudflared tailscale",
        shortcut: None,
    },
    CommandSpec {
        id: CommandId::GoTab(NavTab::Overview),
        icon: Icon::Overview,
        title: "Go to Overview",
        subtitle: "Hero connection banner, KPIs, and Quick Connect",
        keywords: "overview home dashboard",
        shortcut: Some("1"),
    },
    CommandSpec {
        id: CommandId::GoTab(NavTab::Approvals),
        icon: Icon::Shield,
        title: "Go to Approvals",
        subtitle: "Review pending mutating agent tool calls",
        keywords: "approvals security writes review",
        shortcut: Some("2"),
    },
    CommandSpec {
        id: CommandId::GoTab(NavTab::Repositories),
        icon: Icon::Folder,
        title: "Go to Repositories",
        subtitle: "Manage local folders, tiers, and safety toggles",
        keywords: "repositories repos folders permissions",
        shortcut: Some("3"),
    },
    CommandSpec {
        id: CommandId::GoTab(NavTab::Activity),
        icon: Icon::Activity,
        title: "Go to Activity Inspector",
        subtitle: "Filter and inspect live agent tool calls",
        keywords: "activity logs audit inspector history",
        shortcut: Some("4"),
    },
    CommandSpec {
        id: CommandId::GoTab(NavTab::Clients),
        icon: Icon::Link,
        title: "Go to Clients & Auth",
        subtitle: "Inspect or revoke authorized OAuth clients and sessions",
        keywords: "clients auth oauth sessions revoke",
        shortcut: Some("5"),
    },
    CommandSpec {
        id: CommandId::GoTab(NavTab::Settings),
        icon: Icon::Settings,
        title: "Go to Settings & Doctor",
        subtitle: "Configure tunnel provider, ports, and CLI health",
        keywords: "settings config tunnel ports doctor",
        shortcut: Some("6"),
    },
];

impl SkylatchApp {
    /// Opens the floating `Ctrl+K` Command Palette and primes input focus.
    pub fn open_command_palette(&mut self) {
        self.palette_open = true;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_focus_pending = true;
    }

    fn execute_command(&mut self, ctx: &egui::Context, snap: &BridgeSnapshot, id: CommandId) {
        self.palette_open = false;
        match id {
            CommandId::GoTab(tab) => self.tab = tab,
            CommandId::CopyMcpUrl => {
                ctx.copy_text(snap.mcp_url.clone());
                self.show_toast("Copied MCP Endpoint URL", Tone::Success);
            }
            CommandId::PairGemini => {
                self.launch_one_click_pair(
                    ctx,
                    &snap.mcp_url,
                    "Gemini",
                    "https://gemini.google.com/customize/connectors",
                );
            }
            CommandId::PairClaude => {
                self.launch_one_click_pair(
                    ctx,
                    &snap.mcp_url,
                    "Claude",
                    "https://claude.ai/settings/connectors",
                );
            }
            CommandId::PairChatGpt => {
                self.launch_one_click_pair(
                    ctx,
                    &snap.mcp_url,
                    "ChatGPT",
                    "https://chatgpt.com/#settings/Connectors",
                );
            }
            CommandId::TestConnection => {
                if snap.phase == BridgePhase::Running {
                    self.run_probe(ctx, snap.mcp_url.clone(), snap.bearer_token.clone());
                    self.tab = NavTab::Overview;
                    self.show_toast("Testing live MCP endpoint…", Tone::Primary);
                } else {
                    self.show_toast("Start the bridge first to test the endpoint", Tone::Warning);
                }
            }
            CommandId::OpenAddRepo => {
                self.tab = NavTab::Repositories;
                self.add_repo.open = true;
            }
            CommandId::RotatePairingCode => {
                let _ = self.controller.rotate_pairing_code();
                self.show_toast("Rotated OAuth pairing code", Tone::Primary);
            }
            CommandId::ToggleBridge => match snap.phase {
                BridgePhase::Running => {
                    self.stop_bridge(ctx);
                    self.show_toast("Stopping Skylatch bridge", Tone::Warning);
                }
                BridgePhase::Stopped | BridgePhase::Error(_) => {
                    self.start_bridge(ctx);
                    self.show_toast("Starting Skylatch bridge", Tone::Primary);
                }
                BridgePhase::Starting => {
                    self.show_toast("Bridge is already starting…", Tone::Neutral);
                }
            },
            CommandId::ToggleTheme => {
                self.theme = self.theme.toggled();
                apply_theme(ctx, self.theme.palette());
            }
            CommandId::RunDoctor => {
                self.tab = NavTab::Settings;
                self.refresh_doctor(ctx);
                self.show_toast("Re-checking local toolchain…", Tone::Primary);
            }
        }
    }

    pub(super) fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        let toggle_palette = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::K));
        if toggle_palette {
            if self.palette_open {
                self.palette_open = false;
            } else {
                self.open_command_palette();
            }
            return;
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            if self.palette_open {
                self.palette_open = false;
            } else if self.add_repo.open {
                self.add_repo.open = false;
            } else if self.selected_audit_id.is_some() {
                self.selected_audit_id = None;
            }
            return;
        }

        // Single-key tab navigation (1–6) when no text input is focused and palette is closed.
        if !self.palette_open && !ctx.wants_keyboard_input() {
            let tab_jump = ctx.input(|i| {
                if i.modifiers.any() {
                    return None;
                }
                if i.key_pressed(Key::Num1) {
                    Some(NavTab::Overview)
                } else if i.key_pressed(Key::Num2) {
                    Some(NavTab::Approvals)
                } else if i.key_pressed(Key::Num3) {
                    Some(NavTab::Repositories)
                } else if i.key_pressed(Key::Num4) {
                    Some(NavTab::Activity)
                } else if i.key_pressed(Key::Num5) {
                    Some(NavTab::Clients)
                } else if i.key_pressed(Key::Num6) {
                    Some(NavTab::Settings)
                } else {
                    None
                }
            });
            if let Some(target) = tab_jump {
                self.tab = target;
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn render_command_palette(
        &mut self,
        ctx: &egui::Context,
        palette: Palette,
        snap: &BridgeSnapshot,
    ) {
        if !self.palette_open {
            return;
        }

        let screen = ctx.screen_rect();

        // Translucent backdrop scrim dismissing on click outside the sheet.
        egui::Area::new(egui::Id::new("skylatch_cmd_scrim"))
            .order(Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter()
                    .rect_filled(rect, CornerRadius::ZERO, palette.scrim);
                if resp.clicked() {
                    self.palette_open = false;
                }
            });

        let needle = self.palette_query.trim().to_ascii_lowercase();
        let filtered: Vec<&CommandSpec> = COMMANDS
            .iter()
            .filter(|cmd| {
                needle.is_empty()
                    || cmd.title.to_ascii_lowercase().contains(&needle)
                    || cmd.subtitle.to_ascii_lowercase().contains(&needle)
                    || cmd.keywords.contains(&needle)
            })
            .collect();

        if filtered.is_empty() {
            self.palette_selected = 0;
        } else if self.palette_selected >= filtered.len() {
            self.palette_selected = filtered.len() - 1;
        }

        // Keyboard navigation inside the open Command Palette.
        let mut trigger_selected = false;
        if !filtered.is_empty() {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)) {
                self.palette_selected = (self.palette_selected + 1) % filtered.len();
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)) {
                self.palette_selected = if self.palette_selected == 0 {
                    filtered.len() - 1
                } else {
                    self.palette_selected - 1
                };
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                trigger_selected = true;
            }
        }

        let mut executed: Option<CommandId> = if trigger_selected {
            filtered.get(self.palette_selected).map(|c| c.id)
        } else {
            None
        };

        let modal_w = (screen.width() - 48.0).clamp(320.0, 560.0);
        let modal_x = (screen.width() - modal_w).mul_add(0.5, screen.left());
        let modal_y = (screen.top() + 72.0).min(screen.bottom() - 260.0).max(20.0);

        egui::Area::new(egui::Id::new("skylatch_cmd_palette"))
            .order(Order::Foreground)
            .fixed_pos(pos2(modal_x, modal_y))
            .show(ctx, |ui| {
                let prepared = Frame::NONE
                    .fill(palette.surface_overlay)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(CornerRadius::same(radius::SHEET))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_width(modal_w - 28.0);
                        ui.set_max_width(modal_w - 28.0);

                        // Search bar row
                        ui.horizontal(|ui| {
                            let (sr, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                            Icon::Search.paint(ui.painter(), sr.center(), 15.0, palette.primary);

                            let input_w = (ui.available_width() - 48.0).max(160.0);
                            let edit = ui.add(
                                egui::TextEdit::singleline(&mut self.palette_query)
                                    .frame(false)
                                    .hint_text("Type a command or jump to a screen…")
                                    .font(TextRole::Body.font())
                                    .desired_width(input_w),
                            );
                            if self.palette_focus_pending {
                                edit.request_focus();
                                self.palette_focus_pending = false;
                            }
                            if edit.changed() {
                                self.palette_selected = 0;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                kbd_chip(ui, palette, "Esc");
                            });
                        });

                        ui.add_space(space::SM);
                        divider(ui, palette);
                        ui.add_space(space::SM);

                        egui::ScrollArea::vertical()
                            .max_height((screen.height() * 0.52).clamp(180.0, 380.0))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if filtered.is_empty() {
                                    ui.add_space(space::MD);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            TextRole::BodySmall
                                                .text("No matching commands")
                                                .color(palette.text_muted),
                                        );
                                    });
                                    ui.add_space(space::MD);
                                } else {
                                    for (idx, cmd) in filtered.iter().enumerate() {
                                        let resp = command_row(
                                            ui,
                                            palette,
                                            cmd.icon,
                                            cmd.title,
                                            cmd.subtitle,
                                            cmd.shortcut,
                                            idx == self.palette_selected,
                                        );
                                        if resp.hovered() {
                                            self.palette_selected = idx;
                                        }
                                        if resp.clicked() {
                                            executed = Some(cmd.id);
                                        }
                                        ui.add_space(2.0);
                                    }
                                }
                            });

                        ui.add_space(space::SM);
                        divider(ui, palette);
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                TextRole::Caption
                                    .text("Up/Down navigate  ·  Enter run  ·  1–6 quick jump")
                                    .color(palette.text_faint),
                            );
                        });
                    });

                let rect = prepared.response.rect;
                let inset = f32::from(radius::SHEET);
                if rect.width() > inset * 2.0 {
                    ui.painter().line_segment(
                        [
                            pos2(rect.left() + inset, rect.top() + 1.0),
                            pos2(rect.right() - inset, rect.top() + 1.0),
                        ],
                        Stroke::new(1.0_f32, palette.specular_top),
                    );
                }
            });

        if let Some(cmd_id) = executed {
            self.execute_command(ctx, snap, cmd_id);
        }
    }
}
