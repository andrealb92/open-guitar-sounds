use ogs_core::preset::BoardPreset;
use ogs_core::{PedalKind, PEDAL_KINDS};

const LEGACY_PRESET: &str = r#"{
  "format": "ogsboard",
  "version": 1,
  "name": "Legacy Board",
  "name_mode": "Both",
  "board": {
    "slots": [
      {"kind": "green-distortion", "enabled": true, "params": [["level",0.5],["tone",0.5],["dist",0.5]]},
      {"kind": "amber-screamer", "enabled": true, "params": [["drive",0.4],["tone",0.55],["level",0.5]]},
      {"kind": "blue-chorus-vibrato", "enabled": true, "params": [["rate",0.35],["depth",0.5],["level",0.7],["mode",0.0]]},
      {"kind": "phase-90", "enabled": true, "params": [["speed",0.35]]},
      {"kind": "digital-delay-3", "enabled": false, "params": [["time",0.35],["feedback",0.35],["level",0.4],["hold",0.0]]},
      {"kind": "analog-delay-2", "enabled": false, "params": [["repeat_rate",0.35],["echo",0.35],["intensity",0.4]]},
      {"kind": "cab-sim", "enabled": true, "params": [["low",0.5],["mid",0.5],["high",0.5],["presence",0.5],["output",0.5]]}
    ],
    "input_gain_db": 0.0,
    "output_gain_db": 0.0
  },
  "midi_map": { "mappings": [] }
}"#;

#[test]
fn legacy_preset_kinds_load_into_new_roles() {
    let preset: BoardPreset = serde_json::from_str(LEGACY_PRESET).expect("legacy preset parses");

    // Old "green-distortion" slot is now the green overdrive slot.
    assert_eq!(preset.board.slots[0].kind, PedalKind::GreenOverdrive);
    assert_eq!(preset.board.slots[0].kind.id(), "green-overdrive");
    // Old "amber-screamer" slot is now the amber distortion slot.
    assert_eq!(preset.board.slots[1].kind, PedalKind::AmberDistortion);
    assert_eq!(preset.board.slots[1].kind.id(), "amber-distortion");

    // Legacy param keys are preserved so the pedals can consume them via aliases.
    assert_eq!(preset.board.slots[0].get("dist"), Some(0.5));
    assert_eq!(preset.board.slots[1].get("drive"), Some(0.4));
}

#[test]
fn from_id_accepts_legacy_and_current_ids() {
    assert_eq!(
        PedalKind::from_id("green-distortion"),
        Some(PedalKind::GreenOverdrive)
    );
    assert_eq!(
        PedalKind::from_id("amber-screamer"),
        Some(PedalKind::AmberDistortion)
    );
    assert_eq!(
        PedalKind::from_id("green-overdrive"),
        Some(PedalKind::GreenOverdrive)
    );
    assert_eq!(
        PedalKind::from_id("amber-distortion"),
        Some(PedalKind::AmberDistortion)
    );
}

#[test]
fn canonical_slot_positions_are_stable() {
    assert_eq!(PEDAL_KINDS[0], PedalKind::GreenOverdrive);
    assert_eq!(PEDAL_KINDS[1], PedalKind::AmberDistortion);
    assert_eq!(PEDAL_KINDS[2], PedalKind::BlueChorusVibrato);
    assert_eq!(PEDAL_KINDS[3], PedalKind::Phase90);
    assert_eq!(PEDAL_KINDS[4], PedalKind::DigitalDelay3);
    assert_eq!(PEDAL_KINDS[5], PedalKind::AnalogDelay2);
    assert_eq!(PEDAL_KINDS[6], PedalKind::CabSim);
}

#[test]
fn preset_round_trips_with_new_ids() {
    let preset: BoardPreset = serde_json::from_str(LEGACY_PRESET).expect("legacy preset parses");
    let json = serde_json::to_string(&preset).expect("preset serializes");
    assert!(json.contains("\"green-overdrive\""));
    assert!(json.contains("\"amber-distortion\""));
    assert!(!json.contains("\"green-distortion\""));
    assert!(!json.contains("\"amber-screamer\""));

    let again: BoardPreset = serde_json::from_str(&json).expect("round trip parses");
    assert_eq!(again.board.order_ids(), preset.board.order_ids());
}

#[test]
fn shipped_default_preset_loads() {
    let path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../presets/default.ogsboard");
    let preset = BoardPreset::load_json(&path).expect("default preset loads");
    assert_eq!(preset.board.slots.len(), PEDAL_KINDS.len());
    for (slot, kind) in preset.board.slots.iter().zip(PEDAL_KINDS.iter()) {
        assert_eq!(slot.kind, *kind);
        assert_eq!(slot.kind.id(), kind.id());
    }
    assert_eq!(preset.board.slots[0].get("drive"), Some(0.4));
    assert_eq!(preset.board.slots[1].get("dist"), Some(0.5));
}
