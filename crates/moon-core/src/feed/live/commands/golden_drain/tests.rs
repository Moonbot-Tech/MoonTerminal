//! The strategy wire oracle at the drain, automation, and snapshot adapters.

use std::{path::Path, time::Duration};

use moon_strategy_ops::{recording::RecordingCore, view::StrategyState};
use moonproto::{FieldValue, StrategyFields, StrategyKind, StrategySnapshot};

use super::super::*;
use crate::core_move::strategies::{Carried, StrategySet, write_on};

const NOW: u64 = 100;
const CORE: u64 = 1;

type Placement = (u64, String);

/// Record a core with a published list and no versioned folder tree by default.
fn core(rows: Vec<StrategySnapshot>) -> RecordingCore {
    RecordingCore::new(StrategyState {
        confirmed: rows,
        last_modified: 10,
        ..StrategyState::default()
    })
}

/// Use a fixed confirmed revision and a typed name so field payloads remain readable.
fn row(id: u64, name: &str, path: &str) -> StrategySnapshot {
    let mut fields = StrategyFields::new();
    fields.insert("StrategyName", FieldValue::String(name.into()));
    StrategySnapshot::new(
        id,
        12,
        50,
        false,
        StrategyKind::from_ordinal(0),
        path,
        fields,
    )
}

/// Build the textual field changes an edit, restore or paste would queue.
fn fields(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(key, value)| ((*key).into(), (*value).into()))
        .collect()
}

/// Build a paste row with its original core-qualified anchor, if any.
fn spec(name: &str, insert_after: Option<(u64, u64)>) -> NewStrategySpec {
    NewStrategySpec {
        kind_ordinal: 0,
        folder_path: "dir/a".into(),
        fields: fields(&[("StrategyName", name)]),
        insert_after,
    }
}

/// Compare each recorded argument with the same checked-in wire oracle.
fn golden(name: &str, core: RecordingCore) {
    let calls = core.into_calls();
    let actual = format!("{calls:#?}\n");
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../moon-strategy-ops/tests/golden")
        .join(format!("{name}.txt"));
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert_eq!(actual, expected, "strategy commands for {name}");
}

/// Separate sends would lose an edit, and a field-only SignalType edit would leave the old kind.
#[test]
fn edit_two_rows() {
    let core = core(vec![row(10, "alpha", ""), row(20, "beta", "dir/a")]);
    let edits = [
        (
            10,
            fields(&[("StrategyName", "gamma"), ("SignalType", "MoonShot")]),
        ),
        (20, fields(&[("StrategyName", "delta")])),
    ];
    let edited = handle_edit_fields(&core, CORE, &mut PlacementGuard::new(), NOW, &edits, false);
    assert_eq!(edited, [10, 20]);
    golden("edit_two_rows", core);
}

/// A colliding foreign anchor must append after existing rows, while both local copies stay close.
#[test]
fn paste_local_and_foreign_anchors() {
    let core = core(vec![row(10, "alpha", "dir/a"), row(20, "beta", "")]);
    handle_create(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[
            spec("gamma", Some((CORE, 10))),
            spec("delta", Some((2, 10))),
            spec("epsilon", Some((CORE, 10))),
        ],
    );
    golden("paste_local_and_foreign_anchors", core);
}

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

/// Sending the delta before staging the whole series would leave some checks unsynchronized.
#[test]
fn checked_only() {
    let core = core(vec![row(10, "alpha", ""), row(20, "beta", "")]);
    handle_strategies_action(&core, CORE, &[(10, true), (20, false)], None);
    golden("checked_only", core);
}

/// Automation starts the engine without staging or sending any checkbox changes.
#[test]
fn automation_trading_start() {
    let core = core(vec![row(10, "alpha", "")]);
    crate::automation::submit_trading(&core, true).expect("queue Trading start");
    golden("automation_trading_start", core);
}

/// A stopped row may be deleted, while a running row or queued placement drift must block deletion.
#[test]
fn guarded_deletes() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![
            row(10, "alpha", "dir/a"),
            row(20, "beta", ""),
            row(30, "gamma", ""),
        ],
        active_strategy_ids: Some(vec![20].into()),
        last_modified: 10,
        ..StrategyState::default()
    });
    let mut guard = PlacementGuard::new();
    let live: Vec<Placement> = vec![(10, "dir/a".into()), (20, "".into()), (30, "".into())];
    let running = handle_delete(&core, 20).expect_err("running row");
    assert!(running.0.stop_first);
    handle_delete(&core, 30).expect("stopped row");
    guard.note_queued_sync(
        vec![(10, "dir/b".into()), (20, "".into()), (30, "".into())],
        vec![10, 20, 30],
        10,
    );
    assert!(handle_delete_if_unchanged(&core, &mut guard, 10, live.clone()).is_none());
    assert!(handle_delete_empty_folder(&core, &mut guard, "dir/a", live).is_none());
    golden("guarded_deletes", core);
}

/// Snapshot carry sends the folder tree, sets both checks, then deletes every extra after confirmation.
#[test]
fn carry_snapshot() {
    let mut alpha = row(10, "alpha", "dir/a");
    alpha.checked = true;
    let beta = row(20, "beta", "");
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![
            alpha.clone(),
            row(30, "gamma", ""),
            beta.clone(),
            row(40, "delta", ""),
        ],
        folders: vec!["dir".into(), "dir/a".into()],
        folders_last_modified: 11,
        last_modified: 10,
        ..StrategyState::default()
    })
    .with_delete_echo();
    let set = StrategySet {
        strategies: vec![alpha, beta],
        folders: vec!["dir".into(), "dir/a".into(), "dir/empty".into()],
    };
    assert_eq!(
        write_on(&core, &set, Duration::ZERO)
            .expect("installed rows and deleted extras confirmed synchronously"),
        Carried {
            written: 2,
            deleted: 2
        },
    );
    golden("carry_snapshot", core);
}

/// An allowed folder or strategy deletion forwards the exact identity and path.
#[test]
fn allowed_deletes() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10, "alpha", "dir/a")],
        active_strategy_ids: Some(vec![].into()),
        ..StrategyState::default()
    });
    let mut guard = PlacementGuard::new();
    let live = vec![(10, "dir/a".into())];
    handle_delete_folder(&core, "dir/b").expect("folder delete");
    handle_delete_if_unchanged(&core, &mut guard, 10, live.clone())
        .expect("matching placements")
        .expect("strategy delete");
    handle_delete_empty_folder(&core, &mut guard, "dir/c", live)
        .expect("matching placements")
        .expect("empty folder delete");
    golden("allowed_deletes", core);
}
