use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::delay_line::DelayLine;
use ogs_dsp::lfo::{Lfo, LfoShape};
use ogs_dsp::oversample::Oversample4x;
use ogs_dsp::util::{DcBlock, OnePoleHp, OnePoleLp};
use ogs_dsp::waveshaper::{asymmetric_diode_clip, diode_pair_clip};

#[test]
fn biquad_lowpass_stable() {
    let mut b = Biquad::new();
    b.set(BiquadKind::LowPass, 48000.0, 1000.0, 0.707, 0.0);
    let mut y = 0.0;
    for i in 0..4800 {
        let x = if i == 0 { 1.0 } else { 0.0 }; // impulse
        y = b.process(x);
        assert!(y.is_finite());
    }
    assert!(y.abs() < 1e-2);
}

#[test]
fn delay_line_roundtrip() {
    let mut d = DelayLine::new(128);
    for i in 0..100 {
        d.push(i as f32);
    }
    // last pushed was 99 at write-1, delay 0 = 99
    assert_eq!(d.read_int(0), 99.0);
    assert_eq!(d.read_int(1), 98.0);
}

#[test]
fn lfo_range() {
    let mut l = Lfo::new();
    l.prepare(48000.0);
    l.set_freq(2.0);
    l.shape = LfoShape::Sine;
    for _ in 0..48000 {
        let v = l.tick();
        assert!((-1.01..=1.01).contains(&v));
    }
}

#[test]
fn oversample_runs() {
    let mut os = Oversample4x::new();
    os.prepare(48000.0);
    let mut out = 0.0;
    for i in 0..1000 {
        let x = (i as f32 * 0.01).sin() * 0.5;
        out = os.process(x, |v| diode_pair_clip(v, 10.0));
        assert!(out.is_finite());
    }
    assert!(out.is_finite());
}

#[test]
fn waveshapers_bounded() {
    for x in [-2.0, -1.0, -0.5, 0.0, 0.5, 1.0, 2.0] {
        let a = diode_pair_clip(x, 30.0);
        let b = asymmetric_diode_clip(x, 30.0);
        assert!(a.is_finite() && a.abs() < 5.0);
        assert!(b.is_finite() && b.abs() < 5.0);
    }
}

#[test]
fn dc_block_removes_dc() {
    let mut dc = DcBlock::new();
    dc.set_sample_rate(48000.0);
    let mut y = 0.0;
    for _ in 0..48000 {
        y = dc.process(1.0);
    }
    assert!(y.abs() < 0.01);
}

#[test]
fn one_pole_filters() {
    let mut lp = OnePoleLp::new();
    let mut hp = OnePoleHp::new();
    lp.set_cutoff(48000.0, 1000.0);
    hp.set_cutoff(48000.0, 1000.0);
    let mut ylp = 0.0;
    let mut yhp = 0.0;
    for _ in 0..1000 {
        ylp = lp.process(1.0);
        yhp = hp.process(1.0);
    }
    assert!((ylp - 1.0).abs() < 0.05);
    assert!(yhp.abs() < 0.05);
}
