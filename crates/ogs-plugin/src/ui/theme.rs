//! Colours, hardware styling and metadata for each pedal enclosure and the pedalboard rig.

/// Physical enclosure silhouette of a stompbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnclosureStyle {
    /// Classic green overdrive enclosure (TS-808/TS9 silhouette): beveled cast body, dark mid band,
    /// wide rectangular rubber stomp pad.
    TubeOverdrive,
    /// Classic Japanese compact stompbox (DS-1 / DM-2 silhouette): stepped upper control
    /// deck, side jack nuts, hinged black rubber treadle pad with bottom thumbscrew.
    BossCompact,
    /// Classic Boss compact with a raised black control panel (DD-3): black inset deck,
    /// silver body and the full-width hinged treadle.
    BossCompactPanel,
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
    /// Black fluted plastic knob with a white pointer bar and printed level dots (TS-808/TS9).
    FlutedBlack,
    /// Classic Boss knob: black ribbed skirt under a polished metal cap (DS-1 / DM-2).
    BossCap([u8; 3]),
    /// Vintage black skirted knob with a brushed silver aluminium top disc (CE-1).
    SilverSkirt,
    /// Large ribbed black knob with a white pointer line (MXR Phase 90).
    MxrFluted,
    /// Machined dark anodized aluminium knob with a chamfered rim and amber pointer (Cab Sim / I/O).
    MachinedAluminum,
}

/// Physical footswitch style matched to each pedal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootswitchStyle {
    /// Large square chrome stomp switch in a cast metal bezel (TS-808/TS9).
    RectangularPad,
    /// Full-width hinged black rubber treadle with grip bars and a bottom thumbscrew (Boss).
    BossTreadle,
    /// Heavy round chrome console switch with a wide collar (CE-1).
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
    /// Silkscreen print colour of the face lettering.
    pub print: [u8; 3],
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
    /// Real enclosure width in millimetres (left-to-right across the board).
    pub width_mm: f32,
    /// Real enclosure depth in millimetres (the face height seen from above).
    pub depth_mm: f32,
    pub enclosure: EnclosureStyle,
    pub knob: KnobStyle,
    pub footswitch: FootswitchStyle,
    pub palette: Palette,
}

/// Logical pixels per millimetre on the pedalboard. All pedals share this scale so their
/// relative sizes match the real hardware.
pub const PX_PER_MM: f32 = 1.72;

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
        width_mm: 70.0,
        depth_mm: 125.0,
        enclosure: EnclosureStyle::TubeOverdrive,
        knob: KnobStyle::FlutedBlack,
        footswitch: FootswitchStyle::RectangularPad,
        palette: Palette {
            top: [82, 196, 126],
            bottom: [42, 158, 96],
            accent: [255, 48, 42],
            print: [244, 248, 244],
        },
    },
    // 1: Amber Distortion (inspired by Boss DS-1)
    PedalSpec {
        short: "DS",
        name: "Amber Distortion",
        inspired: "Boss DS-1",
        stamp: "DISTORTION",
        current_ma: 15,
        width_mm: 73.0,
        depth_mm: 129.0,
        enclosure: EnclosureStyle::BossCompact,
        knob: KnobStyle::BossCap([232, 236, 242]),
        footswitch: FootswitchStyle::BossTreadle,
        palette: Palette {
            top: [244, 132, 44],
            bottom: [206, 94, 18],
            accent: [255, 48, 40],
            print: [26, 18, 10],
        },
    },
    // 2: Blue Chorus/Vibrato (inspired by Boss CE-1)
    PedalSpec {
        short: "CH",
        name: "Blue Chorus/Vibrato",
        inspired: "Boss CE-1",
        stamp: "CHORUS ENSEMBLE",
        current_ma: 45,
        width_mm: 260.0,
        depth_mm: 180.0,
        enclosure: EnclosureStyle::VintageChorus,
        knob: KnobStyle::SilverSkirt,
        footswitch: FootswitchStyle::VintagePad,
        palette: Palette {
            top: [84, 80, 78],
            bottom: [44, 42, 40],
            accent: [255, 72, 58],
            print: [236, 120, 58],
        },
    },
    // 3: 90 Phase (inspired by MXR Phase 90)
    PedalSpec {
        short: "PH",
        name: "90 Phase",
        inspired: "MXR Phase 90",
        stamp: "phase 90",
        current_ma: 8,
        width_mm: 64.0,
        depth_mm: 114.0,
        enclosure: EnclosureStyle::MxrCompact,
        knob: KnobStyle::MxrFluted,
        footswitch: FootswitchStyle::Chrome3Pdt,
        palette: Palette {
            top: [240, 126, 36],
            bottom: [202, 90, 14],
            accent: [255, 46, 38],
            print: [26, 18, 10],
        },
    },
    // 4: Digital Delay 3 (inspired by Boss DD-3)
    PedalSpec {
        short: "DD",
        name: "Digital Delay 3",
        inspired: "Boss DD-3",
        stamp: "DIGITAL DELAY",
        current_ma: 75,
        width_mm: 73.0,
        depth_mm: 129.0,
        enclosure: EnclosureStyle::BossCompactPanel,
        knob: KnobStyle::BossCap([54, 176, 190]),
        footswitch: FootswitchStyle::BossTreadle,
        palette: Palette {
            top: [230, 228, 220],
            bottom: [198, 195, 186],
            accent: [255, 52, 46],
            print: [42, 146, 196],
        },
    },
    // 5: Analog Delay 2 (inspired by Boss DM-2)
    PedalSpec {
        short: "AD",
        name: "Analog Delay 2",
        inspired: "Boss DM-2",
        stamp: "ANALOG DELAY",
        current_ma: 35,
        width_mm: 73.0,
        depth_mm: 129.0,
        enclosure: EnclosureStyle::BossCompact,
        knob: KnobStyle::BossCap([226, 228, 232]),
        footswitch: FootswitchStyle::BossTreadle,
        palette: Palette {
            top: [196, 58, 98],
            bottom: [148, 32, 72],
            accent: [255, 58, 50],
            print: [26, 14, 18],
        },
    },
    // 6: Cab Sim (pro IR loader / cab pedal)
    PedalSpec {
        short: "CAB",
        name: "Cab Sim",
        inspired: CAB_DESCRIPTION,
        stamp: "CAB SIM",
        current_ma: 250,
        width_mm: 94.0,
        depth_mm: 120.0,
        enclosure: EnclosureStyle::BoutiqueCab,
        knob: KnobStyle::MachinedAluminum,
        footswitch: FootswitchStyle::Chrome3Pdt,
        palette: Palette {
            top: [48, 52, 60],
            bottom: [24, 26, 32],
            accent: [255, 166, 62],
            print: [232, 214, 182],
        },
    },
];

/// Accent used by the input and output patchbay gain knobs.
pub const IO_ACCENT: [u8; 3] = [255, 178, 64];

/// Maximum capacity of the isolated 9V DC power supply in milliamps.
pub const PSU_MAX_MA: u16 = 2000;
