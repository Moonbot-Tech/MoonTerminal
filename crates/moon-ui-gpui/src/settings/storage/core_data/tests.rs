//! "Data by core" merge and layout tests.
//!
//! Explicit imports (no `use super::*`, which would bring in gpui's `test` macro).

use std::collections::{BTreeSet, HashMap};

use super::super::super::connections::ConnEntry;
use super::{
    COUNT_HEADS, CoreCounts, CoreLine, Group, Kind, Kinds, Line, core_row, count_widths,
    deletion_pairs, head_row, lines, merge,
};

fn line(uid: u64, name: &str, group: Group) -> CoreLine {
    CoreLine {
        counts: CoreCounts {
            uid,
            ..CoreCounts::default()
        },
        name: name.to_string(),
        group,
        syncing: None,
    }
}

fn core_entry(uid: u64) -> ConnEntry {
    ConnEntry::CoreRow {
        draft_index: 0,
        core_id: uid,
        uid,
        active: true,
        indented: true,
    }
}

/// A core present in only one store still gets a row, and the report name wins over the
/// strategies one.
///
/// Breaks on: `core_data.rs:merge` building rows from the report replica alone. A core deleted
/// from Connections whose reports are gone but whose strategy history stayed is exactly the ghost
/// a user comes to remove, and it would be invisible.
#[test]
fn every_store_contributes_its_cores() {
    let mut strategies = HashMap::new();
    strategies.insert(
        1,
        moon_core::strat_db::CoreStratCounts {
            name: "Old".into(),
            heads: 3,
            versions: 40,
        },
    );
    strategies.insert(
        2,
        moon_core::strat_db::CoreStratCounts {
            name: "OnlyStrat".into(),
            heads: 1,
            versions: 2,
        },
    );
    let traces = HashMap::from([(3, 7)]);
    let warnings = HashMap::from([(1, 5)]);

    let rows = merge(
        vec![(1, "New".into(), 100)],
        strategies,
        traces,
        HashMap::new(),
        warnings,
    );

    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0],
        CoreCounts {
            uid: 1,
            stored_name: "New".into(),
            reports: 100,
            strategies: 3,
            versions: 40,
            traces: 0,
            warnings: 5,
        }
    );
    assert_eq!(rows[1].stored_name, "OnlyStrat");
    assert_eq!(rows[2].traces, 7);
    assert!(rows[2].stored_name.is_empty());
}

/// Configured cores follow the Connections tree and its order; every other core follows under one
/// section, by name; each group knows its own cores for its checkbox.
///
/// Breaks on: `core_data.rs:lines` sorting cores by itself instead of taking the Connections
/// order, dropping the cores that are not in Connections — the ghosts this list exists for — or
/// crediting a core to the wrong group, which makes a group's checkbox select another group's
/// cores.
#[test]
fn cores_follow_the_connections_tree_then_the_rest() {
    let entries = vec![
        ConnEntry::GroupHeader {
            name: "default".into(),
            active: true,
            icon: 0,
            member_count: 2,
        },
        ConnEntry::ExchangeHeader {
            group_index: 0,
            exchange_index: 0,
            caption: "Binance Futures".into(),
            member_count: 2,
            identified: true,
        },
        core_entry(4),
        core_entry(3),
        ConnEntry::GroupHeader {
            name: "second".into(),
            active: true,
            icon: 1,
            member_count: 1,
        },
        ConnEntry::ExchangeHeader {
            group_index: 1,
            exchange_index: 0,
            caption: "Gate".into(),
            member_count: 1,
            identified: true,
        },
        core_entry(9),
    ];
    let cores: HashMap<u64, CoreLine> = [
        line(3, "b", Group::Connected),
        line(4, "a", Group::Offline),
        line(9, "z", Group::Connected),
        line(23, "AAA", Group::Archive),
        line(7, "aaa", Group::Archive),
    ]
    .into_iter()
    .map(|c| (c.counts.uid, c))
    .collect();

    let out = lines(&entries, cores, "archive");
    let shape: Vec<String> = out
        .iter()
        .map(|l| match l {
            Line::Group { name, uids, .. } => format!("{name}:{uids:?}"),
            Line::Section { caption, count, .. } => format!("[{caption} {count}]"),
            Line::Core(c) => c.counts.uid.to_string(),
        })
        .collect();
    assert_eq!(
        shape,
        [
            "default:[4, 3]",
            "[Binance Futures 2]",
            "4",
            "3",
            "second:[9]",
            "[Gate 1]",
            "9",
            "[archive 2]",
            "7",
            "23",
        ]
    );
}

/// A failed trace writer must not prevent the independent fills deletion.
#[test]
fn exit_archive_is_deleted_directly_by_storage() {
    let source = include_str!("delete.rs");
    assert!(source.contains("exit_fills::forget_core"));
    let mut erased = Vec::new();
    assert!(!super::delete::delete_archives(
        &[7, 8],
        |uid| {
            erased.push(uid);
            true
        },
        |_| false
    ));
    assert_eq!(erased, [7, 8]);
    assert!(!super::delete::delete_archives(
        &[7, 8],
        |uid| uid != 7,
        |_| true
    ));
    assert!(super::delete::delete_archives(&[7, 8], |_| true, |_| true));
}

/// A core with only recorded executions still needs a selectable Storage row.
#[test]
fn exit_archive_participates_in_per_core_counts() {
    assert!(include_str!("../core_data.rs").contains("exit_fills::orders_by_core"));
    let rows = merge(
        vec![],
        HashMap::new(),
        HashMap::from([(1, 2)]),
        HashMap::from([(1, 3), (2, 4)]),
        HashMap::new(),
    );
    assert_eq!(
        rows.iter().map(|r| (r.uid, r.traces)).collect::<Vec<_>>(),
        [(1, 5), (2, 4)]
    );
}

/// A core whose catch-up is running cannot be chosen.
///
/// Breaks on: `CoreLine::selectable` ignoring `syncing`. A page requested before the wipe lands
/// after it and records a frontier from the dead download, so the next interruption resumes
/// above a hole — the defect this section exists to repair.
#[test]
fn a_downloading_core_is_not_selectable() {
    let mut core = line(1, "a", Group::Connected);
    assert!(core.selectable());
    core.syncing = Some("43%".into());
    assert!(!core.selectable());
}

/// The delete request is the selected cores crossed with the kinds that are on.
///
/// A core whose catch-up is running is in the selection and still contributes nothing: a page
/// from that download would land under the wipe. The expected pairs are written out here, not
/// produced by a second walk of the same lines.
///
/// Breaks on: `deletion_pairs` keeping a syncing core, dropping an archive core, or emitting a
/// kind whose box is off.
#[test]
fn delete_request_is_the_selected_cores_crossed_with_the_kinds() {
    let mut syncing = line(2, "sync", Group::Connected);
    syncing.syncing = Some("10%".into());
    let rows = vec![
        Line::Core(line(1, "a", Group::Connected)),
        Line::Core(syncing),
        Line::Core(line(3, "c", Group::Archive)),
    ];
    let selected = BTreeSet::from([1, 2, 3]);
    let kinds = Kinds {
        reports: true,
        strategies: false,
        traces: true,
        warnings: false,
    };

    let pairs = deletion_pairs(&rows, &selected, kinds);

    assert_eq!(
        pairs,
        vec![
            (1, Kind::Reports),
            (1, Kind::Traces),
            (3, Kind::Reports),
            (3, Kind::Traces),
        ]
    );
}

/// The list's heading row over one core, in the page's body box.
struct ListProbe {
    width: f32,
}

impl gpui::Render for ListProbe {
    /// Draw the production rows in the settings pages' face.
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, Styled, div, px};
        let p = moon_ui::MoonPalette::active(cx);
        let widths = count_widths(cx);
        let mut core = line(1, "CORE_A", Group::Archive);
        core.counts.reports = 123_456;
        core.counts.traces = 123_456;
        core.counts.warnings = 123_456;
        div()
            .debug_selector(|| "list".into())
            .w(px(self.width))
            .font_family(crate::design::ui_font())
            .text_size(crate::design::t_body(cx))
            .child(head_row(div(), widths, p, cx))
            .child(div().h(px(32.0)).child(core_row(
                &gpui::WeakEntity::new_invalid(),
                &core,
                false,
                widths,
                p,
                cx,
            )))
    }
}

/// Every count heading keeps clear of the column before it, as wide as its own numbers' column,
/// inside the narrowest Settings window.
#[gpui::test]
fn count_headings_do_not_touch_in_any_language(cx: &mut gpui::TestAppContext) {
    use super::super::super::layout_probe::{SIZES, body_box};
    use crate::test_scale::{DISPLAY_SCALES, bounds_of, draw_at};
    crate::test_locale::warm();
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for scale in DISPLAY_SCALES {
            for size in SIZES {
                let width = cx.update(|cx| body_box(size, cx).0);
                let mut visual = draw_at(cx, size, scale, ListProbe { width });
                let at = format!("{} x{scale} {size:?}", language.code());
                let list = bounds_of(&mut visual, "list".into());
                for (i, key) in COUNT_HEADS.into_iter().enumerate() {
                    let head = bounds_of(&mut visual, format!("core-data-head-{i}"));
                    let cell = bounds_of(&mut visual, format!("core-data-row-{i}"));
                    let text = visual.update(|_, cx| {
                        crate::design::ui_caption_text_width(cx, &rust_i18n::t!(key), 400.0)
                    });
                    assert!(
                        text + 4.0 <= f32::from(head.size.width),
                        "{key} runs into its neighbour: {text} in {head:?} ({at})"
                    );
                    assert_eq!(
                        head.size.width, cell.size.width,
                        "{key} is not as wide as its numbers' column ({at})"
                    );
                    assert!(
                        head.origin.x >= list.origin.x && head.right() <= list.right(),
                        "{key} left the page ({at})"
                    );
                }
                visual.update(|window, _| window.remove_window());
            }
        }
    }
}
