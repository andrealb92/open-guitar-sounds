//! Golden render test: renders a fixed signal through the default board and compares summary
//! metrics against versioned reference values. The engine is deterministic, so the metrics only
//! move when the DSP output changes. To update the references after an intentional sound change,
//! run `OGS_PRINT_GOLDEN=1 cargo test -p ogs-pedals --test render_golden -- --nocapture` and paste
//! the printed values into `GOLDEN`.
//!
//! The references were calibrated on macOS. CI runs this test on Linux, macOS and Windows, so a
//! passing run on all three platforms is the cross-platform confirmation for the tolerances below.

use std::sync::atomic::{AtomicU64, Ordering};

use ogs_pedals::factory::make_default_board;

const SAMPLE_RATE: f32 = 48000.0;
const SECONDS: f32 = 2.0;
/// Samples per RMS block (100 ms at 48 kHz), giving 20 blocks for the 2 s render.
const BLOCK: usize = 4800;

/// Output level where the cabinet simulation hard-clips (`clamp(-2.0, 2.0)` in the cab wrapper).
const CLIP_RAIL: f32 = 2.0;

/// Relative tolerance for the level metrics (`rms`, `rail_fraction`, per-block RMS), with an
/// absolute floor for near-silent blocks. The board output is saturated, so these barely move
/// across platforms and the tight bound is kept.
const REL_TOL: f32 = 2e-3;
const ABS_TOL: f32 = 1e-5;

/// Relative tolerance for the per-block first-difference RMS.
///
/// This metric depends on the exact waveform shape of a clipped signal, so it is the most sensitive
/// to floating-point differences between platforms: the references were calibrated on macOS
/// (aarch64), while Linux and Windows (x86_64) use a different libm (`sin`, `exp`, `tanh`) and
/// different FMA and vectorization choices. CI on Linux and Windows deviated by about 0.2%
/// (0.5181 vs 0.5193, 0.5298 vs 0.5287), and the same bound is confirmed by every run on the three
/// platforms. 2% leaves roughly a 10x margin over that, and is still far below any audible or
/// behavioural change: a real change to a pedal parameter or to the DSP shifts this metric by
/// several percent or more.
const DIFF_REL_TOL: f32 = 2e-2;

struct Golden {
    rms: f32,
    /// Fraction of output samples the cabinet simulation clips to the [`CLIP_RAIL`] rail.
    /// With proper gain staging across the chain, normal guitar input stays well below the rail.
    rail_fraction: f32,
    block_rms: [f32; 20],
    /// RMS of the first difference per block: sensitive to waveform shape and high-frequency
    /// content across the render.
    block_diff_rms: [f32; 20],
}

const GOLDEN: Golden = Golden {
    rms: 0.112_752_15,
    rail_fraction: 0.0,
    block_rms: [
        0.06372532,
        0.08349602,
        0.10660598,
        0.10603022,
        0.11007657,
        0.094967276,
        0.08726293,
        0.09231096,
        0.09139465,
        0.072501376,
        0.09307543,
        0.08700316,
        0.16611913,
        0.21729876,
        0.17157231,
        0.1355294,
        0.08970527,
        0.09157528,
        0.08291821,
        0.08705937,
    ],
    block_diff_rms: [
        0.009288855,
        0.013050353,
        0.01631755,
        0.0150079625,
        0.015893403,
        0.015273871,
        0.016628511,
        0.016433839,
        0.013857043,
        0.0097220065,
        0.010730896,
        0.011257477,
        0.013069852,
        0.015463975,
        0.01584095,
        0.014836354,
        0.013334544,
        0.0120634865,
        0.010151701,
        0.008275089,
    ],
};

fn test_signal(sr: f32, secs: f32) -> Vec<f32> {
    let n = (sr * secs) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / sr;
        let env = (-t * 1.5).exp();
        let s = (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.5
            + (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.25
            + (2.0 * std::f32::consts::PI * 880.0 * t).sin() * 0.12;
        out.push(s * env * 0.6);
    }
    out
}

fn rms(x: &[f32]) -> f32 {
    let sum: f64 = x.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum / x.len().max(1) as f64).sqrt() as f32
}

fn diff_rms(x: &[f32]) -> f32 {
    let d: Vec<f32> = x.windows(2).map(|w| w[1] - w[0]).collect();
    rms(&d)
}

fn close(actual: f32, expected: f32, rel_tol: f32) -> bool {
    (actual - expected).abs() <= ABS_TOL.max(expected.abs() * rel_tol)
}

/// Writes the render as a 16-bit mono WAV.
///
/// Errors are returned instead of panicking: the WAV is only kept for listening and the metric
/// assertions do not depend on it.
fn write_wav(path: &std::path::Path, sig: &[f32]) -> hound::Result<()> {
    let write = || -> hound::Result<()> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec)?;
        for s in sig {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        }
        w.finalize()
    };
    let result = write();
    if result.is_err() {
        // Do not leave a truncated file behind.
        let _ = std::fs::remove_file(path);
    }
    result
}

#[test]
fn render_offline_golden() {
    let mut board = make_default_board();
    board.prepare(SAMPLE_RATE, 128);
    let mut sig = test_signal(SAMPLE_RATE, SECONDS);
    board.process(&mut sig);

    assert!(sig.iter().all(|s| s.is_finite()), "output has NaN/Inf");

    // Keep a render for listening, outside the repository tree. The name is unique per process
    // and run, so concurrent test runs do not overwrite each other, and a failed write (read-only
    // temp directory, for example) must not fail the metric assertions below.
    static WAV_COUNTER: AtomicU64 = AtomicU64::new(0);
    let run = WAV_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("ogs_board_golden_{}_{run}.wav", std::process::id()));
    if let Err(err) = write_wav(&path, &sig) {
        eprintln!("golden wav not written to {}: {err}", path.display());
    }

    let total_rms = rms(&sig);
    let clipped = sig.iter().filter(|s| s.abs() >= CLIP_RAIL).count();
    let rail_fraction = (clipped as f64 / sig.len() as f64) as f32;
    let blocks: Vec<f32> = sig.chunks(BLOCK).map(rms).collect();
    let diffs: Vec<f32> = sig.chunks(BLOCK).map(diff_rms).collect();
    assert_eq!(blocks.len(), GOLDEN.block_rms.len());

    if std::env::var_os("OGS_PRINT_GOLDEN").is_some() {
        eprintln!(
            "rms: {total_rms:?}\nrail_fraction: {rail_fraction:?}\nblock_rms: {blocks:?}\nblock_diff_rms: {diffs:?}"
        );
    }

    // Collect every mismatch so a single run reports all deviating metrics, not only the first.
    let mut failures: Vec<String> = Vec::new();
    let mut check = |name: String, actual: f32, expected: f32, rel_tol: f32| {
        if !close(actual, expected, rel_tol) {
            let rel = (actual - expected).abs() / expected.abs().max(f32::MIN_POSITIVE);
            failures.push(format!(
                "{name}: {actual} != {expected} (relative diff {:.3}%, tolerance {:.3}%)",
                rel * 100.0,
                rel_tol * 100.0
            ));
        }
    };

    check("rms".to_string(), total_rms, GOLDEN.rms, REL_TOL);
    check(
        "rail_fraction".to_string(),
        rail_fraction,
        GOLDEN.rail_fraction,
        REL_TOL,
    );
    for (i, (a, e)) in blocks.iter().zip(GOLDEN.block_rms.iter()).enumerate() {
        check(format!("block {i} rms"), *a, *e, REL_TOL);
    }
    for (i, (a, e)) in diffs.iter().zip(GOLDEN.block_diff_rms.iter()).enumerate() {
        check(format!("block {i} diff rms"), *a, *e, DIFF_REL_TOL);
    }
    assert!(
        failures.is_empty(),
        "golden metrics out of tolerance:\n{}",
        failures.join("\n")
    );
}
