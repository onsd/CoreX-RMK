//! Moves the right half between the dongle and the PCs (see switch_logic.rs).
#[path = "switch_logic.rs"]
mod logic;

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use rmk::channel::blocking_mutex::Mutex;
use embassy_time::{Duration, Instant, Timer};
use logic::{Act, Chords, DongleWatch, HostWatch, Link, Target};
pub use logic::Boot;
use rmk::ble::host_switch;
use rmk::split::ble::pairing_window_open;

static CHORDS: Mutex<rmk::RawMutex, RefCell<Chords>> = Mutex::new(RefCell::new(Chords::new()));
static KEYS: AtomicU32 = AtomicU32::new(0);
static DONGLE_LINK: AtomicBool = AtomicBool::new(false);

/// GPREGRET2 survives a software reset and is not used by the Adafruit
/// bootloader (which owns GPREGRET). Power-on clears it.
const GPREGRET2: *mut u32 = 0x4000_0520 as *mut u32;
const TICK: Duration = Duration::from_millis(250);

/// Read and clear the note left by the previous boot, so that the RESET
/// button or a crash starts over from the dongle.
pub fn take_boot() -> Boot {
    // SAFETY: POWER register, accessed once before any task runs.
    unsafe {
        let note = core::ptr::read_volatile(GPREGRET2) as u8;
        core::ptr::write_volatile(GPREGRET2, 0);
        Boot::decode(note)
    }
}

fn reboot(boot: Boot) -> ! {
    // SAFETY: POWER register; the reset follows at once.
    unsafe { core::ptr::write_volatile(GPREGRET2, u32::from(boot.encode())) };
    cortex_m::peripheral::SCB::sys_reset()
}

/// Every key event of this half (and, in direct mode, of the left).
pub fn on_key(row: u8, col: u8, pressed: bool) {
    KEYS.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now().as_millis();
    CHORDS.lock(|c| c.borrow_mut().key(row, col, pressed, now));
}

/// Dongle mode: the link to the dongle came up or went down.
pub fn on_dongle_link(connected: bool) {
    DONGLE_LINK.store(connected, Ordering::Relaxed);
}

fn chord(now: u64) -> Option<Target> {
    CHORDS.lock(|c| c.borrow_mut().poll(now))
}

pub async fn run_dongle(round: u8) -> ! {
    let mut watch = DongleWatch::new(round, Instant::now().as_millis());
    loop {
        Timer::after(TICK).await;
        let now = Instant::now().as_millis();
        match chord(now) {
            Some(Target::Host(profile)) => reboot(Boot::Manual { profile }),
            Some(Target::Dongle) => reboot(Boot::Dongle { round: 0 }),
            None => {}
        }
        if let Some(boot) = watch.tick(now, DONGLE_LINK.load(Ordering::Relaxed), pairing_window_open()) {
            reboot(boot);
        }
    }
}

pub async fn run_direct(boot: Boot) -> ! {
    let mut watch = HostWatch::new(boot, Instant::now().as_millis());
    let mut keys = KEYS.load(Ordering::Relaxed);
    loop {
        Timer::after(TICK).await;
        // Stored registrations are not known until rmk has loaded them.
        let Some(l) = host_switch::link() else { continue };
        let now = Instant::now().as_millis();
        match chord(now) {
            Some(Target::Dongle) => reboot(Boot::Dongle { round: 0 }),
            Some(Target::Host(profile)) => watch.choose(profile, now),
            None => {}
        }
        let count = KEYS.load(Ordering::Relaxed);
        let key = core::mem::replace(&mut keys, count) != count;
        let link = Link { usb: l.usb, ble: l.ble, profile: l.profile, bonded: l.bonded };
        match watch.tick(now, link, pairing_window_open(), key) {
            Act::None => {}
            Act::Switch(profile) => {
                log::error!("SWITCH to BLE{}", profile + 1);
                host_switch::select(profile);
            }
            Act::Reboot(boot) => reboot(boot),
        }
    }
}
