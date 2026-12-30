//! First edits must start with the choices already in use for this block.

use super::*;

/// A real capture contains the first chart's view, which must not replace a copy's record.
#[test]
fn chart_inherits_matching_record() {
    use crate::persistence::chart_persist::ChartTabSpec;
    use moon_core::config::ChartBucket;
    run(
        concat!(module_path!(), "::chart_inherits_matching_record"),
        |t| {
            copies::choose(
                t,
                PresetMode::Manual,
                &copies::row(&["ChartTabs", "ChartTabs~copy"]),
                Default::default(),
            );
            let mut v = view(t);
            t.backend.update(&mut t.cx, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), 0, ChartBucket::Shared);
                spec.host = "ChartTabs~copy".into();
                let mut candles = b.layout.candle_view_for(ChartTabKind::Main);
                candles.tf_min = 15;
                spec.candle_view = Some(candles);
                let mut graphics = b.layout.chart_graphics_for(ChartTabKind::Main);
                graphics.trade_kind = TradeKind::Bubbles;
                spec.chart_graphics = Some(graphics);
                spec.chart_labels = Some(ChartLabelsCfg::compare_default());
                spec.orderbook_enabled = Some(false);
                spec.show_zone = Some(false);
                b.chart_specs.insert(0, spec);
            });
            let ed = open_current(t);
            ed.read_with(&t.cx, |e, _| {
                let draft = &e.record.draft;
                let first = &draft.start()["chart_view"]["main"];
                assert!(first.is_object() && first["candle_view"]["tf_min"] != 15);
                assert!(!draft.view().blocks.entries.contains_key("ChartTabs~copy"));
            });
            click(&mut v, "editor-block-ChartTabs~copy");
            t.settle();
            assert_eq!(selected("tf"), 2);
            switch(&mut v, "editor-field-book");
            t.settle();
            let BlockSettings::Chart(mut chart) = settings(t, &ed, "ChartTabs~copy") else {
                panic!()
            };
            let view = chart.tabs[0].view.as_ref().unwrap();
            assert_eq!(view.candle_view.tf_min, 15);
            assert_eq!(view.chart_graphics.trade_kind, TradeKind::Bubbles);
            assert_eq!(*view.chart_labels, ChartLabelsCfg::compare_default());
            assert_eq!(view.orderbook_enabled, Some(true));
            assert_eq!(view.show_zone, Some(false));
            // The live host writes its selected tab even if it was implicit in the form.
            chart.shown = Some("main".into());
            click(&mut v, "editor-done");
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            t.settle();
            t.with_shell(|s, _, c| {
                assert!(s.editing.is_none());
                let settings = &s
                    .backend
                    .read(c)
                    .block(GROUP, "ChartTabs~copy")
                    .unwrap()
                    .settings;
                assert_eq!(settings, &Some(BlockSettings::Chart(chart)));
            });
        },
    );
}

/// An existing first chart without a stored view also ignores the legacy section.
#[test]
fn explicit_chart_keeps_its_record() {
    use crate::persistence::chart_persist::ChartTabSpec;
    use moon_core::config::ChartBucket;
    run(
        concat!(module_path!(), "::explicit_chart_keeps_its_record"),
        |t| {
            let mut blocks = copies::charts(PresetMode::Manual);
            blocks.entries.remove("ChartTabs~copy");
            let Some(BlockSettings::Chart(chart)) =
                &mut blocks.entries.get_mut("ChartTabs").unwrap().settings
            else {
                panic!()
            };
            chart.tabs[0].view = None;
            let sections = Sections::from([
                ("blocks".into(), json!(blocks)),
                (
                    "chart_view".into(),
                    json!({"main":{"candle_view":{"tf_min":1}}}),
                ),
            ]);
            t.backend.update(&mut t.cx, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), 0, ChartBucket::Shared);
                let mut candles = b.layout.candle_view_for(ChartTabKind::Main);
                candles.tf_min = 5;
                spec.candle_view = Some(candles);
                b.chart_specs.insert(0, spec);
            });
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), sections);
            let mut v = view(t);
            click(&mut v, "editor-block-ChartTabs");
            t.settle();
            assert_eq!(selected("tf"), 1);
            switch(&mut v, "editor-field-book");
            t.settle();
            let BlockSettings::Chart(chart) = settings(t, &ed, "ChartTabs") else {
                panic!()
            };
            assert_eq!(chart.tabs[0].view.as_ref().unwrap().candle_view.tf_min, 5);
        },
    );
}

/// A copy can reuse the original host's horizontal comparison or land in a fresh
/// vertical stack. Inspect the active preview in both cases before committing a field.
#[test]
fn copied_comparison_uses_the_scene_defaults() {
    use crate::{
        chart_tabs::ChartTabs,
        persistence::chart_persist::{ChartTabSpec, StackOrientation},
        shell::editor::preview::Previews,
    };
    use moon_core::config::ChartBucket;
    run(
        concat!(
            module_path!(),
            "::copied_comparison_uses_the_scene_defaults"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                let mut spec = ChartTabSpec::new(GROUP.into(), 100003, ChartBucket::Shared);
                let anchor = (1, "XALPHAUSDT".to_string());
                spec.custom_coins = Some(vec![anchor.clone(), (2, "XALPHAUSDT".into())]);
                spec.compare_anchor = Some(anchor);
                spec.layout_orientation = Some(StackOrientation::Horizontal);
                b.chart_specs.push(spec);
                for (kind, tf) in [(ChartTabKind::Main, 1), (ChartTabKind::Compare, 15)] {
                    let mut candles = b.layout.candle_view_for(kind);
                    candles.tf_min = tf;
                    b.layout.set_candle_view_default(kind, candles);
                }
            });
            let source = "ChartTabs~copy";
            let sections = Sections::from([(
                "blocks".into(),
                json!({
                    "entries": {"ChartTabs~copy": {"settings": {"kind":"chart","tabs":[
                        {"id":"set","kind":"custom","set":100003,"coin":"stack","core":"all"}
                    ],"shown":"set"}}}
                }),
            )]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&[source]), sections);
            let mut v = view(t);
            for (kind, tf, index) in [(ChartTabKind::Compare, 15, 2), (ChartTabKind::Main, 1, 0)] {
                let name = ed.update(&mut t.cx, |e, c| {
                    let id = e.apply(EditOp::Duplicate(source.into()), c).unwrap().name;
                    e.select(Some(id.clone()), c);
                    id
                });
                t.settle();
                let scene = t.with_shell(|s, w, c| {
                    let mut previews = Previews::new(s, c);
                    previews.sync(&ed, w, c);
                    let host = previews
                        .view(&name)
                        .unwrap()
                        .downcast::<ChartTabs>()
                        .ok()
                        .unwrap();
                    let active = host
                        .read(c)
                        .tab_views(c)
                        .into_iter()
                        .find(|t| !t.main)
                        .unwrap();
                    assert_eq!(active.kind, kind, "{name}");
                    active.view
                });
                assert_eq!(scene.candle_view.tf_min, tf);
                assert_eq!(selected("tf"), index);
                if kind == ChartTabKind::Main {
                    use crate::shell::editor::tests::CHART_VIEWS;
                    // This copy has no stored record. Its set still lives on the original strip.
                    let before = CHART_VIEWS.get();
                    t.backend.update(&mut t.cx, |b, c| {
                        let source = b.chart_specs.iter_mut().find(|s| s.num == 100003).unwrap();
                        assert_ne!(source.host, name);
                        source.show_zone = Some(false);
                        c.notify();
                    });
                    t.settle();
                    assert_eq!(CHART_VIEWS.get(), before + 1);
                    assert_eq!(selected("tf"), index);
                }
                switch(&mut v, "editor-field-book");
                t.settle();
                let BlockSettings::Chart(chart) = settings(t, &ed, &name) else {
                    panic!()
                };
                let saved = chart.tabs[0].view.as_ref().unwrap();
                assert_eq!(saved.candle_view, scene.candle_view);
                assert_eq!(saved.chart_labels, scene.chart_labels);
            }
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(6));
            t.cx.run_until_parked();
        },
    );
}

/// A painted field reuses its resolved labels until a change of defaults or a new edit.
#[test]
fn chart_labels_are_not_rebuilt_on_repaint() {
    use crate::shell::editor::tests::CHART_VIEWS;
    run(
        concat!(module_path!(), "::chart_labels_are_not_rebuilt_on_repaint"),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            click(&mut v, "editor-card-ChartTabs");
            t.settle();
            rect(&mut v, "editor-field-book");
            let initial = CHART_VIEWS.get();
            let before = ed.read_with(&t.cx, |e, _| e.record.draft.sections());
            assert!(initial > 0);
            t.settle();
            assert_eq!(CHART_VIEWS.get(), initial);
            t.backend.update(&mut t.cx, |b, c| {
                let mut candles = b.layout.candle_view_for(ChartTabKind::Main);
                candles.tf_min = 60;
                b.layout
                    .set_candle_view_default(ChartTabKind::Main, candles);
                b.chart_defaults_rev += 1;
                c.notify();
            });
            t.settle();
            assert_eq!(selected("tf"), 3);
            assert_eq!(CHART_VIEWS.get(), initial + 1);
            // A tab-only apply in a peer writes a record without changing the defaults.
            t.backend.update(&mut t.cx, |b, c| {
                crate::persistence::chart_persist::upsert(
                    &mut b.chart_specs,
                    GROUP,
                    "ChartTabs",
                    0,
                    &moon_core::config::ChartBucket::Shared,
                    |spec| {
                        let mut candles = b.layout.candle_view_for(ChartTabKind::Main);
                        candles.tf_min = 5;
                        spec.candle_view = Some(candles);
                    },
                );
                c.notify();
            });
            t.settle();
            assert_eq!(selected("tf"), 1);
            assert_eq!(CHART_VIEWS.get(), initial + 2);
            t.settle();
            assert_eq!(CHART_VIEWS.get(), initial + 2);
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.record.draft.sections()),
                before
            );
        },
    );
}

/// A change of global defaults during editing must survive a later, unrelated toggle.
#[test]
fn chart_reloads_defaults_before_edit() {
    run(
        concat!(module_path!(), "::chart_reloads_defaults_before_edit"),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            click(&mut v, "editor-card-ChartTabs");
            t.settle();
            t.backend.update(&mut t.cx, |b, c| {
                let mut candles = b.layout.candle_view_for(ChartTabKind::Main);
                candles.tf_min = 15;
                b.layout
                    .set_candle_view_default(ChartTabKind::Main, candles);
                c.notify();
            });
            switch(&mut v, "editor-field-book");
            t.settle();
            let BlockSettings::Chart(chart) = settings(t, &ed, "ChartTabs") else {
                panic!()
            };
            assert_eq!(chart.tabs[0].view.as_ref().unwrap().candle_view.tf_min, 15);
        },
    );
}

/// Both forms inherit the same group-specific feed when the preset has no feed section.
#[test]
fn detects_inherit_the_group() {
    run(
        concat!(module_path!(), "::detects_inherit_the_group"),
        |t| {
            let mut cfg = moon_core::config::DetectViewCfg {
                size: 0,
                delta_decimals: 2,
                ..Default::default()
            };
            t.backend
                .update(&mut t.cx, |b, _| b.detects_view.set_group(GROUP, cfg));
            let ed = attach(
                t,
                PresetMode::Manual,
                copies::row(&["Detects", "DetectsStrip"]),
            );
            let mut v = view(t);
            cfg.show_add_to_chart = true;
            for (name, target) in [
                ("Detects", "editor-block-Detects"),
                ("DetectsStrip", "editor-block-DetectsStrip"),
            ] {
                click(&mut v, target);
                t.settle();
                assert_eq!(selected("decimals"), 2);
                switch(&mut v, "editor-field-detect-add");
                t.settle();
                let BlockSettings::Detects(d) = settings(t, &ed, name) else {
                    panic!()
                };
                assert_eq!(*d.view, cfg);
            }
        },
    );
}

/// Use the dock panel rather than a synthetic section to supply the pending picker choices.
fn live_tables(t: &mut Terminal, mode: PresetMode) -> Entity<Editor> {
    use crate::panels::{OrdersPanel, ReportPanel, instance::live};
    let tree = copies::row(&["Orders", "Report"]);
    if mode == PresetMode::Auto {
        t.backend.update(&mut t.cx, |b, c| {
            assert!(b.set_workspace_mode(GROUP, moon_core::config::WorkspaceMode::AutoTrading, c))
        });
        t.settle();
    }
    copies::choose(t, mode, &tree, Default::default());
    t.cx.update(|cx| {
        let dock = t.shell.read(cx).dock.entity_id();
        live::view(dock, "Orders", cx)
            .unwrap()
            .downcast::<OrdersPanel>()
            .ok()
            .unwrap()
            .update(cx, |p, _| p.pick_for_editor());
        live::view(dock, "Report", cx)
            .unwrap()
            .downcast::<ReportPanel>()
            .ok()
            .unwrap()
            .update(cx, |p, _| p.pick_for_editor());
    });
    attach(t, mode, tree)
}

/// A picked set one past the portable limit cannot silently turn into All on first edit.
#[test]
fn oversized_report_selection_refuses_first_toggle() {
    use crate::panels::{ReportPanel, instance::live};
    run(
        concat!(
            module_path!(),
            "::oversized_report_selection_refuses_first_toggle"
        ),
        |t| {
            let ed = live_tables(t, PresetMode::Manual);
            let mut v = view(t);
            click(&mut v, "editor-block-Report");
            t.settle();
            let panel = t.cx.update(|c| {
                live::view(t.shell.read(c).dock.entity_id(), "Report", c)
                    .unwrap()
                    .downcast::<ReportPanel>()
                    .ok()
                    .unwrap()
            });
            let limit = TableCores::MAX_SELECTION;
            let cell = rect(&mut v, "editor-field-open");
            let at = point(cell.left() + px(12.), cell.center().y);
            v.simulate_mouse_move(at, None, Modifiers::none());
            panel.update(&mut t.cx, |p, _| p.pick_archive_for_editor(limit + 1));
            v.simulate_click(at, Modifiers::none());
            t.settle();
            rect(&mut v, "editor-field-cores");
            assert!(v.debug_bounds("editor-field-open").is_none());
            ed.update(&mut t.cx, |e, c| {
                // A repaint before mouse-up may have disabled the original control.
                // Also exercise the callback when it arrives ahead of that repaint.
                assert!(!e.record.draft.can_undo());
                e.issue = None;
                crate::shell::editor::pane::tables::edit_report(
                    e,
                    "Report",
                    |r| r.filters.get_or_insert_default().show_open = Some(false),
                    c,
                );
                assert!(matches!(
                    &e.issue,
                    Some(Issue::Refused(moon_core::config::presets::Refusal::Limit))
                ));
                assert!(!e.record.draft.can_undo());
                assert!(!e.record.draft.view().blocks.entries.contains_key("Report"));
            });
            panel.update(&mut t.cx, |p, _| p.pick_archive_for_editor(limit));
            t.settle();
            switch(&mut v, "editor-field-open");
            t.settle();
            let BlockSettings::Report(r) = settings(t, &ed, "Report") else {
                panic!()
            };
            assert_eq!(
                r.table.cores,
                TableCores::Uids((1..=limit as u64).collect())
            );
        },
    );
}

/// A MANUAL filter toggle must preserve the live selection on both panels.
#[test]
fn manual_picker_and_comment_survive() {
    run(
        concat!(module_path!(), "::manual_picker_and_comment_survive"),
        |t| {
            let ed = live_tables(t, PresetMode::Manual);
            let mut v = view(t);
            click(&mut v, "editor-block-Report");
            t.settle();
            switch(&mut v, "editor-field-open");
            t.settle();
            let BlockSettings::Report(r) = settings(t, &ed, "Report") else {
                panic!()
            };
            assert_eq!(
                (r.show_comment, r.table.cores),
                (Some(false), TableCores::Uids(vec![2]))
            );
            click(&mut v, "editor-block-Orders");
            t.settle();
            switch(&mut v, "editor-field-filters");
            t.settle();
            let BlockSettings::Table(o) = settings(t, &ed, "Orders") else {
                panic!()
            };
            assert_eq!(o.cores, TableCores::Uids(vec![2]));
        },
    );
}

/// An AUTO order type comes from the current panel while the rail owns its scope.
#[test]
fn auto_kind_uses_live_dock() {
    run(concat!(module_path!(), "::auto_kind_uses_live_dock"), |t| {
        let ed = live_tables(t, PresetMode::Auto);
        let mut v = view(t);
        click(&mut v, "editor-block-Orders");
        t.settle();
        assert_eq!(selected("real"), 2);
        switch(&mut v, "editor-field-filters");
        t.settle();
        let BlockSettings::Table(o) = settings(t, &ed, "Orders") else {
            panic!()
        };
        assert_eq!(o.real, Some(TableKind::Emu));
        assert_eq!(o.cores, TableCores::All);
    });
}
use crate::{persistence::dock_persist::panel_state_with_group, shell::editor::tests::CHOICES};
use moon_core::config::{
    ChartLabelsCfg, ChartTabKind, ReportFilterPrefs, TradeKind,
    presets::sections::{blocks::TableKind, chart_view::KindView, columns::ColumnsSection},
};

/// Inspect the selected option supplied to either presentation of the field.
fn selected(id: &'static str) -> usize {
    CHOICES
        .with_borrow(|items| items.get(id).copied().flatten())
        .unwrap_or_else(|| panic!("no selection for {id}"))
}

/// Toggling the first visible field must honor a nonstandard order and retain hidden fields.
#[test]
fn assets_first_toggle_keeps_the_layout_order_and_visibility() {
    run(
        concat!(
            module_path!(),
            "::assets_first_toggle_keeps_the_layout_order_and_visibility"
        ),
        |t| {
            let visible = ["coin", "free", "value"].map(String::from).to_vec();
            let order = ["value", "coin", "free", "core", "qty", "pnl", "actions"]
                .map(String::from)
                .to_vec();
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .table_visible_columns
                    .insert("assets-table:dock".into(), visible.clone());
                b.layout
                    .table_column_order
                    .insert("assets-table:dock".into(), order.clone());
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&["Assets"]));
            let mut v = view(t);
            click(&mut v, "editor-block-Assets");
            t.settle();
            click(&mut v, "editor-item-0");
            t.settle();
            let saved = columns(t, &ed, "Assets");
            assert_eq!(saved.visible, ["coin", "free"]);
            assert_eq!(saved.order, order);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.layout.table_visible_columns["assets-table:dock"], visible);
                assert_eq!(b.layout.table_column_order["assets-table:dock"], order);
            });
        },
    );
}

/// A copy has its own dock payload. Changing the filter row cannot revert its trade type.
#[test]
fn orders_first_toggle_keeps_the_instances_dock_kind() {
    run(
        concat!(
            module_path!(),
            "::orders_first_toggle_keeps_the_instances_dock_kind"
        ),
        |t| {
            let name = "Orders~copy";
            t.backend.update(&mut t.cx, |b, _| {
                let dock = b.dock_states.entry(GROUP.into()).or_default();
                let mut panel = panel_state_with_group(name, GROUP);
                panel.info = moon_ui::PanelInfo::panel(json!({"group": GROUP, "kind": 2}));
                dock.hidden.insert(name.into(), panel);
                b.layout
                    .table_visible_columns
                    .insert("orders-table:dock".into(), vec!["core".into()]);
            });
            let shared = ColumnsSection {
                orders: TableColumns {
                    visible: vec!["token".into(), "side".into()],
                    order: vec!["token".into(), "side".into(), "core".into()],
                },
                ..Default::default()
            };
            let ed = with_entries(
                t,
                PresetMode::Manual,
                copies::row(&[name]),
                Sections::from([("columns".into(), json!(shared))]),
            );
            let mut v = view(t);
            click(&mut v, "editor-block-Orders~copy");
            t.settle();
            assert_eq!(selected("real"), 2);
            switch(&mut v, "editor-field-filters");
            t.settle();
            let BlockSettings::Table(orders) = settings(t, &ed, name) else {
                panic!()
            };
            assert_eq!(orders.real, Some(TableKind::Emu));
            assert_eq!(orders.filter_row, Some(false));
            assert_eq!(orders.cores, TableCores::All);
            assert!(orders.columns.is_none());
            click(&mut v, "editor-item-0");
            t.settle();
            let saved = columns(t, &ed, name);
            assert_eq!(saved.visible, ["side"]);
            assert_eq!(&saved.order[..3], ["token", "side", "core"]);
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(
                    b.layout.table_visible_columns["orders-table:dock"],
                    ["core"]
                );
                assert_eq!(
                    b.dock_states[GROUP].hidden[name].info,
                    moon_ui::PanelInfo::panel(json!({"group": GROUP, "kind": 2}))
                );
            });
        },
    );
}

/// The period, other bucket and unrelated filters must survive changing only open positions.
#[test]
fn report_first_toggle_preserves_both_periods_kind_and_filters() {
    run(
        concat!(
            module_path!(),
            "::report_first_toggle_preserves_both_periods_kind_and_filters"
        ),
        |t| {
            let saved = ReportFilterPrefs {
                period: Some("rp-days-30".into()),
                period_overview: Some("rp-all".into()),
                kind: Some("emu".into()),
                show_open: Some(false),
                deleted_only: Some(true),
                enabled_strategies_only: Some(true),
                strategy_name_mask: Some("UNIT_A".into()),
                ..Default::default()
            };
            t.backend.update(&mut t.cx, |b, _| {
                b.layout
                    .report_filters
                    .insert("report-filters:dock".into(), saved.clone());
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&["Report"]));
            let mut v = view(t);
            click(&mut v, "editor-block-Report");
            t.settle();
            assert_eq!((selected("real"), selected("period")), (2, 7));
            switch(&mut v, "editor-field-open");
            t.settle();
            let BlockSettings::Report(report) = settings(t, &ed, "Report") else {
                panic!()
            };
            let mut expected = saved.clone();
            expected.show_open = Some(true);
            assert_eq!(report.filters, Some(expected));
            // The live dock starts with comments visible. Materialize that choice
            // just as we do for the opposite choice in manual_picker_and_comment_survive.
            assert_eq!(report.show_comment, Some(true));
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.layout.report_filters["report-filters:dock"], saved);
            });
        },
    );
}

/// The first book change on a new, docked chart must retain profile candles, labels and graphics.
#[test]
fn new_chart_first_toggle_retains_the_profiles_kind_view() {
    run(
        concat!(
            module_path!(),
            "::new_chart_first_toggle_retains_the_profiles_kind_view"
        ),
        |t| {
            let expected = t.backend.update(&mut t.cx, |b, _| {
                let kind = ChartTabKind::Main;
                let mut candles = b.layout.candle_view_for(kind);
                candles.tf_min = 15;
                candles.carried_lines = None;
                let mut graphics = b.layout.chart_graphics_for(kind);
                graphics.trade_kind = TradeKind::Bubbles;
                let labels = ChartLabelsCfg::compare_default();
                b.layout.set_candle_view_default(kind, candles);
                b.layout.set_chart_graphics_default(kind, graphics);
                b.layout.set_chart_labels_default(kind, labels.clone());
                KindView {
                    candle_view: candles,
                    chart_graphics: graphics,
                    chart_labels: Box::new(labels),
                    orderbook_enabled: Some(false),
                    show_zone: Some(true),
                }
            });
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            click(&mut v, "editor-card-ChartTabs");
            t.settle();
            assert_eq!(selected("tf"), 2);
            assert_eq!(selected("marks"), 1);
            switch(&mut v, "editor-field-book");
            t.settle();
            let BlockSettings::Chart(block) = settings(t, &ed, "ChartTabs") else {
                panic!()
            };
            assert_eq!(block.tabs.len(), 1);
            assert_eq!(block.tabs[0].view.as_ref(), Some(&expected));
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(b.layout.candle_view_for(ChartTabKind::Main).tf_min, 15);
                assert_eq!(
                    b.layout.chart_labels_for(ChartTabKind::Main),
                    expected.chart_labels.as_ref()
                );
            });
        },
    );
}

/// Rebuilding a set on each frame must never move a missing core under the pointer.
#[test]
fn absent_cores_keep_the_saved_order_across_frames() {
    run(
        concat!(
            module_path!(),
            "::absent_cores_keep_the_saved_order_across_frames"
        ),
        |t| {
            let sections = Sections::from([(
                "blocks".into(),
                json!({
                    "entries": {"Orders": {"settings": {"kind":"table", "cores":{"uids":[93,91,92]}}}}
                }),
            )]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["Orders"]), sections);
            let mut v = view(t);
            click(&mut v, "editor-block-Orders");
            t.settle();
            click(&mut v, "editor-field-cores");
            t.settle();
            // Two scope options and the three configured cores precede these saved, absent ones.
            for _ in 0..3 {
                for (id, left) in [
                    ("editor-core-5", [91, 92]),
                    ("editor-core-6", [92, 93]),
                    ("editor-core-7", [91, 93]),
                ] {
                    click(&mut v, id);
                    t.settle();
                    let BlockSettings::Table(orders) = settings(t, &ed, "Orders") else {
                        panic!()
                    };
                    assert_eq!(orders.cores, TableCores::Uids(left.to_vec()), "{id}");
                    ed.update(&mut t.cx, Editor::undo);
                    t.settle();
                }
            }
        },
    );
}
