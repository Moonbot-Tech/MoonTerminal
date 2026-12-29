//! Regressions for the asynchronous export picker and Report row actions.

use super::{
    ReportExportScopeIdentity, ReportRowKey, ReportSelection, RowMenuKind,
    report_export_scope_is_current, row_menu_kind, select_context_row,
};
use crate::workspace::{RetainedCoreScope, resolve_group_scope};
use moon_core::config::WorkspaceMode;

/// A selection crossing a syncing core must not be sent in part or ask for a new selection.
#[test]
fn report_hide_and_restore_require_every_selected_checkpoint() {
    let targets = [(1, vec![10]), (2, vec![20])].into();
    let mut epochs = std::collections::HashMap::from([(1, -7)]);
    for missing in [None, Some(0)] {
        if let Some(epoch) = missing {
            epochs.insert(2, epoch);
        }
        assert_eq!(
            super::selection_sync_error(&targets, &epochs),
            Some("report.selection.syncing")
        );
    }
    epochs.insert(2, 8);
    assert_eq!(super::selection_sync_error(&targets, &epochs), None);
}

/// A stable replicated row key for selection tests.
fn row_key(rec_id: i64) -> ReportRowKey {
    ReportRowKey::Replicated {
        core_uid: 7,
        rec_id,
    }
}

/// Collapsing every right-click would discard the other rows of an existing selection.
#[test]
fn right_click_inside_multi_selection_opens_multi() {
    let first = row_key(1);
    let second = row_key(2);
    let mut selection = ReportSelection::default();
    selection.select_all(&[Some(first), Some(second)]);

    assert_eq!(row_menu_kind(&selection, second), RowMenuKind::Multi);
    assert_eq!(
        selection.in_order(&[Some(first), Some(second)]),
        [first, second]
    );
}

/// Reusing the multi menu outside the selection would act on trades away from the pointer.
#[test]
fn right_click_outside_collapses_to_row() {
    let clicked = row_key(3);
    let mut selection = ReportSelection::default();
    selection.select_all(&[Some(row_key(1)), Some(row_key(2))]);

    assert_eq!(row_menu_kind(&selection, clicked), RowMenuKind::Single);
    select_context_row(&mut selection, Some(clicked));
    assert_eq!(selection.len(), 1);
    assert!(selection.contains(Some(clicked)));
}

/// A group's semantic mode and membership protect its export without observing other groups.
///
/// Mutation: compare only whether either core list is nonempty. A destination chosen for core 7
/// could then export core 9 after Auto navigation.
#[test]
fn stale_group_export_scope_is_rejected_after_path_selection() {
    let requested = ReportExportScopeIdentity {
        workspace_scope: Some(resolve_group_scope(
            WorkspaceMode::Classic,
            None,
            &[7],
            RetainedCoreScope::All,
        )),
        core_ids: vec![7],
    };

    assert!(report_export_scope_is_current(&requested, &requested));
    assert!(!report_export_scope_is_current(
        &requested,
        &ReportExportScopeIdentity {
            workspace_scope: Some(resolve_group_scope(
                WorkspaceMode::AutoTrading,
                Some(7),
                &[7],
                RetainedCoreScope::All
            )),
            core_ids: vec![7],
        }
    ));
    assert!(!report_export_scope_is_current(
        &requested,
        &ReportExportScopeIdentity {
            workspace_scope: requested.workspace_scope.clone(),
            core_ids: vec![9],
        }
    ));

    let standalone = ReportExportScopeIdentity {
        workspace_scope: None,
        core_ids: vec![7],
    };
    assert!(report_export_scope_is_current(&standalone, &standalone));
    assert!(!report_export_scope_is_current(
        &standalone,
        &ReportExportScopeIdentity {
            workspace_scope: None,
            core_ids: vec![9],
        }
    ));
}

/// Capture the parameters once but recheck ownership after the picker returns.
#[test]
fn export_freezes_the_filter_and_rechecks_its_scope() {
    let source = include_str!("../actions.rs");
    let export = source
        .split_once("pub(super) fn export_report(")
        .expect("Report export action must exist")
        .1;
    let awaited = export
        .find("rx.await")
        .expect("path picker must be awaited");
    let live_update = export
        .find("this.update(cx, |this, cx|")
        .expect("panel must be re-read after the picker");
    let identity = export
        .find("report_export_scope_is_current(&requested_scope, &current_scope)")
        .expect("live scope identity must be validated");
    let filter = export
        .find("self.filter(cx)")
        .expect("filter must be captured");
    let run = export
        .find("export::run(")
        .expect("export must remain reachable");

    assert!(filter < awaited && awaited < live_update && live_update < identity && identity < run);
}

/// Removing the live authority pass from `actions.rs:mutate_report_selection` must fail: a menu
/// retained across an Auto rail switch could delete or restore rows on the previous core.
#[test]
fn delete_and_restore_revalidate_every_target_before_dispatch() {
    let source = include_str!("../actions.rs");
    let action = source
        .split_once("pub(super) fn mutate_report_selection(")
        .expect("Report delete/restore action must exist")
        .1;
    let authority = action
        .find("targets.iter().any(|(core_uid, _)|")
        .expect("all captured targets must be checked atomically");
    let guard = action
        .find("workspace_action_allows_core(workspace_group.as_deref(), *core_uid)")
        .expect("group Report must use the live workspace authority");
    let dispatch = action
        .find("set_report_rows_deleted_ids(core_uid, epoch, deleted, rec_ids)")
        .expect("delete/restore dispatch must remain present");
    assert!(authority < guard && guard < dispatch);
}

/// A row on one core must still offer the entire copy's scope to the blacklist menu.
#[test]
fn table_copy_report_ban_recipients() {
    use crate::panels::common::tests::{instance, with_panel};
    use gpui::AppContext as _;
    with_panel(
        concat!(module_path!(), "::table_copy_report_ban_recipients"),
        |t| {
            let panel = t.step(|b, w, cx| {
                cx.new(|cx| {
                    let mut p = super::ReportPanel::new(b.clone(), "UNIT_01".into(), w, cx);
                    p.set_block(instance("Report~ab12"), cx);
                    p
                })
            });
            for (cores, expected) in [
                (serde_json::json!({"uids":[1]}), vec![1]),
                (serde_json::json!("all"), vec![1, 2, 3]),
            ] {
                t.publish(
                    "Report~ab12",
                    serde_json::json!({"settings":{"kind":"report","table":{"cores":cores}}}),
                );
                panel.update(&mut t.app, |p, cx| {
                    p.cols = std::rc::Rc::new(vec!["coin".into()]);
                    super::super::tests::publish_row(p, cx);
                    let menu = p.row_menu_context(0, None, cx).expect("published row");
                    assert_eq!(menu.core, 1);
                    assert_eq!(menu.selected_cores, expected);
                });
            }
        },
    );
}

/// Local history may have the same numeric id as a replicated deal on the same core.
#[test]
fn published_deal_uses_replica_identity_and_measured_clock() {
    use moon_core::db::{OffsetSegment, ReportAxis};
    use rusqlite::types::Value;
    let axis = ReportAxis::from_measured(
        [(
            7,
            vec![OffsetSegment {
                from_utc: 1,
                offset_secs: 3600,
            }],
        )]
        .into(),
        jiff::tz::TimeZone::UTC,
    );
    let columns = ["buydate", "closedate", "taskid", "reportuid", "isshort"].map(String::from);
    let values = [
        Value::Integer(7200),
        Value::Integer(7300),
        Value::Text("71".into()),
        Value::Integer(21),
        Value::Integer(1),
    ];
    for (key, expected) in [
        (row_key(82), Some(82)),
        (
            ReportRowKey::Legacy {
                core_uid: 7,
                db_id: 82,
            },
            None,
        ),
    ] {
        let detail = super::published_details(&columns, &values, 7, Some(key), &axis);
        let opened = crate::trade_window::open_record::RecordKey::Published(82, detail)
            .details()
            .unwrap();
        assert_eq!((opened.newrecid, opened.task), (expected, Some(71)));
        assert_eq!(detail.newrecid, expected);
        assert_eq!(
            (detail.task, detail.report_uid, detail.short),
            (Some(71), Some(21), Some(true))
        );
        assert_eq!(
            (detail.opened, detail.closed, detail.offset_secs),
            (Some(3_600_000), Some(3_700_000), Some(3600))
        );
    }
    let mut invalid = values;
    invalid[4] = Value::Integer(-1);
    let raw = super::published_details(&columns, &invalid, 7, None, &ReportAxis::default());
    assert_eq!(
        (raw.opened, raw.closed, raw.offset_secs, raw.short),
        (Some(7_200_000), Some(7_300_000), None, None)
    );
    let zero = ReportAxis::from_measured(
        [(
            7,
            vec![OffsetSegment {
                from_utc: 1,
                offset_secs: 0,
            }],
        )]
        .into(),
        jiff::tz::TimeZone::UTC,
    );
    let measured = super::published_details(&columns, &invalid, 7, None, &zero);
    assert_eq!(
        (measured.opened, measured.closed, measured.offset_secs),
        (Some(7_200_000), Some(7_300_000), Some(0))
    );
}
