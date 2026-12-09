use super::{EditRefusal, edit_fields};
use crate::{
    placement::PlacementGuard,
    recording::{RecordingCore, WireCall},
    view::StrategyState,
};
use moonproto::{FieldValue, StrategyKind, StrategySnapshot};

/// Use a confirmed numeric field so that invalid input cannot be accepted as untyped text.
fn row(id: u64) -> StrategySnapshot {
    let mut row = StrategySnapshot::new(
        id,
        12,
        50,
        false,
        StrategyKind::from_ordinal(0),
        "",
        Default::default(),
    );
    row.fields.insert("Amount", FieldValue::Int32(1));
    row
}

/// A row with no accepted changes must retain its value and edit date and report no local edit ID.
#[test]
fn a_refused_field_leaves_the_strategy_untouched() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10), row(20)],
        ..StrategyState::default()
    });
    let outcome = edit_fields(
        &core,
        &mut PlacementGuard::new(),
        100,
        &[
            (10, vec![("Amount".into(), "invalid".into())]),
            (20, vec![("Amount".into(), "7".into())]),
        ],
        false,
    );
    assert_eq!(outcome.edited_ids, [20]);
    assert!(matches!(
        &outcome.refusals[..],
        [EditRefusal::InvalidValue { id: 10, .. }]
    ));
    let calls = core.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one full-list submission")
    };
    assert_eq!(
        rows.iter()
            .map(|r| (r.strategy_id, r.last_date, r.fields.get("Amount").cloned()))
            .collect::<Vec<_>>(),
        [
            (10, 50, Some(FieldValue::Int32(1))),
            (20, 100, Some(FieldValue::Int32(7)))
        ],
    );
}
