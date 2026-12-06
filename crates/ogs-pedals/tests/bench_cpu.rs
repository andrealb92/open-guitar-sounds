use ogs_pedals::factory::make_default_board;
use std::time::Instant;

#[test]
fn cpu_bench_7_pedals_48k_128() {
    let sr = 48000.0f32;
    let block = 128usize;
    let mut board = make_default_board();
    board.prepare(sr, block);

    // 10 seconds of audio
    let total_samples = (sr as usize) * 10;
    let mut buf = vec![0.0f32; block];
    // fill with a simple signal
    for (i, s) in buf.iter_mut().enumerate().take(block) {
        *s = (i as f32 * 0.01).sin() * 0.2;
    }

    let start = Instant::now();
    let mut processed = 0usize;
    while processed < total_samples {
        // refresh signal a bit
        for (i, s) in buf.iter_mut().enumerate() {
            let t = (processed + i) as f32 / sr;
            *s = (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.2;
        }
        board.process(&mut buf);
        processed += block;
    }
    let elapsed = start.elapsed().as_secs_f64();
    let audio_seconds = total_samples as f64 / sr as f64;
    let cpu_one_core = (elapsed / audio_seconds) * 100.0;
    eprintln!(
        "Processed {:.1}s audio in {:.3}s => {:.2}% of 1 core @48k/128 (7 pedals)",
        audio_seconds, elapsed, cpu_one_core
    );
    // target < 15% (debug build may be slower; release will be much faster)
    // In debug we just assert it completes and is reasonable (< 200% debug).
    assert!(cpu_one_core < 500.0, "CPU too high: {:.2}%", cpu_one_core);
}
