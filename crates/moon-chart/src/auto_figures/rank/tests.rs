use super::*;

/// A market named `<exchange>:<coin>` whose coin is what follows the colon.
fn at(market: &'static str, distance_atr: Option<f64>) -> Candidate<&'static str, &'static str> {
    Candidate {
        market,
        coin: market.split(':').nth(1).unwrap_or(market),
        distance_atr,
    }
}

/// Ranked candidates one ATR apart, in the order given.
fn ranked(markets: &[&'static str]) -> Vec<Candidate<&'static str, &'static str>> {
    markets
        .iter()
        .enumerate()
        .map(|(i, m)| at(m, Some(i as f64)))
        .collect()
}

/// The markets [`fill_cells`] puts in each cell.
fn grid(
    ranked: &[Candidate<&'static str, &'static str>],
    shown: &[Option<&'static str>],
    cells: usize,
) -> Vec<Option<&'static str>> {
    fill_cells(ranked, shown, cells)
        .into_iter()
        .map(|c| c.map(|ix| ranked[ix].market))
        .collect()
}

/// Nearest first by the size of the distance, whichever side the line is on; equal distances by
/// coin and then market; an unknown distance, a NaN and an infinity after every real one. The order
/// is the same from any order of input.
///
/// Breakage: the signed distance sorted (a line 9 ATR below price first), an unknown distance read
/// as zero, or ties left in reading order, which would swap two cells on every scan.
#[test]
fn markets_sort_by_distance_with_unknown_last() {
    let expected = [
        "b:NEAR", "a:TIE", "b:TIE", "a:ZED", "b:FAR", "a:INF", "b:NAN", "a:NONE",
    ];
    let mut v = vec![
        at("a:NONE", None),
        at("b:FAR", Some(-9.0)),
        at("a:ZED", Some(1.0)),
        at("b:NAN", Some(f64::NAN)),
        at("b:TIE", Some(-1.0)),
        at("a:INF", Some(f64::NEG_INFINITY)),
        at("a:TIE", Some(1.0)),
        at("b:NEAR", Some(-0.1)),
    ];
    for _ in 0..v.len() {
        v.rotate_left(1);
        let mut sorted = v.clone();
        sort_by_distance(&mut sorted);
        let got: Vec<_> = sorted.iter().map(|c| c.market).collect();
        assert_eq!(got, expected);
    }
}

/// Four cells keep a market down to the sixth place. E ranks sixth and stays where it was, though
/// four markets rank above it; F ranks seventh and gives its cell up to the best newcomer. The
/// cells of the markets that stay do not move.
///
/// Breakage: the best four taken afresh (E lost, everything reshuffled), the window one place off,
/// or a newcomer put anywhere but a freed cell.
#[test]
fn a_market_keeps_its_cell_within_one_and_a_half_grids() {
    let r = ranked(&["x:A", "x:B", "x:C", "x:D", "x:G", "x:E", "x:F", "x:H"]);
    let shown = [Some("x:E"), Some("x:F"), Some("x:B"), Some("x:H")];
    assert_eq!(
        grid(&r, &shown, 4),
        [Some("x:E"), Some("x:A"), Some("x:B"), Some("x:C")]
    );
}

/// Before the first grid, and past the size of a shrunk one, there is nothing to keep; a grown grid
/// fills its new cells; a market gone from the ranking frees its cell; and with fewer markets than
/// cells the rest stay empty instead of closing up.
///
/// Breakage: the kept markets compacted to the front (every chart moves when one disappears), or a
/// panic on a grid of another size.
#[test]
fn cells_are_filled_in_place() {
    let r = ranked(&["x:A", "x:B", "x:C"]);
    assert_eq!(grid(&r, &[], 2), [Some("x:A"), Some("x:B")]);
    assert_eq!(
        grid(&r, &[Some("x:C"), None, Some("x:B")], 1),
        [Some("x:A")],
        "C is third of one cell's two places"
    );
    assert_eq!(
        grid(&r, &[Some("x:GONE"), Some("x:C")], 5),
        [Some("x:A"), Some("x:C"), Some("x:B"), None, None]
    );
    assert!(grid(&r, &[Some("x:A")], 0).is_empty());
    assert_eq!(grid(&[], &[Some("x:A")], 2), [None, None]);
}

/// One coin has one cell. Its first listing is taken for a new cell; the listing on screen stays
/// when another exchange's comes to rank above it, and is not joined by it.
///
/// Breakage: the coin twice on the grid, or its cell jumping from exchange to exchange with every
/// tick of difference between them.
#[test]
fn a_coin_is_shown_once_across_exchanges() {
    let r = ranked(&["bin:BTC", "byb:BTC", "bin:ETH", "byb:ETH", "bin:SOL"]);
    assert_eq!(
        grid(&r, &[], 3),
        [Some("bin:BTC"), Some("bin:ETH"), Some("bin:SOL")]
    );
    assert_eq!(
        grid(&r, &[Some("byb:ETH"), None, Some("byb:BTC")], 3),
        [Some("byb:ETH"), Some("bin:SOL"), Some("byb:BTC")]
    );
    assert_eq!(
        grid(&r, &[Some("byb:BTC"), Some("bin:BTC")], 2),
        [Some("byb:BTC"), Some("bin:ETH")]
    );
}

/// The places a market may fall are counted in coins: with two cells the third place is the last
/// one kept, and C is third behind A and B however many exchanges list those two. D, fourth, is not
/// kept.
///
/// Breakage: listings counted instead of coins — a coin traded on five exchanges would push the
/// charts below it off the grid.
#[test]
fn listings_of_one_coin_take_one_place() {
    let r = ranked(&["a:A", "b:A", "c:A", "a:B", "b:B", "a:C", "a:D"]);
    let kept = grid(&r, &[Some("a:C"), Some("a:D")], 2);
    assert_eq!(kept, [Some("a:C"), Some("a:A")]);
    // Its own better listing does not count against a market either.
    let r = ranked(&["a:A", "a:B", "a:C", "b:C"]);
    assert_eq!(
        grid(&r, &[None, Some("b:C")], 2),
        [Some("a:A"), Some("b:C")]
    );
}

/// The cell keeps its timeframe while its line is within 1.25 of the nearest one's distance, and
/// changes past that; a timeframe without a line is never chosen, and one shown is kept when no
/// timeframe has a line.
///
/// Breakage: the timeframe flipping between two near-equal distances, a signed distance compared,
/// or an unknown one read as the nearest.
#[test]
fn a_cell_changes_timeframe_only_for_a_clearly_nearer_line() {
    let at = |m15, h1, h4| [(TfId::M15, m15), (TfId::H1, h1), (TfId::H4, h4)];
    let by_tf = at(Some(-2.0), Some(1.6), None);
    assert_eq!(nearest_tf(&by_tf, None), Some(TfId::H1));
    assert_eq!(nearest_tf(&by_tf, Some(TfId::M15)), Some(TfId::M15));
    assert_eq!(nearest_tf(&by_tf, Some(TfId::H4)), Some(TfId::H1));
    let further = at(Some(-2.1), Some(1.6), Some(f64::NAN));
    assert_eq!(nearest_tf(&further, Some(TfId::M15)), Some(TfId::H1));
    let none = at(None, None, None);
    assert_eq!(nearest_tf(&none, Some(TfId::H4)), Some(TfId::H4));
    assert_eq!(nearest_tf(&none, None), None);
}

/// A level price turned at once ranks behind one it turned at twice unless it is much nearer; a line that
/// is no level — sloped, a period's high, a round price — stands where it is.
///
/// Breakage: the weight on every line, which would only rescale the ranking, or lost with the sign for a
/// level below price.
#[test]
fn a_level_of_one_touch_ranks_farther_away() {
    let line = |shape, touches: usize, tag| Found {
        shape,
        touches: vec![
            super::super::Touch {
                t_ms: 1.0,
                price: 1.0
            };
            touches
        ],
        strength: 1.0,
        first_ms: 1.0,
        last_ms: 1.0,
        broken: None,
        touch_volume: 0.0,
        tolerance_frac: 0.0,
        tag,
        origin: None,
    };
    let level = FoundShape::Horizontal { price: 1.0 };
    let sloped = FoundShape::Sloped {
        t0_ms: 0.0,
        p0: 1.0,
        t1_ms: 1.0,
        p1: 1.0,
    };
    let lone = line(level, 1, None);
    assert_eq!([0.5, -0.5].map(|d| ranked_at(&lone, d)), [2.0, -2.0]);
    let high = Some(super::super::LineTag::High);
    for other in [
        line(level, 2, None),
        line(level, 1, high),
        line(level, 0, None),
        line(sloped, 1, None),
    ] {
        assert_eq!(ranked_at(&other, -0.5), -0.5, "{other:?}");
    }
}
