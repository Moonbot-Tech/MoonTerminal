# Moon Report Model

`moon-report-model` is the trade report model: plain data in, typed values out.
It decodes report cells, interprets stored money and time, and computes results for
Analytics, chart history and Automation. The crate has no application, SQLite,
network or UI dependencies.

Callers provide plain report rows or typed trade facts, core clock offsets and a
time zone, and a spot rate source when valuation needs one. The terminal reads
its replica and supplies those inputs.

## Use in another workspace

```toml
[dependencies]
moon-report-model = { git = "https://github.com/Moonbot-Tech/MoonTerminal", package = "moon-report-model" }
```

## Public API by module

| Module | Inputs and outputs |
| --- | --- |
| `analytics` | Analytics queries, calendar and summary payloads, and grouped row folds. |
| `basis` | Per-row spend-basis votes and the leverage adjustment for reported notional. |
| `filter` | Validate trade criteria and prepare post-read matching over closed trades. |
| `quote` | Quote currencies, amount and denomination rules, and valuation coverage. |
| `report` | Report filters and projections. Pass plain `report::row::RawRow` cells in the order and types documented by the chart and Automation decoders. |
| `report_axis` | Pass core clock offsets and a time zone to interpret report timestamps. |
| `rounding` | Round report figures at the presentation boundary. |
| `stats` | Fold close-ordered trades into metrics, including ordered group statistics. |
| `strategy_query` | Parse strategy-name queries (`,` is OR, a space is AND, `!word` excludes, `?` and `*` are wildcards) and match names using Unicode case folding. |
| `trade` | Supply `TradeFacts` or implement `ClosedTrade` for the caller's row type. |
| `trade_meta` | Extract report metadata, including detect text from a stored comment. |
| `valuation` | Supply a `SpotRateSource` to resolve rates and value settled report amounts. |
