# Which state should MoonTerminal use?

A trader scrolls back to an earlier price and presses the market entry hotkey.
The terminal needs the earlier trades to fit the chart and the current quote
to price the order. What should it do if the chart has plenty of trades but
the quote has no ask?

Use the [product map](PRODUCT_MAP.md) to find a feature and the
[architecture guide](ARCHITECTURE.md) to follow its data path. The examples
below show where two actions that look alike need different decisions.

## Which price belongs to the order?

**Scroll the chart.** Panning can change the vertical fit without a new trade.
The [chart](../crates/moon-ui-gpui/src/chartdx/data_state/market.rs) asks for
the price range over the time on screen. If the window contains more prints
than the display limit allows, the [history reader](../crates/moon-core/src/market/source/history.rs)
uses the extremes of a bounded slice. Taking the high from the full index
could stretch the scale around a trade the user cannot see.

**Press the market entry hotkey.** The price under the pointer plays no part in
the calculation. [`touch_price` and `latest_price`](../crates/moon-core/src/market/source/read.rs)
answer different questions. A long needs the ask from the market quote. A short
needs the bid. Turning off the book layer can leave a stale order book in
memory. For the last price, the terminal tries the latest retained trade, then
the last-price history, then the market list. A market can have a usable
quote even when the terminal keeps no trade history for it.

For a spot buy with an ask of 100 and a last price of 101,
[`market_entry_price`](../crates/moon-ui-gpui/src/hotkeys.rs) starts from the
higher price and adds 2%, giving a limit of 103.02 before rounding. Without
a usable last price, the same ask gives 102. Without the ask, even a last price
of 101 is insufficient to send the order. Neither limit predicts the fill.

## What does holding Cancel mean?

A trader holds the cancellation key and sweeps across two open entry lines.
A key repeat over the first order must not resend its cancellation. Moving
onto the second line can send a separate request. For the duration of the
[hold](../crates/moon-ui-gpui/src/hotkeys/cancel_hold.rs), the terminal tracks
targets by `(core, uid)`. A fresh press starts a new set.

A line can be visible before its order row arrives.
[`evaluate_cancel_hold`](../crates/moon-ui-gpui/src/panels/chart/trade.rs)
checks the workspace and looks up the row each time. If the core is in scope
but the row is missing, the next pass can try again. If the row has arrived
in `BuyDone`, the entry has already filled. The terminal marks it as handled
for this hold and sends nothing. A `BuySet` row still qualifies for cancellation.

A buy order for 10 coins can stay in `BuySet` after a partial fill of 3.
[`order_holds_position`](../crates/moon-core/src/feed/mod.rs) already counts
the worker as holding a position. The trader can still use the hotkey to
request cancellation of the remaining 7, but [`OrderHitMode::admits`](../crates/moon-ui-gpui/src/panels/chart/trade/pick.rs)
blocks dragging the Buy line to a new price. A single `filled` flag cannot
distinguish a partial fill from a complete one.

## Which parts of a chart can be redrawn on their own?

A dashed stop on one order must leave the preceding order's solid line intact.
The [order geometry builder](../crates/moon-chart/src/order_geometry.rs) records
where each order's segments begin and applies its line pattern only from that
point. A [full chart update](../crates/moon-ui-gpui/src/chartdx/data_state/orders.rs)
also preserves the order of the sources. It builds session orders, archived lines
and saved order snapshots before adding drawings and other markers. Archived
lines have their own display rules. Their entry arrows are suppressed even
when live entry arrows are visible.

Automatic figures come last. The chart records the lengths of the zones,
horizontal lines, segments and markers just before adding them. When a price
change moves an automatic level, [`resegment`](../crates/moon-ui-gpui/src/chartdx/auto_figures_sync.rs)
can replace just the part after those four boundaries. An empty replacement
removes the old automatic figures while leaving the orders intact. A pane that
has switched markets cannot reuse those boundaries for the new target.

Earlier marker indices must stay stable. Hovering over a trade can
[patch its arrow](../crates/moon-ui-gpui/src/chartdx/trade_history_sync.rs)
in place. The patch updates both the displayed marker and the retained copy,
so the next upload after a level moves keeps the highlight. If the hover
also changes a faded connector, the chart needs a rebuild. Editing the arrow
alone would leave the connector at the wrong opacity.

## Where does the graph for a closed warning come from?

A CPU spike ends before the chart has a full window of measurements around
its start. [The warning writer](../crates/moon-ui-gpui/src/backend/warnings.rs)
saves the episode and the samples available at that point. It can fill in
the rest later. The deadline runs from the start of the spike, so a long
episode may already have all the samples it needs when it closes.

[The chart](../crates/moon-ui-gpui/src/panels/chart/warn.rs) combines open
warnings with saved episodes to place the markers. The graph in a marker's
hover card has a different source. Even for a closed episode, it uses recent
measurements when available. As those age out, the card can use saved samples
for the missing series. Keeping the marker alone would lose that history.

## Which other windows should change?

Choosing Assets in an Auto window saves the top tab for that window's group.
Another group can stay on Report. While the workspace is being restored, the
dock also announces tab activations. [`auto_workspace_tab_to_persist`](../crates/moon-ui-gpui/src/shell/workspace/topology.rs)
ignores those events so a temporary selection cannot replace the trader's.
An unknown saved name falls back to Report without rewriting the preference.

Applying an [Auto dock preset](../crates/moon-ui-gpui/src/shell/presets/sections/auto_dock.rs)
can also select a tab in the other Auto groups known to the preset system.
That includes groups whose windows are closed. A window opened later should
reflect the preset.

The interface language belongs to the application. When the trader saves a
language change, [`apply_settings`](../crates/moon-ui-gpui/src/settings/apply.rs) switches
the application locale, schedules a rewrite of registered window titles and
refreshes the windows. Redrawing only the settings page would leave the
other windows displaying their previous language.

## Can a replay price this exit?

[`SellLevel`](../crates/moon-tape-model/src/ticks/exit/sell_order.rs)
checks history when a move is due. An order can carry a positive move count
with SellLevel switched off. The rule also needs a nonzero delay and a
positive lookback. Preparing bars just for this rule can wait until it is on.

A ten-second lookback may work with prints alone. A one-hour variant can
need earlier bars to extend that tape. Suppose the long position's highest
known price inside the hour is 120. One bar straddles the start of the hour
and completes an otherwise continuous sequence. If its high is 110, the
answer is still 120. If its high is 130, that trade could have happened
before the hour began. The high inside the hour is now uncertain.

The [check against the recorded sale](../crates/moon-tape-model/src/ticks/verify.rs)
uses the earlier of the archived fill and the reported close, or the close
alone if there is no recorded fill. If the first move with insufficient
history falls after that cutoff, it cannot invalidate the sale. A
[replay](../crates/moon-tape-model/src/ticks/mod.rs)
that still holds the position when it needs those missing prices has no
reproducible exit.

Keep three outcomes separate in the [tuner's score](../crates/moon-tape-model/src/ticks/search/scoring.rs).

| Replay result | What it contributes |
|---|---|
| No entry | One untraded case. |
| Entered and still open at the end of the tape | The open count and a separate estimate of open profit. |
| Entered but missing the history needed for SellLevel | An unjudged case, with no profit credited and no valuation at the last print. |

## How can a comparison show a result with zero tapes complete?

Two strategies share a tape. A has both its current result and its result with
the proposed changes. B has only its current result. The [running comparison](../crates/moon-ui-gpui/src/analytics/tuner/ticks/tapes/count.rs)
includes A on both sides. Including B on just one side would change the sample.
The tape counter still reads zero because B is waiting for a reply.

A refusal is a reply. Once B's second run returns a refusal, the tape counts
as complete and records a refusal. B's first result still counts. With no
changes to compare, only the current results are needed.

## Can one filter edit change two trading conditions?

A trader adjusts the five-minute price change in one strategy. Its five-minute
filter is already in `Delta3`. Writing the new limit into `Delta2` could replace
a different time window. [`plan_slots`](../crates/moon-ui-gpui/src/analytics/tuner/filter/wake.rs)
keeps a matching slot. With only two slots, the [save dialog](../crates/moon-ui-gpui/src/analytics/tuner/filter/actions.rs)
can warn about a displaced type or a requested filter that did not fit.

Even with the right slot, check which conditions will become active. Suppose
`IgnoreDelta` had disabled both windows. Clearing it to apply the new limit
can also activate an old fifteen-minute limit in `Delta2`. That limit may rule
out a trade even though the edit never touched its value.

## Is the trade picture ready to send?

The [Telegram chart worker](../crates/moon-tg/src/notify/charts.rs) can learn
about a closed trade before the recorder sees its close. The picture needs at
least one drawable print in its own time window. A tape with prints only
outside that window is still empty for this purpose.

With a settled tape and a drawable print, an explicit empty answer for order
lines lets the worker proceed immediately. When a trade has a report ID
and the lines have yet to arrive, the worker allows up to 20 seconds.
The tape gets up to 90 seconds. Both deadlines run from the earliest decision
to send that trade's picture in the batch. At 90 seconds a drawable print
lets the worker proceed even on an unsettled tape. Without one it skips
the picture.

## Does the station have any cores?

The [station page](../crates/moon-ui-gpui/src/settings/telegram/station_cores.rs)
distinguishes three states. Before a listing arrives, the number of differences
is unknown. An older station without listing support triggers a compatibility
message. A station that returns an empty list can already be compared with
the terminal. Active cores configured in the terminal with a key appear as
missing on the station. The comparison skips synthetic cores.

A poll during a restart may carry no station status. In that gap
[`observe_bot`](../crates/moon-ui-gpui/src/backend/station.rs) retains the last
listing. Treating a missing reply as an empty list would make every eligible
local core look like a candidate for upload.

A difference count of one can mean two opposite things. If only the terminal
has a core, the [bulk operation](../crates/moon-ui-gpui/src/backend/station/cores_sync.rs)
can offer to add it. If only the station has it, the same count appears but
bulk sending leaves that core alone. Removal requires a separate confirmation,
and the page protects the last station core.

The [station job](../crates/moon-ui-gpui/src/backend/station/job.rs) reads the
listing again before sending changes. If the chosen update is already in place
on the same station core, it can skip that row. If the update now points to
a different station core, it rejects the selection. A new addition has no
existing destination to protect and can take a newly allocated number.
