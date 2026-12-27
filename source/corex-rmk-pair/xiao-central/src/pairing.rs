use embassy_nrf::gpio::{Input, Output};
use embassy_time::{Duration, Instant};
use rmk::event::SplitPairingEvent;
use rmk::macros::processor;
use rmk::processor::PollingProcessor;

#[processor(subscribe = [SplitPairingEvent])]
pub struct PairingButton {
    button: Input<'static>,
    led: Output<'static>,
    pressed_at: Option<Instant>,
    triggered: bool,
}

impl PairingButton {
    pub fn new(button: Input<'static>, led: Output<'static>) -> Self {
        Self { button, led, pressed_at: None, triggered: false }
    }

    async fn on_split_pairing_event(&mut self, event: SplitPairingEvent) {
        // XIAO's user LED is active low.
        if event.open {
            self.led.set_low();
        } else {
            self.led.set_high();
        }
    }
}

impl PollingProcessor for PairingButton {
    fn interval(&self) -> Duration {
        Duration::from_millis(50)
    }

    async fn update(&mut self) {
        if self.button.is_high() {
            self.pressed_at = None;
            self.triggered = false;
            return;
        }
        let pressed_at = self.pressed_at.get_or_insert_with(Instant::now);
        if !self.triggered && pressed_at.elapsed() >= Duration::from_secs(3) {
            self.triggered = true;
            rmk::split::ble::request_pairing();
        }
    }
}
