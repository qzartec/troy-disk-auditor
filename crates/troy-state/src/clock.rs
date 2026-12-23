//! Event-driven animation clock enforcing "Zero-Waste Motion" auto-sleep.

use troy_model::MotionPreset;
use troy_sunburst::{MotionController, ECO_SCAN_THROTTLE_HZ, SCAN_THROTTLE_HZ};

/// Repaint schedule returned to the GUI event loop after each clock tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepaintSchedule {
    /// Completely idle: host should sleep (**0% GPU / < 0.5% CPU**).
    None,
    /// Wake again after the given delay in milliseconds (throttled scan/countdown/toast).
    AfterMs(u64),
    /// Request an immediate next frame for active springs.
    Immediate,
}

impl RepaintSchedule {
    /// Combines two schedules, choosing the more urgent one.
    #[must_use]
    pub const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Immediate, _) | (_, Self::Immediate) => Self::Immediate,
            (Self::AfterMs(a), Self::AfterMs(b)) => Self::AfterMs(if a < b { a } else { b }),
            (Self::AfterMs(a), Self::None) => Self::AfterMs(a),
            (Self::None, Self::AfterMs(b)) => Self::AfterMs(b),
            (Self::None, Self::None) => Self::None,
        }
    }
}

/// Coordinates [`MotionController`], scan throttling, Orbital Fuse countdown,
/// and toast expiration under the active [`MotionPreset`].
#[derive(Debug, Clone)]
pub struct AnimationClock {
    pub motion: MotionController,
    preset: MotionPreset,
    toast_active: bool,
    toast_remaining_ms: Option<u64>,
}

impl Default for AnimationClock {
    fn default() -> Self {
        Self::new(MotionPreset::FullMotion)
    }
}

impl AnimationClock {
    /// Creates an idle clock with the given [`MotionPreset`].
    #[must_use]
    pub fn new(preset: MotionPreset) -> Self {
        Self {
            motion: MotionController::new(preset),
            preset,
            toast_active: false,
            toast_remaining_ms: None,
        }
    }

    /// Returns the active [`MotionPreset`].
    #[must_use]
    pub const fn preset(&self) -> MotionPreset {
        self.preset
    }

    /// Switches the motion preset and propagates it to [`MotionController`].
    pub fn set_preset(&mut self, preset: MotionPreset) {
        self.preset = preset;
        self.motion.set_preset(preset);
    }

    /// Maximum scan progress update interval in milliseconds for the current preset.
    #[must_use]
    pub fn scan_throttle_ms(&self) -> u64 {
        let hz = if self.preset == MotionPreset::Eco {
            ECO_SCAN_THROTTLE_HZ
        } else {
            SCAN_THROTTLE_HZ
        };
        (1000.0 / hz).round() as u64
    }

    /// Informs the clock whether a toast notification is currently visible and how
    /// long until it expires.
    pub fn sync_toast(&mut self, remaining_sec: Option<f32>) {
        match remaining_sec {
            Some(sec) if sec > 0.0 && sec.is_finite() => {
                self.toast_active = true;
                self.toast_remaining_ms = Some((sec * 1000.0).ceil().clamp(16.0, 500.0) as u64);
            }
            _ => {
                self.toast_active = false;
                self.toast_remaining_ms = None;
            }
        }
    }

    /// Advances all active springs and returns the next [`RepaintSchedule`].
    ///
    /// Guaranteed to return [`RepaintSchedule::None`] as soon as all springs,
    /// active scans, deletion countdowns, and toasts have settled.
    pub fn tick(
        &mut self,
        dt_sec: f32,
        has_active_scan: bool,
        has_countdown: bool,
    ) -> RepaintSchedule {
        if has_active_scan && !self.motion.is_scanning() {
            self.motion.start_scan();
        } else if !has_active_scan && self.motion.is_scanning() {
            self.motion.stop_scan();
        }

        let _still_animating = self.motion.tick(dt_sec);

        let mut schedule = match self.motion.next_repaint_delay() {
            None => RepaintSchedule::None,
            Some(delay) if delay <= 0.0 => RepaintSchedule::Immediate,
            Some(delay) => RepaintSchedule::AfterMs((delay * 1000.0).round().max(1.0) as u64),
        };

        if has_active_scan {
            schedule = schedule.merge(RepaintSchedule::AfterMs(self.scan_throttle_ms()));
        }
        if has_countdown {
            let fuse_schedule = if self.preset == MotionPreset::Eco {
                RepaintSchedule::AfterMs(16)
            } else {
                RepaintSchedule::Immediate
            };
            schedule = schedule.merge(fuse_schedule);
        }
        if let Some(ms) = self.toast_remaining_ms {
            if self.toast_active {
                schedule = schedule.merge(RepaintSchedule::AfterMs(ms));
            }
        }

        schedule
    }

    /// Returns `true` if no spring animation or scan sweep is currently running.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        !self.motion.is_animating() && !self.toast_active
    }
}


