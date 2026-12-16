//! Regression tests for Report row selection, protocol gating, and clipboard projection.

use std::collections::{HashMap, HashSet};

use gpui::SharedString;
use moon_core::db;
use moon_ui::MoonDataTableState;
use rusqlite::types::Value;

use super::{
    ReportRowKey, ReportSelection, cores_with_new_rejections, ordered_visible_indices, row_keys,
    selected_tsv,
};
use crate::panels::report::query::ReportData;

/// Build a compact current-order fixture with three replicated rows and one read-only legacy row.
///
/// Returns:
///     Runtime columns plus four rows with stable identities in their rendered order.
fn fixture() -> (Vec<String>, ReportData) {
    let cols = vec!["id".to_string(), "coin".to_string(), "comment".to_string()];
    let rows = vec![
        vec![
            Value::Integer(101),
            Value::Text("AAA".into()),
            Value::Text("a".into()),
        ],
        vec![
            Value::Integer(102),
            Value::Text("BBB".into()),
            Value::Text("b".into()),
        ],
        vec![
            Value::Integer(103),
            Value::Text("CCC".into()),
            Value::Text("c".into()),
        ],
        vec![
            Value::Integer(77),
            Value::Text("OLD".into()),
            Value::Text("legacy".into()),
        ],
    ];
    let core_uids = vec![1, 1, 2, 3];
    let rec_ids = vec![10, 11, 20, 0];
    let keys = row_keys(&cols, &rows, &core_uids, &rec_ids);
    (
        cols,
        ReportData {
            filter: Default::default(),
            rows,
            core_uids,
            epochs: Default::default(),
            row_keys: keys,
            open: db::OpenPositions::default(),
            totals: db::QuoteBreakdown {
                orders: 4,
                ..Default::default()
            },
            valuation: Default::default(),
            full_summary: false,
            enabled_filter_bypassed: false,
        },
    )
}

/// A pending coin click follows its deal across a refresh, never a reused index or record id.
#[test]
fn coin_click_tracks_the_rendered_trade_across_refresh() {
    use crate::panels::report::columns::ReportCoinTarget;

    let (_, mut data) = fixture();
    data.epochs.insert(1, 7);
    let clicked = ReportCoinTarget::from_row(&data, 1);
    let legacy = ReportCoinTarget::from_row(&data, 3);
    data.filter = Default::default();
    data.row_keys.swap(1, 3);
    assert_eq!(clicked.current_row(&data), Some(3));
    assert_eq!(legacy.current_row(&data), Some(1));
    data.epochs.insert(1, 8);
    assert_eq!(clicked.current_row(&data), None);
    data.row_keys[1] = None;
    assert_eq!(legacy.current_row(&data), None);
}

/// Changing `selection.rs:ReportSelection::click` so a plain click keeps old rows, Ctrl cannot
/// remove a row, Ctrl clears the set, or Shift toggles only its endpoint must fail the exact
/// selected-key assertions. Those regressions would make the totals-row commands target different
/// trades from the highlighted block.
#[test]
fn plain_ctrl_and_shift_follow_the_visible_row_order() {
    let (_, data) = fixture();
    let mut selection = ReportSelection::default();

    selection.click(data.row_keys[1], &data.row_keys, false, false);
    selection.click(data.row_keys[3], &data.row_keys, false, true);
    assert_eq!(selection.len(), 2, "Ctrl adds the clicked legacy row");
    selection.click(data.row_keys[1], &data.row_keys, false, true);
    assert_eq!(selection.len(), 1, "Ctrl removes an already selected row");
    assert!(selection.contains(data.row_keys[3]));

    selection.click(data.row_keys[2], &data.row_keys, false, false);
    assert_eq!(selection.len(), 1, "plain click replaces the old selection");
    assert!(selection.contains(data.row_keys[2]));
    selection.click(data.row_keys[3], &data.row_keys, false, true);

    selection.click(data.row_keys[0], &data.row_keys, true, true);
    assert_eq!(
        selection.len(),
        4,
        "Shift wins over Ctrl and spans from the last clicked row"
    );
    assert!(selection.contains(data.row_keys[0]));
    assert!(selection.contains(data.row_keys[1]));
    assert!(selection.contains(data.row_keys[2]));
    assert!(selection.contains(data.row_keys[3]));
}

/// A second plain click on the sole selected row clears it — the users' way out of a selection
/// without reaching for the totals-row commands. Implementing that as an unconditional toggle
/// would break the second half: a plain click on ONE member of a multi-row selection must still
/// collapse the set to that row, which is the only way back from a Shift range.
#[test]
fn a_repeated_plain_click_clears_only_a_single_row_selection() {
    let (_, data) = fixture();
    let mut selection = ReportSelection::default();

    selection.click(data.row_keys[1], &data.row_keys, false, false);
    selection.click(data.row_keys[1], &data.row_keys, false, false);
    assert_eq!(selection.len(), 0, "the same row clicked twice deselects");
    assert_eq!(
        selection.current(),
        None,
        "the comment pane must empty with the selection"
    );
    // The anchor deliberately survives the clearing click, so a following Shift click still
    // measures from the row last pointed at rather than starting a fresh single selection.
    selection.click(data.row_keys[3], &data.row_keys, true, false);
    assert_eq!(selection.len(), 3, "Shift still spans from the kept anchor");

    selection.clear();

    selection.click(data.row_keys[0], &data.row_keys, false, false);
    selection.click(data.row_keys[2], &data.row_keys, true, false);
    assert_eq!(selection.len(), 3, "Shift selects the range");
    selection.click(data.row_keys[1], &data.row_keys, false, false);
    assert_eq!(
        selection.len(),
        1,
        "a plain click inside a range collapses to that row"
    );
    assert!(selection.contains(data.row_keys[1]));
}

/// A physical double-click reaches the panel as TWO row-select calls plus the table's double-click
/// callback. Without `select_only` — or if it inherited the clearing branch — the gesture would end
/// with nothing selected, which is what this replays.
#[test]
fn a_double_click_ends_with_the_row_selected() {
    let (_, data) = fixture();
    let mut selection = ReportSelection::default();

    selection.click(data.row_keys[1], &data.row_keys, false, false);
    selection.click(data.row_keys[1], &data.row_keys, false, false);
    selection.select_only(data.row_keys[1]);

    assert_eq!(selection.len(), 1);
    assert!(selection.contains(data.row_keys[1]));
    assert_eq!(
        selection.current(),
        data.row_keys[1],
        "the comment pane follows the double-clicked row"
    );
}

/// Changing `selection.rs:ReportSelection::select_all` to skip legacy rows, retain only the
/// viewport, or replace the last real-click anchor must fail these assertions. Those regressions
/// would make Ctrl+A disagree with the highlighted table or make the next Shift click start from
/// a synthetic row.
#[test]
fn select_all_uses_every_stable_table_row_and_preserves_the_click_anchor() {
    let (_, data) = fixture();
    let mut selection = ReportSelection::default();
    selection.click(data.row_keys[1], &data.row_keys, false, false);
    let mut order = data.row_keys.clone();
    order.push(None);
    order.push(data.row_keys[0]);

    selection.select_all(&order);

    assert_eq!(selection.len(), 4);
    assert!(
        selection.contains(data.row_keys[3]),
        "legacy rows remain copyable"
    );
    selection.click(data.row_keys[3], &data.row_keys, true, false);
    assert_eq!(selection.len(), 3, "Shift keeps the last real-click anchor");
    assert!(!selection.contains(data.row_keys[0]));

    let mut without_anchor = ReportSelection::default();
    without_anchor.select_all(&data.row_keys);
    without_anchor.click(data.row_keys[2], &data.row_keys, true, false);
    assert_eq!(
        without_anchor.len(),
        1,
        "Ctrl+A must not synthesize a Shift anchor"
    );
    assert!(without_anchor.contains(data.row_keys[2]));
}

/// Changing `selection.rs:ReportSelection::mutation_targets` to address a legacy row by its local
/// database id must add core 3 and fail. Command 48 accepts only protocol `newRecID` values, so
/// sending legacy id 77 could mutate an unrelated replicated trade on that core.
#[test]
fn mutation_targets_exclude_legacy_rows_without_new_rec_id() {
    let (_, data) = fixture();
    let mut selection = ReportSelection::default();
    for key in &data.row_keys {
        selection.click(*key, &data.row_keys, false, true);
    }

    let targets = selection.mutation_targets(&data);

    assert_eq!(targets.len(), 2);
    assert_eq!(targets.get(&1), Some(&vec![10, 11]));
    assert_eq!(targets.get(&2), Some(&vec![20]));
    assert!(
        !targets.contains_key(&3),
        "legacy row must never be mutated"
    );
}

/// Changing `selection.rs:ordered_visible_indices` to ignore MoonDataTable's retained
/// `column_order` must put `id` before `coin` and fail the whole TSV assertion. Leaving tab or
/// newline characters inside a cell must split the pasted selection into extra cells or rows.
#[test]
fn clipboard_tsv_uses_visual_column_and_row_order_without_embedded_delimiters() {
    let _locale = crate::test_locale::force("en");
    let (cols, mut data) = fixture();
    data.rows[0][2] = Value::Text("left\tright\r\nnext".into());
    let mut selection = ReportSelection::default();
    selection.click(data.row_keys[2], &data.row_keys, false, false);
    selection.click(data.row_keys[0], &data.row_keys, false, true);
    let visible = HashSet::from(["id".to_string(), "coin".to_string(), "comment".to_string()]);
    let order = vec![
        SharedString::from("coin"),
        SharedString::from("comment"),
        SharedString::from("id"),
    ];
    let mut state = MoonDataTableState::new();
    state.column_order = order;
    let indices = ordered_visible_indices(&cols, &visible, &state);

    let copied = selected_tsv(
        &data,
        &cols,
        &indices,
        &selection,
        &moon_core::db::ReportAxis::identity_core_local(),
        &jiff::tz::TimeZone::UTC,
    );

    assert_eq!(
        copied,
        "coin\tcomment\tid\r\nAAA\tleft right next\t101\r\nCCC\tc\t103"
    );
}

/// Changing `selection.rs:row_keys` to key a legacy row by its visible index must fail this direct
/// identity assertion. A background sort would otherwise make an unchanged selection point at a
/// different historical trade.
#[test]
fn legacy_identity_uses_core_and_database_id() {
    let (_, data) = fixture();

    assert_eq!(
        data.row_keys[3],
        Some(ReportRowKey::Legacy {
            core_uid: 3,
            db_id: 77,
        })
    );
}

/// A refresh onto a replaced report database (new epoch) drops that core's selected rows, so a hide
/// can never carry the new epoch with ids picked under the old one; other cores keep theirs.
#[test]
fn a_refresh_onto_a_new_report_epoch_drops_that_cores_selection() {
    let keys = vec![
        Some(ReportRowKey::Replicated {
            core_uid: 1,
            rec_id: 42,
        }),
        Some(ReportRowKey::Replicated {
            core_uid: 2,
            rec_id: 42,
        }),
    ];
    let before = HashMap::from([(1, 5), (2, 9)]);
    let after = HashMap::from([(1, 6), (2, 9)]);
    let kept = super::keys_under_same_epoch(Some(&before), &keys, &after);
    assert_eq!(kept[0], None);
    assert_eq!(kept[1], keys[1]);
    assert_eq!(super::keys_under_same_epoch(None, &keys, &after), keys);
}

/// A refusal deselects only the refusing core's rows: dropping every core would cost the user an
/// unrelated selection, and keeping the core's legacy rows would leave half of what they picked
/// on that core selected after the report was told to change under it.
#[test]
fn a_refused_core_loses_its_rows_and_the_other_core_keeps_its_own() {
    let refused = [
        Some(ReportRowKey::Replicated {
            core_uid: 7,
            rec_id: 1,
        }),
        Some(ReportRowKey::Legacy {
            core_uid: 7,
            db_id: 2,
        }),
    ];
    let other = Some(ReportRowKey::Replicated {
        core_uid: 9,
        rec_id: 1,
    });
    let order = [refused[0], refused[1], other];
    let mut selection = ReportSelection::default();
    selection.select_all(&order);

    selection.drop_cores(&HashSet::from([7]));

    assert!(!selection.contains(refused[0]));
    assert!(!selection.contains(refused[1]));
    assert!(selection.contains(other));
    assert_eq!(selection.len(), 1);
}

/// Only a count that GREW names a core: an unchanged count must not deselect anything on every
/// report commit that runs the same comparison, and a count that fell is a recreated core, not a
/// refusal. A core the panel has not seen counts from zero, like the fresh session data it is —
/// including a core removed and added back between two looks, whose old count must not hide the
/// first refusals of the new one.
#[test]
fn only_a_grown_refusal_count_names_its_core() {
    // The panel's construction seeds the map with the counts it finds.
    let mut seen = HashMap::from([(7, 3), (9, 0)]);
    assert!(cores_with_new_rejections(&mut seen, [(7, 3), (9, 0)]).is_empty());

    // Core 11 was created after the panel: its one refusal is new.
    let moved = cores_with_new_rejections(&mut seen, [(7, 4), (9, 0), (11, 1)]);
    assert_eq!(moved, HashSet::from([7, 11]));
    assert!(cores_with_new_rejections(&mut seen, [(7, 4), (9, 0), (11, 1)]).is_empty());

    // A recreated core restarts at zero: a reset, not a refusal; it climbs from the new baseline.
    assert!(cores_with_new_rejections(&mut seen, [(7, 0), (9, 0), (11, 1)]).is_empty());
    let moved = cores_with_new_rejections(&mut seen, [(7, 1), (9, 0), (11, 1)]);
    assert_eq!(moved, HashSet::from([7]));

    // Core 11 leaves, comes back with a fresh count, and refuses once before the panel looks:
    // its old count of 1 is forgotten, so the refusal is not mistaken for no change.
    assert!(cores_with_new_rejections(&mut seen, [(7, 1), (9, 0)]).is_empty());
    let moved = cores_with_new_rejections(&mut seen, [(7, 1), (9, 0), (11, 1)]);
    assert_eq!(moved, HashSet::from([11]));
}
