# From a worker to a reported result

[Decision map](../DECISIONS.md) · [Live exit](exits.md) → **Report replica** → [Analytics](#money) · [Trade picture](#picture) · [Replay](research.md)

[IDs](#identity) · [Recovery](#recovery) · [Deletion](#why-deleted-history-can-return) · [Period](#time) · [Version](#same-last-record-three-results) · [Returns](#money) · [Drawdown](#five-closes-and-three-drawdowns) · [Fills](#what-filled) · [Shared history](#how-opening-one-trade-changes-another-replay)

A strategy opened a position yesterday. The trader changed its stop and disconnected. Today the position closed. Today's realised profit changed, yesterday's entry count stayed put and an older strategy version acquired a loss. None of those numbers identifies the stop that actually governed the exit.

## Identity

An exit placed on the market can already give the report an entry with no close date. Cancelling that exit can remove the provisional row. Completion can update it or create a closed row directly. A disappearing row, a replacement take and a closed position therefore need separate evidence. Check the [worker and remaining quantity](exits.md#phase) before interpreting a change in the report.

Follow entry placement, entry completion, exit placement and final close even for a short. `BoughtQ` describes the entry and `Quantity` the exit. A [joined exit](exits.md#joining-exits) can sell more than one worker bought. Each leg has its own average. Neither average gives the order of fills.

| Question | Key and lifetime | Distinguishing case |
|---|---|---|
| Which order moved? | Exchange order ID and [worker UID](exits.md#phase) have different lifetimes | A replacement leg can restart its cumulative fill while the worker survives. A new core process can reuse a worker number. |
| Which row changed? | [Replica](../../crates/moon-core/src/db/rep.rs) uses core UID and `newrecid`, with a history epoch for synchronisation | Give A and B record 90 and reset only A's history. Neither account name, internal database row number nor displayed row index addresses both correctly. |
| Which lines can be fetched? | [Archive](../../crates/moon-ui-gpui/src/trade_window/traces.rs) needs core and ReportUID | A model can use the record number as a fallback key. Without ReportUID an archive request remains `NotAskable`. |
| Who gets the result? | [Attribution](../../crates/moon-core/src/db/report_read/inventory.rs) starts with core and strategy ID | Rename the strategy and keep an identically named one on another core. Only paths [recovering names](#funding-and-liquidations) should reconsider the match. |
| Who can use these prints? | [Recording route](market.md#provider) identifies venue including DEX, instrument and time | Two accounts can share the market path. Their orders, stops and fills remain separate. |

## Recovery

Suppose live traffic has delivered 105, the last contiguous page ended at 95 and 90 has no close date. Compare three independent ways yesterday's figures can change.

1. **Coverage.** [Startup](../../crates/moon-core/src/db/rep.rs) starts fresh without local rows. Otherwise a checkpoint takes precedence. Without it a frontier of 95 resumes at 96. Only with neither does the local maximum imply 106. Committing a page and its frontier together prevents a newer live row from concealing the missing middle.
2. **Membership.** Removing 92 leaves the maximum unchanged. `SyncComplete` can mark the core synchronised and retire its legacy rows while the checkpoint still awaits the alive map. The map transaction hides or restores rows on the covered portion and commits its checkpoint. Do not infer absence outside that portion.
3. **Contents.** Closing 90 leaves even membership unchanged. [Rechecking open rows](../../crates/moon-core/src/feed/live/report_sync.rs) at connection revisits earlier open IDs in batches of up to 100. Comparing the last ID or counting rows misses this result.

[The writer](../../crates/moon-core/src/db/report_writer.rs) batches up to 512 **messages**, each potentially a page. Failed attempts must keep the candidate state, frontier, pending acknowledgements and post-commit actions together. Compare retrying before commit with losing an acknowledgement after it. A queued page cannot authorise the next page. Check commit and write health before acknowledgement. [Publication](runtime.md#publication), valuation and a visible refresh can all follow at different times.

**A stalled report can matter to a live order.** A blocking send to a full 16,384-message queue can hold the feed while an entry cancellation waits. After the [15-second deadline](orders.md#dispatch) the entry can remain executable. A [nonblocking sender](https://github.com/Moonbot-Tech/MoonTerminal/pull/1863) must stop admission across all its copies at the first rejected message. Silently dropping it and acknowledging later pages would leave a hole. Accepted pages may still commit. Check both a transient busy database and a stopped writer. In the latter case old numbers can remain readable, but a [move](cores.md#updates-and-moves) cannot treat an unaccepted flush as proof of storage.

### Which store failed?

**Can skipping a read change the report even if no picture was sent?** On the reference tree [Telegram pictures](channels.md#pictures) with a known ReportUID call [`trade_lines`](../../crates/moon-tg/src/notify/charts.rs) before checking whether the tape has a drawable print. A corruption error encountered by [`read_many`](../../crates/moon-core/src/db/order_traces.rs) can reach [`read_fail`](../../crates/moon-core/src/db/read_fail/mod.rs) as a report failure. The [writer](../../crates/moon-core/src/db/report_writer.rs) can then stop even between commit and acknowledgement. A busy file does not take this path. No image in either case, different next page. [#1869](https://github.com/Moonbot-Tech/MoonTerminal/pull/1869) distinguishes which file failed. Recheck the side effect before moving the read behind a test for printable data.

A failed query can involve reports, strategies, order lines and valuation. [Recovery](../../crates/moon-core/src/db/report_recovery.rs) needs evidence about the file itself under exclusive access. A confirmed bad attachment with healthy reports should leave reports writable. An unresolved diagnosis can still prevent updates. Retrying in native currency makes sense for unavailable valuation. It cannot recover missing strategy membership or lines.

A fresh replica after confirmed damage can start with zero rows and grow on download. A read-only old table stays still under the same connection status. With [same-disk retirement of originals](https://github.com/Moonbot-Tech/MoonTerminal/pull/1869), compare interruption just after publishing the file list with interruption after moving the main database. In the first case the live file can be checked again. In the second, account for its WAL and shared memory before creating a replacement. A conflicting set needs preservation. Moving originals saves a second full copy, but the returning pages still need space. A rebuildable rate cache costs recalculation instead. Check its join key even with a recognised schema version. Two rates for one key can multiply a single profit.

Before replacing a station replica consider [retired core numbers](cores.md#station). With 8 and 9 configured and 10 surviving only in damaged history, the largest visible UID cannot safely assign the next one. Preserving the highest known number lets existing cores continue while assignment waits. Likewise, retaining access to [legacy history](../../crates/moon-core/src/db/mod.rs) can be the only way to read an offline archive. During live migration a close present in both sources can count twice until the legacy rows retire. Version statistics read only the replica.

### Why deleted history can return

[Hiding selected rows](../../crates/moon-ui-gpui/src/panels/report/actions.rs) goes to each owning core with record numbers and the epoch read at selection. One core can accept while another refuses. Submission, answer, local flag and visible disappearance are separate transitions. Hiding a row can leave it in [version statistics](#time).

[Local storage deletion](../../crates/moon-ui-gpui/src/settings/storage/core_data/delete.rs) captures UIDs and stores at confirmation. If one core starts synchronising, [rechecking eligibility](../../crates/moon-ui-gpui/src/settings/storage/core_data.rs) can remove it without adding a newly selected core. For a connected core with reports enabled, `ForgetCore` can request fresh history after deletion commits and earlier pages are acknowledged. An earlier request can be overtaken by a restart of catch-up. Rows still on the core can refill the disk. An offline configured core has no immediate download. An archived UID without a connection can lose even its offset history and sync metadata.

The Traces choice can remove **both** line archives and observed exit portions. A retained recent order path can come back from the core or station. Reading the same report page cannot replay missed private fills. Deleting rows also need not shrink a database file immediately. Compare reusable pages with space returned to the filesystem. Where daily compaction requires at least 10% free pages, a smaller purge can be fully committed without a rewrite.

## Which trades count

A [strategy or coin report](../../crates/moon-ui-gpui/src/panels/report/state.rs) starts with its own all-time scope. [The host](../../crates/moon-ui-gpui/src/panels/report/mod.rs) forces closed trades and a close-date axis. Opening it from the table must preserve the ordinary report's period and open-position choices. An open position from yesterday can qualify for Yesterday by entry, but has no close in that past day.

A [mixed read](../../crates/moon-core/src/db/report_read/passes.rs) reserves places for open positions first. With ten open and 600 closed, the [500-row table](../../crates/moon-ui-gpui/src/panels/report/query.rs) fits only 490 closed rows. Totals can cover all 600. If more positions qualify than fit, distinguish selecting the latest entries on a common clock from sorting the selected block by a displayed column. Open rows have no close time to sort. A positive floating profit cannot stand in for the [numeric close date](../../crates/moon-core/src/db/report_read/scope.rs).

[Export](../../crates/moon-ui-gpui/src/panels/report/export.rs) rereads up to 200,000 rows. Summing its entire column can include positions. To preserve a requested export across a file picker, capture filters, columns, order and zone at the click. A later matching close can still enter when the file is chosen. A workspace change can invalidate the request even if Auto changed the core. A log dialog already bound to a trade can finish its own read across that change, with display time following the header. Compare this with a [tuner snapshot](research.md#sample) captured before leaving the page.

[Totals](../../crates/moon-core/src/db/report_read/totals.rs), the strategy picker and the page have different costs. An empty all-core filter and explicitly listing every core can yield identical money. Only the former may also need distinct contributors per period. Union the contributing core IDs across physical sources. Two sources mentioning A do not make two cores. Removing an unused count must preserve the eligible-entry predicate used by sums. In the [picker](../../crates/moon-core/src/db/report_read/inventory.rs), a direct ID query and a recovered-name arm need the same parameters in the same order. Check periods shorter and longer than a day with and without recovery.

The [report changes](https://github.com/Moonbot-Tech/MoonTerminal/pull/1869) also distinguish a changed question from an update to the same one. When a panel returns, compare a quiet midnight with a new close in the same period. The former can change the query without changing a row. The latter can allow an already running result to display while a refresh follows. A busy background read can leave marked previous figures for the same question. Carrying those figures across a changed period would answer the wrong question. The monitor's current table can roll over while its day view still belongs to the chosen month.

## Time

[The report axis](../../crates/moon-report-model/src/report_axis.rs) maps the source clock using the historical offset segment for that instant. Without an offset a value can pass through unchanged. Use the close's segment for a daily result and [valuation minute](../../crates/moon-core/src/db/valuation/worker/keys.rs), the entry's segment for version assignment. Applying today's offset to both can move one side across midnight. The [display zone](../../crates/moon-ui-gpui/src/analytics/construct.rs) then defines civil days. A calendar shortcut such as Today should follow that zone. A manual interval already selected by instant should keep both endpoints. Warsaw's 02:30 on 25 October 2026 occurs twice. Select the second, edit the other endpoint and check which instant survived.

The [hour grid](../../crates/moon-ui-gpui/src/analytics/calendar/mod.rs) gives the repeated hour one cell starting at its first occurrence. A skipped hour can have no start at all. If just the start is missing, a database bucket can begin at the first valid minute instead. [Hourly averages](../../crates/moon-ui-gpui/src/analytics/calendar/day.rs) count active cells matched at the exact hour boundary. Daily money covers everything between consecutive day boundaries. An empty hour in the grid cannot settle the day's total.

An entry yesterday at 23:58 closes today at 00:03. [OpenDate and CloseDate](../../crates/moon-ui-gpui/src/panels/report/controls.rs) affect both rows and totals. The closed trade can contribute to yesterday by entry or today by close. Neither changes the version that placed the entry. A Mini App query through the last civil day can include a close slightly ahead of the local clock. Preserve the actual read time when reusing a cached response.

### Same last record, three results

Let version B start at 200. Record 100 entered at 190 under A. Record 105 entered at 220 and closed at 225 for +7. Recompute each answer after the indicated change.

| Replica state | A by entry | B by entry | Visible closes from 200 to 300 |
|---|---|---|---|
| 100 open | One entry, one open, zero realised | +7 | +7 |
| 100 closes at 230 for −15 | One entry, none open, −15 | +7 | −8 |
| 100 hidden | −15 | +7 | +7 |

[Version statistics](../../crates/moon-core/src/strat_db/stats.rs) use entry from the version start inclusive to the next start exclusive. They count open rows and include hidden closes. Hiding 100 also removes it from [the tuner's fresh query](../../crates/moon-core/src/db/analytics/query/mod.rs), but the [tape owner query](../../crates/moon-core/src/db/tape_owners.rs) still sees it. With an eligible strategy, [exit reason](research.md#who-decided-to-sell) and known market, that hidden trade can continue to protect the interval against cleanup.

A refresh key needs to see report changes as well as [version history](strategies.md#history). The maximum record remains 105 throughout. With unreliable report or offset data the version list can still be meaningful without figures. Counts can span currencies even when profit cannot.

On a shared clock enter at 12:00:00.200 and change to B at 12:00:00.800. Comparing second-resolution BuyDate with truncated boundaries can assign that entry to B. The [trade window](../../crates/moon-ui-gpui/src/trade_window/strategy.rs) and [replay](research.md#evidence) can read A at millisecond precision. Move the entry to .800 and both answers become B. Neither lookup reconstructs later manual intervention.

## Money

Start with [settlement and denomination](../../crates/moon-core/src/db/quote.rs). A column called `profitbtc` alone cannot identify the currency. [Analytics](../../crates/moon-core/src/db/analytics/mod.rs) distinguishes empty, native, convertible, split and percentage views. In historical mode the [worker](../../crates/moon-core/src/db/valuation/worker/trades.rs) first needs a closed UTC minute. The [resolver](../../crates/moon-report-model/src/valuation/resolver.rs) uses that minute's close or the first usable later closed minute's open. With an intermediate currency both legs need the same minute. A native result can exist before its USDT equivalent. Compare a new close with an old close whose rate just arrived. Current-rate mode can change the answer again. A missing conversion cannot stand for zero.

### One trade, four amounts

Buy ten at 100, sell at 101. Leverage is ten, recorded spend 100 and net profit 9 USDT. Assume one USDT per dollar.

| Consumer | Calculation | Result |
|---|---|---|
| [Return on spend](../../crates/moon-core/src/db/report_read/select.rs) | 9 / 100 | 9% |
| [Report turnover](../../crates/moon-core/src/db/report_read/sums.rs) | 10 × (100 + 101) | 2,010 |
| [Telegram volume rule](../../crates/moon-core/src/telegram/notify/trades.rs) | Entry alone, 10 × 100 | 1,000 fails a 1,500 minimum |
| Monetary calendar and ProfitAbs with recognised margin | 100 × 10 and 9 / 1,000 | 1,000 and 0.9% |

Some sources record margin and others notional. The [probe](../../crates/moon-core/src/db/analytics/basis.rs) compares spend times leverage with bought quantity times entry price on eligible leveraged closes beyond the visible day. An error **below** 2% must win a [strict majority](../../crates/moon-report-model/src/basis.rs). A tie on a single source leaves 100 and 9% in the last row. The classification can be cached for 15 minutes. Changing history elsewhere can thus alter a number here without changing price or leverage.

Earn 10 on 100 and lose 18 on 900. Money totals −8. The [return on average entry](../../crates/moon-report-model/src/quote.rs) used in a per-core report and corresponding chat field is −8 / 500 = −1.6%. A combined desktop view can omit that field. The [percentage series](../../crates/moon-core/src/db/analytics/query/mod.rs) for time selection sums +10% and −2% to **+8 percentage points**. Decide whether the [schedule](research.md#sample) is comparing actual money or equal-size results before trusting the sign.

### Funding and liquidations

A Bybit funding record can identify its market. A Binance Futures balance event can supply only the amount. Matching by the nearest absolute expected payment from size, ask and rate can choose the first of equal candidates. The balance movement can be more certain than its attribution to one coin.

One +2 close and −0.5 funding yield +1.5. The [original Profit Monitor](../../crates/moon-core/src/db/analytics/profit_monitor.rs) counts both monetary rows and one winner. A [trade counter](https://github.com/Moonbot-Tech/MoonTerminal/pull/1869) excludes funding and reports one winner out of one. A funding-only day still has money and **zero trades**. Check Profit Monitor, chat and phone separately, including their last-close and highlighting rules. Filter funding before limiting a trade list or a full page of payments can displace the last trade.

For [highlighting](../../crates/moon-ui-gpui/src/analytics/profit_monitor/context.rs) combine currencies of one core by summing counts and taking the latest close. The first snapshot sets the baseline. A growing count can trigger highlighting with an unchanged whole-second close. Compare a new core with only funding before and after requiring a trade. A [group caption](../../crates/moon-ui-gpui/src/analytics/profit_monitor/sections.rs) needs configured quiet members as well as displayed traders since removed from configuration. Sorting the rows cannot define that target list. The [fleet button](cores.md#what-did-start-start) has its own scope. If only running A is visible while enabled B is stopped and hidden, the header can offer Start and send it to B alone.

The [monetary calendar](../../crates/moon-core/src/db/analytics/calendar/mod.rs) applies funding separately, once per core, coin, minute, rounded amount and rounded quantity. Add an identical −0.5 in that minute. It can keep +1.5 while a sum over all rows becomes +1. A percentage view need not include this monetary adjustment.

For a liquidation with zero strategy ID and `LIQUIDATION` in ChannelName, [report filters](../../crates/moon-core/src/db/report_read/strategy_mask.rs) and analytics can recover a live strategy on that core by SignalType, falling back to the comment if empty. They try the full name and then the part before parentheses. Renaming can remove a loss from a filtered result without touching the row. Version statistics use the stored ID. [Exit replay](research.md#evidence) excludes the liquidation even with a known ID.

### Five closes and three drawdowns

At 11:00 earn 1. In the next hour earn 10, lose 6, then in the same second earn 7 on core 1 and lose 6 on core 2. Use equal clocks. Every view ends at +6.

* Hourly endpoints show growth from 1 to 6.
* [Summary order](../../crates/moon-core/src/db/analytics/summary_stream.rs) breaks the tie by core first. The path 1 → 11 → 5 → 12 → 6 has maximum drawdown 6.
* The [coin comparison](../../crates/moon-core/src/db/tuner/mod.rs) can put the smaller result first in that second. The path 1 → 11 → 5 → −1 → 6 has drawdown 12.

Move the final loss one second later and both calculations give 6. Neither resolves millisecond execution order or drawdown inside an open position. Preserve selected chart lines through an empty month and check the right edge of a single hourly point. Hovering a bucket cannot recover the sequence inside it.

A previous period needs the [same unit and usable coverage](../../crates/moon-core/src/db/analytics/calendar/mod.rs). Native BTC last week and native ETH this week require a common valuation for a money comparison, while percentages need no exchange rate. If only the earlier query fails, the current summary can still stand on its own. Check missing rates and unknown orders separately. All time has no preceding interval. Its calendar can start on the first matching day, while a fixed interval must retain empty days. Even a percentage view needs a valid amount to show average order size.

## Picture

A live close can start recording market data before a report page is reread. Recovering the page later can supply the address of a saved chart. It cannot repeat a private order observation. Follow three independent records.

### Where was the order?

[Trace requests](../../crates/moon-ui-gpui/src/trade_window/traces.rs) address the selected trade and optionally neighbours. A straight line drawn from the row can show an average without revealing where an entry rested before a spike. [Replay](research.md#evidence) needs the first **own** line of each role, separate from joined lines. A local archive may already be usable offline. A successful empty [core answer](../../crates/moon-core/src/db/order_traces.rs) is remembered for seven days. A transport failure gives no such evidence.

[Track a pending request by row and asking feed](https://github.com/Moonbot-Tech/MoonTerminal/pull/1873). Keep explicit replies independent of detect, alert, log and background report subscriptions. Eviction, queue refusal or replacing the receiver should release that row for retry. Another request on the same core cannot resolve it. Replacing a receiver alone does not identify a new process. If initial and neighbour requests share one rebuild, keep a rebuild for an isolated retry too.

[Station backfill](../../crates/moon-core/src/db/order_traces/pull.rs) seeks recent closes lacking actual lines even after a recent empty core answer. [Mapping](../../crates/moon-ui-gpui/src/backend/station/pull.rs) may fetch from station core 19 and file under local 4. This can restore the path without restoring any exit portions.

### What filled?

The [observer](../../crates/moon-core/src/feed/exit_fills.rs) links core, worker UID and start time to a known row or a unique matching candidate. Two plausible workers prevent inference. Subtract the previous cumulative quantity and proceeds on that same leg. Restart the calculation for a replacement. The timestamp is the observer's. A missing end, gap or broken sequence can invalidate [stored portions](../../crates/moon-core/src/db/exit_fills.rs).

After a confirmed process change the old worker may still deliver a final removal. It must not compete with the new worker indefinitely. Compare a ReportUID already bound to an empty series with one containing a sale or a recorded gap. Only the empty binding can safely move. The new cumulative value may already include the old sales. If orders overtake the restart notice in a separate queue, their numbers alone cannot recover the split. The average can be all that survives.

[Completing the picture](../../crates/moon-chart/src/trade_marks/fills.rs) for ten at an average of 101 with four observed at 98 implies six at (10 × 101 − 4 × 98) / 6 = 103. Even a complete quantity can need its last piece reconciled to the average. Costs are apportioned by quantity and the last piece balances rounded profit. A [known minute range](../../crates/moon-ui-gpui/src/chartdx/trade_history_sync.rs) contradicting a piece by more than a tick can suppress the split. A missing minute cannot disprove it. No part of this arithmetic establishes six individual fills at 103.

### How opening one trade changes another replay

[Coverage classification](../../crates/moon-core/src/market/trade_replay/saved_chart.rs) checks the position itself, or the required edges for a long holding. Missing only the post-close margin is insufficient. With ticks enabled, a [standalone trade window](../../crates/moon-ui-gpui/src/trade_window/saved_chart.rs) can request a file by ReportUID from the **trade's core** with a valid replay address and supported non-Compact build. The core needs a closed, visible record with a surviving file. An embedded tuner preview does not initiate the same request.

Usable prints sorted by time can [enter shared history](../../crates/moon-core/src/market/trade_replay/worker/ingress.rs) from first to last, benefiting another core on the same venue, DEX and instrument. Last and Mark are separate series returned to the window. The [agent's chart read](../../crates/moon-ai/src/mcp/chart.rs) can show file data without this write. Under the [history changes](https://github.com/Moonbot-Tech/MoonTerminal/pull/1870), a general disk reserve shortfall alone no longer discards those price lines. Station age limits and explicit deletion still apply. Removing Last or Mark cannot be repaired by reloading a report page.

Separating the saved choice from a temporary candle view while ticks arrive leaves the saved preference intact even when a neighbouring setting changes. With equal entry and exit times, let the chart frame a point at its minimum scale. Preserve an earlier placement time if the bid was already waiting. A strategy rename can refresh the label without changing any fill. Check a 0.0004 BTC result at quote precision before calling it zero.

Suppose prices go from 100 to 104 in ten seconds. A late print at 102, stamped five seconds into that interval, arrives before the [capture](../../crates/moon-core/src/market/trade_replay/worker/capture.rs) copies the ring. A simulated take at 102 can now touch at five. If only the endpoints were filed first, [adding coverage](../../crates/moon-market-record/src/store/trade/add.rs) fills gaps between stored intervals. It can skip that entire interval even after 102 appears in a fresh ring. Station backfill can skip it too. A [competing download](runtime.md#when-a-deal-window-competes-with-a-download) can affect when these readings become available. The next simulated touch may be 104. Compare interior points, then check whether an [already scored row](research.md#coverage) was reused.

### How far did recording get?

* With [a five-second allowance for unsettled ticks](https://github.com/Moonbot-Tech/MoonTerminal/pull/1870), a venue read at 12:01 for a noon close can reach 12:00:55. A ten-minute margin leaves 9:05 still recordable. A desktop reopening an incomplete answer can extend it. A phone with five-minute margins can stop once the position is covered. Do not file the future as empty or mistake pre-entry context for the position.
* Waiting for core archives can end before 30 seconds if all eligible sources reach the close and every requested archive answered. No eligible source, a dropped request, an accepted job awaiting data and a busy server still retrying give different evidence. When walking Gate Futures backwards, two different trade IDs can share the boundary millisecond. An interruption needs that millisecond again, or the entire dense second while paging inside it.
* The [station recorder](../../crates/moon-core/src/market/tape_recorder/mod.rs) can flush ten seconds behind source activity. A print stamped 12:00:05 arriving at 12:00:12 can still join when filed through 12:00:02. [At a frontier of 12:00:05](../../crates/moon-market-record/src/tape/plan.rs) it is late. Normally 30 seconds of progress or reaching the required end allows a batch. Compare known empty coverage with a store still unanswered. Other markets can proceed independently. If a station waits for the first reader of a listed market, use that arrival to revisit pending work. An extra tail shorter than the existing recording margin creates no additional interval beyond it. A live close and a listing for the same ID can contribute newer timing and a previously missing route respectively.
* [Venue request limits](../../crates/moon-market-record/src/fetch/gate.rs) cross job queues at a shared host. An older successful reply cannot clear a later refusal or active wait. Check the next request from another window and an already stored read separately. Closing a viewer need not stop recording for an open trade or a watched market.

Finally, a volume strip showing 620 bought and 380 sold can reflect measured trades or a [candle split](../../crates/moon-core/src/market/source/volume/series.rs) assigning 62% of 1,000 to buys when close is at least open and 38% otherwise. The [replay ruler](../../crates/moon-core/src/market/trade_replay/span_volume.rs) can give only approximate total turnover for that candle. With 900 measured in the first half-minute, adding half of the candle's 1,000 for the missing half yields an estimate of 1,400. Do not train a volume condition on the colours alone. For a message with no picture, continue to the [sender's own deadlines](channels.md#pictures).
