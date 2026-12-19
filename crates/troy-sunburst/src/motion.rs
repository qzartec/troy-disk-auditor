//! Fixed-size, zero-allocation-per-frame motion controller implementing the
//! "Zero-Waste Motion" choreography for Troy Disk Auditor.

use std::f32::consts::TAU;

use troy_model::{MotionPreset, NodeId, Rgba8};

use crate::layout::Point2;
use crate::spring::{SpringParams, SpringState};

/// Maximum number of concentric rings driven by Blossom Unfurl stagger.
pub const MAX_BLOSSOM_RINGS: usize = 8;
/// Stagger delay between consecutive rings during Blossom Unfurl (35 ms).
pub const BLOSSOM_STAGGER_SEC: f32 = 0.035;
/// Fixed pool capacity for Gravitational Arc ghost petals flying to the Collector.
pub const MAX_GHOST_PETALS: usize = 4;
/// Fixed pool capacity for simultaneous Post-Delete Collapse animations.
pub const MAX_COLLAPSE_ANIMS: usize = 8;
/// Maximum Sonar/Orbital Sweep step frequency in `FullMotion` mode (Hz).
pub const SCAN_THROTTLE_HZ: f32 = 30.0;
/// Maximum Sonar/Orbital Sweep step frequency in `Eco` mode (Hz).
pub const ECO_SCAN_THROTTLE_HZ: f32 = 20.0;
/// Opacity multiplier for unrelated sectors during Lineage Spotlight (`1.0 → 0.72`).
pub const SPOTLIGHT_DIM_FACTOR: f32 = 0.72;
/// Radial hover lift in logical pixels (`+4..6 px`).
pub const HOVER_LIFT_PX: f32 = 5.0;

/// Ghost petal travelling along a quadratic Bézier arc into the Collector dock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GhostPetal {
    pub start: Point2,
    pub control: Point2,
    pub end: Point2,
    pub color: Rgba8,
    pub progress: SpringState,
}

impl GhostPetal {
    /// Evaluates the quadratic Bézier curve at normalized parameter `t ∈ [0, 1]`.
    #[must_use]
    pub fn sample(&self, t: f32) -> Point2 {
        let t = t.clamp(0.0, 1.0);
        let u = 1.0 - t;
        let uu = u * u;
        let tt = t * t;
        let two_ut = 2.0 * u * t;
        Point2::new(
            uu * self.start.x + two_ut * self.control.x + tt * self.end.x,
            uu * self.start.y + two_ut * self.control.y + tt * self.end.y,
        )
    }

    /// Current interpolated position along the arc.
    #[must_use]
    pub fn current_pos(&self) -> Point2 {
        self.sample(self.progress.value)
    }

    /// Scale multiplier tapering as the ghost petal lands in the Collector.
    #[must_use]
    pub fn current_scale(&self) -> f32 {
        let t = self.progress.value.clamp(0.0, 1.0);
        1.0 - 0.55 * t
    }

    /// Opacity multiplier fading cleanly on arrival.
    #[must_use]
    pub fn current_opacity(&self) -> f32 {
        let t = self.progress.value.clamp(0.0, 1.0);
        1.0 - 0.85 * t * t
    }
}

/// Active Post-Delete Collapse animation shrinking a deleted sector's angular span `Δθ → 0°`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollapseAnim {
    pub node_id: NodeId,
    pub start_angle: f32,
    pub initial_span: f32,
    pub ring: u8,
    /// Factor animating from `1.0` down to `0.0`.
    pub factor: SpringState,
}

impl CollapseAnim {
    /// Current remaining angular span in radians.
    #[must_use]
    pub fn current_span(&self) -> f32 {
        self.initial_span * self.factor.value.clamp(0.0, 1.0)
    }
}

/// Fluid Polar Morph Zoom interpolation state (`[θ₀, θ₁, r₀, r₁] ↔ 360°`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolarMorphState {
    pub active: bool,
    pub from_start_angle: f32,
    pub from_end_angle: f32,
    pub from_inner_radius: f32,
    pub from_outer_radius: f32,
    /// Progress `0.0` (source wedge) → `1.0` (full 360° ring).
    pub progress: SpringState,
}

impl Default for PolarMorphState {
    fn default() -> Self {
        Self {
            active: false,
            from_start_angle: 0.0,
            from_end_angle: TAU,
            from_inner_radius: 0.0,
            from_outer_radius: 0.0,
            progress: SpringState::new(1.0),
        }
    }
}

impl PolarMorphState {
    /// Returns the interpolated `(start_angle, end_angle, inner_radius, outer_radius)`.
    #[must_use]
    pub fn interpolated_arc(&self, target_inner: f32, target_outer: f32) -> (f32, f32, f32, f32) {
        let t = self.progress.value.clamp(0.0, 1.0);
        let full_start = -std::f32::consts::FRAC_PI_2;
        let full_end = full_start + TAU;
        let start = lerp(self.from_start_angle, full_start, t);
        let end = lerp(self.from_end_angle, full_end, t);
        let inner = lerp(self.from_inner_radius, target_inner, t);
        let outer = lerp(self.from_outer_radius, target_outer, t);
        (start, end, inner, outer)
    }
}

/// Fixed-size, zero-heap-allocation-per-frame animation controller.
///
/// Guaranteed `std::mem::size_of::<MotionController>() < 65_536` (typically `< 1 KB`).
#[derive(Debug, Clone)]
pub struct MotionController {
    preset: MotionPreset,

    // Sonar / Orbital Sweep (throttled ≤ 30 Hz)
    scan_active: bool,
    scan_phase: f32,
    scan_accum_sec: f32,

    // Blossom Unfurl (stagger 35 ms per ring)
    blossom_active: bool,
    blossom_elapsed_sec: f32,
    blossom_rings: [SpringState; MAX_BLOSSOM_RINGS],

    // Fluid Polar Morph Zoom
    zoom_morph: PolarMorphState,

    // Magnetic Hover & Lineage Spotlight
    hovered_sector: Option<usize>,
    // Keep outgoing sectors alive while the pointer moves across ring boundaries.
    lifts: [Option<(usize, SpringState)>; 12],
    spotlight_dim: SpringState,
    hub_crossfade: SpringState,

    // Gravitational Arc pool (≤ 4)
    ghost_petals: [Option<GhostPetal>; MAX_GHOST_PETALS],

    // Post-Delete Collapse pool (≤ 8)
    collapses: [Option<CollapseAnim>; MAX_COLLAPSE_ANIMS],

    // Collector Pill Bounce & Rolling Counter
    pill_bounce: SpringState,
    rolling_bytes: SpringState,
    rolling_rate: SpringState,

    // Cached active flag updated after every tick/trigger for O(1) idle checks
    has_active_springs: bool,
}

impl Default for MotionController {
    fn default() -> Self {
        Self::new(MotionPreset::FullMotion)
    }
}

impl MotionController {
    /// Creates an idle controller with the given [`MotionPreset`].
    #[must_use]
    pub fn new(preset: MotionPreset) -> Self {
        Self {
            preset,
            scan_active: false,
            scan_phase: 0.0,
            scan_accum_sec: 0.0,
            blossom_active: false,
            blossom_elapsed_sec: 0.0,
            blossom_rings: [SpringState::new(1.0); MAX_BLOSSOM_RINGS],
            zoom_morph: PolarMorphState::default(),
            hovered_sector: None,
            lifts: [None; 12],
            spotlight_dim: SpringState::new(1.0),
            hub_crossfade: SpringState::new(0.0),
            ghost_petals: [None; MAX_GHOST_PETALS],
            collapses: [None; MAX_COLLAPSE_ANIMS],
            pill_bounce: SpringState::new(1.0),
            rolling_bytes: SpringState::new(0.0),
            rolling_rate: SpringState::new(0.0),
            has_active_springs: false,
        }
    }

    /// Returns the active [`MotionPreset`].
    #[must_use]
    pub const fn preset(&self) -> MotionPreset {
        self.preset
    }

    /// Switches the motion preset. Switching to [`MotionPreset::Reduced`] immediately snaps
    /// all active springs and clears decorative ghost petals and collapse animations.
    pub fn set_preset(&mut self, preset: MotionPreset) {
        self.preset = preset;
        if preset == MotionPreset::Reduced {
            self.snap_all();
        }
    }

    /// Starts the throttled Sonar/Orbital Sweep animation.
    pub fn start_scan(&mut self) {
        self.scan_active = true;
        self.scan_accum_sec = 0.0;
    }

    /// Stops the Sonar/Orbital Sweep animation.
    pub fn stop_scan(&mut self) {
        self.scan_active = false;
        self.scan_accum_sec = 0.0;
    }

    /// Returns `true` if the Sonar/Orbital Sweep is active.
    #[must_use]
    pub const fn is_scanning(&self) -> bool {
        self.scan_active
    }

    /// Current orbital sweep phase in `[0.0, 1.0)`.
    #[must_use]
    pub const fn scan_phase(&self) -> f32 {
        self.scan_phase
    }

    /// Triggers the staggered Blossom Unfurl ring reveal.
    pub fn trigger_blossom(&mut self) {
        self.lifts.fill(None);
        self.zoom_morph = PolarMorphState::default();
        if self.preset == MotionPreset::Reduced {
            for ring in &mut self.blossom_rings {
                ring.value = 1.0;
                ring.target = 1.0;
                ring.velocity = 0.0;
            }
            self.blossom_active = false;
            return;
        }
        self.blossom_active = true;
        self.blossom_elapsed_sec = 0.0;
        for ring in &mut self.blossom_rings {
            ring.value = 0.0;
            ring.target = 1.0;
            ring.velocity = 0.0;
        }
        self.has_active_springs = true;
    }

    /// Returns the reveal progress (`0 → 1`, with gentle overshoot in `FullMotion`) for `ring`.
    #[must_use]
    pub fn blossom_ring_progress(&self, ring: usize) -> f32 {
        self.blossom_rings.get(ring).map_or(1.0, |s| s.value)
    }

    /// Starts a Fluid Polar Morph Zoom from source wedge polar bounds into a full 360° ring.
    pub fn trigger_zoom_morph(
        &mut self,
        from_start_angle: f32,
        from_end_angle: f32,
        from_inner_radius: f32,
        from_outer_radius: f32,
    ) {
        // A new root replaces an unfinished reveal, including rapid navigation.
        self.blossom_active = false;
        self.blossom_rings.fill(SpringState::new(1.));
        self.lifts.fill(None);
        self.zoom_morph.from_start_angle = from_start_angle;
        self.zoom_morph.from_end_angle = from_end_angle;
        self.zoom_morph.from_inner_radius = from_inner_radius;
        self.zoom_morph.from_outer_radius = from_outer_radius;

        if self.preset == MotionPreset::Reduced {
            self.zoom_morph.progress = SpringState::new(1.0);
            self.zoom_morph.active = false;
            return;
        }

        self.zoom_morph.progress.value = 0.0;
        self.zoom_morph.progress.target = 1.0;
        self.zoom_morph.progress.velocity = 0.0;
        self.zoom_morph.active = true;
        self.has_active_springs = true;
    }

    /// Read-only access to the current polar morph zoom state.
    #[must_use]
    pub const fn zoom_morph(&self) -> &PolarMorphState {
        &self.zoom_morph
    }

    /// Updates the hovered sector, driving Magnetic Hover lift, Lineage Spotlight dimming,
    /// and center hub cross-fade.
    pub fn set_hovered_sector(&mut self, sector: Option<usize>) {
        if self.hovered_sector == sector {
            return;
        }
        self.hovered_sector = sector;
        let is_hovered = sector.is_some();
        for (_, lift) in self.lifts.iter_mut().flatten() {
            lift.set_target(0.0);
        }
        if let Some(id) = sector {
            // Re-entering a settling sector preserves its position and velocity.
            let idx = self
                .lifts
                .iter()
                .position(|v| v.is_some_and(|(i, _)| i == id))
                .or_else(|| self.lifts.iter().position(Option::is_none))
                .unwrap_or_else(|| {
                    self.lifts
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| a.unwrap().1.value.total_cmp(&b.unwrap().1.value))
                        .unwrap()
                        .0
                });
            if !self.lifts[idx].is_some_and(|(i, _)| i == id) {
                self.lifts[idx] = Some((id, SpringState::new(0.0)));
            }
            self.lifts[idx]
                .as_mut()
                .unwrap()
                .1
                .set_target(HOVER_LIFT_PX);
        }
        self.spotlight_dim.set_target(if is_hovered {
            SPOTLIGHT_DIM_FACTOR
        } else {
            1.0
        });
        self.hub_crossfade
            .set_target(if is_hovered { 1.0 } else { 0.0 });

        if self.preset == MotionPreset::Reduced {
            self.snap_lifts();
            self.spotlight_dim.snap_to_target();
            self.hub_crossfade.snap_to_target();
        } else {
            self.has_active_springs = true;
        }
    }

    /// Currently hovered sector index, if any.
    #[must_use]
    pub const fn hovered_sector(&self) -> Option<usize> {
        self.hovered_sector
    }

    /// Current radial hover lift in pixels (`0.0..=HOVER_LIFT_PX`).
    #[must_use]
    pub fn hover_lift_px(&self) -> f32 {
        self.sector_lifts()
            .find(|(id, _)| Some(*id) == self.hovered_sector)
            .map_or(0.0, |(_, v)| v)
    }

    /// Per-sector travel in points, including sectors still springing back.
    pub fn sector_lifts(&self) -> impl Iterator<Item = (usize, f32)> + '_ {
        self.lifts
            .iter()
            .flatten()
            .map(|(id, s)| (*id, s.value.clamp(0.0, HOVER_LIFT_PX)))
    }

    fn snap_lifts(&mut self) {
        self.lifts.fill(None);
        self.lifts[0] = self
            .hovered_sector
            .map(|id| (id, SpringState::new(HOVER_LIFT_PX)));
    }

    /// Current Lineage Spotlight dim multiplier for unrelated sectors (`1.0 → 0.72`).
    #[must_use]
    pub const fn spotlight_dim(&self) -> f32 {
        self.spotlight_dim.value
    }

    /// Current center hub text cross-fade progress (`0.0` = root, `1.0` = hovered).
    #[must_use]
    pub const fn hub_crossfade(&self) -> f32 {
        self.hub_crossfade.value
    }

    /// Spawns a Gravitational Arc ghost petal in the fixed pool of 4.
    ///
    /// Returns `false` and performs a no-op in [`MotionPreset::Eco`] or [`MotionPreset::Reduced`].
    pub fn spawn_ghost_petal(
        &mut self,
        start: Point2,
        control: Point2,
        end: Point2,
        color: Rgba8,
    ) -> bool {
        if self.preset != MotionPreset::FullMotion {
            return false;
        }
        let petal = GhostPetal {
            start,
            control,
            end,
            color,
            progress: SpringState {
                value: 0.0,
                target: 1.0,
                velocity: 0.0,
            },
        };
        if let Some(slot) = self.ghost_petals.iter_mut().find(|s| s.is_none()) {
            *slot = Some(petal);
        } else {
            // Pool full: replace the petal closest to completion.
            let mut best_idx = 0;
            let mut best_val = -1.0f32;
            for (idx, existing) in self.ghost_petals.iter().enumerate() {
                if let Some(p) = existing {
                    if p.progress.value > best_val {
                        best_val = p.progress.value;
                        best_idx = idx;
                    }
                }
            }
            self.ghost_petals[best_idx] = Some(petal);
        }
        self.has_active_springs = true;
        true
    }

    /// Read-only view of the fixed ghost petal pool.
    #[must_use]
    pub const fn ghost_petals(&self) -> &[Option<GhostPetal>; MAX_GHOST_PETALS] {
        &self.ghost_petals
    }

    /// Spawns a Post-Delete Collapse animation in the fixed pool of 8.
    ///
    /// Returns `false` and performs a no-op in [`MotionPreset::Reduced`].
    pub fn spawn_collapse(
        &mut self,
        node_id: NodeId,
        start_angle: f32,
        initial_span: f32,
        ring: u8,
    ) -> bool {
        if self.preset == MotionPreset::Reduced {
            return false;
        }
        let anim = CollapseAnim {
            node_id,
            start_angle,
            initial_span: initial_span.max(0.0),
            ring,
            factor: SpringState {
                value: 1.0,
                target: 0.0,
                velocity: 0.0,
            },
        };
        if let Some(slot) = self.collapses.iter_mut().find(|s| s.is_none()) {
            *slot = Some(anim);
        } else {
            // Pool full: replace the animation closest to completion.
            let mut best_idx = 0;
            let mut best_factor = f32::INFINITY;
            for (idx, existing) in self.collapses.iter().enumerate() {
                if let Some(c) = existing {
                    if c.factor.value < best_factor {
                        best_factor = c.factor.value;
                        best_idx = idx;
                    }
                }
            }
            self.collapses[best_idx] = Some(anim);
        }
        self.has_active_springs = true;
        true
    }

    /// Read-only view of the fixed collapse animation pool.
    #[must_use]
    pub const fn collapses(&self) -> &[Option<CollapseAnim>; MAX_COLLAPSE_ANIMS] {
        &self.collapses
    }

    /// Triggers a tactile spring bounce on the Collector pill.
    pub fn trigger_pill_bounce(&mut self) {
        if self.preset == MotionPreset::Reduced {
            self.pill_bounce = SpringState::new(1.0);
            return;
        }
        self.pill_bounce.value = 1.0;
        self.pill_bounce.target = 1.0;
        self.pill_bounce.velocity = 3.2;
        self.has_active_springs = true;
    }

    /// Current Collector pill scale multiplier.
    #[must_use]
    pub const fn pill_scale(&self) -> f32 {
        self.pill_bounce.value
    }

    /// Sets the target value for the rolling freed-bytes counter.
    pub fn set_rolling_bytes(&mut self, bytes: f64) {
        let target_mb = (bytes / 1_000_000.0) as f32;
        self.rolling_bytes.set_target(target_mb);
        if self.preset == MotionPreset::Reduced {
            self.rolling_bytes.snap_to_target();
        } else {
            self.has_active_springs = true;
        }
    }

    /// Current interpolated rolling bytes value.
    #[must_use]
    pub fn rolling_bytes(&self) -> f64 {
        f64::from(self.rolling_bytes.value.max(0.0)) * 1_000_000.0
    }

    /// Sets the target value for the rolling scan rate (`files/s`).
    pub fn set_rolling_rate(&mut self, rate: f32) {
        self.rolling_rate.set_target((rate.max(0.0)) / 1000.0);
        if self.preset == MotionPreset::Reduced {
            self.rolling_rate.snap_to_target();
        } else {
            self.has_active_springs = true;
        }
    }

    /// Current interpolated rolling scan rate (`files/s`).
    #[must_use]
    pub fn rolling_rate(&self) -> f32 {
        self.rolling_rate.value.max(0.0) * 1000.0
    }

    /// Recommended repaint delay in seconds for the host event loop.
    ///
    /// - Returns `None` when completely idle (**0% GPU**).
    /// - Returns `Some(0.0)` when springs need full-frame stepping.
    /// - Returns `Some(1.0 / throttle_hz)` when only the Sonar/Orbital Sweep is active.
    #[must_use]
    pub fn next_repaint_delay(&self) -> Option<f32> {
        if self.has_active_springs {
            Some(0.0)
        } else if self.scan_active {
            let hz = self.effective_scan_hz();
            Some(1.0 / hz)
        } else {
            None
        }
    }

    /// Advances all active animations by `dt_sec`.
    ///
    /// Returns `true` if any animation or throttled scan sweep remains active, or `false`
    /// once everything has settled (auto-sleep).
    pub fn tick(&mut self, dt_sec: f32) -> bool {
        if !dt_sec.is_finite() || dt_sec < 0.0 {
            return self.is_animating();
        }

        let eco = self.preset == MotionPreset::Eco;
        let blossom_p = scale_params(SpringParams::blossom(), eco);
        let zoom_p = scale_params(SpringParams::zoom(), eco);
        let hover_p = scale_params(SpringParams::hover_lift(), eco);
        let collapse_p = scale_params(SpringParams::collapse(), eco);
        let counter_p = scale_params(SpringParams::counter(), eco);

        let mut any_spring = false;

        // 1. Throttled Sonar / Orbital Sweep
        if self.scan_active {
            let interval = 1.0 / self.effective_scan_hz();
            self.scan_accum_sec += dt_sec;
            if self.scan_accum_sec >= interval {
                let steps = (self.scan_accum_sec / interval).floor();
                let consumed = steps * interval;
                self.scan_accum_sec -= consumed;
                // Complete one smooth orbital revolution every ~1.6 seconds.
                self.scan_phase = (self.scan_phase + consumed / 1.6).rem_euclid(1.0);
            }
        }

        // 2. Blossom Unfurl (stagger 35 ms per ring)
        if self.blossom_active {
            self.blossom_elapsed_sec += dt_sec;
            let mut blossom_running = false;
            for (idx, ring) in self.blossom_rings.iter_mut().enumerate() {
                let delay = idx as f32 * BLOSSOM_STAGGER_SEC;
                if self.blossom_elapsed_sec < delay || ring.step(dt_sec, blossom_p) {
                    blossom_running = true;
                }
            }
            self.blossom_active = blossom_running;
            any_spring |= blossom_running;
        }

        // 3. Fluid Polar Morph Zoom
        if self.zoom_morph.active {
            let running = self.zoom_morph.progress.step(dt_sec, zoom_p);
            self.zoom_morph.active = running;
            any_spring |= running;
        }

        // 4. Magnetic Hover, Lineage Spotlight & Hub Cross-fade
        let lift_params = scale_params(SpringParams::new(350.0, 34.0, 0.002), eco);
        for slot in &mut self.lifts {
            if let Some((_, spring)) = slot {
                if spring.step(dt_sec, lift_params) {
                    any_spring = true;
                } else if spring.target == 0.0 {
                    *slot = None;
                }
            }
        }
        any_spring |= self.spotlight_dim.step(dt_sec, hover_p);
        any_spring |= self.hub_crossfade.step(dt_sec, hover_p);

        // 5. Gravitational Arc Ghost Petals
        for slot in &mut self.ghost_petals {
            if let Some(petal) = slot {
                if petal.progress.step(dt_sec, zoom_p) {
                    any_spring = true;
                } else {
                    *slot = None;
                }
            }
        }

        // 6. Post-Delete Collapse animations
        for slot in &mut self.collapses {
            if let Some(anim) = slot {
                if anim.factor.step(dt_sec, collapse_p) {
                    any_spring = true;
                } else {
                    *slot = None;
                }
            }
        }

        // 7. Collector Pill Bounce & Rolling Counters
        any_spring |= self.pill_bounce.step(dt_sec, hover_p);
        any_spring |= self.rolling_bytes.step(dt_sec, counter_p);
        any_spring |= self.rolling_rate.step(dt_sec, counter_p);

        self.has_active_springs = any_spring;
        self.is_animating()
    }

    /// Returns `true` if any spring or scan sweep is currently active.
    #[must_use]
    pub const fn is_animating(&self) -> bool {
        self.has_active_springs || self.scan_active
    }

    fn effective_scan_hz(&self) -> f32 {
        if self.preset == MotionPreset::Eco {
            ECO_SCAN_THROTTLE_HZ
        } else {
            SCAN_THROTTLE_HZ
        }
    }

    fn snap_all(&mut self) {
        self.blossom_active = false;
        for ring in &mut self.blossom_rings {
            ring.value = 1.0;
            ring.target = 1.0;
            ring.velocity = 0.0;
        }
        self.zoom_morph.active = false;
        self.zoom_morph.progress.snap_to_target();
        self.snap_lifts();
        self.spotlight_dim.snap_to_target();
        self.hub_crossfade.snap_to_target();
        self.ghost_petals = [None; MAX_GHOST_PETALS];
        self.collapses = [None; MAX_COLLAPSE_ANIMS];
        self.pill_bounce = SpringState::new(1.0);
        self.rolling_bytes.snap_to_target();
        self.rolling_rate.snap_to_target();
        self.has_active_springs = false;
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn scale_params(params: SpringParams, eco: bool) -> SpringParams {
    if eco {
        params.for_eco()
    } else {
        params
    }
}


