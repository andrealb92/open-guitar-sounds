//! Built-in test signal: a clean guitar that replaces the live input, so the
//! pedals and the chain order can be tried without plugging in a guitar.
//!
//! Two sources are available:
//!
//! - [`GuitarSynth`]: six plucked strings (`ogs_dsp::pluck`) played by a step
//!   sequencer through a fixed set of [`PATTERNS`] (chords, strumming, funk,
//!   palm mutes, arpeggios, a single-note lick and staccato stabs).
//! - [`WavClip`]: a WAV file chosen by the user (for example a DI recording),
//!   looped at its own sample rate with linear interpolation.
//!
//! The synth is a model, not a recording: it sounds like a clean guitar, not
//! like a specific instrument.
//!
//! Real-time safety: [`TestSignal::new`] builds the patterns and
//! [`TestSignal::prepare`] allocates the strings; both run off the audio
//! thread. [`TestSignal::render`] never allocates, locks or does IO. A new
//! [`WavClip`] reaches the audio thread through a bounded channel and the old
//! one is sent back, so no buffer is ever freed on the audio thread.
//!
//! Decoding a WAV file is file IO and takes time proportional to its length,
//! so [`spawn_wav_decode`] runs it on a worker thread and the editor reads the
//! result from a channel on its own tick instead of blocking the UI.

use ogs_dsp::biquad::{Biquad, BiquadKind};
use ogs_dsp::pluck::{Noise, PluckStyle, PluckedString};

/// Sequencer resolution: 12 ticks per beat, so 16ths (3) and 8th-note
/// triplets (4) both land on the grid.
const TICKS_PER_BEAT: u32 = 12;
const BAR: u32 = 4 * TICKS_PER_BEAT;
const EIGHTH: u32 = TICKS_PER_BEAT / 2;
const SIXTEENTH: u32 = TICKS_PER_BEAT / 4;
const TRIPLET: u32 = TICKS_PER_BEAT / 3;

/// Standard tuning, low E to high E, as MIDI note numbers.
const TUNING: [i32; 6] = [40, 45, 50, 55, 59, 64];

/// Output gain of the synth. Puts the loudest patterns around -8 dBFS, close
/// to a real guitar DI, so the drive pedals behave as they would live.
const SYNTH_GAIN: f32 = 0.26;

/// Longest WAV clip kept in memory, in seconds; longer files are truncated.
pub const MAX_CLIP_SECONDS: f32 = 300.0;

/// Seed of the excitation noise. Fixed, so every run sounds the same.
const SEED: u32 = 0x0C5A_17E5;

/// A chord shape, low E to high E. `None` is a string that is not played.
type Shape = [Option<u8>; 6];

const fn shape(frets: [i8; 6]) -> Shape {
    let mut out = [None; 6];
    let mut i = 0;
    while i < 6 {
        if frets[i] >= 0 {
            out[i] = Some(frets[i] as u8);
        }
        i += 1;
    }
    out
}

const G: Shape = shape([3, 2, 0, 0, 0, 3]);
const C: Shape = shape([-1, 3, 2, 0, 1, 0]);
const D: Shape = shape([-1, -1, 0, 2, 3, 2]);
const EM: Shape = shape([0, 2, 2, 0, 0, 0]);
const AM: Shape = shape([-1, 0, 2, 2, 1, 0]);
const F: Shape = shape([1, 3, 3, 2, 1, 1]);
const E9: Shape = shape([-1, 7, 6, 7, 7, 7]);
const E5: Shape = shape([0, 2, 2, -1, -1, -1]);
const G5: Shape = shape([3, 5, 5, -1, -1, -1]);
const A5: Shape = shape([5, 7, 7, -1, -1, -1]);

/// How a string is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Let ring.
    Open,
    /// Palm muted: short and dark.
    PalmMute,
    /// Fretting hand muted: a percussive scratch.
    Dead,
}

impl Tone {
    fn style(self) -> PluckStyle {
        match self {
            Tone::Open => PluckStyle {
                t60: 7.0,
                brightness: 0.75,
            },
            Tone::PalmMute => PluckStyle {
                t60: 0.22,
                brightness: 0.3,
            },
            Tone::Dead => PluckStyle {
                t60: 0.025,
                brightness: 0.95,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Event {
    /// Strum `shape`. Down strums play every fretted string from low to high
    /// and mute the strings left out of the shape; up strums play the top four
    /// strings from high to low.
    Strum {
        shape: Shape,
        down: bool,
        velocity: f32,
        tone: Tone,
        /// Time between two strings, in milliseconds.
        spread_ms: f32,
    },
    /// One note. `solo` mutes the other strings first, as in a lead line.
    Note {
        string: u8,
        fret: u8,
        velocity: f32,
        tone: Tone,
        solo: bool,
    },
    /// Mute every string.
    Damp,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Step {
    tick: u32,
    event: Event,
}

/// One looping pattern.
#[derive(Debug, Clone)]
pub struct Pattern {
    /// i18n key of the pattern name.
    pub name_key: &'static str,
    pub bpm: f32,
    /// Loop length in ticks.
    length: u32,
    /// Sorted by tick.
    steps: Vec<Step>,
}

/// i18n keys of the built-in patterns, in selection order.
pub const PATTERNS: [&str; 7] = [
    "pattern_clean_chords",
    "pattern_pop_strum",
    "pattern_funk",
    "pattern_palm_mute",
    "pattern_arpeggio",
    "pattern_blues_lick",
    "pattern_staccato",
];

fn strum(tick: u32, shape: Shape, down: bool, velocity: f32, tone: Tone, spread_ms: f32) -> Step {
    Step {
        tick,
        event: Event::Strum {
            shape,
            down,
            velocity,
            tone,
            spread_ms,
        },
    }
}

fn note(tick: u32, string: u8, fret: u8, velocity: f32, solo: bool) -> Step {
    Step {
        tick,
        event: Event::Note {
            string,
            fret,
            velocity,
            tone: Tone::Open,
            solo,
        },
    }
}

fn damp(tick: u32) -> Step {
    Step {
        tick,
        event: Event::Damp,
    }
}

/// Slow open chords, one per bar: shows chorus, phaser and delay tails.
fn clean_chords() -> Pattern {
    let steps = [G, C, D, EM]
        .iter()
        .enumerate()
        .map(|(bar, &s)| strum(bar as u32 * BAR, s, true, 0.85, Tone::Open, 18.0))
        .collect();
    Pattern {
        name_key: PATTERNS[0],
        bpm: 72.0,
        length: 4 * BAR,
        steps,
    }
}

/// Down, down-up, up-down-up 8th-note strumming over G, D, Em, C.
fn pop_strum() -> Pattern {
    let rhythm = [
        (0, true, 0.9),
        (12, true, 0.75),
        (18, false, 0.55),
        (30, false, 0.55),
        (36, true, 0.8),
        (42, false, 0.55),
    ];
    let mut steps = Vec::new();
    for (bar, s) in [G, D, EM, C].into_iter().enumerate() {
        for (tick, down, vel) in rhythm {
            steps.push(strum(
                bar as u32 * BAR + tick,
                s,
                down,
                vel,
                Tone::Open,
                9.0,
            ));
        }
    }
    Pattern {
        name_key: PATTERNS[1],
        bpm: 100.0,
        length: 4 * BAR,
        steps,
    }
}

/// 16th-note funk on an E9: muted scratches with short choked accents.
fn funk() -> Pattern {
    let accents = [0, 3, 6, 10, 14];
    let mut steps = Vec::new();
    for bar in 0..2 {
        for i in 0..16u32 {
            let tick = bar * BAR + i * SIXTEENTH;
            let down = i % 2 == 0;
            if accents.contains(&i) {
                steps.push(strum(tick, E9, down, 0.85, Tone::Open, 3.0));
                steps.push(damp(tick + 2));
            } else {
                steps.push(strum(tick, E9, down, 0.45, Tone::Dead, 3.0));
            }
        }
    }
    Pattern {
        name_key: PATTERNS[2],
        bpm: 98.0,
        length: 2 * BAR,
        steps,
    }
}

/// Palm-muted E5 8ths with open G5 and A5 accents.
fn palm_mute() -> Pattern {
    let mut steps = Vec::new();
    for i in 0..8 {
        steps.push(strum(i * EIGHTH, E5, true, 0.9, Tone::PalmMute, 3.0));
    }
    for i in 0..4 {
        steps.push(strum(BAR + i * EIGHTH, E5, true, 0.9, Tone::PalmMute, 3.0));
    }
    steps.push(strum(BAR + 24, G5, true, 0.95, Tone::Open, 4.0));
    steps.push(strum(BAR + 36, A5, true, 0.95, Tone::Open, 4.0));
    steps.push(damp(BAR + 46));
    Pattern {
        name_key: PATTERNS[3],
        bpm: 125.0,
        length: 2 * BAR,
        steps,
    }
}

/// Let-ring 8th-note arpeggios over Am, F, C, G.
fn arpeggio() -> Pattern {
    let chords = [(AM, 1u8), (F, 0), (C, 1), (G, 0)];
    let order = [
        None,
        Some(2u8),
        Some(3),
        Some(4),
        Some(5),
        Some(4),
        Some(3),
        Some(2),
    ];
    let mut steps = Vec::new();
    for (bar, (s, root)) in chords.into_iter().enumerate() {
        let start = bar as u32 * BAR;
        steps.push(damp(start));
        for (i, string) in order.into_iter().enumerate() {
            let string = string.unwrap_or(root);
            let Some(fret) = s[string as usize] else {
                continue;
            };
            let vel = if i == 0 { 0.8 } else { 0.6 };
            steps.push(note(start + i as u32 * EIGHTH, string, fret, vel, false));
        }
    }
    Pattern {
        name_key: PATTERNS[4],
        bpm: 70.0,
        length: 4 * BAR,
        steps,
    }
}

/// A minor pentatonic lick in 8th-note triplets.
fn blues_lick() -> Pattern {
    let line: [(u32, u8, u8); 15] = [
        (0, 5, 8),
        (1, 5, 5),
        (2, 4, 8),
        (3, 4, 5),
        (4, 3, 7),
        (5, 3, 5),
        (6, 2, 7),
        (9, 2, 5),
        (10, 2, 7),
        (12, 3, 5),
        (13, 3, 7),
        (14, 4, 5),
        (15, 4, 8),
        (16, 5, 5),
        (18, 5, 8),
    ];
    let mut steps: Vec<Step> = line
        .iter()
        .map(|&(slot, string, fret)| {
            let vel = if slot % 3 == 0 { 0.85 } else { 0.65 };
            note(slot * TRIPLET, string, fret, vel, true)
        })
        .collect();
    steps.push(damp(2 * BAR - TRIPLET));
    Pattern {
        name_key: PATTERNS[5],
        bpm: 90.0,
        length: 2 * BAR,
        steps,
    }
}

/// Short chord hits with long rests, to hear the delay repeats.
fn staccato() -> Pattern {
    let mut steps = Vec::new();
    for (tick, s) in [(0, AM), (18, AM), (30, C), (BAR, G)] {
        steps.push(strum(tick, s, true, 0.9, Tone::Open, 6.0));
        steps.push(damp(tick + 3));
    }
    Pattern {
        name_key: PATTERNS[6],
        bpm: 100.0,
        length: 2 * BAR,
        steps,
    }
}

fn build_patterns() -> Vec<Pattern> {
    vec![
        clean_chords(),
        pop_strum(),
        funk(),
        palm_mute(),
        arpeggio(),
        blues_lick(),
        staccato(),
    ]
}

fn midi_to_hz(note: i32) -> f32 {
    440.0 * 2f32.powf((note - 69) as f32 / 12.0)
}

fn string_hz(string: usize, fret: u8) -> f32 {
    midi_to_hz(TUNING[string] + fret as i32)
}

/// Six strings, a pickup-like tone filter and the pattern sequencer.
pub struct GuitarSynth {
    strings: [PluckedString; 6],
    noise: Noise,
    highpass: Biquad,
    presence: Biquad,
    lowpass: Biquad,
    patterns: Vec<Pattern>,
    pattern: usize,
    sample_rate: f32,
    /// Samples since the start of the current loop.
    pos: u64,
    next_step: usize,
}

impl Default for GuitarSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl GuitarSynth {
    /// Builds the patterns. Not real-time safe.
    pub fn new() -> Self {
        let mut synth = Self {
            strings: Default::default(),
            noise: Noise::new(SEED),
            highpass: Biquad::new(),
            presence: Biquad::new(),
            lowpass: Biquad::new(),
            patterns: build_patterns(),
            pattern: 0,
            sample_rate: 48_000.0,
            pos: 0,
            next_step: 0,
        };
        synth.prepare(48_000.0);
        synth
    }

    /// Allocates the strings for `sample_rate`. Not real-time safe.
    pub fn prepare(&mut self, sample_rate: f32) {
        let sr = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        self.sample_rate = sr;
        for s in &mut self.strings {
            s.prepare(sr);
        }
        self.highpass
            .set(BiquadKind::HighPass, sr, 75.0, 0.707, 0.0);
        // Subtle electric guitar body warmth around 210 Hz.
        self.presence.set(BiquadKind::Peak, sr, 210.0, 1.2, 2.2);
        // Passive magnetic guitar pickup RLC resonant peak (~3.4 kHz, Q=1.65)
        // followed by natural coil inductance rolloff.
        self.lowpass.set(
            BiquadKind::LowPass,
            sr,
            3_400.0_f32.min(sr * 0.45),
            1.65,
            0.0,
        );
        self.reset();
    }

    /// Silences every string and rewinds the pattern. Also restores the noise
    /// seed, so a restart sounds exactly like the first run.
    pub fn reset(&mut self) {
        for s in &mut self.strings {
            s.reset();
        }
        self.highpass.reset();
        self.presence.reset();
        self.lowpass.reset();
        self.noise = Noise::new(SEED);
        self.pos = 0;
        self.next_step = 0;
    }

    pub fn pattern_count(&self) -> usize {
        self.patterns.len()
    }

    pub fn pattern(&self) -> usize {
        self.pattern
    }

    /// Switches pattern and restarts from its first step. Out-of-range
    /// indices are clamped.
    pub fn set_pattern(&mut self, index: usize) {
        self.pattern = index.min(self.patterns.len().saturating_sub(1));
        self.reset();
    }

    fn samples_per_tick(&self) -> f64 {
        let bpm = self.patterns[self.pattern].bpm.max(1.0) as f64;
        self.sample_rate as f64 * 60.0 / (bpm * TICKS_PER_BEAT as f64)
    }

    fn ms_to_samples(&self, ms: f32) -> u32 {
        (ms.max(0.0) * 0.001 * self.sample_rate) as u32
    }

    fn trigger(&mut self, event: Event) {
        match event {
            Event::Strum {
                shape,
                down,
                velocity,
                tone,
                spread_ms,
            } => {
                let spread = self.ms_to_samples(spread_ms);
                let style = tone.style();
                let mut order = [0usize, 1, 2, 3, 4, 5];
                if !down {
                    order.reverse();
                }
                let mut k = 0u32;
                for string in order {
                    let Some(fret) = shape[string] else {
                        if down {
                            self.strings[string].damp(0.05);
                        }
                        continue;
                    };
                    if !down && string < 2 {
                        continue;
                    }
                    // Small, repeatable variations keep the strum alive.
                    let vel = velocity * (1.0 + 0.08 * self.noise.next_bipolar());
                    let jitter_ms = 1.5 * (self.noise.next_bipolar() + 1.0);
                    let jitter = self.ms_to_samples(jitter_ms);
                    self.strings[string].schedule(
                        k * spread + jitter,
                        string_hz(string, fret),
                        vel,
                        style,
                    );
                    k += 1;
                }
            }
            Event::Note {
                string,
                fret,
                velocity,
                tone,
                solo,
            } => {
                let string = (string as usize).min(5);
                if solo {
                    for (i, s) in self.strings.iter_mut().enumerate() {
                        if i != string {
                            s.damp(0.08);
                        }
                    }
                }
                let vel = velocity * (1.0 + 0.06 * self.noise.next_bipolar());
                self.strings[string].pluck(
                    string_hz(string, fret),
                    vel,
                    tone.style(),
                    &mut self.noise,
                );
            }
            Event::Damp => {
                for s in &mut self.strings {
                    s.damp(0.04);
                }
            }
        }
    }

    /// Renders the next `out.len()` samples, overwriting `out`.
    pub fn render(&mut self, out: &mut [f32]) {
        if self.patterns.is_empty() {
            out.fill(0.0);
            return;
        }
        let spt = self.samples_per_tick();
        let loop_len = ((self.patterns[self.pattern].length as f64 * spt).round() as u64).max(1);
        for sample in out.iter_mut() {
            if self.pos >= loop_len {
                self.pos = 0;
                self.next_step = 0;
            }
            loop {
                let pattern = &self.patterns[self.pattern];
                let Some(step) = pattern.steps.get(self.next_step) else {
                    break;
                };
                if (step.tick as f64 * spt).round() as u64 > self.pos {
                    break;
                }
                let event = step.event;
                self.next_step += 1;
                self.trigger(event);
            }
            let mut sum = 0.0;
            for s in &mut self.strings {
                sum += s.tick(&mut self.noise);
            }
            let y = self.lowpass.process(
                self.presence
                    .process(self.highpass.process(sum * SYNTH_GAIN)),
            );
            *sample = y;
            self.pos += 1;
        }
    }
}

/// A mono clip decoded from a WAV file, kept at its own sample rate.
#[derive(Debug, Clone)]
pub struct WavClip {
    /// File name shown in the UI.
    pub name: String,
    pub samples: Vec<f32>,
    pub sample_rate: f32,
    /// Set when the file was longer than [`MAX_CLIP_SECONDS`].
    pub truncated: bool,
}

impl WavClip {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / self.sample_rate
    }
}

/// Why a WAV file could not be used. The editor turns each variant into a
/// localized message; the underlying hound error text is never shown, because
/// it is English only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavError {
    /// Not readable as WAV (missing file, permissions, corrupt data).
    Io,
    /// Zero channels or a zero sample rate.
    InvalidHeader,
    UnsupportedBitDepth,
    /// The file holds no samples.
    Empty,
    /// Not enough memory for the decoded clip.
    TooLarge,
}

impl WavError {
    /// i18n key of the message shown in the status line.
    pub fn message_key(&self) -> &'static str {
        match self {
            WavError::Io => "wav_error_io",
            WavError::InvalidHeader => "wav_error_header",
            WavError::UnsupportedBitDepth => "wav_error_bits",
            WavError::Empty => "wav_error_empty",
            WavError::TooLarge => "wav_error_too_large",
        }
    }
}

/// Result of a background WAV decode, read by the editor tick.
#[derive(Debug)]
pub enum WavLoadResult {
    Loaded(WavClip),
    Failed(WavError),
}

/// Decodes `path` on a worker thread and returns the channel that delivers the
/// result.
///
/// The editor calls this from its message handler and polls the channel on the
/// tick, so the file IO and the decoding never block the UI. The thread is
/// detached: it exits after sending, and a receiver that is gone (window closed
/// or another file picked) makes the send fail without blocking the worker.
/// The channel holds one message, so a result the editor no longer wants is
/// dropped by the worker.
pub fn spawn_wav_decode(path: std::path::PathBuf) -> crossbeam_channel::Receiver<WavLoadResult> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let worker_tx = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("ogs-wav-decode".into())
        .spawn(move || {
            let result = match decode_wav(&path) {
                Ok(clip) => WavLoadResult::Loaded(clip),
                Err(e) => WavLoadResult::Failed(e),
            };
            let _ = worker_tx.send(result);
        });
    if spawned.is_err() {
        // No thread available: report a load error instead of decoding inline
        // and freezing the editor.
        let _ = tx.send(WavLoadResult::Failed(WavError::Io));
    }
    // Dropping the spare sender leaves the worker as the only sender, so the
    // receiver sees a disconnect if the worker ends without a message.
    drop(tx);
    rx
}

/// Decodes a WAV file to mono `f32`, averaging the channels. Supports 8 to 32
/// bit integer and 32-bit float files. Does file IO and allocates: call it from
/// a background thread (see [`spawn_wav_decode`]), never from the UI tick or
/// the audio thread.
pub fn decode_wav(path: &std::path::Path) -> Result<WavClip, WavError> {
    let reader = hound::WavReader::open(path).map_err(|_| WavError::Io)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    decode_wav_reader(reader, name)
}

fn decode_wav_reader<R: std::io::Read>(
    mut reader: hound::WavReader<R>,
    name: String,
) -> Result<WavClip, WavError> {
    let spec = reader.spec();
    let channels = spec.channels as usize;
    if channels == 0 || spec.sample_rate == 0 {
        return Err(WavError::InvalidHeader);
    }
    let sample_rate = spec.sample_rate as f32;
    let max_frames = (MAX_CLIP_SECONDS * sample_rate) as usize;
    let total_frames = reader.duration() as usize;
    let frames = total_frames.min(max_frames);
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(frames)
        .map_err(|_| WavError::TooLarge)?;

    let mut acc = 0.0f32;
    let mut ch = 0usize;
    let mut push = |v: f32, samples: &mut Vec<f32>| -> bool {
        acc += v;
        ch += 1;
        if ch == channels {
            samples.push(acc / channels as f32);
            acc = 0.0;
            ch = 0;
        }
        samples.len() < frames
    };
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for s in reader.samples::<f32>() {
                let v = s.map_err(|_| WavError::Io)?;
                if !push(if v.is_finite() { v } else { 0.0 }, &mut samples) {
                    break;
                }
            }
        }
        hound::SampleFormat::Int => {
            if !(1..=32).contains(&spec.bits_per_sample) {
                return Err(WavError::UnsupportedBitDepth);
            }
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            for s in reader.samples::<i32>() {
                let v = s.map_err(|_| WavError::Io)?;
                if !push(v as f32 * scale, &mut samples) {
                    break;
                }
            }
        }
    }
    if samples.is_empty() {
        return Err(WavError::Empty);
    }
    Ok(WavClip {
        name,
        samples,
        sample_rate,
        truncated: total_frames > max_frames,
    })
}

/// What the test signal plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Pattern(usize),
    Clip,
}

impl Source {
    /// Encoding shared with the UI through an atomic: pattern indices first,
    /// then the WAV clip.
    pub fn from_index(index: u32) -> Self {
        if index as usize >= PATTERNS.len() {
            Source::Clip
        } else {
            Source::Pattern(index as usize)
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Source::Pattern(i) => i as u32,
            Source::Clip => PATTERNS.len() as u32,
        }
    }
}

/// The audio-thread player: synth patterns or the loaded clip.
pub struct TestSignal {
    synth: GuitarSynth,
    clip: Option<Box<WavClip>>,
    /// Read position in the clip, in clip samples.
    clip_pos: f64,
    host_rate: f32,
    source: Source,
    playing: bool,
}

impl Default for TestSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl TestSignal {
    /// Not real-time safe.
    pub fn new() -> Self {
        Self {
            synth: GuitarSynth::new(),
            clip: None,
            clip_pos: 0.0,
            host_rate: 48_000.0,
            source: Source::Pattern(0),
            playing: false,
        }
    }

    /// Not real-time safe.
    pub fn prepare(&mut self, sample_rate: f32) {
        self.synth.prepare(sample_rate);
        if sample_rate.is_finite() && sample_rate > 0.0 {
            self.host_rate = sample_rate;
        }
        self.clip_pos = 0.0;
    }

    /// Rewinds without changing what is selected or whether it plays.
    pub fn reset(&mut self) {
        self.synth.reset();
        self.clip_pos = 0.0;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn has_clip(&self) -> bool {
        self.clip.is_some()
    }

    /// Applies the UI state. Starting, or picking another source, restarts
    /// from the beginning. Real-time safe.
    pub fn set_state(&mut self, playing: bool, source: Source) {
        let started = playing && !self.playing;
        let changed = source != self.source;
        self.playing = playing;
        self.source = source;
        if started || changed {
            if let Source::Pattern(i) = source {
                self.synth.set_pattern(i);
            }
            self.clip_pos = 0.0;
        }
    }

    /// Swaps in a new clip and returns the old one, which the caller must not
    /// drop on the audio thread.
    pub fn swap_clip(&mut self, clip: Box<WavClip>) -> Option<Box<WavClip>> {
        self.clip_pos = 0.0;
        self.clip.replace(clip)
    }

    /// Takes the clip out, for tests and teardown.
    pub fn take_clip(&mut self) -> Option<Box<WavClip>> {
        self.clip.take()
    }

    /// Overwrites `out` with the test signal while playing; leaves it alone
    /// otherwise. Selecting the clip with none loaded renders silence.
    pub fn render(&mut self, out: &mut [f32]) {
        if !self.playing {
            return;
        }
        match self.source {
            Source::Pattern(_) => self.synth.render(out),
            Source::Clip => match self.clip.as_deref() {
                Some(clip) if !clip.samples.is_empty() => {
                    let len = clip.samples.len();
                    // The arm guard skips an empty clip, so `len_f` is positive.
                    let len_f = len as f64;
                    let step = (clip.sample_rate / self.host_rate) as f64;
                    for sample in out.iter_mut() {
                        if !self.clip_pos.is_finite() {
                            self.clip_pos = 0.0;
                        }
                        let i = self.clip_pos as usize;
                        let frac = (self.clip_pos - i as f64) as f32;
                        let a = clip.samples[i];
                        let b = clip.samples[(i + 1) % len];
                        *sample = a + (b - a) * frac;
                        self.clip_pos += step;
                        // Carry the overshoot past the loop point instead of
                        // restarting at zero, so a step that does not divide the
                        // clip length keeps its phase across loops. Wrap in
                        // O(1): the rate comes from the file header and is not
                        // bounded, so subtracting `len_f` in a loop would stall
                        // the audio thread on a malformed file.
                        self.clip_pos = self.clip_pos.rem_euclid(len_f);
                    }
                }
                _ => out.fill(0.0),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn render_pattern(index: usize, sr: f32, seconds: f32) -> Vec<f32> {
        let mut synth = GuitarSynth::new();
        synth.prepare(sr);
        synth.set_pattern(index);
        let mut out = vec![0.0; (sr * seconds) as usize];
        // Odd block sizes check that block edges do not matter.
        for chunk in out.chunks_mut(333) {
            synth.render(chunk);
        }
        out
    }

    #[test]
    fn pattern_list_matches_the_keys() {
        let synth = GuitarSynth::new();
        assert_eq!(synth.pattern_count(), PATTERNS.len());
        for (p, key) in synth.patterns.iter().zip(PATTERNS) {
            assert_eq!(p.name_key, key);
            assert!(p.steps.windows(2).all(|w| w[0].tick <= w[1].tick));
            assert!(p.steps.iter().all(|s| s.tick < p.length));
        }
    }

    #[test]
    fn every_pattern_plays_at_a_di_like_level() {
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            for i in 0..PATTERNS.len() {
                let out = render_pattern(i, sr, 6.0);
                assert!(out.iter().all(|v| v.is_finite()), "pattern {i} at {sr}");
                let p = peak(&out);
                assert!((0.05..0.7).contains(&p), "pattern {i} at {sr}: peak {p}");
                assert!(rms(&out) > 0.005, "pattern {i} at {sr} is too quiet");
            }
        }
    }

    #[test]
    fn rendering_is_deterministic_and_block_size_independent() {
        let a = render_pattern(1, 48_000.0, 2.0);
        let mut synth = GuitarSynth::new();
        synth.prepare(48_000.0);
        synth.set_pattern(1);
        let mut b = vec![0.0; a.len()];
        for chunk in b.chunks_mut(64) {
            synth.render(chunk);
        }
        assert_eq!(a, b);
    }

    #[test]
    fn staccato_leaves_silence_between_hits() {
        let sr = 48_000.0;
        let out = render_pattern(6, sr, 2.4);
        // Bar 1, beat 4 is a rest: 100 BPM, 0.6 s per beat.
        let rest = &out[(sr * 2.0) as usize..(sr * 2.35) as usize];
        assert!(peak(rest) < 0.01, "rest peak {}", peak(rest));
    }

    #[test]
    fn stopped_player_leaves_the_input_alone() {
        let mut t = TestSignal::new();
        t.prepare(48_000.0);
        let mut buf = [0.25f32; 128];
        t.render(&mut buf);
        assert!(buf.iter().all(|v| *v == 0.25));
    }

    #[test]
    fn playing_replaces_the_input() {
        let mut t = TestSignal::new();
        t.prepare(48_000.0);
        t.set_state(true, Source::Pattern(0));
        let mut buf = vec![0.25f32; 4800];
        t.render(&mut buf);
        assert!(buf.iter().any(|v| *v != 0.25));
        assert!(buf[..16].iter().all(|v| v.abs() < 0.25));
    }

    #[test]
    fn clip_source_without_a_clip_is_silent() {
        let mut t = TestSignal::new();
        t.prepare(48_000.0);
        t.set_state(true, Source::Clip);
        let mut buf = [0.5f32; 64];
        t.render(&mut buf);
        assert!(buf.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn clip_loops_and_resamples() {
        let mut t = TestSignal::new();
        t.prepare(48_000.0);
        let clip = WavClip {
            name: "ramp.wav".into(),
            samples: vec![0.0, 1.0, 2.0, 3.0],
            sample_rate: 24_000.0,
            truncated: false,
        };
        assert!(t.swap_clip(Box::new(clip)).is_none());
        t.set_state(true, Source::Clip);
        let mut buf = [0.0f32; 10];
        t.render(&mut buf);
        // Half speed: one clip sample every two host samples, then wraps.
        let expected = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 1.5, 0.0, 0.5];
        for (got, want) in buf.iter().zip(expected) {
            assert!((got - want).abs() < 1e-6, "{buf:?}");
        }
        assert!(t.take_clip().is_some());
    }

    #[test]
    fn clip_loop_carries_the_overshoot() {
        let mut t = TestSignal::new();
        t.prepare(48_000.0);
        // 36 kHz into a 48 kHz host: 0.75 clip samples per host sample, so the
        // read position never lands exactly on the loop point.
        let clip = WavClip {
            name: "ramp.wav".into(),
            samples: vec![0.0, 1.0, 2.0, 3.0],
            sample_rate: 36_000.0,
            truncated: false,
        };
        assert!(t.swap_clip(Box::new(clip)).is_none());
        t.set_state(true, Source::Clip);
        let mut buf = [0.0f32; 8];
        t.render(&mut buf);
        // Positions 0, 0.75, 1.5, 2.25, 3.0, 3.75, then 4.5 - 4 = 0.5 and
        // 1.25, instead of restarting at 0.0 and drifting every loop.
        let expected = [0.0, 0.75, 1.5, 2.25, 3.0, 0.75, 0.5, 1.25];
        for (got, want) in buf.iter().zip(expected) {
            assert!((got - want).abs() < 1e-6, "{buf:?}");
        }
    }

    #[test]
    fn extreme_clip_rate_wraps_without_stalling() {
        let mut t = TestSignal::new();
        t.prepare(48_000.0);
        // A malformed header can claim any u32 rate; the read step is then far
        // larger than the clip, so the wrap must stay O(1).
        let clip = WavClip {
            name: "fast.wav".into(),
            samples: vec![0.0, 0.5, -0.5, 1.0],
            sample_rate: u32::MAX as f32,
            truncated: false,
        };
        t.swap_clip(Box::new(clip));
        t.set_state(true, Source::Clip);
        let mut buf = [0.0f32; 512];
        t.render(&mut buf);
        assert!(buf.iter().all(|v| v.is_finite()), "{buf:?}");
        assert!(t.clip_pos.is_finite());
        assert!(
            (0.0..4.0).contains(&t.clip_pos),
            "read position escaped the loop: {}",
            t.clip_pos
        );
    }

    #[test]
    fn source_index_round_trips() {
        for i in 0..PATTERNS.len() {
            assert_eq!(Source::from_index(i as u32), Source::Pattern(i));
            assert_eq!(Source::Pattern(i).index(), i as u32);
        }
        assert_eq!(Source::from_index(PATTERNS.len() as u32), Source::Clip);
        assert_eq!(Source::from_index(u32::MAX), Source::Clip);
        assert_eq!(Source::from_index(Source::Clip.index()), Source::Clip);
    }

    fn write_wav(spec: hound::WavSpec, frames: &[Vec<f32>]) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ogs-test-signal-{}-{n}.wav", std::process::id()));
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for frame in frames {
            for &v in frame {
                match spec.sample_format {
                    hound::SampleFormat::Float => w.write_sample(v).unwrap(),
                    hound::SampleFormat::Int => {
                        let max = ((1i64 << (spec.bits_per_sample - 1)) - 1) as f32;
                        w.write_sample((v * max) as i32).unwrap()
                    }
                }
            }
        }
        w.finalize().unwrap();
        path
    }

    #[test]
    fn decode_mixes_stereo_int_to_mono() {
        for bits in [16, 24] {
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 44_100,
                bits_per_sample: bits,
                sample_format: hound::SampleFormat::Int,
            };
            let path = write_wav(spec, &[vec![0.5, 0.0], vec![-0.5, -0.5], vec![0.0, 1.0]]);
            let clip = decode_wav(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(clip.sample_rate, 44_100.0);
            assert_eq!(clip.samples.len(), 3);
            assert!(!clip.truncated);
            for (got, want) in clip.samples.iter().zip([0.25, -0.5, 0.5]) {
                assert!((got - want).abs() < 1e-3, "{bits} bit: {:?}", clip.samples);
            }
        }
    }

    #[test]
    fn decode_reads_float_and_sanitizes_non_finite() {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let path = write_wav(spec, &[vec![0.25], vec![f32::NAN], vec![-0.75]]);
        let clip = decode_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(clip.samples, vec![0.25, 0.0, -0.75]);
        assert!(clip.name.ends_with(".wav"));
    }

    #[test]
    fn every_wav_error_has_a_translated_message() {
        let errors = [
            WavError::Io,
            WavError::InvalidHeader,
            WavError::UnsupportedBitDepth,
            WavError::Empty,
            WavError::TooLarge,
        ];
        for e in errors {
            for lang in 0..=2 {
                assert_ne!(crate::i18n::tr(lang, e.message_key()), e.message_key());
            }
        }
    }

    #[test]
    fn decode_rejects_missing_and_empty_files() {
        let missing = decode_wav(std::path::Path::new("/definitely/not/here.wav")).unwrap_err();
        assert_eq!(missing, WavError::Io);
        assert_eq!(missing.message_key(), "wav_error_io");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let path = write_wav(spec, &[]);
        let result = decode_wav(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(result.unwrap_err(), WavError::Empty);
    }

    #[test]
    fn background_decode_delivers_the_clip_through_the_channel() {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let path = write_wav(spec, &[vec![0.5, 0.5], vec![-0.5, -0.5]]);
        let rx = spawn_wav_decode(path.clone());
        let result = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("worker result");
        let _ = std::fs::remove_file(&path);
        let WavLoadResult::Loaded(clip) = result else {
            panic!("expected a decoded clip, got {result:?}");
        };
        assert_eq!(clip.samples.len(), 2);
        assert_eq!(clip.sample_rate, 48_000.0);
        assert!(!clip.truncated);
        assert!(clip.name.ends_with(".wav"));
        for (got, want) in clip.samples.iter().zip([0.5, -0.5]) {
            assert!((got - want).abs() < 1e-3, "{:?}", clip.samples);
        }
    }

    #[test]
    fn background_decode_reports_errors_through_the_channel() {
        let rx = spawn_wav_decode(std::path::PathBuf::from("/definitely/not/here.wav"));
        let result = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("worker result");
        let WavLoadResult::Failed(error) = result else {
            panic!("expected a load error, got {result:?}");
        };
        assert_eq!(error, WavError::Io);
        assert_eq!(error.message_key(), "wav_error_io");
    }
}
