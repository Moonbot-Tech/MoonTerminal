use super::*;

const MIN: i64 = 60_000;
const DAY: i64 = 24 * 60 * MIN;

/// Thirty days over a thousand pixels: 43 minutes a pixel.
const MONTH: Axis = Axis {
    period: (0, 30 * DAY),
    width: 1000.0,
};

fn mark(trade: usize, at_ms: i64, lane: usize, is_plus: bool) -> Mark {
    Mark {
        trade,
        at_ms,
        lane,
        is_plus,
    }
}

/// Twenty minutes of a month still have a frame with both edges and a body to take, wherever they
/// are, and a wide interval has its own width.
#[test]
fn a_sliver_keeps_a_frame_that_can_be_taken() {
    for from in [0, 10 * DAY, 30 * DAY - 20 * MIN] {
        let (left, right) = MONTH.frame((from, from + 20 * MIN));
        assert_eq!(right - left, MIN_FRAME_W, "from {from}");
        assert!(left >= 0.0 && right <= MONTH.width);
        assert_eq!(grip_at((left, right), left), Some(Grip::Left));
        assert_eq!(grip_at((left, right), right), Some(Grip::Right));
        assert_eq!(
            grip_at((left, right), (left + right) / 2.0),
            Some(Grip::Body)
        );
    }
    assert_eq!(MONTH.frame((3 * DAY, 6 * DAY)), (100.0, 200.0));
    assert_eq!(MONTH.frame((-DAY, 60 * DAY)), (0.0, 1000.0));
    assert_eq!(grip_at((100.0, 200.0), 300.0), None);
}

/// Taking the frame moves nothing by itself, however much wider it is than its interval.
#[test]
fn a_drag_starts_from_where_the_interval_was() {
    let shown = (10 * DAY, 10 * DAY + 20 * MIN);
    for grip in [Grip::Left, Grip::Right, Grip::Body] {
        assert_eq!(MONTH.dragged(grip, shown, 0.0), shown);
    }
    let moved = MONTH.dragged(Grip::Body, shown, 100.0);
    assert_eq!(moved, (13 * DAY, 13 * DAY + 20 * MIN), "keeps its length");
}

/// The frame stops at the ends of the period, and an edge short of the other one.
#[test]
fn a_drag_stays_in_the_period() {
    let shown = (10 * DAY, 11 * DAY);
    assert_eq!(MONTH.dragged(Grip::Body, shown, -9e5), (0, DAY));
    assert_eq!(MONTH.dragged(Grip::Body, shown, 9e5), (29 * DAY, 30 * DAY));
    assert_eq!(MONTH.dragged(Grip::Left, shown, -9e5), (0, 11 * DAY));
    assert_eq!(MONTH.dragged(Grip::Right, shown, 9e5), (10 * DAY, 30 * DAY));
    let (from, to) = MONTH.dragged(Grip::Left, shown, 9e5);
    assert_eq!((from, to), (11 * DAY - 30_000, 11 * DAY));
    let (from, to) = MONTH.dragged(Grip::Right, shown, -9e5);
    assert_eq!((from, to), (10 * DAY, 10 * DAY + 30_000));
}

/// A chart zoomed out past the period keeps its length when the strip moves it.
#[test]
fn an_interval_longer_than_the_period_is_not_cut() {
    let shown = (-DAY, 40 * DAY);
    assert_eq!(MONTH.dragged(Grip::Body, shown, 50.0), (0, 41 * DAY));
    assert_eq!(MONTH.dragged(Grip::Left, shown, 0.0), shown);
}

/// A click goes to the moment under it with the length kept.
#[test]
fn a_click_centres_the_interval() {
    let shown = (0, 2 * DAY);
    assert_eq!(MONTH.centred(shown, MONTH.at(500.0)), (14 * DAY, 16 * DAY));
    assert_eq!(MONTH.centred(shown, MONTH.at(0.0)), (0, 2 * DAY));
}

/// Trades of one column are one notch that holds every one of them, both halves of it and each
/// lane apart; none is lost, and each is told by its own place among the trades.
#[test]
fn trades_of_one_pixel_are_one_notch() {
    let marks = [
        mark(1, DAY, 0, true),
        mark(2, DAY + MIN, 1, true),
        mark(4, DAY + 2 * MIN, 0, false),
        mark(5, DAY + 3 * MIN, 0, true),
        mark(6, 20 * DAY, 0, true),
        mark(9, 30 * DAY, 0, true),
    ];
    let notches = MONTH.notches(&marks);
    let held: usize = notches.iter().map(|notch| notch.marks.len()).sum();
    assert_eq!(held, marks.len());
    assert_eq!(notches.len(), 4);
    assert_eq!(notches[0].marks, [1, 4, 5]);
    assert_eq!((notches[0].up, notches[0].down), (true, true));
    assert_eq!((notches[1].lane, notches[1].down), (1, false));
    let x = notches[1].x;
    assert_eq!(notch_at(&notches, 1, x), Some(1), "the lane under the hand");
    assert_eq!(notch_at(&notches, 0, 400.0), None);
}

/// Minutes of a month are seen, and stretches that meet are one.
#[test]
fn a_stretch_is_wide_enough_to_see() {
    let held = [
        (DAY, DAY + 20 * MIN),
        (DAY + 30 * MIN, DAY + 40 * MIN),
        (20 * DAY, 23 * DAY),
        (30 * DAY - MIN, 30 * DAY),
    ];
    let painted = MONTH.stretches(&held);
    assert_eq!(painted.len(), 3);
    assert!(painted.iter().all(|(from, to)| to - from >= 2.0));
    assert!(painted[2].1 <= MONTH.width);
}

/// The line breaks where no candle is held and spans the whole height.
#[test]
fn the_price_line_breaks_at_a_hole() {
    let hour = 60 * MIN;
    let closes: Vec<(i64, f32)> = (0..48)
        .filter(|at| !(10..20).contains(at))
        .map(|at| (at * hour, 100.0 + at as f32))
        .collect();
    let axis = Axis {
        period: (0, 2 * DAY),
        width: 480.0,
    };
    let pieces = price_line(axis, &closes, hour);
    assert_eq!(pieces.len(), 2);
    assert_eq!(pieces[0][0].1, 0.0);
    assert_eq!(pieces[1].last().map(|point| point.1), Some(1.0));
    assert!(price_line(axis, &[], hour).is_empty());
}

/// Dates stand no closer than their words, and a period of a day is told by its hours.
#[test]
fn dates_are_as_close_as_their_words() {
    let step = date_step(MONTH, 50.0);
    assert_eq!(step, DateStep::Days(2));
    assert!(MONTH.x(2 * DAY) >= 50.0);
    let day = Axis {
        period: (0, DAY),
        width: 300.0,
    };
    assert_eq!(date_step(day, 50.0), DateStep::Hours(6));
    let year = Axis {
        period: (0, 365 * DAY),
        width: 200.0,
    };
    assert_eq!(date_step(year, 50.0), DateStep::Days(90));
}

/// An interval that hangs over the end of the period follows the pointer and is not pushed in.
#[test]
fn a_touch_does_not_push_an_overhanging_interval() {
    let shown = (29 * DAY, 32 * DAY);
    assert_eq!(MONTH.dragged(Grip::Body, shown, 1.0), shown);
    let (from, _) = MONTH.dragged(Grip::Body, shown, -10.0);
    assert!(from < shown.0);
}

/// A closer look than the chart frames is centred where it was asked for.
#[test]
fn a_click_from_a_super_zoom_is_centred() {
    let (from, to) = MONTH.centred((0, 2_000), 10 * DAY);
    assert_eq!((from + to) / 2, 10 * DAY);
    assert_eq!(to - from, 30_000);
}
