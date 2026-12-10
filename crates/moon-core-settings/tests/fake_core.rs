//! External consumers can drive the shared-config writer using only the public API.

use std::cell::RefCell;

use moon_core_settings::{
    CoreConfigArea, CoreConfigEditEvent, CoreConfigEditPhase, CoreConfigEditResult,
    CoreConfigRejection, FieldMask, MAX_ATTEMPTS, MoonClientError, SharedConfig,
    SharedConfigSequence, SharedConfigTransport, core_config_from_proto,
};

const FIX_LEV: i32 = 7;
const LEV_CONTROL: &str = "100 def";

/// Retains the core's snapshot and records every full packet it receives.
#[derive(Default)]
struct FakeCore {
    snapshot: RefCell<SharedConfig>,
    sent: RefCell<Vec<SharedConfig>>,
    refuses_edits: bool,
}

impl SharedConfigTransport for FakeCore {
    /// Return the latest retained full snapshot as the base for the next edit.
    fn build_base(&self) -> Result<SharedConfig, MoonClientError> {
        Ok(self.snapshot.borrow().clone())
    }

    /// Acknowledge enqueueing in both cases and apply the packet only when the core accepts it.
    fn send_full(&self, config: &SharedConfig) -> Result<(), MoonClientError> {
        self.sent.borrow_mut().push(config.clone());
        if !self.refuses_edits {
            self.snapshot.replace(config.clone());
        }
        Ok(())
    }
}

/// Edit the leverage fields in a fresh projection under the public mask that covers them.
fn queue_leverage_edit(sequence: &mut SharedConfigSequence, base: &SharedConfig) {
    let mut edit = core_config_from_proto(base);
    edit.leverage.auto_fix_lev = true;
    edit.leverage.fix_lev = FIX_LEV;
    edit.leverage.lev_control = LEV_CONTROL.into();
    sequence.enqueue(edit, FieldMask::RENDERED_SECTIONS);
}

/// Pin the actual wire locations and values of the requested leverage and position limit.
fn assert_wire_edit(config: &SharedConfig) {
    let trading = &config.trading;
    assert!(trading.auto_manage_lev.auto_fix_lev);
    assert_eq!(trading.auto_manage_lev.fix_lev, FIX_LEV);
    assert_eq!(trading.auto_lev_control, LEV_CONTROL);
}

/// An accepted full write must carry the edit and resolve only after the new snapshot is observed.
#[test]
fn edit_leverage_and_position_limit_confirmed() {
    let core = FakeCore::default();
    let base = core.build_base().unwrap();
    let mut sequence = SharedConfigSequence::new();
    queue_leverage_edit(&mut sequence, &base);

    let mut events = Vec::new();
    sequence.drive(&core, &"CORE_A", &mut events);
    let [CoreConfigEditEvent::Submitted(row)] = events.as_slice() else {
        panic!("expected just Submitted, got {events:?}");
    };
    assert_eq!(row.phase, CoreConfigEditPhase::Pending);
    assert!(row.config.leverage.auto_fix_lev);
    assert_eq!(row.config.leverage.fix_lev, FIX_LEV);
    assert_eq!(row.config.leverage.lev_control, LEV_CONTROL);
    assert_eq!(core.sent.borrow().len(), 1);
    assert_wire_edit(&core.sent.borrow()[0]);

    let echo = core.build_base().unwrap();
    assert_wire_edit(&echo);
    let mut expected = core_config_from_proto(&base);
    expected.leverage.auto_fix_lev = true;
    expected.leverage.fix_lev = FIX_LEV;
    expected.leverage.lev_control = LEV_CONTROL.into();
    assert_eq!(core_config_from_proto(&echo), expected);

    events.clear();
    sequence.drive(&core, &"CORE_A", &mut events);
    assert!(events.is_empty());
    sequence.observe_update();
    sequence.drive(&core, &"CORE_A", &mut events);
    assert!(matches!(
        events.as_slice(),
        [
            CoreConfigEditEvent::Resolved(CoreConfigEditResult::Confirmed),
            CoreConfigEditEvent::Drained
        ]
    ));
    assert_eq!(core.sent.borrow().len(), 1);
    assert!(sequence.writer_idle());
}

/// A core keeping its old values must produce NotApplied and stop at the send budget.
#[test]
fn refused_value_gives_up() {
    let core = FakeCore {
        refuses_edits: true,
        ..FakeCore::default()
    };
    let base = core.build_base().unwrap();
    let mut sequence = SharedConfigSequence::new();
    queue_leverage_edit(&mut sequence, &base);
    let mut events = Vec::new();
    sequence.drive(&core, &"CORE_A", &mut events);
    assert!(matches!(
        events.as_slice(),
        [CoreConfigEditEvent::Submitted(_)]
    ));

    for attempt in 1..=usize::from(MAX_ATTEMPTS) {
        assert_eq!(core.sent.borrow().len(), attempt);
        assert_wire_edit(&core.sent.borrow()[attempt - 1]);
        let echo = core.build_base().unwrap();
        assert_eq!(core_config_from_proto(&echo), core_config_from_proto(&base));

        events.clear();
        sequence.observe_update();
        sequence.drive(&core, &"CORE_A", &mut events);
        let [
            CoreConfigEditEvent::Resolved(CoreConfigEditResult::NotApplied(
                CoreConfigRejection::Areas(areas),
            )),
            rest @ ..,
        ] = events.as_slice()
        else {
            panic!("expected NotApplied for attempt {attempt}, got {events:?}");
        };
        assert_eq!(areas.as_slice(), [CoreConfigArea::Leverage]);
        if attempt < usize::from(MAX_ATTEMPTS) {
            assert!(matches!(rest, [CoreConfigEditEvent::Submitted(_)]));
        } else {
            assert!(matches!(
                rest,
                [
                    CoreConfigEditEvent::Resolved(CoreConfigEditResult::GaveUp),
                    CoreConfigEditEvent::Drained
                ]
            ));
        }
    }

    assert!(sequence.writer_idle());
    events.clear();
    sequence.drive(&core, &"CORE_A", &mut events);
    assert!(events.is_empty());
    assert_eq!(core.sent.borrow().len(), usize::from(MAX_ATTEMPTS));
}
