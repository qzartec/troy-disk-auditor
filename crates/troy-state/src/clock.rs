use troy_model::MotionPreset;
use troy_sunburst::{MotionController, ECO_SCAN_THROTTLE_HZ, SCAN_THROTTLE_HZ};

const MAX_TOAST_SLEEP_MS: f32 = 60_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepaintSchedule {
    None,
    AfterMs(u64),
    Immediate,
}

impl RepaintSchedule {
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
    #[must_use]
    pub fn new(preset: MotionPreset) -> Self {
        Self {
            motion: MotionController::new(preset),
            preset,
            toast_active: false,
            toast_remaining_ms: None,
        }
    }

    #[must_use]
    pub const fn preset(&self) -> MotionPreset {
        self.preset
    }

    pub fn set_preset(&mut self, preset: MotionPreset) {
        self.preset = preset;
        self.motion.set_preset(preset);
    }

    #[must_use]
    pub fn scan_throttle_ms(&self) -> u64 {
        let hz = if self.preset == MotionPreset::Eco {
            ECO_SCAN_THROTTLE_HZ
        } else {
            SCAN_THROTTLE_HZ
        };
        (1000.0 / hz).round() as u64
    }

    pub fn sync_toast(&mut self, remaining_sec: Option<f32>) {
        match remaining_sec {
            Some(sec) if sec > 0.0 && sec.is_finite() => {
                self.toast_active = true;
                self.toast_remaining_ms =
                    Some((sec * 1000.0).ceil().clamp(16.0, MAX_TOAST_SLEEP_MS) as u64);
            }
            _ => {
                self.toast_active = false;
                self.toast_remaining_ms = None;
            }
        }
    }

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

    #[must_use]
    pub const fn is_idle(&self) -> bool {
        !self.motion.is_animating() && !self.toast_active
    }
}


