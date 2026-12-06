pub mod board;
pub mod midi;
pub mod pedal;
pub mod preset;

pub use board::{Board, BoardSlot, PedalKind, PEDAL_KINDS};
pub use midi::{MidiMap, MidiMapping, MidiTarget};
pub use pedal::{ControlKind, Pedal, PedalCategory, PedalControl, PedalMeta};
pub use preset::BoardPreset;

pub const SAMPLE_RATES: &[u32] = &[44100, 48000, 88200, 96000];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NameMode {
    Generic,
    Inspired,
    #[default]
    Both,
}
