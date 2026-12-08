use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::delay_line::DelayLine;
use ogs_dsp::smoother::Smoother;
use ogs_dsp::util::{clamp, DcBlock};

static CONTROLS: &[PedalControl] = &[
    PedalControl {
        id: "time",
        label: "D.Time",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 350,
        },
    },
    PedalControl {
        id: "feedback",
        label: "F.Back",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 350,
        },
    },
    PedalControl {
        id: "level",
        label: "E.Level",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 400,
        },
    },
    PedalControl {
        id: "hold",
        label: "Hold",
        kind: ControlKind::Toggle { default: false },
    },
];

static META: PedalMeta = PedalMeta {
    id: "digital-delay-3",
    display_name_generic: "Digital Delay 3",
    inspired_by: "Boss DD-3 Digital Delay",
    brand_inspired: "Boss",
    category: PedalCategory::Delay,
    controls: CONTROLS,
    short_description: "Clean digital delay with hold and clear repeats.",
};

/// Time constant of the delay time glide.
const TIME_SMOOTHING_MS: f32 = 20.0;
/// Maximum delay-time movement per sample, in samples. Bounds the read pointer
/// speed when a knob jump asks for a large change, so the glide sweeps the
/// delay instead of jumping to an unrelated point in the buffer.
const TIME_MAX_STEP_SAMPLES: f32 = 0.5;

pub struct DigitalDelay3 {
    sr: f32,
    time: f32,
    feedback: f32,
    level: f32,
    hold: bool,
    delay: DelayLine,
    /// Vintage DD-3 2nd-order PCM anti-aliasing lowpass (~8.5 kHz).
    lp: Biquad,
    hp: Biquad,
    dc: DcBlock,
    /// Delay time in samples, smoothed per sample.
    time_sm: Smoother,
    /// Effective feedback (the hold toggle wins over the knob), smoothed.
    fb_sm: Smoother,
    /// Wet level, smoothed.
    level_sm: Smoother,
}

impl Default for DigitalDelay3 {
    fn default() -> Self {
        let mut pedal = Self {
            sr: 48000.0,
            time: 0.35,
            feedback: 0.35,
            level: 0.4,
            hold: false,
            delay: DelayLine::new(96000), // 2s at 48k
            lp: Biquad::new(),
            hp: Biquad::new(),
            dc: DcBlock::new(),
            time_sm: Smoother::new(0.0),
            fb_sm: Smoother::new(0.0),
            level_sm: Smoother::new(0.0),
        };
        pedal.snap_to_targets();
        pedal
    }
}

/// Delay time in milliseconds for a time knob value (12.5 ms .. 800 ms).
pub fn delay_time_ms(time_knob: f32) -> f32 {
    12.5 + time_knob * (800.0 - 12.5)
}

/// Feedback actually fed back: hold overrides the knob.
pub fn effective_feedback(feedback_knob: f32, hold: bool) -> f32 {
    if hold {
        0.98
    } else {
        clamp(feedback_knob * 0.95, 0.0, 0.95)
    }
}

impl DigitalDelay3 {
    /// Delay time in samples for the current knob value and sample rate.
    fn time_samples(&self) -> f32 {
        (delay_time_ms(self.time) * 0.001 * self.sr).max(1.0)
    }

    /// Feedback actually fed back: hold overrides the knob.
    fn feedback_target(&self) -> f32 {
        effective_feedback(self.feedback, self.hold)
    }

    fn update_targets(&mut self) {
        self.time_sm.set_target(self.time_samples());
        self.fb_sm.set_target(self.feedback_target());
        self.level_sm.set_target(self.level);
    }

    fn snap_to_targets(&mut self) {
        let time = self.time_samples();
        self.time_sm.reset(time);
        let fb = self.feedback_target();
        self.fb_sm.reset(fb);
        self.level_sm.reset(self.level);
    }

    fn configure_smoothers(&mut self) {
        self.time_sm.set_time_ms(self.sr, TIME_SMOOTHING_MS);
        self.time_sm.set_max_step_per_sample(TIME_MAX_STEP_SAMPLES);
        // The feedback and wet level have no sample-scale jump limit.
        self.fb_sm.set_max_step_per_sample(f32::INFINITY);
        self.fb_sm.set_time_ms(self.sr, 10.0);
        self.level_sm.set_max_step_per_sample(f32::INFINITY);
        self.level_sm.set_time_ms(self.sr, 10.0);
    }
}

impl Pedal for DigitalDelay3 {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.sr = sample_rate;
        let max = ((sample_rate * 1.0) as usize).max(1024); // up to 1s (DD-3 goes to 800ms)
        self.delay = DelayLine::new(max);
        self.lp
            .set(BiquadKind::LowPass, sample_rate, 8500.0, 0.707, 0.0);
        self.hp
            .set(BiquadKind::HighPass, sample_rate, 35.0, 0.707, 0.0);
        self.dc.set_sample_rate(sample_rate);
        self.configure_smoothers();
        self.snap_to_targets();
    }
    fn reset(&mut self) {
        self.delay.reset();
        self.lp.reset();
        self.hp.reset();
        self.dc.reset();
        self.snap_to_targets();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        // Knob changes only move the targets: the audio path reads the smoothed
        // values one sample at a time.
        self.update_targets();
        for s in buffer.iter_mut() {
            let inp = *s;
            let d = self.time_sm.next().max(1.0);
            let fb = self.fb_sm.next();
            let mix = self.level_sm.next();
            let delayed = self.delay.read_linear(d);
            let mut fb_sig = self.lp.process(delayed);
            fb_sig = self.hp.process(fb_sig);
            // In hold mode, DD-3 mutes new input into delay and loops; we'll approximate.
            let write = if self.hold {
                fb_sig * fb
            } else {
                inp + fb_sig * fb
            };
            self.delay.push(clamp(write, -1.5, 1.5));
            let out = inp + delayed * mix;
            *s = clamp(self.dc.process(out), -1.5, 1.5);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        match id {
            "time" => self.time = v,
            "feedback" => self.feedback = v,
            "level" => self.level = v,
            "hold" => self.hold = v >= 0.5,
            _ => {}
        }
        self.update_targets();
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "time" => self.time,
            "feedback" => self.feedback,
            "level" => self.level,
            "hold" if self.hold => 1.0,
            "hold" => 0.0,
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const FREQ: f32 = 440.0;
    const AMP: f32 = 0.5;
    const LEVEL_BEFORE: f32 = 0.5;
    const LEVEL_AFTER: f32 = 1.0;

    /// 440 Hz sine of amplitude `AMP`, starting at `start` samples.
    fn sine_block(len: usize, start: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = (start + i) as f32 / SR;
                AMP * (2.0 * std::f32::consts::PI * FREQ * t).sin()
            })
            .collect()
    }

    #[test]
    fn time_and_level_changes_glide_without_clicks() {
        let mut delay = DigitalDelay3::default();
        delay.prepare(SR, 256);
        delay.set_param("time", 0.2);
        delay.set_param("level", LEVEL_BEFORE);
        delay.set_param("feedback", 0.0);

        // Fill the delay line and settle on the initial settings.
        let mut pos = 0usize;
        for _ in 0..40 {
            let mut block = sine_block(256, pos);
            delay.process(&mut block);
            pos += block.len();
        }
        let mut before = sine_block(256, pos);
        delay.process(&mut before);
        pos += before.len();
        let last_before = *before.last().expect("non-empty block");

        // A large time jump (0.2 -> 0.8) plus a level jump (0.5 -> 1.0).
        delay.set_param("time", 0.8);
        delay.set_param("level", LEVEL_AFTER);
        let mut after = sine_block(256, pos);
        delay.process(&mut after);

        // Continuity bound derived from the tone and the glide limits: the dry
        // path adds one input slope, the wet path reads at up to
        // 1 + TIME_MAX_STEP_SAMPLES samples per sample, and the wet level moves
        // by at most one one-pole step per sample.
        let input_step = AMP * 2.0 * std::f32::consts::PI * FREQ / SR;
        let level_coeff = 1.0 - (-1.0f32 / (0.010 * SR)).exp();
        let level_step = level_coeff * (LEVEL_AFTER - LEVEL_BEFORE);
        let read_speed = 1.0 + TIME_MAX_STEP_SAMPLES;
        // Across the block edge the read pointer may only have moved by the
        // first (rate limited) step.
        let edge_bound =
            input_step * (1.0 + LEVEL_BEFORE * TIME_MAX_STEP_SAMPLES) + level_step * AMP + 1e-3;
        let block_bound = input_step * (1.0 + LEVEL_AFTER * read_speed) + level_step * AMP + 1e-3;

        assert!(after.iter().all(|v| v.is_finite()));
        // The first sample continues the previous block instead of jumping to a
        // different point of the delay line.
        assert!(
            (after[0] - last_before).abs() <= edge_bound,
            "discontinuity at the block edge: {last_before} -> {} (bound {edge_bound})",
            after[0]
        );
        // The time glide is rate limited and the level glide is smooth, so no
        // pair of consecutive samples may jump.
        let max_step = after
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_step <= block_bound,
            "output jumped by {max_step} (bound {block_bound})"
        );
    }

    #[test]
    fn reset_snaps_to_the_current_settings() {
        let mut delay = DigitalDelay3::default();
        delay.prepare(SR, 64);
        // Move the target without letting the glide finish.
        delay.set_param("level", 0.8);
        assert!(!delay.level_sm.is_settled());
        // reset jumps straight to the target.
        delay.reset();
        let mut block = vec![0.0f32; 64];
        delay.process(&mut block);
        assert!(block.iter().all(|v| v.is_finite()));
        assert!(delay.level_sm.is_settled());
        assert!((delay.level_sm.current() - 0.8).abs() < 1e-6);
    }
}
