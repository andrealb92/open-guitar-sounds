use crate::board::{sanitize_gain_db, sanitize_param, Board};
use crate::midi::MidiMap;
use crate::NameMode;
use serde::{Deserialize, Serialize};
use std::io::Read;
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
        // Open the file once and read at most one byte past the limit. Checking
        // the size with `metadata` and then reading leaves a time-of-check to
        // time-of-use gap where a growing file can bypass the cap.
        let mut reader = std::fs::File::open(path)
            .map_err(|e| e.to_string())?
            .take(MAX_PRESET_BYTES + 1);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_PRESET_BYTES {
            return Err("preset file is too large".into());
        }
        let s = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        Self::from_json_str(&s)
    }

    /// Parses a preset, then validates and sanitizes it.
    ///
    /// Gains are clamped to the host range and parameter values to 0..1;
    /// non-finite values and oversized presets are rejected.
    pub fn from_json_str(s: &str) -> Result<Self, String> {
        if s.len() as u64 > MAX_PRESET_BYTES {
            return Err("preset file is too large".into());
        }
        let mut p: Self = serde_json::from_str(s).map_err(|e| e.to_string())?;
        p.validate()?;
        Ok(p)
    }

    /// Validates and sanitizes a preset in place.
    ///
    /// This is the check [`BoardPreset::from_json_str`] runs after parsing. It
    /// is public so presets built in memory can be checked without a JSON round
    /// trip; `serde_json` rejects non-finite literals at parse time, which would
    /// otherwise leave the `is_finite` checks untested.
    pub fn validate(&mut self) -> Result<(), String> {
        if self.format != "ogsboard" {
            return Err("not an ogsboard preset".into());
        }
        let b = &mut self.board;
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
        Ok(())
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
        // `serde_json` rejects `1e999` while parsing, so build the values in
        // memory and call the validation directly. This exercises the
        // `is_finite` checks instead of the JSON parser.
        let mut p = BoardPreset::new("t", Board::default(), MidiMap::default(), NameMode::Generic);

        p.board.input_gain_db = f32::NAN;
        assert_eq!(
            p.validate(),
            Err("preset has a non-finite gain".to_string())
        );

        p.board.input_gain_db = 0.0;
        p.board.output_gain_db = f32::INFINITY;
        assert_eq!(
            p.validate(),
            Err("preset has a non-finite gain".to_string())
        );

        p.board.output_gain_db = 0.0;
        p.board.slots[0].params = vec![("x".to_string(), f32::NEG_INFINITY)];
        assert_eq!(
            p.validate(),
            Err("preset has a non-finite parameter".to_string())
        );

        p.board.slots[0].params[0].1 = 0.5;
        assert_eq!(p.validate(), Ok(()));
    }

    #[test]
    fn load_json_rejects_oversized_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "ogs-preset-oversized-{}-{nanos}.ogsboard",
            std::process::id()
        ));
        std::fs::write(&path, vec![b' '; MAX_PRESET_BYTES as usize + 1]).expect("write large file");

        let result = BoardPreset::load_json(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            result.expect_err("oversized file rejected"),
            "preset file is too large"
        );
    }

    #[test]
    fn load_json_reads_a_valid_file() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "ogs-preset-valid-{}-{nanos}.ogsboard",
            std::process::id()
        ));
        let preset = BoardPreset::new(
            "loaded",
            Board::default(),
            MidiMap::default(),
            NameMode::Generic,
        );
        preset.save_json(&path).expect("save preset");

        let loaded = BoardPreset::load_json(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(loaded.expect("valid preset loads").name, "loaded");
    }

    #[test]
    fn load_json_accepts_a_preset_at_the_byte_limit() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "ogs-preset-at-limit-{}-{nanos}.ogsboard",
            std::process::id()
        ));
        let preset = BoardPreset::new(
            "at-limit",
            Board::default(),
            MidiMap::default(),
            NameMode::Generic,
        );
        let body = serde_json::to_string(&preset).expect("serialize preset");
        let limit = MAX_PRESET_BYTES as usize;
        assert!(body.len() < limit, "fixture must fit under the limit");

        // Trailing whitespace is valid JSON, so padding the preset to exactly the
        // limit proves the cap is inclusive and the parser accepts the padding.
        let padded = format!("{body}{}", " ".repeat(limit - body.len()));
        assert_eq!(padded.len(), limit);
        std::fs::write(&path, padded.as_bytes()).expect("write preset at the limit");
        let loaded = BoardPreset::load_json(&path);
        assert_eq!(loaded.expect("preset at the limit loads").name, "at-limit");

        // One byte past the limit is rejected even though the JSON stays valid.
        let over = format!("{body}{}", " ".repeat(limit + 1 - body.len()));
        assert_eq!(over.len(), limit + 1);
        std::fs::write(&path, over.as_bytes()).expect("write preset past the limit");
        let rejected = BoardPreset::load_json(&path);
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            rejected.expect_err("file past the limit rejected"),
            "preset file is too large"
        );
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
