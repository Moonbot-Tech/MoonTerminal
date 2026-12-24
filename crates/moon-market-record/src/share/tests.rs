//! What the tests of the parts share: stores of their own and a market that moves.

use std::path::Path;
use std::time::Duration;

use moon_tape_model::tape::Side;

use super::*;
use crate::candles::{ChartCandle, aggregate_trades};
use crate::kline::cache::{MergeItem, RING_5M_KIND};
use crate::store::tiles::TileSource;

pub(super) const EXCHANGE: &str = "4:00000000";
pub(super) const MARKET: &str = "BTCUSDT";
/// 2026-11-15 12:00 UTC.
pub(super) const NOON: i64 = 1_794_744_000_000;
pub(super) const MINUTE: i64 = 60_000;
pub(super) const HOUR: i64 = 60 * MINUTE;

/// Stores in a folder of their own.
pub(super) struct Bench {
    pub stores: Stores,
    pub folder: tempfile::TempDir,
}

impl Bench {
    pub(super) fn new() -> Self {
        Self::with_ceiling(|| None)
    }

    pub(super) fn with_ceiling(ceiling: fn() -> Option<i64>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str| folder.path().join(name);
        let trades = TradeCache::open_with_ceiling(at("trades.sqlite"), ceiling).unwrap();
        Self {
            stores: Stores {
                trades,
                klines: KlineCache::open(at("klines.sqlite")),
                prices: Some(at("market_prices.sqlite")),
            },
            folder,
        }
    }

    pub(super) fn path(&self) -> &Path {
        self.folder.path()
    }

    /// File prints as an exchange's answer over a stretch.
    pub(super) fn tape(&self, stretch: &Stretch, ticks: &[Tick]) {
        self.tape_from(stretch, ticks, TileSource::Core);
    }

    pub(super) fn tape_from(&self, stretch: &Stretch, ticks: &[Tick], source: TileSource) {
        let Stretch {
            exchange,
            market,
            from_ms,
            to_ms,
        } = stretch;
        let trades = &self.stores.trades;
        trades.insert(exchange, market, *from_ms, *to_ms, ticks.to_vec(), source);
        trades.sync(Duration::from_secs(10)).unwrap();
    }

    /// What is held of a market, whole.
    pub(super) fn held(&self, exchange: &str, market: &str) -> (Vec<(i64, i64)>, Vec<Tick>) {
        let spans = (self.stores.trades)
            .read_waiting(exchange, market, 0, i64::MAX)
            .unwrap();
        let bounds = spans
            .iter()
            .map(|span| (span.from_ms, span.to_ms))
            .collect();
        (
            bounds,
            spans.into_iter().flat_map(|span| span.ticks).collect(),
        )
    }

    /// File a market's candles of a kind, folded from its prints.
    pub(super) fn candles(&self, exchange: &str, market: &str, kind_min: u32, ticks: &[Tick]) {
        let mut rows = Vec::new();
        let minutes = if kind_min == RING_5M_KIND {
            5
        } else {
            kind_min
        };
        aggregate_trades(ticks, i64::from(minutes) * MINUTE, &mut rows);
        self.rows(exchange, market, kind_min, rows);
    }

    pub(super) fn rows(&self, exchange: &str, market: &str, kind_min: u32, rows: Vec<ChartCandle>) {
        let item = MergeItem {
            exchange: exchange.into(),
            market: market.into(),
            kind_min,
            rows,
        };
        let klines = self.stores.klines.as_ref().unwrap();
        assert_eq!(klines.merge_batch_confirmed(vec![item]), [true]);
    }
}

pub(super) fn stretch(from_ms: i64, to_ms: i64) -> Stretch {
    Stretch {
        exchange: EXCHANGE.into(),
        market: MARKET.into(),
        from_ms,
        to_ms,
    }
}

/// A market that never repeats itself: four prints a second, the price wandering by a fraction of a
/// per cent a minute, so that no hour of it looks like another.
pub(super) fn market(from_ms: i64, to_ms: i64, level: f64) -> Vec<Tick> {
    (from_ms.div_euclid(250) * 250..=to_ms)
        .step_by(250)
        .filter(|at| *at >= from_ms)
        .map(|at| {
            let hours = (at - NOON) as f64 / HOUR as f64;
            let wave = 0.02 * (hours * 1.7).sin() + 0.007 * (hours * 13.1).sin();
            let noise = 0.0004 * ((at / 250) as f64 * 2.3).sin();
            Tick {
                time_ms: at as f64,
                price: (level * (1.0 + wave + noise)) as f32,
                qty: 0.001 * ((at / 250) % 977 + 1) as f32,
                side: if (at / 250) % 3 == 0 {
                    Side::Sell
                } else {
                    Side::Buy
                },
            }
        })
        .collect()
}

/// Prints as they can be compared, to the bit.
pub(super) fn bits(ticks: &[Tick]) -> Vec<(i64, u32, u32, bool)> {
    let bits = |tick: &Tick| {
        let (at, sold) = (tick.time_ms as i64, tick.side == Side::Sell);
        (at, tick.price.to_bits(), tick.qty.to_bits(), sold)
    };
    ticks.iter().map(bits).collect()
}

/// Hints of a terminal that knows these exchanges on a computer of this zone.
pub(super) fn hints<'a>(exchanges: &'a [String], zone: &'a dyn Fn(i64) -> i32) -> Hints<'a> {
    Hints { exchanges, zone }
}

pub(super) fn on(_: Step) -> bool {
    true
}
