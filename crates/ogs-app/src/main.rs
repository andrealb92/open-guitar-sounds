use nih_plug::prelude::*;
use ogs_plugin::platform_window::set_standalone_mode;
use ogs_plugin::OpenGuitarSounds;

fn main() {
    set_standalone_mode(true);
    nih_export_standalone::<OpenGuitarSounds>();
}
