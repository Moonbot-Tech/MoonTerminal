//! Five-minute candles folded out of a stream of prints, by the rules the days of an archive are
//! folded by when they are put in from files (`share/fold.rs`).

use moon_tape_model::tape::Tick;

use crate::candles::{ChartCandle, first_full_bucket_ms};
use crate::kline::cache::KIND_5M_MS;

/// The candle being made. The sums of a busy five minutes lose what they are made of in an `f32`.
struct Open {
    row: ChartCandle,
    volume: f64,
    quote_volume: f64,
}

/// Folds a run of prints into the candles it has whole: the five minutes it begins or ends in are
/// not told. Five minutes nobody traded in are a candle at the last price, as the exchanges have
/// them; where no price is known yet, none.
pub struct FiveFold {
    /// The first five minutes not told yet.
    next_ms: i64,
    price: Option<f32>,
    open: Option<Open>,
}

impl FiveFold {
    /// Begin at the moment from which on the prints are all there were.
    ///
    /// Args:
    ///     price: The last one before that moment, where it is known.
    pub fn new(from_ms: i64, price: Option<f32>) -> Self {
        Self {
            next_ms: first_full_bucket_ms(from_ms as f64, KIND_5M_MS),
            price,
            open: None,
        }
    }

    /// Take the next prints, ascending, quantities in coins.
    pub fn push(&mut self, prints: &[Tick], out: &mut Vec<ChartCandle>) {
        for print in prints {
            let (ms, price) = (print.time_ms as i64, print.price);
            if !(price.is_finite() && price > 0.0) {
                continue;
            }
            if ms < self.next_ms {
                self.price = Some(price);
                continue;
            }
            self.tell(ms.div_euclid(KIND_5M_MS) * KIND_5M_MS, out);
            let open = self.open.get_or_insert_with(|| Open {
                row: flat(self.next_ms, price),
                volume: 0.0,
                quote_volume: 0.0,
            });
            open.row.high = open.row.high.max(price);
            open.row.low = open.row.low.min(price);
            open.row.close = price;
            let coins = f64::from(print.qty.max(0.0));
            open.volume += coins;
            open.quote_volume += f64::from(price) * coins;
        }
    }

    /// End with the last moment up to which the prints are all there were: the end of what was read,
    /// or the last print before a hole.
    pub fn finish(mut self, to_ms: i64, out: &mut Vec<ChartCandle>) {
        self.tell((to_ms + 1).div_euclid(KIND_5M_MS) * KIND_5M_MS, out);
    }

    /// Tell every five minutes before a moment.
    fn tell(&mut self, end_ms: i64, out: &mut Vec<ChartCandle>) {
        while self.next_ms < end_ms {
            let traded = self.open.take().map(|open| ChartCandle {
                volume: open.volume as f32,
                quote_volume: open.quote_volume as f32,
                ..open.row
            });
            if let Some(row) = traded.or_else(|| Some(flat(self.next_ms, self.price?))) {
                self.price = Some(row.close);
                out.push(row);
            }
            self.next_ms += KIND_5M_MS;
        }
    }
}

/// A candle at one price, nothing traded.
fn flat(open_ms: i64, price: f32) -> ChartCandle {
    ChartCandle {
        t_open_ms: open_ms as f64,
        open: price,
        high: price,
        low: price,
        close: price,
        ..ChartCandle::default()
    }
}

#[cfg(test)]
mod tests;
