# Station market diagnostics

Start with `station_overview` and use the exact decimal core ID on which the client has Read permission. These tools reuse the core's retained market and account state. Listing, source time, delivery completeness and worker execution each require their own evidence.

## Ranking a core's markets

Use `market_catalogue` with `search` for name fragments or `quote` for an exact, case-insensitive quote currency. The native `market` string can differ from `classic_name` and is the identity to use on subsequent reads. Select columns such as `volume_24h` and `delta_1h`. Sort by a selected statistic, with `sort_dir=asc` for the lowest signed values. Inclusive `min` and `max` apply to the numeric sort value. Unknown values sort last and are excluded by a numeric bound. Recorded zero remains zero.

Follow `next_page` until absent. Changes to the query, core incarnation, catalogue membership or rank values can require restarting at offset zero. Non-ranking row values can change between pages. Volumes are in each row's quote currency. Core deltas are percentages. The retained catalogue and coverage counts cannot establish a full exchange universe or atomic statistics sample.

For a new sample, call `market_stats_refresh` with `core` only. Follow `next_poll` after the suggested delay while it is present. Polling does not refresh the core. `ready` means the SDK reports how many rows it applied. Then use the returned `readback` or read `market_catalogue` with the query you need. The selected catalogue and earlier samples remain readable if the request fails.

The feed keeps one stats request outstanding per SDK client and matches its completion by the SDK request UID. When the deadline passes or the connection drops first, the request answers `unknown` and the slot is free again. A call after the per-core cooldown, counted from the previous start, begins a new request. Until then every start answers `rate_limited` with `retry_after_ms`, also while the earlier request is still pending, and the caller that made that request gets its `next_poll` again. A late reply to a timed-out request can still update the retained figures, but it never settles the new request. [SDK market stats](https://github.com/Moonbot-Tech/MoonProto/blob/7c49d43a46bbae8d3044b79ab8ec2fe4bd3c6593/docs/markets.md#manual-volumes-and-deltas)

## Reading one market or worker

Use `market_read` for an exact native market, together with the connected core. `retained` labels leverage one as a possible SDK default, and cross margin can also be the SDK default. Limits, funding, tags, deltas and trade-tail values expose only what the retained snapshot supplies. Actual placement eligibility remains unknown. Core session profit and retained position-protection summaries do not report emulator PnL or confirm a stop.

`analytics.history` reports existing SDK futures history where available. Rolling value is price times SDK-adjusted quantity in the quote currency, from the SDK's local five-second buckets. Range is observed, with combined ranges using the maximum from available sources. A current five-minute candle is forming and has a stored first-trade time. The ordinary Station profile does not acquire rolling trades or depth for these reads. A missing history or book remains unavailable. For a retained book, use `market_book` with the exact native market and `kind=spot` or `kind=futures`. Use existing `market_candles` separately for closed candles.

First find the worker UID on `core_state` with `section=orders`. Use the same tool with `order_uid` to see its active worker details, native leg types and counters, MoonShot corridor, planned sell price and replacement flags where reported. A missing current UID is unavailable. The row carries `strategy_id` for a subsequent exact `strategy_read`. In a selected strategy read, `field_status` distinguishes saved values, schema-default candidates, nonapplicability and unknowns. This evidence does not establish worker-effective settings.

## Observing diagnostics

Start `market_chart_text` with `core` and exact `market`. Then use its `next_poll` with `core` and `request_id`. The filtered overlay is bounded and matched to the market while the request is open. The SDK cannot correlate delayed same-market text to this specific request. An empty matched overlay, unavailable text and a strategy-specific rejection are separate outcomes. No debug rows or structured rejection evaluation are promised. A restore acknowledgement means the regular coordinator's intent was queued.

A chart-text receipt returns its exact `market` on start and poll. During the per-core cooldown, a repeated start can return the existing `next_poll` for the same caller and market. A different market request returns `rate_limited` for that selection with `retry_after_ms`.

Read `market_detects` with the core and optional exact market. Follow `next_page` with the same market selection, and start without `after` when changing the selection. A ring gap reports lost retained coverage. An empty page does not establish the absence of detect events. Rows are native observed detects and do not establish worker execution, fills or immediate notifications.

Each `message` contains up to 1024 UTF-8 bytes of the redacted SDK detect text. `message_truncated` indicates that Station clipped the text at a UTF-8 character boundary. `message_original_bytes` counts redacted bytes before that local cap. The clipped suffix is unavailable from the ring. Upstream text completeness remains unknown.

Probe receipts are local, bounded and scoped to the same authorization, tool and core. If an observed reply no longer matches the current connection, it remains a historical observation. A connection change before receipt observation leaves its outcome unknown.

## Selected-market book observation

Use `market_book_observe` with `core`, exact `market`, and `kind`. Optional `depth` asks for up to 20 levels on each side. Optional `seconds` sets the lease to at most 30 seconds. The returned `next` waits for a new SDK apply observation, a scope change or a bounded wait timeout. Follow `cancel` to end the lease before its deadline. Same-market leases share one SDK subscription by exact market name, including when their book kind differs. The last owner releases the market. Grant revocation and connection boundaries also end the observation.

Use separate calls for an outstanding wait and concurrent core status or cancellation. The lease's `deadline_at_ms` remains fixed from creation, including on expired reads. `expires_in_ms` is the remaining monotonic duration and reaches zero at expiry.

`book_apply_observed` pairs a qualifying SDK apply event with a retained snapshot read. `observed_at_ms` is local feed observation time and `read_at_ms` is response time. `latest_drained_apply.is_full` describes the observed event. The retained snapshot may already show a later update. The local cursor counts matching applies even when one drain yields only its latest retained book. The response exposes how many applies were coalesced in that drain and how many local observations a continuation skipped. Wire continuity and exchange source time remain unknown. MoonProto owns in-session full-book recovery. A reconnect ends a lease scoped to the prior connection and the returned `retained_read` is a read of cache only. Select the market again explicitly to start a new observation.

`market_read.retained.trading_hints.market_status_trading` is an SDK market-row flag. The `engine_status_read` continuation goes to the core's global status. For entry, EMA, session and penalty diagnosis, the market chart-text response includes its request and receipt times, reported and returned filter-line counts, and truncation. Text covers only the observed native overlay. `strategy_kind_at_ingest` in `market_detects` pairs a native strategy ID with a retained strategy kind at ingestion. Unmatched identity is explicit. `chart_wall_attribution` is derived from the same kind and stays only for compatibility, until the next format change. Book data, a detect, and any trigger execution are independent observations. A book update alone does not confirm a detect or a trigger.
