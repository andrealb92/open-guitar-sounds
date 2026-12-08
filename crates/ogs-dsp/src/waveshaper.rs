use crate::util::fast_tanh;

/// Solve `y + k * sinh(y / vt) = a` with Newton's method from an analytic
/// asymptotic seed so convergence is exact across the full drive range.
#[inline]
fn solve_diode(a: f32, vt: f32, k: f32) -> f32 {
    let a = a.clamp(-1.0e4, 1.0e4);
    let abs_a = a.abs();
    if abs_a < 1.0e-9 {
        return a / (1.0 + k / vt);
    }
    let small = abs_a / (1.0 + k / vt);
    let large = vt * (abs_a / k).asinh();
    let mut y = a.signum() * small.min(large);
    let inv_vt = 1.0 / vt;
    for _ in 0..4 {
        let e = (y * inv_vt).clamp(-14.0, 14.0);
        let f = y + k * e.sinh() - a;
        let df = 1.0 + k * e.cosh() * inv_vt;
        y -= f / df;
    }
    y
}

/// Antiparallel diode clipper (silicon-like) using Shockley equation solve.
/// `drive` scales input, output is clipped voltage.
#[inline]
pub fn diode_pair_clip(x: f32, drive: f32) -> f32 {
    let a = x * drive;
    // Matched k/vt = 1 gives smooth small-signal slope (0.5) and a crisp
    // silicon diode knee around ~0.35..0.55.
    solve_diode(a, 0.08, 0.08)
}

/// Asymmetric soft clip (TS-style): one polarity saturates earlier than the
/// other while keeping a matched slope through zero (no crossover kink).
#[inline]
pub fn asymmetric_diode_clip(x: f32, drive: f32) -> f32 {
    let a = x * drive;
    if a >= 0.0 {
        solve_diode(a, 0.11, 0.11)
    } else {
        solve_diode(a, 0.15, 0.15)
    }
}

/// Soft saturation for preamp stages.
#[inline]
pub fn tubeish(x: f32) -> f32 {
    fast_tanh(x * 1.2) * 0.9
}
