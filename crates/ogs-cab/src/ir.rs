use std::path::Path;

/// Maximum IR length, in samples at the engine sample rate, accepted by the cabinet.
///
/// The cabinet uses direct convolution (one multiply-add per IR sample per output
/// sample). 4096 taps is about 85 ms at 48 kHz and costs roughly 197 M MAC/s per
/// cabinet, which fits the CPU budget; longer IRs are truncated with a short fade-out.
pub const MAX_IR_SAMPLES: usize = 4096;

/// Length of the fade-out applied to the tail when an IR is truncated.
const TRUNCATE_FADE_SAMPLES: usize = 64;

/// Maximum number of frames read from a WAV file, before resampling. This bounds the
/// memory used while loading (about 4 MiB of mono samples) for oversized files.
const MAX_WAV_FRAMES: usize = 1 << 20;

/// Maximum source-rate IR length kept for re-preparation after a sample-rate change.
///
/// Matches the WAV loader limit, so retaining the original cannot cost more memory
/// than loading the file did.
pub const MAX_SOURCE_SAMPLES: usize = MAX_WAV_FRAMES;

#[derive(Debug, Clone)]
pub struct IrData {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub name: String,
}

impl IrData {
    pub fn from_wav(path: &Path) -> Result<Self, String> {
        let mut reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
        let spec = reader.spec();
        if spec.channels == 0 || spec.sample_rate == 0 {
            return Err("invalid WAV header".to_string());
        }
        let max_values = MAX_WAV_FRAMES.saturating_mul(spec.channels as usize);
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => reader
                .samples::<f32>()
                .take(max_values)
                .filter_map(|s| s.ok())
                .collect(),
            hound::SampleFormat::Int => {
                let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
                reader
                    .samples::<i32>()
                    .take(max_values)
                    .filter_map(|s| s.ok())
                    .map(|s| s as f32 / max)
                    .collect()
            }
        };
        // mix to mono if stereo
        let mono = if spec.channels == 2 {
            samples
                .chunks(2)
                .map(|c| (c[0] + c.get(1).copied().unwrap_or(0.0)) * 0.5)
                .collect()
        } else if spec.channels > 2 {
            samples
                .chunks(spec.channels as usize)
                .map(|c| c.iter().sum::<f32>() / c.len() as f32)
                .collect()
        } else {
            samples
        };
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("IR")
            .to_string();
        Ok(Self {
            samples: mono,
            sample_rate: spec.sample_rate,
            name,
        })
    }

    /// Returns a copy that is safe to convolve with: non-finite samples become 0 and
    /// the length is capped at `max_len` samples. A truncated IR gets a short fade-out
    /// so the cut does not click. IRs already within the limit are left unchanged.
    ///
    /// This is also the cap applied after resampling, so the fade contract for both
    /// source-rate and resampled buffers lives here. A source that was already capped
    /// before resampling forces the fade through `capped` because the resampled
    /// length can land exactly on the cap.
    pub fn sanitized(&self, max_len: usize) -> Self {
        self.capped(max_len, self.samples.len() > max_len)
    }

    /// Returns a copy with non-finite samples replaced by 0 and the length capped at
    /// [`MAX_SOURCE_SAMPLES`], without a fade-out.
    ///
    /// This is the reference IR kept for re-preparing when the sample rate changes:
    /// resampling the already-truncated convolution IR would lose its tail.
    pub fn sanitized_source(&self) -> Self {
        Self {
            samples: self
                .samples
                .iter()
                .take(MAX_SOURCE_SAMPLES)
                .map(|s| if s.is_finite() { *s } else { 0.0 })
                .collect(),
            sample_rate: self.sample_rate,
            name: self.name.clone(),
        }
    }

    /// Truncates the source to the frames that can still contribute to `max_out`
    /// samples after resampling to `target_sr`.
    ///
    /// Returns the capped copy and whether any source frames were dropped. Capping
    /// before resampling keeps memory bounded when a long low-rate IR is resampled
    /// to a high rate.
    pub(crate) fn capped_for_resample(&self, max_out: usize, target_sr: u32) -> (Self, bool) {
        let ratio = self.sample_rate as f64 / target_sr.max(1) as f64;
        let cap = if ratio.is_finite() && ratio > 0.0 {
            ((max_out as f64) * ratio).ceil() as usize
        } else {
            max_out
        };
        let cap = cap.max(1).min(self.samples.len());
        let truncated = self.samples.len() > cap;
        (
            Self {
                samples: self.samples[..cap].to_vec(),
                sample_rate: self.sample_rate,
                name: self.name.clone(),
            },
            truncated,
        )
    }

    /// Shared implementation of the sanitizers. `fade_tail` forces the fade-out even
    /// when the truncated length happens to equal `max_len`.
    pub(crate) fn capped(&self, max_len: usize, fade_tail: bool) -> Self {
        let mut samples: Vec<f32> = self
            .samples
            .iter()
            .take(max_len)
            .map(|s| if s.is_finite() { *s } else { 0.0 })
            .collect();
        if fade_tail && !samples.is_empty() {
            let fade = TRUNCATE_FADE_SAMPLES.min(samples.len());
            let start = samples.len() - fade;
            for (i, s) in samples[start..].iter_mut().enumerate() {
                *s *= 1.0 - (i + 1) as f32 / fade as f32;
            }
        }
        Self {
            samples,
            sample_rate: self.sample_rate,
            name: self.name.clone(),
        }
    }

    /// Built-in default cab IR (synthetic, royalty-free, generated).
    /// Small guitar-cab-like impulse: short, bright-to-dark rolloff.
    pub fn builtin_default(sr: u32) -> Self {
        let len = 512usize;
        let mut samples = vec![0.0f32; len];
        // Simple synthetic IR: decaying impulse with resonances
        for (i, sample) in samples.iter_mut().enumerate().take(len) {
            let t = i as f32 / sr as f32;
            let env = (-t * 180.0).exp();
            let env2 = (-t * 40.0).exp();
            let tone = (2.0 * std::f32::consts::PI * 120.0 * t).sin() * 0.4
                + (2.0 * std::f32::consts::PI * 800.0 * t).sin() * 0.25
                + (2.0 * std::f32::consts::PI * 2500.0 * t).sin() * 0.15 * (-t * 220.0).exp()
                + (2.0 * std::f32::consts::PI * 4500.0 * t).sin() * 0.05 * (-t * 400.0).exp();
            *sample = tone * (env * 0.7 + env2 * 0.3);
        }
        // normalize
        let peak = samples
            .iter()
            .map(|s| s.abs())
            .fold(0.0f32, f32::max)
            .max(1e-9);
        let g = 0.9 / peak;
        for s in &mut samples {
            *s *= g;
        }
        Self {
            samples,
            sample_rate: sr,
            name: "Built-in 1x12 (synthetic)".into(),
        }
    }

    pub fn resample_linear(&self, target_sr: u32) -> Self {
        if self.sample_rate == target_sr || self.samples.is_empty() {
            return self.clone();
        }
        let ratio = self.sample_rate as f64 / target_sr as f64;
        let new_len = ((self.samples.len() as f64) / ratio).round().max(1.0) as usize;
        let mut out = Vec::with_capacity(new_len);
        for i in 0..new_len {
            let src = i as f64 * ratio;
            let i0 = src.floor() as usize;
            let frac = (src - i0 as f64) as f32;
            let a = self.samples.get(i0).copied().unwrap_or(0.0);
            let b = self.samples.get(i0 + 1).copied().unwrap_or(a);
            out.push(a + (b - a) * frac);
        }
        Self {
            samples: out,
            sample_rate: target_sr,
            name: self.name.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_is_capped_before_resampling() {
        let ir = IrData {
            samples: vec![1.0; 100_000],
            sample_rate: 8_000,
            name: "low-rate".to_string(),
        };
        let (capped, truncated) = ir.capped_for_resample(MAX_IR_SAMPLES, 192_000);
        // 4096 output frames at 192 kHz need only 171 frames at 8 kHz
        // (4096 * 8000 / 192000, rounded up), so the resampler never sees the
        // ~100 MB the full source would produce at 192 kHz.
        assert_eq!(capped.samples.len(), 171);
        assert!(truncated);

        let short = IrData {
            samples: vec![0.5; 100],
            sample_rate: 8_000,
            name: "short".to_string(),
        };
        let (unchanged, truncated) = short.capped_for_resample(MAX_IR_SAMPLES, 8_000);
        assert_eq!(unchanged.samples.len(), 100);
        assert!(!truncated);
    }

    #[test]
    fn sanitized_source_keeps_the_original_tail() {
        let mut samples = vec![0.0; 8192];
        samples[6000] = 1.0;
        samples[1] = f32::NAN;
        let ir = IrData {
            samples,
            sample_rate: 48_000,
            name: "source".to_string(),
        };
        let source = ir.sanitized_source();
        assert_eq!(source.samples.len(), 8192);
        assert_eq!(source.samples[6000], 1.0);
        assert_eq!(source.samples[1], 0.0);
    }
}
