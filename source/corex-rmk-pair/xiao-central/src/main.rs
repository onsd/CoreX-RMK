#![no_std]
#![no_main]
#[path = "gesture_config_raytac.rs"]
mod gesture_config;
mod pairing;
mod paw_wire;
mod pointing_mode;
mod tuning;
mod tuning_values;

use rmk::macros::rmk_central;

#[rmk_central]
mod keyboard {
    #[register_processor(poll)]
    fn pairing_button() -> crate::pairing::PairingButton {
        use embassy_nrf::gpio::{Input, Level, Output, OutputDrive, Pull};
        crate::pairing::PairingButton::new(
            Input::new(p.P0_02, Pull::Up),
            Output::new(p.P0_06, Level::High, OutputDrive::Standard),
        )
    }
    #[register_processor(poll)]
    fn pointing_mode() -> crate::pointing_mode::PointingModeController<'static, 2> {
        crate::pointing_mode::PointingModeController::<2>::new(&keymap)
    }
}
