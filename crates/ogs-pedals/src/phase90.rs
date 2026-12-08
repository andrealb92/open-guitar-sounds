use ogs_core::pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::lfo::{Lfo, LfoShape};
use ogs_dsp::util::{clamp, fast_tanh, DcBlock, OnePoleLp};
use std::f32::consts::PI;

static CONTROLS: &[PedalControl] = &[PedalControl {
    id: "speed",
    label: "Speed",
    kind: ControlKind::Knob {
        min: 0,
        max: 1000,
        default: 350,
    },
}];

static META: PedalMeta = PedalMeta {
    id: "phase-90",
    display_name_generic: "90 Phase",
    inspired_by: "MXR Phase 90",
    brand_inspired: "MXR",
    category: PedalCategory::Modulation,
    controls: CONTROLS,
    short_description: "4-stage phaser with lush sweeping modulation.",
};

#[derive(Debug, Clone, Default)]
struct AllPass1 {
    a: f32,
    z1: f32,
}
impl AllPass1 {
    #[inline]
    fn set_freq(&mut self, sr: f32, freq: f32) {
        let f = freq.clamp(20.0, sr * 0.45);
        let t = (PI * f / sr).tan();
        // Pole at z = +((1 - t) / (1 + t)) puts the -90 deg phase shift at `f`.
        self.a = (t - 1.0) / (t + 1.0);
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.a * x + self.z1;
        self.z1 = x - self.a * y;
        y
    }
    fn reset(&mut self) {
        self.z1 = 0.0;
    }
}

pub struct Phase90 {
    sr: f32,
    speed: f32,
    stages: [AllPass1; 4],
    lfo: Lfo,
    fb: f32,
    feedback: f32,
    mid_warmth: Biquad,
    dc: DcBlock,
    wet_lp: OnePoleLp,
}

impl Default for Phase90 {
    fn default() -> Self {
        let mut lfo = Lfo::new();
        lfo.shape = LfoShape::Sine;
        Self {
            sr: 48000.0,
            speed: 0.35,
            stages: Default::default(),
            lfo,
            fb: 0.0,
            feedback: 0.44, // classic internal Phase 90 resonance
            mid_warmth: Biquad::new(),
            dc: DcBlock::new(),
            wet_lp: OnePoleLp::new(),
        }
    }
}

impl Phase90 {
    /// LFO sweep rate in Hz (exponential taper matching the single-knob Phase 90).
    fn speed_hz(speed: f32) -> f32 {
        0.12 * 60.0f32.powf(speed)
    }
}

impl Pedal for Phase90 {
    fn meta(&self) -> &'static PedalMeta {
        &META
    }
    fn prepare(&mut self, sample_rate: f32, _max_block: usize) {
        self.sr = sample_rate;
        self.lfo.prepare(sample_rate);
        self.lfo.set_freq(Self::speed_hz(self.speed));
        // Classic subtle Phase 90 midrange push.
        self.mid_warmth
            .set(BiquadKind::Peak, sample_rate, 650.0, 0.85, 1.8);
        self.dc.set_sample_rate(sample_rate);
        self.wet_lp.set_cutoff(sample_rate, 9000.0);
    }
    fn reset(&mut self) {
        for s in &mut self.stages {
            s.reset();
        }
        self.lfo.reset();
        self.fb = 0.0;
        self.mid_warmth.reset();
        self.dc.reset();
        self.wet_lp.reset();
    }
    fn process(&mut self, buffer: &mut [f32]) {
        let sr = self.sr;
        let min_f = 160.0f32;
        let max_f = 2400.0f32;
        for s in buffer.iter_mut() {
            let inp = self.mid_warmth.process(*s);
            let l = self.lfo.next_unipolar(); // 0..1
                                              // map LFO to frequency sweep (log-ish)
            let sweep = min_f * (max_f / min_f).powf(l);
            // modulate 4 matched JFET all-pass stages
            for st in &mut self.stages {
                st.set_freq(sr, sweep);
            }
            // Soft-saturated op-amp feedback gives liquid analog resonance.
            let mut x = inp + fast_tanh(self.fb * 1.1) * self.feedback;
            for st in &mut self.stages {
                x = st.process(x);
            }
            self.fb = x.clamp(-2.0, 2.0);
            let wet = self.wet_lp.process(x);
            // Mix dry + phase-shifted with slight makeup for notch energy loss.
            let out = (inp + wet) * 0.62;
            *s = self.dc.process(out);
        }
    }
    fn set_param(&mut self, id: &str, value: f32) {
        let v = clamp(value, 0.0, 1.0);
        if id == "speed" {
            self.speed = v;
            self.lfo.set_freq(Self::speed_hz(v));
        }
    }
    fn get_param(&self, id: &str) -> f32 {
        match id {
            "speed" => self.speed,
            _ => 0.0,
        }
    }
}
