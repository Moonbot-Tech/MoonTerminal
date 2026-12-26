//! The rows of each archive.

use moon_tape_model::tape::{Side, Tick};

use super::web::Halt;
use crate::fetch::archive::csv::{binance_row, number};
use crate::fetch::venue_caps::BulkRoute;

/// One trade as the exchange filed it, with its number where it has one.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub id: Option<u64>,
    pub tick: Tick,
}

/// How far the exchange's numbering goes, for telling whether trades are missing. Seen on
/// 2026-12-25 over whole months of several coins: not one number left out, or none given at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Numbers {
    /// On and on for a market, from file to file.
    Through,
    /// From one in every file.
    PerFile,
    /// None, or one count for all the markets.
    None,
}

/// How a route numbers its trades.
pub(super) fn numbers(route: BulkRoute) -> Numbers {
    match route {
        BulkRoute::BinanceUm
        | BulkRoute::BinanceCm
        | BulkRoute::BinanceSpot
        | BulkRoute::GateFutures
        | BulkRoute::OkxSwap
        | BulkRoute::OkxSpot => Numbers::Through,
        BulkRoute::BybitSpot => Numbers::PerFile,
        BulkRoute::BybitTrading | BulkRoute::GateSpot => Numbers::None,
    }
}

/// How a time cell counts.
#[derive(Clone, Copy, Debug)]
enum Clock {
    Millis,
    /// Seconds with a fraction, to the nearest millisecond, as Bybit's day files are read
    /// everywhere in this crate.
    Seconds,
    /// The same, to the millisecond it lies in. Gate's requests answer with the microseconds of the
    /// file cut off (futures), or have them cut off by the store (spot).
    SecondsCut,
}

/// Where a layout has its cells.
#[derive(Clone, Copy, Debug)]
struct Columns {
    /// Fewest cells of a row: a file may have more than its heading names, as Bybit's of late.
    least: usize,
    id: Option<usize>,
    time: usize,
    price: usize,
    qty: usize,
    /// `None` where the sign of the quantity is the side.
    side: Option<usize>,
    clock: Clock,
}

/// Reads the rows of one file.
pub(super) struct Reader {
    route: BulkRoute,
    /// Of the layouts told by a heading, once it has gone by; Binance's is told by its length.
    columns: Option<Columns>,
    row: u64,
}

/// More cells than any layout has.
const CELLS: usize = 16;

impl Reader {
    pub fn new(route: BulkRoute) -> Self {
        let gate = |id, side| Columns {
            least: 4,
            id,
            time: 0,
            price: 2,
            qty: 3,
            side,
            clock: Clock::SecondsCut,
        };
        let columns = match route {
            BulkRoute::GateFutures => Some(gate(Some(1), None)),
            BulkRoute::GateSpot => Some(gate(None, Some(4))),
            _ => None,
        };
        Self {
            route,
            columns,
            row: 0,
        }
    }

    /// Read a line; `None` for a heading.
    pub fn read(&mut self, line: &str) -> Result<Option<Row>, Halt> {
        self.row += 1;
        let mut cells = [""; CELLS];
        let mut count = 0;
        for cell in line.split(',').take(CELLS) {
            cells[count] = cell.trim();
            count += 1;
        }
        let cells = &cells[..count];
        let binance = matches!(
            self.route,
            BulkRoute::BinanceUm | BulkRoute::BinanceCm | BulkRoute::BinanceSpot
        );
        let row = if binance {
            if self.row == 1 && cells[0].parse::<u64>().is_err() {
                return Ok(None);
            }
            binance_row(cells).map(|tick| Row {
                id: cells[0].parse().ok(),
                tick,
            })
        } else if let Some(columns) = &self.columns {
            columns.read(cells)
        } else {
            self.columns = self.heading(cells);
            if self.columns.is_some() {
                return Ok(None);
            }
            None
        };
        // The row itself is not repeated: only where it is.
        row.map(Some)
            .ok_or_else(|| Halt::Damaged(format!("row {} cannot be read", self.row)))
    }

    /// The columns by the names a file gives them.
    fn heading(&self, cells: &[&str]) -> Option<Columns> {
        let find = |name: &str| cells.iter().position(|cell| *cell == name);
        let columns = |id, time, price, qty, clock| {
            Some(Columns {
                least: cells.len(),
                id,
                time: find(time)?,
                price: find(price)?,
                qty,
                side: Some(find("side")?),
                clock,
            })
        };
        match self.route {
            // Coins in either: `size` of an inverse contract is dollars.
            BulkRoute::BybitTrading => {
                let qty = find("homeNotional").or_else(|| find("size"))?;
                columns(None, "timestamp", "price", qty, Clock::Seconds)
            }
            BulkRoute::BybitSpot => {
                let id = Some(find("id")?);
                columns(id, "timestamp", "price", find("volume")?, Clock::Millis)
            }
            BulkRoute::OkxSwap | BulkRoute::OkxSpot => {
                let id = Some(find("trade_id")?);
                columns(id, "created_time", "price", find("size")?, Clock::Millis)
            }
            _ => None,
        }
    }
}

impl Columns {
    /// A trade out of its cells; `None` when any of them does not read.
    fn read(&self, cells: &[&str]) -> Option<Row> {
        if cells.len() < self.least {
            return None;
        }
        let time_ms = match self.clock {
            Clock::Millis => cells[self.time].parse::<i64>().ok()? as f64,
            Clock::Seconds => (cells[self.time].parse::<f64>().ok()? * 1e3).round(),
            // A whole millisecond may come out a hair short of itself.
            Clock::SecondsCut => (cells[self.time].parse::<f64>().ok()? * 1e3 + 5e-4).floor(),
        };
        let cell = cells[self.qty];
        let side = match self.side {
            None if cell.starts_with('-') => Side::Sell,
            None => Side::Buy,
            Some(at) => match *cells.get(at)? {
                "Buy" | "buy" | "BUY" | "1" => Side::Buy,
                "Sell" | "sell" | "SELL" | "2" => Side::Sell,
                _ => return None,
            },
        };
        let size = match self.side {
            None => cell.trim_start_matches('-'),
            Some(_) => cell,
        };
        Some(Row {
            id: match self.id {
                Some(at) => Some(cells[at].parse().ok()?),
                None => None,
            },
            tick: Tick {
                time_ms,
                price: number(cells[self.price])?,
                qty: number(size)?,
                side,
            },
        })
    }
}

#[cfg(test)]
mod tests;
