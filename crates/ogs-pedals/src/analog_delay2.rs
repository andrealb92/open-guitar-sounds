use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::compander::{Compander, CompanderMode};
use ogs_dsp::delay_line::DelayLine;
use ogs_dsp::lfo::{Lfo, LfoShape};
use ogs_dsp::smoother::Smoother;
use ogs_dsp::util::{clamp, fast_tanh, DcBlock};

static CONTROLS: &[PedalControl] = &[
    PedalControl {
        id: "repeat_rate",
        label: "Repeat Rate",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 350,
        },
    },
    PedalControl {
        id: "echo",
        label: "Echo",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 350,
        },
    },
    PedalControl {
        id: "intensity",
        label: "Intensity",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 400,
        },
    },
];

static META: PedalMeta = PedalMeta {
    id: "analog-delay-2",
    display_name_generic: "Analog Delay 2",
    inspired_by: "Boss DM-2 Delay",
    brand_inspired: "Boss",
    category: PedalCategory::Delay,
    controls: CONTROLS,
    short_description: "Warm BBD-style analog delay with dark repeats.",
};

/// Time constant of the delay time glide.
const TIME_SMOOTHING_MS: f32 = 20.0;
/// Maximum delay-time movement per sample, in samples; see `DigitalDelay3`.
const TIME_MAX_STEP_SAMPLES: f32 = 0.5;

pub struct AnalogDelay2 {
    sr: f32,
    repeat_rate: f32,
    echo: f32,
    intensity: f32,
    delay: DelayLine,
    comp: Compander,
    exp: Compander,
    /// MN3005 BBD 2nd-order anti-alias / darkening lowpass.
    fb_lp: Biquad,
    fb_hp: Biquad,
    wow: Lfo,
    dc: DcBlock,
    /// Base delay time in samples, smoothed per sample (the wow LFO is added
    /// on top of it).
    time_sm: Smoother,
    /// Feedback amount, smoothed.
    echo_sm: Smoother,
    /// Wet mix, smoothed.
    mix_sm: Smoother,
}

impl Default for AnalogDelay2 {
    fn default() -> Self {
        let mut wow = Lfo::new();
        wow.shape = LfoShape::Sine;
        let mut pedal = Self {
            sr: 48000.0,
            repeat_rate: 0.35,
            echo: 0.35,
            intensity: 0.4,
            delay: DelayLine::new(48000), // up to 1s buffer, we'll use ~300ms
            comp: Compander::new(CompanderMode::Compress),
            exp: Compander::new(CompanderMode::Expand),
            fb_lp: Biquad::new(),
            fb_hp: Biquad::new(),
            wow,
            dc: DcBlock::new(),
            time_sm: Smoother::new(0.0),
            echo_sm: Smoother::new(0.0),
            mix_sm: Smoother::new(0.0),
        };
        pedal.snap_to_targets();
        pedal
    }
}

/// Base delay time in milliseconds for a repeat rate knob value (30 ms ..
/// 300 ms; the DM-2 range).
pub fn delay_time_ms(repeat_rate_knob: f32) -> f32 {
    30.0 + repeat_rate_knob * 270.0
}

/// Feedback for an echo knob value.
pub fn effective_feedback(echo_knob: f32) -> f32 {
    clamp(echo_knob * 0.92, 0.0, 0.95)
}

impl AnalogDelay2 {
    /// Base delay time in samples for the current knob value and sample rate.
    fn time_samples(&self) -> f32 {
        (delay_time_ms(self.repeat_rate) * 0.001 * self.sr).max(1.0)
    }

    fn feedback_target(&self) -> f32 {
        effective_feedback(self.echo)
    }

    fn update_targets(&mut self) {
        self.time_sm.set_target(self.time_samples());
        self.echo_sm.set_target(self.feedback_target());
        self.mix_sm.set_target(self.intensity);
    }

    fn snap_to_targets(&mut self) {
        let time = self.time_samples();
        self.time_sm.reset(time);
        let fb = self.feedback_target();
        self.echo_sm.reset(fb);
        self.mix_sm.reset(self.intensity);
    }

    fn configure_smoothers(&mut self) {
        self.time_sm.set_time_ms(self.sr, TIME_SMOOTHING_MS);
        self.time_sm.set_max_step_per_sample(TIME_MAX_STEP_SAMPLES);
        self.echo_sm.set_max_step_per_sample(f32::INFINITY);
        self.echo_sm.set_time_ms(self.sr, 10.0);
        self.mix_sm.set_max_step_per_sample(f32::INFINITY);
        self.mix_sm.set_time_ms(self.sr, 10.0);
    }
}

impl Pedal for AnalogDelay2 {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.sr = sample_rate;
        let max = ((sample_rate * 0.4) as usize).max(1024);
        self.delay = DelayLine::new(max);
        self.comp.prepare(sample_rate);
        self.exp.prepare(sample_rate);
        // MN3005 BBD bandwidth-limited warm dark repeats (~2.4 kHz 2nd-order LPF).
        self.fb_lp
            .set(BiquadKind::LowPass, sample_rate, 2400.0, 0.707, 0.0);
        self.fb_hp
            .set(BiquadKind::HighPass, sample_rate, 85.0, 0.707, 0.0);
        self.wow.prepare(sample_rate);
        self.wow.set_freq(0.4);
        self.dc.set_sample_rate(sample_rate);
        self.configure_smoothers();
        self.snap_to_targets();
    }
    fn reset(&mut self) {
        self.delay.reset();
        self.comp.reset();
        self.exp.reset();
        self.fb_lp.reset();
        self.fb_hp.reset();
        self.wow.reset();
        self.dc.reset();
        self.snap_to_targets();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        self.update_targets();
        for s in buffer.iter_mut() {
            let inp = *s;
            let base_delay = self.time_sm.next();
            let feedback = self.echo_sm.next();
            let mix = self.mix_sm.next();
            // slight wow/flutter
            let wow = self.wow.tick() * 2.0; // +/- 2 samples
            let d = (base_delay + wow).max(1.0);
            let delayed = self.delay.read_linear(d);
            // Expand the BBD output once so both the wet mix and the feedback
            // path track at unity gain with the input compressor.
            let wet = clamp(self.exp.process(delayed), -1.5, 1.5);
            let mut fb = self.fb_lp.process(wet);
            fb = self.fb_hp.process(fb);
            // Warm BBD bucket saturation on repeats.
            fb = fast_tanh(fb * 1.15) / 1.15;

            let mut to_delay = self.comp.process(inp + fb * feedback);
            to_delay = clamp(to_delay, -1.5, 1.5);
            self.delay.push(to_delay);

            let out = inp + wet * mix;
            *s = clamp(self.dc.process(out), -1.5, 1.5);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        match id {
            "repeat_rate" => self.repeat_rate = v,
            "echo" => self.echo = v,
            "intensity" => self.intensity = v,
            _ => {}
        }
        self.update_targets();
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "repeat_rate" => self.repeat_rate,
            "echo" => self.echo,
            "intensity" => self.intensity,
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 330 Hz sine of amplitude 0.4, starting at `phase` samples.
    fn tone_block(len: usize, phase: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = (phase + i) as f32 / 48_000.0;
                0.4 * (2.0 * std::f32::consts::PI * 330.0 * t).sin()
            })
            .collect()
    }

    #[test]
    fn repeat_rate_change_stays_finite_and_continuous() {
        let mut delay = AnalogDelay2::default();
        delay.prepare(48_000.0, 256);
        delay.set_param("echo", 0.4);
        delay.set_param("intensity", 0.5);

        let mut phase = 0usize;
        for _ in 0..40 {
            let mut b = tone_block(256, phase);
            delay.process(&mut b);
            phase += 256;
        }
        let mut before = tone_block(256, phase);
        delay.process(&mut before);
        phase += 256;
        let last_before = *before.last().expect("non-empty block");

        delay.set_param("repeat_rate", 0.9);
        delay.set_param("intensity", 1.0);
        let mut after = tone_block(256, phase);
        delay.process(&mut after);

        assert!(after.iter().all(|v| v.is_finite()));
        assert!((after[0] - last_before).abs() < 0.1);
        let max_step = after
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_step < 0.1, "output jumped by {max_step}");
    }
}
