//! Explicit USB-only pairing command for the experimental dongle.
//!
//! 0x07 + "CoreXPair1" requests the existing bounded split pairing window.
//! 0x08 + "CoreXPair1" returns the current window/child status, without changing it.
//! 0x09 + "CoreXPair1" opens the window while keeping existing registered peers.
//! 0x0A + "CoreXPair1" clears only peripheral 0 (left), keeps the others, and
//! opens the window.
//! Status bytes 20.. carry each slot's scheduler state (0 = unknown, 1 NoAddr,
//! 2 Disconnected, 3 Connected, 4 Candidate, 5 Clearing); byte 19 is 1 + the
//! central's sleep flag (0 = not reported).
//! Bytes 24.. and 26..: each peripheral's battery level (0..100, 0xFE = level
//! unknown, 0xFF = unavailable) and charge state (1 charging, 2 discharging,
//! 3 unknown, 0xFF unavailable). Byte 28 = 1 when these are reported.
//! Byte 29 = 1 when the central follows the right (left only while right is
//! connected; no host BLE advertising).
//! 0x0B + "CoreXPair1" returns the central's BLE address in bytes 12..18
//! (little endian, as stored by the left); byte 11 = 1 when known.
//! Standard Vial requests are processed by the original service.
const SIGNATURE: &[u8; 10] = b"CoreXPair1";

pub(crate) fn handle(request: &[u8; 32]) -> Option<[u8; 32]> {
    if &request[1..11] != SIGNATURE || request[11..].iter().any(|&b| b != 0) {
        return None;
    }
    let mut reply = *request;
    match request[0] {
        0x07 => {
            crate::split::ble::request_pairing();
            reply[11] = 1;
        }
        0x08 => {
            reply[11] = 1;
            reply[12] = crate::split::ble::pairing_window_open() as u8;
            reply[13] = crate::split::ble::pairing_state().map_or(0, |state| state as u8);
            for id in 0..crate::SPLIT_PERIPHERALS_NUM.min(5) {
                reply[14 + id] = crate::split::driver::peripheral_is_connected(id) as u8;
            }
            reply[19] = 1 + crate::state::current_sleep_state() as u8;
            reply[28] = 1;
            reply[29] = cfg!(feature = "corex_dongle_central") as u8;
            for id in 0..crate::SPLIT_PERIPHERALS_NUM.min(2) {
                use rmk_types::battery::{BatteryStatus, ChargeState};
                let (level, charge) = match crate::split::driver::current_peripheral_battery_status(id) {
                    Some(BatteryStatus::Available { charge_state, level }) => (
                        level.unwrap_or(0xFE),
                        match charge_state {
                            ChargeState::Charging => 1,
                            ChargeState::Discharging => 2,
                            ChargeState::Unknown => 3,
                        },
                    ),
                    _ => (0xFF, 0xFF),
                };
                reply[24 + id] = level;
                reply[26 + id] = charge;
            }
            for id in 0..crate::SPLIT_PERIPHERALS_NUM.min(4) {
                reply[20 + id] = crate::split::ble::central::diag::SLOT_KIND[id]
                    .load(core::sync::atomic::Ordering::Acquire);
            }
        }
        0x09 => {
            crate::split::ble::request_add_pairing();
            reply[11] = 1;
        }
        0x0A => {
            crate::split::ble::request_add_pairing_clearing(1);
            reply[11] = 1;
        }
        #[cfg(feature = "corex_dongle_central")]
        0x0B => {
            if let Some(address) = crate::ble::LOCAL_ADDRESS.lock(|address| address.get()) {
                reply[11] = 1;
                reply[12..18].copy_from_slice(&address);
            }
        }
        _ => return None,
    }
    Some(reply)
}
