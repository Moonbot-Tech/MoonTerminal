# From a worker to a reported result

[Decision map](../DECISIONS.md) · [Live exit](exits.md) → **Report replica** → [Analytics](#money) · [Trade picture](#picture) · [Replay](research.md)

A trade opened yesterday and closed while the terminal was offline. Today's profit changed, yesterday's list of entries still has the same number of rows, and an older strategy version acquired a loss. All three observations can describe this one trade.

## Identity

| Follow | Key and lifetime | What to compare |
|---|---|---|
| Live action and [line](exits.md#phase) | Worker UID within its core and session context | Was this the entry or its exit? Was the end explicit or inferred? Can a restarted process supply another worker with that number? |
| [Replicated row](../../crates/moon-core/src/db/rep.rs) | Core UID and record number (`newrecid`), with the history epoch for synchronisation | Compare two cores with record 90 and a history reset on only one of them. Account name and visible row index cannot disambiguate these records. |
| [Archived line request](../../crates/moon-ui-gpui/src/trade_window/traces.rs) | Core and ReportUID from the record | The worker UID and local record number cannot substitute for the archive address. An absent ReportUID yields `NotAskable`. |
| [Attribution](../../crates/moon-core/src/db/report_read/inventory.rs) | Core plus strategy ID, with source-specific recovery for some missing IDs | A renamed strategy, a restored ID and a same-name strategy on another core give different joins. Look at the source columns and attached strategy data. |
| [Market history](market.md#provider) | Venue, instrument and time range from the resolved recording route | Several accounts can use the same prints. They still have different fills, stops and profits. |

## Recovery

Suppose live traffic has already delivered 105, the last contiguous page ended at 95, and row 90 has no close date.

* [`startup_start`](../../crates/moon-core/src/db/rep.rs) starts fresh with no local rows. Otherwise a checkpoint takes precedence. Without one, a stored frontier of 95 resumes at 96. Starting at 106 would miss the intervening records. Only in the absence of both stronger signals does the local maximum serve as the fallback.
* Removing 92 leaves that maximum unchanged. `apply_alive_map_scan` can reconcile membership in a covered region. The `SyncComplete` message can mark the core synchronised before the checkpoint exists. The alive-map transaction commits that checkpoint alongside the hidden and restored rows. A later close of 90 leaves even the membership unchanged. `apply_recheck_open_rows` revisits previously open records in pages of up to 100.
* [The writer](../../crates/moon-core/src/db/report_writer.rs) groups **messages**, each potentially a page of rows. On a failed attempt the candidate state, frontier, acknowledgements and post-commit actions must stay together. A message entering a queue does not advance durable coverage. Compare a retry before commit with a lost acknowledgement after commit.
* [Publication](runtime.md#publication) and the next view refresh can occur at different times. A readable old table can coexist with interrupted writes. Trace the first missing page and write health before changing the refresh timer. Check the physical source of a read error, including attached strategy and valuation databases.

### Why deleted history can return

[Storage](../../crates/moon-ui-gpui/src/settings/storage/core_data/delete.rs) captures the confirmed UIDs and store choices. A core can start synchronising while the dialog is open. [Rebuilding the rows](../../crates/moon-ui-gpui/src/settings/storage/core_data.rs) must remove it from the eligible set without bringing in a newly selected core. The same confirmation can include a connected core, an offline connection and an archive.

For a connected core with a live report handle, [`ForgetCore`](../../crates/moon-core/src/db/report_writer.rs) can reset the local replica and request a fresh download **after** commit and page acknowledgements. Earlier requests can be overtaken by a catch-up restart. An offline configured core has no immediate download. [For an archive](../../crates/moon-core/src/db/rep.rs) the writer can also remove the historical clock offsets and sync metadata. Deleting local traces or warnings has its own result. An empty report now says little about either of those stores or what will arrive on reconnect.

## Which trades count

A [strategy or coin report](../../crates/moon-ui-gpui/src/panels/report/state.rs) starts with its own all-time scope. [The host](../../crates/moon-ui-gpui/src/panels/report/mod.rs) forces closed trades and a close-date axis. Opening it from the table must leave the trader's ordinary period and open-position choices intact. Two reports showing the same coin can consequently disagree about today's open position even with identical data.

A [mixed report read](../../crates/moon-core/src/db/report_read/passes.rs) gives space to open positions first. With room for 500, ten open and 600 closed, at most 490 closed rows fit. Totals can still cover all 600 closed rows. Check whether the period admits open rows at all. A closed trade requires a [positive numeric close date](../../crates/moon-core/src/db/report_read/scope.rs). An open position showing positive P&L has no realised result yet.

[Totals](../../crates/moon-core/src/db/report_read/totals.rs), the [strategy picker](../../crates/moon-core/src/db/report_read/inventory.rs) and the visible page therefore have different costs. A count of contributing cores is distinct from the number of deals. Two sources mentioning one core must not turn it into two contributors. In the picker, resolving an unknown strategy ID can split the query into a direct and a recovered arm. Both need the identical filters in the same parameter order. Test a short and a long period, both with and without recovery.

## Time

Keep four coordinates separate.

1. The [report axis](../../crates/moon-report-model/src/report_axis.rs) relates a source clock to UTC. Use the applicable historical segment, including for a row seen after reconnect. Arrival time answers a different question.
2. The [display zone](../../crates/moon-ui-gpui/src/analytics/construct.rs) groups instants into local days. Local 02:30 can occur twice. A calendar day can have a missing hour. Compare changing the label format with choosing a new date range. A manual interval already chosen by instant should keep its endpoints.
3. [Strategy-version statistics](../../crates/moon-core/src/strat_db/stats.rs) assign a trade by entry. The counters include open rows while realised profit uses closed ones. Check units at the boundary between millisecond version history and second-resolution BuyDate. On one clock, enter under A at 12:00:00.100 and change to B at 12:00:00.900. The statistics truncate B's start to 12:00:00 and can count that trade under B. With the millisecond entry timestamp the [trade window](../../crates/moon-ui-gpui/src/trade_window/strategy.rs) and [replay](research.md#evidence) can still read A.
4. A trade opens yesterday at 23:58 and closes today at 00:03. The close realises the profit. Which day gets it? In Report, the [date choice](../../crates/moon-ui-gpui/src/panels/report/controls.rs) reaches both [rows and totals](../../crates/moon-ui-gpui/src/panels/report/query.rs). [`OpenDate`](../../crates/moon-core/src/db/report_read/scope.rs) puts this closed trade into yesterday's [total](../../crates/moon-core/src/db/report_read/totals.rs), `CloseDate` into today's. Neither changes the strategy version that produced the entry.

## Money

Start with the native units. Names inherited from older database columns such as `profitbtc` alone do not establish the currency. Check [settlement and denomination](../../crates/moon-core/src/db/quote.rs), the quote evidence on the row, and whether the result is an amount or a percentage. A BTC profit and a USDT profit can both be positive without having an additive native total.

[Scope selection](../../crates/moon-core/src/db/analytics/mod.rs) distinguishes empty, one currency, convertible, split and percentage views. In historical mode a [valuation minute](../../crates/moon-core/src/db/valuation/worker/keys.rs) must have closed before the [worker](../../crates/moon-core/src/db/valuation/worker/trades.rs) can publish its historical value. A source amount can therefore be known before a USDT total exists. Current-rate mode answers a different question. A missing conversion cannot be replaced by zero. Compare a new trade with an old trade whose rate became available just now.

A previous period must be comparable in the **same unit**. Follow `previous_stats` and [`comparison_projection`](../../crates/moon-core/src/db/analytics/calendar/mod.rs), including missing coverage and unknown orders. Check the calendar's funding pass separately from trade count. In a monetary view an adjustment can move profit on a day with no new trade. An average order size still needs a valid amount even when the profit column displays percentages.

A total can survive a reorder that changes drawdown. [`tie_cmp`](../../crates/moon-core/src/db/analytics/summary_stream.rs) distinguishes trades closing in the same second. Compare an intervening loss and recovery with the reverse order, then aggregate both into a single daily bucket. The graph of bucket ends cannot recover every intraday trough.

## Picture

The trade window combines three independent records.

* **Order path.** [`request_traces`](../../crates/moon-ui-gpui/src/trade_window/traces.rs) asks for the selected trade and can separately ask for neighbours. No address, a pending answer, an explicit empty answer and a failed request call for different actions. A saved local trace may already exist when the core is offline.
* **Own fills.** [Observed exit changes](../../crates/moon-core/src/feed/exit_fills.rs) are linked to the [stored sequence](../../crates/moon-core/src/db/exit_fills.rs). Check for replacement of a leg, a gap and process changes before differencing accumulated quantities. [`complete_fills`](../../crates/moon-chart/src/trade_marks/fills.rs) can balance a partial record against the final average. Ten sold at an average of 101 with four observed at 98 implies six at an average of 103. Neither timing nor individual prices of those six can be recovered from that arithmetic. Allocating the reported profit across pieces is another calculation.
* **Market path.** [Saved-chart classification](../../crates/moon-core/src/market/trade_replay/saved_chart.rs) asks whether the required part of the position has tick coverage. Missing only a trailing display margin is different. The [standalone window](../../crates/moon-ui-gpui/src/trade_window/saved_chart.rs) can request a saved chart when tick loading, ReportUID, replay address and core capabilities permit it. An embedded preview and a Compact core do not give that same route. Prices, lines and market trades can arrive separately.

Opening the window can add market material useful to [another replay](research.md#coverage). It cannot recreate missed observations of private fills. For a message with no picture, continue to the [sender's own deadlines](channels.md#pictures).
