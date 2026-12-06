//! Golden render test: renders a fixed signal through the default board and compares summary
//! metrics against versioned reference values. The engine is deterministic, so the metrics only
//! move when the DSP output changes. To update the references after an intentional sound change,
//! run `OGS_PRINT_GOLDEN=1 cargo test -p ogs-pedals --test render_golden -- --nocapture` and paste
//! the printed values into `GOLDEN`.

use ogs_pedals::factory::make_default_board;

const SAMPLE_RATE: f32 = 48000.0;
const SECONDS: f32 = 2.0;
/// Samples per RMS block (100 ms at 48 kHz), giving 20 blocks for the 2 s render.
const BLOCK: usize = 4800;

/// Relative tolerance, with an absolute floor for near-silent blocks.
const REL_TOL: f32 = 2e-3;
const ABS_TOL: f32 = 1e-5;

struct Golden {
    rms: f32,
    peak: f32,
    block_rms: [f32; 20],
    /// RMS of the first difference per block: sensitive to waveform shape even when the board
    /// output is saturated and plain RMS barely moves.
    block_diff_rms: [f32; 20],
}

const GOLDEN: Golden = Golden {
    rms: 1.964829,
    peak: 2.0,
    block_rms: [
        1.9563034, 1.973537, 1.9658192, 1.9493021, 1.96917, 1.9576983, 1.9713012, 1.9582188,
        1.966884, 1.971321, 1.9589921, 1.9767878, 1.9514557, 1.9650536, 1.9724394, 1.9603728,
        1.974949, 1.9569731, 1.96854, 1.971144,
    ],
    block_diff_rms: [
        0.55262804, 0.56904864, 0.59198123, 0.5669612, 0.5414459, 0.55118734, 0.53002805,
        0.5627619, 0.56107575, 0.51929885, 0.57112366, 0.5386402, 0.5842006, 0.5599931, 0.5287079,
        0.55616987, 0.5341285, 0.5861396, 0.585416, 0.5229899,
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

fn close(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= ABS_TOL.max(expected.abs() * REL_TOL)
}

fn write_wav(path: &std::path::Path, sig: &[f32]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).expect("create wav in temp dir");
    for s in sig {
        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)
            .expect("write sample");
    }
    w.finalize().expect("finalize wav");
}

#[test]
fn render_offline_golden() {
    let mut board = make_default_board();
    board.prepare(SAMPLE_RATE, 128);
    let mut sig = test_signal(SAMPLE_RATE, SECONDS);
    board.process(&mut sig);

    assert!(sig.iter().all(|s| s.is_finite()), "output has NaN/Inf");

    // Keep a render for listening, outside the repository tree.
    let path = std::env::temp_dir().join("ogs_board_golden.wav");
    write_wav(&path, &sig);

    let total_rms = rms(&sig);
    let peak = sig.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let blocks: Vec<f32> = sig.chunks(BLOCK).map(rms).collect();
    let diffs: Vec<f32> = sig.chunks(BLOCK).map(diff_rms).collect();
    assert_eq!(blocks.len(), GOLDEN.block_rms.len());

    if std::env::var_os("OGS_PRINT_GOLDEN").is_some() {
        eprintln!(
            "rms: {total_rms:?}\npeak: {peak:?}\nblock_rms: {blocks:?}\nblock_diff_rms: {diffs:?}"
        );
    }

    assert!(
        close(total_rms, GOLDEN.rms),
        "rms {total_rms} != {}",
        GOLDEN.rms
    );
    assert!(close(peak, GOLDEN.peak), "peak {peak} != {}", GOLDEN.peak);
    for (i, (a, e)) in blocks.iter().zip(GOLDEN.block_rms.iter()).enumerate() {
        assert!(close(*a, *e), "block {i} rms {a} != {e}");
    }
    for (i, (a, e)) in diffs.iter().zip(GOLDEN.block_diff_rms.iter()).enumerate() {
        assert!(close(*a, *e), "block {i} diff rms {a} != {e}");
    }
}
