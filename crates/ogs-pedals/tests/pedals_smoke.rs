use ogs_core::pedal::Pedal;
use ogs_core::PEDAL_KINDS;
use ogs_pedals::amber_distortion::AmberDistortion;
use ogs_pedals::factory::make_default_board;
use ogs_pedals::green_overdrive::GreenOverdrive;

fn test_signal(sr: f32, secs: f32) -> Vec<f32> {
    let n = (sr * secs) as usize;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / sr;
        let env = (-t * 2.0).exp();
        let s = (2.0 * std::f32::consts::PI * 220.0 * t).sin() * 0.5
            + (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.25
            + (2.0 * std::f32::consts::PI * 880.0 * t).sin() * 0.12;
        out.push(s * env * 0.6);
    }
    out
}

fn rms(buf: &[f32]) -> f32 {
    (buf.iter().map(|s| s * s).sum::<f32>() / buf.len().max(1) as f32).sqrt()
}

/// Slot i in the runtime board must implement the pedal kind at canonical
/// index i. A role swap that forgets to reorder either side shows up here.
#[test]
fn canonical_slot_matches_pedal_kind() {
    let board = make_default_board();
    assert_eq!(board.pedals.len(), PEDAL_KINDS.len());
    for (i, pedal) in board.pedals.iter().enumerate() {
        assert_eq!(
            pedal.meta().id,
            PEDAL_KINDS[i].id(),
            "slot {i} runs {} but canonical kind is {}",
            pedal.meta().id,
            PEDAL_KINDS[i].id()
        );
    }
}

#[test]
fn green_overdrive_accepts_legacy_dist_alias() {
    let mut od = GreenOverdrive::default();
    od.set_param("dist", 0.8);
    assert_eq!(od.get_param("dist"), 0.8);
    assert_eq!(od.get_param("drive"), 0.8);
    od.set_param("drive", 0.3);
    assert_eq!(od.get_param("dist"), 0.3);
}

#[test]
fn amber_distortion_accepts_legacy_drive_alias() {
    let mut ds = AmberDistortion::default();
    ds.set_param("drive", 0.9);
    assert_eq!(ds.get_param("drive"), 0.9);
    assert_eq!(ds.get_param("dist"), 0.9);
    ds.set_param("dist", 0.2);
    assert_eq!(ds.get_param("drive"), 0.2);
}

#[test]
fn legacy_preset_ids_and_params_reach_pedals() {
    use ogs_core::board::{Board, BoardSlot};

    let mut board = Board {
        slots: Vec::new(),
        input_gain_db: 0.0,
        output_gain_db: 0.0,
    };
    let mut green = BoardSlot::new(ogs_core::PedalKind::from_id("green-distortion").unwrap());
    green.set("dist", 0.7);
    green.set("tone", 0.2);
    green.set("level", 0.9);
    let mut amber = BoardSlot::new(ogs_core::PedalKind::from_id("amber-screamer").unwrap());
    amber.set("drive", 0.6);
    amber.set("tone", 0.3);
    amber.set("level", 0.8);
    board.slots.push(green);
    board.slots.push(amber);

    let mut runtime = make_default_board();
    runtime.prepare(48000.0, 128);
    runtime.sync_from_board(&board);

    let od = runtime.pedal_mut(0).unwrap();
    assert!((od.get_param("drive") - 0.7).abs() < 1e-6);
    assert!((od.get_param("tone") - 0.2).abs() < 1e-6);
    assert!((od.get_param("level") - 0.9).abs() < 1e-6);

    let ds = runtime.pedal_mut(1).unwrap();
    assert!((ds.get_param("dist") - 0.6).abs() < 1e-6);
    assert!((ds.get_param("tone") - 0.3).abs() < 1e-6);
    assert!((ds.get_param("level") - 0.8).abs() < 1e-6);
}

#[test]
fn each_pedal_processes_signal() {
    let sr = 48000.0;
    let mut board = make_default_board();
    for p in &mut board.pedals {
        p.prepare(sr, 128);
        p.reset();
    }
    for p in board.pedals.iter_mut() {
        let name = p.meta().id;
        let mut sig = test_signal(sr, 0.5);
        p.process(&mut sig);
        assert!(sig.iter().all(|v| v.is_finite()), "{name} produced NaN/inf");
        let r = rms(&sig);
        assert!(r > 1e-5, "{name} output too quiet rms={r}");
        assert!(r < 5.0, "{name} output too hot rms={r}");
        eprintln!("{name} rms={r:.4}");
    }
}

#[test]
fn board_chain_runs() {
    let sr = 48000.0;
    let mut board = make_default_board();
    board.prepare(sr, 128);
    let mut sig = test_signal(sr, 1.0);
    board.process(&mut sig);
    assert!(sig.iter().all(|v| v.is_finite()));
    assert!(rms(&sig) > 1e-5);
}

#[test]
fn deterministic_render() {
    let sr = 48000.0;
    let mut b1 = make_default_board();
    let mut b2 = make_default_board();
    b1.prepare(sr, 128);
    b2.prepare(sr, 128);
    let mut s1 = test_signal(sr, 0.25);
    let mut s2 = s1.clone();
    b1.process(&mut s1);
    b2.process(&mut s2);
    // identical
    for (a, b) in s1.iter().zip(s2.iter()) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
}

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

fn diff_rms(a: &[f32], b: &[f32]) -> f32 {
    let sum: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(&x, &y)| {
            let d = (x - y) as f64;
            d * d
        })
        .sum();
    (sum / a.len().max(1) as f64).sqrt() as f32
}

/// Guitar-like multi-harmonic chord test input at realistic DI level (~-12 dBFS).
fn chord_signal(sr: f32, secs: f32) -> Vec<f32> {
    let n = (sr * secs) as usize;
    let freqs = [
        110.0f32, 164.81, 220.0, 277.18, 329.63, 659.25, 1318.5, 2637.0,
    ];
    let weights = [0.28f32, 0.22, 0.20, 0.14, 0.12, 0.08, 0.05, 0.03];
    (0..n)
        .map(|i| {
            let t = i as f32 / sr;
            let env = (-t * 2.5).exp();
            let s: f32 = freqs
                .iter()
                .zip(weights.iter())
                .map(|(&f, &w)| (2.0 * std::f32::consts::PI * f * t).sin() * w)
                .sum();
            s * env * 0.45
        })
        .collect()
}

#[test]
fn every_pedal_stays_unclipped_at_guitar_level() {
    let sr = 48_000.0;
    let mut board = make_default_board();
    board.prepare(sr, 256);
    for pedal in &mut board.pedals {
        let name = pedal.meta().id;
        let mut sig = chord_signal(sr, 0.5);
        pedal.process(&mut sig);
        let p = peak(&sig);
        let r = rms(&sig);
        assert!(
            p < 1.2,
            "{name} peak {p:.3} hit or approached the hard clamp at guitar DI level"
        );
        assert!(
            r > 0.02 && r < 0.6,
            "{name} rms {r:.4} out of balanced unity range"
        );
    }
}

#[test]
fn knobs_produce_measurable_audible_changes() {
    let sr = 48_000.0;
    let mut board = make_default_board();
    board.prepare(sr, 256);

    let cases: &[(usize, &str)] = &[
        (0, "drive"),
        (0, "tone"),
        (0, "level"),
        (1, "dist"),
        (1, "tone"),
        (1, "level"),
        (2, "rate"),
        (2, "depth"),
        (2, "level"),
        (3, "speed"),
        (4, "time"),
        (4, "feedback"),
        (4, "level"),
        (5, "repeat_rate"),
        (5, "echo"),
        (5, "intensity"),
        (6, "low"),
        (6, "mid"),
        (6, "high"),
        (6, "presence"),
        (6, "output"),
    ];

    for &(slot, param) in cases {
        let pedal = board.pedal_mut(slot).unwrap();
        let name = pedal.meta().id;
        let orig = pedal.get_param(param);

        pedal.set_param(param, 0.1);
        pedal.reset();
        let mut low = chord_signal(sr, 1.0);
        pedal.process(&mut low);

        pedal.set_param(param, 0.9);
        pedal.reset();
        let mut high = chord_signal(sr, 1.0);
        pedal.process(&mut high);

        pedal.set_param(param, orig);
        pedal.reset();

        let base_rms = rms(&low).max(rms(&high)).max(1e-6);
        let delta = diff_rms(&low, &high) / base_rms;
        assert!(
            delta > 0.10,
            "{name}.{param} had too little audible effect (relative diff RMS = {delta:.4})"
        );
    }
}

#[test]
fn delays_stay_stable_at_high_feedback() {
    let sr = 48_000.0;
    let mut board = make_default_board();
    board.prepare(sr, 256);

    for (slot, fb_param) in [(4usize, "feedback"), (5usize, "echo")] {
        let pedal = board.pedal_mut(slot).unwrap();
        let name = pedal.meta().id;
        pedal.set_param(fb_param, 0.85);
        pedal.reset();

        // Short burst followed by 3 seconds of silence: repeats must decay, not explode.
        let mut sig = chord_signal(sr, 0.15);
        sig.resize((sr * 3.5) as usize, 0.0);
        pedal.process(&mut sig);

        let early = rms(&sig[(sr * 0.2) as usize..(sr * 0.7) as usize]);
        let late = rms(&sig[(sr * 2.8) as usize..(sr * 3.5) as usize]);
        assert!(
            peak(&sig) < 1.2,
            "{name} clipped or self-oscillated at 85% feedback (peak={:.3})",
            peak(&sig)
        );
        assert!(
            late < early * 0.5,
            "{name} repeats did not decay at 85% feedback (early={early:.4}, late={late:.4})"
        );
    }
}
