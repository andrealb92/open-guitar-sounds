use ogs_core::board::BoardRuntime;
use ogs_core::pedal::Pedal;

pub fn make_default_board() -> BoardRuntime {
    let pedals: Vec<Box<dyn Pedal>> = vec![
        Box::new(crate::green_overdrive::GreenOverdrive::default()),
        Box::new(crate::amber_distortion::AmberDistortion::default()),
        Box::new(crate::blue_chorus_vibrato::BlueChorusVibrato::default()),
        Box::new(crate::phase90::Phase90::default()),
        Box::new(crate::digital_delay3::DigitalDelay3::default()),
        Box::new(crate::analog_delay2::AnalogDelay2::default()),
        Box::new(crate::cab_sim_wrap::CabSimPedal::default()),
    ];
    BoardRuntime::new(pedals)
}
