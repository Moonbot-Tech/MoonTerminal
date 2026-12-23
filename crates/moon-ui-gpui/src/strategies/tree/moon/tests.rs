//! Execution-time workspace guards for strategy-tree controls.

use moon_core::feed::ExchangeId;
use moon_core::session::CoreId;
use moon_core::venue::CoreVenue;

use super::{
    CountValue, EnginePill, FolderFill, NodeData, RowCounts, ToggleTarget, disclosure_caret_shift,
    disclosure_caret_x, drop_dest, heading_chrome, id_exchange, tree_row_indent,
};

/// Hiding empty folders during search would lose both a matching empty folder and an empty child
/// of a matching populated folder; omitting `ensure_folder` would lose their ancestor headings.
#[test]
fn search_keeps_matching_empty_and_nested_folder_subtrees() {
    use crate::strategies::filter::StrategyFilter;
    use crate::strategies::logic::{build_node, ensure_folder};
    let rows = [
        ordering_row(1, "Root/Needle/Child"),
        ordering_row(2, "Other"),
    ];
    let filter = StrategyFilter {
        search: "needle".into(),
        ..Default::default()
    }
    .prepare();
    let paths = [
        "Empty Needle",
        "Root/Needle/Empty",
        "Other Empty",
        "Root/Needle",
    ];
    let empty = super::build::retained_empty_folder_paths(
        paths
            .into_iter()
            .map(moon_core::feed::strategy_path::split_path),
        &rows,
        &filter,
    );
    assert_eq!(
        empty,
        vec![
            vec!["Empty Needle".to_string()],
            vec!["Root".into(), "Needle".into(), "Empty".into()]
        ]
    );
    let mut node = build_node(rows.iter().filter(|r| filter.matches(r)));
    for path in &empty {
        ensure_folder(&mut node, path);
    }
    let root_names: Vec<_> = node.children().map(|(name, _)| name).collect();
    assert_eq!(root_names, ["Root", "Empty Needle"]);
    let root = node.children().find(|(name, _)| *name == "Root").unwrap().1;
    let needle = root
        .children()
        .find(|(name, _)| *name == "Needle")
        .unwrap()
        .1;
    assert_eq!(
        needle.children().map(|(name, _)| name).collect::<Vec<_>>(),
        ["Child", "Empty"]
    );
    let child = needle
        .children()
        .find(|(name, _)| *name == "Child")
        .unwrap()
        .1;
    assert_eq!(
        child.strategies.iter().map(|r| r.id).collect::<Vec<_>>(),
        [1]
    );
}

/// A folder-only core must remain searchable without a strategy providing its parent chain.
#[test]
fn an_empty_core_keeps_folder_query_matches() {
    use crate::strategies::filter::StrategyFilter;
    use moon_core::feed::strategy_path::split_path;
    for (query, expected) in [
        ("fast wave", true),
        ("slow, WAVE", true),
        ("wave !fast", false),
        ("wave !slow", true),
        ("fast missing", false),
    ] {
        let filter = StrategyFilter {
            search: query.into(),
            ..Default::default()
        }
        .prepare();
        let empty = super::build::retained_empty_folder_paths(
            [split_path("Root/Fast Wave/Empty")].into_iter(),
            &[],
            &filter,
        );
        assert_eq!(!empty.is_empty(), expected, "query={query}");
    }
}

/// Expanding an exclusion-only folder query would reveal empty folders and revive excluded rows.
#[test]
fn an_exclusion_only_query_keeps_empty_folders_hidden() {
    use crate::strategies::filter::StrategyFilter;
    use moon_core::feed::strategy_path::split_path;
    let filter = StrategyFilter {
        search: "!test".into(),
        ..Default::default()
    }
    .prepare();
    let empty = super::build::retained_empty_folder_paths(
        [split_path("Production"), split_path("Test")].into_iter(),
        &[],
        &filter,
    );
    assert!(empty.is_empty());
    let mut excluded = ordering_row(1, "Production");
    excluded.name = "Test Strategy".into();
    let mut retained = ordering_row(2, "Test");
    retained.name = "Live Strategy".into();
    assert!(!filter.matches(&excluded));
    assert!(filter.matches(&retained));
}

/// Minimal row fixture for sibling ordering, with a folder path independent of its id.
fn ordering_row(id: u64, path: &str) -> moon_core::feed::StrategyRow {
    moon_core::feed::StrategyRow {
        id,
        name: id.to_string(),
        kind: "Long".into(),
        kind_ordinal: 1,
        folder_path: path.into(),
        last_edit_ms: 0,
        active: Some(false),
        checked: false,
        is_short: false,
        fields: Vec::new(),
    }
}

/// Rendering folders before loose strategies would hide a successful folder move on screen.
/// Ranking a folder from only its visible rows would also reorder it when its first row is hidden.
#[test]
fn folder_and_loose_strategy_siblings_follow_the_complete_order() {
    use crate::strategies::filter::StrategyFilter;
    use crate::strategies::logic::{FolderCounts, build_node, ensure_folder};
    use std::collections::HashMap;

    let rows = [
        ordering_row(1, ""),
        ordering_row(2, "F/Deep"),
        ordering_row(3, ""),
        ordering_row(4, "F"),
        ordering_row(5, "G"),
    ];
    let mut node = build_node(rows.iter().filter(|row| row.id != 2));
    ensure_folder(&mut node, &["Empty".into()]);
    let filter = StrategyFilter::default().prepare();
    let mut counts = FolderCounts::default();
    let mut ranks = HashMap::new();
    for (at, row) in rows.iter().enumerate() {
        counts.add(row, &filter, at);
        ranks.insert(row.id, at);
    }
    let labels: Vec<_> = super::ordered_siblings(&node, "", &counts, &ranks)
        .into_iter()
        .map(|sibling| match sibling {
            super::OrderedSibling::Folder { path, .. } => path,
            super::OrderedSibling::Strategy(row) => row.id.to_string(),
        })
        .collect();
    assert_eq!(labels, ["1", "F", "3", "G", "Empty"]);
}

/// Removing the folder icon or trusting stale expansion on an empty folder hides its identity
/// or advertises nonexistent children; both locally-created and core-confirmed folders count.
#[test]
fn empty_folders_keep_an_icon_without_a_disclosure() {
    let target = ToggleTarget::Folder(7, vec!["desk".into()]);
    for fill in [FolderFill::EmptyLocal, FolderFill::EmptyOnCore] {
        for expanded in [false, true] {
            assert_eq!(
                heading_chrome(&target, fill, expanded),
                (Some("icons/folder-closed.svg"), None)
            );
        }
    }
}

/// Freezing the icon pose would misidentify an open folder; marking every heading as a folder
/// would also change core and Deleted chrome outside the folder-row requirement.
#[test]
fn populated_folder_icons_follow_their_disclosure_pose() {
    let folder = ToggleTarget::Folder(7, vec!["desk".into()]);
    for (expanded, path) in [
        (false, "icons/folder-closed.svg"),
        (true, "icons/folder-open.svg"),
    ] {
        assert_eq!(
            heading_chrome(&folder, FolderFill::Populated, expanded),
            (Some(path), Some(expanded))
        );
        for target in [ToggleTarget::Core(7), ToggleTarget::Deleted(7)] {
            assert_eq!(
                heading_chrome(&target, FolderFill::Populated, expanded),
                (None, Some(expanded))
            );
        }
    }
}

/// Compile-time source used to ensure the checkbox producer retains its action guard.
const SRC: &str = concat!(
    include_str!("../moon.rs"),
    include_str!("../moon/geometry.rs"),
    include_str!("../moon/node.rs"),
    include_str!("../moon/build.rs"),
    include_str!("../moon/shape.rs"),
    include_str!("../moon/callbacks.rs"),
    include_str!("../moon/rows.rs"),
    include_str!("../moon/counts.rs"),
    include_str!("../moon/headings.rs"),
    include_str!("../moon/strategy_row.rs"),
);

/// Issue #689: pulling a folder caret left by the disclosure box stacks it on its
/// core, because that box and the indent step are both 12 design units. A larger
/// text step used to slide the folder caret even further left. Restoring that
/// pull makes every expanded folder read as the same column as its core.
#[test]
fn folder_caret_sits_one_indent_step_right_of_its_parent() {
    // Oracle is the row inset the tree already shipped (6 + 12 per level), not
    // the caret helper's own constants. UI zoom multiplies this design-unit x
    // once in `render_row` / `core_folder_row`, so a uniform scale cannot close
    // the gap.
    const INSET: f32 = 6.0;
    const STEP: f32 = 12.0;
    let steps = [0.0_f32, 1.0, 4.0];
    for depth in 0..6u32 {
        for step in steps {
            for icon in [false, true] {
                let caret = disclosure_caret_x(depth as f32, icon, step);
                assert_eq!(caret, INSET + STEP * depth as f32);
                assert_eq!(caret, disclosure_caret_x(depth as f32, !icon, 0.0));
            }
            let parent = disclosure_caret_x(depth as f32, false, step);
            let folder = disclosure_caret_x(depth as f32 + 1.0, true, step);
            assert_eq!(folder - parent, STEP);
            // The reported column: indent step minus the disclosure box and the
            // text step. That difference is zero at the default text size.
            let stacked = STEP - (crate::design::DISCLOSURE_BOX + step);
            assert_ne!(folder - parent, stacked);
        }
    }
    assert_eq!(tree_row_indent(0.0), INSET);
    assert_eq!(tree_row_indent(3.0), INSET + STEP * 3.0);
    assert_eq!(disclosure_caret_shift(true, 4.0), 0.0);
    assert_eq!(disclosure_caret_shift(false, 0.0), 0.0);
}

/// `core_folder_row` must place the glyph with `disclosure_caret_shift`. Putting
/// the caret back at the left of the previous indent stacks folder carets on
/// the core again, and the geometry test above would stay green.
#[test]
fn core_folder_row_places_the_caret_with_the_geometry_helper() {
    let start = SRC
        .find("fn core_folder_row(")
        .expect("core_folder_row must exist");
    let body = &SRC[start..];
    assert!(
        body.contains("disclosure_caret_shift(folder_icon.is_some(), step)"),
        "the folder caret must use the geometry helper"
    );
    assert!(
        body.contains(".when_some(folder_icon,"),
        "the folder mark must sit outside the caret slot"
    );
    assert!(
        !body.contains("-edge"),
        "subtracting the disclosure box from the caret cancels the indent step"
    );
}

/// Removing the visibility guard from `tree/moon.rs` checkbox `on_change` would let a stale
/// callback stage a hidden core after switching the owning Auto workspace.
#[test]
fn stale_checkbox_callback_cannot_stage_a_hidden_core() {
    let start = SRC
        .find(".on_change(move |ch: &bool")
        .expect("strategy checkbox handler must exist");
    let handler = &SRC[start..];
    let staged_write = handler
        .find("let before = this.staged")
        .expect("strategy checkbox must still stage an edit");
    let guard = handler
        .find("strategy_core_is_visible(this.workspace_cores.as_deref(), key.0)")
        .expect("strategy checkbox must validate the current workspace at dispatch");

    assert!(
        guard < staged_write,
        "the workspace guard must execute before any retained staging mutation"
    );
}

/// Build a venue with independently controlled identity and display metadata.
fn venue(code: u8, id_dex: u32, dex: &str, reported: &str) -> CoreVenue {
    CoreVenue {
        id: ExchangeId { code, dex: id_dex },
        dex: dex.to_string(),
        reported: reported.to_string(),
    }
}

/// `tree/moon.rs:id_exchange`: deriving the node ID from a reported caption would reset expansion
/// when only wire spelling changes and could merge two HIP-3 exchanges that share a caption.
#[test]
fn exchange_node_ids_follow_identity_and_have_one_unknown_value() {
    let first = venue(9, 17, "alpha", "First caption");
    let renamed = venue(9, 17, "beta", "Second caption");
    let other_code = venue(10, 17, "alpha", "First caption");
    let other_dex = venue(9, 18, "alpha", "First caption");

    assert_eq!(id_exchange(Some(&first)), id_exchange(Some(&renamed)));
    assert_ne!(id_exchange(Some(&first)), id_exchange(Some(&other_code)));
    assert_ne!(id_exchange(Some(&first)), id_exchange(Some(&other_dex)));
    assert_eq!(id_exchange(None), id_exchange(None));
    assert_eq!(id_exchange(None).as_ref(), "x:unknown");
}

/// Core row used as a live drop destination in `drop_dest` assertions.
fn core_node(core: CoreId) -> NodeData {
    NodeData::Core {
        core,
        label: "core".into(),
        active: None,
        total: 0,
        open_orders: 0,
        selected: false,
        checked: false,
        engine: None,
        ram_saver: false,
        keys: None,
    }
}

/// Folder row with the given path segments; must remain a live drop destination.
fn folder_node(core: CoreId, path: &[&str]) -> NodeData {
    NodeData::Folder {
        fill: super::FolderFill::Populated,
        core,
        path: path.iter().map(|p| (*p).to_string()).collect(),
        label: "folder".into(),
        active: None,
        total: 0,
        selected: false,
        checked: false,
        engine: None,
    }
}

/// Strategy row that `drop_dest` must reject so a drop never targets another strategy.
fn strategy_node(core: CoreId) -> NodeData {
    NodeData::Strategy {
        core,
        id: 9,
        name: "row".into(),
        kind: "Demo".into(),
        open_orders: 0,
        server_checked: false,
        staged: None,
        active: None,
        highlighted: false,
        is_short: false,
        cut: false,
        drag_ids: None,
        keys: None,
    }
}

/// Confinement must not strip folder or core drop targets. Changing the Folder arm to `None`
/// would make same-core moves and cross-core copies onto a folder silently fail.
#[test]
fn drop_dest_keeps_folder_and_core_targets() {
    assert_eq!(drop_dest(&core_node(7)), Some((7, Vec::new())));
    assert_eq!(
        drop_dest(&folder_node(7, &["desk", "live"])),
        Some((7, vec!["desk".into(), "live".into()]))
    );
    assert_eq!(
        drop_dest(&NodeData::Exchange {
            label: "ex".into(),
            logo: None,
        }),
        None
    );
    assert_eq!(drop_dest(&strategy_node(7)), None);
    assert_eq!(
        drop_dest(&NodeData::DeletedFolder { core: 7, count: 1 }),
        None
    );
    assert_eq!(
        drop_dest(&NodeData::DeletedStrategy {
            core: 7,
            id: 1,
            name: "gone".into(),
            kind: "Demo".into(),
            is_short: false,
            highlighted: false,
        }),
        None
    );
}

/// Preview closures must pass origin window and live tree bounds into both chip constructors.
/// Both payloads are confined while FolderDrag payload construction stays `core` + `path` only.
#[test]
fn preview_closures_wire_drag_chip_confinement() {
    let strat = SRC
        .find("// ── DnD: strategies")
        .expect("StratDrag wiring must exist");
    let folder = SRC
        .find(".draggable::<FolderDrag, DragChip")
        .expect("FolderDrag draggable must exist");
    let strat_preview = &SRC[strat..folder];
    let folder_preview = &SRC[folder..];
    assert!(
        strat_preview.contains("origin_window,"),
        "StratDrag payload must carry the originating window"
    );
    assert!(
        strat_preview.contains("window.window_handle().window_id()"),
        "StratDrag must capture the originating window from the row decorator"
    );
    assert!(
        strat_preview.contains("stop_when_outside: true"),
        "StratDrag must cancel when the chip would paint outside the tree"
    );
    assert!(
        !strat_preview.contains(".draggable::<StratDrag"),
        "StratDrag must not go through Tree::draggable, which cannot capture Window"
    );
    assert!(
        folder_preview.contains("window.window_handle().window_id()"),
        "FolderDrag preview must compile the shared DragChip origin field"
    );
    assert!(
        folder_preview.contains("stop_when_outside: true"),
        "FolderDrag must cancel when its global preview leaves the origin tree"
    );
    assert!(
        folder_preview.contains("path: path.clone()"),
        "FolderDrag payload must remain core + path"
    );
}

/// `tree/moon/counts.rs::RowCounts::subtree`: dropping the open-orders tooltip clause would leave the
/// displayed "N ord." count unexplained, so users could no longer tell what the second counter means.
#[test]
fn subtree_tooltip_names_counts_and_open_orders_when_present() {
    let _locale = crate::test_locale::force("en");
    let with_orders = RowCounts::subtree(Some(1), 2, Some(3), None);
    let counts_tip = rust_i18n::t!("strat.tree_counts_tip_running").to_string();
    let orders_tip = rust_i18n::t!("strat.tree_open_orders_tip").to_string();
    assert!(with_orders.tip.to_string().contains(&counts_tip));
    assert!(with_orders.tip.to_string().contains(&orders_tip));

    let without_orders = RowCounts::subtree(Some(1), 2, Some(0), None);
    assert_eq!(without_orders.tip.to_string(), counts_tip);
    assert_eq!(without_orders.orders, CountValue::Dash);
}

/// A populated folder needs its denominator and must leave the core-only orders cells blank.
#[test]
fn subtree_counts_keep_running_total_and_orders_in_separate_cells() {
    let _locale = crate::test_locale::force("en");
    let core = RowCounts::subtree(Some(54), 57, Some(50), Some(true));
    assert_eq!(core.on, CountValue::Number(54));
    assert_eq!(core.total, Some(57));
    assert_eq!(core.orders, CountValue::Number(50));
    let folder = RowCounts::subtree(Some(3), 4, None, Some(true));
    assert_eq!(folder.on, CountValue::Number(3));
    assert_eq!(folder.total, Some(4));
    assert_eq!(folder.orders, CountValue::Blank);
    let empty_folder = RowCounts::empty_folder(None);
    assert_eq!(empty_folder.on, CountValue::Blank);
    assert_eq!(empty_folder.total, None);
    assert_eq!(empty_folder.orders, CountValue::Blank);
    // A stopped engine runs nothing, whatever is ticked.
    let stopped = RowCounts::subtree(Some(0), 38, Some(0), Some(false));
    assert_eq!(stopped.on, CountValue::Number(0));
    assert_eq!(stopped.total, Some(38));
    assert_eq!(stopped.orders, CountValue::Dash);
}

/// `EnginePill::from_engine`: the pill must follow the CONFIRMED engine state only; an
/// unconfirmed core claiming "running" would tell the operator strategies trade when they may not.
#[test]
fn engine_pill_claims_nothing_for_an_unconfirmed_core() {
    assert_eq!(EnginePill::from_engine(Some(true)), EnginePill::Running);
    assert_eq!(EnginePill::from_engine(Some(false)), EnginePill::Stopped);
    assert_eq!(EnginePill::from_engine(None), EnginePill::Unknown);
    assert!(EnginePill::Unknown.label().is_empty());
}

/// Only a core that REPORTED its engine stopped moves into the Stopped section; running and
/// unconfirmed cores stay with the rest, and both halves keep canonical order.
#[test]
fn the_stopped_partition_moves_only_reported_stops() {
    let (stopped, others) = super::build::partition_stopped(
        [Some(true), Some(false), None, Some(false), Some(true)].into_iter(),
    );
    assert_eq!(stopped, vec![1, 3]);
    assert_eq!(others, vec![0, 2, 4]);
    let (stopped, others) = super::build::partition_stopped(std::iter::empty());
    assert!(stopped.is_empty() && others.is_empty());
}

/// Layout of counted headings in every shipped locale.
mod core_row_layout {
    use gpui::prelude::FluentBuilder;
    use gpui::{
        Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Styled,
        VisualTestContext, Window, div, px,
    };
    use moon_core::config::{Language, UiThemeMode};
    use moon_ui::MoonTheme;

    use super::super::{
        COMPACT_TREE_W, EnginePill, HEADING_RUN_SLOTS, HeadingColumns, RowCounts, compact_headings,
        engine_pill, heading_caption, heading_row, hide_compact_badge, tree_field_inline_padding,
        tree_row_indent,
    };
    use crate::controls::{compact_badge::compact_badge, core_run::reserved_cell};
    use crate::design;

    /// Rows exercising different widths, indentation, status and a reserved run control.
    #[derive(Clone, Copy, Debug)]
    enum Heading {
        CoreWide,
        CoreShort,
        Folder,
        Deleted,
        Stopped,
    }

    /// Mount the production heading geometry and widgets with synthetic row data.
    struct Host {
        heading: Heading,
        width: f32,
        name: String,
        layout: gpui::TextLayout,
    }

    impl Render for Host {
        /// Retain the shaped caption so the test can read the text that survived truncation.
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let step = 0.0;
            let columns = HeadingColumns::measure(
                [(Some(999), 999, 99), (Some(0), 8, 0)].into_iter(),
                [1024, 2].into_iter(),
                step,
                window,
                cx,
            );
            let (depth, counts, pill) = match self.heading {
                Heading::CoreWide => (
                    1.,
                    RowCounts::subtree(Some(999), 999, Some(99), Some(true)),
                    Some(EnginePill::Running),
                ),
                Heading::CoreShort => (
                    1.,
                    RowCounts::subtree(Some(0), 8, Some(0), Some(false)),
                    Some(EnginePill::Stopped),
                ),
                Heading::Folder => (2., RowCounts::subtree(Some(6), 16, None, Some(true)), None),
                Heading::Deleted => (2., RowCounts::deleted(1024), None),
                Heading::Stopped => (0., RowCounts::single(2), None),
            };
            let compact = compact_headings(self.width);
            let name = gpui::StyledText::new(self.name.clone());
            self.layout = name.layout().clone();
            let edge = design::ui_px(cx, design::DISCLOSURE_BOX);
            div()
                .w(px(self.width))
                .border_r_1()
                .px(tree_field_inline_padding(self.width))
                .child(
                    heading_row(design::ui_px(cx, tree_row_indent(depth)), compact, step, cx)
                        .debug_selector(|| "heading-row".into())
                        .child(super::super::disclosure_slot(edge, compact, cx))
                        .when(!matches!(self.heading, Heading::Stopped), |row| {
                            row.child(super::super::checks::bulk_check_slot(&"fixture".into()))
                        })
                        .when(matches!(self.heading, Heading::Folder), |row| {
                            row.child(div().flex_none().size(edge).when(compact, |slot| {
                                slot.mx(design::ui_px(
                                    cx,
                                    super::super::HEADING_GAP - super::super::COMPACT_HEADING_GAP,
                                ))
                            }))
                        })
                        .when_some(pill, |row, pill| {
                            row.child(
                                div()
                                    .debug_selector(|| "heading-pill".into())
                                    .flex_none()
                                    .child(engine_pill(pill, &columns, compact, step, cx)),
                            )
                        })
                        .child(
                            if pill.is_some() {
                                super::super::core_caption(0, 600.0, step, cx).child(name)
                            } else {
                                heading_caption(self.name.clone(), 0, 600.0, step, cx)
                            }
                            .debug_selector(|| "heading-name".into()),
                        )
                        // Both core fixtures have the badge enabled, including at the tight widths.
                        .when(pill.is_some() && !hide_compact_badge(self.width), |row| {
                            row.child(
                                div()
                                    .debug_selector(|| "heading-badge".into())
                                    .flex_none()
                                    .child(compact_badge("fixture-compact", cx)),
                            )
                        })
                        .child(
                            columns
                                .render(&counts, compact, step, cx)
                                .debug_selector(|| "heading-counts".into()),
                        )
                        .child(
                            div()
                                .debug_selector(|| "heading-run".into())
                                .flex_none()
                                .children(reserved_cell(HEADING_RUN_SLOTS, cx)),
                        ),
                )
        }
    }

    /// Allow GPUI's final pixel rounding when comparing adjacent boxes.
    fn before(left: Bounds<Pixels>, right: Bounds<Pixels>) -> bool {
        left.right() <= right.origin.x + px(0.5)
    }

    /// The trigger variant uses a summary instead of the normal count columns.
    struct TriggerHeading(bool);

    impl Render for TriggerHeading {
        /// Reuse the tree's actual key summary and reserved run-control slot.
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            use super::super::trigger_caption;
            use crate::strategies::triggers::chips;
            use moon_core::feed::trigger_keys::CoreKeys;
            let width = f32::from(window.viewport_size().width);
            let compact = compact_headings(width);
            let columns = HeadingColumns::measure(
                [(Some(1), 1, 0)].into_iter(),
                std::iter::empty(),
                0.0,
                window,
                cx,
            );
            let mut summary = CoreKeys::default().summary();
            if self.0 {
                summary.keys = 9;
                summary.strategies = 20;
            }
            let caption =
                super::super::core_caption(0, 600.0, 0.0, cx).child("A long core name ".repeat(6));
            div()
                .size_full()
                .border_r_1()
                .px(tree_field_inline_padding(width))
                .child(
                    heading_row(design::ui_px(cx, tree_row_indent(1.0)), compact, 0.0, cx)
                        .child(super::super::disclosure_slot(
                            design::ui_px(cx, design::DISCLOSURE_BOX),
                            compact,
                            cx,
                        ))
                        .child(super::super::checks::bulk_check_slot(
                            &"trigger-test".into(),
                        ))
                        .child(engine_pill(EnginePill::Running, &columns, compact, 0.0, cx))
                        .child(
                            trigger_caption(caption).debug_selector(|| "trigger-test-name".into()),
                        )
                        .child(chips::core_summary("trigger-test", summary, 0.0, cx))
                        .child(
                            div()
                                .flex_none()
                                .debug_selector(|| "trigger-test-run".into())
                                .children(reserved_cell(HEADING_RUN_SLOTS, cx)),
                        ),
                )
        }
    }

    /// Long trigger names used to push the run button outside the tree, including
    /// when the summary was just a translated “no keys” caption.
    #[gpui::test]
    fn trigger_headings_keep_the_run_button_in_bounds(cx: &mut gpui::TestAppContext) {
        let _locale = crate::test_locale::force("ru");
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
                app,
            )
        });
        for width in [240.0, 443.0, 700.0] {
            for keys in [false, true] {
                let window =
                    cx.open_window(gpui::size(px(width), px(60.0)), |_, _| TriggerHeading(keys));
                let mut visual = VisualTestContext::from_window(window.into(), cx);
                visual.update(|window, app| {
                    let _ = window.draw(app);
                });
                let name = visual.debug_bounds("trigger-test-name").expect("caption");
                let button = visual.debug_bounds("trigger-test-run").expect("run cell");
                assert!(name.size.width >= px(40.0) && before(name, button));
                assert!(button.right() <= px(width), "{keys}: {button:?} in {width}");
                visual.update(|window, _| window.remove_window());
            }
        }
    }

    /// End clipping makes two otherwise identical core names indistinguishable.
    #[gpui::test]
    fn core_caption_preserves_the_identifying_tail(cx: &mut gpui::TestAppContext) {
        crate::test_locale::warm();
        cx.update(|app| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
                app,
            );
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for width in [240.0, 420.0] {
                for length in [25, 36] {
                    for tail in ["12", "32"] {
                        let name = format!("CORE_{}{tail}", "X".repeat(length - 7));
                        let window =
                            cx.open_window(gpui::size(px(width), px(120.0)), |_, _| Host {
                                heading: Heading::CoreWide,
                                width,
                                name,
                                layout: Default::default(),
                            });
                        let mut visual = VisualTestContext::from_window(window.into(), cx);
                        visual.update(|window, app| {
                            let _ = window.draw(app);
                        });
                        let shown =
                            cx.update(|app| window.read(app).expect("heading").layout.text());
                        assert!(
                            shown.starts_with('C') && shown.ends_with(tail),
                            "{width} {shown}"
                        );
                        if shown.len() < length {
                            assert!(shown.contains('…'));
                        }
                        visual.update(|window, _| window.remove_window());
                    }
                }
            }
        }
    }

    /// A width regression moves the column edges or crushes one heading into its neighbours.
    #[gpui::test]
    fn counted_headings_align_in_every_locale(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
                cx,
            );
        });
        for language in Language::ALL {
            let _locale = crate::test_locale::force(language.code());
            for width in [520.0, COMPACT_TREE_W, 340.0, 240.0] {
                let mut expected = None;
                let mut core_caption_x = None;
                for heading in [
                    Heading::CoreWide,
                    Heading::CoreShort,
                    Heading::Folder,
                    Heading::Deleted,
                    Heading::Stopped,
                ] {
                    let is_core = matches!(heading, Heading::CoreWide | Heading::CoreShort);
                    let is_folder = matches!(heading, Heading::Folder);
                    let window = cx.open_window(gpui::size(px(width), px(120.0)), |_, _| Host {
                        heading,
                        width,
                        name: "CORE_A with a long synthetic name".into(),
                        layout: Default::default(),
                    });
                    let mut visual = VisualTestContext::from_window(window.into(), cx);
                    for _ in 0..3 {
                        visual.update(|window, cx| {
                            let _ = window.draw(cx);
                        });
                    }
                    let at = format!("{} {heading:?} {width}px", language.code());
                    let mut get = |id: &'static str| {
                        visual
                            .debug_bounds(id)
                            .unwrap_or_else(|| panic!("{id} not laid out ({at})"))
                    };
                    let row = get("heading-row");
                    let name = get("heading-name");
                    let counts = get("heading-counts");
                    let run = get("heading-run");
                    let on = get("heading-on");
                    let mid = get("heading-mid");
                    let total = get("heading-total");
                    let post = get("heading-post");
                    let orders = get("heading-orders");
                    let unit = get("heading-orders-unit");
                    let edges = (
                        [on, mid, total, post, orders, unit]
                            .map(|cell| (cell.origin.x, cell.right())),
                        run.origin.x,
                    );
                    assert_eq!(
                        *expected.get_or_insert(edges),
                        edges,
                        "column edges moved ({at})"
                    );
                    assert!(
                        before(on, total) && before(total, orders),
                        "counter collision ({at})"
                    );
                    let mut cells = vec![name, counts, run];
                    let on_text = get("heading-on-text");
                    assert_eq!(
                        on_text.right(),
                        on.right(),
                        "on count lost right alignment ({at})"
                    );
                    if is_core || is_folder {
                        let mid_text = get("heading-mid-text");
                        let total_text = get("heading-total-text");
                        assert!(before(on_text, mid_text) && before(mid_text, total_text));
                        assert_eq!(
                            total_text.origin.x, total.origin.x,
                            "total lost left alignment ({at})"
                        );
                        assert!(
                            total_text.right() <= total.right(),
                            "total exceeded its measured cell ({at})"
                        );
                    }
                    if is_core {
                        let pill = get("heading-pill");
                        let orders_text = get("heading-orders-text");
                        assert_eq!(
                            orders_text.right(),
                            orders.right(),
                            "orders lost right alignment ({at})"
                        );
                        assert!(
                            on_text.origin.x >= on.origin.x
                                && orders_text.origin.x >= orders.origin.x,
                            "count text exceeded its measured cell ({at})"
                        );
                        assert!(
                            name.size.width >= px(40.0),
                            "caption narrowed to {:?} ({at})",
                            name.size.width
                        );
                        assert_eq!(
                            *core_caption_x.get_or_insert(name.origin.x),
                            name.origin.x,
                            "status pill moved the caption ({at})"
                        );
                        cells.insert(0, pill);
                        if matches!(width, 340.0 | 520.0) {
                            cells.insert(2, get("heading-badge"));
                        } else {
                            assert!(
                                visual.debug_bounds("heading-badge").is_none(),
                                "badge used the caption's room ({at})"
                            );
                        }
                    }
                    if is_folder {
                        assert!(
                            visual.debug_bounds("heading-orders-text").is_none(),
                            "folder drew orders ({at})"
                        );
                        assert!(
                            visual.debug_bounds("heading-orders-unit-text").is_none(),
                            "folder drew an order unit ({at})"
                        );
                        assert_eq!(
                            visual.debug_bounds("heading-post-text").is_some(),
                            !compact_headings(width) && language.code() != "zh",
                            "folder suffix visibility ({at})"
                        );
                    }
                    assert!(
                        cells.windows(2).all(|pair| before(pair[0], pair[1])),
                        "siblings overlap ({at})"
                    );
                    assert!(
                        cells.iter().all(|cell| cell.origin.x >= row.origin.x
                            && cell.right() <= row.right() + px(0.5)),
                        "row overflow ({at})"
                    );
                }
            }
        }
    }
}

use gpui::{AppContext as _, ParentElement as _, Styled as _};

/// Convert the production folder model into a fully expanded synthetic MoonTree forest.
fn scale_forest(
    store: &moon_core::session::CoreStore,
) -> (Vec<moon_ui::MoonTreeItem>, Vec<gpui::SharedString>, usize) {
    use crate::strategies::logic::{FolderNode, build_node};
    use moon_ui::MoonTreeItem;

    fn children(
        node: &FolderNode<'_>,
        core: u64,
        prefix: &str,
        expanded: &mut Vec<gpui::SharedString>,
        visited: &mut usize,
    ) -> Vec<MoonTreeItem> {
        let mut rows = Vec::new();
        for (name, child) in node.children() {
            let path = format!("{prefix}/{name}");
            let id = format!("core-{core}-folder-{path}");
            expanded.push(id.clone().into());
            rows.push(
                MoonTreeItem::new(id, name)
                    .folder(true)
                    .children(children(child, core, &path, expanded, visited)),
            );
        }
        rows.extend(node.strategies.iter().map(|row| {
            *visited += 1;
            MoonTreeItem::new(format!("core-{core}-strategy-{}", row.id), row.name.clone())
        }));
        rows
    }

    let mut forest = Vec::new();
    let mut expanded = Vec::new();
    let mut visited = 0;
    for core in 1..=20 {
        let data = store.core(core).expect("scale fixture core");
        let root = build_node(data.strategies.iter());
        let id = format!("core-{core}");
        expanded.push(id.clone().into());
        forest.push(
            MoonTreeItem::new(id, format!("CORE_{core:02}"))
                .folder(true)
                .children(children(&root, core, "", &mut expanded, &mut visited)),
        );
    }
    (forest, expanded, visited)
}

/// Minimal headless host for the real MoonTree flattening, virtualization, and draw path.
struct StrategyTreeBench {
    state: gpui::Entity<moon_ui::MoonTreeState>,
}

impl gpui::Render for StrategyTreeBench {
    /// Draw one synthetic tree row through MoonTree's custom renderer.
    fn render(
        &mut self,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .child(moon_ui::MoonTree::custom(&self.state, |entry, _, _, _| {
                gpui::div().child(entry.item().id().to_string())
            }))
    }
}

/// Open a headless tree fixture with the supplied forest already installed.
fn open_strategy_tree(
    cx: &mut gpui::TestAppContext,
    items: Vec<moon_ui::MoonTreeItem>,
    expanded: Vec<gpui::SharedString>,
) -> (
    gpui::WindowHandle<StrategyTreeBench>,
    gpui::VisualTestContext,
) {
    let window = cx.open_window(gpui::size(gpui::px(1_200.0), gpui::px(800.0)), |_, cx| {
        let state = cx.new(|cx| moon_ui::MoonTreeState::new(cx));
        state.update(cx, |state, cx| {
            state.set_items(items, cx);
            state.set_expanded(expanded, cx);
        });
        StrategyTreeBench { state }
    });
    let visual = gpui::VisualTestContext::from_window(window.into(), cx);
    (window, visual)
}

/// Time rules loading, a 20x100 folder build, and the first headless tree draw.
#[gpui::test]
#[ignore = "bench: S-smooth"]
fn bench_s_strategies_open_2k(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let store = crate::test_support::fixtures::core_store(20, 100, 0, 0, 0);
    crate::test_support::bench::measure(
        "bench_s_strategies_open_2k stimulus=cold_open_first_draw cores=20 strategies=2000 partial_(no_Backend_wiring)",
        3,
        || {
            let rules = crate::strategies::rules::Rules::load();
            let (items, expanded, visited) = scale_forest(&store);
            assert_eq!(visited, 2_000);
            let (_window, mut visual) = open_strategy_tree(cx, items, expanded);
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
            visual.update(|window, _| window.remove_window());
            (rules, visited)
        },
    );
}

/// Time warm tree frames and frames following a real CoreStore strategy revision.
#[gpui::test]
#[ignore = "bench: S-smooth"]
fn bench_s_strategies_render_tree(cx: &mut gpui::TestAppContext) {
    let _locale = crate::test_locale::force("en");
    cx.update(moon_ui::init);
    let mut store = crate::test_support::fixtures::core_store(20, 100, 0, 0, 0);
    let (items, expanded, visited) = scale_forest(&store);
    assert_eq!(visited, 2_000);
    let (window, mut visual) = open_strategy_tree(cx, items, expanded);
    crate::test_support::bench::measure(
        "bench_s_strategies_render_tree_warm stimulus=warm_reuse rows=2000",
        5,
        || {
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
        },
    );
    let mut revision = 0;
    crate::test_support::bench::measure(
        "bench_s_strategies_render_tree_revision stimulus=store_revision_change rows=2000",
        3,
        || {
            revision += 1;
            let mut rows = store.core(1).expect("core").strategies.clone();
            rows[0].name = format!("UNIT_REV_{revision}");
            store
                .core_mut(1)
                .expect("core")
                .apply(moon_core::feed::FeedMsg::Strategies(rows));
            let (items, expanded, visited) = scale_forest(&store);
            assert_eq!(visited, 2_000);
            window
                .update(&mut visual, |view, _, cx| {
                    view.state.update(cx, |state, cx| {
                        state.set_items(items, cx);
                        state.set_expanded(expanded, cx);
                    });
                })
                .expect("tree window");
            visual.update(|window, cx| {
                let _ = window.draw(cx);
            });
        },
    );
    visual.update(|window, _| window.remove_window());
}
