# Moon Tape Model

`moon-tape-model` replays trades from recorded market data, compares the replay
with reported executions, and searches for strategy settings. Callers supply plain
Rust data. The terminal reads reports, historical ticks, quotes, and candles and
passes them to the model.

## Use in another workspace

```toml
[dependencies]
moon-tape-model = { git = "https://github.com/Moonbot-Tech/MoonTerminal", package = "moon-tape-model" }
```

The crate is distributed through the repository. The default build provides the
replay and fitting APIs. Enable `test-support` to use the synthetic fixtures,
diagnostic helpers, and reference implementations used by the terminal's offline
tests and benchmarks.

## Public API by module

| Module | Inputs and outputs |
| --- | --- |
| `tape`, `prices`, `coverage`, `window` | `Tick` and `Side` describe prints. `PriceSample` and `PriceSpan` describe recorded quotes. `Coverage` tracks held intervals, and `replay_window_with` builds a `ReplayWindow` from timestamps and caller-supplied settings. |
| `ticks::params`, `schema`, `strategy_deps` | Supply strategy values and schema defaults through `StrategyValues`. `entry_params_for` and `exit_params` resolve replay parameters. Schema types describe the fields, and `FieldDeps` captures dependencies among them. |
| `ticks` | Pass a `Deal`, ascending ticks, and entry and exit parameters to `simulate` for an `Outcome`. Pass the same data and any archived order lines to `verify` for a `Verdict`. `ticks::search` fits entry and exit variants over prepared deals. |
| `ticks::batch_search` | The same search with its variants priced by an outside engine. Implement `BatchScorer` (deals and variants in, one `ReplayedDeal` per pair out), describe the fields with `schema_field`, and pass both to `suggest_batched` for a `BatchSuggested`: the search's own `Suggested`, `Checks` of what the answer rests on, and `BatchWork`. `batch_search_size` estimates the work beforehand. |
| `fields`, `threshold_search`, `range_pick`, `rounding` | Describe candidate fields and pass aligned close stamps, profits, and field columns to `suggest_from_sample`. Its `SearchResult` contains fitted ranges and their scores. The range and rounding modules provide bounds selection and rounding. |
| `coin_pick`, `coin_key` | Pass `CoinTrade` rows and settings to `coin_pick_from_rows` for a `CoinPick` covering the suggested lists and the holdout verdict. `coin_picks_from_rows` fits keyed groups, and `coin_key` provides matching keys and masks. |
| `metrics`, `build_name`, `observe` | Shared replay and fitting tallies, core build labels, and the tape-axis log target. |
