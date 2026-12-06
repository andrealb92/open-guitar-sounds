use crate::ir::{IrData, MAX_IR_SAMPLES};
use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::util::{clamp, DcBlock};

/// An impulse response and its delay line, fully built and ready to install.
///
/// Building one allocates, so it must happen off the audio thread. Installing it with
/// [`CabSim::install_ir`] only swaps buffers.
#[derive(Debug, Clone)]
pub struct PreparedIr {
    ir: Vec<f32>,
    ring: Vec<f32>,
    sr: f32,
    name: String,
}

impl PreparedIr {
    /// Sanitizes `ir` (non-finite samples zeroed, length capped at
    /// [`MAX_IR_SAMPLES`]), resamples it to `target_sr` and allocates its delay line.
    ///
    /// Allocates: call it from a non-audio thread.
    pub fn new(ir: &IrData, target_sr: u32) -> Result<Self, String> {
        if ir.samples.is_empty() {
            return Err("empty IR".to_string());
        }
        if ir.sample_rate == 0 || target_sr == 0 {
            return Err("invalid sample rate".to_string());
        }
        let ir = ir.resample_linear(target_sr).sanitized(MAX_IR_SAMPLES);
        if ir.samples.is_empty() {
            return Err("empty IR".to_string());
        }
        Ok(Self {
            ring: vec![0.0; ir.samples.len()],
            ir: ir.samples,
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
            sr: self.sr,
            name: std::mem::replace(&mut self.ir_name, prepared.name),
        };
        self.sr = prepared.sr;
        self.pos = 0;
        old
    }

    pub fn from_ir(mut ir: IrData) -> Self {
        let sr = ir.sample_rate as f32;
        // Keep the historical fallback for the constructor: a missing IR becomes
        // a single-sample impulse instead of failing construction.
        if ir.samples.is_empty() {
            ir.samples = vec![1.0];
        }
        let mut sim = Self::new_empty(sr);
        let _ = sim.set_ir(ir); // Cannot fail: samples were made non-empty above.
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
        if (self.sr - sr).abs() > 1.0 {
            // resample IR
            let ir = IrData {
                samples: self.ir.clone(),
                sample_rate: self.sr as u32,
                name: self.ir_name.clone(),
            };
            let ir = ir.resample_linear(sr as u32);
            // Non-empty by invariant (`from_ir`/`set_ir` never leave `ir` empty).
            let _ = self.set_ir(ir);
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
        let low_db = (self.low - 0.5) * 12.0;
        let mid_db = (self.mid - 0.5) * 12.0;
        let high_db = (self.high - 0.5) * 12.0;
        let pres_db = (self.presence - 0.5) * 10.0;
        self.low_shelf
            .set(BiquadKind::LowShelf, sr, 120.0, 0.707, low_db);
        self.mid_peak.set(BiquadKind::Peak, sr, 800.0, 0.8, mid_db);
        self.high_shelf
            .set(BiquadKind::HighShelf, sr, 2500.0, 0.707, high_db);
        self.presence_shelf
            .set(BiquadKind::HighShelf, sr, 5000.0, 0.707, pres_db);
        self.hp.set(BiquadKind::HighPass, sr, 70.0, 0.707, 0.0);
        self.lp.set(BiquadKind::LowPass, sr, 9000.0, 0.707, 0.0);
    }

    #[inline]
    pub fn process_sample(&mut self, x: f32) -> f32 {
        // push into ring
        let len = self.ring.len();
        if len == 0 {
            return x;
        }
        self.pos = if self.pos == 0 { len - 1 } else { self.pos - 1 };
        self.ring[self.pos] = x;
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
        let ir = IrData {
            samples: vec![1.0; MAX_IR_SAMPLES * 4],
            sample_rate: 48000,
            name: "long".to_string(),
        };
        let mut cab = CabSim::default();
        cab.set_ir(ir).expect("long IR is truncated, not rejected");
        assert_eq!(cab.ir.len(), MAX_IR_SAMPLES);
        assert_eq!(cab.ring.len(), MAX_IR_SAMPLES);
        assert_eq!(cab.ir[0], 1.0);
        assert!(cab.ir[MAX_IR_SAMPLES - 1].abs() < 0.05);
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
    }
}
