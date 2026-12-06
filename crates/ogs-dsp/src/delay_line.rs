#[derive(Debug, Clone)]
pub struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    write: usize,
}

impl DelayLine {
    /// size is rounded up to power of two.
    pub fn new(max_samples: usize) -> Self {
        let size = max_samples.max(2).next_power_of_two();
        Self {
            buf: vec![0.0; size],
            mask: size - 1,
            write: 0,
        }
    }

    pub fn reset(&mut self) {
        self.buf.fill(0.0);
        self.write = 0;
    }

    #[inline]
    pub fn push(&mut self, x: f32) {
        self.buf[self.write] = x;
        self.write = (self.write + 1) & self.mask;
    }

    /// Read sample at integer delay (0 = last written).
    #[inline]
    pub fn read_int(&self, delay: usize) -> f32 {
        let d = delay.min(self.buf.len() - 1);
        let idx = (self.write + self.buf.len() - 1 - d) & self.mask;
        self.buf[idx]
    }

    /// Read with linear interpolation. delay in samples (can be fractional).
    #[inline]
    pub fn read_linear(&self, delay: f32) -> f32 {
        let max = (self.buf.len() - 2) as f32;
        let d = delay.clamp(0.0, max);
        let i = d.floor() as usize;
        let frac = d - i as f32;
        let a = self.read_int(i);
        let b = self.read_int(i + 1);
        a + (b - a) * frac
    }

    /// Allpass-interpolated read (good for modulated delays).
    #[inline]
    pub fn read_allpass(&self, delay: f32, prev: f32) -> (f32, f32) {
        let max = (self.buf.len() - 2) as f32;
        let d = delay.clamp(1.0, max);
        let i = d.floor() as usize;
        let frac = d - i as f32;
        // allpass coeff
        let coeff = (1.0 - frac) / (1.0 + frac);
        let x = self.read_int(i);
        let y = x + coeff * (prev - self.read_int(i + 1));
        (y, y)
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}
