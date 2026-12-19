//! Luminous Precision UI renderer built on `egui` / `eframe` (`glow` by default).

pub mod app;
pub mod chrome;
pub mod collector;
mod details;
mod map_key;
pub mod overview;
pub mod scanning;
mod selection;
pub mod sidebar;
pub mod sunburst_view;
pub mod theme;
mod widgets;

pub use app::{extract_shortcuts, map_egui_key, ScanRequestCallback, TroyUiApp, UiServices};
pub use chrome::{show_quick_look, show_toast_and_error, show_toolbar, ChromeAction};
pub use collector::{show_collector, CollectorAction};
pub use overview::{show_overview, OverviewAction};
pub use scanning::{show_scanning, ScanningAction};
pub use sidebar::{show_sidebar, SidebarAction};
pub use sunburst_view::{SunburstAction, SunburstRenderer};
pub use theme::{
    apply_theme, gauge_color, paint_ambient_glow, paint_card_frame, resolve_palette, scale_alpha,
    theme_hash, to_color32,
};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-ui"
}
