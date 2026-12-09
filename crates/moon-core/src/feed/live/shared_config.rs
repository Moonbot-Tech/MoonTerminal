//! Keeps the live feed's automation hold and diagnostics around the shared-config writer.

use moon_core_settings::{
    CoreConfig, CoreConfigEditEvent, FieldMask, SharedConfig, SharedConfigSequence,
    SharedConfigTransport,
};
use moonproto::MoonClient;

use super::shared_config_diag::SettingsDiagLatch;
use crate::feed::core_label;

mod automation;

/// Per-core feed adapter that holds queued edits while an automation write awaits its echo.
pub(in crate::feed) struct LiveSharedConfig {
    seq: SharedConfigSequence,
    automation: Option<automation::PendingAutomation>,
    diag: SettingsDiagLatch,
}

impl LiveSharedConfig {
    /// Create a writer with no pending work or diagnostic observations.
    pub(in crate::feed) fn new() -> Self {
        Self {
            seq: SharedConfigSequence::new(),
            automation: None,
            diag: SettingsDiagLatch::default(),
        }
    }

    /// End the automation observation and keep ordinary edits queued for the new connection.
    pub(in crate::feed) fn prepare_reconnect(&mut self) {
        self.reset_writer(
            "connection changed before settings confirmation",
            SharedConfigSequence::prepare_reconnect,
        );
    }

    /// Drop work belonging to the previous core instance.
    pub(in crate::feed) fn forget_queue(&mut self) {
        self.reset_writer(
            "core changed before settings confirmation",
            SharedConfigSequence::forget_queue,
        );
    }

    /// Send the cancellation receipt before changing the ordinary writer's queue or barrier.
    fn reset_writer(&mut self, reason: &str, reset: impl FnOnce(&mut SharedConfigSequence)) {
        self.cancel_automation(reason);
        reset(&mut self.seq);
    }

    /// Queue the edited projection with the fields the surface intended to change.
    pub(super) fn enqueue(&mut self, config: CoreConfig, touched: FieldMask) {
        self.seq.enqueue(config, touched);
    }

    /// Queue an absolute marked-market decision for the next full snapshot.
    pub(super) fn enqueue_fav_market(&mut self, market: String, on: bool) {
        self.seq.enqueue_fav_market(market, on);
    }

    /// Let the current writer compare its request with the new full snapshot.
    pub(super) fn observe_update(&mut self) {
        self.seq.observe_update();
        if let Some(pending) = &mut self.automation {
            pending.updated = true;
        }
    }

    /// Report queued edits stalled behind the compact settings channel.
    pub(super) fn note_gated(&mut self, server_id: u64) {
        self.seq.note_gated(&core_label(server_id));
    }

    /// Observe automation first, then let a later feed turn drive ordinary writes.
    pub(super) fn drive(
        &mut self,
        client: &MoonClient,
        server_id: u64,
        events: &mut Vec<CoreConfigEditEvent>,
    ) {
        self.drive_with(client, server_id, events, |writer| {
            writer.drive_automation(client)
        });
    }

    /// Give an automation observation the entire feed turn when an import is pending.
    fn drive_with(
        &mut self,
        transport: &impl SharedConfigTransport,
        server_id: u64,
        events: &mut Vec<CoreConfigEditEvent>,
        observe_automation: impl FnOnce(&mut Self),
    ) {
        if self.automation_pending() {
            observe_automation(self);
            // Re-enter through the compact-idle gate before starting a queued ordinary edit.
            return;
        }
        self.seq.drive(transport, &core_label(server_id), events);
    }

    /// Log shared snapshot text when the retained value changes.
    pub(super) fn note_settings_text(&mut self, server_id: u64, config: &SharedConfig) {
        self.diag.note_settings_text(server_id, config);
    }

    /// Log the retained marked-market list when it changes.
    pub(super) fn note_fav_markets(&mut self, server_id: u64, config: &CoreConfig) {
        self.diag.note_fav_markets(server_id, config);
    }
}
