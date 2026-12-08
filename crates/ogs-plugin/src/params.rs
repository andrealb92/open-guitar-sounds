use crate::i18n::Lang;
use nih_plug::prelude::*;
use nih_plug_vizia::ViziaState;
use std::sync::Arc;

#[derive(Params)]
pub struct OgsParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<ViziaState>,

    /// UI language: 0=English, 1=Portuguese (Brazil), 2=Spanish.
    #[id = "ui_language"]
    pub language: IntParam,

    #[id = "in_gain"]
    pub input_gain: FloatParam,
    #[id = "out_gain"]
    pub output_gain: FloatParam,

    /// 0=Generic, 1=Inspired, 2=Both
    #[id = "name_mode"]
    pub name_mode: IntParam,

    /// Chain order as permutation index (0..5039 for 7 pedals).
    #[id = "chain_order"]
    pub chain_order: IntParam,

    // Green Overdrive (host ids keep the historical "gd_" prefix)
    #[id = "gd_on"]
    pub gd_on: BoolParam,
    #[id = "gd_dist"]
    pub gd_drive: FloatParam,
    #[id = "gd_tone"]
    pub gd_tone: FloatParam,
    #[id = "gd_level"]
    pub gd_level: FloatParam,

    // Amber Distortion (host ids keep the historical "as_" prefix)
    #[id = "as_on"]
    pub as_on: BoolParam,
    #[id = "as_drive"]
    pub as_dist: FloatParam,
    #[id = "as_tone"]
    pub as_tone: FloatParam,
    #[id = "as_level"]
    pub as_level: FloatParam,

    // Blue Chorus/Vibrato
    #[id = "ch_on"]
    pub ch_on: BoolParam,
    #[id = "ch_rate"]
    pub ch_rate: FloatParam,
    #[id = "ch_depth"]
    pub ch_depth: FloatParam,
    #[id = "ch_level"]
    pub ch_level: FloatParam,
    #[id = "ch_vibrato"]
    pub ch_vibrato: BoolParam,

    // 90 Phase
    #[id = "ph_on"]
    pub ph_on: BoolParam,
    #[id = "ph_speed"]
    pub ph_speed: FloatParam,

    // Analog Delay 2
    #[id = "ad_on"]
    pub ad_on: BoolParam,
    #[id = "ad_rate"]
    pub ad_rate: FloatParam,
    #[id = "ad_echo"]
    pub ad_echo: FloatParam,
    #[id = "ad_intensity"]
    pub ad_intensity: FloatParam,

    // Digital Delay 3
    #[id = "dd_on"]
    pub dd_on: BoolParam,
    #[id = "dd_time"]
    pub dd_time: FloatParam,
    #[id = "dd_feedback"]
    pub dd_feedback: FloatParam,
    #[id = "dd_level"]
    pub dd_level: FloatParam,
    #[id = "dd_hold"]
    pub dd_hold: BoolParam,

    // Cab Sim
    #[id = "cab_on"]
    pub cab_on: BoolParam,
    #[id = "cab_low"]
    pub cab_low: FloatParam,
    #[id = "cab_mid"]
    pub cab_mid: FloatParam,
    #[id = "cab_high"]
    pub cab_high: FloatParam,
    #[id = "cab_presence"]
    pub cab_presence: FloatParam,
    #[id = "cab_output"]
    pub cab_output: FloatParam,
}

fn gain_param(name: &str, default: f32) -> FloatParam {
    FloatParam::new(
        name,
        default,
        FloatRange::Linear {
            min: -24.0,
            max: 24.0,
        },
    )
    .with_unit(" dB")
    .with_step_size(0.1)
}
fn pct(name: &str, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 1.0 })
        .with_unit(" %")
        .with_value_to_string(formatters::v2s_f32_percentage(0))
        .with_string_to_value(formatters::s2v_f32_percentage())
}

impl Default for OgsParams {
    fn default() -> Self {
        Self {
            editor_state: crate::editor::default_state(),
            language: IntParam::new("Language", 0, IntRange::Linear { min: 0, max: 2 })
                .with_value_to_string(Arc::new(|v| Lang::from_i32(v).name().to_string()))
                .with_string_to_value(Arc::new(|s| {
                    let text = s.trim();
                    if let Ok(v) = text.parse::<i32>() {
                        return Some(v.clamp(0, 2));
                    }
                    match text.to_lowercase().as_str() {
                        "english" | "en" => Some(0),
                        "português (brasil)"
                        | "portugues (brasil)"
                        | "português"
                        | "portugues"
                        | "pt-br"
                        | "pt_br" => Some(1),
                        "español" | "espanol" | "es" => Some(2),
                        _ => None,
                    }
                })),
            input_gain: gain_param("Input Gain", 0.0),
            output_gain: gain_param("Output Gain", 0.0),
            name_mode: IntParam::new("Name Mode", 2, IntRange::Linear { min: 0, max: 2 })
                .with_value_to_string(Arc::new(|v| match v {
                    0 => "Generic".into(),
                    1 => "Inspired".into(),
                    _ => "Both".into(),
                })),
            chain_order: IntParam::new("Chain Order", 0, IntRange::Linear { min: 0, max: 5039 })
                .with_value_to_string(Arc::new(|v| {
                    let order = ogs_core::board::index_to_order7(v);
                    let names = ["OD", "DS", "CH", "PH", "DD", "AD", "CAB"];
                    order
                        .iter()
                        .map(|&i| names.get(i).copied().unwrap_or("?"))
                        .collect::<Vec<_>>()
                        .join(" > ")
                }))
                .with_string_to_value(Arc::new(|s| {
                    // accept numeric index; otherwise keep default
                    s.trim().parse().ok()
                })),

            gd_on: BoolParam::new("Green Overdrive On", false),
            gd_drive: pct("Green Overdrive Drive", 0.4),
            gd_tone: pct("Green Overdrive Tone", 0.55),
            gd_level: pct("Green Overdrive Level", 0.5),

            as_on: BoolParam::new("Amber Distortion On", false),
            as_dist: pct("Amber Distortion Dist", 0.5),
            as_tone: pct("Amber Distortion Tone", 0.5),
            as_level: pct("Amber Distortion Level", 0.5),

            ch_on: BoolParam::new("Blue Chorus On", false),
            ch_rate: pct("CH Rate", 0.35),
            ch_depth: pct("CH Depth", 0.5),
            ch_level: pct("CH Level", 0.7),
            ch_vibrato: BoolParam::new("CH Vibrato", false),

            ph_on: BoolParam::new("90 Phase On", false),
            ph_speed: pct("PH Speed", 0.35),

            ad_on: BoolParam::new("Analog Delay 2 On", false),
            ad_rate: pct("AD Repeat Rate", 0.35),
            ad_echo: pct("AD Echo", 0.35),
            ad_intensity: pct("AD Intensity", 0.4),

            dd_on: BoolParam::new("Digital Delay 3 On", false),
            dd_time: pct("DD Time", 0.35),
            dd_feedback: pct("DD F.Back", 0.35),
            dd_level: pct("DD E.Level", 0.4),
            dd_hold: BoolParam::new("DD Hold", false),

            cab_on: BoolParam::new("Cab Sim On", true),
            cab_low: pct("Cab Low", 0.5),
            cab_mid: pct("Cab Mid", 0.5),
            cab_high: pct("Cab High", 0.5),
            cab_presence: pct("Cab Presence", 0.5),
            cab_output: pct("Cab Output", 0.5),
        }
    }
}
