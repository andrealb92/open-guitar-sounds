use ogs_cab::CabSim;
use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::smoother::Smoother;
use ogs_dsp::util::{clamp, db_to_gain};

static CONTROLS: &[PedalControl] = &[
    PedalControl {
        id: "low",
        label: "Low",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
    PedalControl {
        id: "mid",
        label: "Mid",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
    PedalControl {
        id: "high",
        label: "High",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
    PedalControl {
        id: "presence",
        label: "Presence",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
    PedalControl {
        id: "output",
        label: "Output",
        kind: ControlKind::Knob {
            min: 0,
            max: 1000,
            default: 500,
        },
    },
];

static META: PedalMeta = PedalMeta {
    id: "cab-sim",
    display_name_generic: "Cab Sim",
    inspired_by: "Generic IR cabinet simulator pedal",
    brand_inspired: "Generic",
    category: PedalCategory::Cabinet,
    controls: CONTROLS,
    short_description: "Cabinet simulator with IR convolution and tone shaping.",
};

pub struct CabSimPedal {
    inner: CabSim,
    output: f32,
    /// Output gain in linear units, smoothed per sample.
    output_sm: Smoother,
}

fn output_gain(output: f32) -> f32 {
    db_to_gain((output - 0.5) * 24.0)
}

/// Time constant of the output gain glide.
const OUTPUT_SMOOTHING_MS: f32 = 10.0;

impl Default for CabSimPedal {
    fn default() -> Self {
        let mut pedal = Self {
            inner: CabSim::default(),
            output: 0.5,
            output_sm: Smoother::new(1.0),
        };
        pedal.snap_to_targets();
        pedal
    }
}

impl CabSimPedal {
    fn snap_to_targets(&mut self) {
        let gain = output_gain(self.output);
        self.output_sm.reset(gain);
    }
}

impl Pedal for CabSimPedal {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.inner.prepare(sample_rate);
        self.output_sm.set_time_ms(sample_rate, OUTPUT_SMOOTHING_MS);
        self.snap_to_targets();
    }
    fn reset(&mut self) {
        self.inner.reset();
        self.snap_to_targets();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        // Tone filter coefficients still follow the knobs once per block; only
        // the output gain is smoothed per sample. The cabinet clamps its own
        // output before the gain; the clamp here keeps the same ceiling previous
        // releases had on the gained signal.
        self.output_sm.set_target(output_gain(self.output));
        self.inner.update_filters();
        for s in buffer.iter_mut() {
            let y = self.inner.process_sample(*s) * self.output_sm.next();
            *s = clamp(y, -2.0, 2.0);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        match id {
            "low" => self.inner.low = v,
            "mid" => self.inner.mid = v,
            "high" => self.inner.high = v,
            "presence" => self.inner.presence = v,
            "output" => self.output = v,
            _ => {}
        }
        self.output_sm.set_target(output_gain(self.output));
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "low" => self.inner.low,
            "mid" => self.inner.mid,
            "high" => self.inner.high,
            "presence" => self.inner.presence,
            "output" => self.output,
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    const FREQ: f32 = 220.0;
    const AMP: f32 = 0.5;
    const BLOCK: usize = 128;

    fn tone_block(len: usize, phase: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = (phase + i) as f32 / SR;
                AMP * (2.0 * std::f32::consts::PI * FREQ * t).sin()
            })
            .collect()
    }

    #[test]
    fn output_gain_glides_instead_of_stepping() {
        let mut cab = CabSimPedal::default();
        cab.prepare(SR, BLOCK);
        let mut phase = 0usize;
        for _ in 0..20 {
            let mut block = tone_block(BLOCK, phase);
            cab.process(&mut block);
            phase += BLOCK;
        }
        let mut before = tone_block(BLOCK, phase);
        cab.process(&mut before);
        phase += BLOCK;
        let last_before = *before.last().expect("non-empty block");

        // +12 dB in one knob jump.
        cab.set_param("output", 1.0);
        let mut after = tone_block(BLOCK, phase);
        cab.process(&mut after);

        // Derive the continuity bound from the signal and the gain target: the
        // output is the cabinet signal times the gain, so a per-sample change is
        // at most the signal's own slope scaled by the new gain. The fixed
        // margin covers the gain step applied to the signal peak.
        let gain_target = output_gain(1.0);
        let signal_step = before
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        let bound = signal_step * gain_target + 0.02;

        assert!(after.iter().all(|v| v.is_finite()));
        assert!(
            (after[0] - last_before).abs() <= bound,
            "discontinuity at the block edge: {last_before} -> {} (bound {bound})",
            after[0]
        );
        let max_step = after
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_step <= bound,
            "output jumped by {max_step} (bound {bound})"
        );
        assert!(!cab.output_sm.is_settled());
        let before_next = cab.output_sm.current();
        assert!(cab.output_sm.next() > before_next);
    }
}
