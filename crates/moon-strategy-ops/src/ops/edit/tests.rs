use super::{EditRefusal, edit_fields};
use crate::{
    placement::PlacementGuard,
    recording::{RecordingCore, WireCall, golden::edit_time},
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
        &edit_time(100),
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

/// Missing IDs are reported even when there are no edits to submit.
#[test]
fn reports_a_missing_requested_id() {
    let core = RecordingCore::new(StrategyState::default());
    let edits = [(42, vec![("StrategyName".into(), "XALPHA".into())])];
    let outcome = edit_fields(
        &core,
        &mut PlacementGuard::new(),
        &edit_time(100),
        &edits,
        false,
    );
    assert!(matches!(
        outcome.refusals.as_slice(),
        [EditRefusal::Missing { id: 42 }]
    ));
    assert!(outcome.edited_ids.is_empty());
    assert!(core.into_calls().is_empty());
}

/// #1934: the core keeps the text it receives, so an edit must carry the current minute. A
/// stop/start and a value that was already there are not edits, and keep the old text.
#[test]
fn only_a_real_edit_moves_the_shown_edit_date() {
    const OLD: &str = "2026-09-16 13:43";
    let dated = |id, stopped: &str| {
        let mut row = row(id);
        for (name, text) in [("LastEditDate", OLD), ("PreventWorkingUntil", stopped)] {
            row.fields.insert(name, FieldValue::String(text.into()));
        }
        row
    };
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![dated(10, ""), dated(20, ""), dated(30, ""), dated(40, "")],
        ..StrategyState::default()
    });
    let edit = |id, name: &str, value: &str| (id, vec![(name.into(), value.into())]);
    let edits = [
        edit(10, "Amount", "7"),
        edit(20, "SellOrderColor", "Red"),
        edit(30, "PreventWorkingUntil", "1800000000"),
        edit(40, "Amount", "1"),
    ];
    let outcome = edit_fields(
        &core,
        &mut PlacementGuard::new(),
        &edit_time(100),
        &edits,
        false,
    );
    assert_eq!(outcome.edited_ids, [10, 20, 30, 40]);
    let calls = core.into_calls();
    let [WireCall::Sync { rows }] = calls.as_slice() else {
        panic!("expected one full-list submission")
    };
    let texts: Vec<_> = rows
        .iter()
        .map(|row| row.fields.get("LastEditDate").cloned())
        .collect();
    let text = |minute: &str| Some(FieldValue::String(minute.into()));
    assert_eq!(
        texts,
        [
            text("2026-12-30 11:00"),
            text("2026-12-30 11:00"),
            text(OLD),
            text(OLD)
        ]
    );
}
