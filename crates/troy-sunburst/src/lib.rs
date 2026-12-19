//! Pure geometry, hit-testing, geometry cache, and analytical spring motion
//! engine ("Luminous Precision / Zero-Waste Motion") for the sunburst diagram.

pub mod cache;
pub mod layout;
pub mod motion;
pub mod spring;

pub use cache::{GeometryCacheKey, LayoutCache};
pub use layout::{HitResult, Point2, SectorKind, SunburstConfig, SunburstLayout, SunburstSector};
pub use motion::{
    CollapseAnim, GhostPetal, MotionController, PolarMorphState, BLOSSOM_STAGGER_SEC,
    ECO_SCAN_THROTTLE_HZ, HOVER_LIFT_PX, MAX_BLOSSOM_RINGS, MAX_COLLAPSE_ANIMS, MAX_GHOST_PETALS,
    SCAN_THROTTLE_HZ, SPOTLIGHT_DIM_FACTOR,
};
pub use spring::{SpringParams, SpringState};

/// Returns the crate identifier for workspace bootstrap checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "troy-sunburst"
}


