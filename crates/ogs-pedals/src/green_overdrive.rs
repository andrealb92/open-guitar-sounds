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
    // Input coupling HPF (~35 Hz) and gentle mid focus.
    in_hp: OnePoleHp,
    pre_mid: Biquad,
    // Authentic TS non-inverting clipping stage filters (run at 4x oversampled rate):
    // 720 Hz HPF in the feedback gain branch (4.7k + 47nF) and 4.5 kHz feedback cap (51pF).
    clip_hp: OnePoleHp,
    fb_lp: OnePoleLp,
    // Active TS post-clipping tone section.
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
            clip_hp: OnePoleHp::new(),
            fb_lp: OnePoleLp::new(),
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
        2.2 * 35.0f32.powf(self.drive)
    }

    /// Output gain for the current level knob (audio taper, unity around 50%).
    fn output_gain(&self) -> f32 {
        self.level * self.level * 1.5 + self.level * 0.42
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

    fn update_tone(&mut self) {
        let sr = self.sr;
        let tone_hz = 500.0 * (4800.0f32 / 500.0).powf(self.tone);
        self.tone_lp
            .set(BiquadKind::LowPass, sr, tone_hz, 0.707, 0.0);
        self.tone_bright.set(
            BiquadKind::HighShelf,
            sr,
            1600.0,
            0.707,
            -3.5 + self.tone * 7.5,
        );
    }

    fn update(&mut self) {
        let sr = self.sr;
        // Input coupling HPF (~35 Hz) preserves full guitar bass.
        self.in_hp.set_cutoff(sr, 35.0);
        // Classic TS midrange focus around ~720 Hz.
        self.pre_mid.set(BiquadKind::Peak, sr, 720.0, 0.85, 2.5);
        // 4x oversampled feedback-stage filters: 720 Hz (4.7k + 47nF) & 4.5 kHz (51pF).
        self.clip_hp.set_cutoff(sr * 4.0, 720.0);
        self.fb_lp.set_cutoff(sr * 4.0, 4500.0);
        self.update_tone();
        self.post_lp.set_cutoff(sr, 7500.0);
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
        self.clip_hp.reset();
        self.fb_lp.reset();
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
            // Authentic TS-808/TS9 non-inverting op-amp clipping stage:
            // clean input summed in parallel with the 720 Hz HPF diode-clipped branch.
            let clip_hp = &mut self.clip_hp;
            let fb_lp = &mut self.fb_lp;
            x = self.os.process(x, |v| {
                let hp = clip_hp.process(v);
                let clipped = asymmetric_diode_clip(hp, drive_gain);
                let smoothed = fb_lp.process(clipped);
                v * 0.6 + smoothed
            });
            // Active TS tone control (post clipping).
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
            "tone" => {
                self.tone = v;
                self.update_tone();
            }
            "level" => self.level = v,
            _ => {}
        }
        self.update_targets();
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
