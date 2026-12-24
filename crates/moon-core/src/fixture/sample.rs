//! The market catalog of a capture run.
//!
//! A real catalog comes off a MoonProto client's snapshot, and a synthetic core has no client. So
//! everything that asks "which markets are there" gets nothing on it: the coin search lists no coin,
//! a report row resolves to no market and its trade window cannot open, the Screener and the Coins
//! panel have no row, the Exchange books panel waits for a catalog and the BTC panel finds no BTC. A
//! capture run photographs those screens for a reference, and an empty one documents nothing.
//!
//! This answers only when a chart bench is installed AND the run asked for a core's full state
//! (`MOON_SYNTH_CORE_STATE`), and only where the real source has found no client. A live core is
//! never reached by it, and neither is a bench measuring what it always has.
//!
//! The figures are invented, like everything a synthetic core reports.

use moonproto::state::MarketDeltaState;

use crate::feed::{Side, Tick};
use crate::market::{DayMove, DayShape, ScreenerRow};
use crate::session::CoreId;

/// A market of the sample catalog, beside the one the bench charts.
struct Sample {
    coin: &'static str,
    /// Price, or `None` for the charted market, whose price the bench knows.
    price: Option<f64>,
    /// The exchange's price tick.
    tick: f64,
    vol_24h: f64,
    /// Change over 24 hours, 1 hour and 1 minute, in percent.
    deltas: (f64, f64, f64),
    /// The way the price went over those 24 hours.
    shape: DayShape,
    funding_pct: f64,
    max_leverage: i32,
}

/// The markets, in the order a screener with no sort shows them.
///
/// The charted one turns over more than all but nine: the Screener opens sorted by volume, and the
/// scenes and the reference walk through its row, which has to be on the screen.
const MARKETS: [Sample; 20] = [
    Sample {
        coin: "ACE",
        price: None,
        tick: 0.000_1,
        vol_24h: 18_400_000.0,
        deltas: (4.2, 0.8, 0.1),
        shape: DayShape::Up,
        funding_pct: 0.01,
        max_leverage: 25,
    },
    Sample {
        coin: "AKE",
        price: Some(0.000_31),
        tick: 0.000_000_1,
        vol_24h: 6_200_000.0,
        deltas: (-3.1, -0.4, 0.0),
        shape: DayShape::Down,
        funding_pct: 0.005,
        max_leverage: 20,
    },
    Sample {
        coin: "BANK",
        price: Some(0.052),
        tick: 0.000_01,
        vol_24h: 9_700_000.0,
        deltas: (12.6, 2.3, 0.4),
        shape: DayShape::Up,
        funding_pct: -0.012,
        max_leverage: 25,
    },
    Sample {
        coin: "ESPORTS",
        price: Some(0.118),
        tick: 0.000_01,
        vol_24h: 4_100_000.0,
        deltas: (-1.4, 0.2, -0.1),
        shape: DayShape::UpAndBack,
        funding_pct: 0.01,
        max_leverage: 20,
    },
    Sample {
        coin: "LAB",
        price: Some(0.84),
        tick: 0.000_1,
        vol_24h: 2_900_000.0,
        deltas: (7.9, -1.1, 0.2),
        shape: DayShape::DownAndBack,
        funding_pct: 0.018,
        max_leverage: 12,
    },
    Sample {
        coin: "XAN",
        price: Some(0.026),
        tick: 0.000_01,
        vol_24h: 1_300_000.0,
        deltas: (-6.5, 0.6, 0.0),
        shape: DayShape::Flat,
        funding_pct: -0.004,
        max_leverage: 10,
    },
    listed_coin(
        "BTC",
        64_253.7,
        0.1,
        12.8e9,
        (1.8, 0.3, 0.1),
        DayShape::Up,
        100,
    ),
    listed_coin(
        "ETH",
        3_182.46,
        0.01,
        6.9e9,
        (2.4, -0.2, 0.0),
        DayShape::Up,
        100,
    ),
    listed_coin(
        "SOL",
        148.32,
        0.01,
        2.7e9,
        (3.6, 0.7, 0.1),
        DayShape::UpAndBack,
        75,
    ),
    listed_coin(
        "XRP",
        0.612_4,
        0.000_1,
        1.1e9,
        (-0.9, 0.1, 0.0),
        DayShape::DownAndBack,
        75,
    ),
    listed_coin(
        "DOGE",
        0.128_36,
        0.000_01,
        840.0e6,
        (5.2, 1.2, -0.1),
        DayShape::Up,
        75,
    ),
    listed_coin(
        "BNB",
        571.8,
        0.1,
        610.0e6,
        (0.7, -0.1, 0.0),
        DayShape::Flat,
        75,
    ),
    listed_coin(
        "SUI",
        1.846_2,
        0.000_1,
        420.0e6,
        (8.4, 1.6, 0.2),
        DayShape::Up,
        50,
    ),
    listed_coin(
        "ADA",
        0.391_5,
        0.000_1,
        260.0e6,
        (-1.7, -0.3, 0.0),
        DayShape::Down,
        75,
    ),
    listed_coin(
        "LINK",
        13.274,
        0.001,
        230.0e6,
        (2.9, 0.4, 0.1),
        DayShape::UpAndBack,
        75,
    ),
    listed_coin(
        "AVAX",
        26.81,
        0.01,
        14.3e6,
        (-2.6, -0.5, -0.1),
        DayShape::Down,
        75,
    ),
    listed_coin(
        "NEAR",
        5.148,
        0.001,
        16.2e6,
        (4.4, 0.9, 0.0),
        DayShape::Up,
        50,
    ),
    listed_coin(
        "LTC",
        71.95,
        0.01,
        17.1e6,
        (-0.4, 0.2, 0.0),
        DayShape::Flat,
        75,
    ),
    listed_coin(
        "ARB",
        0.742_8,
        0.000_1,
        11.5e6,
        (-4.8, -1.3, -0.2),
        DayShape::Down,
        50,
    ),
    listed_coin(
        "OP",
        1.693,
        0.001,
        8.8e6,
        (1.3, -0.6, 0.0),
        DayShape::DownAndBack,
        50,
    ),
];

/// A well-known coin, here to fill the lists the way a live exchange does. A run need not bring
/// candles of it: the Screener's Levels tab then finds no level there and ranks it after the coins
/// that have one.
const fn listed_coin(
    coin: &'static str,
    price: f64,
    tick: f64,
    vol_24h: f64,
    deltas: (f64, f64, f64),
    shape: DayShape,
    max_leverage: i32,
) -> Sample {
    Sample {
        coin,
        price: Some(price),
        tick,
        vol_24h,
        deltas,
        shape,
        funding_pct: 0.01,
        max_leverage,
    }
}

/// Quote every sample market is in, which is the one a synthetic core reports.
const QUOTE: &str = "USDT";

/// Whether this process answers from the sample catalog.
fn active() -> bool {
    super::active().is_some() && std::env::var_os("MOON_SYNTH_CORE_STATE").is_some()
}

impl Sample {
    /// The market's name, as a USDT futures exchange spells it.
    fn market(&self) -> String {
        format!("{}{QUOTE}", self.coin)
    }

    /// Its price: its own, or the bench's for the charted market.
    fn price(&self) -> f64 {
        self.price
            .or_else(|| super::active().map(|bench| f64::from(bench.last_price())))
            .unwrap_or(1.0)
    }
}

/// The sample `matches` picks; `None` outside a capture run.
fn listed(matches: impl Fn(&Sample) -> bool) -> Option<&'static Sample> {
    if !active() {
        return None;
    }
    MARKETS.iter().find(|sample| matches(sample))
}

/// The version of the sample catalog, which never changes; `None` outside a capture run.
pub(crate) fn catalog_version() -> Option<u64> {
    active().then_some(1)
}

/// The market of exactly this coin and quote; `None` outside a capture run.
pub(crate) fn exact_pair(coin: &str, quote: &str) -> Option<String> {
    listed(|sample| sample.coin == coin && quote == QUOTE).map(Sample::market)
}

/// The price tick of a sample market; `None` outside a capture run.
pub(crate) fn price_tick(market: &str) -> Option<f64> {
    listed(|sample| sample.market() == market).map(|sample| sample.tick)
}

/// The last price of a sample market and its signed changes, each over the average it is measured
/// from; `None` outside a capture run.
pub(crate) fn ticker(market: &str) -> Option<(f64, MarketDeltaState)> {
    let sample = listed(|sample| sample.market() == market)?;
    let price = sample.price();
    let (coin_24h_delta, coin_1h_delta, _) = sample.deltas;
    let average = |delta: f64| price / (1.0 + delta / 100.0);
    Some((
        price,
        MarketDeltaState {
            coin_1h_avg: average(coin_1h_delta),
            coin_1h_delta,
            coin_24h_avg: average(coin_24h_delta),
            coin_24h_delta,
            ..MarketDeltaState::default()
        },
    ))
}

/// The prints of a sample market over a window, one every [`PRINT_MS`], the last one that long
/// before its end: a reader's window may reach just past its own "now".
///
/// A print's price depends on how far it is from the window's end, not on the time: a capture run
/// photographs one moment, and the same line has to come out however late in the run it is taken.
/// The last print is the ticker's price.
///
/// Args:
///     market: The market's name.
///     from_ms: The window's start, in Unix milliseconds.
///     to_ms: Its end.
///
/// Returns:
///     The prints, oldest first; `None` for an unknown market and outside a capture run.
pub(crate) fn prints(market: &str, from_ms: i64, to_ms: i64) -> Option<Vec<Tick>> {
    let price = listed(|sample| sample.market() == market)?.price();
    Some(
        (0..(to_ms - from_ms) / PRINT_MS)
            .rev()
            .map(|back| Tick {
                time_ms: (to_ms - (back + 1) * PRINT_MS) as f64,
                price: (price * (1.0 + drift(back))) as f32,
                qty: 1.0,
                side: if back % 2 == 0 { Side::Buy } else { Side::Sell },
            })
            .collect(),
    )
}

/// The time between two sample prints, in milliseconds.
const PRINT_MS: i64 = 10_000;

/// How far the price stood from its last value `back` prints ago, as a fraction of it: slow swings
/// of unrelated periods, with a jitter that no reader takes for a drawn curve. The last hour climbs,
/// as the ticker of BTC says.
fn drift(back: i64) -> f64 {
    if back == 0 {
        return 0.0;
    }
    let back = back as f64;
    let swing = |period: f64, size: f64| size * (back / period * std::f64::consts::TAU).sin();
    let jitter = ((back * 12.9898).sin() * 43_758.545_3).fract() * 0.000_4;
    swing(1_026.0, -0.004) + swing(222.0, -0.001_5) + swing(49.0, 0.000_7) + jitter
}

/// The markets matching a coin-search query, by prefix first and then anywhere in the name.
///
/// Args:
///     query: What was typed.
///     limit: Most names to return.
///
/// Returns:
///     Market names; nothing outside a capture run or for a blank query.
pub fn search(query: &str, limit: usize) -> Vec<String> {
    let query = query.trim().to_ascii_uppercase();
    if !active() || query.is_empty() {
        return Vec::new();
    }
    let names = || MARKETS.iter().map(Sample::market);
    let prefix = names().filter(|name| name.starts_with(&query));
    let inside = names().filter(|name| !name.starts_with(&query) && name.contains(&query));
    prefix.chain(inside).take(limit).collect()
}

/// The market a report row's coin trades on.
///
/// Args:
///     coin: The coin, or the full market name.
///
/// Returns:
///     The market when the catalog holds it; `None` outside a capture run.
pub fn resolve(coin: &str) -> Option<String> {
    let coin = coin.trim().to_ascii_uppercase();
    let coin = coin.strip_suffix(QUOTE).unwrap_or(&coin);
    listed(|sample| sample.coin == coin).map(Sample::market)
}

/// The Screener's market half: one row per sample market.
///
/// Args:
///     provider: The market-data provider the rows are read from.
///
/// Returns:
///     The rows; nothing outside a capture run.
pub fn screener_rows(provider: CoreId) -> Vec<ScreenerRow> {
    if !active() {
        return Vec::new();
    }
    MARKETS
        .iter()
        .map(|sample| {
            let ask = sample.price();
            let (d_24h, d_1h, d_1m) = sample.deltas;
            ScreenerRow {
                provider,
                core: provider,
                market: sample.market(),
                coin: sample.coin.to_string(),
                // The sample markets are plain coins, which are their own identity.
                identity: sample.coin.to_ascii_uppercase(),
                vol_24h: sample.vol_24h,
                vol_1h: sample.vol_24h / 18.0,
                vol_1m: sample.vol_24h / 1_100.0,
                vol_3m: sample.vol_24h / 400.0,
                vol_5m: sample.vol_24h / 240.0,
                ask,
                high_1h: ask * 1.012,
                max_order: 250_000.0,
                d_24h,
                d_3h: d_24h / 2.0,
                d_1h,
                d_15m: d_1h / 2.0,
                d_1m,
                d_72h: d_24h * 1.5,
                d_5m: d_1h / 4.0,
                day_move: Some(DayMove {
                    change_pct: d_24h,
                    shape: sample.shape,
                }),
                // A sample signed move: half the unsigned range, falling on odd coins.
                coin_delta_1h: Some(
                    if sample.coin.len() % 2 == 0 {
                        d_1h
                    } else {
                        -d_1h
                    } / 2.0,
                ),
                coin_delta_24h: Some(d_24h / 2.0),
                range_5m_measured: true,
                range_15m_measured: true,
                // Compact only when the run asks every synthetic core to report Compact mode.
                compact_history: crate::feed::synth::compact_mode(),
                funding_pct: sample.funding_pct,
                mark_delta_pct: Some(0.02),
                price_step: ask / 5_000.0,
                max_leverage: sample.max_leverage,
                leverage_x: 10,
                isolated: Some(false),
                core_pnl: 0.0,
                session: None,
                pos_size: 0.0,
                orders: 0,
                // The sample exchange has no other market kind and no arbitrage stream behind
                // it, so nothing could answer where its coins are listed.
                futures_flag: false,
                listing: crate::market::listing::Listing::Unknown,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
