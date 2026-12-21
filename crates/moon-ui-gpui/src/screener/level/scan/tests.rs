//! What the grid's scan reads and what it says of a market.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use moon_chart::auto_figures::rank::fill_cells;
use moon_core::config::auto_figures::{
    AutoFigureRow, AutoFiguresCfg, DetectorParams, RoundGrid, RoundLevelsParams, TfId, TfSource,
};
use moon_core::feed::ExchangeId;
use moon_core::market::mini_bars::MarketRows;
use moon_core::market::{ChartCandle, ScreenerRow};
use moon_core::session::CoreId;

use super::super::super::auto_figures::ScanSource;
use super::super::prefs::SortBy;
use super::super::select::{MarketId, Near, Offer, Ranking};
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

/// Every market trades 3.4 .. 3.6 up to `until_ms`; a market in `lost` cannot be read.
struct Fake {
    until_ms: i64,
    lost: Option<&'static str>,
    reads: RefCell<Vec<(String, Vec<u32>)>>,
}

impl Fake {
    fn until(until_ms: i64) -> Self {
        Self {
            until_ms,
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
        let first = from_ms.div_euclid(M5) + 1;
        Some(MarketRows {
            real: (first..self.until_ms / M5)
                .map(|n| ChartCandle {
                    t_open_ms: (n * M5) as f64,
                    open: 3.45,
                    high: 3.6,
                    low: 3.4,
                    close: 3.45,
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
    tfs.iter().map(|&tf| TfRows::new(cfg, tf)).collect()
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

/// A set that is switched off, or has nothing to draw, costs no read.
#[test]
fn no_figures_no_reads() {
    let source = Fake::until(T0);
    let mut off = set(vec![round_row(TfSource::Auto)]);
    off.enabled = false;
    for cfg in [off, set(Vec::new())] {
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
    let shipped = AutoFiguresCfg::shipped_level_grid();
    let rows = |cfg: &AutoFiguresCfg| TfRows::new(cfg, TfId::M15);
    let mut restyled = shipped.clone();
    restyled.opacity = 1.0;
    restyled.rows[0].style.thickness += 1.0;
    restyled.rows[1].name = "Mine".into();
    assert_eq!(rows(&restyled), rows(&shipped));
    let mut hidden = shipped.clone();
    hidden.rows[0].visible = false;
    let mut pinned = shipped.clone();
    pinned.rows[0].tf = TfSource::Fixed(TfId::H1);
    let mut off = shipped.clone();
    off.enabled = false;
    for other in [hidden, pinned, off] {
        assert_ne!(rows(&other), rows(&shipped));
    }
}

/// The cache was busy for a moment when the coin on screen was read: it keeps the distance of a
/// minute ago, and with it its cell.
///
/// Breakage: a failed read counted as "no level" — the coin falls behind every coin that has one,
/// and another takes its cell and the zoom in it.
#[test]
fn a_failed_read_does_not_cost_a_coin_its_cell() {
    let markets = ["AUSDT", "BUSDT", "CUSDT", "DUSDT"];
    let cfg = set(vec![round_row(TfSource::Auto)]);
    let ranked = |scan: LevelScan| Ranking::new(offers(&markets), scan.into_near(), SortBy::Level);
    let mut source = Fake::until(T0);
    let before = ranked(run(&source, &markets, on(&cfg, &[TfId::M15]), T0));
    let shown = offers(&["BUSDT"]).remove(0).id;
    source.lost = Some("BUSDT");
    let held = before.near_of(std::slice::from_ref(&shown));
    let sets = on(&cfg, &[TfId::M15]);
    let after = ranked(run_after(&source, &markets, sets, held, T0));
    // One cell keeps a coin within the best two of the ranking; the four are equally near.
    let picked = fill_cells(&after.order, &[Some(shown.clone())], 1);
    let market = picked[0].map(|ix| after.order[ix].market.clone());
    assert_eq!(market, Some(shown));
}
