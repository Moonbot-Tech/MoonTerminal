//! One list for Main's chart and the Screener's Levels tab: what an existing profile keeps, what a
//! reset and a copy leave alone, and what goes through the file.

use super::super::{
    AF_ROWS_MAX, AutoFigurePreset, AutoFigureRow, AutoFigureSet, AutoFiguresCfg, DetectorKind,
    DetectorParams, ExtremePeriod, LevelRule, PeriodExtremeParams, RowDetector, presets,
};
use crate::config::chart_defaults::ChartTabKind;
use crate::config::layout::WindowLayout;

const MAIN: AutoFigureSet = AutoFigureSet::Chart(ChartTabKind::Main);
const LEVELS: AutoFigureSet = AutoFigureSet::LevelGrid;

/// What the chart draws of the layout's Main list.
fn drawn(layout: &WindowLayout) -> Vec<AutoFigureRow> {
    let rows = &layout.auto_figures.rows;
    rows.iter()
        .filter(|row| row.visible)
        .map(unmarked)
        .collect()
}

fn unmarked(row: &AutoFigureRow) -> AutoFigureRow {
    AutoFigureRow {
        picks_coins: false,
        ..row.clone()
    }
}

/// What the Levels tab picks coins by.
fn picking(layout: &WindowLayout) -> Vec<AutoFigureRow> {
    layout.picking_figures().rows
}

fn saved(layout: &WindowLayout) -> String {
    toml::to_string(layout).expect("the layout writes")
}

fn loaded(text: &str) -> WindowLayout {
    toml::from_str(text).expect("the layout reads")
}

/// A layout file as a build before the Levels tab wrote it, with this list on Main.
fn older_file(rows: &[AutoFigureRow]) -> String {
    #[derive(serde::Serialize)]
    struct Old<'a> {
        auto_figures: OldCfg<'a>,
    }
    #[derive(serde::Serialize)]
    struct OldCfg<'a> {
        opacity: f32,
        rows: &'a [AutoFigureRow],
    }
    let text = toml::to_string(&Old {
        auto_figures: OldCfg { opacity: 0.6, rows },
    })
    .expect("writes");
    assert!(!text.contains("picks_coins"));
    text
}

/// `text` after such a build opened it and saved it: every key it does not know is gone.
fn through_an_older_build(text: &str) -> String {
    let mut doc: toml::Table = toml::from_str(text).expect("valid TOML");
    doc.remove("screener_levels");
    if let Some(cfg) = doc
        .get_mut("auto_figures")
        .and_then(toml::Value::as_table_mut)
    {
        cfg.remove("level_rows_added");
        let rows = cfg.get_mut("rows").and_then(toml::Value::as_array_mut);
        for row in rows.into_iter().flatten() {
            let row = row.as_table_mut().expect("a row is a table");
            row.remove("picks_coins");
            let detector = row["detector"]
                .as_table_mut()
                .expect("and so is a detector");
            detector.remove("rule");
            detector.remove("tolerance_by_tf");
        }
    }
    doc.to_string()
}

/// A row nobody ships.
fn own_row(name: &str) -> AutoFigureRow {
    AutoFigureRow {
        name: name.into(),
        ..AutoFigurePreset::TrendLines.row()
    }
}

/// A new user's list is the chart's shipped rows, then the Levels tab's six others (levels, trend
/// lines, the week's, the month's, the year's and all history's extremes); the 24-hour extremes are
/// one row for both.
#[test]
fn a_new_profile_has_one_row_for_what_both_places_use() {
    let layout = WindowLayout::default();
    let rows = &layout.auto_figures.rows;
    let marks: Vec<_> = rows.iter().map(|r| (r.visible, r.picks_coins)).collect();
    assert_eq!(
        marks,
        [
            (true, false),
            (true, true),
            (false, true),
            (false, true),
            (false, true),
            (false, true),
            (false, true),
            (false, true)
        ]
    );
    assert_eq!(drawn(&layout), AutoFiguresCfg::shipped().rows);
    assert_eq!(rows[1].preset, Some(AutoFigurePreset::Extremes24h));
    // Which is what the profiles without the key, and with nothing edited under it, open with.
    for text in ["", "[auto_figures]\n", "auto_figures = 7\n"] {
        assert_eq!(loaded(text).auto_figures, layout.auto_figures, "{text:?}");
    }
    // Nothing of it is frozen in the file: a better default still reaches this user.
    let text = saved(&layout);
    let doc: toml::Table = toml::from_str(&text).expect("valid TOML");
    let written = doc["auto_figures"].as_table().expect("a table");
    assert_eq!(
        written.keys().map(String::as_str).collect::<Vec<_>>(),
        ["level_rows_added"]
    );
    assert_eq!(loaded(&text).auto_figures, layout.auto_figures);
}

/// A list saved before the tab existed is drawn by the chart exactly as before — rows, order,
/// parameters, hidden ones, switch and opacity — whether it is long, edited, emptied on purpose or
/// as long as a list may be, and the tab gets all its rows.
///
/// Breakage: the tab's rows added visible, a user's row replaced by the shipped one it resembles,
/// or a full list losing its last row to the limit.
#[test]
fn an_existing_list_keeps_every_row_and_gains_the_levels_tabs() {
    let mut hidden = own_row("Hidden");
    hidden.visible = false;
    let mut clusters = presets::level_rows().remove(0);
    let RowDetector::Known(DetectorParams::Swing(params)) = &mut clusters.detector else {
        panic!("the levels are a swing row");
    };
    params.rule = LevelRule::Clusters;
    params.tolerance_by_tf = false;
    let lists: [Vec<AutoFigureRow>; 4] = [
        Vec::new(),
        vec![own_row("Mine"), hidden, AutoFigurePreset::Extremes24h.row()],
        // Drawn on the chart by the chart's own rule, so it is not the Levels tab's row.
        vec![clusters],
        (0..64).map(|n| own_row(&n.to_string())).collect(),
    ];
    for old in lists {
        let layout = loaded(&older_file(&old));
        let list = &layout.auto_figures;
        let kept: Vec<_> = list.rows[..old.len()].iter().map(unmarked).collect();
        assert_eq!(kept, old);
        assert!(list.rows[old.len()..].iter().all(|r| !r.visible));
        assert_eq!((list.enabled, list.opacity), (true, 0.6));
        assert_eq!(picking(&layout).len(), 7);
        // Both ways of using the list see the same thing on the next start.
        assert_eq!(loaded(&saved(&layout)).auto_figures, *list);
    }
}

/// Rows the user removed, and a list he emptied, stay so across restarts.
///
/// Breakage: the tab's rows added on every start rather than once.
#[test]
fn removed_rows_do_not_come_back() {
    let mut layout = WindowLayout::default();
    let mut cfg = layout.auto_figures_of(LEVELS);
    cfg.rows.retain(|row| row.visible);
    cfg.rows[1].picks_coins = false;
    layout.set_auto_figures_of(LEVELS, cfg);
    // The list is now what a profile that never heard of the tab has.
    assert_eq!(layout.auto_figures.rows, AutoFiguresCfg::shipped().rows);
    let again = loaded(&saved(&loaded(&saved(&layout))));
    assert_eq!(again.auto_figures, layout.auto_figures);
    assert!(picking(&again).is_empty());

    let empty = AutoFiguresCfg {
        rows: Vec::new(),
        ..layout.auto_figures_of(MAIN)
    };
    layout.set_auto_figures_of(MAIN, empty);
    assert!(loaded(&saved(&layout)).auto_figures.rows.is_empty());
}

/// An older build that opens the file and saves it leaves the tab's rows off the chart and without
/// their marks; back here they are marked again, not doubled, and the chart never changes.
///
/// Breakage: the rows added on top of the ones already in the list, one set per visit to the older
/// build, or the levels losing their rule there for good.
#[test]
fn an_older_build_in_between_doubles_nothing() {
    let mut layout = WindowLayout::default();
    for edited in [false, true] {
        if edited {
            let mut cfg = layout.auto_figures_of(MAIN);
            cfg.rows.insert(0, own_row("Mine"));
            layout.set_auto_figures_of(MAIN, cfg);
        }
        let before = layout.auto_figures.rows.clone();
        let mut text = saved(&layout);
        for _ in 0..2 {
            text = through_an_older_build(&text);
            let old: toml::Table = toml::from_str(&text).expect("valid TOML");
            assert!(!text.contains("picks_coins"), "{old:?}");
            layout = loaded(&text);
            assert_eq!(layout.auto_figures.rows, before);
            text = saved(&layout);
        }
    }
}

/// The two places share the rows and nothing else: the opacity is each one's own, and the chart's
/// master switch says nothing of what coins are picked by.
///
/// Breakage: switching the figures off on the chart emptying the grid.
#[test]
fn rows_are_shared_and_the_switch_and_opacity_are_not() {
    let mut layout = WindowLayout::default();
    let mut from_levels = layout.auto_figures_of(LEVELS);
    from_levels.opacity = 0.8;
    from_levels.rows.push(LEVELS.added(own_row("Mine")));
    assert!(layout.set_auto_figures_of(LEVELS, from_levels.clone()));
    assert!(!layout.set_auto_figures_of(LEVELS, from_levels));
    let main = layout.auto_figures_of(MAIN);
    assert!(main.enabled);
    assert_eq!(main.opacity, AutoFiguresCfg::shipped().opacity);
    assert_eq!(main.rows.last().map(|r| r.name.as_str()), Some("Mine"));
    assert_eq!(drawn(&layout), AutoFiguresCfg::shipped().rows);

    let mut from_chart = main;
    from_chart.modifier_only = false;
    from_chart.enabled = false;
    from_chart.rows.last_mut().expect("the new row").visible = true;
    assert!(layout.set_auto_figures_of(MAIN, from_chart));
    assert_eq!(drawn(&layout).len(), 3);
    let back = loaded(&saved(&layout));
    assert_eq!(back.auto_figures, layout.auto_figures);
    let levels = back.picking_figures();
    assert!(!back.auto_figures.enabled);
    assert_eq!((levels.enabled, levels.opacity), (true, 0.8));
    // Both marks and neither are all kept, and what picks coins is drawn in the cell.
    assert_eq!(levels.rows.len(), 8);
    assert!(levels.rows.iter().all(AutoFigureRow::is_drawn));
    // The other kinds of chart have lists of their own.
    assert_eq!(back.stored_auto_figures(ChartTabKind::AddTo), None);
}

/// A reset gives back what its own place shipped with and keeps the other place's rows, edited
/// ones included.
#[test]
fn a_reset_keeps_the_other_places_rows() {
    let wide = AutoFigureRow::new(DetectorParams::PeriodExtreme(PeriodExtremeParams {
        period: ExtremePeriod::Last48h,
        ..PeriodExtremeParams::default()
    }));
    let edited = || {
        let mut layout = WindowLayout::default();
        let mut cfg = layout.auto_figures_of(LEVELS);
        cfg.opacity = 1.0;
        cfg.rows.remove(0);
        // Used in both places, and no longer the shipped one.
        cfg.rows[0] = AutoFigureRow {
            picks_coins: true,
            ..wide.clone()
        };
        cfg.rows.push(own_row("Chart"));
        cfg.rows.push(LEVELS.added(own_row("Levels")));
        layout.set_auto_figures_of(LEVELS, cfg);
        layout
    };

    let mut layout = edited();
    let picked = picking(&layout);
    assert!(layout.reset_auto_figures_of(MAIN));
    assert_eq!(drawn(&layout), AutoFiguresCfg::shipped().rows);
    assert_eq!(picking(&layout), picked);
    assert_eq!(layout.picking_figures().opacity, 1.0);

    let mut layout = edited();
    let on_chart = drawn(&layout);
    assert!(layout.reset_auto_figures_of(LEVELS));
    assert_eq!(drawn(&layout), on_chart);
    let shipped = WindowLayout::default().picking_figures();
    let reset = layout.picking_figures();
    assert_eq!(reset.opacity, shipped.opacity);
    assert_eq!(reset.rows.len(), shipped.rows.len());
    assert!(shipped.rows.iter().all(|row| reset.rows.contains(row)));

    // Both, in either order, are the shipped list.
    layout.reset_auto_figures_of(MAIN);
    assert_eq!(layout.auto_figures, WindowLayout::default().auto_figures);
    assert!(!layout.reset_auto_figures_of(MAIN));
    assert!(!layout.reset_auto_figures_of(LEVELS));
}

/// Main's list copied to another kind of chart takes no row and no mark of the Levels tab along,
/// and a list copied to Main leaves the tab what it picks coins by.
#[test]
fn a_copy_never_carries_the_levels_tabs_share() {
    let mut layout = WindowLayout::default();
    let main = layout.auto_figures_of(MAIN);
    assert!(layout.copy_auto_figures(ChartTabKind::AddTo, main));
    let addto = layout.auto_figures_for(ChartTabKind::AddTo).clone();
    assert_eq!(addto, AutoFiguresCfg::shipped());

    let picked = picking(&layout);
    let other = AutoFiguresCfg {
        opacity: 1.0,
        rows: vec![own_row("Mine"), AutoFigurePreset::Extremes24h.row()],
        ..addto
    };
    assert!(layout.copy_auto_figures(ChartTabKind::Main, other.clone()));
    assert_eq!(layout.auto_figures.opacity, 1.0);
    assert_eq!(drawn(&layout), other.rows);
    assert_eq!(picking(&layout), picked);
    assert_eq!(layout.auto_figures.rows.len(), 8);
}

/// The list never grows past the limit, whatever is put into it: a row over it would be cut on the
/// next read, and which one that is nobody chose.
#[test]
fn a_full_list_takes_no_more() {
    let mut full = AutoFiguresCfg {
        rows: (0..AF_ROWS_MAX).map(|n| own_row(&n.to_string())).collect(),
        ..AutoFiguresCfg::shipped()
    };
    full.reset_picking();
    assert_eq!(full.rows.len(), AF_ROWS_MAX);
    assert!(full.rows.iter().all(|row| row.visible));
}

/// Of the rows marked for the tab the horizontal levels choose the coins, whichever rule finds them;
/// the trend lines and the extremes — of 24 hours, the week, the month, the year, all history — are
/// drawn. A trader who marked no levels still gets a grid,
/// by what he did mark — a level row he only draws on the chart does not take it from him.
///
/// Breakage: every marked row ranking again — a trend line is nearer on most coins and picks the grid;
/// or a grid with nothing to rank by once the levels are unmarked.
#[test]
fn levels_choose_the_coins_and_the_rest_is_drawn() {
    let choosing = |cfg: &AutoFiguresCfg| -> Vec<usize> {
        let marked = (0..cfg.rows.len()).filter(|&ix| cfg.rows[ix].picks_coins);
        marked.filter(|&ix| cfg.chooses_coins(ix)).collect()
    };
    let mut cfg = WindowLayout::default().auto_figures_of(LEVELS);
    let levels = cfg
        .rows
        .iter()
        .position(|row| {
            row.picks_coins && (row.detector.known().unwrap().kind() == DetectorKind::Swing)
        })
        .expect("the tab ships with levels");
    assert_eq!(choosing(&cfg), [levels]);
    let mut second = AutoFigurePreset::Levels1h.row();
    second.picks_coins = true;
    cfg.rows.push(second);
    assert_eq!(choosing(&cfg), [levels, cfg.rows.len() - 1]);

    for row in &mut cfg.rows {
        row.picks_coins &= !(row.detector.known().unwrap().kind() == DetectorKind::Swing);
    }
    let marked = cfg.rows.iter().filter(|row| row.picks_coins).count();
    assert_eq!((choosing(&cfg).len(), marked), (6, 6));
    assert!(!cfg.chooses_coins(cfg.rows.len()));
}

/// The Levels tab's calendar highs and lows — week, month, year, all history — are drawn in its
/// cells and choose no coin, while its levels still do.
///
/// Breakage: a calendar row ranking the grid — the month's high stands near price on many coins
/// and would decide it, which the owner ruled out (only levels rank).
#[test]
fn the_calendar_rows_are_drawn_and_choose_nothing() {
    let layout = WindowLayout::default();
    assert!(
        layout
            .picking_figures()
            .rows
            .iter()
            .all(AutoFigureRow::is_drawn)
    );
    let cfg = layout.auto_figures_of(LEVELS);
    let periods: Vec<ExtremePeriod> = cfg
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.picks_coins)
        .filter_map(|(ix, row)| match row.detector.known() {
            Some(DetectorParams::PeriodExtreme(p)) => {
                assert!(!cfg.chooses_coins(ix), "{:?}", p.period);
                Some(p.period)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        periods,
        [
            ExtremePeriod::Last24h,
            ExtremePeriod::Week,
            ExtremePeriod::Month,
            ExtremePeriod::Year,
            ExtremePeriod::AllTime
        ]
    );
    let main = AutoFiguresCfg::shipped();
    assert!(
        main.rows.iter().all(|row| !matches!(
            row.detector.known(),
            Some(DetectorParams::PeriodExtreme(p)) if p.period.reads_days()
        )),
        "the chart ships without them"
    );
}
