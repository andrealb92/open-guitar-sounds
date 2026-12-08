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

fn sine_gain(mut process: impl FnMut(f32) -> f32, sr: f32, freq: f32) -> f32 {
    let n = (sr * 0.2) as usize;
    let skip = n / 2;
    let mut in_sq = 0.0f64;
    let mut out_sq = 0.0f64;
    for i in 0..n {
        let x = (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin();
        let y = process(x);
        if i >= skip {
            in_sq += (x as f64) * (x as f64);
            out_sq += (y as f64) * (y as f64);
        }
    }
    (out_sq / in_sq.max(1e-12)).sqrt() as f32
}

#[test]
fn biquad_lowpass_and_highpass_have_unity_passband_gain() {
    let sr = 48_000.0;
    let mut lp = Biquad::new();
    lp.set(BiquadKind::LowPass, sr, 4000.0, 0.707, 0.0);
    let lp_pass = sine_gain(|x| lp.process(x), sr, 200.0);
    assert!(
        (lp_pass - 1.0).abs() < 0.02,
        "LowPass passband gain should be ~1.0, got {lp_pass}"
    );

    let mut hp = Biquad::new();
    hp.set(BiquadKind::HighPass, sr, 100.0, 0.707, 0.0);
    let hp_pass = sine_gain(|x| hp.process(x), sr, 2000.0);
    assert!(
        (hp_pass - 1.0).abs() < 0.02,
        "HighPass passband gain should be ~1.0, got {hp_pass}"
    );
}

#[test]
fn biquad_shelves_apply_exact_db_and_unity_other_band() {
    let sr = 48_000.0;
    let expected_boost = 10.0f32.powf(6.0 / 20.0);

    let mut ls = Biquad::new();
    ls.set(BiquadKind::LowShelf, sr, 400.0, 0.707, 6.0);
    let ls_low = sine_gain(|x| ls.process(x), sr, 40.0);
    ls.reset();
    let ls_high = sine_gain(|x| ls.process(x), sr, 8000.0);
    assert!(
        (ls_low - expected_boost).abs() < 0.05,
        "LowShelf +6 dB low-band gain should be ~{expected_boost}, got {ls_low}"
    );
    assert!(
        (ls_high - 1.0).abs() < 0.03,
        "LowShelf +6 dB high-band gain should stay ~1.0, got {ls_high}"
    );

    let mut hs = Biquad::new();
    hs.set(BiquadKind::HighShelf, sr, 1500.0, 0.707, 6.0);
    let hs_low = sine_gain(|x| hs.process(x), sr, 80.0);
    hs.reset();
    let hs_high = sine_gain(|x| hs.process(x), sr, 10_000.0);
    assert!(
        (hs_low - 1.0).abs() < 0.03,
        "HighShelf +6 dB low-band gain should stay ~1.0, got {hs_low}"
    );
    assert!(
        (hs_high - expected_boost).abs() < 0.08,
        "HighShelf +6 dB high-band gain should be ~{expected_boost}, got {hs_high}"
    );
}

#[test]
fn oversample_4x_identity_is_unity_gain() {
    let sr = 48_000.0;
    let mut os = Oversample4x::new();
    os.prepare(sr);
    let gain = sine_gain(|x| os.process(x, |v| v), sr, 440.0);
    assert!(
        (gain - 1.0).abs() < 0.03,
        "Oversample4x identity gain should be ~1.0, got {gain}"
    );
}
