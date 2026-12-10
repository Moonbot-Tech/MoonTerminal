//! Public-drive coverage with a retained snapshot and recorded full sends.

use std::cell::RefCell;

use moonproto::shared_config::{parse_payload, serialize_payload};

use super::{TEST_CORE, edit_from, pin, pin_fixture};
use crate::{
    CoreConfigEditEvent, CoreConfigEditPhase, CoreConfigEditResult, CoreConfigEditRow, FieldMask,
    MAX_ATTEMPTS, MoonClientError, SharedConfig, SharedConfigSequence, SharedConfigTransport,
    core_config_from_proto,
};

/// One operation requested by the sequencer in transport order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    BuildBase,
    SendFull,
}

/// Fake core with an independently controlled snapshot and send outcome.
#[derive(Default)]
struct FakeCore {
    base: Option<SharedConfig>,
    reject_sends: bool,
    calls: RefCell<Vec<Call>>,
    packets: RefCell<Vec<Vec<u8>>>,
    last_sent: RefCell<Option<SharedConfig>>,
}

impl SharedConfigTransport for FakeCore {
    /// Record every base request, including requests before a snapshot arrives.
    fn build_base(&self) -> Result<SharedConfig, MoonClientError> {
        self.calls.borrow_mut().push(Call::BuildBase);
        self.base
            .clone()
            .ok_or(MoonClientError::StateUnavailable("no full snapshot"))
    }

    /// Save the bytes of each attempt and make successful writes available for a synthetic echo.
    fn send_full(&self, config: &SharedConfig) -> Result<(), MoonClientError> {
        self.calls.borrow_mut().push(Call::SendFull);
        self.packets
            .borrow_mut()
            .push(serialize_payload(config).expect("serialize full packet"));
        if self.reject_sends {
            return Err(MoonClientError::StateUnavailable("send rejected"));
        }
        self.last_sent.replace(Some(config.clone()));
        Ok(())
    }
}

/// Reconstruct the expected submitted row from the pre-move payload and the scenario's known mask.
fn golden_submission(hex: &str, touched: FieldMask) -> String {
    let bytes: Vec<u8> = hex
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).expect("fixture hex is ASCII"), 16)
                .expect("fixture contains valid hex")
        })
        .collect();
    let config = parse_payload(&bytes).expect("golden packet parses");
    let event = CoreConfigEditEvent::Submitted(Box::new(CoreConfigEditRow {
        phase: CoreConfigEditPhase::Pending,
        submitted_at_ms: 0,
        config: core_config_from_proto(&config),
        touched,
        mismatches: None,
    }));
    format!("{event:?}")
}

/// Pin full payloads, complete lifecycle order and transport calls through the public driver.
#[test]
fn shared_config_edits_over_fake_transport_send_golden_bytes() {
    use Call::{BuildBase, SendFull};

    let mut core = FakeCore::default();
    let mut actual_events = Vec::new();
    pin::replay_edits(|sequence, base| {
        core.base = Some(base.clone());
        let mut events = Vec::new();
        sequence.drive(&core, &TEST_CORE, &mut events);
        actual_events.extend(events.iter().map(|event| format!("{event:?}")));
        core.last_sent.take()
    });

    pin::assert_golden_packets(&core.packets.borrow());
    let mut expected_calls = [BuildBase, SendFull, BuildBase].repeat(5);
    expected_calls.extend([BuildBase, SendFull].repeat(3));
    expected_calls.push(BuildBase);
    assert_eq!(*core.calls.borrow(), expected_calls);

    let auto_start = FieldMask::EMPTY.with_auto_start();
    let masks = [
        FieldMask::RENDERED_SECTIONS,
        FieldMask::RENDERED_SECTIONS,
        FieldMask::EMPTY.with_order_rules(),
        FieldMask::RENDERED_SECTIONS.union(auto_start),
        FieldMask::EMPTY,
        auto_start,
        auto_start,
        auto_start,
    ];
    let submissions = pin_fixture::PACKETS
        .iter()
        .zip(masks)
        .map(|(hex, mask)| golden_submission(hex, mask));
    // Positions of each Submitted among the original planner events, including the retries.
    let submission_positions = [0, 3, 6, 9, 12, 15, 17, 19];
    let mut expected_events: Vec<_> = pin_fixture::EVENTS
        .iter()
        .map(|event| (*event).into())
        .collect();
    for (position, submitted) in submission_positions.into_iter().zip(submissions) {
        expected_events.insert(position, submitted);
    }
    assert_eq!(actual_events, expected_events);
}

/// Missing snapshot must hold queued work without sending a default or spending an attempt.
#[test]
fn no_base_yet_sends_nothing() {
    let core = FakeCore::default();
    let mut sequence = SharedConfigSequence::new();
    let mut events = Vec::new();
    sequence.enqueue_fav_market("COIN1".into(), true);
    sequence.drive(&core, &TEST_CORE, &mut events);

    assert_eq!(*core.calls.borrow(), [Call::BuildBase]);
    assert!(events.is_empty());
    assert!(!sequence.writer_idle());
}

/// Driving before an echo must neither clone the base again nor send another packet.
#[test]
fn no_resend_while_waiting_for_echo() {
    let core = FakeCore {
        base: Some(SharedConfig::default()),
        ..FakeCore::default()
    };
    let mut sequence = SharedConfigSequence::new();
    let mut events = Vec::new();
    sequence.enqueue_fav_market("COIN1".into(), true);
    sequence.drive(&core, &TEST_CORE, &mut events);
    assert!(matches!(
        events.as_slice(),
        [CoreConfigEditEvent::Submitted(_)]
    ));
    assert!(!sequence.writer_idle());

    events.clear();
    sequence.drive(&core, &TEST_CORE, &mut events);
    assert_eq!(*core.calls.borrow(), [Call::BuildBase, Call::SendFull]);
    assert!(events.is_empty());
}

/// External snapshots must leave the transport untouched while the sequence owns the writer.
#[test]
fn transmit_refuses_while_writer_busy() {
    let config = SharedConfig::default();
    let core = FakeCore {
        base: Some(config.clone()),
        ..FakeCore::default()
    };
    let mut sequence = SharedConfigSequence::new();
    let assert_busy = |sequence: &SharedConfigSequence| {
        let calls = core.calls.borrow().clone();
        assert!(matches!(
            sequence.transmit(&core, &config),
            Err(MoonClientError::StateUnavailable(
                "shared config writer is busy"
            ))
        ));
        assert_eq!(*core.calls.borrow(), calls);
    };

    sequence.enqueue_fav_market("COIN1".into(), true);
    assert_busy(&sequence);

    sequence.drive(&core, &TEST_CORE, &mut Vec::new());
    assert!(sequence.waiting_for_echo);
    // Isolate each in-flight condition from the queued edit.
    let queue = std::mem::take(&mut sequence.queue);
    let pending = sequence.pending_confirmation.take().expect("sent edit");
    assert_busy(&sequence);

    sequence.observe_update();
    sequence.pending_confirmation = Some(pending);
    assert_busy(&sequence);

    sequence.queue = queue;
    let mut core = core;
    core.base = core.last_sent.take();
    sequence.drive(&core, &TEST_CORE, &mut Vec::new());
    assert!(sequence.writer_idle());
    core.calls.borrow_mut().clear();
    sequence
        .transmit(&core, &config)
        .expect("idle writer admits send");
    assert_eq!(*core.calls.borrow(), [Call::SendFull]);
}

/// A failed send must leave the edit queued without an echo barrier and exhaust its retry budget.
#[test]
fn send_failure_charges_attempt_and_gives_up() {
    let base = SharedConfig::default();
    let wanted = edit_from(&base, |settings| settings.errors_level = 12);
    let core = FakeCore {
        base: Some(base),
        reject_sends: true,
        ..FakeCore::default()
    };
    let mut sequence = SharedConfigSequence::new();
    let mut events = Vec::new();
    sequence.enqueue(wanted, FieldMask::EMPTY.with_auto_start());

    for attempt in 1..=usize::from(MAX_ATTEMPTS) {
        sequence.drive(&core, &TEST_CORE, &mut events);
        assert_eq!(core.packets.borrow().len(), attempt);
        assert!(events.is_empty(), "failed send emitted {events:?}");
        assert!(!sequence.writer_idle(), "failed send dropped the edit");
    }
    sequence.drive(&core, &TEST_CORE, &mut events);
    assert!(matches!(
        events.as_slice(),
        [
            CoreConfigEditEvent::Resolved(CoreConfigEditResult::GaveUp),
            CoreConfigEditEvent::Drained
        ]
    ));
    assert!(sequence.writer_idle());
    assert_eq!(core.packets.borrow().len(), usize::from(MAX_ATTEMPTS));
}
