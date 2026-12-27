//! Dual-mode right half (rev1.1, Minew): dongle peripheral or direct central.
//!
//! Hand-written from the `#[rmk_peripheral(id = 1)]` and `#[rmk_central]`
//! expansions (docs/dual-mode-b-design.md). Both modes share the chip setup,
//! the matrix, the PAW3222 pair and the battery ADC; `switcher` picks the
//! rest at boot. The rmk feature set and keyboard-raytac.toml are the ones of
//! the peripheral PoC, so its storage (and the XIAO registration) survives.
#![no_std]
#![no_main]

#[path = "gesture_config_raytac.rs"]
mod gesture_config;
mod crashlog;
mod generated;
mod mode;
mod pairing_keys;
mod paw3222;
mod paw3222_schedule;
mod paw_wire;
mod pointing_mode;
mod switcher;
mod trial_pairing;
mod tuning;
mod tuning_values;

use embassy_nrf::bind_interrupts;
use embassy_nrf::gpio::{Flex, Input, Level, Output, OutputDrive, Pull};
use generated::*;
use rmk::core_traits::Runnable;
use rmk::embassy_futures::join::{join3, join5};
use rmk::processor::PollingProcessor;
use static_cell::StaticCell;

include!(concat!(env!("OUT_DIR"), "/config_generated.rs"));

// defmt output is disabled ([dependency] defmt_log = false); logs go to USB.
#[allow(dead_code)]
struct Logger;
#[inline(never)]
#[unsafe(no_mangle)]
unsafe fn _defmt_acquire() {}
#[inline(never)]
#[unsafe(no_mangle)]
unsafe fn _defmt_flush() {}
#[inline(never)]
#[unsafe(no_mangle)]
unsafe fn _defmt_release() {}
#[inline(never)]
#[unsafe(no_mangle)]
unsafe fn _defmt_write(_bytes: &[u8]) {}
unsafe impl defmt::Logger for Logger {
    fn acquire() {}
    unsafe fn flush() {}
    unsafe fn release() {}
    unsafe fn write(_bytes: &[u8]) {}
}

bind_interrupts!(struct Irqs {
    CLOCK_POWER => nrf_sdc::mpsl::ClockInterruptHandler, embassy_nrf::usb::vbus_detect::InterruptHandler;
    USBD => embassy_nrf::usb::InterruptHandler<embassy_nrf::peripherals::USBD>;
    RNG => embassy_nrf::rng::InterruptHandler<embassy_nrf::peripherals::RNG>;
    EGU0_SWI0 => nrf_sdc::mpsl::LowPrioInterruptHandler;
    RADIO => nrf_sdc::mpsl::HighPrioInterruptHandler;
    TIMER0 => nrf_sdc::mpsl::HighPrioInterruptHandler;
    RTC0 => nrf_sdc::mpsl::HighPrioInterruptHandler;
});

bind_interrupts!(struct SaadcIrqs {
    SAADC => embassy_nrf::saadc::InterruptHandler;
});

type UsbDriver = embassy_nrf::usb::Driver<'static, embassy_nrf::usb::vbus_detect::HardwareVbusDetect>;

/// Peripheral mode: USB (log and power) starts before the rest of the boot,
/// so a hang later in the boot is still visible over the USB log.
#[embassy_executor::task]
async fn peripheral_usb_task(driver: UsbDriver) {
    rmk::usb::run_peripheral_usb(driver, PERIPHERAL_DEVICE_CONFIG).await;
}

#[embassy_executor::task]
async fn report_task() {
    crashlog::report().await;
}

#[embassy_executor::task]
async fn mpsl_task(mpsl: &'static nrf_sdc::mpsl::MultiprotocolServiceLayer<'static>) -> ! {
    mpsl.run().await
}

/// Peripheral mode storage: the PoC's region, holding the saved XIAO address.
const PERIPHERAL_STORAGE: rmk::config::StorageConfig = rmk::config::StorageConfig {
    num_sectors: 4,
    start_addr: 0xAC000,
    clear_storage: false,
    clear_layout: false,
};

/// Central mode storage: 0xD0000..0xE0000. CURRENT.UF2 showed 0xB0B00..0xEA000
/// erased and the bootloader above 0xEA000; the official settings at
/// 0xB0000..0xD0000 are never touched.
const CENTRAL_STORAGE: rmk::config::StorageConfig = rmk::config::StorageConfig {
    num_sectors: 16,
    start_addr: 0xD0000,
    clear_storage: false,
    clear_layout: false,
};

/// The XIAO dongle's BLE address (DD:89:82:5A:95:78, little endian). The left
/// saves this as its central, so the direct mode reuses it.
const SHARED_CENTRAL_ADDRESS: [u8; 6] = [0x78, 0x95, 0x5A, 0x82, 0x89, 0xDD];

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    use embassy_nrf::interrupt::InterruptExt;

    let mut config = embassy_nrf::config::Config::default();
    config.dcdc.reg0_voltage = Some(embassy_nrf::config::Reg0Voltage::_3V3);
    config.dcdc.reg0 = false;
    config.dcdc.reg1 = false;
    let p = embassy_nrf::init(config);

    crashlog::arm_boot_watchdog();
    let boot = switcher::take_boot();
    let mode = match boot {
        switcher::Boot::Dongle { .. } => mode::Mode::Peripheral,
        _ => mode::Mode::Central,
    };
    crashlog::step(1);

    let mpsl_p = nrf_sdc::mpsl::Peripherals::new(p.RTC0, p.TIMER0, p.TEMP, p.PPI_CH19, p.PPI_CH30, p.PPI_CH31);
    let lfclk_cfg = nrf_sdc::mpsl::raw::mpsl_clock_lfclk_cfg_t {
        source: nrf_sdc::mpsl::raw::MPSL_CLOCK_LF_SRC_RC as u8,
        rc_ctiv: nrf_sdc::mpsl::raw::MPSL_RECOMMENDED_RC_CTIV as u8,
        rc_temp_ctiv: nrf_sdc::mpsl::raw::MPSL_RECOMMENDED_RC_TEMP_CTIV as u8,
        accuracy_ppm: 500,
        skip_wait_lfclk_started: nrf_sdc::mpsl::raw::MPSL_DEFAULT_SKIP_WAIT_LFCLK_STARTED != 0,
    };
    static MPSL: StaticCell<nrf_sdc::mpsl::MultiprotocolServiceLayer> = StaticCell::new();
    static SESSION_MEM: StaticCell<nrf_sdc::mpsl::SessionMem<1>> = StaticCell::new();
    let mpsl = MPSL.init(
        nrf_sdc::mpsl::MultiprotocolServiceLayer::with_timeslots(
            mpsl_p,
            Irqs,
            lfclk_cfg,
            SESSION_MEM.init(nrf_sdc::mpsl::SessionMem::new()),
        )
        .unwrap(),
    );
    spawner.spawn(mpsl_task(&*mpsl).unwrap());
    crashlog::step(2);
    let sdc_p = nrf_sdc::Peripherals::new(
        p.PPI_CH17, p.PPI_CH18, p.PPI_CH20, p.PPI_CH21, p.PPI_CH22, p.PPI_CH23, p.PPI_CH24, p.PPI_CH25, p.PPI_CH26,
        p.PPI_CH27, p.PPI_CH28, p.PPI_CH29,
    );
    let mut rng = embassy_nrf::rng::Rng::new(p.RNG, Irqs);
    let mut sdc_mem = nrf_sdc::Mem::<SDC_MEM>::new();
    let ble_controller = build_sdc(sdc_p, &mut rng, &*mpsl, &mut sdc_mem).unwrap();
    crashlog::step(3);
    let own_address: [u8; 6] = {
        let ficr = embassy_nrf::pac::FICR;
        let high = u64::from(ficr.deviceid(1).read());
        let addr = high << 32 | u64::from(ficr.deviceid(0).read());
        let addr = addr | 0x0000_c000_0000_0000;
        addr.to_le_bytes()[..6].try_into().unwrap()
    };
    let flash = nrf_mpsl::Flash::take(mpsl, p.NVMC);
    let driver: UsbDriver = embassy_nrf::usb::Driver::new(
        p.USBD,
        Irqs,
        embassy_nrf::usb::vbus_detect::HardwareVbusDetect::new(Irqs),
    );
    let mut driver = Some(driver);
    if mode == mode::Mode::Peripheral {
        spawner.spawn(peripheral_usb_task(driver.take().unwrap()).unwrap());
    }
    spawner.spawn(report_task().unwrap());
    crashlog::step(4);

    // rev1.1: P1.10 enables the VSENSE divider; let it settle before the
    // battery task's first sample and before the sensors start.
    let battery_enable = Output::new(p.P1_10, Level::High, OutputDrive::Standard);
    embassy_time::Timer::after_millis(350).await;
    let primary = paw3222::Paw3222::new(
        0,
        paw3222::GpioWire { sck: Output::new(p.P0_05, Level::High, OutputDrive::Standard), sdio: Flex::new(p.P0_08) },
        Input::new(p.P0_07, Pull::Up),
        Output::new(p.P0_26, Level::Low, OutputDrive::Standard),
        Some(battery_enable),
        None,
    );
    let secondary = Some(paw3222::Paw3222::new(
        1,
        paw3222::GpioWire { sck: Output::new(p.P1_08, Level::High, OutputDrive::Standard), sdio: Flex::new(p.P0_04) },
        Input::new(p.P0_06, Pull::Up),
        Output::new(p.P1_09, Level::Low, OutputDrive::Standard),
        None,
        None,
    ));
    let mut paw = paw3222::PawSensors::new(primary, secondary);
    crashlog::step(5);

    let row_pins = [
        Input::new(p.P0_30, Pull::Down),
        Input::new(p.P0_31, Pull::Down),
        Input::new(p.P0_29, Pull::Down),
        Input::new(p.P1_15, Pull::Down),
    ];
    let col_pins = [
        Output::new(p.P1_11, Level::Low, OutputDrive::Standard),
        Output::new(p.P1_13, Level::Low, OutputDrive::Standard),
        Output::new(p.P1_14, Level::Low, OutputDrive::Standard),
        Output::new(p.P0_27, Level::Low, OutputDrive::Standard),
        Output::new(p.P0_28, Level::Low, OutputDrive::Standard),
        Output::new(p.P1_12, Level::Low, OutputDrive::Standard),
        Output::new(p.P1_00, Level::Low, OutputDrive::Standard),
    ];
    let debouncer = rmk::debounce::default_debouncer::DefaultDebouncer::new();

    let mut adc_device = {
        use embassy_nrf::saadc::{self, Input as _};
        embassy_nrf::interrupt::SAADC.set_priority(embassy_nrf::interrupt::Priority::P3);
        let adc = saadc::Saadc::new(
            p.SAADC,
            SaadcIrqs,
            saadc::Config::default(),
            [saadc::ChannelConfig::single_ended(p.P0_03.degrade_saadc())],
        );
        adc.calibrate().await;
        rmk::input_device::adc::NrfAdc::new(
            adc,
            [rmk::input_device::adc::AnalogEventType::Battery],
            [0u8],
            embassy_time::Duration::from_millis(30000),
            None,
        )
    };
    let mut battery_processor = rmk::input_device::battery::BatteryProcessor::new(2000, 3000);
    let mut pairing_keys = pairing_keys::PairingKeys::new();
    crashlog::step(6);

    #[cfg(feature = "peripheral-only")]
    let mode = mode::Mode::Peripheral;
    match mode {
        mode::Mode::Peripheral => {
            log::info!("Dual right: peripheral mode (dongle)");
            let mut storage = rmk::storage::new_storage_without_keymap(flash, PERIPHERAL_STORAGE).await;
            crashlog::step(7);
            let mut trial_pairing = trial_pairing::TrialPairing {};
            let mut matrix = rmk::matrix::Matrix::<_, _, _, 4, 7, true>::new(row_pins, col_pins, debouncer);
            let round = match boot {
                switcher::Boot::Dongle { round } => round,
                _ => 0,
            };
            crashlog::step(8);
            join5(
                switcher::run_dongle(round),
                join3(adc_device.run(), matrix.run(), storage.run()),
                battery_processor.run(),
                rmk::split::peripheral::run_rmk_split_peripheral(1, ble_controller, own_address, 4, 7),
                join3(trial_pairing.polling_loop(), pairing_keys.polling_loop(), paw.polling_loop()),
            )
            .await;
        }
        #[cfg(feature = "peripheral-only")]
        mode::Mode::Central => unreachable!(),
        #[cfg(not(feature = "peripheral-only"))]
        mode::Mode::Central => {
            log::info!("Dual right: central mode (direct)");
            // Only the left (slot 0) exists; slot 1 is the right's own place
            // in the shared layout and must not hold up a registration.
            rmk::split::ble::set_expected_peripherals(0b01);
            let mut behavior_config = behavior_config();
            let rmk_config = rmk::config::RmkConfig {
                device_config: CENTRAL_DEVICE_CONFIG,
                vial_config: VIAL_CONFIG,
                storage_config: CENTRAL_STORAGE,
                ble_battery_config: rmk::config::BleBatteryConfig::new(
                    None::<Input<'_>>,
                    false,
                    None::<Output<'_>>,
                    false,
                ),
                ..Default::default()
            };
            let per_key_config = rmk::config::PositionalConfig::default();
            let mut keymap_data = rmk::KeymapData::new_with_encoder(get_default_keymap(), get_default_encoder_map());
            let (keymap, mut storage) = rmk::initialize_keymap_and_storage(
                &mut keymap_data,
                flash,
                &rmk_config.storage_config,
                &mut behavior_config,
                &per_key_config,
            )
            .await;
            let mut pointing_mode = pointing_mode::PointingModeController::<2>::new(&keymap);
            let mut keyboard = rmk::keyboard::Keyboard::new(&keymap);
            // Rows 0..3: the right's place in the shared 8x7 layout.
            let mut matrix = rmk::matrix::Matrix::<_, _, _, 4, 7, true, 0, 0>::new(row_pins, col_pins, debouncer);
            let host_service = rmk::host::HostService::new(&keymap, &rmk_config);
            let mut wpm_processor = rmk::processor::builtin::wpm::WpmProcessor::new();
            let mut usb_transport =
                rmk::usb::UsbTransport::new(driver.take().unwrap(), rmk_config.device_config).with_host_service(&host_service);
            // Slot 0 is the left (rows 4..7). Slot 1 is the right's own place in
            // the shared split layout; it stays unregistered in this mode.
            let mut ble_transport = rmk::ble::BleTransport::new(
                ble_controller,
                SHARED_CENTRAL_ADDRESS,
                rmk_config,
                [
                    rmk::split::PeripheralMatrixConfig { rows: 4, cols: 7, row_offset: 4, col_offset: 0 },
                    rmk::split::PeripheralMatrixConfig { rows: 4, cols: 7, row_offset: 0, col_offset: 0 },
                ],
            )
            .with_host_service(&host_service);
            let mut auto_mouse_layer = rmk::AutoMouseLayerRunner::new(&keymap);
            let _ = own_address;
            crashlog::step(8);
            join5(
                join5(adc_device.run(), matrix.run(), storage.run(), auto_mouse_layer.run(), keyboard.run()),
                battery_processor.run(),
                join3(pairing_keys.polling_loop(), paw.polling_loop(), pointing_mode.polling_loop()),
                join3(usb_transport.run(), ble_transport.run(), switcher::run_direct(boot)),
                wpm_processor.run(),
            )
            .await;
        }
    }
}

fn behavior_config() -> rmk::config::BehaviorConfig {
    rmk::config::BehaviorConfig {
        morse: rmk::config::MorsesConfig {
            enable_flow_tap: false,
            prior_idle_time: embassy_time::Duration::from_millis(120),
            default_profile: rmk::types::morse::MorseProfile::new(
                None,
                Some(rmk::types::morse::MorseMode::PermissiveHold),
                Some(200),
                Some(250),
            )
            .with_enable_flow_tap(Some(false))
            .with_quick_tap_timeout_ms(None),
            ..Default::default()
        },
        auto_mouse_layer: rmk::heapless::Vec::from_iter([rmk::config::AutoMouseLayerConfig {
            device_id: None,
            target_layer: 2,
            timeout: embassy_time::Duration::from_millis(700),
            threshold: 1,
            deactivate_on_key: true,
            extra_mouse_keys: &[],
            reset_timeout_on_key: true,
        }]),
        ..Default::default()
    }
}

const VIAL_CONFIG: rmk::config::VialConfig = rmk::config::VialConfig {
    vial_keyboard_id: &VIAL_KEYBOARD_ID,
    vial_keyboard_def: &VIAL_KEYBOARD_DEF,
    unlock_keys: &[(0, 5), (0, 0)],
    insecure: false,
};

const PERIPHERAL_DEVICE_CONFIG: rmk::config::DeviceConfig = rmk::config::DeviceConfig {
    vid: 0x4c4b,
    pid: 0x4643,
    manufacturer: "CoreX",
    product_name: "CoreX Right Peripheral PoC",
    serial_number: rmk::config::RMK_BUILD_INFO,
};

const CENTRAL_DEVICE_CONFIG: rmk::config::DeviceConfig = rmk::config::DeviceConfig {
    vid: 0x4c4b,
    pid: 0x4643,
    manufacturer: "CoreX",
    product_name: "CoreX Direct", // BLE device name: at most 16 bytes
    serial_number: rmk::config::RMK_BUILD_INFO,
};
