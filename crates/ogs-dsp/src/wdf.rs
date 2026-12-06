/// Minimal Wave Digital Filter primitives.
/// Used for faithful nonlinear clipping stages (diodes) in drive pedals.

#[derive(Debug, Clone, Copy)]
pub struct WdfResistor {
    pub rp: f32,
}
impl WdfResistor {
    pub fn new(r: f32) -> Self {
        Self { rp: r.max(1e-9) }
    }
    #[inline]
    pub fn incident(&self, _a: f32) -> f32 {
        0.0
    } // reflected = 0 for matched resistor
}

#[derive(Debug, Clone, Copy)]
pub struct WdfCapacitor {
    pub rp: f32,
    state: f32, // previous incident
}
impl WdfCapacitor {
    pub fn new(c: f32, fs: f32) -> Self {
        Self {
            rp: 1.0 / (2.0 * c.max(1e-18) * fs),
            state: 0.0,
        }
    }
    pub fn set_cap(&mut self, c: f32, fs: f32) {
        self.rp = 1.0 / (2.0 * c.max(1e-18) * fs);
    }
    #[inline]
    pub fn reflected(&self) -> f32 {
        self.state
    }
    #[inline]
    pub fn incident(&mut self, a: f32) {
        self.state = a;
    }
    pub fn reset(&mut self) {
        self.state = 0.0;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WdfVoltageSource {
    pub rp: f32,
    pub vs: f32,
}
impl WdfVoltageSource {
    pub fn new(rp: f32) -> Self {
        Self {
            rp: rp.max(1e-9),
            vs: 0.0,
        }
    }
    pub fn set_voltage(&mut self, v: f32) {
        self.vs = v;
    }
    #[inline]
    pub fn reflected(&self) -> f32 {
        self.vs
    }
}

/// Series adaptor (2-port to 1-port)
#[derive(Debug, Clone, Copy)]
pub struct WdfSeries {
    pub p1_r: f32,
    pub p2_r: f32,
    b1: f32,
    b2: f32,
}
impl WdfSeries {
    pub fn new(r1: f32, r2: f32) -> Self {
        Self {
            p1_r: r1,
            p2_r: r2,
            b1: 0.0,
            b2: 0.0,
        }
    }
    #[inline]
    pub fn incident(&mut self, a: f32) -> (f32, f32) {
        let b1 = self.b1 - (self.p1_r / (self.p1_r + self.p2_r)) * (a + self.b1 + self.b2);
        let b2 = -(a + b1);
        (b1, b2)
    }
    #[inline]
    pub fn set_reflections(&mut self, b1: f32, b2: f32) {
        self.b1 = b1;
        self.b2 = b2;
    }
    pub fn port_resistance(&self) -> f32 {
        self.p1_r + self.p2_r
    }
}

/// Antiparallel diode pair root (Newton solver).
/// Solves for the incident wave at the nonlinear root given reflected wave `a`.
#[derive(Debug, Clone, Copy)]
pub struct DiodePairRoot {
    pub rp: f32,
    pub is: f32,
    pub vt: f32,
}
impl DiodePairRoot {
    pub fn new_si() -> Self {
        Self {
            rp: 1.0,
            is: 1e-9,
            vt: 25.85e-3,
        }
    }
    pub fn new_ge() -> Self {
        Self {
            rp: 1.0,
            is: 1e-6,
            vt: 25.85e-3,
        }
    }
    pub fn set_rp(&mut self, rp: f32) {
        self.rp = rp.max(1.0);
    }

    /// Given reflected wave a from the linear network, return incident wave b.
    #[inline]
    pub fn solve(&self, a: f32) -> f32 {
        // v_d = (a+b)/2, i_d = (a-b)/(2*rp)
        // diode pair: i = Is*(exp(v/vt) - exp(-v/vt)) = 2*Is*sinh(v/vt)
        // equation: (a-b)/(2*rp) = 2*Is*sinh((a+b)/(2*vt))
        // Newton on b
        let mut b = -a * 0.9;
        let two_is = 2.0 * self.is;
        let inv_2rp = 1.0 / (2.0 * self.rp);
        let inv_2vt = 1.0 / (2.0 * self.vt);
        for _ in 0..8 {
            let v = (a + b) * 0.5;
            let x = v * inv_2vt * 2.0; // v/vt
            let sinh_x = x.sinh();
            let cosh_x = x.cosh();
            let f = (a - b) * inv_2rp - two_is * sinh_x;
            let df = -inv_2rp - two_is * cosh_x * inv_2vt * 2.0;
            let step = f / (df - 1e-12);
            b -= step;
            if step.abs() < 1e-7 {
                break;
            }
        }
        b
    }
}

/// Simple diode clipper (standalone function) using Newton-Raphson.
/// Models antiparallel silicon diodes. Good for DS-1 style hard clip.
#[inline]
pub fn diode_clip_pair(x: f32, drive: f32, is: f32, vt: f32) -> f32 {
    // Solve drive*x = v + R*Is*2*sinh(v/vt) with R~=1 (normalized)
    let target = x * drive;
    let mut v = target.clamp(-1.5, 1.5);
    for _ in 0..6 {
        let sv = (v / vt).clamp(-20.0, 20.0);
        let sinh_v = sv.sinh();
        let cosh_v = sv.cosh();
        let f = v + 2.0 * is * 1e4 * sinh_v - target; // scaled R*Is
        let df = 1.0 + 2.0 * is * 1e4 * cosh_v / vt;
        let step = f / df;
        v -= step;
        if step.abs() < 1e-6 {
            break;
        }
    }
    v
}
