//! Recorded strategy payloads with deterministic time and neutral fixture data.

use moonproto::{
    FieldValue, MoonTime, StrategyEditStatus, StrategyKind, StrategySchema, StrategySnapshot,
};

use crate::{
    placement::PlacementGuard,
    recording::{
        RecordingCore,
        golden::{core, edit_time, fields, golden, row, spec},
    },
    view::{OpenEdit, StrategyState},
};

use super::super::{
    checked,
    create::{self, RestoreStrategy},
    delete, edit, folders, reorder,
};

const NOW: u64 = 100;
const CORE: u64 = 1;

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
    let edited = edit::edit_fields(
        &core,
        &mut PlacementGuard::new(),
        &edit_time(NOW),
        &edits,
        false,
    )
    .edited_ids;
    assert_eq!(edited, [10, 20]);
    golden("edit_two_rows", core);
}

/// An ordinary sync, even before a flagged sync, can consume the revision and miss BUY refresh.
#[test]
fn moonshot_buy_refresh() {
    let mut alpha = row(10, "alpha", "");
    alpha = StrategySnapshot::new(10, 12, 50, false, StrategyKind::MOON_SHOT, "", alpha.fields);
    alpha.fields.insert("OrderSize", FieldValue::Double(10.0));
    let core = core(vec![alpha]);
    let edits = [(10, fields(&[("OrderSize", "15.5")]))];
    assert_eq!(
        edit::edit_fields(
            &core,
            &mut PlacementGuard::new(),
            &edit_time(NOW),
            &edits,
            true
        )
        .edited_ids,
        [10]
    );
    golden("moonshot_buy_refresh", core);
}

/// A colliding foreign anchor must append after existing rows, while both local copies stay close.
#[test]
fn paste_local_and_foreign_anchors() {
    let core = core(vec![row(10, "alpha", "dir/a"), row(20, "beta", "")]);
    let mut ids = [21, 22, 23].into_iter();
    let _ = create::create_batch_with_draw(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[
            spec("gamma", Some((CORE, 10))),
            spec("delta", Some((2, 10))),
            spec("epsilon", Some((CORE, 10))),
        ],
        || ids.next().unwrap(),
    );
    golden("paste_local_and_foreign_anchors", core);
}

/// An empty target must receive format 12 or the core migrates the fields as a legacy file.
#[test]
fn first_paste_on_empty_core() {
    let core = core(Vec::new());
    let mut moonshot = spec("alpha", None);
    moonshot.kind_ordinal = StrategyKind::MOON_SHOT.ordinal();
    moonshot.fields.push(("TriggerKeyBuy".into(), "7".into()));
    let _ = create::create_batch_with_draw(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[moonshot],
        || 1,
    );
    golden("first_paste_on_empty_core", core);
}

/// Reallocating the ID would break historical joins, and restoring checked could start trading.
#[test]
fn restore() {
    let core = core(vec![row(10, "alpha", "")]);
    assert!(
        create::restore(
            &core,
            &mut PlacementGuard::new(),
            NOW,
            RestoreStrategy {
                id: 5,
                kind_ordinal: 0,
                folder_path: "dir/a",
                fields: &fields(&[("StrategyName", "beta")]),
            },
        )
        .sync
        .queued()
    );
    golden("restore", core);
}

/// Moving only the path and leaving the row in place would split an existing folder run.
#[test]
fn move_into_existing_folder() {
    let core = core(vec![
        row(10, "alpha", ""),
        row(20, "beta", "dir/a"),
        row(30, "gamma", ""),
    ]);
    let _ = folders::move_strategies(
        &core,
        &mut PlacementGuard::new(),
        NOW,
        &[(10, "dir/a".into())],
        None,
    );
    golden("move_into_existing_folder", core);
}

/// Splitting the rename into two sends could remove an occupied folder before its rows move.
#[test]
fn rename_folder_with_rebase() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10, "alpha", "dir/a")],
        folders: vec!["dir".into(), "dir/a".into(), "dir/a/empty".into()],
        folders_last_modified: 11,
        last_modified: 10,
        ..StrategyState::default()
    });
    let _ = folders::move_strategies(
        &core,
        &mut PlacementGuard::new(),
        NOW,
        &[(10, "dir/b".into())],
        Some(("dir/a".into(), "dir/b".into())),
    );
    golden("rename_folder_with_rebase", core);
}

/// A core that never versioned its folder tree must receive neither folder edit.
#[test]
fn folder_edits_without_tree() {
    let core = core(vec![row(10, "alpha", "")]);
    let mut guard = PlacementGuard::new();
    let _ = folders::add_folder(&core, &mut guard, "dir/a");
    let _ = folders::remove_folder(&core, &mut guard, "dir/a");
    golden("folder_edits_without_tree", core);
}

/// Rebuilding an edit from confirmed order alone would undo the reorder the core has yet to echo.
#[test]
fn edit_while_order_is_queued() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10, "alpha", ""), row(20, "beta", "")],
        open_edits: [
            (
                20,
                OpenEdit {
                    status: StrategyEditStatus::Pending,
                    submitted_at: MoonTime::from_unix_millis(60),
                    desired: row(20, "gamma", ""),
                },
            ),
            (
                30,
                OpenEdit {
                    status: StrategyEditStatus::Pending,
                    submitted_at: MoonTime::from_unix_millis(70),
                    desired: row(30, "delta", ""),
                },
            ),
        ]
        .into(),
        last_modified: 10,
        ..StrategyState::default()
    });
    let mut guard = PlacementGuard::new();
    let _ = reorder::reorder(&core, &mut guard, &[20, 10]);
    let edits = [(10, fields(&[("StrategyName", "epsilon")]))];
    assert_eq!(
        edit::edit_fields(&core, &mut guard, &edit_time(NOW), &edits, false).edited_ids,
        [10]
    );
    golden("edit_while_order_is_queued", core);
}

/// Sending the delta before staging the whole series would leave some checks unsynchronized.
#[test]
fn checked_only() {
    let core = core(vec![row(10, "alpha", ""), row(20, "beta", "")]);
    let _ = checked::strategies_action(&core, &[(10, true), (20, false)], None);
    golden("checked_only", core);
}

/// Starting already carries the staged check changes, so a separate delta would be redundant.
#[test]
fn start_with_checks() {
    let core = core(vec![row(10, "alpha", ""), row(20, "beta", "")]);
    let _ = checked::strategies_action(&core, &[(10, true), (20, false)], Some(true));
    golden("start_with_checks", core);
}

/// Automation starts the engine without staging or sending any checkbox changes.
#[test]
fn start_without_checks() {
    let core = core(vec![row(10, "alpha", "")]);
    let outcome = checked::strategies_action(&core, &[], Some(true));
    assert!(outcome.failures.is_empty());
    // The request UID is kept so the core's Start/Stop receipt can be matched to this command.
    assert_eq!(
        outcome.request_uid,
        Some(crate::recording::START_REQUEST_UID)
    );
    golden("automation_trading_start", core);
}

/// A stopped row may be deleted, while a running row or changed target must block deletion.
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
    let running = delete::delete_stopped(&core, 20).expect_err("running row");
    assert!(running.stop_first);
    delete::delete_stopped(&core, 30).expect("stopped row");
    assert!(
        delete::DeleteTarget {
            id: 10,
            name: "alpha".into(),
            folder_path: "dir/b".into(),
            last_edit_ms: 50,
        }
        .submit(&core, &PlacementGuard::new(), "dir/b")
        .is_err()
    );
    golden("guarded_deletes", core);
}

/// Stop uses the engine command, including any selection changes without a separate delta.
#[test]
fn stop() {
    let core = core(vec![row(10, "alpha", "")]);
    let outcome = checked::strategies_action(&core, &[(10, true)], Some(false));
    assert_eq!(
        outcome.request_uid,
        Some(crate::recording::STOP_REQUEST_UID)
    );
    golden("stop_with_checks", core);
}

/// An allowed folder or strategy deletion forwards the exact identity and path.
#[test]
fn allowed_deletes() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10, "alpha", "dir/a")],
        active_strategy_ids: Some(vec![].into()),
        ..StrategyState::default()
    });
    delete::delete_folder(&core, "dir/b").expect("folder delete");
    delete::delete_stopped(&core, 10).expect("strategy delete");
    delete::delete_folder(&core, "dir/c").expect("empty folder delete");
    golden("allowed_deletes", core);
}

/// Reuse the last submitted folder tree between edits while the confirmed version is unchanged.
#[test]
fn folder_edits() {
    let core = RecordingCore::new(StrategyState {
        folders: vec!["dir".into(), "dir/a".into()],
        folders_last_modified: 11,
        ..StrategyState::default()
    });
    let mut guard = PlacementGuard::new();
    let _ = folders::add_folder(&core, &mut guard, "dir/b");
    let _ = folders::remove_folder(&core, &mut guard, "dir/a");
    golden("versioned_folder_edits", core);
}

/// Reordering alone sends the new global sequence without modifying per-row dates.
#[test]
fn reorder() {
    let core = core(vec![row(10, "alpha", ""), row(20, "beta", "")]);
    let _ = reorder::reorder(&core, &mut PlacementGuard::new(), &[20, 10]);
    golden("standalone_reorder", core);
}

/// A rejected strategy edit may be attempted, but must never claim a local edit.
#[test]
fn rejected_edit() {
    let core = core(vec![row(10, "alpha", "")]).rejecting_sync();
    let edited = edit::edit_fields(
        &core,
        &mut PlacementGuard::new(),
        &edit_time(NOW),
        &[(10, fields(&[("StrategyName", "beta")]))],
        false,
    )
    .edited_ids;
    assert!(edited.is_empty());
    golden("rejected_edit", core);
}

/// A failed folder rebase leaves the confirmed tree as the next edit's base.
#[test]
fn rejected_move() {
    let folders = vec!["dir".into(), "dir/a".into()];
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10, "alpha", "dir/a")],
        folders: folders.clone(),
        folders_last_modified: 11,
        last_modified: 10,
        ..StrategyState::default()
    })
    .rejecting_sync();
    let mut guard = PlacementGuard::new();
    let _ = folders::move_strategies(
        &core,
        &mut guard,
        NOW,
        &[(10, "dir/b".into())],
        Some(("dir/a".into(), "dir/b".into())),
    );
    assert_eq!(guard.folder_base(folders.clone(), 11), folders);
    golden("rejected_move", core);
}

/// Build the smallest authoritative schema available through MoonProto's public API.
fn synthetic_schema() -> StrategySchema {
    StrategySchema {
        format_version: 1,
        kinds: Vec::new(),
        fields: Vec::new(),
    }
}

/// A schema with no visible fields must reject edits even when an existing value supplies a type.
#[test]
fn schema_edit() {
    let mut existing = row(10, "alpha", "");
    existing.fields.insert("Amount", FieldValue::Int32(1));
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![existing],
        schema: Some(synthetic_schema()),
        ..StrategyState::default()
    });
    let changes = [(10, fields(&[("SignalType", "MoonShot"), ("Amount", "7")]))];
    assert!(
        edit::edit_fields(
            &core,
            &mut PlacementGuard::new(),
            &edit_time(NOW),
            &changes,
            false
        )
        .edited_ids
        .is_empty()
    );
    golden("schema_edit", core);
}

/// Paste drops unknown schema fields and carries the highest retained strategy format revision.
#[test]
fn schema_paste() {
    let mut higher_revision = row(10, "alpha", "");
    higher_revision.strategy_ver = 13;
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![higher_revision, row(20, "beta", "")],
        schema: Some(synthetic_schema()),
        ..StrategyState::default()
    });
    let mut paste = spec("gamma", None);
    paste.kind_ordinal = 6;
    paste.fields.extend(fields(&[("Amount", "8")]));
    let outcome = create::create_batch_with_draw(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[paste],
        || 21,
    );
    let [refusal] = outcome.refusals.as_slice() else {
        panic!("expected omitted fields for the one pasted strategy");
    };
    assert_eq!(refusal.id, 21);
    assert_eq!(
        refusal
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field.value.as_str()))
            .collect::<Vec<_>>(),
        [("StrategyName", "gamma"), ("Amount", "8")]
    );
    golden("schema_paste", core);
}

/// Equivalent quoting changes neither the strategy revision nor the server folder tree.
#[test]
fn dropping_a_strategy_on_its_folder_submits_nothing() {
    let core = RecordingCore::new(StrategyState {
        confirmed: vec![row(10, "A", "dir/a")],
        folders: vec!["dir/a".into()],
        folders_last_modified: 11,
        ..Default::default()
    });
    let mut guard = PlacementGuard::new();
    let same = r#"dir/"a""#;
    let outcome = folders::move_strategies(
        &core,
        &mut guard,
        NOW,
        &[(10, same.into())],
        Some(("dir/a".into(), same.into())),
    );
    assert_eq!(outcome.sync.changed, 0);
    assert!(!guard.edited_after(10, 50));
    assert!(core.into_calls().is_empty());
}
