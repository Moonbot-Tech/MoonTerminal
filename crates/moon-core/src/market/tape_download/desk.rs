//! What a market's download works with: the stores, its place in the job and its progress.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use moon_market_record::candles::ChartCandle;
use moon_market_record::disk;
use moon_market_record::kline::cache::{KIND_5M_MS, KlineCache, MergeItem};
use moon_market_record::store::tiles::TileSource;
use moon_market_record::store::trade::{AddError, StoredSpan, TradeCache};
use moon_market_record::venue::Venue;
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

use super::{CoinState, Halt, Reason, Why, candles};
use crate::db::{backtest_downloads, backtest_sets};

/// The least that has to be free, whatever is to come.
const LEAST_ROOM: u64 = 64 << 20;

/// Where a market's stretches are written down; the tests keep their own.
pub(super) trait Book: Sync {
    /// Put stretches into the collection: their prints are stored.
    fn keep(&self, kept: &[(i64, i64)]) -> Result<(), Halt>;
    /// Take a time as read, and what was kept of it into the collection.
    fn filed(&self, read: (i64, i64), kept: &[(i64, i64)]) -> Result<(), Halt>;
}

/// A market of a job in the sets' own file.
pub(super) struct Sets<'a> {
    pub job: i64,
    pub set: i64,
    pub exchange: &'a str,
    pub market: &'a str,
}

/// The collection is there no more: the job goes with it.
fn answered<T>(answer: anyhow::Result<Option<T>>) -> Result<(), Halt> {
    match answer {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(Halt::Stopped),
        Err(error) => Err(Halt::Job(Why::Sets(format!("{error:#}")))),
    }
}

impl Book for Sets<'_> {
    fn keep(&self, kept: &[(i64, i64)]) -> Result<(), Halt> {
        let at = backtest_sets::SetMarket {
            exchange: self.exchange.to_owned(),
            market: self.market.to_owned(),
        };
        let kept = kept.iter().map(|&(from_ms, to_ms)| backtest_sets::Stretch {
            at: at.clone(),
            from_ms,
            to_ms,
        });
        answered(backtest_sets::add(self.set, &kept.collect::<Vec<_>>()))
    }

    fn filed(&self, read: (i64, i64), kept: &[(i64, i64)]) -> Result<(), Halt> {
        answered(backtest_downloads::filed(self.job, self.market, read, kept))
    }
}

/// How far a market of the job has got.
pub(super) struct Slot {
    pub market: Arc<str>,
    pub state: Mutex<CoinState>,
    /// Of its time, ms: what is to be gone over in this go, and what has been seen of it.
    pub wanted_ms: AtomicI64,
    pub from_ms: AtomicI64,
    pub seen_ms: AtomicI64,
    /// Of its files, bytes: what they weigh and what has come.
    pub weight: AtomicU64,
    pub received: Arc<AtomicU64>,
    pub files: AtomicUsize,
    pub files_done: AtomicUsize,
}

impl Slot {
    pub fn new(market: &str, state: CoinState) -> Self {
        Self {
            market: market.into(),
            state: Mutex::new(state),
            wanted_ms: AtomicI64::new(0),
            from_ms: AtomicI64::new(0),
            seen_ms: AtomicI64::new(0),
            weight: AtomicU64::new(0),
            received: Arc::default(),
            files: AtomicUsize::new(0),
            files_done: AtomicUsize::new(0),
        }
    }

    pub fn set(&self, state: CoinState) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// Its state as it is to be shown.
    pub fn state(&self) -> CoinState {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match &*state {
            CoinState::Reading(_) => {
                let of = self.wanted_ms.load(Ordering::Relaxed).max(1);
                let seen = self.seen_ms.load(Ordering::Relaxed);
                CoinState::Reading((seen as f32 / of as f32).clamp(0.0, 1.0))
            }
            state => state.clone(),
        }
    }
}

pub(super) struct Desk<'a> {
    pub trades: &'a TradeCache,
    /// Bytes the disk of that file has for it now ([`free_on`]).
    pub free: &'a (dyn Fn() -> u64 + Sync),
    pub klines: Option<&'a KlineCache>,
    pub book: &'a dyn Book,
    pub slot: &'a Slot,
    pub exchange: &'a str,
    pub market: &'a str,
    pub venue: Venue,
    pub stop: &'a AtomicBool,
    /// Rest because an exchange does not answer: why, and how many times it has been in a row.
    pub rest: &'a (dyn Fn(&str, &mut usize) -> Result<(), Halt> + Sync),
}

/// Bytes a directory's disk has beside the reserve; everything where it does not say.
pub(super) fn free_on(dir: &Path) -> u64 {
    disk::disk_space(dir).map_or(u64::MAX, |(free, total)| {
        disk::spendable(free, total).unwrap_or(0)
    })
}

fn silent() -> Halt {
    Halt::Job(Why::Store("no answer".into()))
}

impl Desk<'_> {
    pub fn go_on(&self) -> Result<(), Halt> {
        match self.stop.load(Ordering::Relaxed) {
            true => Err(Halt::Stopped),
            false => Ok(()),
        }
    }

    /// Whether so much fits without older tapes going and without the disk running full.
    ///
    /// Args:
    ///     stored: Bytes the store is to grow by.
    ///     passing: Bytes needed for a while beside them.
    pub fn check_room(&self, stored: u64, passing: u64) -> Result<(), Halt> {
        let room = self.trades.room().ok_or_else(silent)?.max(0) as u64;
        let no_room = |needs, room| Err(Halt::Job(Why::NoRoom { needs, room }));
        let needs = stored.max(LEAST_ROOM);
        if room < needs {
            return no_room(needs, room);
        }
        // The store's own answer is up to a minute old.
        let free = (self.free)();
        match free < needs + passing {
            true => no_room(needs + passing, free),
            false => Ok(()),
        }
    }

    /// Store prints where nothing is held yet, as the venue counts them.
    pub fn add(&self, covered: Coverage, ticks: Vec<Tick>) -> Result<(), Halt> {
        self.go_on()?;
        let (exchange, market, source) = (self.exchange, self.market, TileSource::Venue);
        match self.trades.add(exchange, market, covered, ticks, source) {
            Ok(_) => Ok(()),
            Err(AddError::NoRoom) => {
                let room = self.trades.room().unwrap_or(0).max(0) as u64;
                let needs = LEAST_ROOM.max(room + 1);
                Err(Halt::Job(Why::NoRoom { needs, room }))
            }
            Err(error) => Err(Halt::Job(Why::Store(error.to_string()))),
        }
    }

    /// What the store holds of a stretch.
    pub fn held(&self, (from_ms, to_ms): (i64, i64)) -> Result<Coverage, Halt> {
        let held = self.trades.held(self.exchange, self.market, from_ms, to_ms);
        held.ok_or_else(silent)
    }

    /// The stored spans that touch a stretch, whole, ascending.
    pub fn read(&self, (from_ms, to_ms): (i64, i64)) -> Result<Vec<StoredSpan>, Halt> {
        self.go_on()?;
        let spans = (self.trades).read_waiting(self.exchange, self.market, from_ms, to_ms);
        let mut spans = spans.ok_or_else(silent)?;
        spans.sort_by_key(|span| span.from_ms);
        Ok(spans)
    }

    pub fn keep(&self, kept: &[(i64, i64)]) -> Result<(), Halt> {
        self.book.keep(kept)
    }

    pub fn filed(&self, read: (i64, i64), kept: &[(i64, i64)]) -> Result<(), Halt> {
        self.book.filed(read, kept)
    }

    /// Store candles where the cache has none. A tape without them is still a tape.
    pub fn store_fives(&self, rows: Vec<ChartCandle>) {
        let Some(klines) = self.klines.filter(|_| !rows.is_empty()) else {
            return;
        };
        let stored = klines.fill_missing_confirmed(vec![MergeItem {
            exchange: self.exchange.to_owned(),
            market: self.market.to_owned(),
            kind_min: 5,
            rows,
        }]);
        if stored != [true] {
            log::warn!("tape download: candles of {} were not stored", self.market);
        }
    }

    /// The last price of the five minutes that end by a moment, where their candle is known.
    pub fn close_before(&self, ms: i64) -> Option<f32> {
        let end = ms.div_euclid(KIND_5M_MS) * KIND_5M_MS;
        let rows = self.klines?.read_range_waiting(
            self.exchange,
            self.market,
            5,
            end - KIND_5M_MS,
            end - 1,
        )?;
        rows.last().map(|row| row.close)
    }

    /// The five-minute candles before a moment, fetched where the cache lacks them: what the volume
    /// conditions look back on.
    pub fn candles_before(&self, ms: i64, looks_back_ms: i64) -> Result<Vec<ChartCandle>, Halt> {
        let Some(klines) = self.klines else {
            return Ok(Vec::new());
        };
        let from = (ms - looks_back_ms).div_euclid(KIND_5M_MS) * KIND_5M_MS;
        let to = (ms + KIND_5M_MS - 1).div_euclid(KIND_5M_MS) * KIND_5M_MS;
        let of = (self.exchange, self.venue, self.market);
        let mut rests = 0;
        loop {
            match candles::fives(klines, of, (from, to), self.stop) {
                Ok(rows) => return Ok(rows),
                Err(candles::Lack::Stopped) => return Err(Halt::Stopped),
                Err(candles::Lack::Closed) => (self.rest)("no candles come", &mut rests)?,
                Err(candles::Lack::Silent) => return Err(Halt::Coin(Reason::NoCandles)),
            }
        }
    }

    /// Everything up to a moment has been seen.
    pub fn seen(&self, ms: i64) {
        let from = self.slot.from_ms.load(Ordering::Relaxed);
        self.slot.seen_ms.fetch_max(ms - from, Ordering::Relaxed);
    }

    pub fn file_done(&self) {
        self.slot.files_done.fetch_add(1, Ordering::Relaxed);
    }
}
