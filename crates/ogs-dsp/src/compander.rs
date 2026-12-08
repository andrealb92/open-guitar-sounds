use crate::util::{clamp, db_to_gain};

/// Simple compander (compressor/expander) approximation for BBD paths.
/// RT-safe.
#[derive(Debug, Clone)]
pub struct Compander {
    env: f32,
    attack: f32,
    release: f32,
    sr: f32,
    mode: CompanderMode,
}

#[derive(Debug, Clone, Copy)]
pub enum CompanderMode {
    Compress,
    Expand,
}

impl Compander {
    pub fn new(mode: CompanderMode) -> Self {
        Self {
            env: 0.0,
            attack: 0.01,
            release: 0.1,
            sr: 48000.0,
            mode,
        }
    }
    pub fn prepare(&mut self, sr: f32) {
        self.sr = sr;
        self.set_times(0.005, 0.08);
    }
    pub fn set_times(&mut self, attack_s: f32, release_s: f32) {
        self.attack = (-1.0 / (attack_s * self.sr)).exp();
        self.release = (-1.0 / (release_s * self.sr)).exp();
    }
    pub fn reset(&mut self) {
        self.env = 0.0;
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // A NaN/inf sample would poison `env` forever, so it is dropped. This keeps
        // the detector finite and the pedal silent for invalid input.
        if !x.is_finite() {
            return 0.0;
        }
        // Defensive: recover from any previously poisoned state.
        if !self.env.is_finite() {
            self.env = 0.0;
        }
        let level = x.abs();
        let coeff = if level > self.env {
            self.attack
        } else {
            self.release
        };
        self.env = coeff * self.env + (1.0 - coeff) * level;
        let env_db = 20.0 * (self.env + 1e-6).log10();
        let gain_db = match self.mode {
            // 2:1 compressor above -20 dB: reduces gain when loud.
            CompanderMode::Compress => -0.5 * (env_db + 20.0).max(0.0),
            // 1:2 expander above -20 dB: exact inverse of the 2:1 compressor so
            // a Compress -> Expand pair tracks at unity gain.
            CompanderMode::Expand => (env_db + 20.0).max(0.0),
        };
        // Keep the applied gain in a sane range before converting back to linear.
        let gain_db = clamp(gain_db, -60.0, 12.0);
        let g = clamp(db_to_gain(gain_db), 0.05, 8.0);
        let y = x * g;
        if y.is_finite() {
            y
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [CompanderMode; 2] = [CompanderMode::Compress, CompanderMode::Expand];

    #[test]
    fn silence_stays_silent() {
        for mode in MODES {
            let mut comp = Compander::new(mode);
            comp.prepare(48000.0);
            for _ in 0..4800 {
                let y = comp.process(0.0);
                assert!(y.is_finite());
                assert_eq!(y, 0.0);
            }
            assert!(comp.env.is_finite());
            assert_eq!(comp.env, 0.0);
        }
    }

    #[test]
    fn non_finite_input_does_not_poison_state() {
        for mode in MODES {
            let mut comp = Compander::new(mode);
            comp.prepare(48000.0);
            for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let y = comp.process(bad);
                assert!(y.is_finite(), "non-finite output for {bad}");
            }
            assert!(comp.env.is_finite());
            // Normal audio still works after the invalid samples.
            let mut out = 0.0;
            for _ in 0..480 {
                out = comp.process(0.25);
                assert!(out.is_finite());
            }
            assert!(out.abs() > 0.0);
        }
    }

    #[test]
    fn loud_signal_stays_finite_and_bounded() {
        for mode in MODES {
            let mut comp = Compander::new(mode);
            comp.prepare(48000.0);
            let mut peak = 0.0f32;
            for i in 0..48000 {
                let x = if i % 2 == 0 { 1.0 } else { -1.0 };
                let y = comp.process(x);
                assert!(y.is_finite());
                peak = peak.max(y.abs());
            }
            assert!(peak > 0.0);
            // Gain is clamped to 8.0, so |x| <= 1 cannot exceed it.
            assert!(peak <= 8.0, "peak {peak} exceeded bound");
        }
    }

    #[test]
    fn extreme_finite_input_stays_finite() {
        for mode in MODES {
            let mut comp = Compander::new(mode);
            comp.prepare(48000.0);
            for x in [f32::MAX, f32::MIN, 1e30] {
                let y = comp.process(x);
                assert!(y.is_finite(), "output for {x} was {y}");
            }
        }
    }

    #[test]
    fn compress_then_expand_tracks_unity_gain() {
        let sr = 48_000.0;
        let mut comp = Compander::new(CompanderMode::Compress);
        let mut exp = Compander::new(CompanderMode::Expand);
        comp.prepare(sr);
        exp.prepare(sr);

        let amp = 0.316f32; // -10 dBFS, well above the -20 dB threshold
        let mut out_sq = 0.0f64;
        let mut in_sq = 0.0f64;
        let total = 48_000;
        let settle = 24_000;
        for i in 0..total {
            let x = amp * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sr).sin();
            let y = exp.process(comp.process(x));
            if i >= settle {
                in_sq += (x as f64) * (x as f64);
                out_sq += (y as f64) * (y as f64);
            }
        }
        let ratio = (out_sq / in_sq).sqrt() as f32;
        assert!(
            (ratio - 1.0).abs() < 0.1,
            "Compress->Expand ratio should be ~1.0, got {ratio}"
        );
    }
}
