//! Colours, hardware styling and metadata for each pedal enclosure and the pedalboard rig.

/// Physical enclosure silhouette of a stompbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnclosureStyle {
    /// Classic green overdrive enclosure (TS-808/TS9 silhouette): beveled cast body, dark mid band,
    /// wide rectangular rubber stomp pad.
    TubeOverdrive,
    /// Classic Japanese compact stompbox (DS-1 / DD-3 / DM-2 silhouette): stepped upper control
    /// deck, side jack nuts, hinged black rubber treadle pad with bottom thumbscrew.
    BossCompact,
    /// Vintage wide-bevel chorus/vibrato enclosure (CE-1 inspired): brushed metallic faceplate
    /// with classic pinstripes and heavy-duty recessed stomp pad.
    VintageChorus,
    /// Classic die-cast Hammond compact box (Phase 90 silhouette): flat powder-coated face,
    /// minimalist dark frame, single big central knob and bare chrome 3PDT switch.
    MxrCompact,
    /// Boutique studio cabinet simulator stompbox: matte anodized gunmetal enclosure, woven
    /// speaker grill cloth accent band, warm brass pinstripe and chrome 3PDT switch.
    BoutiqueCab,
}

/// Physical knob style matched to each pedal's hardware inspiration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnobStyle {
    /// Black fluted plastic knob with white pointer bar (TS-808/TS9).
    FlutedBlack,
    /// Classic compact black skirted knob with coloured metallic top cap (DS-1 / DD-3 / DM-2).
    BossCap([u8; 3]),
    /// Vintage black skirted knob with brushed silver aluminum top disc (CE-1).
    SilverSkirt,
    /// Tall ribbed black fluted knob with rubber grip ring and bold white stripe (Phase 90).
    MxrFluted,
    /// Machined dark anodized aluminum knob with chamfered rim and amber pointer (Cab Sim / I/O).
    MachinedAluminum,
}

/// Physical footswitch style matched to each pedal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootswitchStyle {
    /// Wide rectangular ribbed dark rubber stomp pad in a brushed metal frame (TS-808/TS9).
    RectangularPad,
    /// Full-width hinged black rubber treadle with horizontal grip bars and bottom thumbscrew.
    BossTreadle,
    /// Recessed vintage rubber stomp pad with brushed aluminum bezel (CE-1).
    VintagePad,
    /// Bare chrome 3PDT stomp switch with hex nut and flat washer (Phase 90 / Cab Sim).
    Chrome3Pdt,
}

/// Patch cable routing presentation on the pedalboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CableRouting {
    /// Clean touring board: flat pancake plugs tucked neatly through the aluminum rail slots.
    Tidy,
    /// Studio top-routed: visible curved patch cables arcing naturally between pedal jacks.
    Studio,
    /// Hidden: clean board view without patch cables.
    Off,
}

impl CableRouting {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Tidy,
            1 => Self::Studio,
            _ => Self::Off,
        }
    }
}

/// Visual jacket finish for the audio patch cables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CableJacket {
    /// Classic matte black studio PVC jacket.
    Black,
    /// Vintage woven yellow/brown tweed cloth jacket.
    Tweed,
    /// Deep crimson stage jacket.
    Crimson,
    /// Cobalt blue studio jacket.
    Cobalt,
}

impl CableJacket {
    pub fn next(self) -> Self {
        match self {
            Self::Black => Self::Tweed,
            Self::Tweed => Self::Crimson,
            Self::Crimson => Self::Cobalt,
            Self::Cobalt => Self::Black,
        }
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::Black => "cable_black",
            Self::Tweed => "cable_tweed",
            Self::Crimson => "cable_red",
            Self::Cobalt => "cable_blue",
        }
    }

    /// Primary cable jacket RGB and secondary specular/braid highlight RGB.
    pub fn colors(self) -> ([u8; 3], [u8; 3]) {
        match self {
            Self::Black => ([30, 32, 38], [76, 80, 92]),
            Self::Tweed => ([198, 152, 74], [122, 82, 34]),
            Self::Crimson => ([168, 38, 44], [224, 86, 82]),
            Self::Cobalt => ([46, 98, 178], [104, 158, 232]),
        }
    }
}

/// Paint colours of one pedal enclosure.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// Enclosure colour at the top edge.
    pub top: [u8; 3],
    /// Enclosure colour at the bottom edge.
    pub bottom: [u8; 3],
    /// Colour of the LED glow and active accents.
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
    /// Brand-free badge text stamped onto the lower enclosure or treadle.
    pub stamp: &'static str,
    /// Typical 9V DC current draw in milliamps (for the isolated power supply readout).
    pub current_ma: u16,
    pub enclosure: EnclosureStyle,
    pub knob: KnobStyle,
    pub footswitch: FootswitchStyle,
    pub palette: Palette,
}

/// English description shown for the cabinet pedal; the UI translates it.
pub const CAB_DESCRIPTION: &str = "IR loader / cab pedal";

pub const PEDALS: [PedalSpec; 7] = [
    // 0: Green Overdrive (inspired by Ibanez TS-808/TS9)
    PedalSpec {
        short: "OD",
        name: "Green Overdrive",
        inspired: "Ibanez TS-808/TS9",
        stamp: "OVERDRIVE",
        current_ma: 10,
        enclosure: EnclosureStyle::TubeOverdrive,
        knob: KnobStyle::FlutedBlack,
        footswitch: FootswitchStyle::RectangularPad,
        palette: Palette {
            top: [54, 168, 92],
            bottom: [24, 114, 56],
            accent: [255, 68, 56],
            class: "ink-light",
        },
    },
    // 1: Amber Distortion (inspired by Boss DS-1)
    PedalSpec {
        short: "DS",
        name: "Amber Distortion",
        inspired: "Boss DS-1",
        stamp: "DISTORTION",
        current_ma: 15,
        enclosure: EnclosureStyle::BossCompact,
        knob: KnobStyle::BossCap([240, 126, 28]),
        footswitch: FootswitchStyle::BossTreadle,
        palette: Palette {
            top: [244, 128, 28],
            bottom: [198, 84, 12],
            accent: [255, 58, 48],
            class: "ink-dark",
        },
    },
    // 2: Blue Chorus/Vibrato (inspired by Boss CE-1)
    PedalSpec {
        short: "CH",
        name: "Blue Chorus/Vibrato",
        inspired: "Boss CE-1",
        stamp: "CHORUS ENSEMBLE",
        current_ma: 45,
        enclosure: EnclosureStyle::VintageChorus,
        knob: KnobStyle::SilverSkirt,
        footswitch: FootswitchStyle::VintagePad,
        palette: Palette {
            top: [66, 124, 214],
            bottom: [30, 68, 146],
            accent: [255, 76, 62],
            class: "ink-light",
        },
    },
    // 3: 90 Phase (inspired by MXR Phase 90)
    PedalSpec {
        short: "PH",
        name: "90 Phase",
        inspired: "MXR Phase 90",
        stamp: "phase 90",
        current_ma: 8,
        enclosure: EnclosureStyle::MxrCompact,
        knob: KnobStyle::MxrFluted,
        footswitch: FootswitchStyle::Chrome3Pdt,
        palette: Palette {
            top: [246, 108, 32],
            bottom: [204, 72, 14],
            accent: [255, 54, 46],
            class: "ink-dark",
        },
    },
    // 4: Digital Delay 3 (inspired by Boss DD-3)
    PedalSpec {
        short: "DD",
        name: "Digital Delay 3",
        inspired: "Boss DD-3",
        stamp: "DIGITAL DELAY",
        current_ma: 75,
        enclosure: EnclosureStyle::BossCompact,
        knob: KnobStyle::BossCap([196, 200, 208]),
        footswitch: FootswitchStyle::BossTreadle,
        palette: Palette {
            top: [238, 235, 224],
            bottom: [200, 196, 182],
            accent: [255, 54, 48],
            class: "ink-dark",
        },
    },
    // 5: Analog Delay 2 (inspired by Boss DM-2)
    PedalSpec {
        short: "AD",
        name: "Analog Delay 2",
        inspired: "Boss DM-2",
        stamp: "ANALOG DELAY",
        current_ma: 35,
        enclosure: EnclosureStyle::BossCompact,
        knob: KnobStyle::BossCap([222, 224, 230]),
        footswitch: FootswitchStyle::BossTreadle,
        palette: Palette {
            top: [168, 38, 68],
            bottom: [114, 20, 44],
            accent: [255, 62, 54],
            class: "ink-light",
        },
    },
    // 6: Cab Sim (pro IR loader / cab pedal)
    PedalSpec {
        short: "CAB",
        name: "Cab Sim",
        inspired: CAB_DESCRIPTION,
        stamp: "CAB SIM",
        current_ma: 250,
        enclosure: EnclosureStyle::BoutiqueCab,
        knob: KnobStyle::MachinedAluminum,
        footswitch: FootswitchStyle::Chrome3Pdt,
        palette: Palette {
            top: [48, 52, 60],
            bottom: [24, 26, 32],
            accent: [255, 166, 62],
            class: "ink-light",
        },
    },
];

/// Accent used by the input and output patchbay gain knobs.
pub const IO_ACCENT: [u8; 3] = [255, 178, 64];

/// Maximum capacity of the isolated 9V DC power supply in milliamps.
pub const PSU_MAX_MA: u16 = 2000;
