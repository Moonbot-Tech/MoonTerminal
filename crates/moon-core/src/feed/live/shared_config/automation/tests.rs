//! The shared writer must wait for evidence, then release without replaying an uncertain import.

use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};

use moon_core_settings::{CoreConfigEditEvent, MoonClientError, SharedConfigSequence};

use crate::automation::Authorization;

/// Install a sent import with a real typed target and a deterministic observation deadline.
fn pending(
    deadline: Instant,
) -> (
    LiveSharedConfig,
    mpsc::Receiver<std::result::Result<Receipt, String>>,
) {
    let (reply, read) = mpsc::sync_channel(2);
    let mut sequence = LiveSharedConfig::new();
    sequence.automation = Some(PendingAutomation {
        expected: json!({"trading.x_sell":77}),
        reply,
        deadline,
        updated: false,
    });
    (sequence, read)
}

/// A matching retained value alone cannot acknowledge a write; a new full update is necessary.
#[test]
fn confirmation_requires_a_new_matching_full_snapshot() {
    let now = Instant::now();
    let (mut sequence, read) = pending(now + ECHO_TIMEOUT);
    let mut full = SharedConfig::default();
    full.trading.x_sell = 77;
    assert!(sequence.observe_automation(Some(&full), now));
    assert!(read.try_recv().is_err());
    sequence.observe_update();
    full.trading.x_sell = 55;
    assert!(sequence.observe_automation(Some(&full), now));
    assert!(read.try_recv().is_err());
    sequence.observe_update();
    full.trading.x_sell = 77;
    assert!(!sequence.observe_automation(Some(&full), now));
    assert_eq!(
        read.try_recv().unwrap().unwrap().value["status"],
        "confirmed"
    );
    assert!(!sequence.automation_pending());
    assert!(!sequence.observe_automation(Some(&full), now));
    assert!(read.try_recv().is_err());
}

/// Missing echoes end with an unknown result and release both settings channels without retry.
#[test]
fn timeout_and_disconnect_end_observation_once() {
    let now = Instant::now();
    let (mut sequence, read) = pending(now);
    assert!(!sequence.observe_automation(None, now));
    assert_eq!(read.try_recv().unwrap().unwrap().value["status"], "unknown");
    assert!(!sequence.automation_pending());
    sequence.observe_update();
    assert!(!sequence.observe_automation(None, now));
    assert!(read.try_recv().is_err());

    let (mut sequence, read) = pending(now + ECHO_TIMEOUT);
    sequence.prepare_reconnect();
    assert!(!sequence.automation_pending());
    assert_eq!(read.try_recv().unwrap().unwrap().value["status"], "unknown");
    sequence.prepare_reconnect();
    assert!(read.try_recv().is_err());
}

/// Retained snapshot and transmitted snapshots for an offline feed turn.
#[derive(Default)]
struct FakeCore {
    base: SharedConfig,
    sends: RefCell<Vec<SharedConfig>>,
}

impl SharedConfigTransport for FakeCore {
    /// Return the retained base without applying any previously sent snapshot.
    fn build_base(&self) -> Result<SharedConfig, MoonClientError> {
        Ok(self.base.clone())
    }

    /// Record the full packet; the fake core only echoes when the test supplies an observation.
    fn send_full(&self, config: &SharedConfig) -> Result<(), MoonClientError> {
        self.sends.borrow_mut().push(config.clone());
        Ok(())
    }
}

/// Build an authentic settings preview with an independent receipt channel.
fn submission(
    core: &FakeCore,
) -> (
    Submission,
    mpsc::Receiver<std::result::Result<Receipt, String>>,
) {
    let (reply, read) = mpsc::sync_channel(2);
    let fields = BTreeMap::from([("trading.x_sell".into(), json!(77))]);
    let request = Submission {
        expected: settings::preview(&core.base, &fields).unwrap(),
        action: Action::SettingsPatch { fields },
        origin: None,
        expires: Instant::now() + ECHO_TIMEOUT,
        authorization: Authorization(Arc::new(|| true)),
        reply,
    };
    (request, read)
}

/// Fail early on each busy state, then send exactly once when both writers are idle.
#[test]
fn automation_admission_requires_idle_writers() {
    let core = FakeCore::default();
    let (request, read) = submission(&core);
    let mut writer = LiveSharedConfig::new();
    let busy = |writer: &mut LiveSharedConfig, compact_idle, state| {
        let error = writer
            .submit_automation_with(&core, &request, compact_idle, || {
                panic!("busy writer reached authorization: {state}")
            })
            .unwrap_err();
        assert!(
            error.to_string().contains("settings writer is busy"),
            "{state}"
        );
        assert!(read.try_recv().is_err(), "{state}");
    };

    busy(&mut writer, false, "compact settings busy");
    writer.enqueue_fav_market("COIN1".into(), true);
    busy(&mut writer, true, "ordinary edit queued");
    writer.drive_with(&core, 1, &mut Vec::new(), |_| unreachable!());
    assert_eq!(core.sends.borrow().len(), 1);
    busy(&mut writer, true, "waiting for ordinary echo");
    writer.observe_update();
    busy(&mut writer, true, "ordinary echo awaiting evaluation");
    assert_eq!(core.sends.borrow().len(), 1);

    writer.forget_queue();
    let admission_checks = Cell::new(0);
    writer
        .submit_automation_with(&core, &request, true, || {
            admission_checks.set(admission_checks.get() + 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(admission_checks.get(), 2);
    assert_eq!(
        read.try_recv().unwrap().unwrap().value["status"],
        "submitted"
    );
    assert_eq!(core.sends.borrow()[1].trading.x_sell, 77);
    busy(&mut writer, true, "automation pending");
    assert_eq!(core.sends.borrow().len(), 2);
}

/// Neither a pending import nor the turn it expires in may run a queued ordinary write.
#[test]
fn ordinary_edit_held_while_automation_pending() {
    let core = FakeCore::default();
    let (request, read) = submission(&core);
    let mut writer = LiveSharedConfig::new();
    writer
        .submit_automation_with(&core, &request, true, || Ok(()))
        .unwrap();
    assert_eq!(
        read.try_recv().unwrap().unwrap().value["status"],
        "submitted"
    );

    writer.enqueue_fav_market("COIN1".into(), true);
    let mut events = Vec::new();
    let deadline = writer.automation.as_ref().unwrap().deadline;
    writer.drive_with(&core, 1, &mut events, |writer| {
        assert!(writer.observe_automation(None, deadline - ECHO_TIMEOUT));
    });
    assert!(events.is_empty());
    assert_eq!(core.sends.borrow().len(), 1);

    writer.drive_with(&core, 1, &mut events, |writer| {
        assert!(!writer.observe_automation(None, deadline));
    });
    assert_eq!(read.try_recv().unwrap().unwrap().value["status"], "unknown");
    assert!(events.is_empty());
    assert_eq!(core.sends.borrow().len(), 1);

    writer.drive_with(&core, 1, &mut events, |_| unreachable!());
    assert!(matches!(
        events.as_slice(),
        [CoreConfigEditEvent::Submitted(_)]
    ));
    assert_eq!(core.sends.borrow().len(), 2);
    let sends = core.sends.borrow();
    assert_eq!(sends[1].trading.fav_markets, "COIN1");
    assert_eq!(sends[1].trading.x_sell, core.base.trading.x_sell);
}

/// Reconnect keeps ordinary edits; core replacement drops them. Both cancel the import once.
#[test]
fn connection_resets_cancel_automation_and_preserve_queue_policy() {
    for (reset, reason, idle) in [
        (
            LiveSharedConfig::prepare_reconnect as fn(&mut LiveSharedConfig),
            "connection changed before settings confirmation",
            false,
        ),
        (
            LiveSharedConfig::forget_queue,
            "core changed before settings confirmation",
            true,
        ),
    ] {
        let (mut writer, read) = pending(Instant::now() + ECHO_TIMEOUT);
        writer.enqueue_fav_market("COIN1".into(), true);
        reset(&mut writer);
        let receipt = read.try_recv().unwrap().unwrap();
        assert_eq!(receipt.value["status"], "unknown");
        assert_eq!(receipt.value["reason"], reason);
        assert_eq!(writer.seq.writer_idle(), idle);
        reset(&mut writer);
        assert!(read.try_recv().is_err());
    }
}

/// The reset helper used for both connection changes publishes the receipt before queue mutation.
#[test]
fn reset_writer_cancels_before_mutating_ordinary_writer() {
    for reset in [
        SharedConfigSequence::prepare_reconnect as fn(&mut SharedConfigSequence),
        SharedConfigSequence::forget_queue,
    ] {
        let (mut writer, read) = pending(Instant::now() + ECHO_TIMEOUT);
        writer.enqueue_fav_market("COIN1".into(), true);
        writer.reset_writer("connection changed", |sequence| {
            assert_eq!(read.try_recv().unwrap().unwrap().value["status"], "unknown");
            assert!(!sequence.writer_idle());
            reset(sequence);
        });
        assert!(!writer.automation_pending());
    }
}
