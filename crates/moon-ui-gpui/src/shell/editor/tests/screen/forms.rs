//! Exercise the block inspector through its actual click targets and localized captions.

use moon_core::config::presets::sections::{
    blocks::{BlockSettings, ChartBlock, TableCores},
    chart_tabs::TabKind,
    columns::TableColumns,
};

use super::*;
use crate::shell::editor::{NameIssue, scene};

mod charts;
mod details;
mod inherited;
mod naming;

/// Read the projected instance, independent of preview creation or persistence.
fn settings(t: &Terminal, ed: &Entity<Editor>, name: &str) -> BlockSettings {
    ed.read_with(&t.cx, |e, _| {
        e.record
            .draft
            .view()
            .blocks
            .entries
            .get(name)
            .and_then(|b| b.settings.clone())
    })
    .unwrap_or_else(|| panic!("no settings for {name}"))
}

/// A switch starts at the left of the field column.
pub(super) fn switch(v: &mut VisualTestContext, id: &'static str) {
    let cell = rect(v, id);
    let at = point(cell.left() + px(12.), cell.center().y);
    v.simulate_mouse_move(at, None, Modifiers::none());
    v.simulate_click(at, Modifiers::none());
    v.simulate_frame();
}

/// Both check lists must preserve the order of the hidden items too.
fn columns(t: &Terminal, ed: &Entity<Editor>, name: &str) -> TableColumns {
    let BlockSettings::Table(table) = settings(t, ed, name) else {
        panic!("expected a table")
    };
    table.columns.expect("explicit column preferences")
}

/// Exercise checks, drag ordering and undo without a live market or table write.
#[test]
fn coins_last_column_and_orders_full_order_survive_row_gestures() {
    run(
        concat!(
            module_path!(),
            "::coins_last_column_and_orders_full_order_survive_row_gestures"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Coins", "Orders"]));
            let mut v = view(t);
            click(&mut v, "editor-block-Coins");
            t.settle();
            click(&mut v, "editor-item-1");
            t.settle();
            let coins = columns(t, &ed, "Coins");
            assert_eq!(coins.visible, ["coin", "d24h", "vol24"]);
            assert_eq!(coins.order.len(), crate::screener::table::COLS.len());
            assert_eq!(&coins.order[..4], ["coin", "d3h", "d24h", "vol24"]);
            for id in ["editor-item-2", "editor-item-3", "editor-item-0"] {
                click(&mut v, id);
                t.settle();
            }
            assert_eq!(columns(t, &ed, "Coins").visible, ["coin"]);
            click(&mut v, "editor-block-Orders");
            t.settle();
            let from = rect(&mut v, "editor-grip-0").center();
            let to = rect(&mut v, "editor-grip-2").center();
            drag(&mut v, from, to);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let orders = columns(t, &ed, "Orders");
            assert_eq!(orders.order.len(), 16);
            assert_eq!(&orders.order[..3], ["side", "token", "core"]);
            click(&mut v, "editor-undo");
            t.settle();
            assert!(ed.read_with(&t.cx, |e, _| {
                !e.record.draft.view().blocks.entries.contains_key("Orders")
            }));
            assert_eq!(columns(t, &ed, "Coins").visible, ["coin"]);
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.block(GROUP, "Orders").is_none())
            );
        },
    );
}

/// A wheel event during capture changes the row under a stationary pointer.
#[test]
fn column_drop_tracks_the_scrolled_row_under_the_pointer() {
    use gpui::{ScrollDelta, ScrollWheelEvent};
    run(
        concat!(
            module_path!(),
            "::column_drop_tracks_the_scrolled_row_under_the_pointer"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            let mut v = view(t);
            v.simulate_resize(size(px(1094.), px(606.)));
            t.settle();
            click(&mut v, "editor-block-Orders");
            t.settle();
            let first = rect(&mut v, "editor-grip-0");
            let fourth = rect(&mut v, "editor-grip-4");
            let at = first.center();
            drag(&mut v, at, at);
            v.simulate_event(ScrollWheelEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), first.top() - fourth.top())),
                ..Default::default()
            });
            t.settle();
            assert!(rect(&mut v, "editor-grip-4").contains(&at));
            v.simulate_mouse_up(at, LEFT, Modifiers::none());
            t.settle();
            let cols = columns(t, &ed, "Orders");
            assert_eq!(cols.order[4], "core");
            assert_eq!(&cols.order[..2], ["side", "token"]);
            click(&mut v, "editor-undo");
            t.settle();
            assert!(ed.read_with(&t.cx, |e, _| !e.record.draft.is_changed()));
        },
    );
}

/// Changing the selected venue must neither reorder the shared defaults nor affect another book.
#[test]
fn book_order_and_report_open_rows_are_instance_settings() {
    run(
        concat!(
            module_path!(),
            "::book_order_and_report_open_rows_are_instance_settings"
        ),
        |t| {
            let ed = attach(
                t,
                PresetMode::Auto,
                copies::row(&["ExchangeBooks", "ExchangeBooks~copy", "Report"]),
            );
            let before = t
                .backend
                .read_with(&t.cx, |b, _| b.layout.book_venues.clone());
            let mut v = view(t);
            click(&mut v, "editor-block-ExchangeBooks~copy");
            t.settle();
            click(&mut v, "editor-item-0");
            t.settle();
            let BlockSettings::Books(first) = settings(t, &ed, "ExchangeBooks~copy") else {
                panic!()
            };
            let first = first.venues.unwrap();
            assert!(!first[0].on);
            let from = rect(&mut v, "editor-grip-0").center();
            let to = rect(&mut v, "editor-grip-2").center();
            drag(&mut v, from, to);
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            let BlockSettings::Books(book) = settings(t, &ed, "ExchangeBooks~copy") else {
                panic!()
            };
            let choices = book.venues.unwrap();
            assert_eq!(choices[2], first[0]);
            assert_eq!(choices[0], first[1]);
            assert!(ed.read_with(&t.cx, |e, _| {
                !e.record
                    .draft
                    .view()
                    .blocks
                    .entries
                    .contains_key("ExchangeBooks")
            }));
            assert_eq!(
                before,
                t.backend
                    .read_with(&t.cx, |b, _| b.layout.book_venues.clone())
            );
            click(&mut v, "editor-block-Report");
            t.settle();
            switch(&mut v, "editor-field-open");
            t.settle();
            let BlockSettings::Report(report) = settings(t, &ed, "Report") else {
                panic!()
            };
            assert_eq!(report.filters.unwrap().show_open, Some(false));
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.block(GROUP, "Report").is_none())
            );
        },
    );
}

/// The label must come from the draft, with the whole name retained when a tab is compressed.
#[test]
fn twin_form_preserves_both_tabs_and_uses_the_different_core() {
    run(
        concat!(
            module_path!(),
            "::twin_form_preserves_both_tabs_and_uses_the_different_core"
        ),
        |t| {
            let mut tree = copies::row(&[]);
            let names = vec!["Orders".to_string(), "Orders~copy".to_string()];
            tree.center = PresetNode::Tabs {
                panels: names.clone(),
                active: Some(names[0].clone()),
            };
            let ed = attach(t, PresetMode::Manual, tree);
            let mut v = view(t);
            click(&mut v, "editor-tab-Orders~copy");
            t.settle();
            click(&mut v, "editor-field-cores");
            t.settle();
            let row = rect(&mut v, "editor-core-3");
            let label = rect(&mut v, "editor-option-editor-core-3");
            assert_eq!(label.left(), row.left() + px(8.));
            click(&mut v, "editor-core-3");
            t.settle();
            let BlockSettings::Table(orders) = settings(t, &ed, "Orders~copy") else {
                panic!()
            };
            assert_eq!(orders.cores, TableCores::Uids(vec![2]));
            ed.read_with(&t.cx, |e, cx| {
                let title = scene::title(e, "Orders~copy", &names, cx);
                let server = &e.backend.read(cx).config.servers[1];
                assert_eq!(title.as_ref(), format!("Orders · {}", server.name));
                assert!(!e.record.draft.view().blocks.entries.contains_key("Orders"));
            });
            v.simulate_keystrokes("escape");
            t.settle();
            assert!(v.debug_bounds("editor-core-3").is_none());
            rect(&mut v, "editor-back");
            click(&mut v, "editor-back");
            t.settle();
            rect(&mut v, "editor-search");
        },
    );
}

/// The open chart tab is a navigation choice. Its settings and the strip's membership are edits.
#[test]
fn chart_tabs_preserve_legacy_order_missing_set_and_the_first_tab() {
    run(
        concat!(
            module_path!(),
            "::chart_tabs_preserve_legacy_order_missing_set_and_the_first_tab"
        ),
        |t| {
            let sections =
                Sections::from([("chart_tabs".into(), json!(["main", "add", "custom"]))]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), sections);
            let original = t.backend.read_with(&t.cx, |b, _| json!(b.chart_specs));
            let chart = |t: &Terminal| -> ChartBlock {
                let BlockSettings::Chart(chart) = settings(t, &ed, "ChartTabs") else {
                    panic!()
                };
                chart
            };
            let mut v = view(t);
            let current = chart(t);
            assert_eq!(
                current.tabs.iter().map(|t| t.kind).collect::<Vec<_>>(),
                [TabKind::Main, TabKind::Add, TabKind::Custom]
            );
            assert!(v.debug_bounds("editor-chart-close-ChartTabs-0").is_none());
            let history = |t: &Terminal| {
                ed.read_with(&t.cx, |e, _| {
                    (e.record.draft.can_undo(), e.record.draft.can_redo())
                })
            };
            let before = history(t);
            click(&mut v, "editor-chart-tab-ChartTabs-2");
            t.settle();
            assert_eq!(chart(t).shown.as_ref(), Some(&current.tabs[2].id));
            assert!(!ed.read_with(&t.cx, |e, _| e.record.draft.is_changed()));
            assert_eq!(history(t), before);
            rect(&mut v, "editor-field-set");
            switch(&mut v, "editor-field-book");
            t.settle();
            let changed = chart(t);
            assert_eq!(
                changed.tabs[2].view.as_ref().unwrap().orderbook_enabled,
                Some(false)
            );
            assert_eq!(changed.tabs[..2], current.tabs[..2]);
            click(&mut v, "editor-chart-close-ChartTabs-2");
            t.settle();
            assert_eq!(chart(t).tabs.len(), 2);
            click(&mut v, "editor-chart-plus-ChartTabs");
            t.settle();
            click(&mut v, "editor-chart-set-ChartTabs");
            t.settle();
            let added = chart(t);
            assert_eq!(added.tabs[2].kind, TabKind::Custom);
            assert_ne!(added.tabs[2].id, added.tabs[1].id);
            assert_eq!(added.shown.as_ref(), Some(&added.tabs[2].id));
            click(&mut v, "editor-chart-plus-ChartTabs");
            t.settle();
            click(&mut v, "editor-chart-add-ChartTabs");
            t.settle();
            let ordered = chart(t);
            assert_eq!(ordered.tabs[2].kind, TabKind::Add);
            assert_eq!(ordered.tabs[3], added.tabs[2]);
            assert_eq!(ordered.shown.as_ref(), Some(&ordered.tabs[2].id));
            assert_eq!(
                original,
                t.backend.read_with(&t.cx, |b, _| json!(b.chart_specs))
            );
        },
    );
}

/// A real session validates both fields against the same catalogue and keeps a resumable record.
fn edit_pairs(t: &mut Terminal) -> Entity<Editor> {
    copies::choose(
        t,
        PresetMode::Manual,
        &copies::row(&["Orders"]),
        Default::default(),
    );
    open_current(t)
}

/// Open the real session so the draft includes every captured legacy section.
fn open_current(t: &mut Terminal) -> Entity<Editor> {
    open_entry(t, crate::shell::editor::session::Entry::Current)
}

/// Keep the root free so the gate can dismiss the menu from which the editor was opened.
fn open_entry(t: &mut Terminal, entry: crate::shell::editor::session::Entry) -> Entity<Editor> {
    use crate::shell::editor::session;
    t.backend.update(&mut t.cx, |b, _| b.persist_allowed = true);
    let editor = gpui::AnyWindowHandle::from(t.window)
        .update(&mut t.cx, |_, w, app| {
            t.shell.update(app, |s, cx| {
                session::open(s, entry, w, cx);
                s.editing.clone().expect("editor opened")
            })
        })
        .unwrap();
    t.settle();
    editor
}

/// Read the displayed suggestion independently of the source and its journal entry.
fn check_taken(v: &mut VisualTestContext, ed: &Entity<Editor>, source: &str) {
    rect(v, "editor-trouble");
    click(v, "editor-name");
    v.simulate_keystrokes("ctrl-a ctrl-c");
    v.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("Scalping 2")
        );
        let e = ed.read(cx);
        assert!(matches!(
            e.issue,
            Some(Issue::Name(NameIssue::Taken { .. }))
        ));
        assert_eq!(e.name, source);
        let drafts = &e.backend.read(cx).presets.drafts;
        assert_eq!(
            drafts
                .get(&e.record.draft.preset().id, e.mode)
                .unwrap()
                .name,
            source
        );
    });
}

/// Closing an unfinished Save As must only serialize the source name and its actual draft.
#[test]
fn closing_the_copy_field_or_window_keeps_the_source_name() {
    run(
        concat!(
            module_path!(),
            "::closing_the_copy_field_or_window_keeps_the_source_name"
        ),
        |t| {
            let ed = edit_pairs(t);
            let source = ed.read_with(&t.cx, |e, _| e.name.clone());
            assert_eq!(source, "Pairs");
            let mut v = view(t);
            click(&mut v, "editor-save-as");
            t.settle();
            v.simulate_keystrokes("ctrl-a delete");
            t.settle();
            rect(&mut v, "editor-trouble");
            assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), source);
            v.simulate_input("Scalping");
            t.settle();
            rect(&mut v, "editor-trouble");
            assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), source);
            click(&mut v, "editor-done");
            t.settle();
            check_taken(&mut v, &ed, &source);
            v.simulate_keystrokes("escape");
            t.settle();
            assert!(v.debug_bounds("editor-trouble").is_none());
            assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), source);
            click(&mut v, "editor-save-as");
            t.settle();
            v.simulate_keystrokes("ctrl-a");
            v.simulate_input("another");
            t.settle();
            // These are the only two values the session can persist. Never give it the field.
            let (name, record) = ed.read_with(&t.cx, |e, _| {
                (e.name.clone(), serde_json::to_value(&e.record).unwrap())
            });
            gpui::AnyWindowHandle::from(t.window)
                .update(&mut t.cx, |_, window, cx| {
                    gate::end(&t.backend, window, cx);
                    window.remove_window();
                })
                .unwrap();
            drop(v);
            drop(ed);
            let mut reopened = Terminal::open(t.cx.clone(), t.backend.clone(), GROUP, NORMAL, None);
            let resumed = mount_record(
                &mut reopened,
                PresetMode::Manual,
                name,
                serde_json::from_value(record).unwrap(),
            );
            let mut restored = view(&reopened);
            rect(&mut restored, "editor-name");
            assert_eq!(
                resumed.read_with(&reopened.cx, |e, _| e.name.clone()),
                source
            );
            assert!(restored.debug_bounds("editor-trouble").is_none());
        },
    );
}

/// Invalid and taken labels stay in the editor. A focused field owns Delete.
#[test]
fn name_edit_and_a_taken_suggestion_never_delete_a_selected_panel() {
    run(
        concat!(
            module_path!(),
            "::name_edit_and_a_taken_suggestion_never_delete_a_selected_panel"
        ),
        |t| {
            let ed = edit_pairs(t);
            let mut v = view(t);
            click(&mut v, "editor-block-Orders");
            t.settle();
            click(&mut v, "editor-name");
            v.simulate_keystrokes("ctrl-a delete");
            t.settle();
            rect(&mut v, "editor-trouble");
            rect(&mut v, "editor-block-Orders");
            assert!(ed.read_with(&t.cx, |e, _| e.name.is_empty()));
            v.simulate_input("Scalping");
            t.settle();
            rect(&mut v, "editor-trouble");
            ed.update(&mut t.cx, |e, cx| {
                e.issue = Some(Issue::Name(NameIssue::Invalid));
                cx.notify();
            });
            t.settle();
            rect(&mut v, "editor-trouble");
            assert!(v.debug_bounds("editor-retry").is_none());
            click(&mut v, "editor-done");
            t.settle();
            check_taken(&mut v, &ed, "Scalping 2");
            ed.update(&mut t.cx, Editor::undo);
            t.settle();
            ed.read_with(&t.cx, |e, _| {
                assert_eq!(e.name, "Pairs");
                assert!(!e.record.draft.can_undo());
                assert_eq!(e.record.draft.view().dock.panel_names(), ["Orders"]);
            });
            rect(&mut v, "editor-block-Orders");
        },
    );
}

/// The minimum pane still exposes the same 36-pixel grid and keeps its labels out of the fields.
#[test]
fn form_pitch_and_field_bounds_hold_in_all_languages_at_maximum_zoom() {
    run(
        concat!(
            module_path!(),
            "::form_pitch_and_field_bounds_hold_in_all_languages_at_maximum_zoom"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            let mut v = view(t);
            v.simulate_resize(size(px(1094.), px(606.)));
            v.update(|w, app| {
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
                    app,
                );
                w.set_content_zoom(2., app);
            });
            t.settle();
            click(&mut v, "editor-block-Orders");
            assert_eq!(
                ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                Some("Orders")
            );
            for lang in Language::ALL {
                rust_i18n::set_locale(lang.code());
                ed.update(&mut t.cx, |_, cx| cx.notify());
                t.settle();
                let pane = rect(&mut v, "editor-pane");
                let first = rect(&mut v, "editor-field-cores");
                let second = rect(&mut v, "editor-field-real");
                assert_eq!(second.top() - first.top(), px(36.));
                for (label, field) in [("editor-label-cores", first), ("editor-label-real", second)]
                {
                    let title = rect(&mut v, label);
                    assert!(title.left() >= pane.left() && title.right() + px(9.) <= field.left());
                    assert!(field.size.width >= px(128.) && field.right() <= pane.right());
                    assert!(title.size.height <= px(32.));
                }
            }
        },
    );
}
