//! A headless market recorder over the same files and request gate as the host application.

mod poll;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::tape::Tick;

pub use crate::candles::ChartCandle;
pub use crate::price::{PriceSample, PriceSpan};
pub use crate::store::trade::StoredSpan;
pub use moon_tape_model::ticks::deltas::Bar;
pub use poll::{RestKlinePoll, RestQuotePoll, RestTradePoll};

use crate::fetch::{archive, gate, venue_caps};
use crate::kline::cache::{KlineCache, MergeItem};
use crate::price::{MARKET_PRICES_DB_FILE, QuoteStore};
use crate::settings::LiveWindow;
use crate::store::trade::{LocalTradeStore, TRADES_DB_FILE};
use crate::venue::Venue;

/// An inclusive Unix-millisecond read or fetch window.
pub type Span = (i64, i64);

/// A caller name for one venue-native market and the interval of its recorded candles.
#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub exchange_key: String,
    pub market: String,
    pub venue: Venue,
    pub bar_minutes: u32,
}

/// Resource limits for one recorder. Venue endpoint weights and request intervals stay shared.
#[derive(Clone, Copy, Debug)]
pub struct Caps {
    /// Maximum ticks requested in one public trade poll.
    pub trade_ticks: usize,
    /// Optional maximum packed trade bytes retained on disk.
    pub trade_bytes: Option<i64>,
    /// Maximum daily archive bytes admitted by one explicit archive poll.
    pub archive_bytes: u64,
    /// Maximum candle pages requested by one poll.
    pub kline_pages: usize,
}

impl Default for Caps {
    /// Bound a poll by the shared trade limit, one candle page and a finite archive allowance.
    fn default() -> Self {
        Self {
            trade_ticks: crate::fetch::paging::TICK_BUDGET,
            trade_bytes: None,
            archive_bytes: 256 * 1024 * 1024,
            kline_pages: 1,
        }
    }
}

/// All paths and live policy are supplied by the headless caller.
pub struct Config {
    pub db_dir: PathBuf,
    pub archive_root: PathBuf,
    pub symbols: Vec<Symbol>,
    pub window: LiveWindow,
    pub caps: Caps,
}

/// Start can fail before the writer publishes any handle.
#[derive(Debug)]
pub enum StartError {
    AlreadyRunning,
    Failed(anyhow::Error),
}

impl fmt::Display for StartError {
    /// Include the startup failure context in a caller's logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("a headless recorder is already running"),
            Self::Failed(error) => write!(f, "could not start the headless recorder: {error:#}"),
        }
    }
}

impl std::error::Error for StartError {}

/// Exact contiguous stretches reported by a public or injected trade source.
#[derive(Default)]
pub struct TradeBatch {
    pub covered: Coverage,
    pub ticks: Vec<Tick>,
}

/// A trade-source poll with the resolved exchange address and the current recording window.
pub struct TradeRequest<'a> {
    pub symbol: &'a Symbol,
    pub span: Span,
    pub now_ms: i64,
    pub max_ticks: usize,
}

/// Obtain trade prints and their confirmed coverage without taking ownership of storage.
pub trait TradeSource {
    fn poll(&self, request: TradeRequest<'_>) -> Result<TradeBatch>;
}

type Work = Box<dyn FnOnce(&mut Stores) + Send>;

/// Own the writer lifetime and retain the guarded process slot until every file is closed.
struct Running {
    tx: mpsc::SyncSender<Work>,
    worker: JoinHandle<Result<()>>,
    lease: Arc<()>,
}

static CURRENT: OnceLock<Mutex<Weak<()>>> = OnceLock::new();
/// Revisit an unchanged moving retention edge while the recorder is idle or busy.
const TRADE_RETENTION_INTERVAL: Duration = Duration::from_secs(60);

/// One headless recorder per process, with explicit, synchronous input and read-back methods.
pub struct Recorder {
    config: Config,
    running: Option<Running>,
}

impl Recorder {
    /// Reserve the process slot and open the stores before accepting any work.
    pub fn start(mut config: Config) -> std::result::Result<Self, StartError> {
        let lease = Arc::new(());
        {
            let mut slot = CURRENT
                .get_or_init(Mutex::default)
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.upgrade().is_some() {
                return Err(StartError::AlreadyRunning);
            }
            *slot = Arc::downgrade(&lease);
        }
        validate(&config).map_err(StartError::Failed)?;
        config.db_dir = std::path::absolute(&config.db_dir)
            .map_err(|error| StartError::Failed(error.into()))?;
        config.archive_root = std::path::absolute(&config.archive_root)
            .map_err(|error| StartError::Failed(error.into()))?;
        let root = config.db_dir.clone();
        let ceiling = config.caps.trade_bytes;
        let window = config.window.clone();
        let (tx, rx) = mpsc::sync_channel::<Work>(32);
        let (ready, opened) = mpsc::channel();
        #[cfg(any(test, feature = "test-support"))]
        let frozen = crate::clock::frozen_clock();
        let worker = std::thread::Builder::new()
            .name("market-recorder".into())
            .spawn(move || {
                #[cfg(any(test, feature = "test-support"))]
                let _clock = crate::clock::freeze_clock(frozen);
                let mut stores = match Stores::open(root, ceiling, window) {
                    Ok(stores) => {
                        let _ = ready.send(Ok(()));
                        stores
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return Ok(());
                    }
                };
                if let Err(error) = stores.trades.prune_ceiling() {
                    log::warn!("headless trade byte maintenance failed: {error:#}");
                }
                if let Err(error) = stores.maintain_trade_retention() {
                    log::warn!("headless trade retention failed: {error:#}");
                }
                loop {
                    match rx.recv_timeout(TRADE_RETENTION_INTERVAL) {
                        Ok(work) => work(&mut stores),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Err(error) = stores.maintain_trade_retention() {
                                log::warn!("headless trade retention failed: {error:#}");
                            }
                        }
                    }
                }
                stores.close()
            })
            .map_err(|error| StartError::Failed(error.into()))?;
        match opened.recv() {
            Ok(Ok(())) => Ok(Self {
                config,
                running: Some(Running { tx, worker, lease }),
            }),
            result => {
                let _ = worker.join();
                match result {
                    Ok(Err(error)) => Err(StartError::Failed(error)),
                    _ => Err(StartError::Failed(anyhow::anyhow!(
                        "recorder closed during startup"
                    ))),
                }
            }
        }
    }

    /// Read live margin and retention immediately before asking the source.
    pub fn poll_trades(&self, symbol: &str, source: &(impl TradeSource + ?Sized)) -> Result<()> {
        self.poll_trades_at(symbol, source, crate::clock::now_unix_ms_i64())
    }

    /// Poll with an explicit UTC clock, for deterministic callers and recorded inputs.
    pub fn poll_trades_at(
        &self,
        symbol: &str,
        source: &(impl TradeSource + ?Sized),
        now_ms: i64,
    ) -> Result<()> {
        self.running.as_ref().context("recorder is shut down")?;
        let symbol = self.symbol(symbol)?;
        let window = &self.config.window;
        let from_ms = now_ms
            .saturating_sub(window.margin_ms())
            .max(window.retention_edge_ms(now_ms).unwrap_or(i64::MIN));
        let span = (from_ms, now_ms);
        let max_ticks = self.config.caps.trade_ticks;
        let batch = source.poll(TradeRequest {
            symbol,
            span,
            now_ms,
            max_ticks,
        })?;
        ensure!(
            batch.ticks.len() <= max_ticks,
            "trade source exceeded the configured tick cap"
        );
        self.ingest_ticks_at(
            &symbol.name,
            TradeBatch {
                covered: batch.covered.clip(&Coverage::one(span)),
                ticks: batch.ticks,
            },
            now_ms,
        )
    }

    /// Fill a requested window from daily archives under the standalone archive cap.
    pub fn poll_archive(&self, symbol: &str, span: Span) -> Result<()> {
        self.poll_archive_with(symbol, span, |route, market, missing, storage| {
            archive::fill(route, market, missing, gate::shared(), storage)
        })
    }

    /// Ask only for archive time inside the live retention horizon.
    fn poll_archive_with(
        &self,
        symbol: &str,
        span: Span,
        fetch: impl FnOnce(
            venue_caps::ArchiveRoute,
            &str,
            &Coverage,
            archive::ArchiveStorage<'_>,
        ) -> std::result::Result<archive::ArchiveFill, archive::ArchiveError>,
    ) -> Result<()> {
        self.running.as_ref().context("recorder is shut down")?;
        let symbol = self.symbol(symbol)?;
        let route = venue_caps::archive_route(symbol.venue, &symbol.market)
            .context("no daily archive route for this symbol")?;
        let now_ms = crate::clock::now_unix_ms_i64();
        let missing = Coverage::one(self.retained_span(span, now_ms));
        if missing.is_empty() {
            return Ok(());
        }
        let storage = archive::ArchiveStorage::bounded(
            &self.config.archive_root,
            self.config.caps.archive_bytes,
        );
        let fill = fetch(route, &symbol.market, &missing, storage)
            .map_err(|error| anyhow::anyhow!("daily archive: {error:?}"))?;
        if let Some(error) = fill.deferred.filter(|_| fill.covered.is_empty()) {
            anyhow::bail!("daily archive: {error:?}");
        }
        self.ingest_ticks_at(
            &symbol.name,
            TradeBatch {
                covered: fill.covered.clip(&missing),
                ticks: fill.ticks,
            },
            now_ms,
        )
    }

    /// File the source's confirmed stretches. A missing interval is never inferred from prints.
    pub fn ingest_ticks(&self, symbol: &str, batch: TradeBatch) -> Result<()> {
        self.ingest_ticks_at(symbol, batch, crate::clock::now_unix_ms_i64())
    }

    /// Clip to the retained edge before filing, keeping the poll's clock when it was explicit.
    fn ingest_ticks_at(&self, symbol: &str, mut batch: TradeBatch, now_ms: i64) -> Result<()> {
        let symbol = self.symbol(symbol)?.clone();
        batch.covered = batch.covered.clip(&Coverage::one(
            self.retained_span((i64::MIN, i64::MAX), now_ms),
        ));
        batch.ticks.retain(|tick| {
            tick.time_ms.is_finite() && batch.covered.contains_ms(tick.time_ms as i64)
        });
        self.work(move |stores| {
            stores.trades.write(
                &symbol.exchange_key,
                &symbol.market,
                &batch.covered,
                &batch.ticks,
            )
        })
    }

    /// File snapshots for a single-symbol configuration.
    pub fn ingest_quotes(&self, samples: &[PriceSample]) -> Result<()> {
        self.ingest_quotes_for(&self.only_symbol()?.name, samples)
    }

    /// File snapshots of one configured symbol without filling time between observations.
    pub fn ingest_quotes_for(&self, symbol: &str, samples: &[PriceSample]) -> Result<()> {
        let symbol = self.symbol(symbol)?.clone();
        let samples = samples.to_vec();
        self.work(move |stores| {
            stores
                .quotes
                .write(&symbol.exchange_key, &symbol.market, &samples)
        })
    }

    /// Poll and file a snapshot from the book-ticker route.
    pub fn poll_quote(&self, symbol: &str, source: &RestQuotePoll) -> Result<()> {
        self.poll_quote_with(symbol, |symbol| source.poll(symbol))
    }

    /// File only an available snapshot, regardless of which transport supplied it.
    fn poll_quote_with(
        &self,
        symbol: &str,
        fetch: impl FnOnce(&Symbol) -> Result<Option<PriceSample>>,
    ) -> Result<()> {
        self.running.as_ref().context("recorder is shut down")?;
        if let Some(sample) = fetch(self.symbol(symbol)?)? {
            self.ingest_quotes_for(symbol, &[sample])?;
        }
        Ok(())
    }

    /// File sealed candle buckets for a single-symbol configuration.
    pub fn ingest_bars(&self, candles: &[ChartCandle]) -> Result<()> {
        self.ingest_bars_for(&self.only_symbol()?.name, candles)
    }

    /// Write only complete buckets for the symbol's configured interval.
    pub fn ingest_bars_for(&self, symbol: &str, candles: &[ChartCandle]) -> Result<()> {
        self.file_bars(symbol, candles, false)
    }

    /// Poll public candles and fill their holes while preserving existing recorded bars.
    pub fn poll_bars(&self, symbol: &str, span: Span, source: &RestKlinePoll) -> Result<()> {
        self.poll_bars_with(symbol, span, |symbol, span, pages| {
            source.poll(symbol, span, pages)
        })
    }

    /// Route any polled candle response through the same fill-only storage path.
    fn poll_bars_with(
        &self,
        symbol: &str,
        span: Span,
        fetch: impl FnOnce(&Symbol, Span, usize) -> Result<Vec<ChartCandle>>,
    ) -> Result<()> {
        self.running.as_ref().context("recorder is shut down")?;
        let candles = fetch(self.symbol(symbol)?, span, self.config.caps.kline_pages)?;
        self.file_bars(symbol, &candles, true)
    }

    /// Seal and file either authoritative bars or an explicitly fill-only source.
    fn file_bars(&self, symbol: &str, candles: &[ChartCandle], fill_only: bool) -> Result<()> {
        let symbol = self.symbol(symbol)?.clone();
        self.running.as_ref().context("recorder is shut down")?;
        let interval = bar_ms(symbol.bar_minutes);
        let current = crate::clock::now_unix_ms_i64().div_euclid(interval) * interval;
        let mut rows: Vec<_> = candles
            .iter()
            .copied()
            .filter(|row| row.t_open_ms.is_finite())
            .collect();
        crate::kline::sealed::retain_sealed(&mut rows, current, interval, None);
        if rows.is_empty() {
            return Ok(());
        }
        self.work(move |stores| {
            let item = MergeItem {
                exchange: symbol.exchange_key,
                market: symbol.market,
                kind_min: symbol.bar_minutes,
                rows,
            };
            ensure!(
                stores.bars.merge_written(item, fill_only),
                "no candle write was confirmed"
            );
            Ok(())
        })
    }

    /// Read held trade spans in the requested UTC window.
    pub fn ticks(&self, symbol: &str, (from, to): Span) -> Result<Vec<StoredSpan>> {
        let symbol = self.symbol(symbol)?.clone();
        let (from, to) = self.retained_span((from, to), crate::clock::now_unix_ms_i64());
        self.work(move |stores| {
            stores
                .trades
                .read(&symbol.exchange_key, &symbol.market, from, to)
        })
    }

    /// Intersect a request with the current lower retention edge.
    fn retained_span(&self, (from, to): Span, now_ms: i64) -> Span {
        (
            from.max(
                self.config
                    .window
                    .retention_edge_ms(now_ms)
                    .unwrap_or(i64::MIN),
            ),
            to,
        )
    }

    /// Read committed quote spans clipped to the requested UTC window.
    pub fn quotes(&self, symbol: &str, (from, to): Span) -> Result<Vec<PriceSpan>> {
        let symbol = self.symbol(symbol)?.clone();
        self.work(move |stores| {
            Ok(stores
                .quotes
                .read(&symbol.exchange_key, &symbol.market, from, to)?)
        })
    }

    /// Read bars whose opening timestamps lie in the requested UTC window.
    pub fn bars(&self, symbol: &str, (from, to): Span) -> Result<Vec<Bar>> {
        let symbol = self.symbol(symbol)?.clone();
        self.work(move |stores| {
            let candles = stores
                .bars
                .read_range(
                    &symbol.exchange_key,
                    &symbol.market,
                    symbol.bar_minutes,
                    from,
                    to,
                )
                .context("candle read did not answer")?;
            Ok(candles
                .into_iter()
                .map(|row| Bar {
                    from_ms: row.t_open_ms as i64,
                    to_ms: (row.t_open_ms as i64).saturating_add(bar_ms(symbol.bar_minutes)),
                    open: f64::from(row.open),
                    high: f64::from(row.high),
                    low: f64::from(row.low),
                    close: f64::from(row.close),
                })
                .collect())
        })
    }

    /// Resolve a caller name once so a write cannot cross into another symbol's file key.
    fn symbol(&self, name: &str) -> Result<&Symbol> {
        self.config
            .symbols
            .iter()
            .find(|symbol| symbol.name == name)
            .context("unknown recording symbol")
    }

    /// Require an unambiguous default for input samples that do not carry a symbol.
    fn only_symbol(&self) -> Result<&Symbol> {
        match self.config.symbols.as_slice() {
            [symbol] => Ok(symbol),
            _ => anyhow::bail!("choose a configured symbol for this input"),
        }
    }

    /// Send work to the writer and surface errors before the caller advances its input.
    fn work<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Stores) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let running = self.running.as_ref().context("recorder is shut down")?;
        let (send, receive) = mpsc::channel();
        running
            .tx
            .send(Box::new(move |stores| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    stores.maintain_trade_retention()?;
                    action(stores)
                }))
                .unwrap_or_else(|panic| {
                    let detail = panic
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("unknown panic payload");
                    log::error!("headless recorder work panicked: {detail}");
                    Err(anyhow::anyhow!("recorder work panicked: {detail}"))
                });
                let _ = send.send(result);
            }))
            .map_err(|_| anyhow::anyhow!("recorder writer disconnected"))?;
        receive.recv().context("recorder writer did not answer")?
    }

    /// Close the queue, wait for the writer to flush and close its stores, then release the slot.
    pub fn shutdown(&mut self) -> Result<()> {
        let Some(Running { tx, worker, lease }) = self.running.take() else {
            return Ok(());
        };
        drop(tx);
        let result = worker
            .join()
            .map_err(|_| anyhow::anyhow!("recorder writer panicked"))?;
        drop(lease);
        result
    }
}

impl Drop for Recorder {
    /// Dropping the recorder has the same draining semantics as explicit shutdown.
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            log::error!("headless recorder shutdown failed: {error:#}");
        }
    }
}

/// Reject aliases with an ambiguous name or storage key and limits that cannot make progress.
fn validate(config: &Config) -> Result<()> {
    ensure!(
        config.caps.trade_ticks > 0 && config.caps.kline_pages > 0,
        "poll caps must be positive"
    );
    ensure!(
        config.caps.trade_bytes.is_none_or(|cap| cap >= 0),
        "negative trade byte cap"
    );
    ensure!(
        !config.symbols.is_empty(),
        "at least one symbol is required"
    );
    let mut names = std::collections::HashSet::new();
    let mut keys = std::collections::HashSet::new();
    for symbol in &config.symbols {
        ensure!(
            !symbol.name.is_empty()
                && !symbol.exchange_key.is_empty()
                && !symbol.market.is_empty()
                && symbol.bar_minutes > 0,
            "invalid recording symbol"
        );
        // Quote inserts deduplicate all qualified keys in a coarse exchange family.
        let coarse = symbol
            .exchange_key
            .split('|')
            .next()
            .unwrap_or(&symbol.exchange_key);
        ensure!(names.insert(&symbol.name), "duplicate recording symbol");
        ensure!(
            keys.insert((coarse, &symbol.market)),
            "recording symbols share a quote storage key"
        );
    }
    Ok(())
}

/// Convert the configured whole-minute interval to milliseconds.
fn bar_ms(minutes: u32) -> i64 {
    i64::from(minutes) * 60_000
}

/// The writer's ordinary compatible trade, price and candle stores.
struct Stores {
    trades: LocalTradeStore,
    quotes: QuoteStore,
    bars: KlineCache,
    window: LiveWindow,
    last_retention: Option<(Instant, u16)>,
    _lease: crate::sqlite::lease::PathLease,
}

impl Stores {
    /// Open named stores inside the explicit data directory.
    fn open(root: PathBuf, ceiling: Option<i64>, window: LiveWindow) -> Result<Self> {
        std::fs::create_dir_all(&root)?;
        let trade_path = root.join(TRADES_DB_FILE);
        let quote_path = root.join(MARKET_PRICES_DB_FILE);
        let bar_path = root.join(crate::kline::cache::FILE_NAME);
        let lease = crate::sqlite::lease::PathLease::acquire_many([
            root.as_path(),
            &trade_path,
            &quote_path,
            &bar_path,
        ])?;
        let trades = LocalTradeStore::open(&trade_path, ceiling)?;
        let quotes = QuoteStore::open(&quote_path)?;
        let bars = KlineCache::open_reserved(bar_path, Some(lease.clone()), None)
            .context("candle store could not open")?;
        if let Err(error) = trades.initialize() {
            bars.close()?;
            return Err(error);
        }
        Ok(Self {
            trades,
            quotes,
            bars,
            window,
            last_retention: None,
            _lease: lease,
        })
    }

    /// React immediately to a changed horizon and otherwise trim at the maintenance interval.
    fn maintain_trade_retention(&mut self) -> Result<()> {
        let days = self.window.max_age_days();
        let now = Instant::now();
        if self.last_retention.is_some_and(|(last, previous)| {
            previous == days && now.duration_since(last) < TRADE_RETENTION_INTERVAL
        }) {
            return Ok(());
        }
        if let Some(edge) = self
            .window
            .retention_edge_ms(crate::clock::now_unix_ms_i64())
        {
            self.trades.prune_before(edge)?;
        }
        self.last_retention = Some((now, days));
        Ok(())
    }

    /// Close the candle worker after its accepted writes, then drop the local stores.
    fn close(self) -> Result<()> {
        self.bars.close()?;
        Ok(())
    }
}
