//! Headless UI state machine and event-driven animation clock for Troy Disk Auditor.

pub mod app_state;
pub mod clock;
pub mod collector;
pub mod screen;
pub mod shortcuts;

pub use app_state::{
    AppState, ShortcutEffect, SidebarItem, SidebarMarker, SIDEBAR_SMALLER_MIN_COUNT,
    SIDEBAR_SMALLER_RATIO,
};
pub use clock::{AnimationClock, RepaintSchedule};
pub use collector::{CollectorSortColumn, CollectorState, DELETE_COUNTDOWN_SECS};
pub use screen::{ActiveScanSession, BreadcrumbSegment, ToastMessage, UiStateKind};
pub use shortcuts::{map_shortcut, KeyCode, Modifiers, ShortcutAction};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-state"
}


