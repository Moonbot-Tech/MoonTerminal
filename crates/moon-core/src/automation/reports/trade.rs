//! Reading the filtered trades once, as compact values the tools fold in Rust.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use moon_report_model::report::row::{Cell, RawRow, decode_automation_trade};
use moon_report_model::trade::ClosedTrade;
use rusqlite::types::Value;

use crate::db::ReportAxisLoad;
use crate::db::report_cell::report_cell;

use super::filter::{self, Reason, TradeFilter};
use super::{Scope, read_error};

/// Most trades one call may hold; past it the filter must be narrowed. A year of the largest
/// known replica is about 220 thousand.
const MAX_TRADES: usize = 400_000;

/// One closed trade, with what every tool reads from it.
#[derive(Debug, Clone)]
pub struct Trade {
    pub core: u64,
    /// The replica's `newrecid`; 0 on a legacy row.
    pub rec: i64,
    /// Effective strategy id, bit for bit the stored `i64` read as `u64`.
    pub sid: u64,
    pub coin: Arc<str>,
    /// The coin with contract tails removed, so `JCT_RP` and `JCT` group together.
    pub coin_key: Arc<str>,
    pub short: bool,
    pub lev: f64,
    /// Entry and close, UTC milliseconds; a core without a measured clock offset reads on its own
    /// clock and is listed in the answer.
    pub open_ms: Option<i64>,
    /// Resolution of the recorded entry, for distinguishing edits in the same second.
    pub open_precision_ms: Option<u16>,
    pub close_ms: i64,
    pub close_precision_ms: u16,
    pub hold_sec: Option<i64>,
    pub currency: Option<&'static str>,
    /// Qualified current native market, only when one catalogue alias and quote match the row.
    pub market: Option<Arc<str>>,
    /// Settled result in the trade's own currency.
    pub profit_native: Option<f64>,
    /// Result in USDT; `None` when no rate is known, which is never read as zero.
    pub profit_usdt: Option<f64>,
    /// Return on what was spent, percent.
    pub profit_pct: Option<f64>,
    /// Entry notional in USDT, under the Report's volume rules.
    pub volume_usdt: Option<f64>,
    /// Reconstructed entry notional in native settlement currency where Report supports it.
    pub volume_native: Option<f64>,
    pub reason: Reason,
    /// Current name, resolved through the live list, the archive, the row, then `#id`.
    pub name: Arc<str>,
    /// The name the row recorded when the trade happened.
    pub name_at_trade: Option<Arc<str>>,
    pub buy_price: Option<f64>,
    pub sell_price: Option<f64>,
    /// Displayed report id.
    pub record_id: Option<i64>,
    /// Only requested source cells, in projection order.
    pub source: Vec<Value>,
    /// Raw texts, read only when an answer shows them.
    pub sell_reason: Option<String>,
    pub channel_name: Option<String>,
    pub comment: Option<String>,
    /// Entry-condition values in the order the read asked for them.
    pub entry: Vec<Option<f64>>,
}

impl Trade {
    /// Recorded interval between entry completion and close.
    pub fn hold_ms(&self) -> Option<i64> {
        ClosedTrade::hold_ms(self)
    }

    /// Resolution of [`Self::hold_ms`]: the coarser of its two endpoint columns.
    pub fn hold_precision_ms(&self) -> Option<u16> {
        self.hold_ms()
            .and(self.open_precision_ms)
            .map(|open| open.max(self.close_precision_ms))
    }

    /// Apply the half-open millisecond range after the index selected the two boundary seconds.
    fn in_window(&self, basis: filter::DateField, range: std::ops::Range<i64>) -> bool {
        match basis {
            filter::DateField::Buy => self.open_ms.is_some_and(|ms| range.contains(&ms)),
            filter::DateField::Close => range.contains(&self.close_ms),
        }
    }
}

impl ClosedTrade for Trade {
    fn sid(&self) -> u64 {
        self.sid
    }

    fn coin(&self) -> &str {
        &self.coin
    }

    fn coin_key(&self) -> &str {
        &self.coin_key
    }

    fn lev(&self) -> f64 {
        self.lev
    }

    fn open_ms(&self) -> Option<i64> {
        self.open_ms
    }

    fn close_ms(&self) -> i64 {
        self.close_ms
    }

    fn hold_sec(&self) -> Option<i64> {
        self.hold_sec
    }

    fn currency(&self) -> Option<&'static str> {
        self.currency
    }

    fn profit_native(&self) -> Option<f64> {
        self.profit_native
    }

    fn profit_usdt(&self) -> Option<f64> {
        self.profit_usdt
    }

    fn profit_pct(&self) -> Option<f64> {
        self.profit_pct
    }

    fn volume_usdt(&self) -> Option<f64> {
        self.volume_usdt
    }

    fn volume_native(&self) -> Option<f64> {
        self.volume_native
    }

    fn reason(&self) -> Reason {
        self.reason
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn name_at_trade(&self) -> Option<&str> {
        self.name_at_trade.as_deref()
    }

    fn entry(&self) -> &[Option<f64>] {
        &self.entry
    }
}

#[cfg(test)]
impl Trade {
    /// A valued long trade for unit tests, closed at `close_ms` with `profit` USDT.
    pub fn sample(core: u64, sid: u64, coin: &str, close_ms: i64, profit: f64) -> Self {
        Trade {
            core,
            rec: close_ms,
            sid,
            coin: Arc::from(coin),
            coin_key: Arc::from(crate::symbol::coin_match_key(coin).as_str()),
            short: false,
            lev: 1.0,
            open_ms: Some(close_ms - 30_000),
            open_precision_ms: Some(1000),
            close_ms,
            close_precision_ms: 1000,
            hold_sec: Some(30),
            currency: Some("USDT"),
            market: None,
            profit_native: Some(profit),
            profit_usdt: Some(profit),
            profit_pct: Some(profit),
            volume_usdt: Some(100.0),
            volume_native: Some(100.0),
            reason: Reason::SellPrice,
            name: Arc::from(format!("#{sid}").as_str()),
            name_at_trade: None,
            buy_price: Some(1.0),
            sell_price: Some(1.0),
            record_id: None,
            source: Vec::new(),
            sell_reason: None,
            channel_name: None,
            comment: None,
            entry: Vec::new(),
        }
    }
}

/// What a read keeps besides the numbers.
#[derive(Default)]
pub struct Want {
    /// Typed source columns requested by a detailed row query.
    pub source: Vec<&'static str>,
    /// Keep the raw sell reason, channel name and comment.
    pub text: bool,
    /// Entry columns to read, tuner field names.
    pub entry: Vec<&'static str>,
}

/// The filtered trades, oldest close first, with what the read could not value.
pub struct Loaded {
    pub trades: Vec<Trade>,
    pub cores_without_clock_offset: BTreeSet<u64>,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Columns the read projects, in this order; entry columns follow.
const COLUMNS: &[&str] = &[
    "closedate",
    "buydate",
    "coin",
    "isshort",
    "lev",
    "channelname",
    "sellreason",
    "basecurrency",
    "profitbtc",
    "valuation_profit_usdt",
    "profitpct",
    "buyprice",
    "sellprice",
    "id",
    "comment",
    crate::db::NOTIFY_ENTRY_VOLUME_NATIVE_COLUMN,
    crate::db::MINI_ENTRY_VOLUME_RATE_COLUMN,
    "buydatems",
    "closedatems",
];

/// Every entry field a filter, a group or a column may name: the tuner's whitelist.
pub fn entry_field(name: &str) -> Option<&'static str> {
    crate::db::tuner::FIELDS
        .iter()
        .find(|field| field.col == name)
        .map(|field| field.col)
}

/// Read the trades `filter` selects on `scope`'s cores, then run `extra` on the same snapshot.
///
/// Args:
///     scope: Authorized cores and their live strategy names.
///     filter: The client's filter; its window is required.
///     want: Texts and entry columns to keep.
///     extra: Further reads on the same snapshot for the selected trades.
///
/// Errors:
///     A bad filter, a read failure, a read past its time budget, or more than [`MAX_TRADES`].
pub fn load<T>(
    scope: &Scope,
    filter: &TradeFilter,
    want: &Want,
    extra: impl FnOnce(&rusqlite::Connection, &[Trade]) -> Result<T>,
) -> Result<(Loaded, T)> {
    let (from_ms, to_ms) = filter::window(filter)?;
    let mut entry_fields = want.entry.clone();
    for bound in &filter.entry {
        let Some(field) = entry_field(&bound.field) else {
            bail!("entry field {} is not a tuner field", bound.field);
        };
        if !entry_fields.contains(&field) {
            entry_fields.push(field);
        }
    }
    let residual = filter::residual(filter, &entry_fields)?;
    let sids = filter::strategy_ids(filter)?;
    let mut conn = crate::db::open_reader().map_err(read_error)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    conn.progress_handler(10_000, Some(move || Instant::now() >= deadline))?;
    let snapshot = crate::db::read_snapshot(&conn).map_err(read_error)?;
    let axis =
        crate::db::ReportAxis::load(&snapshot, &jiff::tz::TimeZone::UTC).map_err(read_error)?;
    let archive = crate::db::archive_strategy_names(&snapshot).map_err(read_error)?;
    let report = crate::db::ReportFilter {
        core_uids: scope.cores.clone(),
        // SQL uses inclusive whole-second indexes. Refine boundary rows by their actual stamp below.
        date_from: Some(from_ms.div_euclid(1000)),
        date_to: Some((to_ms - 1).div_euclid(1000)),
        emulator: if filter.include_emulator {
            None
        } else {
            Some(false)
        },
        side: match filter.side {
            None => crate::db::SideFilter::All,
            Some(filter::Side::Long) => crate::db::SideFilter::Long,
            Some(filter::Side::Short) => crate::db::SideFilter::Short,
        },
        period_basis: match filter.date_field {
            filter::DateField::Close => crate::db::PeriodBasis::CloseDate,
            filter::DateField::Buy => crate::db::PeriodBasis::OpenDate,
        },
        strategies: (!sids.is_empty()).then(|| {
            scope
                .cores
                .iter()
                .flat_map(|core| {
                    sids.iter().map(|sid| crate::db::ReportStrategyKey {
                        core_uid: *core,
                        strategy_id: *sid,
                    })
                })
                .collect()
        }),
        rows: crate::db::RowScope::Closed,
        axis: axis.clone(),
        ..Default::default()
    };
    let mut cols: Vec<String> = COLUMNS.iter().map(|c| c.to_string()).collect();
    cols.extend(entry_fields.iter().map(|c| c.to_string()));
    cols.extend(want.source.iter().map(|c| c.to_string()));
    let mut builder = Builder {
        scope,
        archive: &archive,
        axis: &axis,
        want,
        entry_len: entry_fields.len(),
        interned: HashMap::new(),
        projected: Vec::new(),
    };
    // Shared by the visit and the reset: a retry after a corrupt valuation cache starts over.
    let collected = std::cell::RefCell::new((Vec::new(), false));
    let mut no_offset = BTreeSet::new();
    let mut visit = |core: u64, rec: i64, sid: i64, cells: &mut [Value]| {
        if axis.offset_secs(core, to_ms / 1000).is_none() {
            no_offset.insert(core);
        }
        let Some(trade) = builder.build(core, rec, sid as u64, cells) else {
            return true;
        };
        if !trade.in_window(filter.date_field, from_ms..to_ms) {
            return true;
        }
        if !residual.keeps(&trade) {
            return true;
        }
        let mut collected = collected.borrow_mut();
        if collected.0.len() >= MAX_TRADES {
            collected.1 = true;
            return false;
        }
        collected.0.push(trade);
        true
    };
    let mut reset = || *collected.borrow_mut() = (Vec::new(), false);
    crate::db::scan_closed_trades_moving(&snapshot, &report, &cols, &mut visit, &mut reset)
        .map_err(read_error)?;
    let (mut trades, overflow) = collected.into_inner();
    if overflow {
        bail!("more than {MAX_TRADES} trades match; narrow the window or the cores");
    }
    trades.sort_by_key(|t| (t.close_ms, t.core, t.rec));
    let more = extra(&snapshot, &trades)?;
    Ok((
        Loaded {
            trades,
            cores_without_clock_offset: no_offset,
            from_ms,
            to_ms,
        },
        more,
    ))
}

/// Turns projected cells into trades, interning the strings that repeat.
struct Builder<'a> {
    scope: &'a Scope,
    archive: &'a HashMap<(u64, i64), String>,
    axis: &'a crate::db::ReportAxis,
    want: &'a Want,
    entry_len: usize,
    interned: HashMap<String, Arc<str>>,
    projected: Vec<Cell>,
}

impl Builder<'_> {
    /// One string shared by every trade that carries it.
    fn intern(interned: &mut HashMap<String, Arc<str>>, text: &str) -> Arc<str> {
        if let Some(found) = interned.get(text) {
            return found.clone();
        }
        let shared: Arc<str> = Arc::from(text);
        interned.insert(text.to_string(), shared.clone());
        shared
    }

    /// Build a trade if the row has the requested projection and a usable close time.
    fn build(&mut self, core: u64, rec: i64, sid: u64, cells: &mut [Value]) -> Option<Trade> {
        let source_start = COLUMNS.len() + self.entry_len;
        cells.get(..source_start + self.want.source.len())?;
        let (header, source) = cells.split_at_mut(source_start);
        self.projected.clear();
        self.projected.extend(
            header
                .iter_mut()
                .map(|cell| report_cell(std::mem::replace(cell, Value::Null))),
        );
        let names = [
            self.scope.live_names.get(&(core, sid)).map(String::as_str),
            self.archive.get(&(core, sid as i64)).map(String::as_str),
        ];
        let typed = decode_automation_trade(
            RawRow(&self.projected),
            self.axis,
            core,
            sid,
            names,
            self.want.text,
        )?;
        let market = typed
            .currency
            .filter(|_| typed.reason != Reason::Funding)
            .and_then(|currency| self.scope.markets.resolve(core, typed.coin, currency));
        Some(Trade {
            core,
            rec,
            sid,
            coin: Self::intern(&mut self.interned, typed.coin),
            coin_key: Self::intern(
                &mut self.interned,
                &crate::symbol::coin_match_key(typed.coin),
            ),
            short: typed.short,
            lev: typed.lev,
            open_ms: typed.open_ms,
            open_precision_ms: typed.open_precision_ms,
            close_ms: typed.close_ms,
            close_precision_ms: typed.close_precision_ms,
            hold_sec: typed.hold_sec,
            currency: typed.currency,
            market,
            profit_native: typed.profit_native,
            profit_usdt: typed.profit_usdt,
            profit_pct: typed.profit_pct,
            volume_usdt: typed.volume_usdt,
            volume_native: typed.volume_native,
            reason: typed.reason,
            name: Self::intern(&mut self.interned, &typed.name),
            name_at_trade: typed
                .name_at_trade
                .map(|name| Self::intern(&mut self.interned, name)),
            buy_price: typed.buy_price,
            sell_price: typed.sell_price,
            record_id: typed.record_id,
            source: source
                .iter_mut()
                .map(|cell| std::mem::replace(cell, Value::Null))
                .collect(),
            sell_reason: typed.sell_reason.map(str::to_owned),
            channel_name: typed.channel_name.map(str::to_owned),
            comment: typed.comment.map(str::to_owned),
            entry: typed.entry,
        })
    }
}

#[cfg(test)]
mod tests;
