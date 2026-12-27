//! PC link state and profile selection for the board crate (CoreX dual mode).
use core::sync::atomic::{AtomicU8, Ordering};

use rmk_types::ble::BleState;
use rmk_types::connection::UsbState;

use super::profile::BleProfileAction;

/// Bit n = profile n has a bond; bit 7 = the stored bonds have been loaded.
static BONDED: AtomicU8 = AtomicU8::new(0);
const LOADED: u8 = 0x80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostLink {
    pub usb: bool,
    pub ble: bool,
    pub profile: u8,
    pub bonded: u8,
}

pub(crate) fn set_bonded(mask: u8) {
    BONDED.store(mask | LOADED, Ordering::Release);
}

/// `None` until the stored bonds and active profile are loaded.
pub fn link() -> Option<HostLink> {
    let bonded = BONDED.load(Ordering::Acquire);
    if bonded & LOADED == 0 {
        return None;
    }
    let status = crate::state::current_connection_status();
    Some(HostLink {
        usb: matches!(status.usb, UsbState::Configured | UsbState::Suspended),
        ble: status.ble.state == BleState::Connected,
        profile: status.ble.profile,
        bonded: bonded & !LOADED,
    })
}

/// Ask for a profile; does nothing if a request is already queued.
pub fn select(profile: u8) {
    let _ = crate::channel::BLE_PROFILE_CHANNEL.try_send(BleProfileAction::Switch(profile));
}
