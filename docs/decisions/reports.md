# From a worker to a reported result

[Decision map](../DECISIONS.md) · [Live exit](exits.md) → **Report replica** → [Analytics](#money) · [Trade picture](#picture) · [Replay](research.md)

A position opened yesterday. You changed its stop, lost the connection and came back after it closed. Today's profit and an older strategy version can both acquire the loss. Neither records the path of the stop. Check [where the order rested](#where-was-the-order) separately from [how much sold](#what-filled) and [which prices the recording contains](market.md#what-price-did-the-stop-see).

| What the trader needs | Follow these decisions |
|---|---|
| Recover a missing trade | [Which ID](#identity) → [what the replica checked](#recovery) → [deletion and resync](#why-deleted-history-can-return) · [damaged or busy store](#which-store-failed) |
| Reproduce a selection in a file or on Main | [Period and positions](#which-trades-count) → [current checks](#which-strategies-count-today) → [which filter travels](#from-a-report-row-to-main) |
| Explain a changing total | [Clock](#time) · [same last record](#same-last-record-three-results) · [settlement](#when-another-trade-changes-a-liquidation) · [exchange rate](#money) |
| Reconcile volume, profit and risk | [Size and leverage](#one-trade-four-amounts) · [funding](#funding-and-liquidations) · [drawdown inside a bucket](#five-closes-and-three-drawdowns) |
| Recreate the exit | [Order path](#where-was-the-order) → [observed portions](#what-filled) → [available prints](#how-far-did-recording-get) → [effect on another simulation](#how-opening-one-trade-changes-another-replay) |

## Identity

An exit placed on the market can already give the report an entry with no close date. Cancelling that exit can remove the provisional row. Completion can update it or create a closed row directly. A disappearing row, a replacement take and a closed position therefore need separate evidence. Check the [worker and remaining quantity](exits.md#phase) before interpreting a change in the report.

Follow entry placement, entry completion, exit placement and final close even for a short. `BoughtQ` describes the entry and `Quantity` the exit. A [joined exit](exits.md#joining-exits) can sell more than one worker bought. Each leg has its own average. Neither average gives the order of fills. A [phone chart](channels.md#when-the-order-disappears) can even select a nearby trade by the time a cancelled bid ended.

| Question | Key and lifetime | Distinguishing case |
|---|---|---|
| Which order moved? | Exchange order ID and [worker UID](exits.md#phase) have different lifetimes | A replacement leg can restart its cumulative fill while the worker survives. A new core process can reuse a worker number. |
| Which row changed? | Replica uses core UID and `newrecid`, with a history epoch for synchronisation | Give A and B record 90 and reset only A's history. Neither account name, internal database row number nor displayed row index addresses both correctly. |
| Which lines can be fetched? | Archive needs core and ReportUID | A model can use the record number as a fallback key. Without ReportUID an archive request remains `NotAskable`. |
| Who gets the result? | Attribution starts with core and strategy ID | Rename the strategy and keep an identically named one on another core. Only paths [recovering names](#funding-and-liquidations) should reconsider the match. |
| Who can use these prints? | [Recording route](market.md#provider) identifies venue including DEX, instrument and time | Two accounts can share the market path. Their orders, stops and fills remain separate. |

## Recovery

Suppose the terminal has received record 105 live, committed catch-up through 95 and still shows record 90 open. A check of **the last trade** misses three different changes.

| What happened offline | What discovers it | What can still be wrong |
|---|---|---|
| The terminal missed 96–104 | `startup_start` uses a saved epoch and next ID first whenever local rows exist. With no checkpoint, a frontier of 95 means ask from 96. | Taking the larger of the cursor and 106 loses nine trades. Only a replica with rows but neither cursor nor frontier falls back to the maximum plus one. |
| The core hid 92 | `scan_alive_map` compares local rows within the covered range. A cleared bit hides the row, a set bit can restore it. | The map cannot distinguish retention from user action. A later **live** upsert lacking `deleted` clears that flag. A catch-up page missing the field leaves it alone. |
| The core closed 90 | `OpenRowsWalk` revisits visible open IDs on connection, newest first in groups of 100. Each completion must name the outstanding set before the walk can continue below its smallest ID. | Membership and maximum can both be unchanged. Try 101 open rows with the oldest closing offline. Submitting both requests together replaces the SDK’s outstanding set. |

**What survives another interruption?** A page and its frontier commit together. A first live row on a fresh replica pins zero even if its ID is 105. A page can advance a provisional resume point while a checkpoint still wins. `SyncComplete` can retire legacy rows and trigger [a fresh check of settlement units](#when-another-trade-changes-a-liquidation). Only the transaction applying visibility stores the new checkpoint and retires the frontier. Without a column to store visibility that last step cannot run.

**What if the core started a new database?** It can already have grown past 105 and reused 90. A saved epoch distinguishes these histories. Without it a numeric resume can leave the old contents for a reused, still-visible closed ID. The map cannot correct those values. A detected recreation clears rows and checkpoint together and records frontier zero. Without local rows the next start asks for everything even if an old checkpoint remains.

### Why the feed stops accepting pages instead of waiting

The writer batches up to 512 **messages**, each potentially a page. Failed attempts must keep the candidate state, frontier, pending acknowledgements and post-commit actions together. Compare retrying before commit with losing an acknowledgement after it. A queued page cannot authorise the next page. Check commit and write health before acknowledgement. [Publication](runtime.md#publication), valuation and a visible refresh can all follow at different times.

The feed cannot wait for disk without risking a [late Cancel](runtime.md#can-a-history-change-leave-a-live-entry-on-the-exchange). If the shared queue fills, accepted pages can still commit but later pages stop entering. Old reports on another core can remain readable and fall behind. A [move](cores.md#move-with-history) also needs its own flush to succeed.

### Which store failed?

**Which database did the picture read?** With a known ReportUID, [Telegram pictures](channels.md#pictures) call `trade_lines` before checking for drawable prints. Even an unsent picture can expose damage to the trace archive. `read_many` attributes a failed query to that file. Treating it as report corruption could stop a healthy report writer between commit and acknowledgement. A busy file does not establish corruption.

Eight report readers can hold slots while another request waits up to three seconds. `FailKind::Exhausted` also covers failure to open the database. Cancelling a superseded wait has a different result. A Main history read can omit the valuation database because its markers use native amounts. It still needs strategy metadata for [selection and colours](#from-a-report-row-to-main).

A failed query can involve reports, strategies, order lines and valuation. Recovery needs evidence about the file itself under exclusive access. A confirmed bad attachment with healthy reports should leave reports writable. An unresolved diagnosis can still prevent updates. Retrying in native currency makes sense for unavailable valuation. It cannot recover missing strategy membership or lines.

A fresh replica after confirmed damage can start with zero rows and grow on download. A read-only old table stays still under the same connection status.

With same-disk retirement of originals, compare interruption just after publishing the file list with interruption after moving the main database. In the first case the live file can be checked again. In the second, account for its WAL and shared memory before creating a replacement. A conflicting set needs preservation. Moving originals saves a second full copy, but the returning pages still need space.

A rebuildable rate cache costs recalculation instead. Check its join key even with a recognised schema version. Two rates for one key can multiply a single profit.

Before replacing a station replica consider [retired core numbers](cores.md#station). With 8 and 9 configured and 10 surviving only in damaged history, the largest visible UID cannot safely assign the next one. Preserving the highest known number lets existing cores continue while assignment waits.

Retaining access to legacy history can be the only way to read an offline archive. During live migration a close present in both sources can count twice until the legacy rows retire. Version statistics read only the replica.

### Why deleted history can return

Hiding selected rows goes to each owning core with record numbers and the epoch read at selection. One core can accept while another refuses. Submission, answer, local flag and visible disappearance are separate transitions. Hiding a row can leave it in [version statistics](#time).

**Delete a strategy with its trades.** The rows-only option targets confirmed record numbers. [Deleting the strategy too](strategies.md#when-can-the-source-be-removed) runs `strategy_purge_rows` again across all dates after the strategy disappears. The set can grow **or shrink**.

* A new close can join the deletion. A working take can still fill after that last read.
* A liquidation matched [by name alone](#funding-and-liquidations) can escape deletion if the replica has already dropped its only match.

Local storage deletion captures UIDs and stores at confirmation. If one core starts synchronising, rechecking eligibility can remove it without adding a newly selected core. For a connected core with reports enabled, `ForgetCore` can request fresh history after deletion commits and earlier pages are acknowledged.

Until the first page of the expected replacement sync arrives, `apply_page` can skip an old page while allowing its acknowledgement. Alive maps wait too. Restarting the feed clears that wait. This protects the reset from a page already in flight.

Rows still on the core can refill the disk. An offline configured core has no immediate download. An archived UID without a connection can lose even its offset history and sync metadata.

The Traces choice can remove **both** line archives and observed exit portions. A retained recent order path can come back from the core or station. Reading the same report page cannot replay missed private fills. Deleting rows also need not shrink a database file immediately. Compare reusable pages with space returned to the filesystem. Where daily compaction requires at least 10% free pages, a smaller purge can be fully committed without a rewrite.

## Which trades count

**Positions or realised results?** A strategy or coin report starts with its own all-time scope and forces closed trades by close time. Returning to the ordinary report should recover its period, date basis and open-position choice.

A position opened yesterday can qualify for Yesterday by entry. With a close-date filter it has no close yesterday. A range reaching the present can include it in a separate open block. A positive numeric `CloseDate` distinguishes the two blocks. Floating profit cannot stand in for that field.

A mixed read reserves places for open positions first. Ten open and 600 closed leave room for 490 closed rows under the 500-row cap. Totals can cover all 600. If open positions alone exceed the cap, distinguish choosing the latest entries on a common clock from sorting the admitted rows by the visible column.

### Which strategies count today?

You stopped a strategy but left it checked. Yesterday’s loss still appears under **Enabled only**. Uncheck it and let the [strategy replica](strategies.md#history) catch up. The loss can disappear while [an existing take still works](strategies.md#an-old-exit-and-a-restored-id). This filter asks which strategies are checked and undeleted **now**.

Exact keys, name and enabled state intersect. A [Profit Monitor selection](workspace.md#what-does-clearing-profit-monitor-restore) can clear the keys. All use the effective core and ID, including [recovered liquidation names](#funding-and-liquidations). The picker clears all three predicates when discovering choices. Otherwise an unchecked strategy could vanish from the menu needed to investigate it.

In the coin field, `IO` is a substring. A trailing space switches to the exact ticker and its underscore suffixes, so `IO_0626` can stay but `IOTA` drops out. Preserve that distinction in the picker’s cache key.

| Evidence at read time | Enabled only | Name mask |
|---|---|---|
| The replica knows A but has no row for A’s strategy 7 | Drops 7. An effective zero ID stays. | With readable names, `shot` drops an unnamed row while `!shot` keeps it. Even a deleted head can supply a name. |
| No strategy heads for B yet | Keeps B’s trades. `enabled_filter_bypassed` can warn about unclassified rows. | Same rule for an unknown name. |
| No usable attachment or missing identity columns | Keeps rows it cannot judge. | Even an exclusion-only mask matches nothing. There is no usable lookup for this source. |
| A required head scan fails after attachment | The read fails. | The read fails. |

A [folder copy](strategies.md#copy-or-move) can create a new unchecked ID, then check it without starting it. Reusing an ID can bring old losses under today’s name and check. [Version statistics](#same-last-record-three-results) answer a different question.

### From a Report row to Main

A row still shows A's short while a new query for longs is running. `report_chart_history` takes the **published** filter and coin spelling. The click needs a [resolvable market](market.md#when-can-old-trades-be-resolved) and current workspace authority. Only the first click navigates. Opening comments can put another row under the second click.

Even on that older row the [coin menu](workspace.md#which-cores-does-the-coin-menu-reach) takes the **current workspace** scope. In Auto Overview, `query_core_uids` can narrow the table and totals to A while `effective_core_ids` still offers A+B for a ban.

* `query_chart_trade_history_for_cores` keeps date, side, emulator, hidden-row and strategy predicates but replaces the core list and coin search. Only **closed** trades on exact market aliases qualify. Clicking an open position can open its market yet produce no historical arrow for it.
* Auto Overview with all-core history can widen A to peers in the same workspace and identified venue section, even if Report was narrowed to A. `admitted_history_cores` feeds both the chart query and the [live caption](market.md#which-price-values-the-position). A strategy key on A can exclude B's arrows while B still contributes session profit.
* The chart matches aliases from those catalogues and the clicked spelling. An empty chart scope must return no trades. An empty Report list means All.
* **Which 1,000 trades?** Date filters can use [historical offsets](#time), but all cores share a cap ordered by raw `closedate`. An earlier close on a clock three hours ahead can displace a later one. Report's emulator filter runs before the cap. Hiding simulated arrows on the chart frees no slots. The clicked row's focus key reserves no slot either.

**Which neighbours belong in the trade window?** Filter yesterday by close. An ETH trade entered yesterday and closed today is absent on Main. The separate window for yesterday's ETH trade can include it because `period_history` accepts **either** endpoint on that core and exact coin spelling.

**The selected trade itself can fail to open.** Report maps a UTC day using [historical offsets](#time). A trade at 00:10–00:20 UTC was stored at 02:10–02:20 on a UTC+2 core. If the core is now at UTC+3, the window starts its search at 03:00. It discards the selected trade. The tuner's embedded pane uses the same lookup, so the calculation can exist without its picture.

**Export reads again.** The request carries filters, columns, order and time zone from the click through the file picker. Its own read of up to 200,000 rows can include a matching close that arrived meanwhile. A workspace change can invalidate the request. A log dialog tied to a trade can finish its own read across that change, with time following the header. A [tuner snapshot](research.md#sample) can instead preserve the starting rows.

### Same filters, different result

`run_report_query` pins a database snapshot and the current rates for rows, totals and the bypass warning. Changing a filter away and back during the read can still supersede that request. A subsequent close under the same filter can allow a running result to appear while the next read follows.

At a quiet midnight a calendar preset can change the question without a new row. The monitor’s table can roll over while its day view still belongs to the selected month. Old figures marked stale can help during a busy read of the same period but mislead after a change of period.

Implicit All and explicitly naming every core can produce the same profit but [different footer details](#one-trade-four-amounts). A count of contributors needs the union of eligible core IDs across sources. Two sources mentioning A count once. Keep the same eligibility rule as the sums. In the picker, a direct ID query and the recovered-name branch need the same time parameters in the same order. Compare periods shorter and longer than a day with both kinds of row.

## Time

The report axis maps the source clock using the historical offset segment for that instant. Without an offset a value can pass through unchanged. Use the close's segment for a daily result and valuation minute, the entry's segment for version assignment. Applying today's offset to both can move one side across midnight.

The display zone then defines civil days. A calendar shortcut such as Today should follow that zone. A manual interval already selected by instant should keep both endpoints. Warsaw's 02:30 on 25 October 2026 occurs twice. Select the second, edit the other endpoint and check which instant survived.

The hour grid gives the repeated hour one cell starting at its first occurrence. A skipped hour can have no start at all. If just the start is missing, a database bucket can begin at the first valid minute instead. Hourly averages count active cells matched at the exact hour boundary. Daily money covers everything between consecutive day boundaries. An empty hour in the grid cannot settle the day's total.

An entry yesterday at 23:58 closes today at 00:03. OpenDate and CloseDate affect both rows and totals. The closed trade can contribute to yesterday by entry or today by close. Neither chooses which strategy version replay reads. A Mini App query through the last civil day can include a close slightly ahead of the local clock. Preserve the actual read time when reusing a cached response.

The [phone chart](channels.md#same-trade-different-clocks) can start its day at a different midnight from the report beside it.

### Same last record, three results

Let version B start at 200. Record 100 entered at 190 under A. Record 105 entered at 220 and closed at 225 for +7. Recompute each answer after the indicated change.

| Replica state | A by entry | B by entry | Visible closes from 200 to 300 |
|---|---|---|---|
| 100 open | One entry, one open, zero realised | +7 | +7 |
| 100 closes at 230 for −15 | One entry, none open, −15 | +7 | −8 |
| 100 hidden | −15 | +7 | +7 |

Version statistics count entries from the start of each version up to, but excluding, its end. [Deletion can leave a gap](strategies.md#when-two-observers-disagree). They count open rows and include hidden closes. Hiding 100 also removes it from the tuner's fresh query, but the desktop tape owner query still sees it. With an eligible strategy, [exit reason](research.md#who-decided-to-sell) and known market, that hidden trade can still [protect local tape](research.md#which-tapes-survive-cleanup).

A refresh key needs to see report changes as well as [version history](strategies.md#history). The maximum record remains 105 throughout. With unreliable report or offset data the version list can still be meaningful without figures. Counts can span currencies even when profit cannot.

On a shared clock enter at 12:00:00.200 and change to B at 12:00:00.800. Comparing second-resolution BuyDate with truncated boundaries can assign that entry to B. The trade window and [replay](research.md#evidence) can read A at millisecond precision. Move the entry to .800 and both answers become B. Neither lookup reconstructs later manual intervention.

## Money

A column called `profitbtc` alone cannot identify the currency. Establish settlement first. A native subtotal can exist before its USDT equivalent. Unknown denomination still contributes a count. Profit Monitor can keep separate currency sections while a combined monetary comparison has to wait.

### When another trade changes a liquidation

Record 90 is a `LIQUIDATION` on `BTC_RP`, with an empty `fname`, stored as USDT. Its close is after the 2024 boundary and entry was 50,000. The terminal first sees 90 and 105. Then a page brings 96 on **the same core**, outside the displayed day.

* If 96 carries a contract spelling and `USD-` market evidence without the `USDT-` veto, the reader can now recognise a COIN-M core. For 90, `settled_amount_expr` multiplies stored spend and profit by 50,000 and `effective_ordinal_expr` changes USDT to BTC. A stored loss of 0.00000002 becomes 0.001 BTC before conversion. The percentage over equally corrected spend can stay identical. Compare the amount and currency on the chart as well as in Report.
* Give that proof to another core instead. The nameless liquidation keeps its raw reading. A dated contract alone is ambiguous because USD-M can also use the suffix. Before `LIQUIDATION_ERA_SWITCH` or without a positive entry price the amount also passes through.

The **volume** guard withholds a contract-shaped liquidation even without proof about the core. Multiplying a count of contracts by a quoted price can invent enormous turnover.

A scan above 105 or below 90 misses this case. At catch-up completion `coin_m::reexamine_core` invalidates the examined range while keeping positive evidence. Replacing the replica discards the proof too. A reader holding an old database snapshot can use its own evidence but must not publish it over a replacement. This allows ordinary reads to skip rescanning every filename.

### Which rate reaches the result?

* **At trade time** needs the trade’s closed UTC minute. Try its close, then the open of the first usable later closed minute. With an intermediate currency both legs need the same minute. A service failure leaves the failed minute retryable. A successful search finding no candle so far can continue beyond its proven horizon. Check the actual minute and provider in the rate details.
* **Current rate** uses an in-memory spot snapshot shared by the application. The same closed trade can change [the tuner’s choice](research.md#training-and-holdout) without a new fill. A rate aged ten minutes no longer qualifies. Refreshing an equally fresh price from the same source can renew its lifetime without rebuilding every panel. Restoring the same price **after expiry** changes coverage and needs a publication. `CurrentRateState::renders_differently` compares freshness as well as price, source and unavailable currencies.
* After restart expect current rates to be rebuilt. A change of mode must reach readers even when no report row moves. Preserve the mode and rate snapshot when investigating [a changed ranking](#five-closes-and-three-drawdowns).

### One trade, four amounts

Buy ten at 100, sell at 101. Leverage is ten, recorded spend 100 and net profit 9 USDT. Assume one USDT per dollar.

| Consumer | Calculation | Result |
|---|---|---|
| Return on spend | 9 / 100 | 9% |
| Report turnover | 10 × (100 + 101) | 2,010 |
| Telegram volume rule | Entry alone, 10 × 100 | 1,000 fails a 1,500 minimum |
| Monetary calendar and ProfitAbs with recognised margin | 100 × 10 and 9 / 1,000 | 1,000 and 0.9% |

The Report formula in `traded_volume_sql` uses `BoughtQ` on **both** legs, even when a [joined exit](exits.md#joining-exits) reports a larger `Quantity`. It cannot recover actual sold turnover in that case. Open positions and Funding do not enter this total. A linear liquidation with one price for both legs can count. An absent reason or untrustworthy price units can leave a partial native subtotal and excluded count. A unified USDT volume requires complete coverage independently of profit.

Some sources record margin and others notional. The probe compares spend times leverage with bought quantity times entry price on eligible leveraged closes beyond the visible day. An error **below** 2% must win a strict majority. A tie on a single source leaves 100 and 9% in the last row. The classification can be cached for 15 minutes. Changing history elsewhere can thus alter a number here without changing price or leverage.

Earn 10 on 100 and lose 18 on 900. Money totals −8. The return on average entry used in a per-core report and corresponding chat field is −8 / 500 = −1.6%. The denominator and its profit use rows with positive numeric settled spend and numeric profit, excluding Funding.

`omits_average_order_fact` hides the ratio on a full summary. Compare Classic All with explicitly selecting every core. The latter can show it even with identical money. Auto Overview narrowed to the whole universe still counts as full.

The percentage series for time selection sums +10% and −2% to **+8 percentage points**. Decide whether the [schedule](research.md#sample) is comparing actual money or equal-size results before trusting the sign.

### Funding and liquidations

A Bybit funding record can identify its market. A Binance Futures balance event can supply only the amount. Matching by the nearest absolute expected payment from size, ask and rate can choose the first of equal candidates. The balance movement can be more certain than its attribution to one coin.

One +2 close and −0.5 funding yield +1.5. Counting both monetary rows would give a 50% win rate. Profit Monitor excludes funding from the trade count and reports one winner out of one. A funding-only day still has money and **zero trades**. Check Profit Monitor, chat and phone separately, including their last-close and highlighting rules. Filter funding before limiting a trade list or a full page of payments can displace the last trade.

For highlighting combine currencies of one core by summing counts and taking the latest close. The first snapshot sets the baseline. A growing count can trigger highlighting with an unchanged whole-second close. Compare a new core with only funding before and after requiring a trade.

A group caption needs configured quiet members as well as displayed traders since removed from configuration. Sorting the rows cannot define that target list. The [fleet button](cores.md#what-did-start-start) has its own scope. If only running A is visible while enabled B is stopped and hidden, the header can offer Start and send it to B alone.

The monetary calendar applies funding separately, once per core, coin, minute, rounded amount and rounded quantity. Add an identical −0.5 in that minute. It can keep +1.5 while a sum over all rows becomes +1. A percentage view need not include this monetary adjustment.

For a liquidation with zero strategy ID and `LIQUIDATION` in ChannelName, report filters and analytics can recover a live strategy on that core by SignalType, falling back to the comment if empty. They try the full name and then the part before parentheses. Renaming can remove a loss from a filtered result and [change which rows get deleted](#why-deleted-history-can-return). Version statistics use the stored ID. [Exit replay](research.md#evidence) excludes the liquidation even with a known ID.

### Five closes and three drawdowns

At 11:00 earn 1. In the next hour earn 10, lose 6, then in the same second earn 7 on core 1 and lose 6 on core 2. Use equal clocks. Every view ends at +6.

* Hourly endpoints show growth from 1 to 6.
* Summary order breaks the tie by core first. The path 1 → 11 → 5 → 12 → 6 has maximum drawdown 6.
* The coin comparison can put the smaller result first in that second. The path 1 → 11 → 5 → −1 → 6 has drawdown 12.

Move the final loss one second later and both calculations give 6. Neither resolves millisecond execution order or drawdown inside an open position. Preserve selected chart lines through an empty month and check the right edge of a single hourly point. Hovering a bucket cannot recover the sequence inside it.

A previous period needs the same unit and usable coverage. Native BTC last week and native ETH this week require a common valuation for a money comparison, while percentages need no exchange rate. If only the earlier query fails, the current summary can still stand on its own. Check missing rates and unknown orders separately. All time has no preceding interval. Its calendar can start on the first matching day, while a fixed interval must retain empty days. Even a percentage view needs a valid amount to show average order size.

## Picture

A live close can start recording market data before a report page is reread. Recovering the page later can supply the address of a saved chart. It cannot repeat a private order observation. Follow three independent records.

### Where was the order?

A trade window can request the selected trade and neighbours. On Main in lines mode, `rank_wanted` ranks visible kinds on a pane’s own core by distance of the close from its right edge. Up to 30 UIDs can enter one request to the resolver. Panning can change which lines arrive without changing the report query. All-core arrows alone do not give another core its own pane.

A straight line drawn from the row can show an average without revealing where an entry rested before a spike. [Replay](research.md#evidence) needs the first **own** line of each role, separate from joined lines.

A local archive may already be usable offline. A successful empty core answer is remembered for seven days. A transport failure gives no such evidence.

Window requests move ahead of backfill in the same `TracePacer` for that connection. With eight unanswered, even the selected row waits. A new send also needs 200 ms since the last. Three consecutive failures can discard the remaining queue. A successful empty answer resets that streak.

Track a pending request by row and asking feed. Keep explicit replies independent of detect, alert, log and background report subscriptions. Eviction, queue refusal or replacing the receiver should release that row for retry. Another request on the same core cannot resolve it. Replacing a receiver alone does not identify a new process. If initial and neighbour requests share one rebuild, keep a rebuild for an isolated retry too.

Station backfill seeks recent closes lacking actual lines even after a recent empty core answer. Mapping may fetch from station core 19 and file under local 4. This can restore the path without restoring any exit portions.

### What filled?

A line can identify a resting limit and still say nothing about the number of fills at each price. The observer links core, worker UID and start time to a known row or a unique matching candidate. Two plausible workers prevent inference. Subtract the previous cumulative quantity and proceeds on that same leg. Restart the calculation for a replacement. The timestamp is the observer's. A missing end, gap or broken sequence can invalidate stored portions.

After a confirmed process change the old worker may still deliver a final removal. It must not compete with the new worker indefinitely. Compare a ReportUID already bound to an empty series with one containing a sale or a recorded gap. Only the empty binding can safely move. The new cumulative value may already include the old sales. If orders overtake the restart notice in a separate queue, their numbers alone cannot recover the split. The average can be all that survives.

Completing the picture for ten at an average of 101 with four observed at 98 implies six at (10 × 101 − 4 × 98) / 6 = 103. Even a complete quantity can need its last piece reconciled to the average. Costs are apportioned by quantity and the last piece balances rounded profit. A known minute range contradicting a piece by more than a tick can suppress the split. A missing minute cannot disprove it. No part of this arithmetic establishes six individual fills at 103.

### How opening one trade changes another replay

Coverage classification checks the position itself, or the required edges for a long holding. Missing only the post-close margin is insufficient. With ticks enabled, a standalone trade window can request a file by ReportUID from the **trade's core** with a valid replay address and supported non-Compact build. The core needs a closed, visible record with a surviving file. An embedded tuner preview does not initiate the same request.

Usable prints sorted by time can enter shared history from first to last, benefiting another core on the same venue, DEX and instrument. Requested Last and Mark are separate series returned to the window. They do not become the [recorded bid and ask](market.md#what-price-did-the-stop-see) used by the tuner. The agent's chart read can show file data without this write.

A general disk reserve shortfall alone does not discard those price lines. Station age limits and explicit deletion still apply. Removing Last or Mark cannot be repaired by reloading a report page.

**Picture vs data.** A temporary switch to candles while prints load should leave the saved choice intact through unrelated edits. Equal entry and exit times still need a visible frame. A resting bid can have an earlier placement. Strategy renames and currency rounding can change the label without changing a fill. Check a 0.0004 BTC result at quote precision before calling it zero.

Suppose prices go from 100 to 104 in ten seconds. A late print at 102, stamped five seconds into that interval, arrives before the capture copies the ring. A simulated take at 102 can now touch at five. If only the endpoints were filed first, adding coverage fills gaps between stored intervals. It can skip that entire interval even after 102 appears in a fresh ring. Station backfill can skip it too.
A [competing download](runtime.md#when-a-deal-window-competes-with-a-download) can affect when these readings become available. The next simulated touch may be 104. Compare interior points, then check whether an [already scored row](research.md#coverage) was reused.

### How far did recording get?

* With a five-second allowance for unsettled ticks, a venue read at 12:01 for a noon close can reach 12:00:55. A ten-minute margin leaves 9:05 still recordable. A desktop reopening an incomplete answer can extend it. A phone with five-minute margins can stop once the position is covered. Do not file the future as empty or mistake pre-entry context for the position.
* Waiting for core archives can end before 30 seconds if all eligible sources reach the close and every requested archive answered. No eligible source, a dropped request, an accepted job awaiting data and a busy server still retrying give different evidence. When walking Gate Futures backwards, two different trade IDs can share the boundary millisecond. An interruption needs that millisecond again, or the entire dense second while paging inside it.
* [Late prints on Station](runtime.md#when-a-deal-window-competes-with-a-download) can fit until its recording frontier advances. Normally 30 seconds of progress or reaching the required end allows a batch. A live close can supply timing and a listing for the same ID a missing route. A [tail shorter than the recording margin](cores.md#when-a-tuner-edit-changes-recording-on-station) adds no interval.
* Venue request limits cross job queues at a shared host. An older successful reply cannot clear a later refusal or active wait. Check the next request from another window and an already stored read separately. Closing a viewer need not stop recording for an open trade or a watched market.

**Measured or inferred?** A volume strip showing 620 bought and 380 sold can reflect measured trades or a candle split assigning 62% of 1,000 to buys when close is at least open and 38% otherwise. The replay ruler can give only approximate total turnover for that candle. With 900 measured in the first half-minute, adding half of the candle's 1,000 for the missing half yields an estimate of 1,400. Do not train a volume condition on the colours alone.

For a message with no picture, continue to the [sender's own deadlines](channels.md#pictures).
