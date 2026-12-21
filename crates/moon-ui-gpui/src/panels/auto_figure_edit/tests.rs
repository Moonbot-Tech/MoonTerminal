//! The editor's field table, its kind switch and its preview calculation.

use moon_core::config::auto_figures::{
    AutoFigurePreset, AutoFigureRow, BrokenPolicy, DetectorKind, DetectorParams, ExtremePeriod,
    LevelRule, PeriodExtremeParams, RowDetector, TfId, TfSource,
};
use moon_core::config::{ChartTheme, WindowLayout};

use super::fields::{NumField, StatedIn, parse_number, set_tolerance, tolerance_of};
use super::preview::{
    MAX_BARS, MIN_BARS, compute, demo_bars, demo_formation_bars, demo_swing, preview_tf,
};
use super::{row_position, row_title, switch_detector, used_like};

/// A fixed Wednesday noon, UTC: well inside a day and a week, so "today" and "this week" both
/// have closed bars.
const NOON: f64 = 1_763_553_600_000.0;

fn row_of(kind: DetectorKind) -> AutoFigureRow {
    AutoFigureRow::new(kind.default_params())
}

/// `kind`'s default row with its touch tolerance in ATR — the same row for a kind without one.
fn atr_row_of(kind: DetectorKind) -> AutoFigureRow {
    let mut row = row_of(kind);
    if let RowDetector::Known(d) = &mut row.detector {
        set_tolerance(d, StatedIn::Atr);
    }
    row
}

/// Which numbers each detector shows is the editor's whole layout rule: a field shown on a kind
/// that ignores it is a control that changes nothing — and a tolerance shown in the unit the row
/// does not read is one too. Mutation: let `BodyBreaks` answer for a swing, a period extreme answer
/// a lookback, or the `%` tolerance answer on a row in ATR.
#[test]
fn each_detector_shows_exactly_its_own_numbers() {
    let shown = |row: AutoFigureRow| {
        NumField::DETECTOR
            .into_iter()
            .filter(|f| f.has(&row))
            .collect::<Vec<_>>()
    };
    use NumField::*;
    assert_eq!(
        shown(row_of(DetectorKind::Swing)),
        vec![Lookback, PivotLeft, PivotRight, Tolerance, MinTouches]
    );
    assert_eq!(
        shown(atr_row_of(DetectorKind::Swing)),
        vec![Lookback, PivotLeft, PivotRight, ToleranceAtr, MinTouches]
    );
    assert_eq!(
        shown(row_of(DetectorKind::PeriodExtreme)),
        Vec::<NumField>::new()
    );
    assert_eq!(
        shown(row_of(DetectorKind::Trend)),
        vec![
            Lookback, PivotLeft, PivotRight, Tolerance, MinTouches, BodyBreaks, SlopeMin, SlopeMax
        ]
    );
    assert_eq!(
        shown(atr_row_of(DetectorKind::Trend)),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            ToleranceAtr,
            MinTouches,
            BodyBreaks,
            SlopeMin,
            SlopeMax
        ]
    );
    assert_eq!(
        shown(row_of(DetectorKind::Squeeze)),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            Tolerance,
            MinTouches,
            TrendTouches,
            TrendTolerance,
            Pressed
        ]
    );
    // One unit for both halves of the formation.
    assert_eq!(
        shown(atr_row_of(DetectorKind::Squeeze)),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            ToleranceAtr,
            MinTouches,
            TrendTouches,
            TrendToleranceAtr,
            Pressed
        ]
    );
    assert_eq!(
        shown(row_of(DetectorKind::VolumeProfile)),
        vec![ValueArea, NakedPocDays, Bins]
    );
    assert_eq!(
        shown(row_of(DetectorKind::PeriodLevel)),
        Vec::<NumField>::new()
    );
    assert_eq!(shown(row_of(DetectorKind::RoundLevels)), vec![RoundRange]);
    assert_eq!(
        shown(row_of(DetectorKind::Formation)),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            Tolerance,
            SideTouches,
            MinBars,
            ParallelWidth,
            ImpulsePct,
            ImpulseBars,
            FlagMaxBars,
            DoubleTolerance,
            DoubleDepth
        ]
    );
    // One unit for the touches and a double's equality alike.
    assert_eq!(
        shown(atr_row_of(DetectorKind::Formation)),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            ToleranceAtr,
            SideTouches,
            MinBars,
            ParallelWidth,
            ImpulsePct,
            ImpulseBars,
            FlagMaxBars,
            DoubleToleranceAtr,
            DoubleDepth
        ]
    );
}

/// A formation row shows the numbers of the kinds it looks for, and only those: the pole and the
/// flag cap with flags on, a double's tolerance and depth with doubles on, the touch tolerance,
/// the per-side touches and the parallel band with any two-line kind. The presets are the worked
/// cases: the double-top row has no touch tolerance, the flag row no double depth.
///
/// Mutation: answer `ImpulsePct` without reading `flag`, or the touch tolerance on a row of
/// doubles alone — a field that then changes nothing the row reads.
#[test]
fn a_formation_row_shows_the_numbers_of_its_kinds() {
    let shown = |row: AutoFigureRow| {
        NumField::DETECTOR
            .into_iter()
            .filter(|f| f.has(&row))
            .collect::<Vec<_>>()
    };
    use NumField::*;
    assert_eq!(
        shown(AutoFigurePreset::DoubleTops.row()),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            MinBars,
            DoubleTolerance,
            DoubleDepth
        ]
    );
    assert_eq!(
        shown(AutoFigurePreset::Flags.row()),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            Tolerance,
            SideTouches,
            MinBars,
            ParallelWidth,
            ImpulsePct,
            ImpulseBars,
            FlagMaxBars
        ]
    );
    assert_eq!(
        shown(AutoFigurePreset::Triangles.row()),
        vec![
            Lookback,
            PivotLeft,
            PivotRight,
            Tolerance,
            SideTouches,
            MinBars,
            ParallelWidth
        ]
    );
}

/// Every field a row shows writes the number it then reads back, for every kind and both
/// tolerance units — the table's `get` and `set` name the same struct field — and a field the row
/// does not show writes nothing. Mutation: point one `set` arm at a neighbour (the squeeze's
/// tolerance into its sloped half's, an ATR share into the `%` field), or let `set` write a
/// tolerance of the unit the row does not read.
#[test]
fn every_shown_field_writes_what_it_reads() {
    for kind in DetectorKind::ALL {
        for row in [row_of(kind), atr_row_of(kind)] {
            for field in NumField::ALL {
                let mut row = row.clone();
                row.style.zone = Some(0.2);
                if !field.has(&row) {
                    let before = row.clone();
                    assert!(!field.set(&mut row, 7.0), "{field:?} wrote into {kind:?}");
                    assert_eq!(row, before, "{field:?} changed {kind:?}");
                    continue;
                }
                assert!(field.set(&mut row, 7.0), "{field:?} on {kind:?}");
                assert_eq!(field.get(&row), Some(7.0), "{field:?} on {kind:?}");
            }
        }
    }
}

/// A number is written as typed and only repaired on the way out: "1" on the way to "150" must not
/// snap to the lookback floor under the reader's fingers. Mutation: sanitize inside `set`.
#[test]
fn a_typed_number_is_kept_until_the_row_is_sanitized() {
    let mut row = row_of(DetectorKind::Swing);
    assert!(NumField::Lookback.set(&mut row, 1.0));
    assert_eq!(NumField::Lookback.get(&row), Some(1.0));
    row.sanitize();
    assert!(NumField::Lookback.get(&row).unwrap() >= 10.0);
}

/// A number too big for an `f32` field ("1e39" parses as a finite `f64`) is stored as the largest
/// finite `f32`, never as infinity, and the next keystroke still writes. A row that already holds
/// a non-finite value keeps the field, and typing repairs it.
///
/// Mutation: a plain `as f32` (the row holds infinity), or presence judged by the value — the
/// field then answers `None`, `set` refuses every later keystroke and the form hides the field.
#[test]
fn a_huge_number_never_makes_a_field_unwritable() {
    let mut row = row_of(DetectorKind::Swing);
    let typed = parse_number("1e39", false).expect("a finite f64");
    assert!(NumField::Tolerance.set(&mut row, typed));
    let stored = NumField::Tolerance.get(&row).expect("still a number");
    assert!(stored.is_finite());
    assert!(NumField::Tolerance.set(&mut row, 0.5));
    assert_eq!(NumField::Tolerance.get(&row), Some(0.5));

    if let RowDetector::Known(DetectorParams::Swing(p)) = &mut row.detector {
        p.tolerance_pct = f32::INFINITY;
    }
    assert!(
        NumField::Tolerance.has(&row),
        "the field is still the row's"
    );
    assert_eq!(NumField::Tolerance.get(&row), None, "nothing printable");
    assert!(NumField::Tolerance.set(&mut row, 0.25));
    assert_eq!(NumField::Tolerance.get(&row), Some(0.25));
    // Not a number at all is still refused, and a field the row lacks still writes nothing.
    assert!(!NumField::Tolerance.set(&mut row, f64::INFINITY));
    assert!(!NumField::BodyBreaks.set(&mut row, 3.0));
}

/// Mutation: drop the comma replacement — a Russian or Ukrainian keyboard types "0,25".
#[test]
fn a_decimal_comma_parses_and_garbage_does_not() {
    assert_eq!(parse_number(" 0,25 ", false), Some(0.25));
    assert_eq!(parse_number("12", true), Some(12.0));
    assert_eq!(parse_number("abc", false), None);
    assert_eq!(parse_number("inf", false), None);
}

/// A broken-bar count exists only under `Keep`. Mutation: answer it under `Remove`.
#[test]
fn the_broken_bar_count_follows_the_policy() {
    let mut row = row_of(DetectorKind::Swing);
    assert!(NumField::BrokenBars.get(&row).is_some());
    if let moon_core::config::auto_figures::RowDetector::Known(DetectorParams::Swing(p)) =
        &mut row.detector
    {
        p.broken = BrokenPolicy::Remove;
    }
    assert_eq!(NumField::BrokenBars.get(&row), None);
}

/// Switching to a day's extremes pulls a daily pin down to a timeframe the detector can answer
/// on, so the dropdown never shows a choice the new kind refuses. Mutation: skip the cap.
#[test]
fn switching_kinds_caps_a_pinned_timeframe() {
    let mut row = row_of(DetectorKind::Swing);
    row.tf = TfSource::Fixed(TfId::D1);
    switch_detector(&mut row, DetectorKind::PeriodExtreme);
    assert_eq!(row.tf, TfSource::Fixed(TfId::H4));
    assert_eq!(
        row.detector.known().map(DetectorParams::kind),
        Some(DetectorKind::PeriodExtreme)
    );
}

/// The user's name wins over the preset's, which wins over the detector's.
#[test]
fn a_row_is_titled_by_its_own_name_first() {
    // The dictionary's first lookup needs a deep stack; warm it on a thread that has one.
    crate::test_locale::warm();
    let mut row = AutoFigurePreset::Levels4h.row();
    assert_eq!(
        row_title(&row),
        rust_i18n::t!("auto_figures.preset.levels_4h")
    );
    row.name = "Mine".to_string();
    assert_eq!(row_title(&row), "Mine");
    let plain = row_of(DetectorKind::Trend);
    assert_eq!(row_title(&plain), rust_i18n::t!("auto_figures.kind.trend"));
}

/// The demo series is a pure function of its arguments and ends on the last CLOSED bar — a
/// preview that shifted between two renders would flicker. Mutation: seed the jitter from a clock.
#[test]
fn the_demo_series_is_deterministic_and_closed() {
    let a = demo_bars(TfId::M15, 200, NOON, demo_swing(200));
    let b = demo_bars(TfId::M15, 200, NOON, demo_swing(200));
    assert_eq!(a, b);
    let last = a.last().unwrap();
    assert!(last.t_open_ms + TfId::M15.ms() as f64 <= NOON);
    assert!(
        a.iter()
            .all(|c| c.low <= c.open.min(c.close) && c.high >= c.open.max(c.close))
    );
}

/// The demo candles are built so that every shipped detector finds something: a preview that
/// draws nothing for the default rows would show the reader nothing to judge — the volume, period
/// and round-price presets included. Mutation: flatten
/// the demo series, drop the take selection, or take the turnover off the demo bars (the volume
/// presets then have no profile).
#[test]
fn every_default_detector_finds_something_on_the_demo_candles() {
    let theme = ChartTheme::default();
    for preset in AutoFigurePreset::ALL {
        let mut row = preset.row();
        row.sanitize();
        let data = compute(&row, NOON, &theme).expect("a known detector");
        let summary = data.summary;
        assert!(summary.found > 0, "{preset:?} found nothing");
        assert!(
            summary.kept > 0 && summary.kept <= summary.found,
            "{preset:?}"
        );
        assert!(!data.spec.lines.is_empty(), "{preset:?} drew nothing");
    }
}

/// The rows the Levels tab picks coins by are edited in the same dialog, so each finds something on the
/// demo candles too.
///
/// Mutation: a demo series whose turns stand no farther apart than the twenty bars these rows ask for.
#[test]
fn the_levels_tab_s_rows_find_something_on_the_demo_candles() {
    let theme = ChartTheme::default();
    for row in WindowLayout::default().picking_figures().rows {
        let data = compute(&row, NOON, &theme).expect("a known detector");
        assert!(data.summary.kept > 0, "{:?} drew nothing", row.detector);
    }
}

/// A level that lives until the first wick reads no right side of a turn and no least number of touches,
/// and one with its timeframe's own tolerance no number of its own: none of them is offered. Back at the
/// other choices every number is there as it was.
///
/// Mutation: a field shown that changes nothing, or a tolerance lost on the way through "by timeframe".
#[test]
fn a_level_row_shows_the_numbers_its_rule_reads() {
    use NumField::*;
    let shown = |row: &AutoFigureRow| {
        let fields = NumField::DETECTOR.into_iter();
        fields.filter(|f| f.has(row)).collect::<Vec<_>>()
    };
    let mut row = atr_row_of(DetectorKind::Swing);
    let before = row.clone();
    let edit = |row: &mut AutoFigureRow, rule, tolerance| {
        let RowDetector::Known(d) = &mut row.detector else {
            panic!("a known row");
        };
        set_tolerance(d, tolerance);
        assert_eq!(tolerance_of(d), Some(tolerance));
        if let DetectorParams::Swing(p) = d {
            p.rule = rule;
        }
    };
    edit(&mut row, LevelRule::FirstWick, StatedIn::ByTf);
    assert_eq!(shown(&row), [Lookback, PivotLeft]);
    edit(&mut row, LevelRule::FirstWick, StatedIn::Pct);
    assert_eq!(shown(&row), [Lookback, PivotLeft, Tolerance]);
    edit(&mut row, LevelRule::Clusters, StatedIn::ByTf);
    assert_eq!(shown(&row), [Lookback, PivotLeft, PivotRight, MinTouches]);
    edit(&mut row, LevelRule::Clusters, StatedIn::Atr);
    assert_eq!(row, before);
}

/// Each formation preset finds its OWN kind on the demo series it previews on — not merely
/// something — so the preview shows the reader the pattern the row is named for.
///
/// Mutation: hand a formation row the ordinary demo series (no channel, no flag, no double top is
/// current on it), or lay a scenario out so its pattern is broken or past its apex at the last bar.
#[test]
fn each_formation_preset_finds_its_own_kind_on_its_demo() {
    use moon_chart::auto_figures::{DetectCtx, LineTag};
    for (preset, tag) in [
        (AutoFigurePreset::Triangles, LineTag::Triangle),
        (AutoFigurePreset::Channels, LineTag::Channel),
        (AutoFigurePreset::Flags, LineTag::Flag),
        (AutoFigurePreset::DoubleTops, LineTag::DoubleTop),
    ] {
        let mut row = preset.row();
        row.sanitize();
        let params = *row.detector.known().expect("a known detector");
        let DetectorParams::Formation(fp) = params else {
            panic!("{preset:?} is not a formation row");
        };
        let tf = preview_tf(&row, &params);
        let n = (params.bars_needed(tf) as usize).clamp(MIN_BARS, MAX_BARS);
        let bars = demo_formation_bars(&fp, tf, n, NOON);
        let ctx = DetectCtx {
            tf_ms: tf.ms(),
            now_ms: NOON,
            price_tick: None,
            listed_ms: None,
        };
        let found = moon_chart::auto_figures::detect(&params, &bars, &ctx);
        assert!(
            found.iter().any(|f| f.tag == Some(tag)),
            "{preset:?}: {:?}",
            found.iter().map(|f| f.tag).collect::<Vec<_>>()
        );
    }
}

/// A week's extremes on five-minute demo bars would need thousands of them; the preview steps up
/// until the period fits. Mutation: use the row's own timeframe for a period extreme.
#[test]
fn a_long_period_previews_on_a_timeframe_that_fits_it() {
    let mut row = AutoFigureRow::new(DetectorParams::PeriodExtreme(PeriodExtremeParams {
        period: ExtremePeriod::PrevWeek,
        ..PeriodExtremeParams::default()
    }));
    row.tf = TfSource::Fixed(TfId::M5);
    let params = *row.detector.known().unwrap();
    let tf = preview_tf(&row, &params);
    assert!(tf > TfId::M5);
    assert!(params.bars_needed(tf) as usize <= MAX_BARS);
}

/// Breakage: "1,000" in a bar count read as a decimal comma — one bar, then silently clamped.
#[test]
fn thousands_separators_group_in_a_whole_number() {
    for typed in ["1,000", "1 000", "1\u{a0}000", "1_000", " 1,000 "] {
        assert_eq!(parse_number(typed, true), Some(1000.0), "{typed:?}");
    }
}

/// Breakage: every comma in a fraction treated alike — either "0,25" stops being a quarter, or
/// "1,000.5" reads as one.
#[test]
fn a_comma_is_decimal_only_when_it_is_the_only_separator() {
    assert_eq!(parse_number("0,25", false), Some(0.25));
    assert_eq!(parse_number("1,000.5", false), Some(1000.5));
    assert_eq!(parse_number("1,000,000", false), Some(1_000_000.0));
    assert_eq!(parse_number("1 000,5", false), Some(1000.5));
}

/// Main's list has two popups, on the chart and in the Screener: a mark pressed in one while the
/// row's editor is open over the other must not lose what the editor accepts, nor be undone by it.
#[test]
fn a_mark_pressed_under_the_open_editor_loses_no_edit() {
    let kept = AutoFigurePreset::Extremes24h.row();
    let other = row_of(DetectorKind::Trend);
    let pressed = AutoFigureRow {
        visible: false,
        picks_coins: true,
        ..kept.clone()
    };
    let rows = [other, pressed.clone()];
    assert_eq!(row_position(&rows, 1, &kept), Some(1));
    assert_eq!(row_position(&rows[..1], 0, &kept), None);
    // The same figure for the other place is a row of its own, and never takes this one's edit.
    assert_eq!(
        row_position(&[pressed.clone(), kept.clone()], 0, &kept),
        Some(1)
    );
    assert_eq!(row_position(&rows, 0, &kept), None, "removed, not moved");
    let edited = AutoFigureRow {
        name: "Mine".into(),
        ..kept
    };
    let written = used_like(&pressed, edited);
    assert!(!written.visible && written.picks_coins);
    assert_eq!(written.name, "Mine");
}
