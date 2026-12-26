use troy_model::NodeId;

use crate::layout::{Point2, SunburstConfig, SunburstLayout};

fn canonical_f32_bits(val: f32) -> u32 {
    if val.is_nan() {
        0x7FC0_0000
    } else if val == 0.0 {
        0
    } else {
        val.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GeometryCacheKey {
    pub tree_generation_id: u64,
    pub tree_revision: u64,
    pub root_id: NodeId,
    pub viewport_w_px: u32,
    pub viewport_h_px: u32,
    pub center_x_bits: u32,
    pub center_y_bits: u32,
    pub max_radius_bits: u32,
    pub config_hash: u64,
    pub theme_hash: u64,
    pub is_admin: bool,
    pub anim_bucket: u16,
}

impl GeometryCacheKey {
    #[must_use]
    pub const fn new(
        tree_revision: u64,
        root_id: NodeId,
        viewport_w_px: u32,
        viewport_h_px: u32,
        theme_hash: u64,
        is_admin: bool,
        anim_bucket: u16,
    ) -> Self {
        Self {
            tree_generation_id: 0,
            tree_revision,
            root_id,
            viewport_w_px,
            viewport_h_px,
            center_x_bits: 0,
            center_y_bits: 0,
            max_radius_bits: 0,
            config_hash: 0,
            theme_hash,
            is_admin,
            anim_bucket,
        }
    }

    #[must_use]
    pub fn with_geometry(
        self,
        center: Point2,
        max_radius: f32,
        config: &SunburstConfig,
        tree_generation_id: u64,
    ) -> Self {
        Self {
            tree_generation_id,
            center_x_bits: canonical_f32_bits(center.x),
            center_y_bits: canonical_f32_bits(center.y),
            max_radius_bits: canonical_f32_bits(max_radius),
            config_hash: config.config_hash(),
            ..self
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LayoutCache {
    last_key: Option<GeometryCacheKey>,
    last_layout: Option<SunburstLayout>,
    hits: u64,
    misses: u64,
}

impl LayoutCache {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_key: None,
            last_layout: None,
            hits: 0,
            misses: 0,
        }
    }

    #[must_use]
    pub const fn hits(&self) -> u64 {
        self.hits
    }

    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses
    }

    pub fn invalidate(&mut self) {
        self.last_key = None;
        self.last_layout = None;
    }

    #[must_use]
    pub const fn cached_layout(&self) -> Option<&SunburstLayout> {
        self.last_layout.as_ref()
    }

    pub fn get_or_compute(
        &mut self,
        key: GeometryCacheKey,
        compute: impl FnOnce() -> SunburstLayout,
    ) -> &SunburstLayout {
        if self.last_key == Some(key) && self.last_layout.is_some() {
            self.hits += 1;
            if let Some(ref layout) = self.last_layout {
                return layout;
            }
        }
        self.misses += 1;
        self.last_key = Some(key);
        self.last_layout.insert(compute())
    }
}


