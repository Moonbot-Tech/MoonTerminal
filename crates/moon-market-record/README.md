# Moon Market Record

`moon-market-record` records and reads trade prints, best bid and ask, mark and funding samples,
and sealed candles. MoonTerminal and the station use its storage and recording components.
A headless process can use the same SQLite formats without the terminal UI, app configuration,
or MoonProto sessions. Read-back uses the input types from `moon-tape-model`.

## Use in another workspace

Use matching revisions for both git dependencies.

```toml
[dependencies]
moon-market-record = { git = "https://github.com/Moonbot-Tech/MoonTerminal", package = "moon-market-record" }
moon-tape-model = { git = "https://github.com/Moonbot-Tech/MoonTerminal", package = "moon-tape-model" }
```

## Recording API

| API | Use |
| --- | --- |
| `Recorder::start(Config)` | Supply a database directory, an archive root, a list of symbols, a shared `LiveWindow`, and `Caps` for trade prints, packed trade bytes, archive bytes and candle pages. |
| `TradeSource`, `RestTradePoll` | `poll_trades` asks the source for the live lookback and stores its confirmed coverage. Use `ingest_ticks` to file trades and coverage from an existing feed. `poll_trades_at` accepts an explicit UTC clock. |
| `ingest_quotes`, `RestQuotePoll` | Inject price samples or call `poll_quote` for a Binance Spot book ticker. Its timestamp is the local receive time and the midpoint is used as the mark. An empty book yields no sample. |
| `ingest_bars`, `RestKlinePoll` | File sealed candles or call `poll_bars` to fill holes from a supported venue while keeping existing candles. Use `ingest_quotes_for` and `ingest_bars_for` to select a symbol in a multi-symbol recorder. |
| `ticks`, `quotes`, `bars` | `ticks` returns `StoredSpan`s of `Tick`s. `quotes` returns `PriceSpan`s. `bars` returns `Bar`s. All three take a symbol name and an inclusive UTC millisecond window. Candle reads select by opening time. |
| `LiveWindow` | Clones share live policy. `set_margin_s` changes the next trade lookback. `swap_max_age_days` updates the trade retention horizon, with zero retaining all ages. |
| `ArchiveStorage`, `ArchiveReserve` | `poll_archive` files confirmed coverage from published daily archives within the configured byte cap. Direct users of `fetch::archive::fill` can set a cap with `ArchiveStorage::bounded` or supply their disk-space policy with `ArchiveStorage::with_reserve` and the `disk::ArchiveReserve` trait. |
| `Recorder::shutdown` | Drain and close the writers, then release the reservation. Dropping the recorder also shuts it down. |

Only one headless recorder can run per process. A second start returns
`StartError::AlreadyRunning`. Before opening SQLite, the facade reserves its database directory
and all three database paths. A hosted trade, price or candle writer holding any of those paths
also blocks startup. The leases are process-local.

## Input contract

- Times and inclusive coverage endpoints are UTC Unix milliseconds. Trade times and candle
  opens are represented as `f64` fields of the input types. A trade batch describes only the
  stretches the source exhaustively observed. An empty tick list can still confirm a quiet
  stretch. A gap in coverage remains a gap.
- Trade prices, quote values and candle OHLC use the market's quote currency per base unit.
  Trade quantity is absolute, with a separate side. Most venue routes express size in base
  units; the OKX swap, Gate futures and Binance COIN-M routes report contract counts. The store
  keeps a print as it was answered: before valuing a read span, turn it into coins with
  [`units::to_coins`](src/units.rs), which takes the span's own source and the market's
  [`venue_caps::tick_value`](src/fetch/venue_caps.rs).
- Quote samples carry bid, ask and mark, with optional funding as a fractional rate
  (`0.0001` is 0.01%) and the next charge in UTC milliseconds. Headless snapshots cover their
  observed milliseconds. They do not fill the gaps between polls.
- `ChartCandle` uses the start of the configured bucket, base volume and quote turnover.
  Submit sealed buckets only. The recorder excludes the current bucket and newer ones.
- `Symbol::name` is the caller's unique lookup name. `market` is the exchange-native
  symbol and `venue` selects supported public routes. Keep `exchange_key` and `market`
  stable to reopen recorded data. Symbols sharing the same market in one coarse
  exchange-key family (`EX-XX` and its `EX-XX|…` groups) are rejected.

## Store layout

All three databases live under the supplied `db_dir`.

| File | Tables and retention |
| --- | --- |
| `trades.sqlite` | Current packed tape in `packs`, compatible fixed-width history in `spans`, and repair markers in `repairs`. The headless age horizon clips new and retained tape. The optional packed-byte ceiling trims oldest data first. The station uses the same trade format under its own `tape_recorder.sqlite` name. |
| `market_prices.sqlite` | Quote and optional funding spans in `segments`. The headless trade horizon and tape byte cap apply only to trade data. |
| `klines.sqlite` | Current candle day chunks in `chunks_v2`, legacy chunks in `chunks`, and protected minute days in `kept_minutes`. Startup retention is 30 days for 1-minute bars, 15 days for 2–5-minute bars, and 3,650 days for coarser kinds. |

[`fetch::bulk`](src/fetch/bulk/mod.rs) reads a market's trades over a period of any length from the exchanges' month and day files, in order and a part at a time, and files none of them in a store.
`Bulk::read` writes to disk only for a file that runs backwards in time. `Bulk::read_chart`, for a
chart somebody is waiting for, first downloads each compressed file it has not kept into the
directory it is given.

Daily downloads use `<archive_root>/tape_archive/` for bounded temporary storage. Confirmed
prints are filed in the trade store. Temporary archive files are cleaned up by the fetcher. While a
host holds `fetch::archive::ChartFiles` open for that directory, chart reads keep up to two
validated compressed files there for ten minutes after their last use, so that reopening a nearby
chart need not download them again. The headless recorder does not open it.

## Exchange limits

The [route catalog](src/fetch/venue_caps.rs) lists verified public endpoints. A poll that needs
an unavailable route reports that the venue is unsupported without sending a request.

Trades, candles, archives and the supported book ticker use the process-wide request gate.
Endpoint row and time-range limits, request weights, and host pacing come from the catalog.
Separate processes still share the venue's IP allowance.

The catalog assigns Binance futures `aggTrades` a weight of 20 against an IP budget of
2,400 per minute. The gate uses at most 1,800 weight per minute (75%), background work 1,680 of it
(70%), and spaces those trade
requests at least 670 ms apart. A 1,500-row futures kline page costs 10 from the same budget.
Spot `aggTrades` costs 4 per request, and the default pacing stays below 75% of the spot budget
of 6,000 per minute.

Hyperliquid spot and perpetual candles share a [1,200-weight IP limit per minute](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits).
The gate budgets 900 units per minute. Each `candleSnapshot` reserves, before the response arrives,
the base charge of 20 and one unit per 60 candles its span can hold: 29 for a full 500-row page.

A core that trades from the same address is noted with `ReplayGate::core_beside`. While it is there,
background requests to its exchange keep to 20% of the limit, spread evenly; a request somebody
waits for (`Priority::Now`) keeps the full share.

## Minimal headless example

This example injects one observed print. Call it with a directory dedicated to the recorder.

```rust
use std::path::PathBuf;

use moon_market_record::clock::now_unix_ms_i64;
use moon_market_record::recorder::{Caps, Config, Recorder, Symbol, TradeBatch};
use moon_market_record::settings::LiveWindow;
use moon_market_record::venue::{Brand, MarketKind, Venue};
use moon_tape_model::coverage::Coverage;
use moon_tape_model::prices::PriceSpan;
use moon_tape_model::tape::{Side, Tick};
use moon_tape_model::ticks::deltas::Bar;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(std::env::args_os().nth(1).ok_or("pass a recorder directory")?);
    let at = now_unix_ms_i64();
    let mut recorder = Recorder::start(Config {
        db_dir: root.join("db"),
        archive_root: root.join("archive"),
        symbols: vec![Symbol {
            name: "ALPHA".into(),
            exchange_key: "EX-XX".into(),
            market: "XALPHAUSD".into(),
            venue: Venue { brand: Brand::Binance, kind: MarketKind::Spot },
            bar_minutes: 1,
        }],
        window: LiveWindow::new(60, 0, 0, 7, || {}),
        caps: Caps::default(),
    })?;
    recorder.ingest_ticks("ALPHA", TradeBatch {
        covered: Coverage::one((at, at)),
        ticks: vec![Tick {
            time_ms: at as f64,
            price: 42.0,
            qty: 0.5,
            side: Side::Buy,
        }],
    })?;
    let window = (at - 60_000, at);
    let spans = recorder.ticks("ALPHA", window)?;
    let prints: Vec<Tick> = spans.into_iter().flat_map(|span| span.ticks).collect();
    let quotes: Vec<PriceSpan> = recorder.quotes("ALPHA", window)?;
    let bars: Vec<Bar> = recorder.bars("ALPHA", window)?;
    println!("prints={} quote spans={} bars={}", prints.len(), quotes.len(), bars.len());
    recorder.shutdown()?;
    Ok(())
}
```

## Measured disk cost

[`disk_cost.rs`](examples/disk_cost.rs) assumes 10 trade prints per second for an illustrative
liquid spot workload and one candle per minute. The quote cadence follows the roughly
two-second core list interval described in [`price/ring.rs`](src/price/ring.rs). One UTC day
produces 864,000 prints, 43,200 quotes and 1,440 sealed candles. The reference run used Ubuntu
x86-64 in WSL and the crate's bundled SQLite.

| Database | Bytes per symbol-day |
| --- | ---: |
| `trades.sqlite` | 823,296 |
| `market_prices.sqlite` | 5,066,752 |
| `klines.sqlite` | 69,632 |
| **Total** | **5,959,680** |

A 300-second live recording of Binance Spot BTCUSDT through the facade on Linux used
**118,784 bytes** after shutdown, about **23.8 KB/min**. It captured 3,623 trade prints,
30 quotes at a 10-second polling interval, and four sealed one-minute bars. Repeated runs
captured about 3,600–4,500 prints per five minutes.

For capacity planning on a liquid pair, start with the live rate of roughly **34 MB per
symbol-day** and adjust for your expected trade and quote rates. This is an upper-bound
extrapolation for the measured workload because it counts SQLite's fixed allocation every
five minutes. Page and WAL overhead can dominate small stores. The synthetic workload uses
repeating prices and sizes that compress more readily than live trades.

Run `cargo run -p moon-market-record --example disk_cost` from the workspace. The example uses
a fresh temporary directory, verifies all records through the facade, shuts down, checkpoints
the WALs, and prints file lengths in bytes. Rates, sample variability, batching, and SQLite page
overhead affect disk use.

## Storage proofs

The fixture does not need network access. Enable the test helpers to run the pre-extraction
golden comparison and the legacy upgrade scenarios through this crate.

```sh
cargo test -p moon-market-record --features test-support --test store_golden --test store_upgrade
```
