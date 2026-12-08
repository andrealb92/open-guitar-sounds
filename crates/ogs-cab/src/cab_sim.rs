use crate::ir::{IrData, MAX_IR_SAMPLES};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::util::{clamp, fast_tanh, DcBlock};

/// Sample rate used when an in-memory IR carries none. The WAV loader rejects a
/// zero rate, so this only affects IRs built in code.
const DEFAULT_IR_SAMPLE_RATE: u32 = 48_000;

/// An impulse response and its delay line, fully built and ready to install.
///
/// Building one allocates, so it must happen off the audio thread. Installing it with
/// [`CabSim::install_ir`] only swaps buffers.
#[derive(Debug, Clone)]
pub struct PreparedIr {
    ir: Vec<f32>,
    ring: Vec<f32>,
    /// Cap-safe copy of the source-rate IR, kept so a later sample-rate change
    /// re-renders from the original instead of the already-truncated convolution IR.
    source: Vec<f32>,
    source_sr: u32,
    sr: f32,
    name: String,
}

impl PreparedIr {
    /// Sanitizes `ir` (non-finite samples zeroed, length capped at
    /// [`MAX_IR_SAMPLES`]), resamples it to `target_sr` and allocates its delay line.
    ///
    /// The resampler input is capped to the source frames that can still reach the
    /// output, so a long low-rate IR cannot expand into a much larger buffer at a high
    /// target rate. The tail is faded whenever frames are dropped, before or after
    /// resampling.
    ///
    /// Allocates: call it from a non-audio thread.
    pub fn new(ir: &IrData, target_sr: u32) -> Result<Self, String> {
        if ir.samples.is_empty() {
            return Err("empty IR".to_string());
        }
        if ir.sample_rate == 0 || target_sr == 0 {
            return Err("invalid sample rate".to_string());
        }
        // Keep the cap-safe original for re-preparation. The copy is bounded by the
        // same limit as the WAV loader, so it cannot exceed what loading already cost.
        let source = ir.sanitized_source();
        let (capped, truncated) = source.capped_for_resample(MAX_IR_SAMPLES, target_sr);
        let resampled = capped.resample_linear(target_sr);
        // A capped source always lost its tail, so it always needs the fade. A source
        // that fits can still resample to a few frames past the cap (171 frames at
        // 8 kHz become 4104 at 192 kHz); `sanitized` fades whenever it has to cut the
        // resampled buffer, which keeps the truncation contract in one place.
        let ir = if truncated {
            resampled.capped(MAX_IR_SAMPLES, true)
        } else {
            resampled.sanitized(MAX_IR_SAMPLES)
        };
        if ir.samples.is_empty() {
            return Err("empty IR".to_string());
        }
        Ok(Self {
            ring: vec![0.0; ir.samples.len()],
            ir: ir.samples,
            source: source.samples,
            source_sr: source.sample_rate,
            sr: target_sr as f32,
            name: ir.name,
        })
    }
}

/// Simple cabinet simulator: IR convolution + tone shaping.
/// Direct convolution (efficient enough for short cab IRs, RT-safe).
#[derive(Debug, Clone)]
pub struct CabSim {
    ir: Vec<f32>,
    ring: Vec<f32>,
    /// Cap-safe source-rate IR used to re-prepare for a new sample rate.
    source: Vec<f32>,
    source_sr: u32,
    pos: usize,
    sr: f32,
    // controls
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub presence: f32,
    /// Dry/wet mix of the cabinet: 0 = dry, 1 = full cabinet. The pedal
    /// wrapper leaves this at 1 and applies its own smoothed output gain.
    pub mix: f32, // 0=dry 1=wet (cab sim usually 100%)
    low_shelf: Biquad,
    mid_peak: Biquad,
    high_shelf: Biquad,
    presence_shelf: Biquad,
    hp: Biquad,
    lp: Biquad,
    dc: DcBlock,
    ir_name: String,
}

impl Default for CabSim {
    fn default() -> Self {
        let ir = IrData::builtin_default(48000);
        Self::from_ir(ir)
    }
}

impl CabSim {
    fn new_empty(sr: f32) -> Self {
        Self {
            ir: Vec::new(),
            ring: Vec::new(),
            source: Vec::new(),
            source_sr: sr.max(1.0) as u32,
            pos: 0,
            sr,
            low: 0.5,
            mid: 0.5,
            high: 0.5,
            presence: 0.5,
            mix: 1.0,
            low_shelf: Biquad::new(),
            mid_peak: Biquad::new(),
            high_shelf: Biquad::new(),
            presence_shelf: Biquad::new(),
            hp: Biquad::new(),
            lp: Biquad::new(),
            dc: DcBlock::new(),
            ir_name: String::new(),
        }
    }

    /// Install a new impulse response, keeping `ir`, `ring` and `pos` consistent.
    ///
    /// An IR with no samples would leave the convolution silent forever, so it is
    /// rejected here and the previous state is preserved.
    fn set_ir(&mut self, ir: IrData) -> Result<(), String> {
        let prepared = PreparedIr::new(&ir, ir.sample_rate)?;
        let _old = self.install_ir(prepared);
        Ok(())
    }

    /// Swaps in a prepared IR without allocating or freeing, so it is safe to call
    /// from the audio thread. The previous IR is returned so the caller can drop it
    /// (which frees memory) on a non-audio thread.
    pub fn install_ir(&mut self, prepared: PreparedIr) -> PreparedIr {
        let old = PreparedIr {
            ir: std::mem::replace(&mut self.ir, prepared.ir),
            ring: std::mem::replace(&mut self.ring, prepared.ring),
            source: std::mem::replace(&mut self.source, prepared.source),
            source_sr: std::mem::replace(&mut self.source_sr, prepared.source_sr),
            sr: self.sr,
            name: std::mem::replace(&mut self.ir_name, prepared.name),
        };
        self.sr = prepared.sr;
        self.pos = 0;
        old
    }

    /// Builds a cabinet from an IR.
    ///
    /// In-memory IRs may carry no sample rate; those fall back to 48 kHz. An
    /// empty IR becomes a single-sample impulse. The constructor never fails: if
    /// preparing the IR is rejected, it installs that impulse so the convolution
    /// path is never left empty.
    pub fn from_ir(mut ir: IrData) -> Self {
        // The WAV loader rejects a zero rate, but IRs built in memory may carry
        // none. Fall back to the default rate so construction never fails and
        // the filters are always built for a valid sample rate.
        if ir.sample_rate == 0 {
            ir.sample_rate = DEFAULT_IR_SAMPLE_RATE;
        }
        let sr = ir.sample_rate as f32;
        // Keep the historical fallback for the constructor: a missing IR becomes
        // a single-sample impulse instead of failing construction.
        if ir.samples.is_empty() {
            ir.samples = vec![1.0];
        }
        let mut sim = Self::new_empty(sr);
        if sim.set_ir(ir).is_err() {
            // Defensive: the normalized input above is valid. Never leave the
            // convolution without an IR, which would pass audio but skip the
            // cabinet; a single-sample impulse keeps the path finite.
            let fallback = PreparedIr {
                ir: vec![1.0],
                ring: vec![0.0],
                source: vec![1.0],
                source_sr: sr as u32,
                sr,
                name: "impulse".to_string(),
            };
            let _old = sim.install_ir(fallback);
        }
        sim
    }

    pub fn ir_name(&self) -> &str {
        &self.ir_name
    }

    /// Loads a WAV impulse response (resampled to the current rate and capped at
    /// [`MAX_IR_SAMPLES`]). Performs file IO and allocates: never call it from the
    /// audio thread. To load off-thread and swap in real time, build a [`PreparedIr`]
    /// there and hand it to [`CabSim::install_ir`].
    pub fn load_wav(&mut self, path: &std::path::Path) -> Result<(), String> {
        let ir = IrData::from_wav(path)?;
        let prepared = PreparedIr::new(&ir, self.sr as u32)?;
        let _old = self.install_ir(prepared);
        Ok(())
    }

    pub fn prepare(&mut self, sr: f32) {
        if !sr.is_finite() || sr <= 0.0 {
            // Ignore an invalid host rate instead of building invalid filter
            // coefficients; the previous prepared state stays usable.
            return;
        }
        if (self.sr - sr).abs() > 1.0 {
            // Re-render from the cap-safe source IR. Resampling the IR that was
            // already truncated for the previous rate would lose the tail on
            // repeated sample-rate changes.
            let source = IrData {
                samples: self.source.clone(),
                sample_rate: self.source_sr,
                name: self.ir_name.clone(),
            };
            match PreparedIr::new(&source, sr as u32) {
                Ok(prepared) => {
                    let _old = self.install_ir(prepared);
                }
                Err(_) => {
                    // No usable source (should not happen after from_ir/set_ir).
                    // Keep the current IR and its rate rather than panicking.
                }
            }
        } else {
            self.sr = sr;
        }
        self.dc.set_sample_rate(sr);
        self.update_filters();
    }

    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.pos = 0;
        self.low_shelf.reset();
        self.mid_peak.reset();
        self.high_shelf.reset();
        self.presence_shelf.reset();
        self.hp.reset();
        self.lp.reset();
        self.dc.reset();
    }

    /// Recomputes the tone filter coefficients from the knobs.
    ///
    /// Exposed for wrappers that drive [`CabSim::process_sample`] themselves so
    /// they can add their own (for example smoothed) output gain.
    pub fn update_filters(&mut self) {
        let sr = self.sr;
        let low_db = (self.low - 0.5) * 18.0;
        let mid_db = (self.mid - 0.5) * 18.0;
        let high_db = (self.high - 0.5) * 18.0;
        let pres_db = (self.presence - 0.5) * 16.0;
        self.low_shelf
            .set(BiquadKind::LowShelf, sr, 130.0, 0.707, low_db);
        self.mid_peak.set(BiquadKind::Peak, sr, 750.0, 0.85, mid_db);
        self.high_shelf
            .set(BiquadKind::HighShelf, sr, 2000.0, 0.707, high_db);
        self.presence_shelf
            .set(BiquadKind::HighShelf, sr, 3200.0, 0.707, pres_db);
        self.hp.set(BiquadKind::HighPass, sr, 65.0, 0.707, 0.0);
        self.lp.set(BiquadKind::LowPass, sr, 8500.0, 0.707, 0.0);
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        // push into ring
        let len = self.ring.len();
        if len == 0 {
            return x;
        }
        // Subtle tube power-amp / output-transformer warmth before the speaker
        // cone: virtually linear on clean signals, gently rounds into warm
        // even/odd harmonic bloom when pushed by overdrive or distortion pedals.
        let x_clamped = clamp(x, -4.0, 4.0);
        let driven = fast_tanh((x_clamped + 0.045 * x_clamped * x_clamped) * 0.85) / 0.85;
        self.pos = if self.pos == 0 { len - 1 } else { self.pos - 1 };
        self.ring[self.pos] = driven;
        // direct convolution
        let mut acc = 0.0f32;
        let mut idx = self.pos;
        let ir = &self.ir;
        let n = ir.len().min(len);
        // Unrolled-ish loop
        let mut i = 0;
        while i < n {
            acc += self.ring[idx] * ir[i];
            idx += 1;
            if idx == len {
                idx = 0;
            }
            i += 1;
        }
        let mut y = acc;
        y = self.hp.process(y);
        y = self.low_shelf.process(y);
        y = self.mid_peak.process(y);
        y = self.high_shelf.process(y);
        y = self.presence_shelf.process(y);
        y = self.lp.process(y);
        y = self.dc.process(y);
        clamp(x * (1.0 - self.mix) + y * self.mix, -2.0, 2.0)
    }

    /// Processes a block with the current knobs.
    ///
    /// Pure DSP API: it applies no user output gain and no smoothing. The pedal
    /// wrapper drives [`CabSim::process_sample`] and applies its own smoothed
    /// gain instead.
    pub fn process(&mut self, buffer: &mut [f32]) {
        self.update_filters();
        for s in buffer.iter_mut() {
            *s = self.process_sample(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("ogs-{tag}-{}-{nanos}.wav", std::process::id()))
    }

    #[test]
    fn load_wav_rejects_empty_ir() {
        let path = unique_temp_path("empty-ir");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let writer = hound::WavWriter::create(&path, spec).expect("create wav");
        writer.finalize().expect("finalize wav");

        let mut cab = CabSim::default();
        let before_name = cab.ir_name().to_string();
        let before_len = cab.ir.len();

        let result = cab.load_wav(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(result, Err("empty IR".to_string()));
        // The failed load must leave the previous IR intact and usable.
        assert_eq!(cab.ir_name(), before_name);
        assert_eq!(cab.ir.len(), before_len);
        assert!(!cab.ir.is_empty());
        assert_eq!(cab.ring.len(), cab.ir.len());
        assert!(cab.process_sample(1.0).is_finite());
    }

    #[test]
    fn set_ir_keeps_ring_consistent() {
        let mut cab = CabSim::default();
        let ir = IrData {
            samples: vec![0.5, 0.25, 0.125],
            sample_rate: 44100,
            name: "tiny".to_string(),
        };
        cab.set_ir(ir).expect("non-empty IR is accepted");
        assert_eq!(cab.ring.len(), 3);
        assert_eq!(cab.ir_name(), "tiny");
        assert_eq!(cab.sr, 44100.0);
        assert!(!cab.ring.is_empty());

        let empty = IrData {
            samples: Vec::new(),
            sample_rate: 44100,
            name: "empty".to_string(),
        };
        assert_eq!(cab.set_ir(empty), Err("empty IR".to_string()));
        assert_eq!(cab.ir_name(), "tiny");
        assert_eq!(cab.ir.len(), 3);
    }

    #[test]
    fn long_ir_is_capped_with_fade() {
        // The input length and the expected cap are literals on purpose: deriving
        // them from `MAX_IR_SAMPLES` would keep passing if the constant changed.
        let mut samples = vec![0.0f32; 16_384];
        samples[0] = 1.0;
        let ir = IrData {
            samples,
            sample_rate: 48000,
            name: "long".to_string(),
        };
        let mut cab = CabSim::default();
        cab.set_ir(ir).expect("long IR is truncated, not rejected");
        assert_eq!(cab.ir.len(), 4096);
        assert_eq!(cab.ring.len(), 4096);
        assert_eq!(cab.ir[0], 1.0);
        assert!(cab.ir[4095].abs() < 0.05);
    }

    #[test]
    fn resampled_ir_at_the_cap_boundary_is_faded() {
        // 171 frames at 8 kHz resample to 4104 frames at 192 kHz, so the source is
        // not pre-capped but the resampled buffer still has to be cut. The cut must
        // fade instead of ending on a hard step.
        let ir = IrData {
            samples: vec![1.0; 171],
            sample_rate: 8_000,
            name: "boundary".to_string(),
        };
        let prepared = PreparedIr::new(&ir, 192_000).expect("prepare");
        assert_eq!(prepared.ir.len(), 4096);
        // Constant input, so a hard cut would leave 1.0 at the last sample.
        assert!(prepared.ir[3968] > 0.99);
        assert!(prepared.ir[4095].abs() < 0.05);
        assert!(prepared.ir[4095] < prepared.ir[4080]);
    }

    #[test]
    fn repeated_sample_rate_changes_preserve_the_ir_tail() {
        // The impulse sits inside the 48 kHz cap but outside the cap that an
        // intermediate 96 kHz prepare would keep if it resampled the already
        // truncated IR.
        let mut samples = vec![0.0f32; 8192];
        samples[3000] = 1.0;
        let ir = IrData {
            samples,
            sample_rate: 48_000,
            name: "tail".to_string(),
        };
        let mut cab = CabSim::default();
        cab.set_ir(ir).expect("IR accepted");
        cab.prepare(96_000.0);
        cab.prepare(48_000.0);

        assert_eq!(cab.sr, 48_000.0);
        // Literal on purpose: deriving it from `MAX_IR_SAMPLES` would keep passing
        // if the constant changed.
        assert_eq!(cab.ir.len(), 4096);
        assert!(
            (cab.ir[3000] - 1.0).abs() < 1e-3,
            "IR tail lost after two rate changes: {}",
            cab.ir[3000]
        );
    }

    #[test]
    fn from_ir_with_zero_sample_rate_uses_a_valid_rate() {
        let ir = IrData {
            samples: vec![1.0, 0.5, 0.25],
            sample_rate: 0,
            name: "zero-rate".to_string(),
        };
        let mut cab = CabSim::from_ir(ir);
        assert_eq!(cab.sr, 48_000.0);
        assert_eq!(cab.ir.len(), 3);
        assert_eq!(cab.ring.len(), 3);
        assert_eq!(cab.ir_name(), "zero-rate");

        let mut block = vec![1.0f32; 64];
        cab.process(&mut block);
        assert!(block.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn non_finite_samples_are_zeroed() {
        let ir = IrData {
            samples: vec![0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.25],
            sample_rate: 48000,
            name: "bad".to_string(),
        };
        let mut cab = CabSim::default();
        cab.set_ir(ir).expect("sanitized IR is accepted");
        assert!(cab.ir.iter().all(|s| s.is_finite()));
        for _ in 0..16 {
            assert!(cab.process_sample(1.0).is_finite());
        }
    }

    #[test]
    fn builtin_ir_is_unchanged_by_bounds() {
        let builtin = IrData::builtin_default(48000);
        let cab = CabSim::from_ir(builtin.clone());
        assert_eq!(cab.ir, builtin.samples);
    }

    #[test]
    fn install_ir_swaps_without_reallocating() {
        let mut cab = CabSim::default();
        let old_ptr = cab.ir.as_ptr();
        let new_ir = IrData {
            samples: vec![0.5, 0.25, 0.125, 0.0625],
            sample_rate: 48000,
            name: "swap".to_string(),
        };
        let prepared = PreparedIr::new(&new_ir, 48000).expect("prepare");
        let prepared_ptr = prepared.ir.as_ptr();
        let old = cab.install_ir(prepared);
        // The installed buffer is the one built off-thread, and the old one is handed back.
        assert_eq!(cab.ir.as_ptr(), prepared_ptr);
        assert_eq!(old.ir.as_ptr(), old_ptr);
        assert_eq!(cab.ring.len(), 4);
        assert_eq!(cab.ir_name(), "swap");
    }

    #[test]
    fn prepared_ir_rejects_invalid_input() {
        let empty = IrData {
            samples: Vec::new(),
            sample_rate: 48000,
            name: "e".to_string(),
        };
        assert!(PreparedIr::new(&empty, 48000).is_err());
        let zero_sr = IrData {
            samples: vec![1.0],
            sample_rate: 0,
            name: "z".to_string(),
        };
        assert!(PreparedIr::new(&zero_sr, 48000).is_err());
        let valid = IrData {
            samples: vec![1.0],
            sample_rate: 48000,
            name: "v".to_string(),
        };
        assert!(PreparedIr::new(&valid, 0).is_err());
    }

    fn cab_sine_gain(cab: &mut CabSim, freq: f32) -> f32 {
        cab.reset();
        let sr = cab.sr;
        let n = (sr * 0.2) as usize;
        let skip = n / 2;
        let mut buf: Vec<f32> = (0..n)
            .map(|i| 0.2 * (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin())
            .collect();
        let in_sq: f64 = buf[skip..].iter().map(|&v| (v as f64) * (v as f64)).sum();
        cab.process(&mut buf);
        let out_sq: f64 = buf[skip..].iter().map(|&v| (v as f64) * (v as f64)).sum();
        (out_sq / in_sq.max(1e-12)).sqrt() as f32
    }

    #[test]
    fn builtin_cab_has_unity_midband_and_rolls_off_fizz() {
        let mut cab = CabSim::default();
        cab.prepare(48_000.0);

        let mid = cab_sine_gain(&mut cab, 600.0);
        let fizz = cab_sine_gain(&mut cab, 8_000.0);
        assert!(
            (0.6..1.5).contains(&mid),
            "built-in cab midband gain should be near unity, got {mid}"
        );
        let rolloff_db = 20.0 * (fizz / mid.max(1e-9)).log10();
        assert!(
            rolloff_db < -12.0,
            "built-in cab must roll off 8 kHz fizz by > 12 dB, got {rolloff_db:.1} dB"
        );
    }

    #[test]
    fn cab_eq_knobs_shape_their_target_bands() {
        let mut cab = CabSim::default();
        cab.prepare(48_000.0);

        cab.low = 0.0;
        let low_cut = cab_sine_gain(&mut cab, 100.0);
        cab.low = 1.0;
        let low_boost = cab_sine_gain(&mut cab, 100.0);
        assert!(
            low_boost > low_cut * 2.5,
            "low knob too weak: {low_cut} -> {low_boost}"
        );

        cab.low = 0.5;
        cab.mid = 0.0;
        let mid_cut = cab_sine_gain(&mut cab, 750.0);
        cab.mid = 1.0;
        let mid_boost = cab_sine_gain(&mut cab, 750.0);
        assert!(
            mid_boost > mid_cut * 2.5,
            "mid knob too weak: {mid_cut} -> {mid_boost}"
        );

        cab.mid = 0.5;
        cab.high = 0.0;
        let high_cut = cab_sine_gain(&mut cab, 2500.0);
        cab.high = 1.0;
        let high_boost = cab_sine_gain(&mut cab, 2500.0);
        assert!(
            high_boost > high_cut * 2.5,
            "high knob too weak: {high_cut} -> {high_boost}"
        );
    }
}
