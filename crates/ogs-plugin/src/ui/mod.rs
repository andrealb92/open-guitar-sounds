//! Editor look and feel: theme data, pedalboard canvas, custom-drawn widgets and the style sheet.

pub mod board_canvas;
pub mod theme;
pub mod widgets;

/// Style sheet applied on top of the default nih-plug theme.
pub const STYLE: &str = include_str!("style.css");
