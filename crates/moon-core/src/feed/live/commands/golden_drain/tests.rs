//! Verify strategy wire calls and local origin tracking through the moon-core adapters.

use moon_strategy_ops::{
    recording::{
        RecordingCore,
        golden::{core, fields, golden, row},
    },
    view::StrategyState,
};
use moonproto::{FieldValue, StrategyKind, StrategySnapshot};

use super::super::*;

const NOW: u64 = 100;
const CORE: u64 = 1;

/// Reallocating the ID would break historical joins, and restoring checked could start trading.
#[test]
fn restore() {
    let core = core(vec![row(10, "alpha", "")]);
    assert!(handle_restore(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        RestoreStrategy {
            id: 5,
            kind_ordinal: 0,
            folder_path: "dir/a",
            fields: &fields(&[("StrategyName", "beta")]),
        }
    ));
    golden("restore", core);
}

/// Automation starts the engine without staging or sending any checkbox changes.
#[test]
fn automation_trading_start() {
    let core = core(vec![row(10, "alpha", "")]);
    crate::automation::submit_trading(&core, true).expect("queue Trading start");
    golden("automation_trading_start", core);
}

/// Match empty-folder deletes against both the live and the submitted placement.
#[test]
fn empty_folder_delete() {
    let core = core(vec![row(10, "alpha", "dir/a")]);
    let mut guard = PlacementGuard::new();
    handle_delete_empty_folder(&core, &mut guard, "dir/c", vec![(10, "dir/a".into())])
        .expect("matching placements")
        .expect("empty folder delete");
    assert!(matches!(
        core.into_calls().as_slice(),
        [moon_strategy_ops::recording::WireCall::Delete { strategy_id: 0, folder_path }]
            if folder_path == "dir/c"
    ));
}

/// Only rows with applied fields claim local origin, and only after a successful submission.
#[test]
fn marks_only_queued_edits_as_local() {
    let alpha = row(10, "alpha", "");
    let beta = row(20, "beta", "");
    let mut numeric_fields = beta.fields.clone();
    numeric_fields.insert("OrderSize", FieldValue::Int32(5));
    let beta = StrategySnapshot::new(
        20,
        12,
        50,
        false,
        StrategyKind::from_ordinal(0),
        "",
        numeric_fields,
    );
    let edits = [
        (10, fields(&[("StrategyName", "new alpha")])),
        (20, fields(&[("OrderSize", "invalid")])),
        (30, fields(&[("StrategyName", "missing")])),
    ];
    let mut local = LocalStratEdits::new();
    let mut guard = PlacementGuard::new();
    let rejected = core(vec![alpha.clone(), beta.clone()]).rejecting_sync();
    handle_edit_fields(&rejected, CORE, &mut guard, NOW, &edits, false, &mut local);
    assert!(!local.is_local(10));

    let accepted = RecordingCore::new(StrategyState {
        confirmed: vec![alpha, beta],
        ..Default::default()
    });
    handle_edit_fields(&accepted, CORE, &mut guard, NOW, &edits, false, &mut local);
    assert!(local.is_local(10));
    assert!(!local.is_local(20));
    assert!(!local.is_local(30));
}
