//! The five-minute candles a file's own prints make: where all the prints of five minutes are, the
//! exchange has no more to say of them than the prints do. The recorder folds the live trades the
//! same way (`aggregate_trades`); here it is done once, when a file is put in, so that a run
//! that looks back reads candles and not a day of prints.
//!
//! # Whose prints
//!
//! Five minutes without a print are a candle too, and only a file that vouches for its silences may
//! bring one: a day of an archive, and what a terminal held as covered. In a chart cut or saved by
//! Moonbot a silence may be the bot's own, and a candle once stored is never replaced.
//!
//! # The day of an archive
//!
//! Moonbot cuts an archive into days, and a day's file is not cut quite at midnight: it is closed by
//! the first print of the day after (Gate's, whose archive runs backwards, begins with the last of
//! the day before), and the file that print belongs to goes without it. So the day is told by the
//! middle print, what lies past its ends makes no candle, and the candle with the first or the last
//! print of a day may be that print short.

use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use super::look::Origin;
use crate::candles::{ChartCandle, aggregate_trades, first_full_bucket_ms};
use crate::kline::cache::KIND_5M_MS;
use crate::venue::{Brand, venue_of_key};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// The time a file has every print of, its silences included; empty for one that does not vouch for
/// them.
///
/// Args:
///     origin: Who made the file.
///     lost: Whether prints of it were left out ([`super::bin::Chart::lost`]): then an archive's
///         day is no more than what is covered.
///     exchange: Its exchange's key.
///     covered: What its prints cover, in UTC.
///     prints: Those prints, ascending.
pub(super) fn whole(
    origin: Origin,
    lost: bool,
    exchange: &str,
    covered: &Coverage,
    prints: &[Tick],
) -> Coverage {
    match origin {
        Origin::Terminal => covered.clone(),
        Origin::SavedChart | Origin::CutPiece => Coverage::none(),
        Origin::Archive => match day_of(exchange, prints).map(Coverage::one) {
            None => Coverage::none(),
            Some(day) if lost => covered.clip(&day),
            Some(day) => day,
        },
    }
}

/// The day an archive's file is of, both ends included, Unix ms. OKX's archives go by the days of
/// Hong Kong.
fn day_of(exchange: &str, prints: &[Tick]) -> Option<(i64, i64)> {
    let is_okx = venue_of_key(exchange).is_some_and(|venue| venue.brand == Brand::Okx);
    let east = if is_okx { 8 * HOUR_MS } else { 0 };
    let middle = prints.get(prints.len() / 2)?.time_ms as i64;
    let start = (middle + east).div_euclid(DAY_MS) * DAY_MS - east;
    Some((start, start + DAY_MS - 1))
}

/// Fold prints into the five-minute candles they have whole. Five minutes nobody traded in are a
/// candle at the last price, as the exchanges have them; where no price is known yet, none.
///
/// Args:
///     prints: Ascending, in UTC, quantities in coins.
///     whole: The time they are all the prints of ([`whole`]).
///     before: The last price before a moment, where it is known; asked where no print tells it.
pub(super) fn fives(
    prints: &[Tick],
    whole: &Coverage,
    before: impl Fn(i64) -> Option<f32>,
) -> Vec<ChartCandle> {
    let place = |ms: i64| prints.partition_point(|tick| (tick.time_ms as i64) < ms);
    let (mut out, mut traded) = (Vec::new(), Vec::new());
    for &(from_ms, to_ms) in whole.spans() {
        let first = first_full_bucket_ms(from_ms as f64, KIND_5M_MS);
        let end = (to_ms + 1).div_euclid(KIND_5M_MS) * KIND_5M_MS;
        if first >= end {
            continue;
        }
        aggregate_trades(&prints[place(first)..place(end)], KIND_5M_MS, &mut traded);
        let mut traded = traded.iter().copied().peekable();
        let own = place(first).checked_sub(1).map(|at| prints[at].price);
        let mut price = own.or_else(|| before(first));
        for open_ms in (first..end).step_by(KIND_5M_MS as usize) {
            let t_open_ms = open_ms as f64;
            let row = traded.next_if(|row| row.t_open_ms == t_open_ms);
            let quiet = price.map(|price| ChartCandle {
                t_open_ms,
                open: price,
                high: price,
                low: price,
                close: price,
                ..ChartCandle::default()
            });
            if let Some(row) = row.or(quiet) {
                price = Some(row.close);
                out.push(row);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
