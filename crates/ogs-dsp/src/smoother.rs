//! Per-sample parameter smoothing.
//!
//! Parameters such as gains and delay levels are applied once per sample. When
//! the value changes between blocks, `Smoother` glides it towards the new
//! target instead of jumping, which removes the zipper noise and clicks an
//! instant write produces.
//!
//! The glide is a one-pole filter: the value moves about 63% of the way to the
//! target in the configured time constant. The residue below an inaudible
//! threshold is snapped to the target so the value settles exactly, and an
//! optional per-sample step limit can bound how fast a parameter (for example a
//! delay time in samples) is allowed to move.
//!
//! The state is kept in `f64` while the API is `f32`. A delay time is measured
//! in tens of thousands of samples, and at that magnitude an `f32` one-pole
//! step near the target is smaller than one ULP: the value would stop moving
//! just outside the snap threshold and never settle. The wider state keeps the
//! glide converging for any reachable target.
//!
//! Fixed size, no allocation: safe to run on the audio thread.

/// Relative residue below which the value snaps to the target.
const SNAP_EPSILON: f64 = 1e-4;

/// One-pole smoother for a single `f32` parameter.
#[derive(Debug, Clone)]
pub struct Smoother {
    current: f64,
    target: f64,
    coeff: f64,
    max_step: f64,
    settled: bool,
}

impl Smoother {
    /// Creates a smoother already resting on `value`.
    pub fn new(value: f32) -> Self {
        Self {
            current: value as f64,
            target: value as f64,
            // Until a sample rate is known the value is applied instantly.
            coeff: 1.0,
            max_step: f64::INFINITY,
            settled: true,
        }
    }

    /// Sets the one-pole time constant in milliseconds for `sample_rate`.
    ///
    /// Invalid arguments fall back to instant changes instead of producing a
    /// NaN coefficient.
    pub fn set_time_ms(&mut self, sample_rate: f32, ms: f32) {
        if sample_rate.is_finite() && sample_rate > 0.0 && ms.is_finite() && ms > 0.0 {
            let tau_samples = ms as f64 * 0.001 * sample_rate as f64;
            self.coeff = (1.0 - (-1.0 / tau_samples).exp()).clamp(0.0, 1.0);
        } else {
            self.coeff = 1.0;
        }
    }

    /// Bounds how much the value may move in one sample.
    ///
    /// Used for parameters measured in samples (delay time): without a limit a
    /// distant target would move the delay read pointer by many samples per
    /// sample and produce a click instead of a glide. Non-finite or
    /// non-positive values disable the limit.
    pub fn set_max_step_per_sample(&mut self, max_step: f32) {
        self.max_step = if max_step.is_finite() && max_step > 0.0 {
            max_step as f64
        } else {
            f64::INFINITY
        };
    }

    /// Sets the value the smoother should glide towards.
    ///
    /// A non-finite target is ignored so a bad host parameter cannot poison the
    /// audio path with NaN. A target equal to the current value settles
    /// immediately instead of leaving an empty glide pending.
    pub fn set_target(&mut self, value: f32) {
        if !value.is_finite() || value.to_bits() == (self.target as f32).to_bits() {
            return;
        }
        self.target = value as f64;
        self.settled = self.current == self.target;
    }

    /// Jumps to `value` and stops smoothing.
    ///
    /// Used on `prepare` and `reset` so a fresh or reset board starts on its
    /// parameters instead of gliding from stale state.
    pub fn reset(&mut self, value: f32) {
        if !value.is_finite() {
            return;
        }
        self.current = value as f64;
        self.target = value as f64;
        self.settled = true;
    }

    /// Jumps to the current target and stops smoothing.
    ///
    /// Intended for tests and callers that explicitly apply a value at once
    /// (for example a preset load); the audio path uses [`Smoother::next`].
    pub fn snap(&mut self) -> f32 {
        self.current = self.target;
        self.settled = true;
        self.current as f32
    }

    /// Advances one sample towards the target and returns the new value.
    ///
    /// Deliberately not `Iterator`: it needs no item and always yields a value.
    #[allow(clippy::should_implement_trait)]
    #[inline]
    pub fn next(&mut self) -> f32 {
        if self.settled {
            return self.current as f32;
        }
        let diff = self.target - self.current;
        // The snap must not be larger than the step limit, or a large
        // sample-domain parameter (a delay time of tens of thousands of
        // samples) would jump past its bound right at the end of the glide.
        let snap_below = (SNAP_EPSILON * self.target.abs().max(1.0)).min(self.max_step);
        // A coefficient of 1 (no sample rate configured yet) is a hard target,
        // but it still respects the step limit: without this the `next` bound
        // below would be bypassed and an unconfigured smoother could jump.
        let step = (self.coeff * diff).clamp(-self.max_step, self.max_step);
        if step.abs() >= diff.abs() || diff.abs() <= snap_below {
            self.current = self.target;
            self.settled = true;
        } else {
            self.current += step;
        }
        self.current as f32
    }

    /// Whether the value already sits on its target.
    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// Value currently produced by [`Smoother::next`].
    pub fn current(&self) -> f32 {
        self.current as f32
    }

    /// Value the smoother is gliding towards.
    ///
    /// Mostly useful for tests and diagnostics; the audio path only needs
    /// [`Smoother::next`].
    pub fn target(&self) -> f32 {
        self.target as f32
    }
}

impl Default for Smoother {
    fn default() -> Self {
        Self::new(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_starts_near_the_old_value_and_converges_monotonically() {
        const SR: f32 = 48_000.0;
        let mut s = Smoother::new(0.0);
        s.set_time_ms(SR, 10.0);
        s.set_target(1.0);

        let first = s.next();
        // One sample of a 10 ms one-pole moves ~0.2% of the distance: the first
        // output must stay close to the old value (no click).
        assert!(first > 0.0);
        assert!(first < 0.01, "first sample jumped: {first}");

        let mut prev = first;
        for i in 1..2000 {
            let v = s.next();
            assert!(v.is_finite(), "NaN/Inf at sample {i}");
            assert!(v > prev, "not monotonic at sample {i}: {prev} -> {v}");
            assert!(v <= 1.0, "overshoot at sample {i}: {v}");
            prev = v;
        }
        // After ~4 time constants the value is most of the way there but the
        // tail is still gliding, not snapped.
        assert!(prev > 0.98 && prev < 0.9999, "unexpected value: {prev}");
        assert!(!s.is_settled());

        // The tail snaps instead of approaching forever.
        let mut guard = 0;
        while !s.is_settled() {
            let v = s.next();
            assert!(v.is_finite() && v <= 1.0);
            guard += 1;
            assert!(guard < 480_000, "smoother never settled");
        }
        assert_eq!(s.next(), 1.0);
    }

    #[test]
    fn reset_and_snap_jump_to_the_target() {
        let mut s = Smoother::new(0.0);
        s.set_time_ms(48_000.0, 20.0);
        s.set_target(4.0);
        assert!(s.next() < 0.1);

        s.reset(2.0);
        assert!(s.is_settled());
        assert_eq!(s.next(), 2.0);

        s.set_target(8.0);
        assert!(!s.is_settled());
        assert_eq!(s.snap(), 8.0);
        assert!(s.is_settled());
        assert_eq!(s.next(), 8.0);
    }

    #[test]
    fn longer_time_constant_moves_slower() {
        let mut fast = Smoother::new(0.0);
        fast.set_time_ms(48_000.0, 10.0);
        fast.set_target(1.0);
        let mut slow = Smoother::new(0.0);
        slow.set_time_ms(48_000.0, 40.0);
        slow.set_target(1.0);

        assert!(fast.next() > slow.next());
    }

    #[test]
    fn max_step_bounds_a_sample_measured_parameter() {
        let mut s = Smoother::new(0.0);
        s.set_time_ms(48_000.0, 10.0);
        s.set_max_step_per_sample(0.5);
        s.set_target(1000.0);

        let mut prev = s.current();
        let mut guard = 0;
        while !s.is_settled() {
            let v = s.next();
            assert!(
                (v - prev).abs() <= 0.5 + 1e-3,
                "step too large: {prev} -> {v}"
            );
            assert!(v.is_finite());
            prev = v;
            guard += 1;
            assert!(guard < 20_000, "smoother never settled");
        }
        assert_eq!(s.current(), 1000.0);
    }

    #[test]
    fn max_step_holds_for_large_sample_domains() {
        // A delay time is tens of thousands of samples. An f32 one-pole stalls
        // near such a target (a step smaller than one ULP never changes the
        // value), so the glide must still settle exactly and keep the bound.
        for (sr, target) in [(48_000.0, 38_400.0), (96_000.0, 76_800.0)] {
            let mut s = Smoother::new(0.0);
            s.set_time_ms(sr, 20.0);
            s.set_max_step_per_sample(0.5);
            s.set_target(target);

            let mut prev = s.current();
            let mut guard = 0;
            loop {
                let v = s.next();
                assert!(v.is_finite(), "sr {sr}: NaN/Inf after {guard} samples");
                assert!(
                    (v - prev).abs() <= 0.5 + 1e-3,
                    "sr {sr}: step {} after {guard} samples",
                    v - prev
                );
                prev = v;
                if s.is_settled() {
                    break;
                }
                guard += 1;
                assert!(guard < 1_000_000, "sr {sr}: smoother never settled");
            }
            assert_eq!(s.current().to_bits(), target.to_bits(), "sr {sr}");
            assert_eq!(s.next().to_bits(), target.to_bits(), "sr {sr}");
        }
    }

    #[test]
    fn instant_coefficient_still_respects_the_step_limit() {
        // No sample rate configured: coeff is 1.0, so the smoother has no
        // one-pole glide, but the explicit step limit must still hold.
        let mut s = Smoother::new(0.0);
        s.set_max_step_per_sample(0.5);
        s.set_target(4.0);

        let mut prev = s.current();
        let mut calls = 0;
        while !s.is_settled() {
            let v = s.next();
            assert!(
                (v - prev).abs() <= 0.5 + 1e-6,
                "step too large: {prev} -> {v}"
            );
            prev = v;
            calls += 1;
            assert!(calls < 100, "smoother never settled");
        }
        assert_eq!(calls, 8);
        assert_eq!(s.current(), 4.0);

        // Without the limit the same smoother applies the target at once.
        let mut instant = Smoother::new(0.0);
        instant.set_target(4.0);
        assert_eq!(instant.next(), 4.0);
        assert!(instant.is_settled());
    }

    #[test]
    fn target_equal_to_current_settles_immediately() {
        let mut s = Smoother::new(2.0);
        s.set_time_ms(48_000.0, 10.0);
        s.set_target(4.0);
        assert!(!s.is_settled());

        // Nothing to glide: the target is already the current value.
        s.set_target(2.0);
        assert!(s.is_settled());
        assert_eq!(s.next(), 2.0);
    }

    #[test]
    fn non_finite_target_and_arguments_are_ignored() {
        let mut s = Smoother::new(1.0);
        s.set_time_ms(f32::NAN, 10.0);
        s.set_time_ms(48_000.0, -5.0);
        s.set_target(f32::NAN);
        s.set_target(f32::INFINITY);
        assert_eq!(s.next(), 1.0);

        s.reset(f32::NAN);
        assert_eq!(s.current(), 1.0);
    }
}
