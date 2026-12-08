//! Plucked string model (extended Karplus-Strong).
//!
//! A recirculating delay line, one period long, holds the string shape. Each
//! pass goes through a symmetric 3-tap FIR lowpass (exact 1.0-sample group
//! delay), a one-sample offset between the write and the read, and a loss gain
//! set from the wanted decay time. The fractional read delay makes the whole
//! loop exactly one period long. A pluck fills the loop with two-pole smoothed
//! noise shaped by pick-position and magnetic-pickup comb filters.
//!
//! [`PluckedString::prepare`] allocates the loop once. Everything else is
//! allocation free and safe to call on the audio thread.

/// Lowest supported fundamental, in Hz. Leaves room below drop-D (73.4 Hz).
pub const MIN_FREQ_HZ: f32 = 60.0;

/// Pick position as a fraction of the string length, measured from the bridge.
const PICK_POSITION: f32 = 0.14;
/// Magnetic pickup position as a fraction of the string length (neck/middle sweet spot).
const PICKUP_POSITION: f32 = 0.24;

/// Small, fast, deterministic noise source (xorshift32).
#[derive(Debug, Clone, Copy)]
pub struct Noise {
    state: u32,
}

impl Noise {
    /// A zero seed would lock xorshift at zero, so it is replaced.
    pub fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9 } else { seed },
        }
    }

    /// Next value, uniform in `[-1, 1)`.
    #[inline]
    pub fn next_bipolar(&mut self) -> f32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        // Top 24 bits give an exact f32 in [0, 1).
        (x >> 8) as f32 * (1.0 / 16_777_216.0) * 2.0 - 1.0
    }
}

/// How a pluck is played: decay time and pick brightness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PluckStyle {
    /// Time to fall 60 dB, in seconds, at the low E (82.4 Hz). Higher notes
    /// decay a little faster.
    pub t60: f32,
    /// Pick brightness in `[0, 1]`: 1 is a bright pick attack, 0 a dull thumb.
    pub brightness: f32,
}

/// One string. Plucks can be scheduled a few samples ahead, which is how a
/// strum spreads its notes.
#[derive(Debug, Clone)]
pub struct PluckedString {
    buf: Vec<f32>,
    write: usize,
    /// Fractional read delay, in samples: one period minus the 1-sample symmetric
    /// loop filter delay and the 1-sample offset between write and read.
    delay: f32,
    loss: f32,
    /// Symmetric 3-tap FIR damping weight in `[0, 1]` (exact 1.0-sample group delay).
    damp_weight: f32,
    last1: f32,
    last2: f32,
    sample_rate: f32,
    freq: f32,
    pending: Option<PendingPluck>,
}

#[derive(Debug, Clone, Copy)]
struct PendingPluck {
    countdown: u32,
    freq: f32,
    velocity: f32,
    style: PluckStyle,
}

impl Default for PluckedString {
    fn default() -> Self {
        Self::new()
    }
}

impl PluckedString {
    /// An unprepared string is silent until [`Self::prepare`] runs.
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            write: 0,
            delay: 0.0,
            loss: 0.0,
            damp_weight: 0.65,
            last1: 0.0,
            last2: 0.0,
            sample_rate: 48_000.0,
            freq: 0.0,
            pending: None,
        }
    }

    /// Allocates the loop for `sample_rate`. Not real-time safe.
    pub fn prepare(&mut self, sample_rate: f32) {
        let sr = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        self.sample_rate = sr;
        let len = (sr / MIN_FREQ_HZ).ceil() as usize + 6;
        self.buf = vec![0.0; len];
        self.reset();
    }

    /// Silences the string and drops a scheduled pluck.
    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.write = 0;
        self.delay = 0.0;
        self.loss = 0.0;
        self.damp_weight = 0.65;
        self.last1 = 0.0;
        self.last2 = 0.0;
        self.freq = 0.0;
        self.pending = None;
    }

    /// Plucks the string `delay_samples` from now. Replaces a pluck that is
    /// still waiting.
    pub fn schedule(&mut self, delay_samples: u32, freq: f32, velocity: f32, style: PluckStyle) {
        self.pending = Some(PendingPluck {
            countdown: delay_samples,
            freq,
            velocity,
            style,
        });
    }

    /// Mutes the string over about `t60` seconds and drops a waiting pluck.
    pub fn damp(&mut self, t60: f32) {
        self.pending = None;
        if self.freq > 0.0 {
            self.loss = self.loss.min(loop_gain(self.freq, t60));
        }
    }

    /// Plucks now. `noise` supplies the excitation, so a fixed seed renders the
    /// same audio every time.
    pub fn pluck(&mut self, freq: f32, velocity: f32, style: PluckStyle, noise: &mut Noise) {
        if self.buf.len() < 6 || !freq.is_finite() || freq <= 0.0 {
            return;
        }
        let max_delay = (self.buf.len() - 4) as f32;
        let freq = freq.max(self.sample_rate / max_delay);
        self.freq = freq;
        // Total loop delay = fractional read `delay` + 1.0 (write-to-read) + 1.0 (symmetric 3-tap FIR).
        self.delay = (self.sample_rate / freq - 2.0).clamp(1.0, max_delay);
        let t60 = style.t60.max(0.005) * (82.4 / freq).powf(0.25);
        self.loss = loop_gain(freq, t60);
        // Stronger HF damping on palm mutes and wound bass strings, lighter on plain treble strings.
        let bright = style.brightness.clamp(0.0, 1.0);
        let string_warmth = (180.0 / freq).clamp(0.45, 1.0);
        self.damp_weight = ((1.0 - 0.55 * bright) * string_warmth + 0.25).clamp(0.2, 0.98);
        self.last1 = 0.0;
        self.last2 = 0.0;

        // Fill one period behind the write head with two-pole smoothed pick excitation.
        let period = (self.delay.ceil() as usize + 3).min(self.buf.len() - 1);
        let velocity = if velocity.is_finite() {
            velocity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let brightness = (bright * (0.55 + 0.45 * velocity)).clamp(0.0, 1.0);
        let smooth = 0.96 - 0.68 * brightness;
        let len = self.buf.len();
        let mut lp1 = 0.0;
        let mut lp2 = 0.0;
        let mut mean = 0.0;
        for i in 0..period {
            lp1 += (noise.next_bipolar() - lp1) * (1.0 - smooth);
            lp2 += (lp1 - lp2) * (1.0 - smooth * 0.85);
            let idx = (self.write + len - period + i) % len;
            // Blend softly with a fraction of residual string motion so re-strums never click.
            let prev = self.buf[idx] * 0.18;
            let v = lp2 + prev;
            self.buf[idx] = v;
            mean += v;
        }
        mean /= period as f32;

        // Pick position comb: subtract a delayed copy. Walk backwards so each
        // read still sees the unmodified sample.
        let pick_offset = ((period as f32 * PICK_POSITION) as usize).max(1);
        for i in (0..period).rev() {
            let idx = (self.write + len - period + i) % len;
            let earlier = if i >= pick_offset {
                self.buf[(self.write + len - period + i - pick_offset) % len] - mean
            } else {
                0.0
            };
            self.buf[idx] = self.buf[idx] - mean - earlier;
        }

        // Magnetic pickup aperture & position comb: adds authentic electric guitar
        // hollow woody midrange character.
        let pickup_offset = ((period as f32 * PICKUP_POSITION) as usize).max(1);
        let mut peak = 0.0f32;
        for i in (0..period).rev() {
            let idx = (self.write + len - period + i) % len;
            let earlier = if i >= pickup_offset {
                self.buf[(self.write + len - period + i - pickup_offset) % len]
            } else {
                0.0
            };
            let v = self.buf[idx] - 0.55 * earlier;
            self.buf[idx] = v;
            peak = peak.max(v.abs());
        }

        // Gentle short attack taper on the very start of the period to avoid hard pick clicks.
        let max_ramp = (period / 4 + 1).max(1);
        let ramp = ((self.sample_rate * 0.0008) as usize).clamp(1, max_ramp);
        if peak > 0.0 {
            let scale = velocity / peak;
            for i in 0..period {
                let idx = (self.write + len - period + i) % len;
                let env = if i < ramp {
                    (i + 1) as f32 / ramp as f32
                } else {
                    1.0
                };
                self.buf[idx] *= scale * env;
            }
        }
    }

    /// Renders one sample.
    #[inline]
    pub fn tick(&mut self, noise: &mut Noise) -> f32 {
        if let Some(p) = self.pending.as_mut() {
            if p.countdown == 0 {
                let p = *p;
                self.pending = None;
                self.pluck(p.freq, p.velocity, p.style, noise);
            } else {
                p.countdown -= 1;
            }
        }
        let len = self.buf.len();
        if len < 6 || self.freq <= 0.0 {
            return 0.0;
        }
        let d = self.delay;
        let i = d.floor() as usize;
        let frac = d - i as f32;
        let a = self.buf[(self.write + len - 1 - i) % len];
        let b = self.buf[(self.write + len - 2 - i) % len];
        let out = a + (b - a) * frac;
        // Symmetric 3-tap FIR lowpass: exact 1.0-sample group delay at all frequencies.
        let w = 0.25 * self.damp_weight;
        let filtered = w * out + (1.0 - 2.0 * w) * self.last1 + w * self.last2;
        let fed = self.loss * filtered;
        self.last2 = self.last1;
        self.last1 = out;
        // Flush denormals once the string has died out.
        self.buf[self.write] = if fed.abs() < 1.0e-20 { 0.0 } else { fed };
        self.write = (self.write + 1) % len;
        out
    }
}

/// Loss per loop pass so the string falls 60 dB in `t60` seconds.
fn loop_gain(freq: f32, t60: f32) -> f32 {
    let t60 = t60.max(0.001);
    10f32.powf(-3.0 / (t60 * freq)).clamp(0.0, 0.99999)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: PluckStyle = PluckStyle {
        t60: 3.0,
        brightness: 0.8,
    };

    fn render(s: &mut PluckedString, noise: &mut Noise, n: usize) -> Vec<f32> {
        (0..n).map(|_| s.tick(noise)).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    fn autocorrelation(x: &[f32], lag: usize) -> f32 {
        x.iter().zip(&x[lag..]).map(|(a, b)| a * b).sum()
    }

    /// Period estimate from the autocorrelation peak, refined between samples
    /// with a parabola through the peak and its neighbours.
    fn period_samples(x: &[f32], min_lag: usize, max_lag: usize) -> f32 {
        let best = (min_lag..max_lag)
            .max_by(|&a, &b| autocorrelation(x, a).total_cmp(&autocorrelation(x, b)))
            .unwrap();
        let (l, c, r) = (
            autocorrelation(x, best - 1),
            autocorrelation(x, best),
            autocorrelation(x, best + 1),
        );
        let denom = l - 2.0 * c + r;
        let shift = if denom.abs() > f32::EPSILON {
            0.5 * (l - r) / denom
        } else {
            0.0
        };
        best as f32 + shift.clamp(-0.5, 0.5)
    }

    fn measured_period(freq: f32, sr: f32) -> f32 {
        let mut s = PluckedString::new();
        s.prepare(sr);
        let mut n = Noise::new(3);
        s.pluck(freq, 1.0, OPEN, &mut n);
        let out = render(&mut s, &mut n, 16_384);
        let expected = sr / freq;
        period_samples(
            &out[4096..],
            (expected * 0.8) as usize,
            (expected * 1.2) as usize + 2,
        )
    }

    #[test]
    fn integer_periods_are_exact() {
        // 48 kHz divided by these is a whole number of samples, so the loop
        // needs no interpolation and the peak must land exactly on it.
        for freq in [80.0, 120.0, 200.0, 400.0] {
            let period = measured_period(freq, 48_000.0);
            assert_eq!(period.round(), 48_000.0 / freq, "freq {freq}");
        }
    }

    #[test]
    fn tuning_is_within_two_cents() {
        // Open strings and frets used by the patterns, at common host rates.
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            for freq in [82.41, 110.0, 146.83, 196.0, 329.63, 523.25] {
                let period = measured_period(freq, sr);
                let cents = 1200.0 * ((sr / period) / freq).log2();
                assert!(cents.abs() < 2.0, "{freq} Hz at {sr}: {cents:.2} cents");
            }
        }
    }

    #[test]
    fn short_t60_decays_faster() {
        let sr = 48_000.0;
        let mut long = PluckedString::new();
        let mut short = PluckedString::new();
        long.prepare(sr);
        short.prepare(sr);
        let mut n1 = Noise::new(5);
        let mut n2 = Noise::new(5);
        long.pluck(110.0, 1.0, OPEN, &mut n1);
        short.pluck(
            110.0,
            1.0,
            PluckStyle {
                t60: 0.2,
                brightness: 0.4,
            },
            &mut n2,
        );
        let a = render(&mut long, &mut n1, 24_000);
        let b = render(&mut short, &mut n2, 24_000);
        assert!(rms(&b[12_000..]) < rms(&a[12_000..]) * 0.05);
    }

    #[test]
    fn damp_silences_a_ringing_string() {
        let sr = 48_000.0;
        let mut s = PluckedString::new();
        s.prepare(sr);
        let mut n = Noise::new(9);
        s.pluck(196.0, 1.0, OPEN, &mut n);
        render(&mut s, &mut n, 4800);
        s.damp(0.03);
        let tail = render(&mut s, &mut n, 9600);
        assert!(rms(&tail[4800..]) < 1.0e-3);
    }

    #[test]
    fn scheduled_pluck_waits_for_its_countdown() {
        let mut s = PluckedString::new();
        s.prepare(48_000.0);
        let mut n = Noise::new(11);
        s.schedule(100, 220.0, 1.0, OPEN);
        let out = render(&mut s, &mut n, 400);
        assert!(out[..100].iter().all(|v| *v == 0.0));
        assert!(out[100..].iter().any(|v| *v != 0.0));
    }

    #[test]
    fn same_seed_renders_the_same_audio() {
        let run = || {
            let mut s = PluckedString::new();
            s.prepare(48_000.0);
            let mut n = Noise::new(42);
            s.pluck(146.8, 0.8, OPEN, &mut n);
            render(&mut s, &mut n, 2048)
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn noise_stays_in_range() {
        let mut n = Noise::new(0);
        for _ in 0..10_000 {
            let v = n.next_bipolar();
            assert!((-1.0..1.0).contains(&v));
        }
    }

    #[test]
    fn high_frequency_and_low_sample_rate_plucks_never_panic() {
        for (sr, freq) in [
            (8_000.0, 880.0),
            (8_000.0, 2_500.0),
            (48_000.0, 6_000.0),
            (48_000.0, 20_000.0),
        ] {
            let mut s = PluckedString::new();
            s.prepare(sr);
            let mut n = Noise::new(7);
            s.pluck(freq, 1.0, OPEN, &mut n);
            let out = render(&mut s, &mut n, 512);
            assert!(
                out.iter().all(|v| v.is_finite()),
                "non-finite output at sr={sr}, freq={freq}"
            );
        }
    }
}
