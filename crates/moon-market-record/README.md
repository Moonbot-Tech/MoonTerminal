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
  units. For routes that report contract counts, consult
  [`venue_caps::tick_value`](src/fetch/venue_caps.rs) before valuing a print.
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

Daily downloads use `<archive_root>/tape_archive/` for bounded temporary storage. Confirmed
prints are filed in the trade store. Temporary archive files are cleaned up by the fetcher.

## Exchange limits

The route catalog is [`venue_caps.rs`](src/fetch/venue_caps.rs). Its two rules apply to
the recorder and the host.

> - **An UNVERIFIED endpoint is [`None`], not an optimistic guess.** A capability table is
>   precisely the place where "this probably works" must not be written down: a wrong arm spends
>   the user's request budget on a 404 loop and can get their address limited. Every route named
>   here was read off the vendor's own documentation.
> - **A venue with no route degrades HONESTLY.** The window says which venue it cannot reach and
>   offers no retry, because retrying cannot help. That is a supported outcome, not a failure —
>   see the host `TradeReplayEmpty::NoEndpoint`.

Trades, candles, archives and the supported book ticker use the process-wide request gate.
Endpoint row and time-range limits, request weights, and host pacing come from the catalog.
Separate processes still share the venue's IP allowance.

The catalog records the Binance trade weights in its paging policy.

> Binance's futures `aggTrades` weigh 20 against an IP budget of 2 400 per minute (both
> arms' `exchangeInfo`, read 2026-09-26). The planned pace stays at or under 75% of that
> budget, 1 800 weight per minute, which is one page every 670 ms: 90 pages in a minute
> spend exactly 1 800, and 667 ms would not. Kline pages on the same host are not free —
> a 1 500-row page weighs 10 — and [`super::gate::ReplayGate::pace_weighted`] counts both
> against that 1 800, so the floor alone is not the whole budget. Spot aggTrades weigh 4
> (spot rest-api.md, 2026-09-26) and the default floor already sits under 75% of spot's
> 6 000. Every other route's documented limit is met by the gate's default floor.

[`super::gate::ReplayGate::pace_weighted`]: src/fetch/gate.rs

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
