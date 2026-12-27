#![no_std]
#![no_main]
mod pairing_keys;
mod paw3222;
mod paw3222_schedule;
mod paw_wire;
mod trial_pairing;
use rmk::macros::rmk_peripheral;

// ID 1 matches the XIAO central's right-hand matrix region.
#[rmk_peripheral(id = 1)]
mod keyboard {
    #[register_processor(poll)]
    fn trial_pairing() -> crate::trial_pairing::TrialPairing {
        crate::trial_pairing::TrialPairing {}
    }
    #[register_processor(poll)]
    fn pairing_keys() -> crate::pairing_keys::PairingKeys {
        crate::pairing_keys::PairingKeys::new()
    }
    #[register_processor(poll)]
    async fn paw() -> crate::paw3222::PawSensors<'static> {
        use embassy_nrf::gpio::{Flex, Input, Level, Output, OutputDrive, Pull};
        // rev1.1: P1.10 enables the VSENSE divider; let it settle before the
        // battery task's first sample and before the sensors start.
        let battery_enable = Output::new(p.P1_10, Level::High, OutputDrive::Standard);
        embassy_time::Timer::after_millis(350).await;
        let primary = crate::paw3222::Paw3222::new(
            0,
            crate::paw3222::GpioWire {
                sck: Output::new(p.P0_05, Level::High, OutputDrive::Standard),
                sdio: Flex::new(p.P0_08),
            },
            Input::new(p.P0_07, Pull::Up),
            Output::new(p.P0_26, Level::Low, OutputDrive::Standard),
            Some(battery_enable),
            None,
        );
        let secondary = Some(crate::paw3222::Paw3222::new(
            1,
            crate::paw3222::GpioWire {
                sck: Output::new(p.P1_08, Level::High, OutputDrive::Standard),
                sdio: Flex::new(p.P0_04),
            },
            Input::new(p.P0_06, Pull::Up),
            Output::new(p.P1_09, Level::Low, OutputDrive::Standard),
            None,
            None,
        ));
        crate::paw3222::PawSensors::new(primary, secondary)
    }
}
