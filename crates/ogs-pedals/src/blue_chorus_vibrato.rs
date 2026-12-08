use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::compander::{Compander, CompanderMode};
use ogs_dsp::delay_line::DelayLine;
use ogs_dsp::lfo::{Lfo, LfoShape};
use ogs_dsp::smoother::Smoother;
use ogs_dsp::util::{clamp, fast_tanh, DcBlock};

static CONTROLS: &[PedalControl] = &[
    PedalControl {
        id: "rate",
        label: "Rate",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 350,
        },
    },
    PedalControl {
        id: "depth",
        label: "Depth",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
    PedalControl {
        id: "level",
        label: "Level",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 700,
        },
    },
    PedalControl {
        id: "mode",
        label: "Vibrato",
        kind: ControlKind::Toggle { default: false },
    }, // false=chorus, true=vibrato
];

static META: PedalMeta = PedalMeta {
    id: "blue-chorus-vibrato",
    display_name_generic: "Blue Chorus/Vibrato",
    inspired_by: "Boss CE-1 Chorus Ensemble",
    brand_inspired: "Boss",
    category: PedalCategory::Modulation,
    controls: CONTROLS,
    short_description: "Lush analog-style chorus and pitch vibrato.",
};

pub struct BlueChorusVibrato {
    sr: f32,
    rate: f32,
    depth: f32,
    level: f32,
    vibrato: bool,
    delay: DelayLine,
    lfo: Lfo,
    pre_emph: Biquad,
    de_emph: Biquad,
    comp: Compander,
    exp: Compander,
    /// MN3002 BBD 2nd-order anti-aliasing and reconstruction filters (~3.6 kHz).
    anti_alias: Biquad,
    reconstruct: Biquad,
    dc: DcBlock,
    /// Modulation depth (0..1), smoothed per sample.
    depth_sm: Smoother,
    /// Wet level, smoothed per sample.
    level_sm: Smoother,
}

impl Default for BlueChorusVibrato {
    fn default() -> Self {
        let mut lfo = Lfo::new();
        lfo.shape = LfoShape::Sine;
        let mut pedal = Self {
            sr: 48000.0,
            rate: 0.35,
            depth: 0.5,
            level: 0.7,
            vibrato: false,
            delay: DelayLine::new(4800), // enough for ~100ms at 48k
            lfo,
            pre_emph: Biquad::new(),
            de_emph: Biquad::new(),
            comp: Compander::new(CompanderMode::Compress),
            exp: Compander::new(CompanderMode::Expand),
            anti_alias: Biquad::new(),
            reconstruct: Biquad::new(),
            dc: DcBlock::new(),
            depth_sm: Smoother::new(0.0),
            level_sm: Smoother::new(0.0),
        };
        pedal.snap_to_targets();
        pedal
    }
}

impl BlueChorusVibrato {
    /// LFO rate in Hz (exponential taper so slow chorus rates have fine control).
    fn rate_hz(rate: f32) -> f32 {
        0.15 * 35.0f32.powf(rate)
    }

    fn update_targets(&mut self) {
        self.depth_sm.set_target(self.depth);
        self.level_sm.set_target(self.level);
    }

    fn snap_to_targets(&mut self) {
        self.depth_sm.reset(self.depth);
        self.level_sm.reset(self.level);
    }
}

impl Pedal for BlueChorusVibrato {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.sr = sample_rate;
        let max = ((sample_rate * 0.05) as usize).max(256); // 50ms
        self.delay = DelayLine::new(max);
        self.lfo.prepare(sample_rate);
        self.lfo.set_freq(Self::rate_hz(self.rate));
        // BBD pre/de-emphasis and MN3002 2nd-order anti-alias / reconstruction LPFs
        self.pre_emph
            .set(BiquadKind::HighShelf, sample_rate, 1500.0, 0.707, 6.0);
        self.de_emph
            .set(BiquadKind::HighShelf, sample_rate, 1500.0, 0.707, -6.0);
        self.comp.prepare(sample_rate);
        self.exp.prepare(sample_rate);
        self.anti_alias
            .set(BiquadKind::LowPass, sample_rate, 3600.0, 0.707, 0.0);
        self.reconstruct
            .set(BiquadKind::LowPass, sample_rate, 3800.0, 0.707, 0.0);
        self.dc.set_sample_rate(sample_rate);
        self.depth_sm.set_time_ms(sample_rate, 10.0);
        self.level_sm.set_time_ms(sample_rate, 10.0);
        self.snap_to_targets();
    }
    fn reset(&mut self) {
        self.delay.reset();
        self.lfo.reset();
        self.pre_emph.reset();
        self.de_emph.reset();
        self.comp.reset();
        self.exp.reset();
        self.anti_alias.reset();
        self.reconstruct.reset();
        self.dc.reset();
        self.snap_to_targets();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        self.update_targets();
        let sr = self.sr;
        // CE-1 chorus delay ~6.5 ms base, vibrato deeper.
        //
        // Limitation: toggling chorus/vibrato switches `base_ms` and the depth
        // scale instantly; only `depth` and `level` are smoothed. A mode change
        // can therefore click, and smoothing the mode transition is left for a
        // later change.
        let base_ms = if self.vibrato { 6.0 } else { 6.8 };
        let depth_scale_ms = if self.vibrato { 4.2 } else { 2.8 };
        let base = base_ms * 0.001 * sr;
        let depth_scale = depth_scale_ms * 0.001 * sr;
        self.lfo.set_freq(Self::rate_hz(self.rate));
        for s in buffer.iter_mut() {
            // Classic CE-1 analog preamp subtle warmth.
            let inp = fast_tanh(*s * 1.1) / 1.1;
            let depth = depth_scale * self.depth_sm.next();
            let level = self.level_sm.next();
            // Compander + MN3002 BBD soft saturation + anti-alias filter.
            let mut x = self.comp.process(inp);
            x = self.pre_emph.process(x);
            x = self.anti_alias.process(x);
            x = fast_tanh(x * 1.2) / 1.2;
            self.delay.push(x);

            let lfo = self.lfo.tick();
            let d = (base + lfo * depth).max(1.0);
            let wet = self.delay.read_linear(d);
            let mut wet = self.reconstruct.process(wet);
            wet = self.de_emph.process(wet);
            wet = self.exp.process(wet);
            wet = self.dc.process(wet);

            let out = if self.vibrato {
                wet * level
            } else {
                // chorus: dry + modulated (unity perceived level at default mix)
                inp * 0.85 + wet * (0.85 * level)
            };
            *s = clamp(out, -1.5, 1.5);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        match id {
            "rate" => {
                self.rate = v;
                self.lfo.set_freq(Self::rate_hz(v));
            }
            "depth" => self.depth = v,
            "level" => self.level = v,
            "mode" => self.vibrato = v >= 0.5,
            _ => {}
        }
        self.update_targets();
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "rate" => self.rate,
            "depth" => self.depth,
            "level" => self.level,
            "mode" if self.vibrato => 1.0,
            "mode" => 0.0,
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const FREQ: f32 = 330.0;
    const AMP: f32 = 0.3;

    fn tone(len: usize, phase: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = (phase + i) as f32 / SR;
                AMP * (2.0 * std::f32::consts::PI * FREQ * t).sin()
            })
            .collect()
    }

    fn max_step(block: &[f32]) -> f32 {
        block
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max)
    }

    #[test]
    fn depth_and_level_changes_glide_instead_of_stepping() {
        let mut chorus = BlueChorusVibrato::default();
        chorus.prepare(SR, 256);
        chorus.set_param("depth", 0.3);
        chorus.set_param("level", 0.7);

        let mut phase = 0usize;
        let mut before = Vec::new();
        for _ in 0..20 {
            before = tone(256, phase);
            chorus.process(&mut before);
            phase += 256;
        }
        let last_before = *before.last().expect("non-empty block");
        let before_step = max_step(&before);

        chorus.set_param("depth", 0.8);
        chorus.set_param("level", 1.0);
        let mut after = tone(256, phase);
        chorus.process(&mut after);
        phase += 256;

        let mut settled = Vec::new();
        for _ in 0..40 {
            settled = tone(256, phase);
            chorus.process(&mut settled);
            phase += 256;
        }
        assert!(chorus.depth_sm.is_settled(), "depth never settled");
        assert!(chorus.level_sm.is_settled(), "level never settled");
        assert!((chorus.depth_sm.current() - 0.8).abs() < 1e-6);
        assert!((chorus.level_sm.current() - 1.0).abs() < 1e-6);
        let steady_step = max_step(&settled);
        let bound = 1.5 * before_step.max(steady_step) + 1e-3;

        assert!(after.iter().all(|v| v.is_finite()));
        assert!(
            (after[0] - last_before).abs() <= bound,
            "discontinuity at the block edge: {last_before} -> {} (bound {bound})",
            after[0]
        );
        let glide_step = max_step(&after);
        assert!(
            glide_step <= bound,
            "output jumped by {glide_step} (bound {bound})"
        );
    }

    #[test]
    fn extreme_and_non_finite_spikes_do_not_poison_state() {
        let mut chorus = BlueChorusVibrato::default();
        chorus.prepare(SR, 256);
        let mut spike = vec![0.0; 64];
        spike[0] = 1.0e8;
        spike[1] = -1.0e8;
        spike[2] = f32::INFINITY;
        spike[3] = f32::NEG_INFINITY;
        spike[4] = f32::NAN;
        chorus.process(&mut spike);
        assert!(spike.iter().all(|v| v.is_finite()));

        let mut follow = tone(256, 0);
        chorus.process(&mut follow);
        assert!(follow.iter().all(|v| v.is_finite()));
        assert!(follow.iter().any(|v| v.abs() > 1e-3));
    }
}
