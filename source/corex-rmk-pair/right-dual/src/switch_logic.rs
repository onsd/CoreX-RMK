//! Where the right half connects: decisions only, no hardware (host-testable).
//!
//! Automatic order: dongle, then BLE1, then BLE2. The dongle needs the right to
//! be a split peripheral and BLE needs it to be a split central, so moving
//! between them is a reboot; `Boot` is the note passed across it.

/// Time for the dongle to answer after a boot. It normally takes about 1 s.
pub const DONGLE_TRY_MS: u64 = 5_000;
/// A dongle link that drops gets this long to come back.
pub const DONGLE_LOST_MS: u64 = 10_000;
/// Time for each bonded PC to answer.
pub const HOST_TRY_MS: u64 = 8_000;
/// A PC link (or USB cable) that drops gets this long to come back.
pub const HOST_LOST_MS: u64 = 15_000;
/// A PC chosen by hand is waited for this long (rmk's advertising timeout).
pub const MANUAL_MS: u64 = 300_000;
/// Full rounds before waiting for a key press.
pub const ROUNDS: u8 = 3;
/// How long a switch chord is held.
pub const CHORD_MS: u64 = 1_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boot {
    /// Look for the dongle first; `round` counts full rounds so far.
    Dongle { round: u8 },
    /// The dongle did not answer: try the bonded PCs in order.
    Hosts { round: u8 },
    /// A PC profile chosen by hand.
    Manual { profile: u8 },
}

impl Boot {
    /// One byte for a register that survives a reset. High nibble = marker.
    pub fn encode(self) -> u8 {
        let (kind, arg) = match self {
            Boot::Dongle { round } => (0, round),
            Boot::Hosts { round } => (1, round),
            Boot::Manual { profile } => (2, profile),
        };
        0xA0 | kind << 2 | (arg & 3)
    }
    /// Anything unknown (power-on, RESET button) starts from the dongle.
    pub fn decode(byte: u8) -> Self {
        let arg = byte & 3;
        match byte >> 2 {
            0b1010_01 => Boot::Hosts { round: arg },
            0b1010_10 => Boot::Manual { profile: arg.min(1) },
            0b1010_00 => Boot::Dongle { round: arg },
            _ => Boot::Dongle { round: 0 },
        }
    }
}

/// Dongle mode: leave when the dongle does not answer.
pub struct DongleWatch {
    round: u8,
    since: u64,
    limit: u64,
}

impl DongleWatch {
    pub fn new(round: u8, now: u64) -> Self {
        Self { round, since: now, limit: DONGLE_TRY_MS }
    }
    pub fn tick(&mut self, now: u64, connected: bool, registering: bool) -> Option<Boot> {
        if connected {
            self.round = 0;
            self.limit = DONGLE_LOST_MS;
        }
        if connected || registering {
            self.since = now;
            return None;
        }
        (now - self.since >= self.limit).then_some(Boot::Hosts { round: self.round })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// A USB host is present; it takes the output, so nothing is searched for.
    pub usb: bool,
    pub ble: bool,
    pub profile: u8,
    /// Bit n: profile n has a registered PC.
    pub bonded: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    None,
    Switch(u8),
    Reboot(Boot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    Trying(u8),
    /// Connected, on this profile.
    Settled(u8),
    Lost,
    Manual(u8),
    GaveUp,
}

/// Direct mode: walk the PC profiles, then go back to the dongle.
pub struct HostWatch {
    state: State,
    round: u8,
    since: u64,
}

impl HostWatch {
    pub fn new(boot: Boot, now: u64) -> Self {
        let (state, round) = match boot {
            Boot::Manual { profile } => (State::Manual(profile), 0),
            Boot::Hosts { round } | Boot::Dongle { round } => (State::Start, round),
        };
        Self { state, round, since: now }
    }

    /// The user picked a profile while already in direct mode.
    pub fn choose(&mut self, profile: u8, now: u64) {
        self.enter(State::Manual(profile), now);
    }

    fn enter(&mut self, state: State, now: u64) {
        self.state = state;
        self.since = now;
    }

    fn next_bonded(bonded: u8, from: u8) -> Option<u8> {
        (from..2).find(|p| bonded & (1 << p) != 0)
    }

    /// `registering`: a left/right registration is open. `key`: a key moved.
    pub fn tick(&mut self, now: u64, link: Link, registering: bool, key: bool) -> Act {
        if registering {
            self.since = now;
            return Act::None;
        }
        let up = link.usb || link.ble;
        let waited = now - self.since;
        match self.state {
            State::Manual(p) => {
                if link.profile != p {
                    return Act::Switch(p);
                }
                if up {
                    self.since = now;
                } else if waited >= MANUAL_MS {
                    self.enter(State::GaveUp, now);
                }
            }
            _ if up => {
                self.round = 0;
                self.enter(State::Settled(link.profile), now);
            }
            State::Start => match Self::next_bonded(link.bonded, 0) {
                Some(p) => self.enter(State::Trying(p), now),
                // No PC registered yet: stay open for the first one.
                None => self.enter(State::Manual(0), now),
            },
            State::Trying(p) if waited >= HOST_TRY_MS => {
                if let Some(next) = Self::next_bonded(link.bonded, p + 1) {
                    self.enter(State::Trying(next), now);
                } else if self.round + 1 < ROUNDS {
                    return Act::Reboot(Boot::Dongle { round: self.round + 1 });
                } else {
                    self.enter(State::GaveUp, now);
                }
            }
            State::Trying(p) if link.profile != p => return Act::Switch(p),
            State::Trying(_) => {}
            // A keymap profile key was used: treat it as a manual choice.
            State::Settled(p) if link.profile != p => self.enter(State::Manual(link.profile), now),
            State::Settled(_) => self.enter(State::Lost, now),
            State::Lost if waited >= HOST_LOST_MS => return Act::Reboot(Boot::Dongle { round: 0 }),
            State::Lost => {}
            State::GaveUp if key => return Act::Reboot(Boot::Dongle { round: 0 }),
            State::GaveUp => {}
        }
        Act::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Dongle,
    Host(u8),
}

/// Right-half chords in physical scan coordinates: the outer thumb key plus
/// Left / Down / Right. They work in both modes, whatever the keymap says.
const THUMB: (u8, u8) = (3, 4);
const KEYS: [((u8, u8), Target); 3] =
    [((3, 2), Target::Dongle), ((3, 1), Target::Host(0)), ((3, 0), Target::Host(1))];

pub struct Chords {
    held: u64,
    since: u64,
    done: bool,
}

const fn bit(key: (u8, u8)) -> u64 {
    1 << (key.0 * 7 + key.1)
}

impl Chords {
    pub const fn new() -> Self {
        Self { held: 0, since: 0, done: false }
    }
    pub fn key(&mut self, row: u8, col: u8, pressed: bool, now: u64) {
        if row >= 8 || col >= 7 {
            return;
        }
        let old = self.held;
        if pressed {
            self.held |= bit((row, col));
        } else {
            self.held &= !bit((row, col));
        }
        if self.held != old {
            self.since = now;
            self.done = false;
        }
    }
    /// Fires once per hold, with exactly the two chord keys down.
    pub fn poll(&mut self, now: u64) -> Option<Target> {
        let target = KEYS.iter().find(|(k, _)| self.held == bit(THUMB) | bit(*k))?.1;
        if self.done || now - self.since < CHORD_MS {
            return None;
        }
        self.done = true;
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: u8 = 0b11;
    fn off(profile: u8, bonded: u8) -> Link {
        Link { profile, bonded, ..Default::default() }
    }

    /// Run a HostWatch with no PC answering; returns the events with times.
    fn silent(boot: Boot, bonded: u8, until: u64) -> Vec<(u64, Act)> {
        let mut w = HostWatch::new(boot, 0);
        let (mut link, mut out) = (off(0, bonded), vec![]);
        for now in (0..until).step_by(250) {
            match w.tick(now, link, false, false) {
                Act::None => {}
                a @ Act::Switch(p) => {
                    link.profile = p;
                    out.push((now, a));
                }
                a => {
                    out.push((now, a));
                    break;
                }
            }
        }
        out
    }

    #[test]
    fn boot_note_round_trips_and_unknown_means_dongle_first() {
        for b in [
            Boot::Dongle { round: 2 }, Boot::Hosts { round: 0 }, Boot::Hosts { round: 2 },
            Boot::Manual { profile: 0 }, Boot::Manual { profile: 1 },
        ] {
            assert_eq!(Boot::decode(b.encode()), b);
        }
        for raw in [0x00, 0xFF, 0x57, 0x4E, 0xA8, 0xAC] {
            let b = Boot::decode(raw);
            assert!(b == Boot::Dongle { round: 0 } || raw == 0xA8, "{raw:#x} {b:?}");
        }
    }

    #[test]
    fn dongle_is_tried_then_hosts() {
        let mut w = DongleWatch::new(1, 0);
        assert_eq!(w.tick(4_900, false, false), None);
        assert_eq!(w.tick(5_000, false, false), Some(Boot::Hosts { round: 1 }));
    }

    #[test]
    fn connected_dongle_stays_and_a_short_drop_is_tolerated() {
        let mut w = DongleWatch::new(2, 0);
        assert_eq!(w.tick(1_000, true, false), None);
        assert_eq!(w.tick(3_600_000, true, false), None);
        assert_eq!(w.tick(3_609_000, false, false), None);
        assert_eq!(w.tick(3_609_500, true, false), None);
        assert_eq!(w.tick(3_619_400, false, false), None);
        assert_eq!(w.tick(3_619_500, false, false), Some(Boot::Hosts { round: 0 }));
    }

    #[test]
    fn registration_pauses_the_dongle_timer() {
        let mut w = DongleWatch::new(0, 0);
        assert_eq!(w.tick(60_000, false, true), None);
        assert_eq!(w.tick(64_000, false, false), None);
        assert!(w.tick(65_000, false, false).is_some());
    }

    #[test]
    fn hosts_are_tried_in_order_then_back_to_the_dongle() {
        let e = silent(Boot::Hosts { round: 0 }, BOTH, 60_000);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(e[0].1, Act::Switch(1));
        assert!((8_000..=8_500).contains(&e[0].0));
        assert_eq!(e[1].1, Act::Reboot(Boot::Dongle { round: 1 }));
        assert!((16_000..=16_500).contains(&e[1].0));
    }

    #[test]
    fn unregistered_profiles_are_skipped() {
        let e = silent(Boot::Hosts { round: 0 }, 0b01, 60_000);
        assert_eq!(e.last().unwrap().1, Act::Reboot(Boot::Dongle { round: 1 }));
        assert_eq!(e.len(), 1);
        let e = silent(Boot::Hosts { round: 0 }, 0b10, 60_000);
        assert_eq!(e[0].1, Act::Switch(1));
        // Nothing registered: stay on BLE1, open for pairing.
        assert_eq!(silent(Boot::Hosts { round: 0 }, 0, 1_000_000), vec![]);
    }

    #[test]
    fn gives_up_after_the_last_round_until_a_key() {
        let mut w = HostWatch::new(Boot::Hosts { round: ROUNDS - 1 }, 0);
        for now in (0..3_600_000).step_by(250) {
            assert!(!matches!(w.tick(now, off(0, 1), false, false), Act::Reboot(_)));
        }
        assert_eq!(w.tick(3_600_000, off(0, 1), false, true), Act::Reboot(Boot::Dongle { round: 0 }));
    }

    #[test]
    fn a_connected_host_stays_and_restarts_the_search_when_lost() {
        let mut w = HostWatch::new(Boot::Hosts { round: 2 }, 0);
        w.tick(0, off(0, BOTH), false, false);
        let up = Link { ble: true, ..off(0, BOTH) };
        for now in [2_000, 3_600_000] {
            assert_eq!(w.tick(now, up, false, true), Act::None);
        }
        assert_eq!(w.tick(3_600_250, off(0, BOTH), false, false), Act::None);
        assert_eq!(w.tick(3_610_000, up, false, false), Act::None); // came back
        assert_eq!(w.tick(3_610_250, off(0, BOTH), false, false), Act::None);
        assert_eq!(w.tick(3_625_250, off(0, BOTH), false, false), Act::Reboot(Boot::Dongle { round: 0 }));
    }

    #[test]
    fn a_keymap_profile_key_counts_as_a_manual_choice() {
        let mut w = HostWatch::new(Boot::Hosts { round: 0 }, 0);
        w.tick(0, off(0, 1), false, false);
        w.tick(250, Link { ble: true, ..off(0, 1) }, false, false);
        for now in (500..290_000).step_by(250) {
            assert_eq!(w.tick(now, off(1, 1), false, true), Act::None);
        }
    }

    #[test]
    fn a_usb_host_stops_the_search() {
        let mut w = HostWatch::new(Boot::Hosts { round: 0 }, 0);
        for now in (0..600_000).step_by(250) {
            assert_eq!(w.tick(now, Link { usb: true, ..off(0, BOTH) }, false, false), Act::None);
        }
    }

    #[test]
    fn a_manual_choice_is_kept() {
        let mut w = HostWatch::new(Boot::Manual { profile: 1 }, 0);
        assert_eq!(w.tick(0, off(0, 1), false, false), Act::Switch(1));
        for now in (250..299_000).step_by(250) {
            assert_eq!(w.tick(now, off(1, 1), false, true), Act::None);
        }
        let up = Link { ble: true, ..off(1, BOTH) };
        assert_eq!(w.tick(299_000, up, false, false), Act::None);
        assert_eq!(w.tick(400_000, off(1, BOTH), false, false), Act::None);
        // Picking the other one while connected switches at once.
        w.choose(0, 400_100);
        assert_eq!(w.tick(400_250, up, false, false), Act::Switch(0));
    }

    #[test]
    fn registration_pauses_the_host_timers() {
        let mut w = HostWatch::new(Boot::Hosts { round: 0 }, 0);
        w.tick(0, off(0, 1), false, false);
        for now in (250..60_000).step_by(250) {
            assert_eq!(w.tick(now, off(0, 1), true, true), Act::None);
        }
        assert_eq!(w.tick(67_000, off(0, 1), false, false), Act::None);
        assert!(matches!(w.tick(68_000, off(0, 1), false, false), Act::Reboot(_)));
    }

    #[test]
    fn chords_need_exactly_two_keys_for_the_full_time_and_fire_once() {
        for (key, target) in KEYS {
            let mut c = Chords::new();
            c.key(3, 4, true, 0);
            assert_eq!(c.poll(9_000), None);
            c.key(key.0, key.1, true, 10_000);
            assert_eq!(c.poll(11_400), None);
            assert_eq!(c.poll(11_500), Some(target));
            assert_eq!(c.poll(20_000), None);
        }
        let mut c = Chords::new();
        c.key(3, 4, true, 0);
        c.key(3, 1, true, 0);
        c.key(1, 5, true, 1_000);
        assert_eq!(c.poll(9_000), None);
        // The left/right registration chord is not a switch chord.
        let mut c = Chords::new();
        c.key(3, 4, true, 0);
        c.key(1, 5, true, 0);
        assert_eq!(c.poll(9_000), None);
    }
}
