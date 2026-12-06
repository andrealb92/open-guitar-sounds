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
    pub fn sanitized(&self, max_len: usize) -> Self {
        let mut samples: Vec<f32> = self
            .samples
            .iter()
            .take(max_len)
            .map(|s| if s.is_finite() { *s } else { 0.0 })
            .collect();
        if self.samples.len() > max_len {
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
