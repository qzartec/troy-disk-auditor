#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    pub stiffness: f32,
    pub damping: f32,
    pub epsilon: f32,
}

impl SpringParams {
    #[must_use]
    pub const fn new(stiffness: f32, damping: f32, epsilon: f32) -> Self {
        Self {
            stiffness,
            damping,
            epsilon,
        }
    }

    #[must_use]
    pub const fn blossom() -> Self {
        Self {
            stiffness: 135.0,
            damping: 19.0,
            epsilon: 0.001,
        }
    }

    #[must_use]
    pub const fn zoom() -> Self {
        Self {
            stiffness: 262.0,
            damping: 28.5,
            epsilon: 0.001,
        }
    }

    #[must_use]
    pub const fn hover_lift() -> Self {
        Self {
            stiffness: 1005.0,
            damping: 57.1,
            epsilon: 0.002,
        }
    }

    #[must_use]
    pub const fn collapse() -> Self {
        Self {
            stiffness: 376.0,
            damping: 33.4,
            epsilon: 0.001,
        }
    }

    #[must_use]
    pub const fn counter() -> Self {
        Self {
            stiffness: 225.0,
            damping: 28.5,
            epsilon: 0.01,
        }
    }

    #[must_use]
    pub fn damping_ratio(self) -> f32 {
        let stiffness = if self.stiffness.is_finite() {
            self.stiffness.max(1e-6)
        } else {
            1.0
        };
        let damping = if self.damping.is_finite() {
            self.damping.max(0.0)
        } else {
            0.0
        };
        let omega = stiffness.sqrt();
        damping / (2.0 * omega)
    }

    #[must_use]
    pub fn for_eco(self) -> Self {
        let base_stiffness = if self.stiffness.is_finite() && self.stiffness > 0.0 {
            self.stiffness.clamp(1e-4, 1e6)
        } else {
            1.0
        };
        let base_epsilon = if self.epsilon.is_finite() && self.epsilon > 0.0 {
            self.epsilon.max(1e-6)
        } else {
            0.001
        };
        let omega = (base_stiffness * 1.8).sqrt();
        Self {
            stiffness: omega * omega,
            damping: 2.0 * omega,
            epsilon: base_epsilon * 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpringState {
    pub value: f64,
    pub target: f64,
    pub velocity: f64,
}

impl SpringState {
    #[must_use]
    pub const fn new(initial: f64) -> Self {
        let safe = if initial.is_finite() { initial } else { 0.0 };
        Self {
            value: safe,
            target: safe,
            velocity: 0.0,
        }
    }

    #[must_use]
    pub const fn value_f32(&self) -> f32 {
        self.value as f32
    }

    #[must_use]
    pub const fn target_f32(&self) -> f32 {
        self.target as f32
    }

    #[must_use]
    pub const fn velocity_f32(&self) -> f32 {
        self.velocity as f32
    }

    pub fn set_target(&mut self, target: f64) {
        if !target.is_finite() {
            return;
        }
        self.target = target;
    }

    pub fn snap_to_target(&mut self) {
        if !self.target.is_finite() {
            self.target = if self.value.is_finite() {
                self.value
            } else {
                0.0
            };
        }
        self.value = self.target;
        self.velocity = 0.0;
    }

    #[must_use]
    pub fn effective_epsilon(&self, epsilon: f64) -> f64 {
        let base = if epsilon.is_finite() {
            epsilon.max(1e-7)
        } else {
            1e-7
        };
        let value_mag = if self.value.is_finite() {
            self.value.abs()
        } else {
            0.0
        };
        let target_mag = if self.target.is_finite() {
            self.target.abs()
        } else {
            0.0
        };
        let scale = target_mag.max(value_mag).max(1.0);
        base.max(scale * f64::EPSILON * 16.0)
    }

    #[must_use]
    pub fn is_settled(&self, epsilon: f64) -> bool {
        if !self.value.is_finite() || !self.target.is_finite() || !self.velocity.is_finite() {
            return true;
        }
        let eff_eps = self.effective_epsilon(epsilon);
        self.velocity.abs() < eff_eps && (self.target - self.value).abs() < eff_eps
    }

    pub fn step(&mut self, dt_sec: f32, params: SpringParams) -> bool {
        if !self.value.is_finite() || !self.target.is_finite() || !self.velocity.is_finite() {
            if !self.target.is_finite() {
                self.target = 0.0;
            }
            self.snap_to_target();
            return false;
        }

        let base_eps = if params.epsilon.is_finite() {
            f64::from(params.epsilon).max(1e-7)
        } else {
            1e-7
        };
        let eff_eps = self.effective_epsilon(base_eps);

        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return !self.is_settled(eff_eps);
        }
        if self.is_settled(eff_eps) {
            self.snap_to_target();
            return false;
        }

        let dt = f64::from(dt_sec.min(0.5));
        let prev_value = self.value;
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        let stiffness = if params.stiffness.is_finite() {
            f64::from(params.stiffness).max(1e-4)
        } else {
            1.0
        };
        let damping = if params.damping.is_finite() {
            f64::from(params.damping).max(0.0)
        } else {
            0.0
        };
        let omega = stiffness.sqrt();
        let zeta = damping / (2.0 * omega);

        let (x_next, v_next) = if zeta < 1.0 - 1e-4 {
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let (sin_t, cos_t) = (omega_d * dt).sin_cos();
            let c1 = x0;
            let c2 = (v0 + zeta * omega * x0) / omega_d;
            let x = decay * (c1 * cos_t + c2 * sin_t);
            let v = decay
                * ((-zeta * omega * c1 + omega_d * c2) * cos_t
                    + (-zeta * omega * c2 - omega_d * c1) * sin_t);
            (x, v)
        } else if zeta > 1.0 + 1e-4 {
            let root = (zeta * zeta - 1.0).sqrt();
            let r1 = -omega * (zeta - root);
            let r2 = -omega * (zeta + root);
            let c2 = (v0 - r1 * x0) / (r2 - r1);
            let c1 = x0 - c2;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();
            let x = c1 * e1 + c2 * e2;
            let v = c1 * r1 * e1 + c2 * r2 * e2;
            (x, v)
        } else {
            let decay = (-omega * dt).exp();
            let c1 = x0;
            let c2 = v0 + omega * x0;
            let x = decay * (c1 + c2 * dt);
            let v = decay * (c2 - omega * (c1 + c2 * dt));
            (x, v)
        };

        if !x_next.is_finite() || !v_next.is_finite() {
            self.snap_to_target();
            return false;
        }

        self.value = self.target + x_next;
        self.velocity = v_next;

        if self.value == prev_value || self.is_settled(eff_eps) {
            self.snap_to_target();
            false
        } else {
            true
        }
    }
}


