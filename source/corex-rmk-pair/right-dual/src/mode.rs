//! Boot mode of the dual-mode right half.
//!
//! The mode is not stored in flash: every power-on looks for the dongle first
//! and `switcher` reboots into the other mode when needed.

/// First byte after the application; memory.x ends FLASH here. The page holds
/// only crash records (crashlog.rs). Markers written by right-mode-*.uf2 for
/// the stage-3 firmware are ignored.
pub const MODE_PAGE: usize = 0xAB000;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Split peripheral (id 1) of the XIAO central: the dongle mode.
    Peripheral,
    /// Split central for the left, BLE to two hosts: the direct mode.
    Central,
}
