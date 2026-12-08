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
/// absolute floor for near-silent blocks. Level metrics vary little across platforms, so the tight
/// bound is kept.
const REL_TOL: f32 = 2e-3;
const ABS_TOL: f32 = 1e-5;

/// Relative tolerance for the per-block first-difference RMS.
///
/// This metric depends on the exact waveform shape across the chain, so it is the most sensitive
/// to floating-point differences between platforms: the references were calibrated on macOS
/// (aarch64), while Linux and Windows (x86_64) use a different libm (`sin`, `exp`, `tanh`) and
/// different FMA and vectorization choices. 2% leaves ample margin over cross-platform libm drift
/// while remaining far below any audible or behavioural change: a real change to a pedal parameter
/// or to the DSP shifts this metric by several percent or more.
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
    rms: 0.116_247_02,
    rail_fraction: 0.0,
    block_rms: [
        0.10583589,
        0.13292155,
        0.15047412,
        0.15073177,
        0.15598463,
        0.13905023,
        0.11197255,
        0.10337193,
        0.08365323,
        0.12332489,
        0.08525182,
        0.081131116,
        0.16088527,
        0.15379803,
        0.11510122,
        0.09889452,
        0.079771794,
        0.08089573,
        0.0634705,
        0.059884876,
    ],
    block_diff_rms: [
        0.015559616,
        0.019791208,
        0.025827229,
        0.02719991,
        0.029047955,
        0.027919434,
        0.025895663,
        0.022142535,
        0.015028178,
        0.01788934,
        0.016761456,
        0.016179161,
        0.021624736,
        0.021363983,
        0.021994255,
        0.018744525,
        0.019517766,
        0.016451579,
        0.013245716,
        0.011550375,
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
