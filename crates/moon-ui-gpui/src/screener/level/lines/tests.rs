//! Which line a coin stands on the grid for, and how it is told from the others.

use moon_chart::auto_figures::events::EventSet;
use moon_chart::auto_figures::scan::{MarketLine, ScanLine, ScanRow, Sought};
use moon_chart::auto_figures::{Found, FoundShape, Side, Touch};
use moon_core::config::auto_figures::{
    AutoEvent, AutoFigurePreset, AutoFigureRow, AutoFiguresCfg, BrokenPolicy, CaptionPart,
    CaptionShow, DetectorKind, DetectorParams, EventMarks, LevelRule, SwingParams, Take, TfId,
};
use moon_core::config::{ChartTheme, WindowLayout};

use super::{NearLevel, any_swept, dress, main_line};
use crate::test_locale;

/// A level at `price` of row `row_ix`, on a market at 100, its row's ATR being `atr`.
fn level(row_ix: usize, price: f64, atr: Option<f64>) -> MarketLine {
    MarketLine {
        line: ScanLine {
            row_ix,
            tf: TfId::M15,
            price,
            distance_pct: price - 100.0,
        },
        distance_atr: atr.map(|atr| (price - 100.0) / atr),
        atr,
        events: EventSet::default(),
        found: Found {
            shape: FoundShape::Horizontal { price },
            touches: Vec::new(),
            strength: 1.0,
            first_ms: 1.0,
            last_ms: 2.0,
            broken: None,
            touch_volume: 0.0,
            tolerance_frac: 0.0,
            tag: None,
            origin: None,
        },
    }
}

/// The set as shipped, its levels first.
fn shipped() -> AutoFiguresCfg {
    let mut cfg = WindowLayout::default().picking_figures();
    let levels = |row: &AutoFigureRow| {
        let known = row.detector.known();
        known.map(DetectorParams::kind) == Some(DetectorKind::Swing)
    };
    let at = cfg
        .rows
        .iter()
        .position(levels)
        .expect("levels are shipped");
    cfg.rows.swap(0, at);
    cfg
}

/// The nearest is the nearest in ATRs, the measure of the ranking: a level 1 % away is nearer than
/// one 0.5 % away where the bars are four times as large. Percent decides only without any ATR.
#[test]
fn the_nearest_line_is_the_one_the_grid_ranks_by() {
    let cfg = shipped();
    let far_in_pct = [level(0, 100.5, Some(0.5)), level(0, 99.0, Some(2.0))];
    assert_eq!(main_line(&far_in_pct, &cfg, None), Some(1));
    let no_atr = [level(0, 101.0, None), level(0, 99.5, None)];
    assert_eq!(main_line(&no_atr, &cfg, None), Some(1));
    assert_eq!(main_line(&[], &cfg, None), None);
}

/// A coin stands on the grid for a level. The trend line beside it, a hundred times nearer, is drawn and
/// no more, and a level price turned at once gives way to one it turned at twice that is a little
/// farther. With no levels in the set the other rows are what the coin stands for; with levels in it and
/// none found, it stands for nothing.
///
/// Breakage: the cell's heavy line and the distance in its header of another line than the one the
/// coin was ranked by.
#[test]
fn a_coin_stands_for_its_level_not_for_the_line_beside_it() {
    let cfg = shipped();
    let touched = |line: MarketLine, times: usize| {
        let mut line = line;
        line.found.touches = vec![
            Touch {
                t_ms: 1.0,
                price: 1.0
            };
            times
        ];
        line
    };
    let lines = [
        level(1, 100.01, Some(1.0)),
        touched(level(0, 101.0, Some(1.0)), 1),
        touched(level(0, 97.5, Some(1.0)), 2),
    ];
    assert_eq!(main_line(&lines, &cfg, None), Some(2));
    assert_eq!(main_line(&lines[..2], &cfg, None), Some(1));
    assert_eq!(main_line(&lines[..1], &cfg, None), None);
    let mut levelless = cfg;
    levelless.rows[0].picks_coins = false;
    assert_eq!(main_line(&lines, &levelless, None), Some(0));
}

/// The live price of a cell past one of its levels is what reads the market anew; on it, or past a line of
/// a row that waits for a close, it is not.
///
/// Breakage: a four-hour cell drawing a level for hours after price went through it.
#[test]
fn a_price_past_a_level_is_seen_at_once() {
    let row = |rule| ScanRow {
        row_ix: 0,
        params: DetectorParams::Swing(SwingParams {
            rule,
            broken: BrokenPolicy::Remove,
            ..SwingParams::default()
        }),
        tf: TfId::H4,
        take: Take::default(),
        marks: EventMarks::default(),
    };
    let mut line = level(0, 101.0, None);
    line.found.origin = Some(Side::Below);
    let swept = |rule, price| any_swept(std::slice::from_ref(&line), &[row(rule)], price);
    assert!(swept(LevelRule::FirstWick, 101.1));
    assert!(!swept(LevelRule::FirstWick, 101.0));
    assert!(!swept(LevelRule::Clusters, 101.1));
}

/// Percent and ATR are of one line, measured again from the price as it is now.
#[test]
fn both_distances_are_of_the_same_line() {
    let near = NearLevel {
        shape: FoundShape::Horizontal { price: 99.0 },
        atr: Some(2.0),
    };
    assert_eq!(near.distance(100.0, 0.0), Some((-1.0, Some(-0.5))));
    let (pct, atr) = near.distance(98.0, 0.0).expect("a level has a price");
    assert!((pct - 100.0 / 98.0).abs() < 1e-9);
    assert_eq!(atr, Some(0.5));
}

/// A trend line is measured where it stands NOW, not where it stood when the bars were last read:
/// on a four-hour cell that is hours ago, and the line has moved on.
#[test]
fn a_sloped_level_moves_with_the_clock() {
    let near = NearLevel {
        shape: FoundShape::Sloped {
            t0_ms: 0.0,
            p0: 100.0,
            t1_ms: 1_000.0,
            p1: 101.0,
        },
        atr: Some(1.0),
    };
    assert_eq!(near.distance(100.0, 2_000.0), Some((2.0, Some(2.0))));
    assert_eq!(near.distance(100.0, 4_000.0), Some((4.0, Some(4.0))));
}

/// The nearest line is drawn first — of two captions that would overlap the chart keeps the first —
/// with its caption although its row hides captions until a hover, at full strength and heavier;
/// the others keep their row's look at the set's opacity.
#[test]
fn the_nearest_line_stands_out() {
    let _locale = test_locale::force("en");
    let mut cfg = WindowLayout::default().picking_figures();
    let on_hover = |row: &AutoFigureRow| row.caption.show == CaptionShow::OnHover;
    let row = cfg.rows.iter().position(on_hover).expect("one is shipped");
    cfg.opacity = 0.4;
    let lines = [level(row, 105.0, Some(1.0)), level(row, 99.0, Some(1.0))];
    let dressed = dress(&lines, &cfg, None, &ChartTheme::default(), 10.0, None);
    assert_eq!(
        dressed.near.and_then(|near| near.price(100.0, 10.0)),
        Some(99.0)
    );
    let [main, other] = &dressed.figures[..] else {
        panic!("two lines, got {}", dressed.figures.len());
    };
    let caption = main.caption.as_deref().expect("the nearest is captioned");
    assert!(caption.contains("99"), "{caption}");
    assert!(other.caption.is_none());
    assert!(main.figure.thickness > other.figure.thickness);
    assert_eq!((main.figure.color[3], other.figure.color[3]), (255, 102));
}

/// A line of a row that is not in the set any more — the set was edited a moment ago — is left out
/// rather than drawn in a neighbour's style.
#[test]
fn a_line_without_its_row_is_not_drawn() {
    let cfg = WindowLayout::default().picking_figures();
    let gone = [level(7, 99.0, Some(1.0))];
    let dressed = dress(&gone, &cfg, None, &ChartTheme::default(), 10.0, None);
    assert!(dressed.figures.is_empty());
}

/// A coin picked by an event stands on the grid for the line that shows it, however near another one
/// is, and the caption says which event it is; once it is over, for the nearest line again. A row that
/// writes events itself is left to its own words.
///
/// Breakage: the nearest line drawn heavier than the one the coin was picked for.
#[test]
fn a_coin_picked_by_an_event_stands_for_its_line() {
    let _locale = test_locale::force("en");
    let mut cfg = shipped();
    let mut lines = [level(0, 100.1, Some(1.0)), level(0, 98.0, Some(1.0))];
    lines[1].events.insert(AutoEvent::Breakout);
    lines[1].events.insert(AutoEvent::Approach);
    let caption = |cfg: &_, event| {
        let dressed = dress(&lines, cfg, event, &ChartTheme::default(), 10.0, None);
        let level = dressed.near.and_then(|near| near.price(100.0, 10.0));
        let text = dressed.figures[0].caption.clone().expect("captioned");
        (level, text.to_string())
    };
    let (level, text) = caption(&cfg, Some(Sought::Breakout));
    assert_eq!(level, Some(98.0));
    assert!(text.starts_with("Breakout · "), "{text}");
    for event in [None, Some(Sought::FalseBreak)] {
        let (level, text) = caption(&cfg, event);
        assert_eq!(level, Some(100.1));
        assert!(!text.contains("reak"), "{text}");
    }
    cfg.rows[0].caption.parts.push(CaptionPart::Event);
    let (_, text) = caption(&cfg, Some(Sought::Breakout));
    assert!(text.ends_with("Approach, Breakout"), "{text}");

    // The shipped squeeze row is named as its event is.
    cfg.rows[0] = AutoFigurePreset::Squeeze.row();
    lines[1].events.insert(AutoEvent::Squeeze);
    let squeezed = dress(
        &lines,
        &cfg,
        Some(Sought::Squeeze),
        &ChartTheme::default(),
        10.0,
        None,
    );
    let text = squeezed.figures[0].caption.clone().expect("captioned");
    assert_eq!(text.matches("Squeeze").count(), 1, "{text}");
}
