use crate::util::fast_tanh;

/// Antiparallel diode clipper (silicon-like) using Shockley equation solve.
/// `drive` scales input, output is clipped voltage.
#[inline]
pub fn diode_pair_clip(x: f32, drive: f32) -> f32 {
    let a = x * drive;
    // normalized Shockley-ish: soft knee around ~0.6V equivalent
    // Use Newton solve on: y + k*sinh(y/vt_n) = a
    let vt = 0.12; // normalized thermal-ish for musical response
    let k = 0.15;
    let mut y = (a / (1.0 + a.abs())).clamp(-2.0, 2.0);
    for _ in 0..5 {
        let e = (y / vt).clamp(-10.0, 10.0);
        let f = y + k * e.sinh() - a;
        let df = 1.0 + k * e.cosh() / vt;
        y -= f / df;
    }
    y
}

/// Asymmetric soft clip (TS-style): one direction clips harder.
#[inline]
pub fn asymmetric_diode_clip(x: f32, drive: f32) -> f32 {
    let a = x * drive;
    let vt_pos = 0.10;
    let vt_neg = 0.14; // slight asymmetry
    let k = 0.12;
    let mut y = (a / (1.0 + a.abs())).clamp(-2.0, 2.0);
    for _ in 0..5 {
        if y >= 0.0 {
            let e = (y / vt_pos).clamp(-10.0, 10.0);
            let f = y + k * e.sinh() - a;
            let df = 1.0 + k * e.cosh() / vt_pos;
            y -= f / df;
        } else {
            let e = (y / vt_neg).clamp(-10.0, 10.0);
            let f = y + k * e.sinh() - a;
            let df = 1.0 + k * e.cosh() / vt_neg;
            y -= f / df;
        }
    }
    y
}

/// Soft saturation for preamp stages.
#[inline]
pub fn tubeish(x: f32) -> f32 {
    fast_tanh(x * 1.2) * 0.9
}
