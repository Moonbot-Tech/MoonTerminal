use super::*;

const ENTRY_S: i64 = 1_700_000_000;
const MINUTE_MS: i64 = 60_000;

/// A fitted frame is the trade itself, and takes in only the neighbours within one trade-length.
///
/// Breakage: a neighbour beyond the reach stretching the frame would make the subject a sliver;
/// one within it left out would sit off-screen while its lines are drawn.
#[test]
fn a_fitted_frame_is_the_trade_plus_the_neighbours_within_reach() {
    let entry = ENTRY_S * 1_000;
    let close = entry + 10 * MINUTE_MS;
    let subject = trade_span(None, entry, close);
    assert_eq!(subject, (entry, close));
    // Alone: exactly the trade.
    assert_eq!(fit_frame(subject, []), Some((entry, close)));
    // Within reach on both sides: taken in. Beyond it: left out.
    let near_before = (entry - 8 * MINUTE_MS, entry - 2 * MINUTE_MS);
    let near_after = (close + 3 * MINUTE_MS, close + 9 * MINUTE_MS);
    let far = (close + 11 * MINUTE_MS, close + 20 * MINUTE_MS);
    assert_eq!(
        fit_frame(subject, [near_before, far, near_after]),
        Some((near_before.0, near_after.1))
    );
    // A neighbour touching the reach's edge counts; one starting one ms past it does not.
    let edge = (close + 10 * MINUTE_MS, close + 30 * MINUTE_MS);
    assert_eq!(fit_frame(subject, [edge]), Some((entry, edge.1)));
    let past = (close + 10 * MINUTE_MS + 1, close + 30 * MINUTE_MS);
    assert_eq!(fit_frame(subject, [past]), Some((entry, close)));
}

/// The span starts where the entry order was placed only when the archive says so and that
/// instant precedes the fill; otherwise at the fill.
#[test]
fn a_trade_span_starts_at_the_placement_when_the_archive_holds_it() {
    let fill = ENTRY_S * 1_000;
    let close = fill + MINUTE_MS;
    assert_eq!(
        trade_span(Some(fill - 3 * MINUTE_MS), fill, close),
        (fill - 3 * MINUTE_MS, close)
    );
    assert_eq!(
        trade_span(Some(fill + 5_000), fill, close),
        (fill, close),
        "a later stamp is noise"
    );
    assert_eq!(trade_span(None, fill, close), (fill, close));
    assert_eq!(
        fit_frame(trade_span(None, fill, fill), []),
        Some((fill, fill))
    );
    assert_eq!(fit_frame((close, fill), []), None);
}

/// The entry-line start is the earliest own entry point; inherited and exit lines do not count.
#[test]
fn the_entry_placement_comes_from_the_own_entry_line_only() {
    use moon_core::feed::{ArchivedLineKind, ArchivedOrderTrace};
    let line = |own: bool, kind: ArchivedLineKind, points: Vec<(f64, f64)>| ArchivedOrderTrace {
        own,
        kind,
        stop_price: None,
        stop_time_ms: None,
        points,
    };
    let lines = [
        line(true, ArchivedLineKind::Exit, vec![(10.0, 1.0)]),
        line(false, ArchivedLineKind::Entry, vec![(20.0, 1.0)]),
        line(
            true,
            ArchivedLineKind::Entry,
            vec![(50.0, 1.0), (40.0, 1.0)],
        ),
    ];
    assert_eq!(entry_set_ms(&lines), Some(40));
    assert_eq!(entry_set_ms(&lines[..2]), None);
    assert_eq!(
        fit_price_range([1.5, f32::NAN, 0.0, 2.5, 0.5]),
        Some((0.5, 2.5))
    );
    assert_eq!(fit_price_range([]), None);
}

#[test]
fn a_window_opens_on_the_trade_itself_not_on_the_fixed_context() {
    // A five-second trade: the fixed context would be three hours wide around it.
    let (entry, exit) = (1_700_000_000_000, 1_700_000_005_000);
    let opened = opening_frame(entry, exit, None).expect("a valid trade frames");
    assert_eq!(opened, ((entry, exit), FIT_PAD));
    // The fit switch's wider span wins once the traces resolved it.
    let fitted = (entry - 10_000, exit);
    assert_eq!(
        opening_frame(entry, exit, Some(fitted)),
        Some((fitted, FIT_PAD))
    );
    // A same-instant trade frames on the point, never on the three-hour fallback.
    let point = fit_frame((entry, entry), []);
    assert_eq!(
        opening_frame(entry, entry, point),
        opening_frame(entry, entry, None)
    );
    assert_eq!(
        opening_frame(entry, entry, None),
        Some(((entry, entry), FIT_PAD))
    );
    assert_eq!(opening_frame(exit, entry, None), None);
}

#[test]
fn a_remembered_scale_opens_only_when_it_holds_both_fills() {
    assert_eq!(opening_scale(None, 100.0, 101.0), None);
    assert_eq!(opening_scale(Some(0.1), 100.0, 101.0), Some(0.1));
    // Fills 18% apart cannot both show inside a 10% band: Auto takes the opening frame.
    assert_eq!(opening_scale(Some(0.1), 100.0, 120.0), None);
}

/// A wide replay edge candle must not displace the fills from a fixed opening window.
#[test]
fn a_wide_edge_candle_does_not_hide_fills_at_the_remembered_scale() {
    let mut view = moon_chart::view::ChartView::new(0.0);
    assert!(view.show_time_range(1_000.0, 61_000.0, 800.0, FIT_PAD));
    let pct = opening_scale(Some(0.1), 100.0, 104.0).expect("the fills fit 10%");
    let (fill_center, fill_range) =
        opening_price_window(Some(pct), 100.0, 104.0).expect("fixed opening window");
    // These are the low and high contributed by a one-minute candle at the replay edge.
    let visible = Some((99.0, 260.0));
    view.set_scale_percent(pct);
    view.set_y_window(fill_center, fill_range);
    view.update_y(1_000_000.0, 400.0, visible, None);
    let (center, range) = view.y_window();
    assert!(100.0 > center - range / 2.0 && 104.0 < center + range / 2.0);
    assert_eq!(center, 102.0);
    assert!((range - 10.2).abs() < 1e-5);

    view.pan_y_px(400.0, 1_000_016.0);
    assert_ne!(view.y_window().0, 102.0);
    view.set_scale_percent(pct);
    view.set_y_window(fill_center, fill_range);
    view.update_y(1_000_032.0, 400.0, visible, None);
    assert_eq!(view.y_window(), (center, range));
}

/// Using a fixed Y window in Auto would discard the existing visible-range fit.
#[test]
fn a_point_trade_centers_at_its_price_and_auto_leaves_the_fit_to_the_chart() {
    assert_eq!(
        opening_price_window(Some(0.5), 128.0, 128.0),
        Some((128.0, 64.0))
    );
    assert_eq!(opening_price_window(None, 128.0, 128.0), None);
    let fallback = opening_scale(Some(0.1), 100.0, 120.0);
    assert_eq!(opening_price_window(fallback, 100.0, 120.0), None);
}
