//! Architectural desktop shell chrome: left navigation sidebar and top command bar.

use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Sense, Stroke, Vec2, pos2,
    vec2,
};
use skylatch_server::{BridgePhase, BridgeSnapshot};
use skylatch_ui::{
    BRAND_BLUE, Icon, Palette, TextRole, ThemeMode, Tone, apply_theme, command_trigger_pill,
    divider, nav_item, radius, space, status_chip, status_dot,
};

use super::{NavTab, SkylatchApp};

impl SkylatchApp {
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_sidebar(
        &mut self,
        ctx: &egui::Context,
        palette: Palette,
        snap: &BridgeSnapshot,
    ) {
        egui::SidePanel::left("skylatch_sidebar")
            .resizable(false)
            .exact_width(240.0)
            .frame(
                Frame::NONE
                    .fill(palette.surface)
                    .stroke(Stroke::new(1.0_f32, palette.border))
                    .inner_margin(Margin::symmetric(14, 16)),
            )
            .show(ctx, |ui| {
                // Brand identity header
                ui.horizontal(|ui| {
                    let (badge_rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                    ui.painter().rect_filled(
                        badge_rect,
                        CornerRadius::same(radius::WELL),
                        BRAND_BLUE,
                    );
                    Icon::Sparkle.paint(ui.painter(), badge_rect.center(), 18.0, Color32::WHITE);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(TextRole::Section.text("Skylatch").color(palette.text));
                        ui.label(
                            TextRole::Caption
                                .text(format!("v{} · MCP Bridge", env!("CARGO_PKG_VERSION")))
                                .color(palette.text_faint),
                        );
                    });
                });

                ui.add_space(space::LG);
                ui.label(
                    TextRole::Caption
                        .text("WORKSPACE")
                        .color(palette.text_faint),
                );
                ui.add_space(6.0);

                if nav_item(
                    ui,
                    palette,
                    Icon::Overview,
                    "Overview",
                    None,
                    Some("1"),
                    self.tab == NavTab::Overview,
                )
                .clicked()
                {
                    self.tab = NavTab::Overview;
                }
                ui.add_space(3.0);
                if nav_item(
                    ui,
                    palette,
                    Icon::Shield,
                    "Approvals",
                    Some((snap.pending_approvals.len(), Tone::Warning)),
                    Some("2"),
                    self.tab == NavTab::Approvals,
                )
                .clicked()
                {
                    self.tab = NavTab::Approvals;
                }
                ui.add_space(3.0);
                if nav_item(
                    ui,
                    palette,
                    Icon::Folder,
                    "Repositories",
                    Some((snap.repos.len(), Tone::Primary)),
                    Some("3"),
                    self.tab == NavTab::Repositories,
                )
                .clicked()
                {
                    self.tab = NavTab::Repositories;
                }
                ui.add_space(3.0);
                if nav_item(
                    ui,
                    palette,
                    Icon::Activity,
                    "Activity",
                    None,
                    Some("4"),
                    self.tab == NavTab::Activity,
                )
                .clicked()
                {
                    self.tab = NavTab::Activity;
                }

                ui.add_space(space::MD);
                ui.label(TextRole::Caption.text("SYSTEM").color(palette.text_faint));
                ui.add_space(6.0);

                let connected = snap.sessions.len() + snap.oauth_clients.len();
                if nav_item(
                    ui,
                    palette,
                    Icon::Link,
                    "Clients & Auth",
                    Some((connected, Tone::Success)),
                    Some("5"),
                    self.tab == NavTab::Clients,
                )
                .clicked()
                {
                    self.tab = NavTab::Clients;
                }
                ui.add_space(3.0);
                if nav_item(
                    ui,
                    palette,
                    Icon::Settings,
                    "Settings & Doctor",
                    None,
                    Some("6"),
                    self.tab == NavTab::Settings,
                )
                .clicked()
                {
                    self.tab = NavTab::Settings;
                }

                // Bottom footer: Theme toggle + top-down Bridge Power Card
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    let (theme_icon, theme_text) = match self.theme {
                        ThemeMode::Dark => (Icon::Sun, "Alabaster Light"),
                        ThemeMode::Light => (Icon::Moon, "Obsidian Dark"),
                    };
                    let desired = vec2(ui.available_width(), 34.0);
                    let (t_rect, t_resp) = ui.allocate_exact_size(desired, Sense::click());
                    let t_resp = t_resp.on_hover_cursor(CursorIcon::PointingHand);
                    let row_bg = if t_resp.hovered() {
                        palette.surface_raised
                    } else {
                        Color32::TRANSPARENT
                    };
                    let label_color = if t_resp.hovered() {
                        palette.text
                    } else {
                        palette.text_muted
                    };
                    let painter = ui.painter();
                    painter.rect_filled(t_rect, CornerRadius::same(radius::CONTROL), row_bg);
                    theme_icon.paint(
                        painter,
                        pos2(t_rect.left() + 18.0, t_rect.center().y),
                        15.0,
                        label_color,
                    );
                    painter.text(
                        pos2(t_rect.left() + 34.0, t_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        theme_text,
                        TextRole::BodySmall.font(),
                        label_color,
                    );
                    if t_resp.clicked() {
                        self.theme = self.theme.toggled();
                        apply_theme(ctx, self.theme.palette());
                    }

                    ui.add_space(space::SM);
                    divider(ui, palette);
                    ui.add_space(space::SM);

                    Frame::NONE
                        .fill(palette.surface_sunken)
                        .stroke(Stroke::new(1.0_f32, palette.border))
                        .corner_radius(CornerRadius::same(radius::CARD - 2))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                let (phase_label, phase_tone) = match &snap.phase {
                                    BridgePhase::Running => ("ONLINE", Tone::Success),
                                    BridgePhase::Starting => ("STARTING…", Tone::Warning),
                                    BridgePhase::Stopped => ("OFFLINE", Tone::Neutral),
                                    BridgePhase::Error(_) => ("ERROR", Tone::Danger),
                                };
                                status_dot(ui, palette, phase_tone, phase_label);
                                ui.add_space(4.0);
                                ui.label(
                                    TextRole::MonoSmall
                                        .text(snap.tunnel_kind.to_string())
                                        .color(palette.text_muted),
                                );
                                ui.add_space(space::SM);
                                let full_w = ui.available_width();
                                match snap.phase {
                                    BridgePhase::Running => {
                                        let btn = egui::Button::new(
                                            TextRole::LabelStrong
                                                .text("Stop Bridge")
                                                .color(palette.danger),
                                        )
                                        .fill(palette.danger_soft)
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            palette.danger.gamma_multiply(0.42),
                                        ))
                                        .corner_radius(CornerRadius::same(radius::CONTROL))
                                        .min_size(vec2(full_w, 34.0));
                                        if ui
                                            .add(btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            self.stop_bridge(ctx);
                                            self.show_toast(
                                                "Stopping Skylatch bridge",
                                                Tone::Warning,
                                            );
                                        }
                                    }
                                    BridgePhase::Starting => {
                                        let btn = egui::Button::new(
                                            TextRole::BodySmall
                                                .text("Negotiating…")
                                                .color(palette.text_muted),
                                        )
                                        .fill(palette.surface_raised)
                                        .stroke(Stroke::new(1.0_f32, palette.border))
                                        .corner_radius(CornerRadius::same(radius::CONTROL))
                                        .min_size(vec2(full_w, 34.0));
                                        let _ = ui.add_enabled(false, btn);
                                    }
                                    BridgePhase::Stopped | BridgePhase::Error(_) => {
                                        let btn = egui::Button::new(
                                            TextRole::LabelStrong
                                                .text("Start Bridge")
                                                .color(palette.on_primary),
                                        )
                                        .fill(palette.primary)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(CornerRadius::same(radius::CONTROL))
                                        .min_size(vec2(full_w, 34.0));
                                        if ui
                                            .add(btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            self.start_bridge(ctx);
                                            self.show_toast(
                                                "Starting Skylatch bridge",
                                                Tone::Primary,
                                            );
                                        }
                                    }
                                }
                            });
                        });
                });
            });
    }

    pub(super) fn render_top_bar(
        &mut self,
        ctx: &egui::Context,
        palette: Palette,
        snap: &BridgeSnapshot,
    ) {
        egui::TopBottomPanel::top("skylatch_topbar")
            .exact_height(52.0)
            .frame(
                Frame::NONE
                    .fill(palette.surface)
                    .stroke(Stroke::new(1.0_f32, palette.border))
                    .inner_margin(Margin::symmetric(24, 10)),
            )
            .show(ctx, |ui| {
                let (title, icon) = self.tab.meta();
                ui.horizontal(|ui| {
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    icon.paint(ui.painter(), icon_rect.center(), 15.0, palette.primary);
                    ui.label(TextRole::Section.text(title).color(palette.text));

                    if ui.available_width() > 380.0 {
                        ui.add_space(6.0);
                        let (pill_text, pill_tone) = match &snap.phase {
                            BridgePhase::Running if snap.mcp_url.starts_with("https://") => {
                                ("HTTPS LIVE", Tone::Success)
                            }
                            BridgePhase::Running => ("LOCAL LIVE", Tone::Primary),
                            BridgePhase::Starting => ("STARTING", Tone::Warning),
                            BridgePhase::Stopped => ("OFFLINE", Tone::Neutral),
                            BridgePhase::Error(_) => ("ERROR", Tone::Danger),
                        };
                        status_chip(ui, palette, pill_text, pill_tone);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let pill_w = if ui.available_width() >= 280.0 {
                            240.0
                        } else {
                            164.0
                        };
                        if command_trigger_pill(ui, palette, pill_w).clicked() {
                            self.open_command_palette();
                        }
                    });
                });
            });
    }
}
