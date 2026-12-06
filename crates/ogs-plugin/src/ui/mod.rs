//! Editor look and feel: theme data, custom-drawn widgets and the style sheet.

pub mod theme;
pub mod widgets;

/// Style sheet applied on top of the default nih-plug theme.
pub const STYLE: &str = include_str!("style.css");
