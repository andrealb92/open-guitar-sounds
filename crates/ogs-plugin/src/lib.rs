#![allow(semicolon_in_expressions_from_non_local_macros)]
pub mod editor;
pub mod i18n;
pub mod params;
pub mod platform_window;
pub mod test_signal;
mod ui;

use nih_plug::prelude::*;
use ogs_core::board::{db_to_gain, BoardRuntime, PedalKind, PEDAL_KINDS};
use ogs_core::pedal::Pedal;
use ogs_core::preset::BoardPreset;
use ogs_pedals::factory::make_default_board;
use ogs_pedals::{analog_delay2 as analog_delay, digital_delay3 as digital_delay};
use params::OgsParams;
use std::sync::Arc;
use test_signal::{Source, TestSignal, WavClip};

use ogs_core::midi::{MidiMap, MidiTarget};
use parking_lot::Mutex;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Level the delay repeats must fall below to count as silent (-60 dB).
const TAIL_DECAY_FLOOR: f32 = 0.001;
/// Hard upper bound of the reported tail, in seconds.
const MAX_TAIL_SECONDS: f32 = 15.0;

/// Tail in samples of one delay: the number of repeats needed to fall 60 dB
/// at `feedback`, times the delay time, clamped to `MAX_TAIL_SECONDS`. A delay
/// with no wet signal leaves no tail. Pure and allocation free; NaN, zero or
/// negative inputs give 0.
fn delay_tail_samples(time_ms: f32, feedback: f32, wet: f32, sample_rate: f32) -> u32 {
    let valid = time_ms.is_finite()
        && feedback.is_finite()
        && wet.is_finite()
        && sample_rate.is_finite()
        && time_ms > 0.0
        && sample_rate > 0.0;
    if !valid || wet <= 0.0 {
        return 0;
    }
    let max_samples = MAX_TAIL_SECONDS * sample_rate;
    let time_samples = time_ms * 0.001 * sample_rate;
    let fb = feedback.clamp(0.0, 0.999);
    // The first repeat is always heard; one extra delay time of margin covers
    // the filters and the delay time glide. More repeats need feedback.
    let repeats = if fb <= 0.0 {
        1.0
    } else {
        (TAIL_DECAY_FLOOR.ln() / fb.ln()).ceil().max(1.0)
    } + 1.0;
    // Float-to-int casts saturate, so an absurd rate cannot overflow.
    (repeats * time_samples).min(max_samples).ceil() as u32
}

/// Tail of the enabled delay pedals, read from their current knob values.
/// Allocation and lock free: only `get_param` lookups and float math.
fn board_tail_samples(board: &BoardRuntime, sample_rate: f32) -> u32 {
    let mut tail = 0;
    for (i, kind) in PEDAL_KINDS.iter().enumerate() {
        if !board.enabled.get(i).copied().unwrap_or(false) {
            continue;
        }
        let Some(pedal) = board.pedals.get(i) else {
            continue;
        };
        let n = match kind {
            PedalKind::DigitalDelay3 => delay_tail_samples(
                digital_delay::delay_time_ms(pedal.get_param("time")),
                digital_delay::effective_feedback(
                    pedal.get_param("feedback"),
                    pedal.get_param("hold") >= 0.5,
                ),
                pedal.get_param("level"),
                sample_rate,
            ),
            PedalKind::AnalogDelay2 => delay_tail_samples(
                analog_delay::delay_time_ms(pedal.get_param("repeat_rate")),
                analog_delay::effective_feedback(pedal.get_param("echo")),
                pedal.get_param("intensity"),
                sample_rate,
            ),
            _ => 0,
        };
        tail = tail.max(n);
    }
    tail
}

/// Tail status for the host, computed from the knob state of the enabled
/// delays (time, feedback, wet level), not from the audio signal: `Tail(n)`
/// while an enabled delay has wet level above zero, `Normal` otherwise.
///
/// `n` is capped at 15 s. Digital delay hold at 800 ms would decay for roughly
/// 270 s, so the cap is intentional. VST3 reports `n` as the tail length. In
/// CLAP, nih-plug maps `Tail(_)` to `CLAP_PROCESS_CONTINUE`, so `n` is ignored
/// and the plugin never goes idle while a delay with wet above zero is enabled,
/// even after long silence. Real-host behavior is not verified.
fn delay_process_status(board: &BoardRuntime, sample_rate: f32) -> ProcessStatus {
    match board_tail_samples(board, sample_rate) {
        0 => ProcessStatus::Normal,
        n => ProcessStatus::Tail(n),
    }
}

pub struct Meter {
    bits: AtomicU32,
}
impl Meter {
    pub fn new() -> Self {
        Self {
            bits: AtomicU32::new(0.0f32.to_bits()),
        }
    }
    pub fn store(&self, v: f32) {
        self.bits.store(v.to_bits(), Ordering::Relaxed);
    }
    pub fn load(&self) -> f32 {
        f32::from_bits(self.bits.load(Ordering::Relaxed))
    }
}
impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

/// Meter accumulators for one block. Only `*_rms_acc` and `rms_count` are
/// carried across blocks; peaks start at zero and are combined with the
/// previous peak by `next_peak`.
#[derive(Default)]
struct MeterState {
    input_peak: f32,
    input_rms_acc: f32,
    output_peak: f32,
    output_rms_acc: f32,
    rms_count: usize,
}

/// Time for a peak meter to fall to 1/e of its value, in seconds.
const PEAK_RELEASE_SECONDS: f32 = 0.3;

/// Editor ticks to wait before retrying a failed MIDI map write.
///
/// The editor ticks every 100 ms, so 50 ticks is roughly five seconds.
const MIDI_MAP_SAVE_RETRY_TICKS: u32 = 50;

/// Distinguishes the temporary files of concurrent writers, so two instances
/// (or the editor tick and the unload flush) never write the same temp file.
static MIDI_MAP_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Per-user home directory: `HOME`, else `USERPROFILE` when `HOME` is unset,
/// on every platform.
fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

/// Directory name used under the platform config directory.
const CONFIG_SUBDIR: &str = "open-guitar-sounds";

/// Resolves the per-user config directory for `os` from explicit inputs.
///
/// Pure so it can be tested without touching the real environment. `os` is a
/// value of [`std::env::consts::OS`]. Linux (and any other Unix) honors an
/// absolute `XDG_CONFIG_HOME`, then `<home>/.config`; macOS uses
/// `<home>/Library/Application Support`; Windows uses an absolute `%APPDATA%`,
/// then `<home>\AppData\Roaming`. `<home>` is the home directory (`HOME`, else
/// `USERPROFILE` when `HOME` is unset, on every platform). Empty and relative
/// environment values fall back to the home directory.
fn config_dir_from(
    os: &str,
    xdg_config_home: Option<std::ffi::OsString>,
    home: Option<std::path::PathBuf>,
    appdata: Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let non_empty = |v: Option<std::ffi::OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = home.filter(|h| !h.as_os_str().is_empty());
    match os {
        "windows" => non_empty(appdata)
            .filter(|p| p.is_absolute())
            .or_else(|| home.map(|h| h.join("AppData").join("Roaming"))),
        "macos" => home.map(|h| h.join("Library").join("Application Support")),
        _ => non_empty(xdg_config_home)
            .filter(|p| p.is_absolute())
            .or_else(|| home.map(|h| h.join(".config"))),
    }
}

/// Per-user config directory for the current platform.
fn config_dir() -> Option<std::path::PathBuf> {
    config_dir_from(
        std::env::consts::OS,
        std::env::var_os("XDG_CONFIG_HOME"),
        home_dir(),
        std::env::var_os("APPDATA"),
    )
}

/// Config directory used before platform directories (`~/.config` on every
/// OS).
///
/// Read-only migration fallback: reads use it when the platform path has no
/// file, but writes always target [`config_dir`]. On Linux the two paths can
/// be the same (`XDG_CONFIG_HOME` unset or relative and home `~/.config`), in
/// which case that directory is also the platform write location.
fn legacy_config_dir() -> Option<std::path::PathBuf> {
    Some(home_dir()?.join(".config"))
}

/// Removes leftover `midi-map.json.*.tmp` siblings from an interrupted write.
///
/// Callers hold [`SharedState::save_lock`], so this process never deletes a
/// temp file that it is still writing. Another process writing the same
/// per-user map can lose its temp file; its write then fails and is retried.
fn remove_orphan_tmp_files(path: &std::path::Path) {
    let (Some(parent), Some(file_name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let prefix = format!("{}.", file_name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".tmp") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Decays `current` toward zero for a block of `frames` at `sample_rate`.
///
/// The release is time based instead of per block, so the decay does not depend
/// on the host buffer size. `frames == 0` (and an invalid sample rate) returns
/// `current` unchanged. Allocation free: safe for the audio thread.
fn release_peak(current: f32, frames: usize, sample_rate: f32) -> f32 {
    if frames == 0 || !sample_rate.is_finite() || sample_rate <= 0.0 {
        return current;
    }
    let release = (-(frames as f32 / sample_rate) / PEAK_RELEASE_SECONDS).exp();
    current * release
}

/// Peak to publish after one block: the block's own peak wins over the
/// time-released previous peak.
fn next_peak(previous: f32, block_peak: f32, frames: usize, sample_rate: f32) -> f32 {
    block_peak.max(release_peak(previous, frames, sample_rate))
}

pub struct SharedState {
    pub input_peak: Meter,
    pub output_peak: Meter,
    pub input_rms: Meter,
    pub output_rms: Meter,
    pub midi_map: Mutex<MidiMap>,
    /// Set whenever the MIDI map changes (learn, preset load or Program
    /// Change). Only the UI tick and the plugin's `Drop` write the map to disk,
    /// and only while this flag is set. A clean flag means the file is current
    /// only while no write is in flight: writes swap it under `save_lock`.
    pub midi_map_dirty: AtomicBool,
    /// Editor ticks left before retrying a failed MIDI map write, so a broken
    /// config path is not hammered every 100 ms.
    pub midi_map_retry_ticks: AtomicU32,
    /// Set once the map was read from disk, so a host re-initialize does not
    /// re-read the file over a map that may have changed since.
    pub midi_map_seeded: AtomicBool,
    /// Serializes every MIDI map file read and write (tick, unload, other
    /// instances of this process), so renames and loads cannot interleave.
    pub save_lock: Mutex<()>,
    pub last_loaded_preset: Mutex<Option<String>>,
    /// Set by the editor after writing a preset into the host parameters, so
    /// the audio thread re-applies every parameter even when the values did not
    /// change (for example a preset that only reorders the chain).
    pub force_param_sync: AtomicBool,
    /// Test signal transport, written by the editor and read by the audio
    /// thread. Not saved with the plugin state: a reopened session always
    /// starts with the live input.
    pub test_playing: AtomicBool,
    /// Selected test source, encoded by [`Source::index`].
    pub test_source: AtomicU32,
    /// Editor to audio thread: a newly decoded WAV clip.
    pub clip_tx: crossbeam_channel::Sender<Box<WavClip>>,
    pub clip_rx: crossbeam_channel::Receiver<Box<WavClip>>,
    /// Audio thread to editor: the clip that was replaced, so it is freed on
    /// the editor thread and never on the audio thread.
    pub old_clip_tx: crossbeam_channel::Sender<Box<WavClip>>,
    pub old_clip_rx: crossbeam_channel::Receiver<Box<WavClip>>,
    /// Name of the clip sent to the audio thread. Editor only, so the label
    /// survives closing and reopening the editor.
    pub clip_name: Mutex<Option<String>>,
}

impl Default for SharedState {
    fn default() -> Self {
        let (clip_tx, clip_rx) = crossbeam_channel::bounded(1);
        let (old_clip_tx, old_clip_rx) = crossbeam_channel::bounded(1);
        Self {
            input_peak: Meter::new(),
            output_peak: Meter::new(),
            input_rms: Meter::new(),
            output_rms: Meter::new(),
            midi_map: Mutex::new(MidiMap::new()),
            midi_map_dirty: AtomicBool::new(false),
            midi_map_retry_ticks: AtomicU32::new(0),
            midi_map_seeded: AtomicBool::new(false),
            save_lock: Mutex::new(()),
            last_loaded_preset: Mutex::new(None),
            force_param_sync: AtomicBool::new(false),
            test_playing: AtomicBool::new(false),
            test_source: AtomicU32::new(0),
            clip_tx,
            clip_rx,
            old_clip_tx,
            old_clip_rx,
            clip_name: Mutex::new(None),
        }
    }
}

/// Last parameter values written to the board by [`OpenGuitarSounds::sync_params`].
///
/// `None` means "never applied", so the first call (and any call after a force
/// resync) writes every field. Comparing against the cached values lets edits
/// made directly on the board (MIDI CC, MIDI learn or a program-change preset)
/// survive the next block: the host parameter did not move, so it is not
/// written again.
///
/// Fixed fields only: no allocation, locks or file access on the audio thread.
#[derive(Default)]
struct ParamCache {
    input_gain_db: Option<f32>,
    output_gain_db: Option<f32>,
    chain_order: Option<i32>,
    gd_on: Option<bool>,
    gd_drive: Option<f32>,
    gd_tone: Option<f32>,
    gd_level: Option<f32>,
    as_on: Option<bool>,
    as_dist: Option<f32>,
    as_tone: Option<f32>,
    as_level: Option<f32>,
    ch_on: Option<bool>,
    ch_rate: Option<f32>,
    ch_depth: Option<f32>,
    ch_level: Option<f32>,
    ch_vibrato: Option<bool>,
    ph_on: Option<bool>,
    ph_speed: Option<f32>,
    dd_on: Option<bool>,
    dd_time: Option<f32>,
    dd_feedback: Option<f32>,
    dd_level: Option<f32>,
    dd_hold: Option<bool>,
    ad_on: Option<bool>,
    ad_rate: Option<f32>,
    ad_echo: Option<f32>,
    ad_intensity: Option<f32>,
    cab_on: Option<bool>,
    cab_low: Option<f32>,
    cab_mid: Option<f32>,
    cab_high: Option<f32>,
    cab_presence: Option<f32>,
    cab_output: Option<f32>,
}

/// Records `value` and reports whether it differs from the cached value.
///
/// Floats are compared bitwise so a NaN or `-0.0` change is still detected and
/// two bit-identical values are never re-applied.
fn float_changed(cached: &mut Option<f32>, value: f32) -> bool {
    if cached.is_some_and(|prev| prev.to_bits() == value.to_bits()) {
        return false;
    }
    *cached = Some(value);
    true
}

fn bool_changed(cached: &mut Option<bool>, value: bool) -> bool {
    if *cached == Some(value) {
        return false;
    }
    *cached = Some(value);
    true
}

fn int_changed(cached: &mut Option<i32>, value: i32) -> bool {
    if *cached == Some(value) {
        return false;
    }
    *cached = Some(value);
    true
}

pub struct OpenGuitarSounds {
    params: Arc<OgsParams>,
    board: BoardRuntime,
    shared: Arc<SharedState>,
    /// Values already applied to `board`; see [`ParamCache`].
    param_cache: ParamCache,
    in_peak: f32,
    out_peak: f32,
    in_rms_acc: f32,
    out_rms_acc: f32,
    rms_count: usize,
    /// Host sample rate, set in `initialize`; used by the meter release.
    sample_rate: f32,
    /// Program changes are queued to a background thread that does the file IO.
    preset_tx: Option<crossbeam_channel::Sender<u8>>,
    preset_rx: Option<crossbeam_channel::Receiver<u8>>,
    /// Background preset loader, joined on drop after the sender is closed.
    preset_thread: Option<std::thread::JoinHandle<()>>,
    /// Latest preset loaded off the audio thread; read with `try_lock`.
    preset_slot: Arc<Mutex<Option<BoardPreset>>>,
    /// Incremented by the background loader after a preset is stored.
    preset_generation: Arc<AtomicU64>,
    /// Generation already applied to `board`.
    applied_generation: u64,
    /// Preallocated mono scratch buffer used to process the board one block at a
    /// time. Sized in `initialize`; never resized on the audio thread.
    scratch: Vec<f32>,
    /// Built-in test signal; replaces the input while the editor has it on.
    test_signal: TestSignal,
}

impl Default for OpenGuitarSounds {
    fn default() -> Self {
        let (preset_tx, preset_rx) = crossbeam_channel::bounded(8);
        Self {
            params: Arc::new(OgsParams::default()),
            board: make_default_board(),
            shared: Arc::new(SharedState::default()),
            param_cache: ParamCache::default(),
            in_peak: 0.0,
            out_peak: 0.0,
            in_rms_acc: 0.0,
            out_rms_acc: 0.0,
            rms_count: 0,
            sample_rate: 48_000.0,
            preset_tx: Some(preset_tx),
            preset_rx: Some(preset_rx),
            preset_thread: None,
            preset_slot: Arc::new(Mutex::new(None)),
            preset_generation: Arc::new(AtomicU64::new(0)),
            applied_generation: 0,
            scratch: Vec::new(),
            test_signal: TestSignal::new(),
        }
    }
}

impl Drop for OpenGuitarSounds {
    fn drop(&mut self) {
        // Close the channel first so the background thread's `recv()` returns,
        // then wait for it to finish. This never runs on the audio thread.
        drop(self.preset_tx.take());
        if let Some(handle) = self.preset_thread.take() {
            let _ = handle.join();
        }
        // Host thread: file IO is allowed here. Persist a pending learn or
        // preset change that the UI never had a chance to write. Ignores the
        // retry backoff, since this is the last chance to save. `Drop` is not
        // guaranteed on a crash or a hard host termination.
        self.shared.flush_midi_map();
    }
}

impl OpenGuitarSounds {
    /// Applies the editor's test signal state and takes a newly loaded clip.
    ///
    /// Real-time safe: atomics and non-blocking channel calls only. A new clip
    /// is taken only while the return channel has room, so the replaced clip
    /// can always be handed back to the editor instead of being freed here.
    fn sync_test_signal(&mut self) {
        let shared = &self.shared;
        if !shared.old_clip_tx.is_full() {
            if let Ok(clip) = shared.clip_rx.try_recv() {
                if let Some(old) = self.test_signal.swap_clip(clip) {
                    if let Err(err) = shared.old_clip_tx.try_send(old) {
                        // Unreachable with a single producer that checked
                        // for room, but leaking beats freeing on this thread.
                        std::mem::forget(err.into_inner());
                    }
                }
            }
        }
        let playing = shared.test_playing.load(Ordering::Relaxed);
        let source = Source::from_index(shared.test_source.load(Ordering::Relaxed));
        self.test_signal.set_state(playing, source);
    }

    fn sync_params(&mut self) {
        // A UI preset load writes the host parameters and then requests a full
        // re-apply, even when the new values equal the cached ones (for example
        // a preset that only reorders the chain).
        if self.shared.force_param_sync.swap(false, Ordering::Relaxed) {
            self.param_cache = ParamCache::default();
        }

        let p = &self.params;
        let cache = &mut self.param_cache;

        let input_db = p.input_gain.value();
        if float_changed(&mut cache.input_gain_db, input_db) {
            self.board.set_input_gain(db_to_gain(input_db));
        }
        let output_db = p.output_gain.value();
        if float_changed(&mut cache.output_gain_db, output_db) {
            self.board.set_output_gain(db_to_gain(output_db));
        }

        // Only recompute the chain order when the parameter changes. The order
        // is also written directly by program-change presets, so re-applying it
        // every block would undo them.
        let chain_order = p.chain_order.value();
        if int_changed(&mut cache.chain_order, chain_order) {
            ogs_core::board::index_to_order7_into(chain_order, &mut self.board.order);
        }

        // canonical indices: 0 OD (green), 1 DS (amber), 2 CH, 3 PH, 4 DD, 5 AD, 6 CAB
        let gd_on = p.gd_on.value();
        if bool_changed(&mut cache.gd_on, gd_on) {
            self.board.enabled[0] = gd_on;
        }
        let as_on = p.as_on.value();
        if bool_changed(&mut cache.as_on, as_on) {
            self.board.enabled[1] = as_on;
        }
        let ch_on = p.ch_on.value();
        if bool_changed(&mut cache.ch_on, ch_on) {
            self.board.enabled[2] = ch_on;
        }
        let ph_on = p.ph_on.value();
        if bool_changed(&mut cache.ph_on, ph_on) {
            self.board.enabled[3] = ph_on;
        }
        let dd_on = p.dd_on.value();
        if bool_changed(&mut cache.dd_on, dd_on) {
            self.board.enabled[4] = dd_on;
        }
        let ad_on = p.ad_on.value();
        if bool_changed(&mut cache.ad_on, ad_on) {
            self.board.enabled[5] = ad_on;
        }
        let cab_on = p.cab_on.value();
        if bool_changed(&mut cache.cab_on, cab_on) {
            self.board.enabled[6] = cab_on;
        }

        // Green Overdrive (Tube Screamer)
        if let Some(pedal) = self.board.pedal_mut(0) {
            let drive = p.gd_drive.value();
            if float_changed(&mut cache.gd_drive, drive) {
                pedal.set_param("drive", drive);
            }
            let tone = p.gd_tone.value();
            if float_changed(&mut cache.gd_tone, tone) {
                pedal.set_param("tone", tone);
            }
            let level = p.gd_level.value();
            if float_changed(&mut cache.gd_level, level) {
                pedal.set_param("level", level);
            }
        }
        // Amber Distortion (Boss DS-1)
        if let Some(pedal) = self.board.pedal_mut(1) {
            let dist = p.as_dist.value();
            if float_changed(&mut cache.as_dist, dist) {
                pedal.set_param("dist", dist);
            }
            let tone = p.as_tone.value();
            if float_changed(&mut cache.as_tone, tone) {
                pedal.set_param("tone", tone);
            }
            let level = p.as_level.value();
            if float_changed(&mut cache.as_level, level) {
                pedal.set_param("level", level);
            }
        }
        // Blue Chorus
        if let Some(pedal) = self.board.pedal_mut(2) {
            let rate = p.ch_rate.value();
            if float_changed(&mut cache.ch_rate, rate) {
                pedal.set_param("rate", rate);
            }
            let depth = p.ch_depth.value();
            if float_changed(&mut cache.ch_depth, depth) {
                pedal.set_param("depth", depth);
            }
            let level = p.ch_level.value();
            if float_changed(&mut cache.ch_level, level) {
                pedal.set_param("level", level);
            }
            let vibrato = p.ch_vibrato.value();
            if bool_changed(&mut cache.ch_vibrato, vibrato) {
                pedal.set_param("mode", if vibrato { 1.0 } else { 0.0 });
            }
        }
        // Phase 90
        if let Some(pedal) = self.board.pedal_mut(3) {
            let speed = p.ph_speed.value();
            if float_changed(&mut cache.ph_speed, speed) {
                pedal.set_param("speed", speed);
            }
        }
        // Digital Delay 3 (canonical slot 4)
        if let Some(pedal) = self.board.pedal_mut(4) {
            set_digital_delay_params(pedal.as_mut(), p, cache);
        }
        // Analog Delay 2 (canonical slot 5)
        if let Some(pedal) = self.board.pedal_mut(5) {
            set_analog_delay_params(pedal.as_mut(), p, cache);
        }
        // Cab Sim
        if let Some(pedal) = self.board.pedal_mut(6) {
            let low = p.cab_low.value();
            if float_changed(&mut cache.cab_low, low) {
                pedal.set_param("low", low);
            }
            let mid = p.cab_mid.value();
            if float_changed(&mut cache.cab_mid, mid) {
                pedal.set_param("mid", mid);
            }
            let high = p.cab_high.value();
            if float_changed(&mut cache.cab_high, high) {
                pedal.set_param("high", high);
            }
            let presence = p.cab_presence.value();
            if float_changed(&mut cache.cab_presence, presence) {
                pedal.set_param("presence", presence);
            }
            let output = p.cab_output.value();
            if float_changed(&mut cache.cab_output, output) {
                pedal.set_param("output", output);
            }
        }
    }
}

/// Apply the parameters of the Digital Delay 3 pedal (canonical slot 4).
fn set_digital_delay_params(pedal: &mut dyn Pedal, p: &OgsParams, cache: &mut ParamCache) {
    let time = p.dd_time.value();
    if float_changed(&mut cache.dd_time, time) {
        pedal.set_param("time", time);
    }
    let feedback = p.dd_feedback.value();
    if float_changed(&mut cache.dd_feedback, feedback) {
        pedal.set_param("feedback", feedback);
    }
    let level = p.dd_level.value();
    if float_changed(&mut cache.dd_level, level) {
        pedal.set_param("level", level);
    }
    let hold = p.dd_hold.value();
    if bool_changed(&mut cache.dd_hold, hold) {
        pedal.set_param("hold", if hold { 1.0 } else { 0.0 });
    }
}

/// Apply the parameters of the Analog Delay 2 pedal (canonical slot 5).
fn set_analog_delay_params(pedal: &mut dyn Pedal, p: &OgsParams, cache: &mut ParamCache) {
    let rate = p.ad_rate.value();
    if float_changed(&mut cache.ad_rate, rate) {
        pedal.set_param("repeat_rate", rate);
    }
    let echo = p.ad_echo.value();
    if float_changed(&mut cache.ad_echo, echo) {
        pedal.set_param("echo", echo);
    }
    let intensity = p.ad_intensity.value();
    if float_changed(&mut cache.ad_intensity, intensity) {
        pedal.set_param("intensity", intensity);
    }
}

fn apply_midi_target(board: &mut BoardRuntime, target: &MidiTarget, value: f32) {
    let v = value.clamp(0.0, 1.0);
    match target {
        MidiTarget::InputGain => board.set_input_gain(db_to_gain((v - 0.5) * 48.0)),
        MidiTarget::OutputGain => board.set_output_gain(db_to_gain((v - 0.5) * 48.0)),
        MidiTarget::PedalBypass { pedal } => {
            if let Some(i) = ogs_core::PEDAL_KINDS.iter().position(|k| k.id() == pedal) {
                board.enabled[i] = v >= 0.5;
            }
        }
        MidiTarget::PedalParam { pedal, param } => {
            if let Some(i) = ogs_core::PEDAL_KINDS.iter().position(|k| k.id() == pedal) {
                if let Some(p) = board.pedal_mut(i) {
                    p.set_param(param, v);
                }
            }
        }
    }
}

/// Mixes one chunk of `out.len()` frames starting at `start` from every channel
/// into `out`, averaging across channels. Mono input is copied unchanged and
/// more than two channels are averaged as well.
fn mix_channels_into(channels: &mut [&mut [f32]], start: usize, out: &mut [f32]) {
    let len = out.len();
    match channels {
        [] => {}
        [mono] => out.copy_from_slice(&mono[start..start + len]),
        [first, rest @ ..] => {
            out.copy_from_slice(&first[start..start + len]);
            for channel in rest.iter() {
                for (i, sample) in out.iter_mut().enumerate() {
                    *sample += channel[start + i];
                }
            }
            let scale = 1.0 / (rest.len() + 1) as f32;
            for sample in out.iter_mut() {
                *sample *= scale;
            }
        }
    }
}

/// Copies the processed mono chunk to every output channel.
fn write_channels_from(channels: &mut [&mut [f32]], start: usize, src: &[f32]) {
    for channel in channels.iter_mut() {
        channel[start..start + src.len()].copy_from_slice(src);
    }
}

/// Upper bound for the scratch allocation. Hosts may report an absurd
/// `max_buffer_size`; anything above this is capped and processed in chunks.
const MAX_SCRATCH_SAMPLES: usize = 1 << 20;

/// Sanitized scratch length for a host-reported maximum block size.
fn scratch_size(max_block: usize) -> usize {
    max_block.clamp(1, MAX_SCRATCH_SAMPLES)
}

/// Runs the board over `channels`, one scratch-sized block at a time.
///
/// The board is a mono processor: each chunk is mixed down to `scratch`,
/// processed by `board` once, metered, then copied back to every channel. When
/// the host sends more frames than `scratch` holds, the block is split into
/// scratch-sized chunks and processed in order, so no allocation is needed.
///
/// `scratch` is preallocated in `initialize`. An empty scratch can only happen
/// when `initialize` did not run (for example a host that skips it); in that
/// case the input and the meters are left untouched, and nothing is allocated
/// on the audio thread.
///
/// While `test` is playing, its signal replaces the mixed-down input before the
/// input meter, so the meters and the board both see the test signal.
fn process_channels(
    board: &mut BoardRuntime,
    scratch: &mut [f32],
    channels: &mut [&mut [f32]],
    meters: &mut MeterState,
    mut test: Option<&mut TestSignal>,
) {
    if scratch.is_empty() || channels.is_empty() {
        return;
    }
    let frames = channels[0].len();
    debug_assert!(channels.iter().all(|channel| channel.len() == frames));
    let mut start = 0;
    while start < frames {
        let len = (frames - start).min(scratch.len());
        {
            let mono = &mut scratch[..len];
            mix_channels_into(channels, start, mono);
            if let Some(test) = test.as_deref_mut() {
                test.render(mono);
            }
            for &sample in mono.iter() {
                meters.input_peak = meters.input_peak.max(sample.abs());
                meters.input_rms_acc += sample * sample;
            }
        }
        board.process(&mut scratch[..len]);
        {
            let mono = &scratch[..len];
            for &sample in mono.iter() {
                meters.output_peak = meters.output_peak.max(sample.abs());
                meters.output_rms_acc += sample * sample;
            }
            meters.rms_count += len;
            write_channels_from(channels, start, mono);
        }
        start += len;
    }
}

impl SharedState {
    /// Per-user MIDI map path, in the platform config directory.
    ///
    /// The path is global to the user, not per plugin instance. All writes go
    /// here.
    fn midi_map_path() -> Option<std::path::PathBuf> {
        Some(config_dir()?.join(CONFIG_SUBDIR).join("midi-map.json"))
    }

    /// Read-only fallback: the map location used before platform directories.
    fn legacy_midi_map_path() -> Option<std::path::PathBuf> {
        Some(
            legacy_config_dir()?
                .join(CONFIG_SUBDIR)
                .join("midi-map.json"),
        )
    }

    /// Picks the file to read: the current path, or the legacy one when only
    /// that exists.
    ///
    /// Split out from [`Self::midi_map_read_path`] so the precedence can be
    /// tested with temporary paths instead of the real environment. When
    /// neither file exists the current path is returned, so a later write
    /// creates the file at the new location.
    fn midi_map_read_path_from(
        current: Option<std::path::PathBuf>,
        legacy: Option<std::path::PathBuf>,
    ) -> Option<std::path::PathBuf> {
        if let Some(path) = current.as_ref().filter(|p| p.exists()) {
            return Some(path.clone());
        }
        match legacy {
            Some(legacy) if legacy.exists() => Some(legacy),
            _ => current,
        }
    }

    /// Picks the file to read: the current path, or the legacy one when only
    /// that exists. A stale legacy file is ignored once the current one exists.
    fn midi_map_read_path() -> Option<std::path::PathBuf> {
        Self::midi_map_read_path_from(Self::midi_map_path(), Self::legacy_midi_map_path())
    }

    fn load_midi_map_from_disk(&self) {
        if let Some(path) = Self::midi_map_read_path() {
            self.seed_midi_map_from_path(&path);
        } else {
            // Nothing to load, but do not retry on every re-initialize.
            self.midi_map_seeded.store(true, Ordering::Relaxed);
        }
    }

    /// Loads the map from `path` at most once for this instance.
    ///
    /// A host re-initialize must not restart the save/load interleaving, so the
    /// first call (successful or not) is the only one that reads the file.
    ///
    /// Returns whether the map was loaded.
    fn seed_midi_map_from_path(&self, path: &std::path::Path) -> bool {
        if self.midi_map_seeded.swap(true, Ordering::Relaxed) {
            return false;
        }
        self.load_midi_map_from_path(path)
    }

    /// Replaces the shared map with the JSON at `path`, when safe.
    ///
    /// A dirty map means the in-memory state has edits that were not written
    /// yet (for example a learn made before the host re-initialized the
    /// plugin), so the file is not allowed to overwrite it. The read holds
    /// [`Self::save_lock`], so it cannot race a write or a rename in this
    /// process. Nothing is cleared on a missing or invalid file, and a learn
    /// that lands while the file is read wins: the final check happens under
    /// the map lock, which the audio thread holds while learning.
    ///
    /// Returns whether the map was loaded.
    fn load_midi_map_from_path(&self, path: &std::path::Path) -> bool {
        let _save_guard = self.save_lock.lock();
        self.load_midi_map_from_path_locked(path)
    }

    fn load_midi_map_from_path_locked(&self, path: &std::path::Path) -> bool {
        remove_orphan_tmp_files(path);
        if self.midi_map_dirty.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(json) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(mut map) = serde_json::from_str::<MidiMap>(&json) else {
            return false;
        };
        // Deserialized vectors do not keep the learning headroom.
        map.reserve_capacity();

        let mut current = self.midi_map.lock();
        // A learn during the read marks the map dirty while holding this lock.
        if self.midi_map_dirty.load(Ordering::Relaxed) {
            return false;
        }
        *current = map;
        true
    }

    /// Writes `map` to `path` as pretty JSON, creating parent directories.
    ///
    /// The JSON goes to a unique `midi-map.json.<pid>.<counter>.tmp` sibling,
    /// is synced, and then renamed over the target, so readers only ever see a
    /// complete file (atomic replacement). Power-loss durability is not
    /// guaranteed: the parent directory is not fsynced, and a crash can lose
    /// the last write. Split out from [`Self::save_midi_map_if_dirty`] so tests
    /// can use a temporary path. Never called from the audio thread.
    fn save_midi_map_to(path: &std::path::Path, map: &MidiMap) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(map)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

        let Some(file_name) = path.file_name() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "MIDI map path has no file name",
            ));
        };
        remove_orphan_tmp_files(path);
        let counter = MIDI_MAP_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = file_name.to_os_string();
        tmp_name.push(format!(".{}.{counter}.tmp", std::process::id()));
        let tmp = path.with_file_name(tmp_name);

        let mut file = std::fs::File::create(&tmp)?;
        if let Err(err) = file
            .write_all(json.as_bytes())
            .and_then(|()| file.sync_all())
        {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        drop(file);
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(())
    }

    /// Persists the MIDI map once if it changed since the last write.
    ///
    /// Returns whether a file was written. Called from the UI tick, so a failed
    /// write is retried after [`MIDI_MAP_SAVE_RETRY_TICKS`] ticks instead of on
    /// every tick.
    pub fn save_midi_map_if_dirty(&self) -> bool {
        // Fast path for the UI tick: no platform config directory lookup or
        // allocation while the map is unchanged.
        if !self.midi_map_dirty.load(Ordering::Relaxed) {
            return false;
        }
        match Self::midi_map_path() {
            Some(path) => self.save_midi_map_if_dirty_with(&path, true),
            None => {
                // No config directory: keep the change pending and retry later.
                self.midi_map_retry_ticks
                    .store(MIDI_MAP_SAVE_RETRY_TICKS, Ordering::Relaxed);
                false
            }
        }
    }

    /// Persists the map on unload, ignoring the retry backoff.
    pub fn flush_midi_map(&self) -> bool {
        if !self.midi_map_dirty.load(Ordering::Relaxed) {
            return false;
        }
        match Self::midi_map_path() {
            Some(path) => self.save_midi_map_if_dirty_with(&path, false),
            None => false,
        }
    }

    /// Writes the map if it changed, holding [`Self::save_lock`] for the write.
    ///
    /// The dirty flag is swapped before the write, so a learn that lands during
    /// the write (on the audio thread) leaves the flag set and queues another
    /// write. A clean flag therefore only means the file is current while no
    /// write is in flight; it is cleared again by the next write.
    fn save_midi_map_if_dirty_with(&self, path: &std::path::Path, honor_backoff: bool) -> bool {
        let _save_guard = self.save_lock.lock();
        if !self.midi_map_dirty.load(Ordering::Relaxed) {
            self.midi_map_retry_ticks.store(0, Ordering::Relaxed);
            return false;
        }
        if honor_backoff {
            let wait = self.midi_map_retry_ticks.load(Ordering::Relaxed);
            if wait > 0 {
                self.midi_map_retry_ticks.store(wait - 1, Ordering::Relaxed);
                return false;
            }
        }
        if !self.midi_map_dirty.swap(false, Ordering::Relaxed) {
            return false;
        }
        let map = self.midi_map.lock().clone();
        match Self::save_midi_map_to(path, &map) {
            Ok(()) => {
                self.midi_map_retry_ticks.store(0, Ordering::Relaxed);
                true
            }
            Err(_) => {
                // Keep the change pending and back off before the next try.
                self.midi_map_dirty.store(true, Ordering::Relaxed);
                self.midi_map_retry_ticks
                    .store(MIDI_MAP_SAVE_RETRY_TICKS, Ordering::Relaxed);
                false
            }
        }
    }

    /// Flags the MIDI map as changed so the next tick writes it.
    pub fn mark_midi_map_dirty(&self) {
        self.midi_map_dirty.store(true, Ordering::Relaxed);
    }

    /// Applies a CC while a learn is armed and flags the map when it changed.
    ///
    /// Audio-thread safe: the flag update is one relaxed atomic store.
    fn on_learn_cc(&self, map: &mut MidiMap, cc: u8, channel: u8, value: u8) -> bool {
        let mapped = map.on_cc(cc, channel, value).is_some();
        if mapped {
            self.mark_midi_map_dirty();
        }
        mapped
    }
}

impl OpenGuitarSounds {
    /// Meter accumulators for the next block.
    ///
    /// Peaks start at zero so each block only reports what it measured; the
    /// previous peak is combined afterwards by [`next_peak`]. RMS energy and
    /// the sample count carry over between blocks and are reset by `reset`.
    fn block_meter_state(&self) -> MeterState {
        MeterState {
            input_peak: 0.0,
            input_rms_acc: self.in_rms_acc,
            output_peak: 0.0,
            output_rms_acc: self.out_rms_acc,
            rms_count: self.rms_count,
        }
    }
}

/// Candidate files for a MIDI program number, in lookup order.
///
/// Looks in the per-user config directory first, then the read-only legacy
/// `~/.config` location. The host's working directory is deliberately not
/// used: it is unpredictable in a DAW and would let any directory inject
/// presets.
fn program_preset_candidates(
    config: Option<&std::path::Path>,
    legacy: Option<&std::path::Path>,
    program: u8,
) -> Vec<std::path::PathBuf> {
    let file = format!("{program:02}.ogsboard");
    let mut candidates: Vec<std::path::PathBuf> = Vec::with_capacity(2);
    for dir in [config, legacy].into_iter().flatten() {
        let path = dir.join(CONFIG_SUBDIR).join("presets").join(&file);
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    }
    candidates
}

/// Locate and load the preset for a MIDI program number from the per-user
/// config directory, falling back to the legacy location. Called from the
/// background preset loader only; never from the audio thread.
fn load_program_preset(program: u8) -> Option<BoardPreset> {
    let config = config_dir();
    let legacy = legacy_config_dir();
    program_preset_candidates(config.as_deref(), legacy.as_deref(), program)
        .iter()
        .find_map(|path| BoardPreset::load_json(path).ok())
}

impl Plugin for OpenGuitarSounds {
    const NAME: &'static str = "Open Guitar Sounds";
    const VENDOR: &'static str = "Open Guitar Sounds";
    const URL: &'static str = "https://github.com/andrealb92/open-guitar-sounds";
    const EMAIL: &'static str = "andrealb92@users.noreply.github.com";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const MIDI_OUTPUT: MidiConfig = MidiConfig::None;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        editor::create(
            self.params.clone(),
            self.params.editor_state.clone(),
            self.shared.clone(),
        )
    }

    fn initialize(
        &mut self,
        _layout: &AudioIOLayout,
        config: &BufferConfig,
        _ctx: &mut impl InitContext<Self>,
    ) -> bool {
        // The scratch buffer is allocated in `initialize` with the sanitized
        // host `max_buffer_size`, matching what `BoardRuntime::prepare` sees.
        // If a host sends a larger block anyway, `process_channels` chunks it
        // without allocating.
        let scratch_len = scratch_size(config.max_buffer_size as usize);
        let mut scratch = Vec::new();
        if scratch.try_reserve_exact(scratch_len).is_err() {
            // Do not panic or abort on hosts that report an impossible block
            // size; let the host fall back to another configuration.
            return false;
        }
        scratch.resize(scratch_len, 0.0);
        self.scratch = scratch;
        self.sample_rate = config.sample_rate;
        self.board.prepare(config.sample_rate, scratch_len);
        self.test_signal.prepare(config.sample_rate);
        self.shared.load_midi_map_from_disk();
        self.sync_params();

        // Program changes are loaded on a background thread. The audio thread
        // only pushes the program number into this bounded channel.
        if let Some(preset_rx) = self.preset_rx.take() {
            let preset_slot = self.preset_slot.clone();
            let preset_generation = self.preset_generation.clone();
            let shared = self.shared.clone();
            self.preset_thread = Some(std::thread::spawn(move || {
                while let Ok(program) = preset_rx.recv() {
                    let Some(preset) = load_program_preset(program) else {
                        continue;
                    };
                    // Restore learning headroom before handing the map over.
                    // `Vec::clone` only reserves the current length, so the
                    // cloned map needs its own reserve call. The map stored in
                    // the preset is never read by the audio thread.
                    let mut midi_map = preset.midi_map.clone();
                    midi_map.reserve_capacity();
                    {
                        // Mark dirty before releasing the lock, matching the
                        // learn path and the UI preset load.
                        let mut guard = shared.midi_map.lock();
                        *guard = midi_map;
                        shared.mark_midi_map_dirty();
                    }
                    *preset_slot.lock() = Some(preset);
                    // Publish the preset before the generation bump.
                    preset_generation.fetch_add(1, Ordering::Release);
                }
            }));
        }
        true
    }

    fn reset(&mut self) {
        self.board.reset();
        self.test_signal.reset();
        self.in_peak = 0.0;
        self.out_peak = 0.0;
        self.in_rms_acc = 0.0;
        self.out_rms_acc = 0.0;
        self.rms_count = 0;
        self.shared.input_peak.store(0.0);
        self.shared.output_peak.store(0.0);
        self.shared.input_rms.store(0.0);
        self.shared.output_rms.store(0.0);
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.sync_params();

        // Apply a preset loaded by the background thread without ever blocking
        // the audio thread. If the lock is busy, retry on the next block.
        //
        // Limitation: `try_lock` never blocks, but dropping a `parking_lot`
        // guard can wake a waiter. That wake-up is off the hot path and only
        // happens while the background loader is publishing a preset; replacing
        // this shared slot with a wait-free SPSC hand-off is left for later.
        let generation = self.preset_generation.load(Ordering::Acquire);
        if generation != self.applied_generation {
            if let Some(preset) = self.preset_slot.try_lock() {
                if let Some(preset) = preset.as_ref() {
                    // Borrow the preset instead of cloning it: dropping its
                    // Strings here would free memory on the audio thread.
                    self.board.sync_from_board(&preset.board);
                    self.applied_generation = generation;
                }
            }
        }

        // MIDI: CC 60-66 bypass (absolute), CC 20/21 gain, PC loads .ogsboard by index.
        // Also supports MidiMap learn/mappings from core.
        while let Some(event) = context.next_event() {
            match event {
                NoteEvent::MidiCC {
                    cc, value, channel, ..
                } => {
                    let v = value.clamp(0.0, 1.0);
                    let v7 = (v * 127.0).round() as u8;
                    let mut learned = false;
                    if let Some(mut map) = self.shared.midi_map.try_lock() {
                        let learn_armed = map.learn_target.is_some();
                        if learn_armed {
                            // With the map lock acquired, an armed learn
                            // consumes the CC even when the buffer is full. If
                            // `try_lock` fails above, the raw CC handler below
                            // still runs for this block (rare).
                            self.shared.on_learn_cc(&mut map, cc, channel, v7);
                            learned = true;
                        } else {
                            for (target, mapped) in map.value_for(cc, channel, v7) {
                                apply_midi_target(&mut self.board, target, mapped);
                            }
                        }
                    }
                    if !learned {
                        match cc {
                            60 => self.board.enabled[0] = v >= 0.5,
                            61 => self.board.enabled[1] = v >= 0.5,
                            62 => self.board.enabled[2] = v >= 0.5,
                            63 => self.board.enabled[3] = v >= 0.5,
                            64 => self.board.enabled[4] = v >= 0.5,
                            65 => self.board.enabled[5] = v >= 0.5,
                            66 => self.board.enabled[6] = v >= 0.5,
                            20 => self.board.set_input_gain(db_to_gain((v - 0.5) * 48.0)),
                            21 => self.board.set_output_gain(db_to_gain((v - 0.5) * 48.0)),
                            _ => {}
                        }
                    }
                }
                NoteEvent::MidiProgramChange { program, .. } => {
                    // Asynchronous: the background loader reads the file and
                    // the preset is applied at the start of a later block.
                    if let Some(tx) = &self.preset_tx {
                        let _ = tx.try_send(program);
                    }
                }
                _ => {}
            }
        }

        self.sync_test_signal();

        let frames = buffer.samples();
        // A host without a usable scratch buffer or without channels processes
        // nothing; leave the peaks, accumulators and published meters untouched.
        if !self.scratch.is_empty() && buffer.channels() > 0 && frames > 0 {
            let mut meters = self.block_meter_state();

            // The board is mono: mix the channels down, run the whole block (or
            // chunks of it), then copy the result to every channel. Calling
            // `BoardRuntime::process` once per block keeps the pedals' per-block
            // coefficient updates out of the sample loop. `process_channels`
            // never allocates; the scratch buffer comes from `initialize`.
            process_channels(
                &mut self.board,
                &mut self.scratch,
                buffer.as_slice(),
                &mut meters,
                Some(&mut self.test_signal),
            );
            // Peaks fall to 1/e in `PEAK_RELEASE_SECONDS`, independent of the
            // host block size. The peak measured in this block wins over the
            // released previous one.
            self.in_peak = next_peak(self.in_peak, meters.input_peak, frames, self.sample_rate);
            self.out_peak = next_peak(self.out_peak, meters.output_peak, frames, self.sample_rate);
            self.in_rms_acc = meters.input_rms_acc;
            self.out_rms_acc = meters.output_rms_acc;
            self.rms_count = meters.rms_count;
            if self.rms_count >= 1024 {
                let n = self.rms_count as f32;
                let in_rms = (self.in_rms_acc / n).sqrt();
                let out_rms = (self.out_rms_acc / n).sqrt();
                self.shared.input_rms.store(in_rms);
                self.shared.output_rms.store(out_rms);
                self.in_rms_acc = 0.0;
                self.out_rms_acc = 0.0;
                self.rms_count = 0;
            }
            self.shared.input_peak.store(self.in_peak);
            self.shared.output_peak.store(self.out_peak);
        }
        if self.test_signal.is_playing() {
            // The live input may be silent, so the host must keep calling
            // `process` for the test signal to play.
            ProcessStatus::KeepAlive
        } else {
            delay_process_status(&self.board, self.sample_rate)
        }
    }
}

impl ClapPlugin for OpenGuitarSounds {
    const CLAP_ID: &'static str = "io.github.andrealb92.open-guitar-sounds";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Open Guitar Sounds - virtual pedalboard");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Stereo,
        ClapFeature::Mono,
    ];
}

impl Vst3Plugin for OpenGuitarSounds {
    const VST3_CLASS_ID: [u8; 16] = *b"OpenGuitarSound1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Fx, Vst3SubCategory::Distortion];
}

nih_export_clap!(OpenGuitarSounds);
nih_export_vst3!(OpenGuitarSounds);

#[cfg(test)]
mod tests {
    use super::*;

    fn os(s: &str) -> Option<std::ffi::OsString> {
        Some(s.into())
    }

    fn home(s: &str) -> Option<std::path::PathBuf> {
        Some(s.into())
    }

    #[test]
    fn config_dir_linux_prefers_absolute_xdg() {
        // A path with a root but no drive letter is not absolute on a Windows host.
        let xdg = if cfg!(windows) { "C:/xdg" } else { "/xdg" };
        let dir = config_dir_from("linux", os(xdg), home("/home/u"), None);
        assert_eq!(dir, Some(xdg.into()));
        let dir = config_dir_from("linux", None, home("/home/u"), None);
        assert_eq!(dir, Some("/home/u/.config".into()));
        // Empty and relative values are ignored, per the XDG spec.
        let dir = config_dir_from("linux", os(""), home("/home/u"), None);
        assert_eq!(dir, Some("/home/u/.config".into()));
        let dir = config_dir_from("linux", os("rel"), home("/home/u"), None);
        assert_eq!(dir, Some("/home/u/.config".into()));
        assert_eq!(config_dir_from("linux", None, None, None), None);
    }

    #[test]
    fn config_dir_macos_uses_application_support() {
        let dir = config_dir_from("macos", os("/xdg"), home("/Users/u"), None);
        assert_eq!(dir, Some("/Users/u/Library/Application Support".into()));
        assert_eq!(config_dir_from("macos", None, None, None), None);
    }

    #[test]
    fn config_dir_windows_uses_appdata() {
        // `is_absolute` follows the host platform, so build a path that is
        // absolute on it.
        let appdata = if cfg!(windows) { "C:/Roam" } else { "/Roam" };
        let dir = config_dir_from("windows", None, home("C:/Users/u"), os(appdata));
        assert_eq!(dir, Some(appdata.into()));
        // Empty and relative values are ignored, like `XDG_CONFIG_HOME` on Linux.
        let fallback = || Some(std::path::Path::new("C:/Users/u/AppData/Roaming").into());
        let dir = config_dir_from("windows", None, home("C:/Users/u"), os(""));
        assert_eq!(dir, fallback());
        let dir = config_dir_from("windows", None, home("C:/Users/u"), os("rel"));
        assert_eq!(dir, fallback());
        // APPDATA alone is enough; a relative value without a home fails.
        assert_eq!(config_dir_from("windows", None, None, os("rel")), None);
        assert_eq!(config_dir_from("windows", None, None, os("")), None);
    }

    #[test]
    fn midi_map_read_path_prefers_the_current_location() {
        let dir = temp_dir("read-path");
        let current = dir.join("current").join("midi-map.json");
        let legacy = dir.join("legacy").join("midi-map.json");

        // Neither file exists: the current path is returned for a later write.
        assert_eq!(
            SharedState::midi_map_read_path_from(Some(current.clone()), Some(legacy.clone())),
            Some(current.clone())
        );

        // Only the legacy file exists: it is used.
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, "{}").unwrap();
        assert_eq!(
            SharedState::midi_map_read_path_from(Some(current.clone()), Some(legacy.clone())),
            Some(legacy.clone())
        );

        // Both exist: the new location wins and the stale legacy file is ignored.
        std::fs::create_dir_all(current.parent().unwrap()).unwrap();
        std::fs::write(&current, "{}").unwrap();
        assert_eq!(
            SharedState::midi_map_read_path_from(Some(current.clone()), Some(legacy.clone())),
            Some(current.clone())
        );

        // No paths at all.
        assert_eq!(SharedState::midi_map_read_path_from(None, None), None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    use ogs_core::board::Board;
    use ogs_core::pedal::{PedalCategory, PedalControl, PedalMeta};
    use ogs_core::PedalKind;

    const SR: f32 = 48_000.0;

    fn board_with(enabled: &[(PedalKind, &[(&str, f32)])]) -> BoardRuntime {
        let mut board = make_default_board();
        board.enabled = [false; PEDAL_KINDS.len()];
        for (kind, params) in enabled {
            let idx = PEDAL_KINDS.iter().position(|k| k == kind).unwrap();
            board.enabled[idx] = true;
            for (id, v) in *params {
                board.pedals[idx].set_param(id, *v);
            }
        }
        board
    }

    #[test]
    fn delay_tail_is_zero_without_wet_signal_or_with_bad_input() {
        assert_eq!(delay_tail_samples(400.0, 0.5, 0.0, SR), 0);
        assert_eq!(delay_tail_samples(0.0, 0.5, 0.5, SR), 0);
        assert_eq!(delay_tail_samples(400.0, 0.5, 0.5, 0.0), 0);
        assert_eq!(delay_tail_samples(400.0, 0.5, 0.5, f32::NAN), 0);
        assert_eq!(delay_tail_samples(f32::NAN, 0.5, 0.5, SR), 0);
        assert_eq!(delay_tail_samples(400.0, f32::NAN, 0.5, SR), 0);
    }

    #[test]
    fn delay_tail_follows_time_and_feedback() {
        // Without feedback only the first repeat rings: two delay times.
        assert_eq!(delay_tail_samples(100.0, 0.0, 0.5, SR), 2 * 4_800);
        // 0.5 feedback: ceil(ln 0.001 / ln 0.5) = 10 repeats, plus one.
        assert_eq!(delay_tail_samples(100.0, 0.5, 0.5, SR), 11 * 4_800);
        // More feedback and more time both lengthen it.
        assert!(delay_tail_samples(100.0, 0.8, 0.5, SR) > delay_tail_samples(100.0, 0.5, 0.5, SR));
        assert!(delay_tail_samples(200.0, 0.5, 0.5, SR) > delay_tail_samples(100.0, 0.5, 0.5, SR));
        // The repeats are below the floor once the tail is over.
        let n = delay_tail_samples(100.0, 0.7, 0.5, SR) as f32;
        assert!(0.7_f32.powf(n / 4_800.0 - 1.0) <= TAIL_DECAY_FLOOR);
    }

    #[test]
    fn delay_tail_is_bounded_at_the_worst_case() {
        let max = (MAX_TAIL_SECONDS * SR) as u32;
        // Digital delay at 800 ms with hold (0.98 feedback) hits the clamp.
        assert_eq!(delay_tail_samples(800.0, 0.98, 1.0, SR), max);
        // Even an out-of-range feedback cannot exceed it.
        assert_eq!(delay_tail_samples(800.0, 5.0, 1.0, SR), max);
        assert_eq!(delay_tail_samples(800.0, f32::INFINITY, 1.0, SR), 0);
        assert!(delay_tail_samples(800.0, 0.98, 1.0, 1.0e9) > 0);
    }

    #[test]
    fn process_status_reports_the_enabled_delay_state() {
        // No delay enabled: no tail, whatever the other pedals do.
        let board = board_with(&[(PedalKind::GreenOverdrive, &[])]);
        assert_eq!(delay_process_status(&board, SR), ProcessStatus::Normal);

        // Digital delay: 100 ms (knob ~0.111), feedback knob 0.5, level 0.5.
        let digital = |level: f32, hold: f32| {
            board_with(&[(
                PedalKind::DigitalDelay3,
                &[
                    ("time", (100.0 - 12.5) / (800.0 - 12.5)),
                    ("feedback", 0.5),
                    ("level", level),
                    ("hold", hold),
                ],
            )])
        };
        let fb = 0.5 * 0.95;
        let expected = delay_tail_samples(100.0, fb, 0.5, SR);
        assert!(expected > 0);
        assert_eq!(
            delay_process_status(&digital(0.5, 0.0), SR),
            ProcessStatus::Tail(expected)
        );
        // Zero wet level: nothing to ring out.
        assert_eq!(
            delay_process_status(&digital(0.0, 0.0), SR),
            ProcessStatus::Normal
        );
        // Hold raises the feedback to 0.98 and lengthens the tail.
        match delay_process_status(&digital(0.5, 1.0), SR) {
            ProcessStatus::Tail(n) => assert!(n > expected),
            other => panic!("expected a tail, got {other:?}"),
        }

        // Analog delay at its slowest and most resonant stays bounded by its
        // real limits (300 ms, feedback 0.874).
        let analog = board_with(&[(
            PedalKind::AnalogDelay2,
            &[("repeat_rate", 1.0), ("echo", 0.95), ("intensity", 1.0)],
        )]);
        assert_eq!(
            delay_process_status(&analog, SR),
            ProcessStatus::Tail(delay_tail_samples(300.0, 0.95 * 0.92, 1.0, SR))
        );
        let analog_off = board_with(&[(
            PedalKind::AnalogDelay2,
            &[("repeat_rate", 1.0), ("echo", 0.95), ("intensity", 0.0)],
        )]);
        assert_eq!(delay_process_status(&analog_off, SR), ProcessStatus::Normal);

        // A disabled delay reports nothing even with knobs up.
        let mut off = digital(0.5, 1.0);
        off.enabled = [false; PEDAL_KINDS.len()];
        assert_eq!(delay_process_status(&off, SR), ProcessStatus::Normal);
    }

    #[test]
    fn program_preset_candidates_try_config_then_legacy() {
        let config = std::path::Path::new("config");
        let legacy = std::path::Path::new("legacy");
        let candidates = program_preset_candidates(Some(config), Some(legacy), 7);
        assert_eq!(
            candidates,
            vec![
                config.join("open-guitar-sounds/presets/07.ogsboard"),
                legacy.join("open-guitar-sounds/presets/07.ogsboard"),
            ]
        );
        // No cwd-relative fallback: every candidate is under a known directory.
        assert!(candidates
            .iter()
            .all(|p| p.starts_with(config) || p.starts_with(legacy)));
    }

    #[test]
    fn program_preset_candidates_dedup_when_dirs_match() {
        let dir = std::path::Path::new("same");
        assert_eq!(program_preset_candidates(Some(dir), Some(dir), 0).len(), 1);
    }

    #[test]
    fn program_preset_candidates_are_empty_without_directories() {
        assert!(program_preset_candidates(None, None, 0).is_empty());
    }

    #[derive(Default)]
    struct RecordingPedal {
        params: Vec<(String, f32)>,
    }

    static RECORDING_META: PedalMeta = PedalMeta {
        id: "recording",
        display_name_generic: "Recording",
        inspired_by: "",
        brand_inspired: "",
        category: PedalCategory::Delay,
        controls: &[] as &[PedalControl],
        short_description: "",
    };

    impl Pedal for RecordingPedal {
        fn meta(&self) -> &'static PedalMeta {
            &RECORDING_META
        }
        fn prepare(&mut self, _sample_rate: f32, _max_block: usize) {}
        fn reset(&mut self) {}
        fn process(&mut self, _buffer: &mut [f32]) {}
        fn set_param(&mut self, id: &str, value: f32) {
            self.params.push((id.to_string(), value));
        }
        fn get_param(&self, id: &str) -> f32 {
            // Later writes win, matching the real pedals' setter behavior.
            self.params
                .iter()
                .rev()
                .find(|(key, _)| key == id)
                .map(|(_, value)| *value)
                .unwrap_or(0.0)
        }
    }

    fn recorded_keys(pedal: &RecordingPedal) -> Vec<&str> {
        pedal.params.iter().map(|(k, _)| k.as_str()).collect()
    }

    /// Board with seven pass-through pedals, used to check the channel
    /// downmix/write-back without DSP colouring the signal.
    fn identity_board() -> BoardRuntime {
        let pedals: Vec<Box<dyn Pedal>> = (0..7)
            .map(|_| Box::new(RecordingPedal::default()) as Box<dyn Pedal>)
            .collect();
        BoardRuntime::new(pedals)
    }

    /// Emits silence first, then the previous input sample. Its state must
    /// survive across `board.process` calls for chunking to be correct.
    #[derive(Default)]
    struct OneSampleDelay {
        prev: f32,
    }

    impl Pedal for OneSampleDelay {
        fn meta(&self) -> &'static PedalMeta {
            &RECORDING_META
        }
        fn prepare(&mut self, _sample_rate: f32, _max_block: usize) {}
        fn reset(&mut self) {
            self.prev = 0.0;
        }
        fn process(&mut self, buffer: &mut [f32]) {
            for s in buffer.iter_mut() {
                std::mem::swap(&mut *s, &mut self.prev);
            }
        }
        fn set_param(&mut self, _id: &str, _value: f32) {}
        fn get_param(&self, _id: &str) -> f32 {
            0.0
        }
    }

    /// Board with a single one-sample delay in slot 0 and the rest bypassed.
    fn delay_board() -> BoardRuntime {
        let mut pedals: Vec<Box<dyn Pedal>> = vec![Box::new(OneSampleDelay::default())];
        for _ in 1..7 {
            pedals.push(Box::new(RecordingPedal::default()));
        }
        let mut board = BoardRuntime::new(pedals);
        board.enabled = [true, false, false, false, false, false, false];
        board
    }

    fn run_channels(
        board: &mut BoardRuntime,
        scratch: &mut [f32],
        channels: &mut [&mut [f32]],
    ) -> MeterState {
        let mut meters = MeterState::default();
        process_channels(board, scratch, channels, &mut meters, None);
        meters
    }

    #[test]
    fn process_channels_measures_gain_stages_separately() {
        let input = [0.1f32, -0.25, 0.5, -0.125];
        let mut channel = input.to_vec();
        let mut scratch = vec![0.0f32; 8];
        let mut board = identity_board();
        // Input x2, output x0.25: every sample leaves at half amplitude.
        // Gains glide per sample, so snap them for this exact-value check.
        board.set_input_gain(2.0);
        board.set_output_gain(0.25);
        board.reset();
        let mut channels: Vec<&mut [f32]> = vec![&mut channel];
        let meters = run_channels(&mut board, &mut scratch, &mut channels);

        let expected_out: Vec<f32> = input.iter().map(|x| x * 2.0 * 0.25).collect();
        assert_eq!(channel, expected_out);

        let input_energy: f32 = input.iter().map(|x| x * x).sum();
        let output_energy: f32 = expected_out.iter().map(|x| x * x).sum();

        // Input is measured before the board, output after it.
        assert!((meters.input_peak - 0.5).abs() < 1e-6);
        assert!((meters.output_peak - 0.25).abs() < 1e-6);
        assert_ne!(meters.input_peak.to_bits(), meters.output_peak.to_bits());
        assert_eq!(meters.rms_count, input.len());
        assert!((meters.input_rms_acc - input_energy).abs() < 1e-6);
        assert!((meters.output_rms_acc - output_energy).abs() < 1e-6);
        assert!((meters.output_rms_acc - input_energy * 0.25).abs() < 1e-6);
    }

    #[test]
    fn process_channels_leaves_input_and_meters_untouched_without_scratch() {
        let input = [0.1f32, -0.2, 0.3];
        let mut channel = input.to_vec();
        let mut scratch: Vec<f32> = Vec::new();
        let mut board = identity_board();
        // Any accidental board call would change the signal.
        board.set_input_gain(2.0);
        let mut channels: Vec<&mut [f32]> = vec![&mut channel];
        let meters = run_channels(&mut board, &mut scratch, &mut channels);

        assert_eq!(channel, input);
        assert_eq!(meters.input_peak, 0.0);
        assert_eq!(meters.output_peak, 0.0);
        assert_eq!(meters.input_rms_acc, 0.0);
        assert_eq!(meters.output_rms_acc, 0.0);
        assert_eq!(meters.rms_count, 0);
    }

    #[test]
    fn scratch_size_has_a_floor_and_a_cap() {
        assert_eq!(scratch_size(0), 1);
        assert_eq!(scratch_size(1), 1);
        assert_eq!(scratch_size(128), 128);
        assert_eq!(scratch_size(MAX_SCRATCH_SAMPLES), MAX_SCRATCH_SAMPLES);
        assert_eq!(scratch_size(usize::MAX), MAX_SCRATCH_SAMPLES);
    }

    #[test]
    fn process_channels_averages_stereo_input() {
        let left = [0.1f32, 0.2, -0.3, 0.4];
        let right = [0.3f32, -0.2, 0.1, 0.0];
        let expected: Vec<f32> = left
            .iter()
            .zip(&right)
            .map(|(l, r)| (l + r) * 0.5)
            .collect();

        let mut left_out = left.to_vec();
        let mut right_out = right.to_vec();
        let mut scratch = vec![0.0f32; 8];
        let mut board = identity_board();
        let mut channels: Vec<&mut [f32]> = vec![&mut left_out, &mut right_out];
        let meters = run_channels(&mut board, &mut scratch, &mut channels);

        assert_eq!(left_out, expected);
        assert_eq!(right_out, expected);
        assert_eq!(meters.rms_count, left.len());
        assert!((meters.input_peak - 0.2).abs() < 1e-6);
        assert!((meters.output_peak - 0.2).abs() < 1e-6);
    }

    #[test]
    fn process_channels_averages_more_than_two_channels() {
        let inputs = [
            [0.1f32, 0.2, -0.3, 0.4],
            [0.3f32, -0.2, 0.1, 0.0],
            [0.0f32, 0.4, 0.2, -0.4],
            [0.2f32, 0.0, -0.2, 0.2],
        ];
        let expected: Vec<f32> = (0..4)
            .map(|i| {
                let sum = ((inputs[0][i] + inputs[1][i]) + inputs[2][i]) + inputs[3][i];
                sum * 0.25
            })
            .collect();

        let mut a = inputs[0].to_vec();
        let mut b = inputs[1].to_vec();
        let mut c = inputs[2].to_vec();
        let mut d = inputs[3].to_vec();
        let mut scratch = vec![0.0f32; 8];
        let mut board = identity_board();
        let mut channels: Vec<&mut [f32]> = vec![&mut a, &mut b, &mut c, &mut d];
        let meters = run_channels(&mut board, &mut scratch, &mut channels);

        for channel in [&a, &b, &c, &d] {
            assert_eq!(channel.as_slice(), expected.as_slice());
        }
        assert_eq!(meters.rms_count, expected.len());
        let expected_peak = expected.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
        assert!((meters.input_peak - expected_peak).abs() < 1e-6);
        assert!((meters.output_peak - expected_peak).abs() < 1e-6);
    }

    #[test]
    fn process_channels_chunks_without_losing_pedal_state() {
        let input: Vec<f32> = (0..8).map(|i| (i as f32 + 1.0) * 0.1).collect();

        // Three chunks: 3 + 3 + 2 frames.
        let mut chunked = input.clone();
        let mut chunked_board = delay_board();
        let mut small_scratch = vec![0.0f32; 3];
        let mut channels: Vec<&mut [f32]> = vec![&mut chunked];
        let meters = run_channels(&mut chunked_board, &mut small_scratch, &mut channels);

        // Reference: the same board processing the whole block in one call.
        let mut whole = input.clone();
        let mut whole_board = delay_board();
        let mut whole_scratch = vec![0.0f32; 8];
        let mut channels: Vec<&mut [f32]> = vec![&mut whole];
        let whole_meters = run_channels(&mut whole_board, &mut whole_scratch, &mut channels);

        assert_eq!(chunked, whole);
        assert_eq!(meters.rms_count, input.len());
        assert_eq!(whole_meters.rms_count, input.len());

        // A one-sample delay must keep its state across chunk boundaries.
        assert_eq!(chunked[0], 0.0);
        for (i, out) in chunked.iter().enumerate().skip(1) {
            assert!(
                (out - input[i - 1]).abs() < 1e-6,
                "sample {i}: expected {}, got {out}",
                input[i - 1]
            );
        }
    }

    #[test]
    fn process_channels_handles_zero_frame_blocks() {
        let mut board = identity_board();
        let mut scratch = vec![0.0f32; 4];

        let mut meters = MeterState::default();
        let mut no_channels: Vec<&mut [f32]> = Vec::new();
        process_channels(
            &mut board,
            &mut scratch,
            &mut no_channels,
            &mut meters,
            None,
        );
        assert_eq!(meters.rms_count, 0);
        assert_eq!(meters.input_peak, 0.0);
        assert_eq!(meters.output_peak, 0.0);

        let mut empty: [f32; 0] = [];
        let mut one_empty_channel: Vec<&mut [f32]> = vec![&mut empty];
        process_channels(
            &mut board,
            &mut scratch,
            &mut one_empty_channel,
            &mut meters,
            None,
        );
        assert_eq!(meters.rms_count, 0);
        assert_eq!(meters.input_peak, 0.0);
        assert_eq!(meters.output_peak, 0.0);
    }

    #[test]
    fn write_channels_from_only_touches_the_requested_range() {
        let mut a = vec![1.0f32; 8];
        let mut b = vec![1.0f32; 8];
        let src = [0.1f32, 0.2, 0.3];
        let mut channels: Vec<&mut [f32]> = vec![&mut a, &mut b];
        write_channels_from(&mut channels, 2, &src);

        let expected = [1.0, 1.0, 0.1, 0.2, 0.3, 1.0, 1.0, 1.0];
        assert_eq!(a, expected);
        assert_eq!(b, expected);
    }

    #[test]
    fn delay_params_follow_canonical_slots() {
        let params = OgsParams::default();

        // Canonical slot 4 is Digital Delay 3.
        let mut digital = RecordingPedal::default();
        set_digital_delay_params(&mut digital, &params, &mut ParamCache::default());
        assert_eq!(
            recorded_keys(&digital),
            ["time", "feedback", "level", "hold"]
        );

        // Canonical slot 5 is Analog Delay 2.
        let mut analog = RecordingPedal::default();
        set_analog_delay_params(&mut analog, &params, &mut ParamCache::default());
        assert_eq!(recorded_keys(&analog), ["repeat_rate", "echo", "intensity"]);
    }

    #[test]
    fn block_processing_matches_per_sample_processing() {
        const FRAMES: usize = 512;
        let signal: Vec<f32> = (0..FRAMES)
            .map(|i| {
                let t = i as f32;
                (t * 0.013).sin() * 0.4 + (t * 0.31).sin() * 0.1
            })
            .collect();

        // One `board.process` call for the whole buffer.
        let mut block_board = make_default_board();
        block_board.prepare(48_000.0, FRAMES);
        let mut block = signal.clone();
        block_board.process(&mut block);

        // The same board, but fed one sample at a time (the old plugin path).
        let mut sample_board = make_default_board();
        sample_board.prepare(48_000.0, FRAMES);
        let mut samplewise = signal.clone();
        for sample in samplewise.iter_mut() {
            sample_board.process(std::slice::from_mut(sample));
        }

        for (i, (blocked, single)) in block.iter().zip(samplewise.iter()).enumerate() {
            assert_eq!(
                blocked.to_bits(),
                single.to_bits(),
                "sample {i} differs: block={blocked}, sample-wise={single}"
            );
        }

        // The comparison above would also pass if every pedal were bypassed.
        // Require audible energy and a real difference from the dry input.
        let output_energy: f32 = block.iter().map(|x| x.abs()).sum();
        let diff_energy: f32 = block
            .iter()
            .zip(signal.iter())
            .map(|(out, input)| (out - input).abs())
            .sum();
        assert!(
            output_energy > 0.01,
            "board output should not be silent: {output_energy}"
        );
        assert!(
            diff_energy > 0.01,
            "board output should differ from the dry input: {diff_energy}"
        );
    }

    #[test]
    fn chunked_mix_matches_single_mix() {
        let left: Vec<f32> = (0..8).map(|i| i as f32 * 0.25).collect();
        let right: Vec<f32> = (0..8).map(|i| i as f32 * -0.125).collect();
        let mut whole: Vec<f32> = vec![0.0; 8];

        let mut whole_left = left.clone();
        let mut whole_right = right.clone();
        let mut whole_channels: Vec<&mut [f32]> = vec![&mut whole_left, &mut whole_right];
        mix_channels_into(&mut whole_channels, 0, &mut whole);

        // Chunk the same input into 3-frame pieces.
        let mut chunked: Vec<f32> = vec![0.0; 8];
        let mut chunk_left = left.clone();
        let mut chunk_right = right.clone();
        let mut out = [0.0f32; 3];
        let mut start = 0;
        while start < 8 {
            let len = (8 - start).min(3);
            let mut channels: Vec<&mut [f32]> = vec![&mut chunk_left, &mut chunk_right];
            mix_channels_into(&mut channels, start, &mut out[..len]);
            chunked[start..start + len].copy_from_slice(&out[..len]);
            start += len;
        }

        assert_eq!(whole, chunked);

        // Writing the result back must fill every channel.
        let mut a = vec![0.0; 8];
        let mut b = vec![0.0; 8];
        let mut channels: Vec<&mut [f32]> = vec![&mut a, &mut b];
        write_channels_from(&mut channels, 0, &whole);
        assert_eq!(a, whole);
        assert_eq!(b, whole);
    }

    #[test]
    fn plugin_params_drive_the_reported_tail() {
        let mut plugin = OpenGuitarSounds::default();
        let unit = || FloatRange::Linear { min: 0.0, max: 1.0 };
        let with_level = |level: f32| {
            Arc::new(OgsParams {
                dd_on: BoolParam::new("DD On", true),
                ad_on: BoolParam::new("AD On", false),
                dd_time: FloatParam::new("DD Time", 0.1, unit()),
                dd_feedback: FloatParam::new("DD F.Back", 0.5, unit()),
                dd_level: FloatParam::new("DD E.Level", level, unit()),
                dd_hold: BoolParam::new("DD Hold", false),
                ..OgsParams::default()
            })
        };
        plugin.params = with_level(0.5);
        plugin.sync_params();
        assert!(matches!(
            delay_process_status(&plugin.board, 48_000.0),
            ProcessStatus::Tail(n) if n > 0
        ));
        plugin.params = with_level(0.0);
        plugin.sync_params();
        assert_eq!(
            delay_process_status(&plugin.board, 48_000.0),
            ProcessStatus::Normal
        );
    }

    /// Minimal host context for calling `Plugin::process` in a test. The
    /// plugin only reads MIDI events from it, so everything else is unused.
    struct NoEventsContext;

    impl ProcessContext<OpenGuitarSounds> for NoEventsContext {
        fn plugin_api(&self) -> PluginApi {
            PluginApi::Standalone
        }
        fn execute_background(&self, _task: ()) {}
        fn execute_gui(&self, _task: ()) {}
        fn transport(&self) -> &Transport {
            unimplemented!("process does not read the transport")
        }
        fn next_event(&mut self) -> Option<PluginNoteEvent<OpenGuitarSounds>> {
            None
        }
        fn send_event(&mut self, _event: PluginNoteEvent<OpenGuitarSounds>) {}
        fn set_latency_samples(&self, _samples: u32) {}
        fn set_current_voice_capacity(&self, _capacity: u32) {}
    }

    /// Runs one block through `Plugin::process` and returns its status.
    fn process_status(plugin: &mut OpenGuitarSounds) -> ProcessStatus {
        const FRAMES: usize = 64;
        plugin.scratch = vec![0.0; FRAMES];
        plugin.board.prepare(plugin.sample_rate, FRAMES);
        let mut left = [0.0f32; FRAMES];
        let mut right = [0.0f32; FRAMES];
        let mut buffer = Buffer::default();
        // SAFETY: both slices outlive `buffer` and have `FRAMES` samples.
        unsafe {
            buffer.set_slices(FRAMES, |slices| {
                slices.clear();
                slices.push(&mut left);
                slices.push(&mut right);
            });
        }
        let mut aux = AuxiliaryBuffers {
            inputs: &mut [],
            outputs: &mut [],
        };
        plugin.process(&mut buffer, &mut aux, &mut NoEventsContext)
    }

    fn delay_params(dd_on: bool, level: f32) -> Arc<OgsParams> {
        let unit = || FloatRange::Linear { min: 0.0, max: 1.0 };
        Arc::new(OgsParams {
            dd_on: BoolParam::new("DD On", dd_on),
            ad_on: BoolParam::new("AD On", false),
            dd_time: FloatParam::new("DD Time", 0.1, unit()),
            dd_feedback: FloatParam::new("DD F.Back", 0.5, unit()),
            dd_level: FloatParam::new("DD E.Level", level, unit()),
            dd_hold: BoolParam::new("DD Hold", false),
            ..OgsParams::default()
        })
    }

    #[test]
    fn process_returns_the_delay_tail_status() {
        let mut plugin = OpenGuitarSounds::default();
        let cap = (MAX_TAIL_SECONDS * plugin.sample_rate) as u32;

        plugin.params = delay_params(true, 0.5);
        match process_status(&mut plugin) {
            ProcessStatus::Tail(n) => assert!(n > 0 && n <= cap, "tail {n} outside 1..={cap}"),
            other => panic!("expected a tail, got {other:?}"),
        }

        plugin.params = delay_params(true, 0.0);
        assert_eq!(process_status(&mut plugin), ProcessStatus::Normal);

        plugin.params = delay_params(false, 0.5);
        assert_eq!(process_status(&mut plugin), ProcessStatus::Normal);
    }

    #[test]
    fn test_signal_replaces_the_input_and_keeps_the_host_processing() {
        let mut plugin = OpenGuitarSounds::default();
        // Silent input, nothing playing: the input meter stays at zero.
        process_status(&mut plugin);
        assert_eq!(plugin.shared.input_peak.load(), 0.0);

        plugin.shared.test_playing.store(true, Ordering::Relaxed);
        for _ in 0..20 {
            assert_eq!(process_status(&mut plugin), ProcessStatus::KeepAlive);
        }
        assert!(plugin.shared.input_peak.load() > 0.01);
        assert!(plugin.shared.output_peak.load() > 0.0);

        plugin.shared.test_playing.store(false, Ordering::Relaxed);
        assert_ne!(process_status(&mut plugin), ProcessStatus::KeepAlive);
    }

    fn clip(name: &str) -> Box<WavClip> {
        Box::new(WavClip {
            name: name.to_string(),
            samples: vec![0.1; 16],
            sample_rate: 48_000.0,
            truncated: false,
        })
    }

    #[test]
    fn replaced_clips_go_back_to_the_editor() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.shared.clip_tx.try_send(clip("a")).unwrap();
        process_status(&mut plugin);
        assert!(plugin.test_signal.has_clip());
        assert!(plugin.shared.old_clip_rx.try_recv().is_err());

        plugin.shared.clip_tx.try_send(clip("b")).unwrap();
        process_status(&mut plugin);
        assert_eq!(plugin.shared.old_clip_rx.try_recv().unwrap().name, "a");

        // With the return channel full, a new clip waits instead of forcing
        // the audio thread to free the old one.
        plugin.shared.old_clip_tx.try_send(clip("full")).unwrap();
        plugin.shared.clip_tx.try_send(clip("c")).unwrap();
        process_status(&mut plugin);
        assert!(plugin.shared.clip_rx.is_full());
        assert_eq!(plugin.shared.old_clip_rx.try_recv().unwrap().name, "full");
        process_status(&mut plugin);
        assert_eq!(plugin.shared.old_clip_rx.try_recv().unwrap().name, "b");
        assert_eq!(plugin.test_signal.take_clip().unwrap().name, "c");
    }

    #[test]
    fn sync_params_writes_delay_params_to_the_right_slots() {
        let mut plugin = OpenGuitarSounds::default();
        // Distinct non-default values catch swapped call sites.
        let unit = || FloatRange::Linear { min: 0.0, max: 1.0 };
        plugin.params = Arc::new(OgsParams {
            dd_time: FloatParam::new("DD Time", 0.83, unit()),
            dd_feedback: FloatParam::new("DD F.Back", 0.21, unit()),
            dd_level: FloatParam::new("DD E.Level", 0.64, unit()),
            dd_hold: BoolParam::new("DD Hold", true),
            ad_rate: FloatParam::new("AD Repeat Rate", 0.12, unit()),
            ad_echo: FloatParam::new("AD Echo", 0.76, unit()),
            ad_intensity: FloatParam::new("AD Intensity", 0.33, unit()),
            ..OgsParams::default()
        });

        let pedals: Vec<Box<dyn Pedal>> = (0..7)
            .map(|_| Box::new(RecordingPedal::default()) as Box<dyn Pedal>)
            .collect();
        plugin.board = BoardRuntime::new(pedals);

        plugin.sync_params();

        // Canonical slot 4 must receive the Digital Delay 3 parameters.
        let digital = plugin.board.pedal_mut(4).expect("slot 4");
        assert!((digital.get_param("time") - 0.83).abs() < 1e-6);
        assert!((digital.get_param("feedback") - 0.21).abs() < 1e-6);
        assert!((digital.get_param("level") - 0.64).abs() < 1e-6);
        assert_eq!(digital.get_param("hold"), 1.0);
        assert_eq!(digital.get_param("repeat_rate"), 0.0);

        // Canonical slot 5 must receive the Analog Delay 2 parameters.
        let analog = plugin.board.pedal_mut(5).expect("slot 5");
        assert!((analog.get_param("repeat_rate") - 0.12).abs() < 1e-6);
        assert!((analog.get_param("echo") - 0.76).abs() < 1e-6);
        assert!((analog.get_param("intensity") - 0.33).abs() < 1e-6);
        assert_eq!(analog.get_param("time"), 0.0);
    }

    /// Simulates a host writing a new plain value into a parameter.
    ///
    /// `ParamMut` (which exposes `set_plain_value`) is crate-private in the
    /// pinned nih-plug revision, so the test swaps the parameter object for one
    /// holding the target value. `value()` then reports it exactly as it would
    /// after a host write, and only that parameter differs from the cache.
    fn set_gd_drive(plugin: &mut OpenGuitarSounds, value: f32) {
        let params = Arc::get_mut(&mut plugin.params).expect("params must be unique");
        params.gd_drive = FloatParam::new(
            "Green Overdrive Drive",
            value,
            FloatRange::Linear { min: 0.0, max: 1.0 },
        );
    }

    fn set_gd_on(plugin: &mut OpenGuitarSounds, value: bool) {
        let params = Arc::get_mut(&mut plugin.params).expect("params must be unique");
        params.gd_on = BoolParam::new("Green Overdrive On", value);
    }

    fn set_input_gain(plugin: &mut OpenGuitarSounds, db: f32) {
        let params = Arc::get_mut(&mut plugin.params).expect("params must be unique");
        params.input_gain = FloatParam::new(
            "Input Gain",
            db,
            FloatRange::Linear {
                min: -24.0,
                max: 24.0,
            },
        );
    }

    fn set_output_gain(plugin: &mut OpenGuitarSounds, db: f32) {
        let params = Arc::get_mut(&mut plugin.params).expect("params must be unique");
        params.output_gain = FloatParam::new(
            "Output Gain",
            db,
            FloatRange::Linear {
                min: -24.0,
                max: 24.0,
            },
        );
    }

    #[test]
    fn sync_params_applies_only_changed_params() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.sync_params();
        assert!((plugin.board.pedal_mut(0).unwrap().get_param("drive") - 0.4).abs() < 1e-6);

        // A MIDI CC or a MIDI-learn write goes straight to the board.
        plugin.board.pedal_mut(0).unwrap().set_param("drive", 0.9);

        // The host parameter did not move, so the next sync must not undo it.
        plugin.sync_params();
        assert!((plugin.board.pedal_mut(0).unwrap().get_param("drive") - 0.9).abs() < 1e-6);

        // A real host change is still applied.
        set_gd_drive(&mut plugin, 0.2);
        plugin.sync_params();
        assert!((plugin.board.pedal_mut(0).unwrap().get_param("drive") - 0.2).abs() < 1e-6);
    }

    #[test]
    fn force_resync_after_ui_preset_load() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.sync_params();
        assert!(!plugin.board.enabled[0]);

        // Pretend a preset was applied straight to the board, with a different
        // order, bypass and parameter value.
        //
        // The link from `apply_preset_to_params` to this flag is not exercised
        // here: that path needs a `GuiContext` and the editor. This test covers
        // the consumption of the flag by `sync_params`.
        let mut preset = Board::default();
        preset.move_slot(0, 6);
        let green = preset
            .slot_mut(PedalKind::GreenOverdrive)
            .expect("green slot");
        green.enabled = true;
        green.set("drive", 0.9);
        plugin.board.sync_from_board(&preset);
        assert_eq!(plugin.board.order, [1, 2, 3, 4, 5, 6, 0]);
        assert!(plugin.board.enabled[0]);

        // The editor asks for a full re-apply after writing the parameters.
        plugin
            .shared
            .force_param_sync
            .store(true, Ordering::Relaxed);
        plugin.sync_params();

        // Everything is back to the host parameters, including the order.
        assert_eq!(plugin.board.order, ogs_core::board::index_to_order7(0));
        assert!(!plugin.board.enabled[0]);
        assert!((plugin.board.pedal_mut(0).unwrap().get_param("drive") - 0.4).abs() < 1e-6);
    }

    #[test]
    fn pc_preset_values_survive_sync_params() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.sync_params();
        assert!(!plugin.board.enabled[0]);

        let mut preset = Board::default();
        preset.move_slot(0, 6);
        let green = preset
            .slot_mut(PedalKind::GreenOverdrive)
            .expect("green slot");
        green.enabled = true;
        green.set("drive", 0.2);
        // Program changes apply the preset straight to the runtime board.
        plugin.board.sync_from_board(&preset);

        // Host parameters are unchanged, so the preset order and values must
        // survive the next block.
        plugin.sync_params();
        assert_eq!(plugin.board.order, [1, 2, 3, 4, 5, 6, 0]);
        assert!(plugin.board.enabled[0]);
        assert!((plugin.board.pedal_mut(0).unwrap().get_param("drive") - 0.2).abs() < 1e-6);
    }

    #[test]
    fn midi_bypass_survives_sync_params() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.sync_params();
        assert!(!plugin.board.enabled[0]);

        // MIDI CC 60 engages the overdrive on the board only.
        plugin.board.enabled[0] = true;
        plugin.sync_params();
        assert!(
            plugin.board.enabled[0],
            "sync_params undid the MIDI bypass override"
        );

        // MIDI bypasses it again; the host parameter still says "off".
        plugin.board.enabled[0] = false;
        plugin.sync_params();
        assert!(!plugin.board.enabled[0]);

        // A host change to the same parameter is applied on the next block.
        set_gd_on(&mut plugin, true);
        plugin.sync_params();
        assert!(plugin.board.enabled[0]);
    }

    #[test]
    fn midi_gain_overrides_survive_sync_params() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.sync_params();
        assert!((plugin.board.input_gain - 1.0).abs() < 1e-6);
        assert!((plugin.board.output_gain - 1.0).abs() < 1e-6);

        // MIDI CC 20/21 change the gains on the board only.
        plugin.board.set_input_gain(db_to_gain(6.0));
        plugin.board.set_output_gain(db_to_gain(-6.0));
        plugin.sync_params();
        assert!(
            (plugin.board.input_gain - db_to_gain(6.0)).abs() < 1e-6,
            "sync_params undid the MIDI input gain override"
        );
        assert!(
            (plugin.board.output_gain - db_to_gain(-6.0)).abs() < 1e-6,
            "sync_params undid the MIDI output gain override"
        );

        // A host change to the gain parameters is applied on the next block.
        set_input_gain(&mut plugin, 3.0);
        set_output_gain(&mut plugin, -3.0);
        plugin.sync_params();
        assert!((plugin.board.input_gain - db_to_gain(3.0)).abs() < 1e-6);
        assert!((plugin.board.output_gain - db_to_gain(-3.0)).abs() < 1e-6);
    }

    #[test]
    fn sync_from_board_maps_delay_params_into_canonical_slots() {
        let mut board = Board::default();
        let digital = board
            .slot_mut(PedalKind::DigitalDelay3)
            .expect("digital delay slot");
        digital.enabled = false;
        digital.set("time", 0.8);
        digital.set("feedback", 0.2);
        digital.set("level", 0.7);
        digital.set("hold", 1.0);
        let analog = board
            .slot_mut(PedalKind::AnalogDelay2)
            .expect("analog delay slot");
        analog.enabled = true;
        analog.set("repeat_rate", 0.1);
        analog.set("echo", 0.6);
        analog.set("intensity", 0.3);

        let mut runtime = make_default_board();
        runtime.sync_from_board(&board);

        // Digital Delay 3 lives at canonical index 4.
        let digital = runtime.pedal_mut(4).expect("digital delay runtime slot");
        assert_eq!(digital.get_param("time"), 0.8);
        assert_eq!(digital.get_param("feedback"), 0.2);
        assert_eq!(digital.get_param("level"), 0.7);
        assert_eq!(digital.get_param("hold"), 1.0);
        assert_eq!(digital.get_param("repeat_rate"), 0.0);
        assert!(!runtime.enabled[4]);

        // Analog Delay 2 lives at canonical index 5.
        let analog = runtime.pedal_mut(5).expect("analog delay runtime slot");
        assert_eq!(analog.get_param("repeat_rate"), 0.1);
        assert_eq!(analog.get_param("echo"), 0.6);
        assert_eq!(analog.get_param("intensity"), 0.3);
        assert_eq!(analog.get_param("time"), 0.0);
        assert!(runtime.enabled[5]);
    }

    #[test]
    fn peak_release_reaches_one_over_e_after_300ms() {
        // One 300 ms block at 48 kHz: the reference release time.
        let released = release_peak(1.0, 14_400, 48_000.0);
        let expected = 1.0 / std::f32::consts::E;
        assert!(
            (released - expected).abs() < 1e-4,
            "expected ~{expected}, got {released}"
        );
    }

    #[test]
    fn peak_release_falls_below_five_percent_after_one_second() {
        let released = release_peak(1.0, 48_000, 48_000.0);
        assert!(
            released < 0.05,
            "one second should release below 5%: {released}"
        );
        assert!(released > 0.0, "peak must not undershoot zero: {released}");
    }

    #[test]
    fn peak_release_keeps_the_value_for_an_empty_block() {
        assert_eq!(release_peak(0.75, 0, 48_000.0), 0.75);
        // An invalid sample rate must not divide by zero or produce NaN.
        assert_eq!(release_peak(0.75, 128, 0.0), 0.75);
    }

    #[test]
    fn block_meters_start_from_zero_so_peaks_can_release() {
        let mut plugin = OpenGuitarSounds::default();
        // A previous loud block must not be seeded into the new block: doing so
        // would keep the published peak at its historical maximum forever.
        plugin.in_peak = 0.9;
        plugin.out_peak = 0.8;
        plugin.in_rms_acc = 0.5;
        plugin.out_rms_acc = 0.25;
        plugin.rms_count = 300;

        let meters = plugin.block_meter_state();

        assert_eq!(meters.input_peak, 0.0);
        assert_eq!(meters.output_peak, 0.0);
        // RMS energy and its sample count still carry across blocks.
        assert_eq!(meters.input_rms_acc, 0.5);
        assert_eq!(meters.output_rms_acc, 0.25);
        assert_eq!(meters.rms_count, 300);
    }

    #[test]
    fn peaks_release_across_silent_blocks() {
        const FRAMES: usize = 128;
        const SAMPLE_RATE: f32 = 48_000.0;
        // 128 frames at 48 kHz: a 375-block second, 2.67 ms per block.
        const BLOCKS_PER_SECOND: usize = 375;
        let block_seconds = FRAMES as f32 / SAMPLE_RATE;

        // One loud block, then silence.
        let mut in_peak = next_peak(0.0, 1.0, FRAMES, SAMPLE_RATE);
        let mut out_peak = next_peak(0.0, 0.5, FRAMES, SAMPLE_RATE);
        assert_eq!(in_peak, 1.0);

        let mut release_at_300ms = None;
        for block in 1..=BLOCKS_PER_SECOND {
            in_peak = next_peak(in_peak, 0.0, FRAMES, SAMPLE_RATE);
            out_peak = next_peak(out_peak, 0.0, FRAMES, SAMPLE_RATE);
            let elapsed = block as f32 * block_seconds;
            if release_at_300ms.is_none() && elapsed >= PEAK_RELEASE_SECONDS {
                release_at_300ms = Some(in_peak);
            }
        }

        let released = release_at_300ms.expect("300 ms reached");
        let expected = 1.0 / std::f32::consts::E;
        assert!(
            (released - expected).abs() < 0.005,
            "after ~300 ms expected ~{expected}, got {released}"
        );
        assert!(
            in_peak < 0.05,
            "after one second the peak should be below 5%: {in_peak}"
        );
        assert!(in_peak > 0.0, "peak must not undershoot zero: {in_peak}");
        assert!(
            out_peak < 0.025,
            "output peak should release at the same rate: {out_peak}"
        );
    }

    #[test]
    fn reset_clears_meters_and_accumulators() {
        let mut plugin = OpenGuitarSounds::default();
        plugin.in_peak = 0.9;
        plugin.out_peak = 0.8;
        plugin.in_rms_acc = 0.7;
        plugin.out_rms_acc = 0.6;
        plugin.rms_count = 512;
        plugin.shared.input_peak.store(0.9);
        plugin.shared.output_peak.store(0.8);
        plugin.shared.input_rms.store(0.7);
        plugin.shared.output_rms.store(0.6);

        plugin.reset();

        assert_eq!(plugin.in_peak, 0.0);
        assert_eq!(plugin.out_peak, 0.0);
        assert_eq!(plugin.in_rms_acc, 0.0);
        assert_eq!(plugin.out_rms_acc, 0.0);
        assert_eq!(plugin.rms_count, 0);
        assert_eq!(plugin.shared.input_peak.load(), 0.0);
        assert_eq!(plugin.shared.output_peak.load(), 0.0);
        assert_eq!(plugin.shared.input_rms.load(), 0.0);
        assert_eq!(plugin.shared.output_rms.load(), 0.0);
    }

    /// Unique temporary file for the MIDI map tests.
    fn temp_midi_map_path(name: &str) -> std::path::PathBuf {
        temp_dir(name).with_extension("json")
    }

    /// Unique temporary directory for the MIDI map tests.
    fn temp_dir(name: &str) -> std::path::PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "ogs-midi-map-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn midi_map_dirty_starts_false_and_saves_once() {
        let shared = SharedState::default();
        let path = temp_midi_map_path("dirty-once");

        assert!(!shared.midi_map_dirty.load(Ordering::Relaxed));
        // Nothing changed, so no file is written.
        assert!(!shared.save_midi_map_if_dirty_with(&path, true));
        assert!(!path.exists());

        shared.mark_midi_map_dirty();
        assert!(shared.save_midi_map_if_dirty_with(&path, true));
        assert!(!shared.midi_map_dirty.load(Ordering::Relaxed));

        let json = std::fs::read_to_string(&path).unwrap();
        let map: MidiMap = serde_json::from_str(&json).unwrap();
        assert!(map.mappings.is_empty());

        // The flag is consumed: a second save does nothing.
        assert!(!shared.save_midi_map_if_dirty_with(&path, true));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn save_midi_map_to_serializes_an_empty_map() {
        let path = temp_midi_map_path("empty");
        SharedState::save_midi_map_to(&path, &MidiMap::new()).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        let map: MidiMap = serde_json::from_str(&json).unwrap();
        assert!(map.mappings.is_empty());
        assert!(map.learn_target.is_none());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn successful_learn_marks_the_map_dirty() {
        let shared = SharedState::default();
        assert!(!shared.midi_map_dirty.load(Ordering::Relaxed));
        {
            let mut map = shared.midi_map.lock();
            map.begin_learn(MidiTarget::InputGain);
            assert!(shared.on_learn_cc(&mut map, 20, 0, 64));
            assert_eq!(map.mappings.len(), 1);
        }
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));
    }

    #[test]
    fn save_round_trips_a_non_empty_map() {
        let shared = SharedState::default();
        {
            let mut map = shared.midi_map.lock();
            map.begin_learn(MidiTarget::PedalParam {
                pedal: "green-overdrive".to_string(),
                param: "drive".to_string(),
            });
            assert!(shared.on_learn_cc(&mut map, 21, 3, 99));
        }
        let path = temp_midi_map_path("round-trip");
        assert!(shared.save_midi_map_if_dirty_with(&path, true));
        assert!(!shared.midi_map_dirty.load(Ordering::Relaxed));

        let json = std::fs::read_to_string(&path).unwrap();
        let map: MidiMap = serde_json::from_str(&json).unwrap();
        assert_eq!(map.mappings.len(), 1);
        assert_eq!(map.mappings[0].cc, 21);
        assert_eq!(map.mappings[0].channel, Some(3));
        assert_eq!(
            map.mappings[0].target,
            MidiTarget::PedalParam {
                pedal: "green-overdrive".to_string(),
                param: "drive".to_string(),
            }
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn save_creates_nested_directories() {
        let dir = temp_dir("nested");
        let path = dir.join("a/b/c/midi-map.json");
        SharedState::save_midi_map_to(&path, &MidiMap::new()).unwrap();
        assert!(path.is_file());
        // The temporary sibling is renamed away, not left behind.
        let leftovers: Vec<_> = std::fs::read_dir(dir.join("a/b/c"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary file left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_failure_returns_error_without_leaving_the_temp_file() {
        let dir = temp_dir("rename-fail");
        std::fs::create_dir_all(&dir).unwrap();
        // The target is a directory, so the rename can never replace it.
        let path = dir.join("midi-map.json");
        std::fs::create_dir_all(&path).unwrap();

        assert!(SharedState::save_midi_map_to(&path, &MidiMap::new()).is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temporary file left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn midi_map_is_seeded_only_once() {
        let path = temp_midi_map_path("seed-once");
        let mut first = MidiMap::new();
        first.begin_learn(MidiTarget::InputGain);
        assert!(first.on_cc(21, 0, 0).is_some());
        SharedState::save_midi_map_to(&path, &first).unwrap();

        let shared = SharedState::default();
        assert!(!shared.midi_map_seeded.load(Ordering::Relaxed));
        assert!(shared.seed_midi_map_from_path(&path));
        assert!(shared.midi_map_seeded.load(Ordering::Relaxed));
        assert_eq!(shared.midi_map.lock().mappings[0].cc, 21);

        // Replace the file: a second seed must not read it again.
        let mut second = MidiMap::new();
        second.begin_learn(MidiTarget::OutputGain);
        assert!(second.on_cc(55, 0, 0).is_some());
        SharedState::save_midi_map_to(&path, &second).unwrap();
        assert!(!shared.seed_midi_map_from_path(&path));
        {
            let map = shared.midi_map.lock();
            assert_eq!(map.mappings.len(), 1);
            assert_eq!(map.mappings[0].cc, 21);
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn save_waits_for_the_save_lock() {
        use std::sync::mpsc;
        use std::time::Duration;

        let shared = SharedState::default();
        let path = temp_midi_map_path("save-lock");
        shared.mark_midi_map_dirty();

        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let guard = shared.save_lock.lock();
        std::thread::scope(|scope| {
            let shared = &shared;
            let path = &path;
            scope.spawn(move || {
                started_tx.send(()).unwrap();
                let saved = shared.save_midi_map_if_dirty_with(path, false);
                done_tx.send(saved).unwrap();
            });
            started_rx.recv().unwrap();
            // The writer cannot reach the rename while the lock is held.
            assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err());
            assert!(!path.exists());
            drop(guard);
            assert!(done_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        });
        assert!(path.is_file());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn concurrent_save_and_load_are_serialized() {
        let shared = SharedState::default();
        let path = temp_midi_map_path("concurrent");
        std::thread::scope(|scope| {
            let writer_shared = &shared;
            let writer_path = &path;
            let writer = scope.spawn(move || {
                for _ in 0..20 {
                    writer_shared.mark_midi_map_dirty();
                    writer_shared.save_midi_map_if_dirty_with(writer_path, false);
                }
            });
            let reader_shared = &shared;
            let reader_path = &path;
            let reader = scope.spawn(move || {
                for _ in 0..20 {
                    reader_shared.load_midi_map_from_path(reader_path);
                }
            });
            writer.join().unwrap();
            reader.join().unwrap();
        });
        // Writes are serialized, so the final file is always complete JSON.
        let json = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str::<MidiMap>(&json).unwrap();
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn failed_write_keeps_the_map_dirty_and_backs_off() {
        let dir = temp_dir("fail");
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        // The parent of the target is a regular file, so `create_dir_all` fails.
        let path = blocker.join("midi-map.json");

        let shared = SharedState::default();
        shared.mark_midi_map_dirty();
        assert!(!shared.save_midi_map_if_dirty_with(&path, true));
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));
        assert_eq!(
            shared.midi_map_retry_ticks.load(Ordering::Relaxed),
            MIDI_MAP_SAVE_RETRY_TICKS
        );

        // Backoff: later ticks only decrement the counter, no write attempt.
        assert!(!shared.save_midi_map_if_dirty_with(&path, true));
        assert_eq!(
            shared.midi_map_retry_ticks.load(Ordering::Relaxed),
            MIDI_MAP_SAVE_RETRY_TICKS - 1
        );
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));

        // Unload ignores the backoff and retries once; the write still fails.
        assert!(!shared.save_midi_map_if_dirty_with(&path, false));
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dirty_map_is_not_overwritten_by_disk() {
        let shared = SharedState::default();
        {
            let mut map = shared.midi_map.lock();
            map.begin_learn(MidiTarget::OutputGain);
            assert!(shared.on_learn_cc(&mut map, 22, 0, 0));
        }
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));

        // Missing file: the dirty map and the flag are untouched.
        let missing = temp_midi_map_path("missing");
        assert!(!shared.load_midi_map_from_path(&missing));
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));
        assert_eq!(shared.midi_map.lock().mappings.len(), 1);

        // Invalid file: same outcome.
        let invalid = temp_midi_map_path("invalid");
        std::fs::write(&invalid, "not json").unwrap();
        assert!(!shared.load_midi_map_from_path(&invalid));
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));
        assert_eq!(shared.midi_map.lock().mappings.len(), 1);
        std::fs::remove_file(&invalid).unwrap();

        // Valid file with a different map: still not loaded over dirty state.
        let valid = temp_midi_map_path("valid-but-dirty");
        let mut disk_map = MidiMap::new();
        disk_map.begin_learn(MidiTarget::InputGain);
        assert!(disk_map.on_cc(40, 1, 0).is_some());
        SharedState::save_midi_map_to(&valid, &disk_map).unwrap();
        assert!(!shared.load_midi_map_from_path(&valid));
        assert!(shared.midi_map_dirty.load(Ordering::Relaxed));
        {
            let map = shared.midi_map.lock();
            assert_eq!(map.mappings.len(), 1);
            assert_eq!(map.mappings[0].cc, 22);
        }
        std::fs::remove_file(&valid).unwrap();
    }

    #[test]
    fn clean_map_loads_from_disk_and_stays_clean() {
        let path = temp_midi_map_path("load");
        let mut disk_map = MidiMap::new();
        disk_map.begin_learn(MidiTarget::PedalBypass {
            pedal: "blue-chorus".to_string(),
        });
        assert!(disk_map.on_cc(30, 4, 0).is_some());
        SharedState::save_midi_map_to(&path, &disk_map).unwrap();

        let shared = SharedState::default();
        assert!(!shared.midi_map_dirty.load(Ordering::Relaxed));
        assert!(shared.load_midi_map_from_path(&path));
        assert!(!shared.midi_map_dirty.load(Ordering::Relaxed));
        {
            let map = shared.midi_map.lock();
            assert_eq!(map.mappings.len(), 1);
            assert_eq!(map.mappings[0].cc, 30);
            assert_eq!(map.mappings[0].channel, Some(4));
            assert_eq!(
                map.mappings[0].target,
                MidiTarget::PedalBypass {
                    pedal: "blue-chorus".to_string(),
                }
            );
        }
        std::fs::remove_file(&path).unwrap();
    }
}
