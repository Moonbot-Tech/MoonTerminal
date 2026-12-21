//! What the grid's scan reads and what it says of a market.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use moon_chart::auto_figures::rank::fill_cells;
use moon_chart::auto_figures::scan::Sought;
use moon_core::config::WindowLayout;
use moon_core::config::auto_figures::{
    AutoFigureRow, AutoFiguresCfg, DetectorParams, RoundGrid, RoundLevelsParams, TfId, TfSource,
};
use moon_core::feed::ExchangeId;
use moon_core::market::mini_bars::MarketRows;
use moon_core::market::{ChartCandle, ScreenerRow};
use moon_core::session::CoreId;

use super::super::prefs::{CellTf, SortBy};
use super::super::select::{MarketId, Near, Offer, Ranking};
use super::super::source::ScanSource;
use super::{LevelScan, TfRows};

/// 2024-01-01 00:00 UTC.
const T0: i64 = 1_704_067_200_000;
const M5: i64 = 300_000;
const DAY: i64 = 86_400_000;

/// Round prices: one bar is all the history they need, and on closes near 3.5 the only one within
/// reach on the half grid is 3.5 itself.
fn round_row(tf: TfSource) -> AutoFigureRow {
    AutoFigureRow {
        tf,
        ..AutoFigureRow::new(DetectorParams::RoundLevels(RoundLevelsParams {
            grid: RoundGrid::Half,
            ..RoundLevelsParams::default()
        }))
    }
}

fn set(rows: Vec<AutoFigureRow>) -> AutoFiguresCfg {
    AutoFiguresCfg {
        rows,
        ..AutoFiguresCfg::shipped()
    }
}

/// Every market trades 3.4 .. 3.6 up to `until_ms`, closing at 3.45 before `crossed_ms` and at 3.55
/// from then on; a market in `lost` cannot be read.
struct Fake {
    from_ms: i64,
    until_ms: i64,
    crossed_ms: i64,
    lost: Option<&'static str>,
    reads: RefCell<Vec<(String, Vec<u32>)>>,
}

impl Fake {
    fn until(until_ms: i64) -> Self {
        Self {
            from_ms: 0,
            until_ms,
            crossed_ms: i64::MAX,
            lost: None,
            reads: RefCell::default(),
        }
    }
}

impl ScanSource for Fake {
    fn exchange(&self, _core: CoreId, _market: &str) -> Option<String> {
        Some("4:00000000".into())
    }

    fn read_rows(
        &self,
        _exchange: &str,
        market: &str,
        native_kinds: &[u32],
        from_ms: i64,
        _to_ms: i64,
    ) -> Option<MarketRows> {
        self.reads
            .borrow_mut()
            .push((market.to_string(), native_kinds.to_vec()));
        if self.lost == Some(market) {
            return None;
        }
        let first = from_ms.max(self.from_ms).div_euclid(M5) + 1;
        Some(MarketRows {
            real: (first..self.until_ms / M5)
                .map(|n| ChartCandle {
                    t_open_ms: (n * M5) as f64,
                    open: 3.45,
                    high: 3.6,
                    low: 3.4,
                    close: match n * M5 < self.crossed_ms {
                        true => 3.45,
                        false => 3.55,
                    },
                    volume: 1.0,
                    quote_volume: 1.0,
                })
                .collect(),
            ..MarketRows::default()
        })
    }
}

fn offers(markets: &[&str]) -> Vec<Offer> {
    markets
        .iter()
        .map(|market| {
            let row = ScreenerRow {
                market: market.to_string(),
                identity: market.to_string(),
                ask: 3.45,
                vol_24h: 1.0,
                ..ScreenerRow::default()
            };
            Offer::of(row, ExchangeId { code: 4, dex: 0 }, 1, Some(1.0), 0.0).expect("an offer")
        })
        .collect()
}

fn on(cfg: &AutoFiguresCfg, tfs: &[TfId]) -> Vec<TfRows> {
    looking_for(cfg, tfs, None)
}

fn looking_for(cfg: &AutoFiguresCfg, tfs: &[TfId], event: Option<Sought>) -> Vec<TfRows> {
    tfs.iter().map(|&tf| TfRows::new(cfg, tf, event)).collect()
}

fn run(source: &Fake, markets: &[&str], sets: Vec<TfRows>, now_ms: i64) -> LevelScan {
    run_after(source, markets, sets, HashMap::new(), now_ms)
}

/// A scan after a ranking that found `held`.
fn run_after(
    source: &Fake,
    markets: &[&str],
    sets: Vec<TfRows>,
    held: HashMap<MarketId, Near>,
    now_ms: i64,
) -> LevelScan {
    let mut scan = LevelScan::new(offers(markets), sets, held, now_ms);
    while !scan.finished() {
        scan.step(source, Duration::ZERO);
    }
    scan
}

/// The row that follows the cell is measured on every timeframe by that timeframe's own ATR; the
/// pinned row counts for the coin's place in the ranking and says nothing about its timeframe.
///
/// Breakage: counting the pinned row in `by_tf` — it is equally near on all of them, and Auto would
/// show every coin on the finest.
#[test]
fn a_pinned_row_ranks_the_coin_but_picks_no_timeframe() {
    let source = Fake::until(T0);
    let tfs = [TfId::M5, TfId::H1];
    let near_of = |cfg: &AutoFiguresCfg| {
        let scan = run(&source, &["AUSDT"], on(cfg, &tfs), T0);
        scan.into_near().into_values().next().expect("one market")
    };
    let both = near_of(&set(vec![
        round_row(TfSource::Auto),
        round_row(TfSource::Fixed(TfId::M5)),
    ]));
    let atr = 0.2;
    for (tf, distance) in &both.by_tf {
        let distance = distance.unwrap_or_else(|| panic!("{tf:?} has a line"));
        assert!((distance - 0.05 / atr).abs() < 1e-3, "{tf:?}: {distance}");
    }
    let pinned = near_of(&set(vec![round_row(TfSource::Fixed(TfId::M5))]));
    assert_eq!(pinned.by_tf, [(TfId::M5, None), (TfId::H1, None)]);
    assert!(pinned.distance.is_some());
}

/// A coin whose cache stopped a day ago has lines and a distance from them — of yesterday. It is
/// offered as one whose level is not known, or a stopped coin would head the grid for good.
#[test]
fn a_lagging_cache_has_no_distance() {
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let scan = run(
        &Fake::until(T0),
        &["AUSDT"],
        on(&cfg, &[TfId::M15]),
        T0 + DAY,
    );
    let near = scan.into_near().into_values().next().expect("one market");
    assert_eq!((near.distance, near.by_tf), (None, vec![(TfId::M15, None)]));
}

/// Each market is read once whatever number of timeframes it is judged on, with the exchange's own
/// candles of the coarse ones; one that could not be read is left out and stops nobody.
#[test]
fn a_market_is_read_once_for_every_timeframe() {
    let mut source = Fake::until(T0);
    source.lost = Some("BUSDT");
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let sets = on(&cfg, &[TfId::M5, TfId::M15, TfId::H1, TfId::H4]);
    let scan = run(&source, &["AUSDT", "BUSDT", "CUSDT"], sets, T0);
    assert_eq!(scan.progress(), (3, 3));
    let near = scan.into_near();
    assert_eq!(near.len(), 2);
    let reads = source.reads.take();
    let expected = ["AUSDT", "BUSDT", "CUSDT"].map(|m| (m.to_string(), vec![60, 240]));
    assert_eq!(reads, expected);
}

/// A set with nothing to look for costs no read.
#[test]
fn no_figures_no_reads() {
    let source = Fake::until(T0);
    let mut hidden = round_row(TfSource::Auto);
    hidden.visible = false;
    for cfg in [set(vec![hidden]), set(Vec::new())] {
        let scan = run(&source, &["AUSDT"], on(&cfg, &[TfId::M15]), T0);
        assert!(scan.into_near().is_empty());
        // Nor does what an earlier set found stand under this one.
        let id = offers(&["AUSDT"]).remove(0).id;
        let held = HashMap::from([(id, Near::default())]);
        let scan = run_after(&source, &["AUSDT"], on(&cfg, &[TfId::M15]), held, T0);
        assert!(scan.into_near().is_empty());
    }
    assert!(source.reads.borrow().is_empty());
}

/// Rows are the same rows while their lines only look different, and other rows the moment a
/// detector reads something else. The page reloads every cell and ranks every market anew on the
/// second, so taking the first for it makes each step of the opacity a scan of all exchanges.
#[test]
fn a_restyled_set_finds_the_same_lines() {
    let shipped = WindowLayout::default().picking_figures();
    let rows = |cfg: &AutoFiguresCfg| TfRows::new(cfg, TfId::M15, None);
    let mut restyled = shipped.clone();
    restyled.opacity = 1.0;
    restyled.rows[0].style.thickness += 1.0;
    restyled.rows[1].name = "Mine".into();
    assert_eq!(rows(&restyled), rows(&shipped));
    let mut hidden = shipped.clone();
    hidden.rows[0].visible = false;
    let mut pinned = shipped.clone();
    pinned.rows[0].tf = TfSource::Fixed(TfId::H1);
    for other in [hidden, pinned] {
        assert_ne!(rows(&other), rows(&shipped));
    }
}

/// Four markets, equally near, ranked over `source` after a ranking that left `held`.
fn ranked(source: &Fake, held: HashMap<MarketId, Near>) -> Ranking {
    let markets = ["AUSDT", "BUSDT", "CUSDT", "DUSDT"];
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let scan = run_after(source, &markets, on(&cfg, &[TfId::M15]), held, T0);
    Ranking::new(offers(&markets), scan.into_near(), SortBy::Level, false)
}

/// The one market on screen, and whether `ranking` leaves it in the grid's one cell: it does while
/// the coin is among the best two.
fn keeps_its_cell(ranking: &Ranking, shown: &MarketId) -> bool {
    let picked = fill_cells(&ranking.order, &[Some(shown.clone())], 1);
    picked[0].is_some_and(|ix| ranking.order[ix].market == *shown)
}

/// The cache was busy for a moment when the coin on screen was read: it keeps the distance of a
/// minute ago, and with it its cell. The next failed read in a row leaves nothing to keep: the
/// distance would be of two minutes ago, then of three, and the coin would never leave.
///
/// Breakage: a failed read counted as "no level" — another coin takes the cell and the zoom in it;
/// or a held distance handed on by every ranking after.
#[test]
fn a_distance_stands_in_for_one_failed_read() {
    let shown = offers(&["BUSDT"]).remove(0).id;
    let ids = std::slice::from_ref(&shown);
    let mut source = Fake::until(T0);
    let read = ranked(&source, HashMap::new());
    source.lost = Some("BUSDT");
    let once = ranked(&source, read.held_over(ids));
    assert!(keeps_its_cell(&once, &shown));
    let twice = ranked(&source, once.held_over(ids));
    assert!(!keeps_its_cell(&twice, &shown));
    // Read again, it can be held over again.
    source.lost = None;
    assert_eq!(ranked(&source, once.held_over(ids)).held_over(ids).len(), 1);
}

/// The figure set or the timeframe was changed and the first read after it failed: the distance to
/// a line of the old set is not a distance to one of the new.
#[test]
fn a_change_of_what_is_judged_leaves_nothing_to_hold() {
    let shown = offers(&["BUSDT"]).remove(0).id;
    let ids = std::slice::from_ref(&shown);
    let mut source = Fake::until(T0);
    let mut before = ranked(&source, HashMap::new());
    before.forget_levels();
    // Until the new ranking is there, a cell under Auto stays on the timeframe it has.
    assert_eq!(before.tf(&shown, CellTf::Auto, Some(TfId::H4)), TfId::H4);
    source.lost = Some("BUSDT");
    let after = ranked(&source, before.held_over(ids));
    assert!(!keeps_its_cell(&after, &shown));
}

/// An order that reads no level judges nothing, so it hands on nothing it was given.
#[test]
fn a_scan_of_nothing_holds_nothing() {
    let id = offers(&["AUSDT"]).remove(0).id;
    let held = HashMap::from([(id, Near::default())]);
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let scan = run_after(&Fake::until(T0), &[], on(&cfg, &[TfId::H1]), held, T0);
    assert!(scan.into_near().is_empty());
}

/// Price closed over 3.5 for good fifteen minutes ago: a breakout on the fifteen-minute bar that just
/// closed, already over on five minutes and not there yet on an hour. The coin is one of a breakout,
/// shown on fifteen minutes, and not one of a false break — by a row that follows the cell and by one
/// pinned to thirty minutes alike, which no cell shows: it goes to the next finer one a cell has.
///
/// Breakage: the event of a pinned row counted on every timeframe, or on none, so that the coin is
/// shown where its line shows nothing.
#[test]
fn a_coin_is_shown_where_its_event_is() {
    let now = T0 + 6 * M5;
    let mut source = Fake::until(now);
    source.crossed_ms = now - 3 * M5;
    let tfs = [TfId::M5, TfId::M15, TfId::H1, TfId::H4];
    let near_of = |tf: TfSource, event| {
        let sets = looking_for(&set(vec![round_row(tf)]), &tfs, Some(event));
        let scan = run(&source, &["AUSDT"], sets, now);
        scan.into_near().into_values().next().expect("one market")
    };
    for tf in [TfSource::Auto, TfSource::Fixed(TfId::M30)] {
        let near = near_of(tf, Sought::Breakout);
        let on: Vec<TfId> = near
            .by_tf
            .iter()
            .filter_map(|(tf, d)| d.map(|_| *tf))
            .collect();
        assert_eq!(on, [TfId::M15], "{tf:?}");
        assert!(near.distance.is_some(), "{tf:?}");
        let quiet = near_of(tf, Sought::FalseBreak);
        assert_eq!((quiet.distance, quiet.judged), (None, true), "{tf:?}");
    }
}

/// Four-hour levels need two weeks of bars. A coin with ten days of them is not one without a
/// breakout but one nobody can tell about, and so is a coin whose cache stopped.
#[test]
fn a_coin_without_history_is_not_judged() {
    let near_of = |tf, until_ms| {
        let cfg = WindowLayout::default().picking_figures();
        let sets = looking_for(&cfg, &[tf], Some(Sought::Breakout));
        let mut source = Fake::until(until_ms);
        source.from_ms = T0 - 10 * DAY;
        let scan = run(&source, &["AUSDT"], sets, T0);
        scan.into_near().into_values().next().expect("one market")
    };
    assert!(near_of(TfId::H1, T0).judged);
    assert!(!near_of(TfId::H4, T0).judged);
    assert!(!near_of(TfId::H1, T0 - DAY).judged);
}

/// A squeeze is looked for by squeeze rows alone, and there is none among these: no market is read
/// for it. The page says so instead of "nothing right now".
#[test]
fn an_event_no_row_can_show_reads_nothing() {
    let source = Fake::until(T0);
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let sets = looking_for(&cfg, &[TfId::M5, TfId::H1], Some(Sought::Squeeze));
    assert!(sets.iter().all(|set| !set.has_picking()));
    assert!(
        sets.iter().all(|set| set.rows.len() == 1),
        "the cell draws them"
    );
    assert!(run(&source, &["AUSDT"], sets, T0).into_near().is_empty());
    assert!(source.reads.borrow().is_empty());
    let squeeze = AutoFigureRow::new(DetectorParams::Squeeze(Default::default()));
    let sets = looking_for(&set(vec![squeeze]), &[TfId::M15], Some(Sought::Squeeze));
    assert!(sets[0].has_picking());
}

/// Rows that look for another event are other rows, even when a scan by them finds the same lines —
/// a list that already keeps its broken lines: the ranking and the cells are both told by them.
#[test]
fn rows_differ_by_the_event_they_look_for() {
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let [any, broken] = [None, Some(Sought::Breakout)].map(|e| TfRows::new(&cfg, TfId::M15, e));
    assert_eq!(any.rows, broken.rows);
    assert_ne!(any, broken);
}
