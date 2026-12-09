//! Golden trace of the shared-config sequencer before its move to a separate crate.

use std::fmt::Write as _;

use moonproto::shared_config::serialize_payload;

use super::{
    FieldMask, MAX_ATTEMPTS, SequenceAction, SharedConfig, SharedConfigSequence, TEST_CORE,
    core_config_from_proto, edit_from,
};

#[path = "pin_fixture.rs"]
mod pin_fixture;

/// Full packets and planner events in the order they were observed.
#[derive(Default)]
struct Trace {
    packets: Vec<Vec<u8>>,
    events: Vec<String>,
}

impl Trace {
    /// Record one plan and acknowledge its send, returning the packet for use as a fake echo.
    fn advance(
        &mut self,
        sequence: &mut SharedConfigSequence,
        base: &SharedConfig,
    ) -> Option<SharedConfig> {
        let mut events = Vec::new();
        let action = sequence.next_action(base, TEST_CORE, &mut events);
        self.events
            .extend(events.iter().map(|event| format!("{event:?}")));
        match action {
            SequenceAction::Send { config, ask } => {
                self.packets
                    .push(serialize_payload(&config).expect("serialize full packet"));
                sequence.observe_send_success(&config, ask);
                Some(*config)
            }
            SequenceAction::Idle => None,
        }
    }

    /// Echo one accepted packet as the new base and verify that it needs no further send.
    fn accept(&mut self, sequence: &mut SharedConfigSequence, base: &mut SharedConfig) {
        *base = self
            .advance(sequence, base)
            .expect("expected a packet before echo");
        sequence.observe_update();
        assert!(
            self.advance(sequence, base).is_none(),
            "matched echo retried"
        );
    }
}

/// Replay accepted edits followed by repeated echoes that keep the old value.
fn replay_edits() -> Trace {
    let mut trace = Trace::default();
    let mut sequence = SharedConfigSequence::new();
    let mut base = SharedConfig::default();
    let auto_start = FieldMask::EMPTY.with_auto_start();

    let mut edit = core_config_from_proto(&base);
    edit.leverage.auto_max_order = !edit.leverage.auto_max_order;
    edit.leverage.auto_lev_up = !edit.leverage.auto_lev_up;
    edit.leverage.lev_control = "x2".into();
    sequence.enqueue(edit, FieldMask::RENDERED_SECTIONS);
    trace.accept(&mut sequence, &mut base);

    let mut edit = core_config_from_proto(&base);
    edit.leverage.auto_fix_lev = true;
    edit.leverage.fix_lev = 7;
    sequence.enqueue(edit, FieldMask::RENDERED_SECTIONS);
    trace.accept(&mut sequence, &mut base);

    let mut edit = core_config_from_proto(&base);
    edit.order_rules.auto_cancel_buy_order = 44;
    edit.order_rules.auto_sell_partial = 55;
    edit.order_rules.cancel_buy_on_sell_fill = !edit.order_rules.cancel_buy_on_sell_fill;
    sequence.enqueue(edit, FieldMask::EMPTY.with_order_rules());
    trace.accept(&mut sequence, &mut base);

    let mut edit = core_config_from_proto(&base);
    edit.leverage.fix_lev = 11;
    sequence.enqueue(edit, FieldMask::RENDERED_SECTIONS);
    sequence.enqueue(
        edit_from(&base, |settings| settings.errors_level = 9),
        auto_start,
    );
    trace.accept(&mut sequence, &mut base);

    sequence.enqueue_fav_market("COIN2".into(), true);
    // The core adds COIN1 after enqueueing. The delta must extend the snapshot used for the send.
    base.trading.fav_markets = "COIN1".into();
    trace.accept(&mut sequence, &mut base);

    sequence.enqueue(
        edit_from(&base, |settings| settings.errors_level = 12),
        auto_start,
    );
    for _ in 0..MAX_ATTEMPTS {
        trace
            .advance(&mut sequence, &base)
            .expect("expected a packet within the retry budget");
        sequence.observe_update();
    }
    assert!(
        trace.advance(&mut sequence, &base).is_none(),
        "retry budget exhausted"
    );
    trace
}

/// Encode a packet as two lowercase hex digits per byte for the checked-in fixture.
fn packet_hex(packet: &[u8]) -> String {
    let mut hex = String::with_capacity(packet.len() * 2);
    for byte in packet {
        write!(&mut hex, "{byte:02x}").expect("writing to String is infallible");
    }
    hex
}

/// Freeze every payload, including the coalesced edit and each refused send.
#[test]
fn shared_config_edits_send_golden_bytes() {
    let packets = replay_edits().packets;
    assert_eq!(packets.len(), pin_fixture::PACKETS.len(), "packet count");
    for (index, (packet, expected)) in packets.iter().zip(pin_fixture::PACKETS).enumerate() {
        let actual = packet_hex(packet);
        assert_eq!(
            actual.len(),
            expected.len(),
            "packet {} hex length",
            index + 1
        );
        let first_difference = actual
            .bytes()
            .zip(expected.bytes())
            .position(|(a, b)| a != b);
        assert_eq!(
            first_difference.map(|digit| digit / 2),
            None,
            "packet {} differs at the reported byte offset",
            index + 1,
        );
    }
}

/// Freeze the planner's full event order, including rejection, give-up, and drain.
#[test]
fn shared_config_edits_emit_golden_events() {
    assert_eq!(replay_edits().events, pin_fixture::EVENTS);
}
