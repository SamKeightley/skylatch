//! Cross-platform system tray abstraction with native Windows `tray-icon` integration.
//!
//! Pure tray state, menu specification, close-to-tray policy, and deterministic
//! RGBA icon generation are compiled and unit-tested on all platforms. The
//! native OS tray handle is gated behind `cfg(windows)` so Linux/macOS builds
//! require no extra native C/GTK libraries.

use skylatch_server::BridgePhase;
#[cfg(any(windows, test))]
use skylatch_ui::BRAND_BLUE;

/// Width and height in pixels of the deterministically generated tray icon.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const ICON_SIZE: u32 = 32;

/// Expected byte length of an RGBA tray icon buffer (`ICON_SIZE * ICON_SIZE * 4`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const ICON_RGBA_LEN: usize = (ICON_SIZE as usize) * (ICON_SIZE as usize) * 4;

/// Maximum tooltip length in Unicode scalar values (keeps Win32 `szTip` well within 128 UTF-16 units).
#[cfg(any(windows, test))]
const MAX_TOOLTIP_CHARS: usize = 120;

/// Menu item identifier for the read-only bridge status line.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const MENU_ID_STATUS: &str = "skylatch.tray.status";

/// Menu item identifier for restoring/showing the main desktop window.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const MENU_ID_SHOW: &str = "skylatch.tray.show";

/// Menu item identifier for copying the active MCP connector URL.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const MENU_ID_COPY_URL: &str = "skylatch.tray.copy_url";

/// Menu item identifier for cleanly shutting down the bridge and exiting.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub const MENU_ID_QUIT: &str = "skylatch.tray.quit";

/// High-level actions emitted by the system tray menu or icon clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub enum TrayAction {
    /// Restore, unminimize, and focus the main desktop window.
    ShowWindow,
    /// Copy the current MCP connector URL to the system clipboard.
    CopyConnectorUrl,
    /// Stop the embedded bridge/tunnel and terminate the process cleanly.
    Quit,
}

#[cfg(any(windows, test))]
impl TrayAction {
    /// Maps a tray menu item identifier string to a [`TrayAction`].
    #[must_use]
    pub fn from_menu_id(id: &str) -> Option<Self> {
        match id {
            MENU_ID_SHOW => Some(Self::ShowWindow),
            MENU_ID_COPY_URL => Some(Self::CopyConnectorUrl),
            MENU_ID_QUIT => Some(Self::Quit),
            _ => None,
        }
    }
}

/// Decision returned when the OS window close button is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// Cancel window close and hide the window to the system tray.
    HideToTray,
    /// Allow the window to close and run normal shutdown (`on_exit`).
    Exit,
}

/// Tracks whether closing the main window should hide to tray or exit cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayCloseState {
    /// Whether the native system tray icon initialized successfully and is active.
    pub tray_active: bool,
    /// Whether the main window is currently hidden to the tray.
    pub hidden_to_tray: bool,
    /// Whether an explicit Quit action has been requested.
    pub exit_requested: bool,
}

impl TrayCloseState {
    /// Creates a new close-policy state machine.
    pub const fn new(tray_active: bool) -> Self {
        Self {
            tray_active,
            hidden_to_tray: false,
            exit_requested: false,
        }
    }

    /// Evaluates what should happen when the user clicks the window close button.
    pub const fn on_close_requested(&mut self) -> CloseDecision {
        if self.tray_active && !self.exit_requested {
            self.hidden_to_tray = true;
            CloseDecision::HideToTray
        } else {
            self.hidden_to_tray = false;
            CloseDecision::Exit
        }
    }

    /// Records that the main window has been restored from the tray.
    pub const fn on_show_requested(&mut self) {
        self.hidden_to_tray = false;
    }

    /// Records an explicit Quit request so the next close proceeds to shutdown.
    pub const fn on_quit_requested(&mut self) {
        self.exit_requested = true;
        self.hidden_to_tray = false;
    }
}

/// Pure, testable representation of dynamic tray menu labels and state.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuSpec {
    /// Disabled status line displayed at the top of the tray context menu.
    pub status_label: String,
    /// Hover tooltip text shown by the OS notification area.
    pub tooltip: String,
    /// Whether the "Copy Connector URL" menu item should be enabled.
    pub copy_url_enabled: bool,
}

#[cfg(any(windows, test))]
impl TrayMenuSpec {
    /// Builds the menu specification from the current bridge snapshot fields.
    pub fn from_snapshot(phase: &BridgePhase, mcp_url: &str, pending_approvals: usize) -> Self {
        let trimmed_url = mcp_url.trim();
        let has_url = !trimmed_url.is_empty();
        let is_https = trimmed_url.starts_with("https://");

        let (state_text, copy_url_enabled) = match phase {
            BridgePhase::Running if is_https => ("Online · HTTPS", has_url),
            BridgePhase::Running => ("Online · Local", has_url),
            BridgePhase::Starting => ("Starting…", false),
            BridgePhase::Stopped => ("Offline", false),
            BridgePhase::Error(_) => ("Error", false),
        };

        let status_label = if pending_approvals > 0 {
            format!("Status: {state_text} ({pending_approvals} pending)")
        } else {
            format!("Status: {state_text}")
        };

        let raw_tooltip = match phase {
            BridgePhase::Running if has_url => {
                if pending_approvals > 0 {
                    format!("Skylatch — {state_text} ({pending_approvals} pending) · {trimmed_url}")
                } else {
                    format!("Skylatch — {state_text} · {trimmed_url}")
                }
            }
            BridgePhase::Running | BridgePhase::Starting | BridgePhase::Stopped => {
                if pending_approvals > 0 {
                    format!("Skylatch — {state_text} ({pending_approvals} pending)")
                } else {
                    format!("Skylatch — {state_text}")
                }
            }
            BridgePhase::Error(msg) => {
                let reason = msg.trim();
                if reason.is_empty() {
                    "Skylatch — Error".to_owned()
                } else {
                    format!("Skylatch — Error: {reason}")
                }
            }
        };

        Self {
            status_label,
            tooltip: truncate_chars(&raw_tooltip, MAX_TOOLTIP_CHARS),
            copy_url_enabled,
        }
    }
}

/// Returns a coarse visual icon variant key corresponding to [`BridgePhase`].
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconBadge {
    /// Bridge is running normally.
    Running,
    /// Bridge is negotiating startup or tunnel.
    Starting,
    /// Bridge is stopped.
    Stopped,
    /// Bridge encountered an error.
    Error,
}

#[cfg(any(windows, test))]
impl IconBadge {
    /// Maps a [`BridgePhase`] to its tray icon status badge.
    pub const fn from_phase(phase: &BridgePhase) -> Self {
        match phase {
            BridgePhase::Running => Self::Running,
            BridgePhase::Starting => Self::Starting,
            BridgePhase::Stopped => Self::Stopped,
            BridgePhase::Error(_) => Self::Error,
        }
    }

    const fn color(self) -> [u8; 3] {
        match self {
            Self::Running => [34, 197, 94],   // Emerald green
            Self::Starting => [245, 158, 11], // Amber
            Self::Stopped => [148, 163, 184], // Slate gray
            Self::Error => [239, 68, 68],     // Red
        }
    }
}

/// Generates a deterministic 32×32 RGBA tray icon buffer with zero external assets.
///
/// Renders a rounded square in [`BRAND_BLUE`], a centered white diamond/sparkle
/// glyph matching the Skylatch sidebar identity, and a bottom-right status dot
/// reflecting `phase`.
#[cfg(any(windows, test))]
pub fn generate_tray_icon_rgba(phase: &BridgePhase) -> Vec<u8> {
    const ICON_DIM: u16 = 32;

    let badge = IconBadge::from_phase(phase);
    let badge_rgb = badge.color();
    let brand_rgb = [BRAND_BLUE.r(), BRAND_BLUE.g(), BRAND_BLUE.b()];

    let size = usize::from(ICON_DIM);
    let mut buf = vec![0_u8; ICON_RGBA_LEN];

    let max_coord = f32::from(ICON_DIM - 1);
    let half = max_coord * 0.5_f32;
    let card_half = 13.5_f32;
    let card_radius = 6.0_f32;

    // Status indicator dot in bottom-right corner.
    let dot_center = (24.5_f32, 24.5_f32);
    let dot_r = 4.2_f32;
    let dot_ring_r = 5.8_f32;

    for row in 0..ICON_DIM {
        for col in 0..ICON_DIM {
            let fx = f32::from(col);
            let fy = f32::from(row);

            let idx = (usize::from(row) * size + usize::from(col)) * 4;
            let mut pixel = [0_u8; 4];

            // Rounded-rect SDF for the primary brand tile.
            let qx = (fx - half).abs() - (card_half - card_radius);
            let qy = (fy - half).abs() - (card_half - card_radius);
            let dist_card =
                qx.max(0.0_f32).hypot(qy.max(0.0_f32)) + qx.max(qy).min(0.0_f32) - card_radius;

            if dist_card <= 0.5_f32 {
                let alpha = unit_to_u8(0.5_f32 - dist_card);
                pixel = [brand_rgb[0], brand_rgb[1], brand_rgb[2], alpha];

                // Subtle 4-point sparkle/diamond emblem centered on the tile.
                let sx = (fx - half).abs();
                let sy = (fy - half).abs();
                let star_dist = (sx.powf(0.75_f32) + sy.powf(0.75_f32)).powf(1.0_f32 / 0.75_f32);
                if star_dist <= 7.8_f32 {
                    let fg_alpha = (7.8_f32 - star_dist).clamp(0.0_f32, 1.0_f32);
                    pixel[0] = blend_channel(pixel[0], 255, fg_alpha);
                    pixel[1] = blend_channel(pixel[1], 255, fg_alpha);
                    pixel[2] = blend_channel(pixel[2], 255, fg_alpha);
                }
            }

            // Cutout dark ring + colored status dot.
            let dot_dist = (fx - dot_center.0).hypot(fy - dot_center.1);
            if dot_dist <= dot_ring_r {
                if dot_dist <= dot_r {
                    let alpha = unit_to_u8(dot_r + 0.5_f32 - dot_dist);
                    pixel = [badge_rgb[0], badge_rgb[1], badge_rgb[2], alpha];
                } else {
                    let ring_alpha = unit_to_u8(dot_ring_r + 0.5_f32 - dot_dist);
                    pixel = [15, 23, 42, ring_alpha.max(pixel[3])];
                }
            }

            buf[idx..idx + 4].copy_from_slice(&pixel);
        }
    }

    buf
}

#[cfg(any(windows, test))]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn unit_to_u8(value: f32) -> u8 {
    (value.clamp(0.0_f32, 1.0_f32) * 255.0_f32).round() as u8
}

#[cfg(any(windows, test))]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn blend_channel(bg: u8, fg: u8, factor: f32) -> u8 {
    let b = f32::from(bg);
    let f = f32::from(fg);
    (f - b).mul_add(factor, b).round().clamp(0.0_f32, 255.0_f32) as u8
}

#[cfg(any(windows, test))]
fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = input.chars().take(keep).collect();
    out.push('…');
    out
}

/// Platform system tray controller.
///
/// On Windows, this owns the native `tray_icon::TrayIcon` and context menu items.
/// On other platforms, it acts as a zero-overhead inactive stub.
#[cfg(windows)]
pub struct SystemTray {
    tray_icon: tray_icon::TrayIcon,
    status_item: tray_icon::menu::MenuItem,
    copy_url_item: tray_icon::menu::MenuItem,
    last_spec: Option<TrayMenuSpec>,
    last_badge: Option<IconBadge>,
    registered: bool,
    retried_visible: bool,
}

#[cfg(windows)]
impl SystemTray {
    /// Initializes the Windows system tray icon and context menu.
    ///
    /// # Errors
    ///
    /// Returns an error message if icon creation, menu construction, or tray
    /// registration fails.
    pub fn new() -> Result<Self, String> {
        use tray_icon::TrayIconBuilder;
        use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};

        let initial_phase = BridgePhase::Stopped;
        let initial_spec = TrayMenuSpec::from_snapshot(&initial_phase, "", 0);
        let rgba = generate_tray_icon_rgba(&initial_phase);
        let icon = tray_icon::Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE)
            .map_err(|e| format!("failed to build tray icon RGBA buffer: {e}"))?;

        let status_item =
            MenuItem::with_id(MENU_ID_STATUS, &initial_spec.status_label, false, None);
        let show_item = MenuItem::with_id(MENU_ID_SHOW, "Show Skylatch", true, None);
        let copy_url_item = MenuItem::with_id(MENU_ID_COPY_URL, "Copy Connector URL", false, None);
        let quit_item = MenuItem::with_id(MENU_ID_QUIT, "Quit", true, None);

        let menu = Menu::new();
        menu.append(&status_item)
            .map_err(|e| format!("failed to append tray status item: {e}"))?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("failed to append tray separator: {e}"))?;
        menu.append(&show_item)
            .map_err(|e| format!("failed to append tray show item: {e}"))?;
        menu.append(&copy_url_item)
            .map_err(|e| format!("failed to append tray copy URL item: {e}"))?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("failed to append tray separator: {e}"))?;
        menu.append(&quit_item)
            .map_err(|e| format!("failed to append tray quit item: {e}"))?;

        let tray_icon = TrayIconBuilder::new()
            .with_tooltip(&initial_spec.tooltip)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(icon)
            .build()
            .map_err(|e| format!("failed to create Windows system tray icon: {e}"))?;

        let registered = tray_icon.rect().is_some();
        if registered {
            tracing::info!("Windows system tray icon registered");
        } else {
            tracing::warn!(
                "Windows tray icon built, but Shell_NotifyIconGetRect returned None (NIM_ADD may have failed)"
            );
        }

        Ok(Self {
            tray_icon,
            status_item,
            copy_url_item,
            last_spec: Some(initial_spec),
            last_badge: Some(IconBadge::from_phase(&initial_phase)),
            registered,
            retried_visible: false,
        })
    }

    /// Returns whether the native tray icon is active on this platform.
    #[allow(clippy::unused_self)]
    pub const fn is_active(&self) -> bool {
        true
    }

    /// Drains pending tray menu and tray icon click events.
    #[allow(clippy::unused_self, clippy::needless_pass_by_ref_mut)]
    pub fn poll_actions(&mut self) -> Vec<TrayAction> {
        use tray_icon::menu::MenuEvent;
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

        let mut actions = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(action) = TrayAction::from_menu_id(event.id().as_ref()) {
                actions.push(action);
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    actions.push(TrayAction::ShowWindow);
                }
                _ => {}
            }
        }
        actions
    }

    /// Updates menu status text, copy-URL enablement, tooltip, and icon badge when changed.
    pub fn sync(&mut self, phase: &BridgePhase, mcp_url: &str, pending_approvals: usize) {
        if !self.registered && !self.retried_visible {
            self.retried_visible = true;
            let _ = self.tray_icon.set_visible(true);
            self.registered = self.tray_icon.rect().is_some();
            if self.registered {
                tracing::info!("Windows system tray icon registered after visibility retry");
            } else {
                tracing::warn!(
                    "Windows tray icon still unregistered after visibility retry (Shell_NotifyIconGetRect returned None)"
                );
            }
        }

        let spec = TrayMenuSpec::from_snapshot(phase, mcp_url, pending_approvals);
        if self.last_spec.as_ref() != Some(&spec) {
            self.status_item.set_text(&spec.status_label);
            self.copy_url_item.set_enabled(spec.copy_url_enabled);
            if let Err(err) = self.tray_icon.set_tooltip(Some(&spec.tooltip)) {
                tracing::warn!("failed to update tray tooltip: {err}");
            }
            self.last_spec = Some(spec);
        }

        let badge = IconBadge::from_phase(phase);
        if self.last_badge != Some(badge) {
            let rgba = generate_tray_icon_rgba(phase);
            if let Ok(icon) = tray_icon::Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE) {
                if let Err(err) = self.tray_icon.set_icon(Some(icon)) {
                    tracing::warn!("failed to update tray icon: {err}");
                } else {
                    self.last_badge = Some(badge);
                }
            }
        }
    }
}

/// Inactive non-Windows system tray stub so Linux/macOS builds stay dependency-free.
#[cfg(not(windows))]
pub struct SystemTray;

#[cfg(not(windows))]
#[allow(
    clippy::unnecessary_wraps,
    clippy::unused_self,
    clippy::needless_pass_by_ref_mut
)]
impl SystemTray {
    /// Returns an inactive stub on non-Windows targets.
    ///
    /// # Errors
    ///
    /// This stub never returns an error.
    pub const fn new() -> Result<Self, String> {
        Ok(Self)
    }

    /// Always returns `false` on non-Windows targets.
    pub const fn is_active(&self) -> bool {
        false
    }

    /// Returns no actions on non-Windows targets.
    pub const fn poll_actions(&mut self) -> Vec<TrayAction> {
        Vec::new()
    }

    /// No-op on non-Windows targets.
    pub const fn sync(&mut self, _phase: &BridgePhase, _mcp_url: &str, _pending_approvals: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_action_maps_known_menu_ids() {
        assert_eq!(
            TrayAction::from_menu_id(MENU_ID_SHOW),
            Some(TrayAction::ShowWindow)
        );
        assert_eq!(
            TrayAction::from_menu_id(MENU_ID_COPY_URL),
            Some(TrayAction::CopyConnectorUrl)
        );
        assert_eq!(
            TrayAction::from_menu_id(MENU_ID_QUIT),
            Some(TrayAction::Quit)
        );
        assert_eq!(TrayAction::from_menu_id(MENU_ID_STATUS), None);
        assert_eq!(TrayAction::from_menu_id("unknown"), None);
    }

    #[test]
    fn close_state_hides_to_tray_until_explicit_quit() {
        let mut state = TrayCloseState::new(true);
        assert_eq!(state.on_close_requested(), CloseDecision::HideToTray);
        assert!(state.hidden_to_tray);

        state.on_show_requested();
        assert!(!state.hidden_to_tray);

        assert_eq!(state.on_close_requested(), CloseDecision::HideToTray);
        assert!(state.hidden_to_tray);

        state.on_quit_requested();
        assert!(state.exit_requested);
        assert!(!state.hidden_to_tray);
        assert_eq!(state.on_close_requested(), CloseDecision::Exit);
    }

    #[test]
    fn close_state_exits_directly_when_tray_inactive() {
        let mut state = TrayCloseState::new(false);
        assert_eq!(state.on_close_requested(), CloseDecision::Exit);
        assert!(!state.hidden_to_tray);
    }

    #[test]
    fn menu_spec_reflects_bridge_phase_url_and_approvals() {
        let https = TrayMenuSpec::from_snapshot(
            &BridgePhase::Running,
            "https://demo.trycloudflare.com/mcp",
            2,
        );
        assert_eq!(https.status_label, "Status: Online · HTTPS (2 pending)");
        assert!(https.copy_url_enabled);
        assert!(https.tooltip.contains("https://demo.trycloudflare.com/mcp"));

        let local =
            TrayMenuSpec::from_snapshot(&BridgePhase::Running, "http://127.0.0.1:7878/mcp", 0);
        assert_eq!(local.status_label, "Status: Online · Local");
        assert!(local.copy_url_enabled);

        let starting = TrayMenuSpec::from_snapshot(&BridgePhase::Starting, "", 0);
        assert_eq!(starting.status_label, "Status: Starting…");
        assert!(!starting.copy_url_enabled);

        let stopped =
            TrayMenuSpec::from_snapshot(&BridgePhase::Stopped, "http://127.0.0.1:7878/mcp", 0);
        assert_eq!(stopped.status_label, "Status: Offline");
        assert!(!stopped.copy_url_enabled);

        let long_err = "x".repeat(200);
        let errored = TrayMenuSpec::from_snapshot(&BridgePhase::Error(long_err), "", 0);
        assert_eq!(errored.status_label, "Status: Error");
        assert!(!errored.copy_url_enabled);
        assert!(errored.tooltip.chars().count() <= MAX_TOOLTIP_CHARS);
        assert!(errored.tooltip.ends_with('…'));
    }

    #[test]
    fn generate_tray_icon_is_deterministic_and_reflects_phase() {
        let a = generate_tray_icon_rgba(&BridgePhase::Running);
        let b = generate_tray_icon_rgba(&BridgePhase::Running);
        assert_eq!(a.len(), ICON_RGBA_LEN);
        assert_eq!(a, b);

        // Center pixel should be opaque (sparkle emblem over brand blue tile).
        let center_idx = (((ICON_SIZE / 2) * ICON_SIZE + (ICON_SIZE / 2)) * 4) as usize;
        assert_eq!(a[center_idx + 3], 255);

        // Status indicator dot differs between Running and Error phases.
        let err = generate_tray_icon_rgba(&BridgePhase::Error("boom".to_owned()));
        assert_eq!(err.len(), ICON_RGBA_LEN);
        assert_ne!(a, err);
    }

    #[cfg(not(windows))]
    #[test]
    fn stub_tray_is_inactive_on_non_windows() {
        let Ok(mut tray) = SystemTray::new() else {
            return;
        };
        assert!(!tray.is_active());
        assert_eq!(tray.poll_actions(), []);
        tray.sync(&BridgePhase::Stopped, "", 0);
    }
}
