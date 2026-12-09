//! Recorded strategy payloads with deterministic time and neutral fixture data.

use std::path::Path;

use moonproto::{
    FieldValue, MoonTime, StrategyFields, StrategyKind, StrategySchema, StrategySnapshot,
};

use crate::{
    placement::PlacementGuard,
    plan::NewStrategySpec,
    recording::RecordingCore,
    view::{OpenEdit, StrategyState},
};

use super::super::{
    checked,
    create::{self, RestoreStrategy},
    delete, edit, folders, reorder,
};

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
        .join("tests/golden")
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
    let edited =
        edit::edit_fields(&core, &mut PlacementGuard::new(), NOW, &edits, false).edited_ids;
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
        edit::edit_fields(&core, &mut PlacementGuard::new(), NOW, &edits, true).edited_ids,
        [10]
    );
    golden("moonshot_buy_refresh", core);
}

/// A colliding foreign anchor must append after existing rows, while both local copies stay close.
#[test]
fn paste_local_and_foreign_anchors() {
    let core = core(vec![row(10, "alpha", "dir/a"), row(20, "beta", "")]);
    let _ = create::create_batch(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[
            spec("gamma", Some((CORE, 10))),
            spec("delta", Some((2, 10))),
            spec("epsilon", Some((CORE, 10))),
        ],
        "CORE_A",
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
    let _ = create::create_batch(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[moonshot],
        "CORE_A",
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
            "CORE_A"
        )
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
                    submitted_at: MoonTime::from_unix_millis(60),
                    desired: row(20, "gamma", ""),
                },
            ),
            (
                30,
                OpenEdit {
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
        edit::edit_fields(&core, &mut guard, NOW, &edits, false).edited_ids,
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
    assert!(checked::strategies_action(&core, &[], Some(true)).is_empty());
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
    let running = delete::delete_stopped(&core, 20).expect_err("running row");
    assert!(running.stop_first);
    delete::delete_stopped(&core, 30).expect("stopped row");
    guard.note_queued_sync(
        vec![(10, "dir/b".into()), (20, "".into()), (30, "".into())],
        vec![10, 20, 30],
        10,
    );
    assert!(delete::delete_if_unchanged(&core, &mut guard, 10, live.clone()).is_none());
    assert!(delete::delete_empty_folder(&core, &mut guard, "dir/a", live).is_none());
    golden("guarded_deletes", core);
}

/// Stop uses the engine command, including any selection changes without a separate delta.
#[test]
fn stop() {
    let core = core(vec![row(10, "alpha", "")]);
    let _ = checked::strategies_action(&core, &[(10, true)], Some(false));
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
    let mut guard = PlacementGuard::new();
    let live = vec![(10, "dir/a".into())];
    delete::delete_folder(&core, "dir/b").expect("folder delete");
    delete::delete_if_unchanged(&core, &mut guard, 10, live.clone())
        .expect("matching placements")
        .expect("strategy delete");
    delete::delete_empty_folder(&core, &mut guard, "dir/c", live)
        .expect("matching placements")
        .expect("empty folder delete");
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
        NOW,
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
        edit::edit_fields(&core, &mut PlacementGuard::new(), NOW, &changes, false)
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
    let _ = create::create_batch(
        &core,
        CORE,
        &mut PlacementGuard::new(),
        NOW,
        &[paste],
        "CORE_A",
    );
    golden("schema_paste", core);
}
