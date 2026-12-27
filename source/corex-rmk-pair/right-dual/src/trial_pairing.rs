//! Right PoC diagnostics: registration chord, link state and battery level.
use rmk::event::{
    BatteryStatusEvent, CentralConnectedEvent, EventSubscriber, KeyboardEvent, KeyboardEventPos,
    SplitPairingEvent,
};
use rmk::macros::processor;
use rmk::processor::{PollingProcessor, Processor};

#[processor(subscribe = [CentralConnectedEvent, SplitPairingEvent, KeyboardEvent, BatteryStatusEvent])]
pub struct TrialPairing {}

impl TrialPairing {
    async fn on_keyboard_event(&mut self, event: KeyboardEvent) {
        if let KeyboardEventPos::Key(pos) = event.pos {
            if pos.row == 0 && matches!(pos.col, 0 | 5) {
                log::info!("Right registration switch {}: {}", pos.col, event.pressed);
            }
        }
    }

    async fn on_central_connected_event(&mut self, event: CentralConnectedEvent) {
        crate::switcher::on_dongle_link(event.connected);
        log::info!("Right child ready: {}", event.connected);
    }

    async fn on_split_pairing_event(&mut self, event: SplitPairingEvent) {
        log::info!("Right pairing window: {}, state: {}", event.open, event.state as u8);
    }

    async fn on_battery_status_event(&mut self, event: BatteryStatusEvent) {
        log::info!("Right battery: {:?}", event.0);
    }
}

impl PollingProcessor for TrialPairing {
    fn interval(&self) -> embassy_time::Duration {
        embassy_time::Duration::MAX
    }

    async fn update(&mut self) {}

    async fn polling_loop(&mut self) -> ! {
        let mut events = Self::subscriber();
        loop {
            self.process(events.next_event().await).await;
        }
    }
}
