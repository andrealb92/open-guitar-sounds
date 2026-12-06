use std::f32::consts::TAU;

#[derive(Debug, Clone, Copy)]
pub enum LfoShape {
    Sine,
    Triangle,
}

#[derive(Debug, Clone)]
pub struct Lfo {
    phase: f32,
    sr: f32,
    freq: f32,
    pub shape: LfoShape,
}

impl Lfo {
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            sr: 48000.0,
            freq: 1.0,
            shape: LfoShape::Sine,
        }
    }
    pub fn prepare(&mut self, sr: f32) {
        self.sr = sr;
    }
    pub fn set_freq(&mut self, hz: f32) {
        self.freq = hz.max(0.01);
    }
    pub fn reset(&mut self) {
        self.phase = 0.0;
    }
    #[inline]
    pub fn tick(&mut self) -> f32 {
        let p = self.phase;
        self.phase += self.freq / self.sr;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        match self.shape {
            LfoShape::Sine => (p * TAU).sin(),
            LfoShape::Triangle => 4.0 * (p - (p + 0.5).floor()).abs() - 1.0,
        }
    }
    /// 0..1 unipolar
    #[inline]
    pub fn next_unipolar(&mut self) -> f32 {
        (self.tick() + 1.0) * 0.5
    }
}
impl Default for Lfo {
    fn default() -> Self {
        Self::new()
    }
}
