use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::oversample::Oversample4x;
use ogs_dsp::smoother::Smoother;
use ogs_dsp::util::{clamp, DcBlock, OnePoleHp, OnePoleLp};
use ogs_dsp::waveshaper::asymmetric_diode_clip;

static CONTROLS: &[PedalControl] = &[
    PedalControl {
        id: "drive",
        label: "Drive",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 400,
        },
    },
    PedalControl {
        id: "tone",
        label: "Tone",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 550,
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
    id: "green-overdrive",
    display_name_generic: "Green Overdrive",
    inspired_by: "Ibanez TS-808 / TS-9 Tube Screamer",
    brand_inspired: "Ibanez",
    category: PedalCategory::Overdrive,
    controls: CONTROLS,
    short_description: "Mid-hump overdrive with smooth asymmetric clipping.",
};

pub struct GreenOverdrive {
    sr: f32,
    drive: f32,
    tone: f32,
    level: f32,
    // input buffer / HP (TS has ~720Hz HP in clipping stage)
    in_hp: OnePoleHp,
    pre_mid: Biquad,
    // tone section
    tone_lp: Biquad,
    tone_bright: Biquad,
    post_lp: OnePoleLp,
    os: Oversample4x,
    dc: DcBlock,
    /// Clipping-stage gain, smoothed per sample.
    drive_sm: Smoother,
    /// Output level, smoothed per sample.
    level_sm: Smoother,
}

impl Default for GreenOverdrive {
    fn default() -> Self {
        let mut pedal = Self {
            sr: 48000.0,
            drive: 0.4,
            tone: 0.55,
            level: 0.5,
            in_hp: OnePoleHp::new(),
            pre_mid: Biquad::new(),
            tone_lp: Biquad::new(),
            tone_bright: Biquad::new(),
            post_lp: OnePoleLp::new(),
            os: Oversample4x::new(),
            dc: DcBlock::new(),
            drive_sm: Smoother::new(0.0),
            level_sm: Smoother::new(0.0),
        };
        pedal.snap_to_targets();
        pedal
    }
}

impl GreenOverdrive {
    /// Gain into the clipping stage for the current drive knob (exponential audio taper).
    fn drive_gain(&self) -> f32 {
        1.8 * 32.0f32.powf(self.drive)
    }

    /// Output gain for the current level knob (audio taper, unity around 50%).
    fn output_gain(&self) -> f32 {
        self.level * self.level * 1.6 + self.level * 0.4
    }

    fn update_targets(&mut self) {
        self.drive_sm.set_target(self.drive_gain());
        self.level_sm.set_target(self.output_gain());
    }

    fn snap_to_targets(&mut self) {
        let drive = self.drive_gain();
        self.drive_sm.reset(drive);
        let level = self.output_gain();
        self.level_sm.reset(level);
    }

    fn update(&mut self) {
        let sr = self.sr;
        // Gentle sub-bass cleanup that preserves all guitar string fundamentals.
        self.in_hp.set_cutoff(sr, 45.0);
        // Classic TS midrange focus around ~720 Hz without wiping out low strings.
        self.pre_mid.set(BiquadKind::Peak, sr, 750.0, 0.75, 4.5);
        // Logarithmic tone sweep: warm (~450 Hz) to bright (~5.8 kHz).
        let tone_hz = 450.0 * (5800.0f32 / 450.0).powf(self.tone);
        self.tone_lp
            .set(BiquadKind::LowPass, sr, tone_hz, 0.707, 0.0);
        self.tone_bright.set(
            BiquadKind::HighShelf,
            sr,
            1800.0,
            0.707,
            -4.0 + self.tone * 8.0,
        );
        self.post_lp.set_cutoff(sr, 10000.0);
    }
}

impl Pedal for GreenOverdrive {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.sr = sample_rate;
        self.os.prepare(sample_rate);
        self.dc.set_sample_rate(sample_rate);
        self.drive_sm.set_time_ms(sample_rate, 10.0);
        self.level_sm.set_time_ms(sample_rate, 10.0);
        self.update();
        self.snap_to_targets();
    }
    fn reset(&mut self) {
        self.in_hp.reset();
        self.pre_mid.reset();
        self.tone_lp.reset();
        self.tone_bright.reset();
        self.post_lp.reset();
        self.os.reset();
        self.dc.reset();
        self.snap_to_targets();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        // Drive and level are smoothed per sample; tone filters follow the knob per block.
        self.update_targets();
        for s in buffer.iter_mut() {
            let drive_gain = self.drive_sm.next();
            let level = self.level_sm.next();
            let mut x = self.in_hp.process(*s);
            x = self.pre_mid.process(x);
            // Non-inverting op-amp clipping stage: asymmetric diode clip plus
            // subtle clean-signal bleed (keeps attack and note definition).
            x = self
                .os
                .process(x, |v| asymmetric_diode_clip(v, drive_gain) + v * 0.25);
            // Tone control (post clipping).
            x = self.tone_lp.process(x);
            x = self.tone_bright.process(x);
            x = self.post_lp.process(x);
            x = self.dc.process(x);
            *s = clamp(x * level, -1.5, 1.5);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        // "dist" is accepted as a legacy alias for presets created before the
        // green/amber role swap.
        match id {
            "drive" | "dist" => self.drive = v,
            "tone" => self.tone = v,
            "level" => self.level = v,
            _ => {}
        }
        self.update_targets();
        // Only the tone filter responds to `tone` here; drive and level glide
        // from the audio thread.
        self.update();
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "drive" | "dist" => self.drive,
            "tone" => self.tone,
            "level" => self.level,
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
    fn drive_and_level_changes_glide_instead_of_stepping() {
        let mut od = GreenOverdrive::default();
        od.prepare(SR, 256);
        od.set_param("drive", 0.3);
        od.set_param("level", 0.5);

        let mut phase = 0usize;
        let mut before = Vec::new();
        for _ in 0..20 {
            before = tone(256, phase);
            od.process(&mut before);
            phase += 256;
        }
        let last_before = *before.last().expect("non-empty block");
        let before_step = max_step(&before);

        od.set_param("drive", 0.9);
        od.set_param("level", 0.6);
        let mut after = tone(256, phase);
        od.process(&mut after);
        phase += 256;

        // Let the glide finish, then measure the steady slope at the new
        // settings: the glide must not exceed the smooth waveform's own slope by
        // more than half.
        let mut settled = Vec::new();
        for _ in 0..40 {
            settled = tone(256, phase);
            od.process(&mut settled);
            phase += 256;
        }
        assert!(od.drive_sm.is_settled(), "drive never settled");
        assert!(od.level_sm.is_settled(), "level never settled");
        assert!((od.drive_sm.current() - od.drive_gain()).abs() < 1e-3);
        assert!((od.level_sm.current() - od.output_gain()).abs() < 1e-6);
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
