use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::oversample::Oversample4x;
use ogs_dsp::smoother::Smoother;
use ogs_dsp::util::{clamp, fast_tanh, DcBlock, OnePoleLp};
use ogs_dsp::waveshaper::diode_pair_clip;

static CONTROLS: &[PedalControl] = &[
    PedalControl {
        id: "dist",
        label: "Dist",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
    PedalControl {
        id: "tone",
        label: "Tone",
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
            default: 500,
        },
    },
];

static META: PedalMeta = PedalMeta {
    id: "amber-distortion",
    display_name_generic: "Amber Distortion",
    inspired_by: "Boss DS-1 Distortion",
    brand_inspired: "Boss",
    category: PedalCategory::Distortion,
    controls: CONTROLS,
    short_description: "Classic hard-clipping distortion with biting edge.",
};

pub struct AmberDistortion {
    sr: f32,
    level: f32,
    tone: f32,
    dist: f32,
    pre_hp: Biquad,
    pre_lp: Biquad,
    gain_stage: Biquad,
    /// Models the 0.01uF smoothing capacitor across the DS-1 clipping diodes (at 4x rate).
    diode_lp: OnePoleLp,
    post_tone_lp: Biquad,
    post_tone_hp: Biquad,
    os: Oversample4x,
    dc: DcBlock,
    /// Distortion amount (0..1), smoothed per sample.
    dist_sm: Smoother,
    /// Output level, smoothed per sample.
    level_sm: Smoother,
}

impl Default for AmberDistortion {
    fn default() -> Self {
        let mut pedal = Self {
            sr: 48000.0,
            level: 0.5,
            tone: 0.5,
            dist: 0.5,
            pre_hp: Biquad::new(),
            pre_lp: Biquad::new(),
            gain_stage: Biquad::new(),
            diode_lp: OnePoleLp::new(),
            post_tone_lp: Biquad::new(),
            post_tone_hp: Biquad::new(),
            os: Oversample4x::new(),
            dc: DcBlock::new(),
            dist_sm: Smoother::new(0.0),
            level_sm: Smoother::new(0.0),
        };
        pedal.snap_to_targets();
        pedal
    }
}

impl AmberDistortion {
    /// Output gain for the current level knob (audio taper, unity around 50%).
    fn output_gain(&self) -> f32 {
        self.level * self.level * 2.4 + self.level * 0.55
    }

    fn update_targets(&mut self) {
        self.dist_sm.set_target(self.dist);
        self.level_sm.set_target(self.output_gain());
    }

    fn snap_to_targets(&mut self) {
        self.dist_sm.reset(self.dist);
        let level = self.output_gain();
        self.level_sm.reset(level);
    }

    fn update_filters(&mut self) {
        let sr = self.sr;
        // DS-1 transistor booster + op-amp input shaping: 72 Hz HPF tightens
        // sub-bass before hard clipping, 1.2 kHz peak gives crisp DS-1 attack.
        self.pre_hp.set(BiquadKind::HighPass, sr, 72.0, 0.707, 0.0);
        self.pre_lp.set(BiquadKind::LowPass, sr, 7000.0, 0.707, 0.0);
        self.gain_stage.set(BiquadKind::Peak, sr, 1200.0, 0.8, 3.5);
        // 0.01uF smoothing cap across the antiparallel silicon diodes (~5.5 kHz).
        self.diode_lp.set_cutoff(sr * 4.0, 5500.0);
        // Authentic Boss DS-1 passive tilt tone network:
        // R17=6.8k, C12=0.1uF (~234 Hz LPF) vs R16=6.8k, C11=0.022uF (~1060 Hz HPF).
        // Crossfading at noon naturally produces the iconic DS-1 ~500 Hz mid scoop.
        self.post_tone_lp
            .set(BiquadKind::LowPass, sr, 234.0, 0.707, 0.0);
        self.post_tone_hp
            .set(BiquadKind::HighPass, sr, 1060.0, 0.707, 0.0);
    }
}

impl Pedal for AmberDistortion {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.sr = sample_rate;
        self.os.prepare(sample_rate);
        self.dc.set_sample_rate(sample_rate);
        self.dist_sm.set_time_ms(sample_rate, 10.0);
        self.level_sm.set_time_ms(sample_rate, 10.0);
        self.update_filters();
        self.snap_to_targets();
    }
    fn reset(&mut self) {
        self.pre_hp.reset();
        self.pre_lp.reset();
        self.gain_stage.reset();
        self.diode_lp.reset();
        self.post_tone_lp.reset();
        self.post_tone_hp.reset();
        self.os.reset();
        self.dc.reset();
        self.snap_to_targets();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        // Distortion amount and output level glide per sample.
        self.update_targets();
        let tone = self.tone;
        for s in buffer.iter_mut() {
            let dist = self.dist_sm.next();
            let level = self.level_sm.next();
            let drive = 3.5 * 45.0f32.powf(dist);
            let pre_push = 1.0 + dist * 2.8;
            let mut x = self.pre_hp.process(*s);
            x = self.pre_lp.process(x);
            x = self.gain_stage.process(x);
            // Run op-amp push, hard silicon diode pair, and 0.01uF smoothing
            // cap at 4x oversampling to prevent aliasing.
            let diode_lp = &mut self.diode_lp;
            x = self.os.process(x, |v| {
                let pushed = fast_tanh(v * pre_push);
                diode_lp.process(diode_pair_clip(pushed, drive))
            });
            // Authentic DS-1 passive bass/treble tilt crossfade.
            let lo = self.post_tone_lp.process(x);
            let hi = self.post_tone_hp.process(x);
            x = (lo * (1.0 - tone) + hi * tone) * 1.65;
            x = self.dc.process(x);
            *s = clamp(x * level, -1.5, 1.5);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        // "drive" is accepted as a legacy alias for presets created before the
        // green/amber role swap.
        match id {
            "level" => self.level = v,
            "tone" => self.tone = v,
            "dist" | "drive" => self.dist = v,
            _ => {}
        }
        self.update_targets();
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "level" => self.level,
            "tone" => self.tone,
            "dist" | "drive" => self.dist,
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const FREQ: f32 = 220.0;
    const AMP: f32 = 0.2;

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
    fn dist_and_level_changes_glide_instead_of_stepping() {
        let mut ds = AmberDistortion::default();
        ds.prepare(SR, 256);
        ds.set_param("dist", 0.4);
        ds.set_param("level", 0.5);

        let mut phase = 0usize;
        let mut before = Vec::new();
        for _ in 0..20 {
            before = tone(256, phase);
            ds.process(&mut before);
            phase += 256;
        }
        let last_before = *before.last().expect("non-empty block");
        let before_step = max_step(&before);

        ds.set_param("dist", 0.9);
        ds.set_param("level", 0.7);
        let mut after = tone(256, phase);
        ds.process(&mut after);
        phase += 256;

        let mut settled = Vec::new();
        for _ in 0..40 {
            settled = tone(256, phase);
            ds.process(&mut settled);
            phase += 256;
        }
        assert!(ds.dist_sm.is_settled(), "dist never settled");
        assert!(ds.level_sm.is_settled(), "level never settled");
        assert!((ds.dist_sm.current() - 0.9).abs() < 1e-6);
        assert!((ds.level_sm.current() - ds.output_gain()).abs() < 1e-6);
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
}
