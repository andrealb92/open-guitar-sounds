use crate::board::{sanitize_gain_db, sanitize_param, Board};
use crate::midi::MidiMap;
use crate::NameMode;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardPreset {
    pub format: String, // "ogsboard"
    pub version: u32,
    pub name: String,
    pub name_mode: NameMode,
    pub board: Board,
    #[serde(default)]
    pub midi_map: MidiMap,
}

/// Largest `.ogsboard` file accepted by `load_json`.
pub const MAX_PRESET_BYTES: u64 = 256 * 1024;
/// Most slots a preset may contain (one per pedal).
pub const MAX_SLOTS: usize = 7;
/// Most parameters a single slot may contain.
pub const MAX_PARAMS_PER_SLOT: usize = 64;

impl BoardPreset {
    pub fn new(
        name: impl Into<String>,
        board: Board,
        midi_map: MidiMap,
        name_mode: NameMode,
    ) -> Self {
        Self {
            format: "ogsboard".to_string(),
            version: 1,
            name: name.into(),
            name_mode,
            board,
            midi_map,
        }
    }

    pub fn save_json(&self, path: &Path) -> Result<(), String> {
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, s).map_err(|e| e.to_string())
    }
    pub fn load_json(path: &Path) -> Result<Self, String> {
        let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if len > MAX_PRESET_BYTES {
            return Err("preset file is too large".into());
        }
        let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Self::from_json_str(&s)
    }

    /// Parses and validates a preset. Gains are clamped to the host range and
    /// parameter values to 0..1; non-finite values and oversized presets are
    /// rejected.
    pub fn from_json_str(s: &str) -> Result<Self, String> {
        if s.len() as u64 > MAX_PRESET_BYTES {
            return Err("preset file is too large".into());
        }
        let mut p: Self = serde_json::from_str(s).map_err(|e| e.to_string())?;
        if p.format != "ogsboard" {
            return Err("not an ogsboard preset".into());
        }
        let b = &mut p.board;
        if b.slots.len() > MAX_SLOTS {
            return Err("preset has too many slots".into());
        }
        if !b.input_gain_db.is_finite() || !b.output_gain_db.is_finite() {
            return Err("preset has a non-finite gain".into());
        }
        b.input_gain_db = sanitize_gain_db(b.input_gain_db);
        b.output_gain_db = sanitize_gain_db(b.output_gain_db);
        for slot in &mut b.slots {
            if slot.params.len() > MAX_PARAMS_PER_SLOT {
                return Err("preset slot has too many parameters".into());
            }
            for (_, v) in &mut slot.params {
                *v = sanitize_param(*v).ok_or("preset has a non-finite parameter")?;
            }
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(out_gain: &str, param: &str) -> String {
        format!(
            r#"{{"format":"ogsboard","version":1,"name":"t","name_mode":"Generic",
            "board":{{"slots":[{{"kind":"cab-sim","enabled":true,"params":[["x",{param}]]}}],
            "input_gain_db":400.0,"output_gain_db":{out_gain}}}}}"#
        )
    }

    #[test]
    fn clamps_gains_and_params() {
        let p = BoardPreset::from_json_str(&json("1000.0", "7.5")).unwrap();
        assert_eq!(p.board.input_gain_db, 24.0);
        assert_eq!(p.board.output_gain_db, 24.0);
        assert_eq!(p.board.slots[0].params[0].1, 1.0);
    }

    #[test]
    fn rejects_non_finite_values() {
        assert!(BoardPreset::from_json_str(&json("1e999", "0.5")).is_err());
        assert!(BoardPreset::from_json_str(&json("0.0", "1e999")).is_err());
    }

    #[test]
    fn rejects_oversized_presets() {
        let one = r#"["x",0.5]"#;
        let many = vec![one; MAX_PARAMS_PER_SLOT + 1].join(",");
        let s = json("0.0", "0.5").replace(one, &many);
        assert!(BoardPreset::from_json_str(&s).is_err());

        let slot = r#"{"kind":"cab-sim","enabled":true,"params":[]}"#;
        let slots = [slot; MAX_SLOTS + 1].join(",");
        let s = format!(
            r#"{{"format":"ogsboard","version":1,"name":"t","name_mode":"Generic",
            "board":{{"slots":[{slots}],"input_gain_db":0.0,"output_gain_db":0.0}}}}"#
        );
        assert!(BoardPreset::from_json_str(&s).is_err());

        let big = " ".repeat(MAX_PRESET_BYTES as usize + 1);
        assert!(BoardPreset::from_json_str(&big).is_err());
    }
}
