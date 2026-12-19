//! Geometry cache preventing redundant sunburst layout recomputation on hover or idle frames.

use troy_model::NodeId;

use crate::layout::SunburstLayout;

/// Cache key identifying every input that affects the static sunburst wedge geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GeometryCacheKey {
    pub tree_revision: u64,
    pub root_id: NodeId,
    pub viewport_w_px: u32,
    pub viewport_h_px: u32,
    pub theme_hash: u64,
    pub is_admin: bool,
    pub anim_bucket: u16,
}

/// Single-slot layout cache tracking hits and misses.
///
/// Hover state is intentionally excluded from [`GeometryCacheKey`] so pointer movement
/// never triggers geometry rebuilds.
#[derive(Debug, Clone, Default)]
pub struct LayoutCache {
    last_key: Option<GeometryCacheKey>,
    last_layout: Option<SunburstLayout>,
    hits: u64,
    misses: u64,
}

impl LayoutCache {
    /// Creates an empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_key: None,
            last_layout: None,
            hits: 0,
            misses: 0,
        }
    }

    /// Number of cache hits since creation.
    #[must_use]
    pub const fn hits(&self) -> u64 {
        self.hits
    }

    /// Number of cache misses since creation.
    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses
    }

    /// Drops the cached layout while preserving hit/miss counters.
    pub fn invalidate(&mut self) {
        self.last_key = None;
        self.last_layout = None;
    }

    /// Returns a reference to the cached layout if present.
    #[must_use]
    pub const fn cached_layout(&self) -> Option<&SunburstLayout> {
        self.last_layout.as_ref()
    }

    /// Returns the cached layout for `key`, or invokes `compute` once and stores the result.
    pub fn get_or_compute(
        &mut self,
        key: GeometryCacheKey,
        compute: impl FnOnce() -> SunburstLayout,
    ) -> &SunburstLayout {
        if self.last_key == Some(key) && self.last_layout.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
            self.last_layout = Some(compute());
            self.last_key = Some(key);
        }
        self.last_layout.as_ref().expect("layout populated above")
    }
}


