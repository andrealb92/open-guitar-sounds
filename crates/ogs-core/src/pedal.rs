use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PedalCategory {
    Distortion,
    Overdrive,
    Modulation,
    Delay,
    Cabinet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlKind {
    Knob { min: u16, max: u16, default: u16 }, // stored as 0..=1000 for portability
    Toggle { default: bool },
}

#[derive(Debug, Clone)]
pub struct PedalControl {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: ControlKind,
}

#[derive(Debug, Clone)]
pub struct PedalMeta {
    pub id: &'static str,
    pub display_name_generic: &'static str,
    pub inspired_by: &'static str,
    pub brand_inspired: &'static str,
    pub category: PedalCategory,
    pub controls: &'static [PedalControl],
    pub short_description: &'static str,
}

pub trait Pedal: Send {
    fn meta(&self) -> &'static PedalMeta;
    fn prepare(&mut self, sample_rate: f32, max_block: usize);
    /// Clears the pedal's audio state.
    ///
    /// After a reset the pedal must sit on its current parameter values
    /// immediately (smoothers snap to their targets) instead of gliding from
    /// the state of a previous patch.
    fn reset(&mut self);
    /// Process mono buffer in place. RT-safe: no alloc/lock/syscall.
    fn process(&mut self, buffer: &mut [f32]);
    fn set_param(&mut self, id: &str, value: f32);
    fn get_param(&self, id: &str) -> f32;
    fn latency_samples(&self) -> u32 {
        0
    }
}

pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// Helper: map 0..1 knob to a range.
pub fn knob(v: f32, min: f32, max: f32) -> f32 {
    min + clamp01(v) * (max - min)
}
