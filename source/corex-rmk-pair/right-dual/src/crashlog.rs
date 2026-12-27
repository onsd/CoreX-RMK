//! Boot diagnostics for the dual-mode right, which has no debug probe.
//!
//! A panic or HardFault writes a short text record ("CRSH", length, message)
//! to the mode page (0xAB000) and restarts into the UF2 bootloader, so the
//! COREXBOOT drive appears by itself and CURRENT.UF2 carries the record.
//! The record never matches the central-mode marker, so the next boot is a
//! peripheral boot. `step()` records boot progress; `report()` logs it.
use core::fmt::Write;
use core::sync::atomic::{AtomicU8, Ordering};

static STEP: AtomicU8 = AtomicU8::new(0);

pub fn step(n: u8) {
    STEP.store(n, Ordering::Relaxed);
}

struct Cursor {
    buf: [u8; 200],
    len: usize,
}

impl Write for Cursor {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

const NVMC: usize = 0x4001_E000;
const NVMC_READY: *const u32 = (NVMC + 0x400) as *const u32;
const NVMC_CONFIG: *mut u32 = (NVMC + 0x504) as *mut u32;
const NVMC_ERASEPAGE: *mut u32 = (NVMC + 0x508) as *mut u32;
const POWER_GPREGRET: *mut u32 = 0x4000_051C as *mut u32;
/// Adafruit nRF52 bootloader: stay in UF2 mode after the reset.
const DFU_MAGIC_UF2_RESET: u32 = 0x57;

unsafe fn wait_ready() {
    while unsafe { core::ptr::read_volatile(NVMC_READY) } == 0 {}
}

/// Erase the mode page and write the record, then reset into the bootloader.
unsafe fn persist_and_enter_bootloader(c: &Cursor) -> ! {
    cortex_m::interrupt::disable();
    unsafe {
        wait_ready();
        core::ptr::write_volatile(NVMC_CONFIG, 2); // erase enable
        core::ptr::write_volatile(NVMC_ERASEPAGE, crate::mode::MODE_PAGE as u32);
        wait_ready();
        core::ptr::write_volatile(NVMC_CONFIG, 1); // write enable
        let page = crate::mode::MODE_PAGE as *mut u32;
        core::ptr::write_volatile(page, u32::from_le_bytes(*b"CRSH"));
        wait_ready();
        core::ptr::write_volatile(page.add(1), c.len as u32);
        wait_ready();
        for (i, chunk) in c.buf[..c.len].chunks(4).enumerate() {
            let mut word = [0xFFu8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            core::ptr::write_volatile(page.add(2 + i), u32::from_le_bytes(word));
            wait_ready();
        }
        core::ptr::write_volatile(NVMC_CONFIG, 0);
        core::ptr::write_volatile(POWER_GPREGRET, DFU_MAGIC_UF2_RESET);
    }
    cortex_m::peripheral::SCB::sys_reset()
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let mut c = Cursor { buf: [0; 200], len: 0 };
    let _ = write!(c, "panic at step {}: {}", STEP.load(Ordering::Relaxed), info);
    unsafe { persist_and_enter_bootloader(&c) }
}

#[cortex_m_rt::exception]
unsafe fn HardFault(ef: &cortex_m_rt::ExceptionFrame) -> ! {
    let mut c = Cursor { buf: [0; 200], len: 0 };
    let scb = unsafe { &*cortex_m::peripheral::SCB::PTR };
    let _ = write!(
        c,
        "HardFault at step {}: pc={:#010x} lr={:#010x} cfsr={:#010x} hfsr={:#010x} mmfar={:#010x} bfar={:#010x}",
        STEP.load(Ordering::Relaxed),
        ef.pc(),
        ef.lr(),
        scb.cfsr.read(),
        scb.hfsr.read(),
        scb.mmfar.read(),
        scb.bfar.read()
    );
    unsafe { persist_and_enter_bootloader(&c) }
}

/// Log the boot step every 5 s for the first 2 minutes.
/// Once the boot has reached step 8 (all tasks joined), stop the watchdog;
/// a boot stuck short of it, even with a live executor, still trips it.
pub async fn report() {
    for _ in 0..24 {
        embassy_time::Timer::after_secs(5).await;
        if STEP.load(Ordering::Relaxed) >= 8 {
            boot_done();
        }
        log::error!("DUAL alive: step {}", STEP.load(Ordering::Relaxed));
    }
}

// --- boot watchdog -----------------------------------------------------------
// TIMER2 (unused by embassy-nrf's RTC1 time driver and by MPSL) fires once
// after 8 s unless `boot_done()` stops it first. Its handler records the
// boot step and which interrupts are active, then enters the bootloader.
const TIMER2_BASE: usize = 0x4000_A000;

fn reg(offset: usize) -> *mut u32 {
    (TIMER2_BASE + offset) as *mut u32
}

pub fn arm_boot_watchdog() {
    unsafe {
        core::ptr::write_volatile(reg(0x004), 1); // TASKS_STOP
        core::ptr::write_volatile(reg(0x00C), 1); // TASKS_CLEAR
        core::ptr::write_volatile(reg(0x504), 0); // MODE = timer
        core::ptr::write_volatile(reg(0x508), 3); // BITMODE = 32 bit
        core::ptr::write_volatile(reg(0x510), 9); // PRESCALER: 16 MHz / 512
        core::ptr::write_volatile(reg(0x540), 31_250 * 8); // CC[0]: 8 s
        core::ptr::write_volatile(reg(0x144), 0); // EVENTS_COMPARE[0]
        core::ptr::write_volatile(reg(0x304), 1 << 16); // INTENSET COMPARE0
        use embassy_nrf::interrupt::InterruptExt;
        embassy_nrf::interrupt::TIMER2.set_priority(embassy_nrf::interrupt::Priority::P2);
        embassy_nrf::interrupt::TIMER2.enable();
        core::ptr::write_volatile(reg(0x000), 1); // TASKS_START
    }
}

pub fn boot_done() {
    unsafe {
        core::ptr::write_volatile(reg(0x004), 1); // TASKS_STOP
        core::ptr::write_volatile(reg(0x308), 1 << 16); // INTENCLR
    }
    use embassy_nrf::interrupt::InterruptExt;
    embassy_nrf::interrupt::TIMER2.disable();
}

#[unsafe(no_mangle)]
unsafe extern "C" fn TIMER2() {
    let mut c = Cursor { buf: [0; 200], len: 0 };
    let scb = unsafe { &*cortex_m::peripheral::SCB::PTR };
    let nvic = unsafe { &*cortex_m::peripheral::NVIC::PTR };
    let _ = write!(
        c,
        "watchdog at step {}: icsr={:#010x} iabr0={:#010x} iabr1={:#010x} ispr0={:#010x} ispr1={:#010x}",
        STEP.load(Ordering::Relaxed),
        scb.icsr.read(),
        nvic.iabr[0].read(),
        nvic.iabr[1].read(),
        nvic.ispr[0].read(),
        nvic.ispr[1].read()
    );
    unsafe { persist_and_enter_bootloader(&c) }
}
