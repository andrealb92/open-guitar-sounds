use std::f32::consts::PI;

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}
#[inline]
pub fn gain_to_db(g: f32) -> f32 {
    20.0 * g.abs().max(1e-12).log10()
}
#[inline]
pub fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi)
}
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Fast tanh approximation (good enough for audio drive, RT-safe).
///
/// Saturated inputs (`|x| >= 10`) map cleanly to `±1.0` without overflowing the
/// polynomial, and `NaN` maps to `0.0` so non-finite spikes never poison
/// downstream filters.
#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    if x.is_nan() {
        return 0.0;
    }
    if x >= 10.0 {
        return 1.0;
    }
    if x <= -10.0 {
        return -1.0;
    }
    let x2 = x * x;
    let x3 = x2 * x;
    let x5 = x3 * x2;
    let a = x + (0.16489087 * x3) + (0.00985468 * x5);
    a / (1.0 + (a * a)).sqrt()
}

#[inline]
pub fn soft_clip(x: f32) -> f32 {
    fast_tanh(x)
}

#[inline]
pub fn hard_clip(x: f32, drive: f32) -> f32 {
    clamp(x * drive, -1.0, 1.0)
}

/// One-pole lowpass coefficient from cutoff Hz.
#[inline]
pub fn one_pole_lp_coeff(sr: f32, hz: f32) -> f32 {
    let x = (-2.0 * PI * hz / sr).exp();
    1.0 - x
}

#[inline]
pub fn one_pole_hp_coeff(sr: f32, hz: f32) -> f32 {
    (-2.0 * PI * hz / sr).exp()
}

/// Simple DC blocker.
#[derive(Debug, Clone)]
pub struct DcBlock {
    x1: f32,
    y1: f32,
    r: f32,
}
impl DcBlock {
    pub fn new() -> Self {
        Self {
            x1: 0.0,
            y1: 0.0,
            r: 0.995,
        }
    }
    pub fn set_sample_rate(&mut self, sr: f32) {
        // ~10 Hz
        self.r = 1.0 - (2.0 * PI * 10.0 / sr);
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = x - self.x1 + self.r * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }
}
impl Default for DcBlock {
    fn default() -> Self {
        Self::new()
    }
}

/// One-pole lowpass.
#[derive(Debug, Clone)]
pub struct OnePoleLp {
    a: f32,
    y: f32,
}
impl OnePoleLp {
    pub fn new() -> Self {
        Self { a: 1.0, y: 0.0 }
    }
    pub fn set_cutoff(&mut self, sr: f32, hz: f32) {
        self.a = one_pole_lp_coeff(sr, hz.max(1.0));
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.y += self.a * (x - self.y);
        self.y
    }
    pub fn reset(&mut self) {
        self.y = 0.0;
    }
}
impl Default for OnePoleLp {
    fn default() -> Self {
        Self::new()
    }
}

/// One-pole highpass.
#[derive(Debug, Clone)]
pub struct OnePoleHp {
    a: f32,
    x1: f32,
    y: f32,
}
impl OnePoleHp {
    pub fn new() -> Self {
        Self {
            a: 0.0,
            x1: 0.0,
            y: 0.0,
        }
    }
    pub fn set_cutoff(&mut self, sr: f32, hz: f32) {
        self.a = one_pole_hp_coeff(sr, hz.max(1.0));
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        self.y = self.a * (self.y + x - self.x1);
        self.x1 = x;
        self.y
    }
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y = 0.0;
    }
}
impl Default for OnePoleHp {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_tanh_handles_extreme_and_non_finite_inputs() {
        assert_eq!(fast_tanh(0.0), 0.0);
        assert_eq!(fast_tanh(f32::NAN), 0.0);
        assert_eq!(fast_tanh(f32::INFINITY), 1.0);
        assert_eq!(fast_tanh(f32::NEG_INFINITY), -1.0);
        assert_eq!(fast_tanh(1.0e5), 1.0);
        assert_eq!(fast_tanh(-1.0e5), -1.0);
        assert_eq!(fast_tanh(1.0e20), 1.0);
        assert_eq!(fast_tanh(-1.0e20), -1.0);
        assert_eq!(fast_tanh(f32::MAX), 1.0);
        assert_eq!(fast_tanh(f32::MIN), -1.0);
        for x in [-9.9f32, -2.0, -0.5, 0.5, 2.0, 9.9] {
            let y = fast_tanh(x);
            assert!(y.is_finite() && (-1.0..=1.0).contains(&y), "x={x}, y={y}");
        }
    }
}
