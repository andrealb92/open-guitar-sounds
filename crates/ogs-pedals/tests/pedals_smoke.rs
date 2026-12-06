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
