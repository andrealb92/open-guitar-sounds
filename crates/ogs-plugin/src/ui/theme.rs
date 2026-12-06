//! Colours and metadata for each pedal enclosure.

/// Paint colours of one pedal enclosure.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Enclosure colour at the top edge.
    pub top: [u8; 3],
    /// Enclosure colour at the bottom edge.
    pub bottom: [u8; 3],
    /// Colour of the knob value ring and the status LED.
    pub accent: [u8; 3],
    /// CSS class that selects the engraving colours.
    pub class: &'static str,
}

/// Static description of one pedal as shown in the editor.
#[derive(Clone, Copy, Debug)]
pub struct PedalSpec {
    /// Short label used in the signal chain strip.
    pub short: &'static str,
    /// Generic product name.
    pub name: &'static str,
    /// Model that inspired the sound.
    pub inspired: &'static str,
    pub palette: Palette,
}

/// English description shown for the cabinet pedal; the UI translates it.
pub const CAB_DESCRIPTION: &str = "IR loader / cab pedal";

pub const PEDALS: [PedalSpec; 7] = [
    PedalSpec {
        short: "OD",
        name: "Green Overdrive",
        inspired: "Ibanez TS-808/TS9",
        palette: Palette {
            top: [64, 168, 98],
            bottom: [24, 104, 58],
            accent: [170, 255, 196],
            class: "ink-light",
        },
    },
    PedalSpec {
        short: "DS",
        name: "Amber Distortion",
        inspired: "Boss DS-1",
        palette: Palette {
            top: [250, 196, 66],
            bottom: [214, 132, 22],
            accent: [255, 244, 190],
            class: "ink-dark",
        },
    },
    PedalSpec {
        short: "CH",
        name: "Blue Chorus/Vibrato",
        inspired: "Boss CE-1",
        palette: Palette {
            top: [70, 134, 232],
            bottom: [30, 70, 160],
            accent: [170, 214, 255],
            class: "ink-light",
        },
    },
    PedalSpec {
        short: "PH",
        name: "90 Phase",
        inspired: "MXR Phase 90",
        palette: Palette {
            top: [244, 124, 56],
            bottom: [190, 74, 22],
            accent: [255, 214, 170],
            class: "ink-dark",
        },
    },
    PedalSpec {
        short: "DD",
        name: "Digital Delay 3",
        inspired: "Boss DD-3",
        palette: Palette {
            top: [238, 235, 226],
            bottom: [186, 182, 168],
            accent: [48, 200, 150],
            class: "ink-dark",
        },
    },
    PedalSpec {
        short: "AD",
        name: "Analog Delay 2",
        inspired: "Boss DM-2",
        palette: Palette {
            top: [136, 90, 196],
            bottom: [74, 40, 124],
            accent: [222, 196, 255],
            class: "ink-light",
        },
    },
    PedalSpec {
        short: "CAB",
        name: "Cab Sim",
        inspired: CAB_DESCRIPTION,
        palette: Palette {
            top: [56, 59, 68],
            bottom: [26, 27, 32],
            accent: [255, 120, 90],
            class: "ink-light",
        },
    },
];

/// Accent used by the input and output gain strips.
pub const IO_ACCENT: [u8; 3] = [92, 214, 255];
