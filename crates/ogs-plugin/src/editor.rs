use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::param_base::ParamWidgetBase;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use parking_lot::Mutex;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crate::i18n::{tr, Lang};
use crate::params::OgsParams;
use crate::platform_window;
use crate::test_signal::{spawn_wav_decode, Source, WavClip, WavLoadResult, PATTERNS};
use crate::ui;
use crate::ui::board_canvas::{
    compute_layout, pedal_at_scaled_point, BoardLayout, DeckVisualState, JackSocket,
    PatchCableOverlay, PedalboardDeck, PowerSupplyPlate, PsuVisualState, Rect, DECK_H, DECK_W,
    STRIP_H,
};
use crate::ui::theme::{
    CableJacket, CableRouting, FootswitchStyle, KnobStyle, PedalSpec, CAB_DESCRIPTION, IO_ACCENT,
    PEDALS, PSU_MAX_MA, PX_PER_MM,
};
use crate::ui::widgets::{
    meter_fraction, Backdrop, DragGrip, Footswitch, Knob, Led, LevelMeter, Logo, Plate,
    METER_MIN_DB,
};
use crate::SharedState;
use ogs_core::board::{index_to_order7, order7_to_index, Board};
use ogs_core::preset::BoardPreset;
use ogs_core::{NameMode, PEDAL_KINDS};

/// Standby current draw (mA) of the board's input/output patchbay buffers.
const BUFFER_STANDBY_MA: u16 = 20;

#[derive(Lens, Clone)]
pub struct Data {
    params: Arc<OgsParams>,
    shared: Arc<SharedState>,
    gui: Arc<dyn GuiContext>,
    /// Smoothed RMS and peak levels in dBFS, as drawn by the meters.
    in_rms_db: f32,
    out_rms_db: f32,
    in_peak_db: f32,
    out_peak_db: f32,
    /// Peak readout text under each meter.
    in_readout: String,
    out_readout: String,
    in_peak_hold: PeakHold,
    out_peak_hold: PeakHold,
    status: String,
    selected_slot: usize,
    learn_target_idx: usize,
    /// True while a MIDI learn request is waiting for a controller.
    learn_armed: bool,
    /// Localized label for the currently selected MIDI learn target.
    target_label: String,
    /// Last language value seen by the Tick handler.
    last_lang: i32,
    /// Mirrors `SharedState::test_playing`, for the play button.
    test_playing: bool,
    /// Localized name of the selected test source.
    test_label: String,
    /// Cable management routing mode (Tidy under-board, Studio top-routed, or Off).
    cable_routing: CableRouting,
    /// Visual cable jacket color/style.
    cable_jacket: CableJacket,
    /// Whether the 9V DC power harness from the isolated PSU is shown.
    show_dc_cables: bool,
    /// Chain slot currently being dragged (`0..7`), if any.
    dragging_from: Option<usize>,
    /// Chain slot currently hovered during a drag (`0..7`), if any.
    drag_hover_slot: Option<usize>,
    /// Rendered bounds of the pedalboard deck for DPI-independent drag hit-testing.
    deck_bounds: Arc<Mutex<(f32, f32, f32, f32)>>,
    /// Result channel of a WAV decode running on a worker thread, polled on
    /// the tick so decoding never blocks the editor.
    wav_load: Option<crossbeam_channel::Receiver<WavLoadResult>>,
    /// Whether the standalone OS window has been configured for native resize/maximize.
    window_configured: bool,
    /// Last OS window content scale observed on a tick, to distinguish native
    /// border/maximize resizes from in-app zoom button / handle changes.
    last_window_scale: Option<f64>,
    /// Last Vizia user scale factor observed on a tick.
    last_ui_scale: Option<f64>,
}

#[derive(Clone, Debug)]
struct LearnTargetDef {
    prefix: &'static str,
    label_key: &'static str,
    target: ogs_core::midi::MidiTarget,
}

fn learn_targets() -> Vec<LearnTargetDef> {
    use ogs_core::midi::MidiTarget as T;

    fn param(
        prefix: &'static str,
        label_key: &'static str,
        pedal: &'static str,
        param: &'static str,
    ) -> LearnTargetDef {
        LearnTargetDef {
            prefix,
            label_key,
            target: T::PedalParam {
                pedal: pedal.into(),
                param: param.into(),
            },
        }
    }

    fn bypass_with(prefix: &'static str, pedal: &'static str) -> LearnTargetDef {
        LearnTargetDef {
            prefix,
            label_key: "bypass",
            target: T::PedalBypass {
                pedal: pedal.into(),
            },
        }
    }

    vec![
        LearnTargetDef {
            prefix: "",
            label_key: "input_gain",
            target: T::InputGain,
        },
        LearnTargetDef {
            prefix: "",
            label_key: "output_gain",
            target: T::OutputGain,
        },
        bypass_with("OD", "green-overdrive"),
        param("OD", "drive", "green-overdrive", "drive"),
        param("OD", "tone", "green-overdrive", "tone"),
        param("OD", "level", "green-overdrive", "level"),
        bypass_with("DS", "amber-distortion"),
        param("DS", "dist", "amber-distortion", "dist"),
        param("DS", "tone", "amber-distortion", "tone"),
        param("DS", "level", "amber-distortion", "level"),
        bypass_with("CH", "blue-chorus-vibrato"),
        param("CH", "rate", "blue-chorus-vibrato", "rate"),
        param("CH", "depth", "blue-chorus-vibrato", "depth"),
        param("CH", "level", "blue-chorus-vibrato", "level"),
        bypass_with("PH", "phase-90"),
        param("PH", "speed", "phase-90", "speed"),
        bypass_with("AD", "analog-delay-2"),
        param("AD", "rate", "analog-delay-2", "repeat_rate"),
        param("AD", "echo", "analog-delay-2", "echo"),
        param("AD", "intensity", "analog-delay-2", "intensity"),
        bypass_with("DD", "digital-delay-3"),
        param("DD", "time", "digital-delay-3", "time"),
        param("DD", "feedback", "digital-delay-3", "feedback"),
        param("DD", "level", "digital-delay-3", "level"),
        bypass_with("CAB", "cab-sim"),
        param("CAB", "low", "cab-sim", "low"),
        param("CAB", "mid", "cab-sim", "mid"),
        param("CAB", "high", "cab-sim", "high"),
        param("CAB", "presence", "cab-sim", "presence"),
        param("CAB", "output", "cab-sim", "output"),
    ]
}

/// Localized display label for a MIDI learn target (for example `OD Drive`).
fn learn_label(lang: i32, def: &LearnTargetDef) -> String {
    let label = tr(lang, def.label_key);
    if def.prefix.is_empty() {
        label.to_string()
    } else {
        format!("{} {label}", def.prefix)
    }
}

#[derive(Debug, Clone)]
pub enum UiMsg {
    /// Slow housekeeping tick (about every 100 ms).
    Tick,
    /// Meter refresh (about every 33 ms).
    Frame,
    SavePreset,
    LoadPreset,
    MovePedalLeft(usize),
    MovePedalRight(usize),
    BeginDragPedal(usize),
    UpdateDragCursor(f32, f32),
    EndDragPedal(f32, f32),
    ResetOrder,
    SetCableRouting(u8),
    CycleCableJacket,
    ToggleDcCables,
    MidiLearnPrev,
    MidiLearnNext,
    MidiLearnArm,
    MidiLearnCancel,
    SetLanguage(i32),
    SetNameMode(i32),
    TestTogglePlay,
    TestPrev,
    TestNext,
    TestLoadWav,
    ZoomOut,
    ZoomReset,
    ZoomIn,
    ZoomFit,
}

impl Model for Data {
    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|msg: &UiMsg, _| match msg {
            UiMsg::Tick => {
                let lang = self.params.language.value();
                if lang != self.last_lang {
                    self.last_lang = lang;
                    self.refresh_target_label(lang);
                    self.refresh_test_label(lang);
                    self.status =
                        tr(lang, "language_changed").replace("{lang}", Lang::from_i32(lang).name());
                }
                if let Some(map) = self.shared.midi_map.try_lock() {
                    let armed = map.learn_target.is_some();
                    drop(map);
                    if learn_finished(self.learn_armed, armed) {
                        self.status = tr(lang, "learn_done").to_string();
                    }
                    self.learn_armed = armed;
                }
                // Free clips replaced by the audio thread here, never there.
                while let Ok(old) = self.shared.old_clip_rx.try_recv() {
                    drop(old);
                }
                self.poll_wav_load();
                self.test_playing = self.shared.test_playing.load(Ordering::Relaxed);
                // Persist the MIDI map only when it changed (learn, preset load
                // or Program Change); the plugin also saves it on unload.
                self.shared.save_midi_map_if_dirty();
                // Standalone desktop mode: enable native OS border resizing and
                // keep the Vizia scale synced after user resizes or maximize.
                let ui_scale = cx.user_scale_factor();
                let ui_changed = self
                    .last_ui_scale
                    .is_some_and(|prev| (ui_scale - prev).abs() > 0.001);
                self.last_ui_scale = Some(ui_scale);
                if !self.window_configured {
                    self.window_configured =
                        platform_window::configure_standalone_window(WINDOW_W, WINDOW_H, MIN_SCALE);
                    if self.window_configured {
                        self.last_window_scale = platform_window::poll_standalone_window_scale(
                            WINDOW_W, WINDOW_H, MIN_SCALE, MAX_SCALE,
                        );
                    }
                } else if let Some(scale) = platform_window::poll_standalone_window_scale(
                    WINDOW_W, WINDOW_H, MIN_SCALE, MAX_SCALE,
                ) {
                    let win_changed = self
                        .last_window_scale
                        .is_some_and(|prev| (scale - prev).abs() > 0.015);
                    self.last_window_scale = Some(scale);
                    if !ui_changed && win_changed && (scale - ui_scale).abs() > 0.015 {
                        let clamped = clamp_scale(scale);
                        self.last_ui_scale = Some(clamped);
                        cx.set_user_scale_factor(clamped);
                    }
                }
            }
            UiMsg::Frame => {
                let inp = amp_to_db(self.shared.input_peak.load());
                let outp = amp_to_db(self.shared.output_peak.load());
                let inr = amp_to_db(self.shared.input_rms.load());
                let outr = amp_to_db(self.shared.output_rms.load());
                self.in_rms_db = fall(self.in_rms_db, inr, RMS_FALL_DB);
                self.out_rms_db = fall(self.out_rms_db, outr, RMS_FALL_DB);
                self.in_peak_db = self.in_peak_hold.update(inp);
                self.out_peak_db = self.out_peak_hold.update(outp);
                self.in_readout = db_text(self.in_peak_hold.max_db());
                self.out_readout = db_text(self.out_peak_hold.max_db());
            }
            UiMsg::MovePedalLeft(i) => {
                self.selected_slot = (*i).min(6);
                move_selected(self, -1);
            }
            UiMsg::MovePedalRight(i) => {
                self.selected_slot = (*i).min(6);
                move_selected(self, 1);
            }
            UiMsg::BeginDragPedal(slot) => {
                let slot = (*slot).min(6);
                self.dragging_from = Some(slot);
                self.drag_hover_slot = Some(slot);
            }
            UiMsg::UpdateDragCursor(x, y) => {
                if self.dragging_from.is_some() {
                    let bounds = *self.deck_bounds.lock();
                    let order = index_to_order7(self.params.chain_order.value());
                    self.drag_hover_slot = pedal_at_scaled_point(bounds, *x, *y, &order);
                }
            }
            UiMsg::EndDragPedal(x, y) => {
                if let Some(from) = self.dragging_from.take() {
                    let bounds = *self.deck_bounds.lock();
                    let order = index_to_order7(self.params.chain_order.value());
                    let target =
                        pedal_at_scaled_point(bounds, *x, *y, &order).or(self.drag_hover_slot);
                    self.drag_hover_slot = None;
                    if let Some(to) = target {
                        if to != from {
                            move_slot_to(self, from, to);
                        }
                    }
                } else {
                    self.drag_hover_slot = None;
                }
            }
            UiMsg::ResetOrder => {
                let setter = ParamSetter::new(self.gui.as_ref());
                setter.begin_set_parameter(&self.params.chain_order);
                setter.set_parameter(&self.params.chain_order, 0);
                setter.end_set_parameter(&self.params.chain_order);
                let lang = self.params.language.value();
                self.status = tr(lang, "order_reset").to_string();
            }
            UiMsg::SetCableRouting(mode) => {
                self.cable_routing = CableRouting::from_u8(*mode);
            }
            UiMsg::CycleCableJacket => {
                self.cable_jacket = self.cable_jacket.next();
            }
            UiMsg::ToggleDcCables => {
                self.show_dc_cables = !self.show_dc_cables;
            }
            UiMsg::SavePreset => {
                let lang = self.params.language.value();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Open Guitar Sounds Board", &["ogsboard"])
                    .set_file_name("preset.ogsboard")
                    .save_file()
                {
                    let board = board_from_params(&self.params);
                    let midi_map = self.shared.midi_map.lock().clone();
                    let name_mode = name_mode_from_param(self.params.name_mode.value());
                    let preset = BoardPreset::new("Preset", board, midi_map, name_mode);
                    match preset.save_json(&path) {
                        Ok(_) => {
                            *self.shared.last_loaded_preset.lock() =
                                Some(path.display().to_string());
                            self.status =
                                tr(lang, "saved").replace("{path}", &path.display().to_string());
                        }
                        Err(e) => {
                            self.status = tr(lang, "save_error").replace("{error}", e.as_str())
                        }
                    }
                }
            }
            UiMsg::LoadPreset => {
                let lang = self.params.language.value();
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Open Guitar Sounds Board", &["ogsboard"])
                    .pick_file()
                {
                    match BoardPreset::load_json(&path) {
                        Ok(preset) => {
                            apply_preset_to_params(
                                &self.params,
                                &preset,
                                self.gui.as_ref(),
                                self.shared.as_ref(),
                            );
                            let mut midi_map = preset.midi_map.clone();
                            midi_map.reserve_capacity();
                            {
                                let mut guard = self.shared.midi_map.lock();
                                *guard = midi_map;
                                self.shared.mark_midi_map_dirty();
                            }
                            self.learn_armed = false;
                            *self.shared.last_loaded_preset.lock() =
                                Some(path.display().to_string());
                            self.status =
                                tr(lang, "loaded").replace("{path}", &path.display().to_string());
                        }
                        Err(e) => {
                            self.status = tr(lang, "load_error").replace("{error}", e.as_str())
                        }
                    }
                }
            }
            UiMsg::MidiLearnPrev => {
                let targets = learn_targets();
                if self.learn_target_idx == 0 {
                    self.learn_target_idx = targets.len().saturating_sub(1);
                } else {
                    self.learn_target_idx -= 1;
                }
                self.refresh_target_label(self.params.language.value());
            }
            UiMsg::MidiLearnNext => {
                let targets = learn_targets();
                if targets.is_empty() {
                    return;
                }
                self.learn_target_idx = (self.learn_target_idx + 1) % targets.len();
                self.refresh_target_label(self.params.language.value());
            }
            UiMsg::MidiLearnArm => {
                let lang = self.params.language.value();
                let targets = learn_targets();
                if let Some(t) = targets.get(self.learn_target_idx) {
                    let name = learn_label(lang, t);
                    self.shared.midi_map.lock().begin_learn(t.target.clone());
                    self.learn_armed = true;
                    self.status = tr(lang, "learn_armed").replace("{target}", &name);
                }
            }
            UiMsg::MidiLearnCancel => {
                let lang = self.params.language.value();
                self.shared.midi_map.lock().cancel_learn();
                self.learn_armed = false;
                self.status = tr(lang, "learn_cancelled").to_string();
            }
            UiMsg::SetLanguage(next) => {
                let next = (*next).clamp(0, 2);
                let setter = ParamSetter::new(self.gui.as_ref());
                setter.begin_set_parameter(&self.params.language);
                setter.set_parameter(&self.params.language, next);
                setter.end_set_parameter(&self.params.language);
                self.last_lang = next;
                self.refresh_target_label(next);
                self.refresh_test_label(next);
                self.status =
                    tr(next, "language_changed").replace("{lang}", Lang::from_i32(next).name());
            }
            UiMsg::SetNameMode(mode) => {
                let setter = ParamSetter::new(self.gui.as_ref());
                setter.begin_set_parameter(&self.params.name_mode);
                setter.set_parameter(&self.params.name_mode, (*mode).clamp(0, 2));
                setter.end_set_parameter(&self.params.name_mode);
            }
            UiMsg::TestTogglePlay => {
                let lang = self.params.language.value();
                let playing = !self.shared.test_playing.load(Ordering::Relaxed);
                self.shared.test_playing.store(playing, Ordering::Relaxed);
                self.test_playing = playing;
                self.status = if playing {
                    tr(lang, "test_playing").replace("{name}", &self.test_label)
                } else {
                    tr(lang, "test_stopped").to_string()
                };
            }
            UiMsg::TestPrev => self.step_test_source(-1),
            UiMsg::TestNext => self.step_test_source(1),
            UiMsg::TestLoadWav => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("WAV", &["wav", "WAV"])
                    .pick_file()
                else {
                    return;
                };
                // Decode on a worker thread: the tick polls the result, so a
                // long, high-sample-rate file never freezes the editor.
                self.wav_load = Some(spawn_wav_decode(path));
            }
            UiMsg::ZoomOut => {
                let next = clamp_scale(cx.user_scale_factor() - 0.1);
                cx.set_user_scale_factor(next);
            }
            UiMsg::ZoomReset => {
                cx.set_user_scale_factor(clamp_scale(1.0));
            }
            UiMsg::ZoomIn => {
                let next = clamp_scale(cx.user_scale_factor() + 0.1);
                cx.set_user_scale_factor(next);
            }
            UiMsg::ZoomFit => {
                let next =
                    platform_window::current_fit_scale(WINDOW_W, WINDOW_H, MIN_SCALE, MAX_SCALE)
                        .unwrap_or(1.15);
                cx.set_user_scale_factor(clamp_scale(next));
            }
        });
    }
}

impl Data {
    /// Refresh the localized learn target label and status line.
    fn refresh_target_label(&mut self, lang: i32) {
        let targets = learn_targets();
        let name = targets
            .get(self.learn_target_idx)
            .map(|t| learn_label(lang, t))
            .unwrap_or_else(|| "?".to_string());
        self.target_label = name.clone();
        self.status = format!("{}: {name}", tr(lang, "midi_target"));
    }

    /// Recomputes the localized name of the selected test source.
    fn refresh_test_label(&mut self, lang: i32) {
        let source = Source::from_index(self.shared.test_source.load(Ordering::Relaxed));
        let clip_name = self.shared.clip_name.lock().clone();
        self.test_label = test_source_label(lang, source, clip_name.as_deref());
    }

    /// Selects the previous (`-1`) or next (`1`) test source, wrapping around.
    /// The loaded WAV clip, when there is one, comes after the patterns.
    fn step_test_source(&mut self, dir: i32) {
        let lang = self.params.language.value();
        let has_clip = self.shared.clip_name.lock().is_some();
        let current = self.shared.test_source.load(Ordering::Relaxed);
        let next = next_test_source(current, dir, has_clip);
        self.shared.test_source.store(next, Ordering::Relaxed);
        self.refresh_test_label(lang);
        if self.test_playing {
            self.status = tr(lang, "test_playing").replace("{name}", &self.test_label);
        }
    }

    /// Applies a finished background WAV decode, if the worker posted one.
    /// Called on the tick; never blocks.
    fn poll_wav_load(&mut self) {
        let lang = self.params.language.value();
        if let Some(status) = take_wav_load_result(&mut self.wav_load, self.shared.as_ref(), lang) {
            self.refresh_test_label(lang);
            self.status = status;
        }
    }
}

/// Polls the pending background WAV decode and applies a finished result to
/// `shared`. Returns the localized status line to show, or `None` while the
/// decode is still running.
///
/// On success the clip is published to the audio thread and the shared test
/// source switches to it; on failure only the status line changes. The
/// receiver slot is cleared when a result arrives or the worker disconnects,
/// so a panicked worker cannot leave the editor polling forever.
fn take_wav_load_result(
    slot: &mut Option<crossbeam_channel::Receiver<WavLoadResult>>,
    shared: &SharedState,
    lang: i32,
) -> Option<String> {
    let result = match slot.as_ref()?.try_recv() {
        Ok(result) => result,
        Err(crossbeam_channel::TryRecvError::Empty) => return None,
        // The worker ended without sending (it panicked); stop polling.
        Err(crossbeam_channel::TryRecvError::Disconnected) => {
            *slot = None;
            return None;
        }
    };
    *slot = None;
    let status = wav_status(lang, &result);
    match result {
        WavLoadResult::Loaded(clip) => {
            let name = clip.name.clone();
            if publish_clip(shared, clip) {
                *shared.clip_name.lock() = Some(name);
                shared
                    .test_source
                    .store(Source::Clip.index(), Ordering::Relaxed);
                shared.test_playing.store(true, Ordering::Relaxed);
                return Some(status);
            }
            None
        }
        WavLoadResult::Failed(_) => Some(status),
    }
}

/// Localized status line for a finished WAV load. Loads reuse the existing
/// `wav_loaded` and `wav_truncated` messages; errors reuse their own keys.
fn wav_status(lang: i32, result: &WavLoadResult) -> String {
    match result {
        WavLoadResult::Loaded(clip) => {
            let key = if clip.truncated {
                "wav_truncated"
            } else {
                "wav_loaded"
            };
            tr(lang, key)
                .replace("{name}", &clip.name)
                .replace("{seconds}", &format!("{:.0}", clip.seconds()))
        }
        WavLoadResult::Failed(e) => tr(lang, e.message_key()).to_string(),
    }
}

/// Hands `clip` to the audio thread, replacing one that is still queued.
/// Returns false when the queue stayed full, so the caller leaves the previous
/// test source untouched.
fn publish_clip(shared: &SharedState, clip: WavClip) -> bool {
    // Only the editor sends clips: dropping one that the audio thread has not
    // taken yet leaves room for this one, and it is freed here rather than on
    // the audio thread.
    drop(shared.clip_rx.try_recv());
    shared.clip_tx.try_send(Box::new(clip)).is_ok()
}

/// Stops the test signal when the editor closes, so the live input is never
/// replaced while nothing on screen shows it. Vizia drops its models with the
/// editor window.
struct StopTestSignalOnClose(Arc<SharedState>);

impl Model for StopTestSignalOnClose {}

impl Drop for StopTestSignalOnClose {
    fn drop(&mut self) {
        self.0.test_playing.store(false, Ordering::Relaxed);
    }
}

/// Longest WAV file name shown in the test source label, in characters.
const MAX_CLIP_LABEL_CHARS: usize = 18;

fn test_source_label(lang: i32, source: Source, clip_name: Option<&str>) -> String {
    match (source, clip_name) {
        (Source::Pattern(i), _) => tr(lang, PATTERNS[i.min(PATTERNS.len() - 1)]).to_string(),
        (Source::Clip, Some(name)) => {
            let short: String = if name.chars().count() > MAX_CLIP_LABEL_CHARS {
                let head: String = name.chars().take(MAX_CLIP_LABEL_CHARS - 1).collect();
                format!("{head}…")
            } else {
                name.to_string()
            };
            tr(lang, "pattern_wav_file").replace("{name}", &short)
        }
        // The clip source with no clip only happens if state was lost; show
        // the first pattern name rather than an empty label.
        (Source::Clip, None) => tr(lang, PATTERNS[0]).to_string(),
    }
}

/// Index of the test source `dir` steps away from `current`, wrapping around.
fn next_test_source(current: u32, dir: i32, has_clip: bool) -> u32 {
    let count = PATTERNS.len() as i64 + i64::from(has_clip);
    let current = i64::from(current.min(count as u32 - 1));
    (current + i64::from(dir.signum())).rem_euclid(count) as u32
}

/// True when a MIDI learn that was armed has just been completed by a CC.
fn learn_finished(was_armed: bool, is_armed: bool) -> bool {
    was_armed && !is_armed
}

/// Highest level the peak readout can show, in dBFS.
const READOUT_MAX_DB: f32 = 24.0;

/// Convert a linear amplitude to dBFS.
fn amp_to_db(v: f32) -> f32 {
    if v.is_nan() || v <= 0.00001 {
        -120.0
    } else if v.is_infinite() {
        READOUT_MAX_DB
    } else {
        (20.0 * v.log10()).min(READOUT_MAX_DB)
    }
}

const RMS_FALL_DB: f32 = 1.4;
const PEAK_FALL_DB: f32 = 0.9;
const PEAK_HOLD_FRAMES: u32 = 40;

fn fall(current: f32, target: f32, rate: f32) -> f32 {
    if target >= current {
        target
    } else {
        (current - rate).max(target).max(METER_MIN_DB)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PeakHold {
    db: f32,
    frames_left: u32,
    max_db: f32,
    max_frames_left: u32,
}

impl Default for PeakHold {
    fn default() -> Self {
        Self {
            db: METER_MIN_DB,
            frames_left: 0,
            max_db: f32::NEG_INFINITY,
            max_frames_left: 0,
        }
    }
}

impl PeakHold {
    fn update(&mut self, sample_db: f32) -> f32 {
        if sample_db >= self.db {
            self.db = sample_db;
            self.frames_left = PEAK_HOLD_FRAMES;
        } else if self.frames_left > 0 {
            self.frames_left -= 1;
        } else {
            self.db = (self.db - PEAK_FALL_DB).max(sample_db).max(METER_MIN_DB);
        }
        if sample_db >= self.max_db || self.max_frames_left == 0 {
            self.max_db = sample_db;
            self.max_frames_left = PEAK_HOLD_FRAMES * 3;
        } else {
            self.max_frames_left -= 1;
        }
        self.db
    }

    fn max_db(&self) -> f32 {
        self.max_db
    }
}

fn db_text(db: f32) -> String {
    if db <= -90.0 {
        "-inf dB".to_string()
    } else {
        format!("{db:+.1} dB")
    }
}

/// Pure helper that moves the element at position `from` to position `to`, shifting intervening
/// elements cleanly while always preserving a valid permutation of `0..7`.
fn reorder_order7(order: [usize; 7], from: usize, to: usize) -> [usize; 7] {
    let from = from.min(6);
    let to = to.min(6);
    if from == to {
        return order;
    }
    let mut vec = order.to_vec();
    let item = vec.remove(from);
    vec.insert(to, item);
    let mut out = [0usize; 7];
    out.copy_from_slice(&vec[..7]);
    out
}

fn move_slot_to(data: &mut Data, from: usize, to: usize) {
    let from = from.min(6);
    let to = to.min(6);
    if from == to {
        return;
    }
    let cur = index_to_order7(data.params.chain_order.value());
    let pedal_idx = cur[from];
    let next = reorder_order7(cur, from, to);
    let new_idx = order7_to_index(&next);
    let setter = ParamSetter::new(data.gui.as_ref());
    setter.begin_set_parameter(&data.params.chain_order);
    setter.set_parameter(&data.params.chain_order, new_idx);
    setter.end_set_parameter(&data.params.chain_order);
    let name = PEDALS.get(pedal_idx).map(|p| p.short).unwrap_or("?");
    let lang = data.params.language.value();
    data.status = tr(lang, "moved")
        .replace("{name}", name)
        .replace("{from}", &(from + 1).to_string())
        .replace("{to}", &(to + 1).to_string());
}

fn move_selected(data: &mut Data, dir: i32) {
    let idx = data.params.chain_order.value();
    let mut order = index_to_order7(idx).to_vec();
    let pedal_idx = data.selected_slot.min(6);
    let Some(pos) = order.iter().position(|&x| x == pedal_idx) else {
        return;
    };
    let new_pos = pos as i32 + dir;
    if new_pos < 0 || new_pos >= order.len() as i32 {
        return;
    }
    let np = new_pos as usize;
    order.swap(pos, np);
    let mut arr = [0usize; 7];
    arr.copy_from_slice(&order[..7]);
    let new_idx = order7_to_index(&arr);
    let setter = ParamSetter::new(data.gui.as_ref());
    setter.begin_set_parameter(&data.params.chain_order);
    setter.set_parameter(&data.params.chain_order, new_idx);
    setter.end_set_parameter(&data.params.chain_order);
    let names = ["OD", "DS", "CH", "PH", "DD", "AD", "CAB"];
    let name = names.get(pedal_idx).copied().unwrap_or("?");
    let lang = data.params.language.value();
    data.status = tr(lang, "moved")
        .replace("{name}", name)
        .replace("{from}", &(pos + 1).to_string())
        .replace("{to}", &(np + 1).to_string());
}

/// Active/bypass state per visual chain slot `0..7`.
fn slot_active_flags(p: &OgsParams) -> [bool; 7] {
    let order = index_to_order7(p.chain_order.value());
    let mut out = [false; 7];
    for (slot, &pedal_idx) in order.iter().enumerate() {
        out[slot] = on_param(p, pedal_idx).value();
    }
    out
}

/// Total 9V DC current draw in milliamps for engaged pedals plus patchbay buffers.
fn total_psu_ma(p: &OgsParams) -> u16 {
    let mut sum = BUFFER_STANDBY_MA;
    for (idx, spec) in PEDALS.iter().enumerate() {
        if on_param(p, idx).value() {
            sum = sum.saturating_add(spec.current_ma);
        }
    }
    sum
}

fn name_mode_from_param(v: i32) -> NameMode {
    match v {
        0 => NameMode::Generic,
        1 => NameMode::Inspired,
        _ => NameMode::Both,
    }
}

fn order_from_board(b: &Board) -> [usize; 7] {
    let mut order = [0usize; 7];
    let mut used = [false; 7];
    let mut count = 0usize;

    for slot in &b.slots {
        if count == 7 {
            break;
        }
        let Some(idx) = PEDAL_KINDS.iter().position(|k| *k == slot.kind) else {
            continue;
        };
        if used[idx] {
            continue;
        }
        used[idx] = true;
        order[count] = idx;
        count += 1;
    }

    for (idx, is_used) in used.iter_mut().enumerate() {
        if count == 7 {
            break;
        }
        if !*is_used {
            *is_used = true;
            order[count] = idx;
            count += 1;
        }
    }

    order
}

fn board_from_params(p: &OgsParams) -> Board {
    let mut board = Board::default();
    let order = index_to_order7(p.chain_order.value());
    let mut ids = Vec::new();
    for i in order {
        if let Some(k) = PEDAL_KINDS.get(i) {
            ids.push(k.id().to_string());
        }
    }
    board.set_order_from_ids(&ids);

    board.input_gain_db = p.input_gain.value();
    board.output_gain_db = p.output_gain.value();

    let set = |board: &mut Board, kind_idx: usize, enabled: bool, params: &[(&str, f32)]| {
        let kind = PEDAL_KINDS[kind_idx];
        if let Some(slot) = board.slot_mut(kind) {
            slot.enabled = enabled;
            for (id, v) in params {
                slot.set(id, *v);
            }
        }
    };
    set(
        &mut board,
        0,
        p.gd_on.value(),
        &[
            ("drive", p.gd_drive.value()),
            ("tone", p.gd_tone.value()),
            ("level", p.gd_level.value()),
        ],
    );
    set(
        &mut board,
        1,
        p.as_on.value(),
        &[
            ("dist", p.as_dist.value()),
            ("tone", p.as_tone.value()),
            ("level", p.as_level.value()),
        ],
    );
    set(
        &mut board,
        2,
        p.ch_on.value(),
        &[
            ("rate", p.ch_rate.value()),
            ("depth", p.ch_depth.value()),
            ("level", p.ch_level.value()),
            ("mode", if p.ch_vibrato.value() { 1.0 } else { 0.0 }),
        ],
    );
    set(
        &mut board,
        3,
        p.ph_on.value(),
        &[("speed", p.ph_speed.value())],
    );
    set(
        &mut board,
        4,
        p.dd_on.value(),
        &[
            ("time", p.dd_time.value()),
            ("feedback", p.dd_feedback.value()),
            ("level", p.dd_level.value()),
            ("hold", if p.dd_hold.value() { 1.0 } else { 0.0 }),
        ],
    );
    set(
        &mut board,
        5,
        p.ad_on.value(),
        &[
            ("repeat_rate", p.ad_rate.value()),
            ("echo", p.ad_echo.value()),
            ("intensity", p.ad_intensity.value()),
        ],
    );
    set(
        &mut board,
        6,
        p.cab_on.value(),
        &[
            ("low", p.cab_low.value()),
            ("mid", p.cab_mid.value()),
            ("high", p.cab_high.value()),
            ("presence", p.cab_presence.value()),
            ("output", p.cab_output.value()),
        ],
    );
    board
}

fn apply_preset_to_params(
    p: &OgsParams,
    preset: &BoardPreset,
    gui: &dyn GuiContext,
    shared: &SharedState,
) {
    let setter = ParamSetter::new(gui);
    fn set_float(setter: &ParamSetter, param: &FloatParam, value: f32) {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, value);
        setter.end_set_parameter(param);
    }
    fn set_bool(setter: &ParamSetter, param: &BoolParam, value: bool) {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, value);
        setter.end_set_parameter(param);
    }
    fn set_int(setter: &ParamSetter, param: &IntParam, value: i32) {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, value);
        setter.end_set_parameter(param);
    }

    let b = &preset.board;
    set_float(&setter, &p.input_gain, b.input_gain_db);
    set_float(&setter, &p.output_gain, b.output_gain_db);

    let nm = match preset.name_mode {
        NameMode::Generic => 0,
        NameMode::Inspired => 1,
        NameMode::Both => 2,
    };
    set_int(&setter, &p.name_mode, nm);

    let order = order_from_board(b);
    set_int(&setter, &p.chain_order, order7_to_index(&order));

    if let Some(s) = b.slot(ogs_core::PedalKind::GreenOverdrive) {
        set_bool(&setter, &p.gd_on, s.enabled);
        set_float(
            &setter,
            &p.gd_drive,
            s.get("drive").or_else(|| s.get("dist")).unwrap_or(0.4),
        );
        set_float(&setter, &p.gd_tone, s.get("tone").unwrap_or(0.55));
        set_float(&setter, &p.gd_level, s.get("level").unwrap_or(0.5));
    }
    if let Some(s) = b.slot(ogs_core::PedalKind::AmberDistortion) {
        set_bool(&setter, &p.as_on, s.enabled);
        set_float(
            &setter,
            &p.as_dist,
            s.get("dist").or_else(|| s.get("drive")).unwrap_or(0.5),
        );
        set_float(&setter, &p.as_tone, s.get("tone").unwrap_or(0.5));
        set_float(&setter, &p.as_level, s.get("level").unwrap_or(0.5));
    }
    if let Some(s) = b.slot(ogs_core::PedalKind::BlueChorusVibrato) {
        set_bool(&setter, &p.ch_on, s.enabled);
        set_float(&setter, &p.ch_rate, s.get("rate").unwrap_or(0.35));
        set_float(&setter, &p.ch_depth, s.get("depth").unwrap_or(0.5));
        set_float(&setter, &p.ch_level, s.get("level").unwrap_or(0.7));
        set_bool(&setter, &p.ch_vibrato, s.get("mode").unwrap_or(0.0) >= 0.5);
    }
    if let Some(s) = b.slot(ogs_core::PedalKind::Phase90) {
        set_bool(&setter, &p.ph_on, s.enabled);
        set_float(&setter, &p.ph_speed, s.get("speed").unwrap_or(0.35));
    }
    if let Some(s) = b.slot(ogs_core::PedalKind::AnalogDelay2) {
        set_bool(&setter, &p.ad_on, s.enabled);
        set_float(&setter, &p.ad_rate, s.get("repeat_rate").unwrap_or(0.35));
        set_float(&setter, &p.ad_echo, s.get("echo").unwrap_or(0.35));
        set_float(&setter, &p.ad_intensity, s.get("intensity").unwrap_or(0.4));
    }
    if let Some(s) = b.slot(ogs_core::PedalKind::DigitalDelay3) {
        set_bool(&setter, &p.dd_on, s.enabled);
        set_float(&setter, &p.dd_time, s.get("time").unwrap_or(0.35));
        set_float(&setter, &p.dd_feedback, s.get("feedback").unwrap_or(0.35));
        set_float(&setter, &p.dd_level, s.get("level").unwrap_or(0.4));
        set_bool(&setter, &p.dd_hold, s.get("hold").unwrap_or(0.0) >= 0.5);
    }
    if let Some(s) = b.slot(ogs_core::PedalKind::CabSim) {
        set_bool(&setter, &p.cab_on, s.enabled);
        set_float(&setter, &p.cab_low, s.get("low").unwrap_or(0.5));
        set_float(&setter, &p.cab_mid, s.get("mid").unwrap_or(0.5));
        set_float(&setter, &p.cab_high, s.get("high").unwrap_or(0.5));
        set_float(&setter, &p.cab_presence, s.get("presence").unwrap_or(0.5));
        set_float(&setter, &p.cab_output, s.get("output").unwrap_or(0.5));
    }

    shared
        .force_param_sync
        .store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Window size in logical pixels.
const WINDOW_W: u32 = 1360;
const WINDOW_H: u32 = 840;
/// Initial uniform scale so the whole pedalboard fits comfortably on laptop screens.
const DEFAULT_SCALE: f64 = 0.84;

/// Minimum and maximum uniform UI scale factors allowed by the zoom controls.
const MIN_SCALE: f64 = 0.55;
const MAX_SCALE: f64 = 2.50;

fn clamp_scale(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.clamp(MIN_SCALE, MAX_SCALE)
    } else {
        DEFAULT_SCALE
    }
}

pub fn default_state() -> Arc<ViziaState> {
    let initial_scale =
        platform_window::standalone_initial_scale(WINDOW_W, WINDOW_H, MIN_SCALE, MAX_SCALE)
            .unwrap_or(DEFAULT_SCALE);
    ViziaState::new_with_default_scale_factor(|| (WINDOW_W, WINDOW_H), initial_scale)
}

/// The "on" parameter of the pedal with the given canonical index.
fn on_param(p: &OgsParams, idx: usize) -> &BoolParam {
    match idx {
        0 => &p.gd_on,
        1 => &p.as_on,
        2 => &p.ch_on,
        3 => &p.ph_on,
        4 => &p.dd_on,
        5 => &p.ad_on,
        _ => &p.cab_on,
    }
}

pub fn create(
    params: Arc<OgsParams>,
    editor_state: Arc<ViziaState>,
    shared: Arc<SharedState>,
) -> Option<Box<dyn Editor>> {
    create_vizia_editor(editor_state, ViziaTheming::Custom, move |cx, gui| {
        assets::register_noto_sans_light(cx);
        assets::register_noto_sans_thin(cx);
        assets::register_noto_sans_regular(cx);
        assets::register_noto_sans_bold(cx);
        if let Err(err) = cx.add_stylesheet(ui::STYLE) {
            nih_error!("Failed to load the editor style sheet: {err:?}");
        }

        let lang = params.language.value();
        let initial_target = learn_targets()
            .first()
            .map(|t| learn_label(lang, t))
            .unwrap_or_else(|| "?".to_string());

        let deck_bounds = Arc::new(Mutex::new((0.0, 0.0, DECK_W, DECK_H)));

        Data {
            params: params.clone(),
            shared: shared.clone(),
            gui: gui.clone(),
            in_rms_db: METER_MIN_DB,
            out_rms_db: METER_MIN_DB,
            in_peak_db: METER_MIN_DB,
            out_peak_db: METER_MIN_DB,
            in_readout: String::from("-inf"),
            out_readout: String::from("-inf"),
            in_peak_hold: PeakHold::default(),
            out_peak_hold: PeakHold::default(),
            status: tr(lang, "ready").to_string(),
            selected_slot: 0,
            learn_target_idx: 0,
            learn_armed: false,
            target_label: initial_target,
            last_lang: lang,
            test_playing: shared.test_playing.load(Ordering::Relaxed),
            test_label: test_source_label(
                lang,
                Source::from_index(shared.test_source.load(Ordering::Relaxed)),
                shared.clip_name.lock().as_deref(),
            ),
            cable_routing: CableRouting::Tidy,
            cable_jacket: CableJacket::Black,
            show_dc_cables: true,
            dragging_from: None,
            drag_hover_slot: None,
            deck_bounds: deck_bounds.clone(),
            wav_load: None,
            window_configured: false,
            last_window_scale: None,
            last_ui_scale: None,
        }
        .build(cx);
        StopTestSignalOnClose(shared.clone()).build(cx);

        cx.spawn(|proxy| {
            let mut frame: u32 = 0;
            loop {
                std::thread::sleep(Duration::from_millis(33));
                if proxy.emit(UiMsg::Frame).is_err() {
                    break;
                }
                frame = frame.wrapping_add(1);
                if frame.is_multiple_of(3) && proxy.emit(UiMsg::Tick).is_err() {
                    break;
                }
            }
        });

        ZStack::new(cx, |cx| {
            Backdrop::new(cx).position_type(PositionType::SelfDirected);

            Binding::new(
                cx,
                Data::params.map(|p| p.language.value()),
                move |cx, lang| {
                    let lang = lang.get(cx);
                    let deck_bounds = deck_bounds.clone();
                    Binding::new(
                        cx,
                        Data::params.map(|p| p.name_mode.value()),
                        move |cx, mode| {
                            let mode = name_mode_from_param(mode.get(cx));
                            let deck_bounds = deck_bounds.clone();
                            VStack::new(cx, |cx| {
                                header(cx, lang);
                                chain_strip(cx, lang);
                                HStack::new(cx, |cx| {
                                    io_patchbay(
                                        cx,
                                        tr(lang, "input_gain"),
                                        |p| &p.input_gain,
                                        Data::in_rms_db,
                                        Data::in_peak_db,
                                        Data::in_readout,
                                    );
                                    pedalboard_deck(cx, lang, mode, deck_bounds);
                                    io_patchbay(
                                        cx,
                                        tr(lang, "output_gain"),
                                        |p| &p.output_gain,
                                        Data::out_rms_db,
                                        Data::out_peak_db,
                                        Data::out_readout,
                                    );
                                })
                                .col_between(Pixels(14.0))
                                .child_left(Stretch(1.0))
                                .child_right(Stretch(1.0))
                                .height(Stretch(1.0));
                                footer(cx, lang);
                            })
                            .child_space(Pixels(14.0))
                            .row_between(Pixels(10.0));
                        },
                    );
                },
            );

            // Must be the last child of the root ZStack so Vizia routes bottom-right corner drags
            // to the resize handle.
            ResizeHandle::new(cx)
                .position_type(PositionType::SelfDirected)
                .left(Stretch(1.0))
                .top(Stretch(1.0))
                .width(Pixels(26.0))
                .height(Pixels(26.0));
        })
        .class("app");
    })
}

/// The top bar: brand, presets, cable management controls, pedal naming and language selectors.
fn header(cx: &mut Context, lang: i32) {
    HStack::new(cx, |cx| {
        Logo::new(cx)
            .width(Pixels(32.0))
            .height(Pixels(36.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        VStack::new(cx, |cx| {
            Label::new(cx, "OPEN GUITAR SOUNDS").class("brand-title");
            Label::new(cx, tr(lang, "tagline")).class("brand-sub");
        })
        .height(Auto)
        .top(Stretch(1.0))
        .bottom(Stretch(1.0))
        .row_between(Pixels(1.0))
        .left(Pixels(10.0));

        Element::new(cx).width(Stretch(1.0)).height(Pixels(1.0));

        // Presets.
        VStack::new(cx, |cx| {
            Label::new(cx, tr(lang, "preset")).class("group-label");
            HStack::new(cx, |cx| {
                Button::new(
                    cx,
                    |cx| cx.emit(UiMsg::SavePreset),
                    |cx| Label::new(cx, tr(lang, "save")),
                )
                .class("btn")
                .width(Pixels(64.0));
                Button::new(
                    cx,
                    |cx| cx.emit(UiMsg::LoadPreset),
                    |cx| Label::new(cx, tr(lang, "load")),
                )
                .class("btn")
                .width(Pixels(64.0));
            })
            .col_between(Pixels(5.0))
            .height(Auto);
        })
        .height(Auto)
        .row_between(Pixels(3.0))
        .right(Pixels(16.0));

        // Cable Management controls: Tidy / Studio / Off + Jacket color cycler.
        VStack::new(cx, |cx| {
            Label::new(cx, tr(lang, "cables")).class("group-label");
            HStack::new(cx, |cx| {
                for (mode, key) in [
                    (0u8, "cables_tidy"),
                    (1u8, "cables_studio"),
                    (2u8, "cables_off"),
                ] {
                    Button::new(
                        cx,
                        move |cx| cx.emit(UiMsg::SetCableRouting(mode)),
                        move |cx| Label::new(cx, tr(lang, key)),
                    )
                    .class("seg-btn")
                    .width(Pixels(56.0))
                    .toggle_class("first", mode == 0)
                    .toggle_class("last", mode == 2)
                    .checked(Data::cable_routing.map(move |r| *r == CableRouting::from_u8(mode)));
                }
                Button::new(
                    cx,
                    |cx| cx.emit(UiMsg::CycleCableJacket),
                    move |cx| {
                        Label::new(
                            cx,
                            Data::cable_jacket.map(move |j| tr(lang, j.i18n_key()).to_string()),
                        )
                    },
                )
                .class("btn")
                .width(Pixels(58.0))
                .left(Pixels(5.0));
            })
            .height(Auto);
        })
        .height(Auto)
        .row_between(Pixels(3.0))
        .right(Pixels(16.0));

        // Pedal naming.
        VStack::new(cx, |cx| {
            Label::new(cx, tr(lang, "name_mode")).class("group-label");
            HStack::new(cx, |cx| {
                for (value, key) in [
                    (0, "names_generic"),
                    (1, "names_inspired"),
                    (2, "names_both"),
                ] {
                    Button::new(
                        cx,
                        move |cx| cx.emit(UiMsg::SetNameMode(value)),
                        move |cx| Label::new(cx, tr(lang, key)),
                    )
                    .class("seg-btn")
                    .width(Pixels(68.0))
                    .toggle_class("first", value == 0)
                    .toggle_class("last", value == 2)
                    .checked(Data::params.map(move |p| p.name_mode.value() == value));
                }
            })
            .height(Auto);
        })
        .height(Auto)
        .row_between(Pixels(3.0))
        .right(Pixels(16.0));

        // Language.
        VStack::new(cx, |cx| {
            Label::new(cx, tr(lang, "language")).class("group-label");
            HStack::new(cx, |cx| {
                for (value, text) in [(0, "EN"), (1, "PT"), (2, "ES")] {
                    Button::new(
                        cx,
                        move |cx| cx.emit(UiMsg::SetLanguage(value)),
                        move |cx| Label::new(cx, text),
                    )
                    .class("seg-btn")
                    .width(Pixels(36.0))
                    .toggle_class("first", value == 0)
                    .toggle_class("last", value == 2)
                    .checked(Data::params.map(move |p| p.language.value() == value));
                }
            })
            .height(Auto);
        })
        .height(Auto)
        .row_between(Pixels(3.0));
    })
    .height(Pixels(54.0));
}

/// Interactive signal chain strip showing signal flow, bypass toggles, drag hint and reset order.
fn chain_strip(cx: &mut Context, lang: i32) {
    HStack::new(cx, |cx| {
        test_transport(cx, lang);
        Element::new(cx)
            .class("chain-divider")
            .left(Pixels(14.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Label::new(cx, tr(lang, "input_short"))
            .class("chain-end")
            .left(Pixels(14.0))
            .right(Pixels(6.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Binding::new(
            cx,
            Data::params.map(|p| p.chain_order.value()),
            |cx, order| {
                let order = index_to_order7(order.get(cx));
                for (pos, idx) in order.into_iter().enumerate() {
                    let spec = PEDALS[idx];
                    Label::new(cx, "›")
                        .class("chain-arrow")
                        .left(Pixels(5.0))
                        .right(Pixels(5.0))
                        .top(Stretch(1.0))
                        .bottom(Stretch(1.0));
                    ParamButton::new(cx, Data::params, move |p| on_param(p, idx))
                        .with_label(format!("{} {}", pos + 1, spec.short))
                        .class("chain-node")
                        .top(Stretch(1.0))
                        .bottom(Stretch(1.0));
                }
            },
        );
        Label::new(cx, "›")
            .class("chain-arrow")
            .left(Pixels(5.0))
            .right(Pixels(5.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Label::new(cx, tr(lang, "output_short"))
            .class("chain-end")
            .right(Pixels(10.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));

        Element::new(cx).width(Stretch(1.0)).height(Pixels(1.0));

        Label::new(cx, tr(lang, "drag_hint"))
            .class("chain-hint")
            .right(Pixels(10.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));

        Button::new(
            cx,
            |cx| cx.emit(UiMsg::ResetOrder),
            move |cx| Label::new(cx, tr(lang, "reset_order")),
        )
        .class("btn")
        .class("chain-reset")
        .right(Pixels(10.0))
        .top(Stretch(1.0))
        .bottom(Stretch(1.0));
    })
    .class("chain-strip");
}

/// Test signal transport: play/stop, source picker and WAV loader. While it
/// plays, the test signal replaces the live input at the start of the chain.
fn test_transport(cx: &mut Context, lang: i32) {
    HStack::new(cx, |cx| {
        Label::new(cx, tr(lang, "test_short"))
            .class("chain-end")
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Button::new(
            cx,
            |cx| cx.emit(UiMsg::TestTogglePlay),
            move |cx| {
                Label::new(
                    cx,
                    Data::test_playing.map(move |on| tr(lang, if *on { "stop" } else { "play" })),
                )
            },
        )
        .class("btn")
        .class("test-play")
        .toggle_class("armed", Data::test_playing)
        .top(Stretch(1.0))
        .bottom(Stretch(1.0));
        Button::new(cx, |cx| cx.emit(UiMsg::TestPrev), |cx| Label::new(cx, "‹"))
            .class("btn")
            .class("square")
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Label::new(cx, Data::test_label)
            .class("test-source")
            .toggle_class("playing", Data::test_playing)
            .text_align(TextAlign::Center)
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Button::new(cx, |cx| cx.emit(UiMsg::TestNext), |cx| Label::new(cx, "›"))
            .class("btn")
            .class("square")
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        Button::new(
            cx,
            |cx| cx.emit(UiMsg::TestLoadWav),
            |cx| Label::new(cx, tr(lang, "load_wav")),
        )
        .class("btn")
        .top(Stretch(1.0))
        .bottom(Stretch(1.0));
    })
    .left(Pixels(14.0))
    .col_between(Pixels(6.0))
    .width(Auto);
}

/// The real slatted aluminum pedalboard deck holding the 7 stompboxes in chain order, plus the
/// isolated 9V DC power supply and compact MIDI controller in bay 8.
fn pedalboard_deck(
    cx: &mut Context,
    lang: i32,
    mode: NameMode,
    deck_bounds: Arc<Mutex<(f32, f32, f32, f32)>>,
) {
    let deck_lens = Data::root.map(|d| {
        let order = index_to_order7(d.params.chain_order.value());
        DeckVisualState {
            cable_routing: d.cable_routing,
            cable_jacket: d.cable_jacket,
            show_dc_cables: d.show_dc_cables,
            dragging_from: d.dragging_from,
            drag_hover_slot: d.drag_hover_slot,
            slot_active: slot_active_flags(&d.params),
            order,
        }
    });

    let overlay_lens = Data::root.map(|d| {
        let order = index_to_order7(d.params.chain_order.value());
        DeckVisualState {
            cable_routing: d.cable_routing,
            cable_jacket: d.cable_jacket,
            show_dc_cables: d.show_dc_cables,
            dragging_from: d.dragging_from,
            drag_hover_slot: d.drag_hover_slot,
            slot_active: slot_active_flags(&d.params),
            order,
        }
    });

    ZStack::new(cx, |cx| {
        PedalboardDeck::new(cx, deck_lens, deck_bounds).position_type(PositionType::SelfDirected);

        Binding::new(
            cx,
            Data::params.map(|p| p.chain_order.value()),
            move |cx, order| {
                let order = index_to_order7(order.get(cx));
                let layout = compute_layout(&order);
                ZStack::new(cx, |cx| {
                    for (pos, &idx) in order.iter().enumerate() {
                        let face = layout.pedals[pos];
                        pedal(cx, lang, mode, idx, pos, face);
                    }
                    power_column(cx, lang, &layout);
                })
                .position_type(PositionType::SelfDirected)
                .left(Pixels(0.0))
                .top(Pixels(0.0))
                .width(Pixels(DECK_W))
                .height(Pixels(DECK_H));
            },
        );

        PatchCableOverlay::new(cx, overlay_lens)
            .position_type(PositionType::SelfDirected)
            .width(Pixels(DECK_W))
            .height(Pixels(DECK_H));
    })
    .width(Pixels(DECK_W))
    .height(Pixels(DECK_H));
}

/// Per-pedal type scale used by the faceplate silkscreen.
fn size_class(idx: usize) -> &'static str {
    match idx {
        0 => "size-ts",
        2 => "size-ce",
        3 => "size-ph",
        6 => "size-cab",
        _ => "size-boss",
    }
}

/// Converts millimetres on the pedal face to logical pixels.
fn mm(v: f32) -> f32 {
    v * PX_PER_MM
}

/// Draw the stompbox with canonical index `idx` at chain position `pos`, using its real enclosure
/// footprint `face` in deck coordinates.
fn pedal(cx: &mut Context, lang: i32, mode: NameMode, idx: usize, pos: usize, face: Rect) {
    let spec = PEDALS[idx];
    let palette = spec.palette;

    let inspired = if spec.inspired == CAB_DESCRIPTION {
        tr(lang, "cab_description").to_string()
    } else {
        spec.inspired.to_string()
    };

    let (title, subtitle) = match mode {
        NameMode::Generic => (spec.name.to_string(), String::new()),
        NameMode::Inspired => (inspired.clone(), String::new()),
        NameMode::Both => (
            spec.name.to_string(),
            tr(lang, "inspired_by").replace("{model}", &inspired),
        ),
    };

    ZStack::new(cx, |cx| {
        // The pedal hardware face, drawn with the original enclosure proportions.
        ZStack::new(cx, |cx| {
            Plate::new(cx, palette, spec.enclosure, spec.width_mm, spec.depth_mm)
                .position_type(PositionType::SelfDirected);
            face_content(cx, lang, idx, spec, &title, &subtitle);
        })
        .position_type(PositionType::SelfDirected)
        .left(Pixels(0.0))
        .top(Pixels(STRIP_H))
        .width(Pixels(face.w))
        .height(Pixels(face.h));

        // Thin editor strip above the enclosure: reorder handle, slot number and arrows.
        pedal_strip(cx, pos, idx);
    })
    .class(size_class(idx))
    .position_type(PositionType::SelfDirected)
    .left(Pixels(face.x))
    .top(Pixels(face.y - STRIP_H))
    .width(Pixels(face.w))
    .height(Pixels(face.h + STRIP_H));
}

/// Editor-only strip above the enclosure, kept outside the pedal face so the hardware stays clean.
fn pedal_strip(cx: &mut Context, pos: usize, idx: usize) {
    HStack::new(cx, |cx| {
        DragGrip::new(
            cx,
            true,
            move |cx| cx.emit(UiMsg::BeginDragPedal(pos)),
            |cx, x, y| cx.emit(UiMsg::UpdateDragCursor(x, y)),
            |cx, x, y| cx.emit(UiMsg::EndDragPedal(x, y)),
        )
        .width(Pixels(12.0))
        .height(Pixels(12.0));

        Label::new(cx, &format!("{}", pos + 1))
            .class("strip-index")
            .width(Pixels(10.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));

        Element::new(cx)
            .width(Stretch(1.0))
            .height(Pixels(1.0))
            .hoverable(false);

        if pos > 0 {
            Button::new(
                cx,
                move |cx| cx.emit(UiMsg::MovePedalLeft(idx)),
                |cx| Label::new(cx, "‹"),
            )
            .class("strip-btn");
        }
        if pos < 6 {
            Button::new(
                cx,
                move |cx| cx.emit(UiMsg::MovePedalRight(idx)),
                |cx| Label::new(cx, "›"),
            )
            .class("strip-btn");
        }
    })
    .position_type(PositionType::SelfDirected)
    .left(Pixels(4.0))
    .right(Pixels(4.0))
    .top(Pixels(0.0))
    .height(Pixels(STRIP_H))
    .col_between(Pixels(2.0));
}

/// One absolutely positioned silkscreen label on the pedal face.
#[allow(clippy::too_many_arguments)]
fn face_label(
    cx: &mut Context,
    text: &str,
    class: &'static str,
    color: &'static str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    align: TextAlign,
) {
    Label::new(cx, text)
        .class(class)
        .class(color)
        .position_type(PositionType::SelfDirected)
        .left(Pixels(x))
        .top(Pixels(y))
        .width(Pixels(w))
        .height(Pixels(h))
        .text_align(align)
        .hoverable(false);
}

/// Vertical silkscreen lettering ("OUTPUT" / "INPUT") printed one character per line.
fn face_vertical(
    cx: &mut Context,
    text: &str,
    class: &'static str,
    color: &'static str,
    x: f32,
    y: f32,
) {
    VStack::new(cx, |cx| {
        for ch in text.chars() {
            Label::new(cx, &ch.to_string())
                .class(class)
                .class(color)
                .width(Stretch(1.0))
                .text_align(TextAlign::Center);
        }
    })
    .position_type(PositionType::SelfDirected)
    .left(Pixels(x))
    .top(Pixels(y))
    .width(Pixels(8.0))
    .row_between(Pixels(-1.0))
    .hoverable(false);
}

/// Absolutely positioned hardware knob.
#[allow(clippy::too_many_arguments)]
fn face_knob<F>(
    cx: &mut Context,
    accent: [u8; 3],
    print: [u8; 3],
    style: KnobStyle,
    param: F,
    x: f32,
    y: f32,
    size: f32,
) where
    F: 'static + Copy + Fn(&Arc<OgsParams>) -> &FloatParam,
{
    Knob::new(
        cx,
        Data::gui.get(cx),
        Data::params,
        param,
        accent,
        print,
        style,
    )
    .position_type(PositionType::SelfDirected)
    .left(Pixels(x - size * 0.5))
    .top(Pixels(y - size * 0.5))
    .width(Pixels(size))
    .height(Pixels(size));
}

/// Absolutely positioned footswitch bound to a boolean parameter.
fn face_switch<F>(
    cx: &mut Context,
    style: FootswitchStyle,
    param: F,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) where
    F: 'static + Copy + Fn(&Arc<OgsParams>) -> &BoolParam,
{
    Footswitch::new(cx, Data::params, param, style)
        .position_type(PositionType::SelfDirected)
        .left(Pixels(x))
        .top(Pixels(y))
        .width(Pixels(w))
        .height(Pixels(h));
}

/// Reverse-engineered control layout of each original pedal, brand marks removed.
fn face_content(
    cx: &mut Context,
    lang: i32,
    idx: usize,
    spec: PedalSpec,
    title: &str,
    subtitle: &str,
) {
    let accent = spec.palette.accent;
    let print = spec.palette.print;
    let knob = spec.knob;

    match idx {
        // 0: TS-808 / TS9. Stepped 70 x 125 mm enclosure.
        0 => {
            face_label(
                cx,
                &title.to_uppercase(),
                "face-title",
                "print-white",
                mm(10.0),
                mm(53.0),
                mm(50.0),
                mm(9.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-white-soft",
                    mm(8.0),
                    mm(62.0),
                    mm(54.0),
                    mm(4.0),
                    TextAlign::Center,
                );
            }
            face_label(
                cx,
                spec.stamp,
                "face-print",
                "print-white",
                mm(4.0),
                mm(29.0),
                mm(24.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "level").to_uppercase().as_str(),
                "face-print",
                "print-white",
                mm(42.0),
                mm(29.0),
                mm(24.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "tone").to_uppercase().as_str(),
                "face-print",
                "print-white",
                mm(23.0),
                mm(10.5),
                mm(24.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_vertical(cx, "OUTPUT", "face-vert", "print-white", mm(4.0), mm(56.0));
            face_vertical(cx, "INPUT", "face-vert", "print-white", mm(61.0), mm(56.0));
            face_label(
                cx,
                spec.stamp,
                "face-stamp",
                "print-white",
                mm(10.0),
                mm(111.0),
                mm(50.0),
                mm(5.0),
                TextAlign::Center,
            );

            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.gd_drive,
                mm(16.0),
                mm(19.0),
                mm(17.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.gd_tone,
                mm(35.0),
                mm(30.5),
                mm(17.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.gd_level,
                mm(54.0),
                mm(19.0),
                mm(17.0),
            );

            Led::new(cx, Data::params.map(|p| p.gd_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(33.0)))
                .top(Pixels(mm(6.0)))
                .width(Pixels(mm(4.0)))
                .height(Pixels(mm(4.0)));

            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(23.0),
                mm(84.0),
                mm(24.0),
                mm(21.0),
            );
        }
        // 1: DS-1. 73 x 129 mm compact with a raised orange deck.
        1 => {
            face_label(
                cx,
                "CHECK",
                "face-check",
                "print-black",
                mm(18.0),
                mm(3.5),
                mm(37.0),
                mm(4.0),
                TextAlign::Center,
            );
            Led::new(cx, Data::params.map(|p| p.as_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(34.5)))
                .top(Pixels(mm(8.0)))
                .width(Pixels(mm(4.0)))
                .height(Pixels(mm(4.0)));

            face_label(
                cx,
                tr(lang, "tone").to_uppercase().as_str(),
                "face-print",
                "print-black",
                mm(3.0),
                mm(41.0),
                mm(25.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "level").to_uppercase().as_str(),
                "face-print",
                "print-black",
                mm(24.0),
                mm(23.0),
                mm(25.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "dist").to_uppercase().as_str(),
                "face-print",
                "print-black",
                mm(45.0),
                mm(41.0),
                mm(25.0),
                mm(4.0),
                TextAlign::Center,
            );

            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.as_tone,
                mm(16.0),
                mm(31.0),
                mm(18.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.as_level,
                mm(36.5),
                mm(38.5),
                mm(18.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.as_dist,
                mm(57.0),
                mm(31.0),
                mm(18.0),
            );

            face_label(
                cx,
                title,
                "face-title",
                "print-black",
                mm(3.0),
                mm(54.0),
                mm(67.0),
                mm(9.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-black-soft",
                    mm(3.0),
                    mm(63.5),
                    mm(67.0),
                    mm(4.5),
                    TextAlign::Center,
                );
            }
            face_label(
                cx,
                "OUTPUT",
                "face-print",
                "print-black",
                mm(3.0),
                mm(50.0),
                mm(20.0),
                mm(4.0),
                TextAlign::Left,
            );
            face_label(
                cx,
                "INPUT",
                "face-print",
                "print-black",
                mm(50.0),
                mm(50.0),
                mm(20.0),
                mm(4.0),
                TextAlign::Right,
            );

            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(3.0),
                mm(78.0),
                mm(67.0),
                mm(46.0),
            );
            face_label(
                cx,
                spec.stamp,
                "treadle-stamp",
                "print-treadle",
                mm(16.0),
                mm(99.0),
                mm(41.0),
                mm(5.0),
                TextAlign::Center,
            );
        }
        // 2: CE-1 console. 260 x 180 mm landscape enclosure with a silver control strip.
        2 => {
            for (key, x) in [("level", 60.0), ("depth", 130.0), ("rate", 200.0)] {
                face_label(
                    cx,
                    tr(lang, key),
                    "face-print",
                    "print-black",
                    mm(x - 22.0),
                    mm(10.0),
                    mm(44.0),
                    mm(4.5),
                    TextAlign::Center,
                );
            }
            face_knob(
                cx,
                accent,
                [30, 30, 32],
                knob,
                |p| &p.ch_level,
                mm(60.0),
                mm(30.0),
                mm(18.0),
            );
            face_knob(
                cx,
                accent,
                [30, 30, 32],
                knob,
                |p| &p.ch_depth,
                mm(130.0),
                mm(30.0),
                mm(18.0),
            );
            face_knob(
                cx,
                accent,
                [30, 30, 32],
                knob,
                |p| &p.ch_rate,
                mm(200.0),
                mm(30.0),
                mm(18.0),
            );

            Led::new(cx, Data::params.map(|p| p.ch_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(18.0)))
                .top(Pixels(mm(54.0)))
                .width(Pixels(mm(5.0)))
                .height(Pixels(mm(5.0)));
            Led::new(cx, Data::params.map(|p| p.ch_vibrato.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(237.0)))
                .top(Pixels(mm(54.0)))
                .width(Pixels(mm(5.0)))
                .height(Pixels(mm(5.0)));

            face_label(
                cx,
                title,
                "face-title",
                "print-orange",
                mm(8.0),
                mm(56.0),
                mm(244.0),
                mm(12.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-orange-soft",
                    mm(8.0),
                    mm(68.0),
                    mm(244.0),
                    mm(6.0),
                    TextAlign::Center,
                );
            }

            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(54.0),
                mm(92.0),
                mm(40.0),
                mm(40.0),
            );
            face_switch(
                cx,
                spec.footswitch,
                |p| &p.ch_vibrato,
                mm(166.0),
                mm(92.0),
                mm(40.0),
                mm(40.0),
            );
            face_label(
                cx,
                "NORMAL/EFFECT",
                "face-switch",
                "print-white",
                mm(44.0),
                mm(135.0),
                mm(60.0),
                mm(4.5),
                TextAlign::Center,
            );
            face_label(
                cx,
                "VIBRATO/CHORUS",
                "face-switch",
                "print-white",
                mm(156.0),
                mm(135.0),
                mm(60.0),
                mm(4.5),
                TextAlign::Center,
            );
            face_label(
                cx,
                spec.stamp,
                "face-stamp",
                "print-orange",
                mm(8.0),
                mm(164.0),
                mm(244.0),
                mm(7.0),
                TextAlign::Center,
            );
        }
        // 3: MXR Phase 90. 64 x 114 mm Hammond box.
        3 => {
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.ph_speed,
                mm(32.0),
                mm(21.0),
                mm(21.0),
            );
            face_label(
                cx,
                tr(lang, "speed").to_uppercase().as_str(),
                "face-print",
                "print-black",
                mm(18.0),
                mm(34.0),
                mm(28.0),
                mm(4.0),
                TextAlign::Center,
            );
            Led::new(cx, Data::params.map(|p| p.ph_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(30.0)))
                .top(Pixels(mm(43.0)))
                .width(Pixels(mm(4.0)))
                .height(Pixels(mm(4.0)));

            face_vertical(cx, "OUTPUT", "face-vert", "print-black", mm(3.0), mm(38.0));
            face_vertical(cx, "INPUT", "face-vert", "print-black", mm(57.0), mm(38.0));

            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(23.0),
                mm(56.0),
                mm(18.0),
                mm(18.0),
            );

            face_label(
                cx,
                title,
                "face-title",
                "print-black",
                mm(2.0),
                mm(88.0),
                mm(60.0),
                mm(10.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-black-soft",
                    mm(2.0),
                    mm(99.0),
                    mm(60.0),
                    mm(4.5),
                    TextAlign::Center,
                );
            }
        }
        // 4: DD-3. 73 x 129 mm compact with a black control panel.
        4 => {
            face_label(
                cx,
                "CHECK",
                "face-check",
                "print-panel",
                mm(18.0),
                mm(3.5),
                mm(37.0),
                mm(4.0),
                TextAlign::Center,
            );
            Led::new(cx, Data::params.map(|p| p.dd_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(34.5)))
                .top(Pixels(mm(8.0)))
                .width(Pixels(mm(4.0)))
                .height(Pixels(mm(4.0)));

            face_label(
                cx,
                tr(lang, "e_level").to_uppercase().as_str(),
                "face-print",
                "print-panel",
                mm(3.0),
                mm(40.0),
                mm(24.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "feedback").to_uppercase().as_str(),
                "face-print",
                "print-panel",
                mm(24.5),
                mm(40.0),
                mm(24.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "time").to_uppercase().as_str(),
                "face-print",
                "print-panel",
                mm(46.0),
                mm(40.0),
                mm(24.0),
                mm(4.0),
                TextAlign::Center,
            );

            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.dd_level,
                mm(16.0),
                mm(31.0),
                mm(17.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.dd_feedback,
                mm(36.5),
                mm(31.0),
                mm(17.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.dd_time,
                mm(57.0),
                mm(31.0),
                mm(17.0),
            );

            ParamButton::new(cx, Data::params, |p| &p.dd_hold)
                .with_label("HOLD")
                .class("panel-switch")
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(52.0)))
                .top(Pixels(mm(2.5)))
                .width(Pixels(mm(18.0)))
                .height(Pixels(mm(6.5)));

            face_label(
                cx,
                title,
                "face-title",
                "print-blue",
                mm(3.0),
                mm(54.0),
                mm(67.0),
                mm(9.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-blue-soft",
                    mm(3.0),
                    mm(63.5),
                    mm(67.0),
                    mm(4.5),
                    TextAlign::Center,
                );
            }
            face_label(
                cx,
                "OUTPUT",
                "face-print",
                "print-blue",
                mm(3.0),
                mm(51.0),
                mm(20.0),
                mm(4.0),
                TextAlign::Left,
            );
            face_label(
                cx,
                "INPUT",
                "face-print",
                "print-blue",
                mm(50.0),
                mm(51.0),
                mm(20.0),
                mm(4.0),
                TextAlign::Right,
            );

            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(3.0),
                mm(78.0),
                mm(67.0),
                mm(46.0),
            );
            face_label(
                cx,
                spec.stamp,
                "treadle-stamp",
                "print-treadle",
                mm(16.0),
                mm(99.0),
                mm(41.0),
                mm(5.0),
                TextAlign::Center,
            );
        }
        // 5: DM-2. 73 x 129 mm compact, pink face, black silkscreen.
        5 => {
            face_label(
                cx,
                "CHECK",
                "face-check",
                "print-black",
                mm(18.0),
                mm(4.0),
                mm(37.0),
                mm(4.0),
                TextAlign::Center,
            );
            Led::new(cx, Data::params.map(|p| p.ad_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(34.5)))
                .top(Pixels(mm(8.5)))
                .width(Pixels(mm(4.0)))
                .height(Pixels(mm(4.0)));

            face_label(
                cx,
                "REPEAT RATE",
                "face-check",
                "print-black",
                mm(2.0),
                mm(42.0),
                mm(28.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "echo").to_uppercase().as_str(),
                "face-print",
                "print-black",
                mm(24.0),
                mm(24.0),
                mm(25.0),
                mm(4.0),
                TextAlign::Center,
            );
            face_label(
                cx,
                tr(lang, "intensity").to_uppercase().as_str(),
                "face-print",
                "print-black",
                mm(45.0),
                mm(42.0),
                mm(26.0),
                mm(4.0),
                TextAlign::Center,
            );

            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.ad_rate,
                mm(16.0),
                mm(32.0),
                mm(17.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.ad_echo,
                mm(36.5),
                mm(40.0),
                mm(17.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.ad_intensity,
                mm(57.0),
                mm(32.0),
                mm(17.0),
            );

            face_label(
                cx,
                title,
                "face-title",
                "print-black",
                mm(3.0),
                mm(54.0),
                mm(67.0),
                mm(9.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-black-soft",
                    mm(3.0),
                    mm(63.5),
                    mm(67.0),
                    mm(4.5),
                    TextAlign::Center,
                );
            }
            face_label(
                cx,
                "OUTPUT",
                "face-print",
                "print-black",
                mm(3.0),
                mm(51.0),
                mm(20.0),
                mm(4.0),
                TextAlign::Left,
            );
            face_label(
                cx,
                "INPUT",
                "face-print",
                "print-black",
                mm(50.0),
                mm(51.0),
                mm(20.0),
                mm(4.0),
                TextAlign::Right,
            );

            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(3.0),
                mm(78.0),
                mm(67.0),
                mm(46.0),
            );
            face_label(
                cx,
                spec.stamp,
                "treadle-stamp",
                "print-treadle",
                mm(16.0),
                mm(99.0),
                mm(41.0),
                mm(5.0),
                TextAlign::Center,
            );
        }
        // 6: Boutique cab simulator, 94 x 120 mm.
        _ => {
            for (key, x) in [("low", 18.0), ("mid", 47.0), ("high", 76.0)] {
                face_label(
                    cx,
                    tr(lang, key),
                    "face-print",
                    "print-cream",
                    mm(x - 13.0),
                    mm(7.0),
                    mm(26.0),
                    mm(4.0),
                    TextAlign::Center,
                );
            }
            for (key, x) in [("presence", 32.0), ("output", 62.0)] {
                face_label(
                    cx,
                    tr(lang, key),
                    "face-print",
                    "print-cream",
                    mm(x - 15.0),
                    mm(35.0),
                    mm(30.0),
                    mm(4.0),
                    TextAlign::Center,
                );
            }

            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.cab_low,
                mm(18.0),
                mm(20.0),
                mm(15.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.cab_mid,
                mm(47.0),
                mm(20.0),
                mm(15.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.cab_high,
                mm(76.0),
                mm(20.0),
                mm(15.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.cab_presence,
                mm(32.0),
                mm(48.0),
                mm(15.0),
            );
            face_knob(
                cx,
                accent,
                print,
                knob,
                |p| &p.cab_output,
                mm(62.0),
                mm(48.0),
                mm(15.0),
            );

            Led::new(cx, Data::params.map(|p| p.cab_on.value()), accent)
                .position_type(PositionType::SelfDirected)
                .left(Pixels(mm(57.0)))
                .top(Pixels(mm(70.0)))
                .width(Pixels(mm(5.0)))
                .height(Pixels(mm(5.0)));
            face_switch(
                cx,
                spec.footswitch,
                move |p| on_param(p, idx),
                mm(35.0),
                mm(68.0),
                mm(22.0),
                mm(22.0),
            );

            face_label(
                cx,
                title,
                "face-title",
                "print-cream",
                mm(4.0),
                mm(94.0),
                mm(86.0),
                mm(8.0),
                TextAlign::Center,
            );
            if !subtitle.is_empty() {
                face_label(
                    cx,
                    subtitle,
                    "face-sub",
                    "print-cream-soft",
                    mm(4.0),
                    mm(102.0),
                    mm(86.0),
                    mm(4.5),
                    TextAlign::Center,
                );
            }
        }
    }
}

/// Side-mounted brushed aluminum Input/Output Patchbay with 1/4" jack socket, gain knob, and VU meter.
fn io_patchbay<F, R, P, T>(
    cx: &mut Context,
    title: &'static str,
    gain: F,
    rms_db: R,
    peak_db: P,
    readout: T,
) where
    F: 'static + Copy + Fn(&Arc<OgsParams>) -> &FloatParam,
    R: Lens<Target = f32>,
    P: Lens<Target = f32>,
    T: Lens<Target = String>,
{
    VStack::new(cx, |cx| {
        Label::new(cx, title)
            .class("io-title")
            .width(Stretch(1.0))
            .text_align(TextAlign::Center);

        JackSocket::new(cx)
            .width(Pixels(28.0))
            .height(Pixels(28.0))
            .left(Stretch(1.0))
            .right(Stretch(1.0));

        Knob::new(
            cx,
            Data::gui.get(cx),
            Data::params,
            gain,
            IO_ACCENT,
            [236, 238, 242],
            KnobStyle::MachinedAluminum,
        )
        .width(Pixels(62.0))
        .height(Pixels(62.0))
        .left(Stretch(1.0))
        .right(Stretch(1.0));

        Label::new(
            cx,
            ParamWidgetBase::make_lens(Data::params, gain, |p| {
                p.normalized_value_to_string(p.modulated_normalized_value(), true)
            }),
        )
        .class("io-value")
        .width(Stretch(1.0))
        .text_align(TextAlign::Center);

        HStack::new(cx, |cx| {
            LevelMeter::new(cx, rms_db, peak_db)
                .width(Pixels(24.0))
                .height(Stretch(1.0));
            ZStack::new(cx, |cx| {
                for db in [0, -6, -12, -24, -36, -48] {
                    let frac = meter_fraction(db as f32);
                    Label::new(cx, &db.to_string())
                        .class("scale-label")
                        .position_type(PositionType::SelfDirected)
                        .top(Percentage((1.0 - frac) * 100.0 - 1.5))
                        .left(Pixels(5.0));
                }
            })
            .width(Pixels(24.0))
            .height(Stretch(1.0));
        })
        .col_between(Pixels(2.0))
        .height(Stretch(1.0))
        .child_left(Stretch(1.0))
        .child_right(Stretch(1.0));

        Label::new(cx, readout)
            .class("io-db")
            .width(Stretch(1.0))
            .text_align(TextAlign::Center);
    })
    .class("io-strip")
    .width(Pixels(96.0))
    .height(Pixels(DECK_H))
    .child_space(Pixels(10.0))
    .row_between(Pixels(7.0));
}

/// Power supply / MIDI column at the far right of the row with fewer pedals.
fn power_column(cx: &mut Context, lang: i32, layout: &BoardLayout) {
    let psu = layout.psu;
    let gap = mm(4.0);
    // Keep enough room for the three MIDI rows (title, target box, buttons) at any row height.
    let midi_h = (psu.h * 0.40).clamp(88.0, 100.0);
    let psu_h = (psu.h - midi_h - gap).max(80.0);
    VStack::new(cx, |cx| {
        psu_brick(cx, lang, psu.w, psu_h);
        midi_module(cx, lang, psu.w, midi_h);
    })
    .position_type(PositionType::SelfDirected)
    .left(Pixels(psu.x))
    .top(Pixels(psu.y))
    .width(Pixels(psu.w))
    .height(Pixels(psu.h))
    .row_between(Pixels(gap));
}

/// Isolated 9V DC power supply brick (`ISO-POWER 8`) with live current draw and DC harness toggle.
fn psu_brick(cx: &mut Context, lang: i32, w: f32, h: f32) {
    let psu_lens = Data::root.map(|d| PsuVisualState {
        slot_active: slot_active_flags(&d.params),
        total_ma: total_psu_ma(&d.params),
        show_dc_cables: d.show_dc_cables,
    });

    ZStack::new(cx, |cx| {
        PowerSupplyPlate::new(cx, psu_lens).position_type(PositionType::SelfDirected);

        VStack::new(cx, |cx| {
            // Space reserved for the 7 canvas-drawn 9V DC barrel jacks and LEDs at the top.
            Element::new(cx).height(Pixels(26.0)).hoverable(false);

            HStack::new(cx, |cx| {
                VStack::new(cx, |cx| {
                    Label::new(cx, "ISO-POWER 8").class("psu-title");
                    Label::new(cx, tr(lang, "psu_sub")).class("psu-sub");
                })
                .height(Auto)
                .width(Stretch(1.0));

                Button::new(
                    cx,
                    |cx| cx.emit(UiMsg::ToggleDcCables),
                    move |cx| Label::new(cx, tr(lang, "dc_cables")),
                )
                .class("psu-dc-btn")
                .checked(Data::show_dc_cables);
            })
            .height(Auto)
            .col_between(Pixels(4.0));

            Label::new(
                cx,
                Data::params.map(|p| format!("{} / {} mA · 9V DC", total_psu_ma(p), PSU_MAX_MA)),
            )
            .class("psu-readout")
            .top(Pixels(2.0));
        })
        .position_type(PositionType::SelfDirected)
        .child_left(Pixels(10.0))
        .child_right(Pixels(10.0))
        .child_top(Pixels(4.0))
        .child_bottom(Pixels(6.0));
    })
    .width(Pixels(w))
    .height(Pixels(h));
}

/// Compact MIDI controller module stacked under the isolated PSU.
fn midi_module(cx: &mut Context, lang: i32, w: f32, h: f32) {
    VStack::new(cx, |cx| {
        HStack::new(cx, |cx| {
            Label::new(cx, "MIDI CTRL").class("card-title");
            Element::new(cx).width(Stretch(1.0)).height(Pixels(1.0));
            Label::new(cx, tr(lang, "midi_target")).class("card-sub");
        })
        .height(Auto);

        HStack::new(cx, |cx| {
            Button::new(
                cx,
                |cx| cx.emit(UiMsg::MidiLearnPrev),
                |cx| Label::new(cx, "‹"),
            )
            .class("btn")
            .class("square");
            Label::new(cx, Data::target_label)
                .class("target-text")
                .width(Stretch(1.0))
                .text_align(TextAlign::Center)
                .top(Stretch(1.0))
                .bottom(Stretch(1.0));
            Button::new(
                cx,
                |cx| cx.emit(UiMsg::MidiLearnNext),
                |cx| Label::new(cx, "›"),
            )
            .class("btn")
            .class("square");
        })
        .class("target-box")
        .col_between(Pixels(4.0))
        .child_space(Pixels(4.0))
        .height(Pixels(28.0));

        HStack::new(cx, |cx| {
            Button::new(
                cx,
                |cx| cx.emit(UiMsg::MidiLearnArm),
                |cx| Label::new(cx, tr(lang, "learn")),
            )
            .class("btn")
            .width(Stretch(1.0))
            .toggle_class("armed", Data::learn_armed);
            Button::new(
                cx,
                |cx| cx.emit(UiMsg::MidiLearnCancel),
                |cx| Label::new(cx, tr(lang, "cancel")),
            )
            .class("btn")
            .width(Stretch(1.0));
        })
        .height(Pixels(28.0))
        .col_between(Pixels(6.0));
    })
    .class("card")
    .width(Pixels(w))
    .height(Pixels(h))
    .child_space(Pixels(5.0))
    .row_between(Pixels(3.0));
}

fn footer(cx: &mut Context, lang: i32) {
    HStack::new(cx, |cx| {
        Label::new(cx, Data::status)
            .class("status")
            .width(Stretch(1.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
        HStack::new(cx, |cx| {
            Button::new(cx, |cx| cx.emit(UiMsg::ZoomOut), |cx| Label::new(cx, "−"))
                .class("zoom-btn");
            Button::new(
                cx,
                |cx| cx.emit(UiMsg::ZoomReset),
                |cx| Label::new(cx, "1:1"),
            )
            .class("zoom-btn")
            .class("zoom-reset");
            Button::new(cx, |cx| cx.emit(UiMsg::ZoomIn), |cx| Label::new(cx, "+"))
                .class("zoom-btn");
            Button::new(
                cx,
                |cx| cx.emit(UiMsg::ZoomFit),
                move |cx| Label::new(cx, tr(lang, "zoom_fit")),
            )
            .class("zoom-btn")
            .class("zoom-reset");
        })
        .col_between(Pixels(3.0))
        .width(Auto)
        .height(Auto)
        .right(Pixels(12.0));
        Label::new(cx, concat!("v", env!("CARGO_PKG_VERSION")))
            .class("version")
            .right(Pixels(24.0))
            .top(Stretch(1.0))
            .bottom(Stretch(1.0));
    })
    .height(Pixels(20.0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signal::WavError;
    use ogs_core::board::{BoardSlot, PedalKind};

    fn board_with(kinds: &[PedalKind]) -> Board {
        Board {
            slots: kinds.iter().copied().map(BoardSlot::new).collect(),
            ..Default::default()
        }
    }

    fn assert_permutation(order: &[usize; 7]) {
        let mut sorted = *order;
        sorted.sort_unstable();
        assert_eq!(sorted, [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn clamp_scale_bounds_and_handles_non_finite() {
        assert_eq!(clamp_scale(0.1), MIN_SCALE);
        assert_eq!(clamp_scale(5.0), MAX_SCALE);
        assert_eq!(clamp_scale(1.0), 1.0);
        assert_eq!(clamp_scale(f64::NAN), DEFAULT_SCALE);
        assert_eq!(clamp_scale(f64::INFINITY), DEFAULT_SCALE);
    }

    #[test]
    fn reorder_order7_moves_and_shifts_cleanly() {
        let base = [0, 1, 2, 3, 4, 5, 6];
        assert_eq!(reorder_order7(base, 0, 3), [1, 2, 3, 0, 4, 5, 6]);
        assert_eq!(reorder_order7(base, 5, 1), [0, 5, 1, 2, 3, 4, 6]);
        assert_eq!(reorder_order7(base, 2, 2), base);
        // Out-of-bounds indices clamp safely instead of panicking.
        let clamped = reorder_order7(base, 99, 0);
        assert_eq!(clamped, [6, 0, 1, 2, 3, 4, 5]);
        assert_permutation(&clamped);
    }

    #[test]
    fn total_psu_ma_tracks_engaged_pedals() {
        let p = OgsParams::default();
        // Only Cab Sim (slot 6) is engaged on startup; all 6 stompboxes start bypassed.
        let default_ma = total_psu_ma(&p);
        assert_eq!(default_ma, BUFFER_STANDBY_MA + PEDALS[6].current_ma);

        let all_on = OgsParams {
            gd_on: BoolParam::new("Green Overdrive On", true),
            as_on: BoolParam::new("Amber Distortion On", true),
            ch_on: BoolParam::new("Blue Chorus On", true),
            ph_on: BoolParam::new("90 Phase On", true),
            ad_on: BoolParam::new("Analog Delay 2 On", true),
            dd_on: BoolParam::new("Digital Delay 3 On", true),
            cab_on: BoolParam::new("Cab Sim On", true),
            ..OgsParams::default()
        };
        let full = total_psu_ma(&all_on);
        let expected: u16 = BUFFER_STANDBY_MA + PEDALS.iter().map(|s| s.current_ma).sum::<u16>();
        assert_eq!(full, expected);
        assert!(full < PSU_MAX_MA);
    }

    #[test]
    fn order_from_board_full_board_preserves_chain_order() {
        let kinds = [
            PedalKind::CabSim,
            PedalKind::Phase90,
            PedalKind::GreenOverdrive,
            PedalKind::AnalogDelay2,
            PedalKind::AmberDistortion,
            PedalKind::DigitalDelay3,
            PedalKind::BlueChorusVibrato,
        ];
        let order = order_from_board(&board_with(&kinds));
        assert_eq!(order, [6, 3, 0, 5, 1, 4, 2]);
        assert_permutation(&order);
    }

    #[test]
    fn order_from_board_partial_board_fills_missing_ascending() {
        let kinds = [
            PedalKind::BlueChorusVibrato,
            PedalKind::CabSim,
            PedalKind::Phase90,
        ];
        let order = order_from_board(&board_with(&kinds));
        assert_eq!(order, [2, 6, 3, 0, 1, 4, 5]);
        assert_permutation(&order);
    }

    #[test]
    fn order_from_board_duplicates_stay_valid_permutation() {
        let kinds = [
            PedalKind::GreenOverdrive,
            PedalKind::GreenOverdrive,
            PedalKind::AmberDistortion,
            PedalKind::CabSim,
            PedalKind::CabSim,
        ];
        let order = order_from_board(&board_with(&kinds));
        assert_eq!(order, [0, 1, 6, 2, 3, 4, 5]);
        assert_permutation(&order);
    }

    #[test]
    fn order_from_board_empty_board_yields_canonical_order() {
        let order = order_from_board(&board_with(&[]));
        assert_eq!(order, [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn amp_to_db_handles_non_finite_input() {
        assert_eq!(amp_to_db(0.0), -120.0);
        assert_eq!(amp_to_db(-1.0), -120.0);
        assert_eq!(amp_to_db(f32::NAN), -120.0);
        assert_eq!(amp_to_db(f32::INFINITY), READOUT_MAX_DB);
        assert!((amp_to_db(1.0)).abs() < 1e-4);
        assert_eq!(amp_to_db(1.0e9), READOUT_MAX_DB);
        assert!((amp_to_db(2.0) - 6.0206).abs() < 1e-3);
    }

    #[test]
    fn fall_has_instant_attack_and_bounded_release() {
        assert_eq!(fall(-40.0, -10.0, 1.4), -10.0);
        assert!((fall(-10.0, -40.0, 1.4) - -11.4).abs() < 1e-5);
        assert_eq!(fall(-59.5, -120.0, 1.4), METER_MIN_DB);
    }

    #[test]
    fn peak_hold_holds_then_falls() {
        let mut hold = PeakHold::default();
        assert_eq!(hold.update(-6.0), -6.0);
        for _ in 0..PEAK_HOLD_FRAMES {
            assert_eq!(hold.update(-60.0), -6.0);
        }
        let released = hold.update(-60.0);
        assert!((METER_MIN_DB..-6.0).contains(&released));
        assert!(hold.max_db() <= -6.0);
    }

    #[test]
    fn db_text_formats_silence_and_levels() {
        assert_eq!(db_text(f32::NEG_INFINITY), "-inf dB");
        assert_eq!(db_text(-120.0), "-inf dB");
        assert_eq!(db_text(-6.04), "-6.0 dB");
        assert_eq!(db_text(1.25), "+1.2 dB");
    }

    #[test]
    fn learn_finished_only_on_armed_to_idle() {
        assert!(learn_finished(true, false));
        assert!(!learn_finished(true, true));
        assert!(!learn_finished(false, false));
        assert!(!learn_finished(false, true));
    }

    #[test]
    fn on_param_maps_each_pedal_to_its_own_switch() {
        let p = OgsParams::default();
        let names = [
            "Green Overdrive On",
            "Amber Distortion On",
            "Blue Chorus On",
            "90 Phase On",
            "Digital Delay 3 On",
            "Analog Delay 2 On",
            "Cab Sim On",
        ];
        for (idx, expected) in names.iter().enumerate() {
            assert_eq!(on_param(&p, idx).name(), *expected);
        }
        assert_eq!(on_param(&p, 99).name(), "Cab Sim On");
    }

    #[test]
    fn learn_label_prefixes_pedal_targets_and_localizes() {
        let targets = learn_targets();
        let input = targets.iter().find(|t| t.prefix.is_empty()).unwrap();
        assert_eq!(learn_label(0, input), "Input Gain");
        assert_eq!(learn_label(1, input), "Ganho de Entrada");
        let drive = targets
            .iter()
            .find(|t| t.prefix == "OD" && t.label_key == "drive")
            .unwrap();
        assert_eq!(learn_label(0, drive), "OD Drive");
        let tone = targets
            .iter()
            .find(|t| t.prefix == "OD" && t.label_key == "tone")
            .unwrap();
        assert_eq!(learn_label(2, tone), "OD Tono");
    }

    #[test]
    fn test_source_steps_wrap_and_include_the_clip_only_when_loaded() {
        let last = PATTERNS.len() as u32 - 1;
        let clip = Source::Clip.index();
        assert_eq!(next_test_source(0, 1, false), 1);
        assert_eq!(next_test_source(0, -1, false), last);
        assert_eq!(next_test_source(last, 1, false), 0);
        assert_eq!(next_test_source(last, 1, true), clip);
        assert_eq!(next_test_source(clip, 1, true), 0);
        assert_eq!(next_test_source(0, -1, true), clip);
        // A stale clip selection without a clip falls back into the patterns.
        assert_eq!(next_test_source(clip, 1, false), 0);
        assert_eq!(next_test_source(u32::MAX, -1, false), last - 1);
    }

    #[test]
    fn closing_the_editor_stops_the_test_signal() {
        let shared = Arc::new(SharedState::default());
        shared.test_playing.store(true, Ordering::Relaxed);
        let guard = StopTestSignalOnClose(shared.clone());
        assert!(shared.test_playing.load(Ordering::Relaxed));
        drop(guard);
        assert!(!shared.test_playing.load(Ordering::Relaxed));
    }

    #[test]
    fn wav_status_reuses_the_existing_messages_in_every_language() {
        let clip = WavClip {
            name: "di.wav".into(),
            samples: vec![0.0; 48_000],
            sample_rate: 48_000.0,
            truncated: false,
        };
        let loaded = WavLoadResult::Loaded(clip);
        assert_eq!(
            wav_status(0, &loaded),
            "Test signal: di.wav (1 s), looping."
        );
        assert_eq!(
            wav_status(1, &loaded),
            "Sinal de teste: di.wav (1 s), em loop."
        );
        assert_eq!(
            wav_status(2, &loaded),
            "Señal de prueba: di.wav (1 s), en bucle."
        );

        let truncated = WavLoadResult::Loaded(WavClip {
            name: "di.wav".into(),
            samples: vec![0.0; 48_000],
            sample_rate: 48_000.0,
            truncated: true,
        });
        assert_eq!(
            wav_status(0, &truncated),
            "Test signal: di.wav, first 1 s only, looping."
        );

        let failed = WavLoadResult::Failed(WavError::Io);
        assert_eq!(wav_status(1, &failed), "Não foi possível abrir o WAV.");
        assert_eq!(wav_status(2, &failed), "No se pudo abrir el WAV.");
    }

    #[test]
    fn decoded_clip_replaces_the_queued_one_and_reaches_the_audio_thread() {
        let shared = SharedState::default();
        assert!(publish_clip(&shared, wav_clip("first")));
        assert!(publish_clip(&shared, wav_clip("second")));
        assert_eq!(shared.clip_rx.try_recv().unwrap().name, "second");
        assert!(shared.clip_rx.try_recv().is_err());
    }

    fn wav_clip(name: &str) -> WavClip {
        WavClip {
            name: name.to_string(),
            samples: vec![0.25; 16],
            sample_rate: 48_000.0,
            truncated: false,
        }
    }

    #[test]
    fn pending_wav_load_keeps_the_slot_until_a_result_arrives() {
        let shared = SharedState::default();
        let (_tx, rx) = crossbeam_channel::bounded(1);
        let mut slot = Some(rx);
        assert!(take_wav_load_result(&mut slot, &shared, 0).is_none());
        assert!(slot.is_some());
        assert!(shared.clip_name.lock().is_none());
        assert!(!shared.test_playing.load(Ordering::Relaxed));
    }

    #[test]
    fn wav_load_result_publishes_the_clip_and_starts_playback() {
        let shared = SharedState::default();
        let (tx, rx) = crossbeam_channel::bounded(1);
        tx.send(WavLoadResult::Loaded(wav_clip("di.wav"))).unwrap();
        let mut slot = Some(rx);
        let status = take_wav_load_result(&mut slot, &shared, 0).expect("status");
        assert!(slot.is_none());
        assert_eq!(status, "Test signal: di.wav (0 s), looping.");
        assert_eq!(shared.clip_name.lock().as_deref(), Some("di.wav"));
        assert_eq!(
            shared.test_source.load(Ordering::Relaxed),
            Source::Clip.index()
        );
        assert!(shared.test_playing.load(Ordering::Relaxed));
        assert_eq!(shared.clip_rx.try_recv().unwrap().name, "di.wav");
    }

    #[test]
    fn wav_load_error_keeps_the_test_source_and_sets_the_status() {
        let shared = SharedState::default();
        let (tx, rx) = crossbeam_channel::bounded(1);
        tx.send(WavLoadResult::Failed(WavError::Empty)).unwrap();
        let mut slot = Some(rx);
        let status = take_wav_load_result(&mut slot, &shared, 1).expect("status");
        assert_eq!(status, "O arquivo WAV não tem áudio.");
        assert!(slot.is_none());
        assert!(shared.clip_name.lock().is_none());
        assert_eq!(shared.test_source.load(Ordering::Relaxed), 0);
        assert!(!shared.test_playing.load(Ordering::Relaxed));
        assert!(shared.clip_rx.try_recv().is_err());
    }

    #[test]
    fn disconnected_wav_load_clears_the_slot() {
        let shared = SharedState::default();
        let (tx, rx) = crossbeam_channel::bounded::<WavLoadResult>(1);
        drop(tx);
        let mut slot = Some(rx);
        assert!(take_wav_load_result(&mut slot, &shared, 0).is_none());
        assert!(slot.is_none());
        assert!(shared.clip_name.lock().is_none());
    }

    #[test]
    fn test_source_label_localizes_and_shortens() {
        assert_eq!(
            test_source_label(0, Source::Pattern(0), None),
            "Clean chords"
        );
        assert_eq!(
            test_source_label(1, Source::Pattern(0), None),
            "Acordes limpos"
        );
        assert_eq!(
            test_source_label(2, Source::Clip, Some("di.wav")),
            "Archivo: di.wav"
        );
        let long = test_source_label(0, Source::Clip, Some("a-very-long-di-recording-name.wav"));
        assert!(long.ends_with('…'));
        assert_eq!(long.chars().count(), "File: ".len() + MAX_CLIP_LABEL_CHARS);
        assert_eq!(test_source_label(0, Source::Clip, None), "Clean chords");
    }

    #[test]
    fn name_mode_param_round_trips() {
        assert_eq!(name_mode_from_param(0), NameMode::Generic);
        assert_eq!(name_mode_from_param(1), NameMode::Inspired);
        assert_eq!(name_mode_from_param(2), NameMode::Both);
        assert_eq!(name_mode_from_param(-1), NameMode::Both);
        assert_eq!(name_mode_from_param(99), NameMode::Both);
    }

    #[test]
    fn board_from_params_maps_delays_to_canonical_slots() {
        let p = OgsParams::default();
        let board = board_from_params(&p);

        let digital = board
            .slot(PedalKind::DigitalDelay3)
            .expect("digital delay slot");
        assert_eq!(digital.get("time"), Some(p.dd_time.value()));
        assert_eq!(digital.get("feedback"), Some(p.dd_feedback.value()));
        assert_eq!(digital.get("level"), Some(p.dd_level.value()));
        assert_eq!(
            digital.get("hold"),
            Some(if p.dd_hold.value() { 1.0 } else { 0.0 })
        );
        assert_eq!(digital.get("repeat_rate"), None);

        let analog = board
            .slot(PedalKind::AnalogDelay2)
            .expect("analog delay slot");
        assert_eq!(analog.get("repeat_rate"), Some(p.ad_rate.value()));
        assert_eq!(analog.get("echo"), Some(p.ad_echo.value()));
        assert_eq!(analog.get("intensity"), Some(p.ad_intensity.value()));
        assert_eq!(analog.get("time"), None);
    }
}
