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
        let omega = self.stiffness.max(1e-6).sqrt();
        self.damping / (2.0 * omega)
    }

    #[must_use]
    pub fn for_eco(self) -> Self {
        let omega = (self.stiffness * 1.8).sqrt();
        Self {
            stiffness: omega * omega,
            damping: 2.0 * omega,
            epsilon: self.epsilon * 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpringState {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
}

impl SpringState {
    #[must_use]
    pub const fn new(initial: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap_to_target(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }

    #[must_use]
    pub fn is_settled(&self, epsilon: f32) -> bool {
        self.velocity.abs() < epsilon && (self.target - self.value).abs() < epsilon
    }

    pub fn step(&mut self, dt_sec: f32, params: SpringParams) -> bool {
        let eps = params.epsilon.max(1e-6);
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return !self.is_settled(eps);
        }
        if self.is_settled(eps) {
            self.snap_to_target();
            return false;
        }

        let dt = dt_sec.min(0.5);
        let x0 = self.value - self.target;
        let v0 = self.velocity;
        let omega = params.stiffness.max(1e-4).sqrt();
        let zeta = params.damping.max(0.0) / (2.0 * omega);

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

        if self.is_settled(eps) {
            self.snap_to_target();
            false
        } else {
            true
        }
    }
}


