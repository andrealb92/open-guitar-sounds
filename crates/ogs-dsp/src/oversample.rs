use crate::biquad::{Biquad, BiquadKind};

/// 4x oversampler (cascade of two 2x stages) with biquad anti-alias filters.
/// RT-safe. Not perfect linear-phase but effective for pedal distortion.
#[derive(Debug, Clone)]
pub struct Oversample4x {
    up_a: [Biquad; 2],
    dn_a: [Biquad; 2],
    up_b: [Biquad; 2],
    dn_b: [Biquad; 2],
}

impl Oversample4x {
    pub fn new() -> Self {
        Self {
            up_a: [Biquad::new(), Biquad::new()],
            dn_a: [Biquad::new(), Biquad::new()],
            up_b: [Biquad::new(), Biquad::new()],
            dn_b: [Biquad::new(), Biquad::new()],
        }
    }

    pub fn prepare(&mut self, sr: f32) {
        let sr2 = sr * 2.0;
        let sr4 = sr * 4.0;
        let c = sr * 0.45;
        for f in &mut self.up_a {
            f.set(BiquadKind::LowPass, sr2, c, 0.707, 0.0);
        }
        for f in &mut self.dn_a {
            f.set(BiquadKind::LowPass, sr2, c, 0.707, 0.0);
        }
        for f in &mut self.up_b {
            f.set(BiquadKind::LowPass, sr4, c, 0.707, 0.0);
        }
        for f in &mut self.dn_b {
            f.set(BiquadKind::LowPass, sr4, c, 0.707, 0.0);
        }
    }

    pub fn reset(&mut self) {
        for f in self
            .up_a
            .iter_mut()
            .chain(self.dn_a.iter_mut())
            .chain(self.up_b.iter_mut())
            .chain(self.dn_b.iter_mut())
        {
            f.reset();
        }
    }

    /// Process one base-rate sample. `f` runs at 4x rate.
    #[inline]
    pub fn process<F: FnMut(f32) -> f32>(&mut self, x: f32, mut f: F) -> f32 {
        // stage 1 upsample: 1 -> 2
        let in2 = [x * 2.0, 0.0];
        let mut out2 = [0.0f32; 2];
        for i in 0..2 {
            let mut s = in2[i];
            for flt in &mut self.up_a {
                s = flt.process(s);
            }
            // stage 2 upsample: 1 -> 2 (total 4x)
            let in4 = [s * 2.0, 0.0];
            let mut out4 = [0.0f32; 2];
            for j in 0..2 {
                let mut t = in4[j];
                for flt in &mut self.up_b {
                    t = flt.process(t);
                }
                t = f(t);
                for flt in &mut self.dn_b {
                    t = flt.process(t);
                }
                out4[j] = t;
            }
            // decimate stage 2: take first sample (filtered)
            let mut d = out4[0];
            for flt in &mut self.dn_a {
                d = flt.process(d);
            }
            out2[i] = d;
        }
        out2[0]
    }
}

impl Default for Oversample4x {
    fn default() -> Self {
        Self::new()
    }
}
