# The exposure that survives a click

[Decision map](../DECISIONS.md) · [Entry](orders.md) → **Worker and position** → [Reported close](reports.md) · [Chart](market.md)

Three of ten coins fill. Seven can still be bought. The trader wants to stop buying and protect the three. Two more can fill while the cancel travels. The final position then needs an exit for five. Track the entry remainder, coins held, working exits and account balance separately. One worker can appear in several of those answers.

| Observation | First decision to check |
|---|---|
| BUY, 30% filled, profit on ten | [Entry and position](#phase) · [why the line persists](#when-a-line-outlives-a-row) |
| Drag refused but Cancel worked | [Hold and release](#a-command-in-flight) · [market repricing](#moving-a-price-or-a-group) |
| SL moved when somebody bought another coin | [Shared percentage](#before-the-first-fill) → [pin after fill](#matching-a-later-stop-to-one-order) · [later stop stages](#fixed-prices-and-trailing-percentages) |
| The same buy got its local stop only sometimes | [Worker matching and split orders](#when-one-click-produces-two-candidates) · [what an edit sends](#which-fields-travel-together) |
| A take sold immediately or protection vanished | [Virtual and exchange stops](#when-the-stop-can-sell) · [Panic](#panic) · [two-sided close](#two-sides-of-one-close) |
| Cancel missed an entry or removed someone else's take | [Order still queued](orders.md#why-a-later-cancel-can-run-first) · [market and exchange cancellation](#cancel-which-orders) · [candle cache](#which-symbol-reaches-cancel-all) |
| A SHORT row changed a LONG command | [Hedge-side choice](#moving-a-price-or-a-group) · [Join](#joining-exits) · [Split](#splitting-one-take-or-the-position) |
| The badge, amount, price or transfer is wrong | [Assets](#the-account-view) · [price source](#which-price-opens-the-spot-dialog) · [wallet authority](#wallets-and-transfers) |

## Phase

| Question | Evidence for the ten-coin bid |
|---|---|
| Did anything fill? | `order_entry_filled` sees positive requested quantity and a smaller remainder on the buy leg. `order_holds_position` also accepts SellSet. The first partial execution can set `filled` while phase remains BuySet. |
| Which side does Orders show? | `executed` uses phase. A long BuySet stays BUY. BuyDone and the sale phases switch to the exit. The fill percentage uses the current **entry** leg's quantity and remainder. Selling half the position need not change it. |
| Can I move or withdraw the bid? | `OrderHitMode::admits` refuses a Buy drag on any positive fill. Entry cancellation can still withdraw the remainder. A [market move](#moving-a-price-or-a-group) can take a different path. |
| What does shutdown count? | Local Stop on a Ready core sees a position via `position_qty` with no separate warning for the seven. [Move](cores.md#move-with-history) sees the same real BuySet as a working entry. Until orders are confirmed, Move reports unknown while Stop can see an empty list. |
| Is there a working exit? | BuyDone can precede a configured SellDelay. A strategy can disable automatic selling. SellFail can follow rejection. A partially sold exit can remain SellSet. SellAlmostDone awaits reconciliation. `job_is_done` ends this worker even on a refusal or cancellation. Check the account separately. |

**Why +10 becomes +3 without a sale.** Assume entry 100, last 101, no fees or contract conversion. The buy leg reports 10 requested, 7 left and zero `quantity_base`. There is no exit quantity yet. `build_order_row` takes each leg's first nonzero base, quantity or remainder and uses the larger magnitude for size. A missing exit remainder falls back to the exit size, then the original size.

With `filled` already true, `position_qty` uses that positive remaining size, here 10. A helper called directly with false and 30% would instead give three.

After the bid is cancelled and a take for three appears, the estimate uses three and shows +3 at the same +1% mark. With another two fills during withdrawal, look for five. The same helper feeds [chart totals](orders.md#why-the-displays-disagree) and [phone quantities](channels.md#whose-line-and-whose-money). A zero exit remainder can also select a fallback. Check phase and final executions before using an estimate as a [realised result](reports.md#money).

**Which price and units?** A long bought at 100 can carry a wire `buy_price` of 100.08 once its exit is working, including the cost of both legs. Conversion prefers positive mean, then actual price, then wire buy price. The row's identically named field now holds the selected entry. For an inverse contract the remaining exit quantity uses the entry for conversion if available. Moving the take alone should not change the coin estimate. The sell field prefers the live leg's positive actual price over the requested price.

`round_trip_fee_pct` samples only SellSet and SellAlmostDone, taking the middle value of the sorted absolute gaps between breakeven and entry mean strictly between 0 and 2%. During entry the gap can just reflect a working limit. A table batch with no new estimate can leave the previous one in the store. Basing a percentage stop on breakeven or deducting fees twice changes the result.

**When does a partial entry become a sale?** The general `AutoSellPartial` path requires a rounded percentage strictly above its threshold and enough value. Exactly 30% at a 30% threshold can leave seven working. MoonShot has a separate remainder rule. Fills before replacement can survive in accumulated execution even when the replacement leg reads 0%. Conversely a [sale from Assets](#the-account-view) can synthesise an entry for five with zero remainder. A 100% row need not have sent a buy.

### A command in flight

**Focus A, point at a bid in another group B.** Outside text input, a fresh Tab takes the globally hovered chart and checks **B's** permission. It can cancel that bid. Holding Tab in A cannot sweep B's next bid. [Cancel Buy by market](workspace.md#one-pointer-three-decisions) can act on A instead.

**Holding Cancel over a line.** Geometry identifies a candidate. `evaluate_cancel_hold` checks the current workspace and looks up the order table. None and BuySet qualify. A missing row leaves that UID eligible on another sweep. A forbidden core or a row already at BuyDone consumes the (core, UID) for the hold. An accepted target is recorded **before** the local send. Even a closed channel consumes that attempt. Other UIDs remain eligible. A release and a new press start over.

Repeats require the armed window to remain active and own the hovered chart. Windows can check Tab or Delete physically. Without a physical answer, more than one second since the last key event expires the hold. A line arriving before the table can still be caught if the hold remains valid. Check [publication](runtime.md#rows) and the [window under the pointer](workspace.md#one-pointer-three-decisions) separately.

**Dragging the bid.** Start a drag, let the first fraction fill and release while the phase still says BuySet. `finish_order_drag` also requires an active line with no positive fill. Even a first fill smaller than the usual 0.01 percentage-point change threshold updates that distinction. Releasing without a new price sends nothing. At 0.00001000 a move to 0.00001001 is real.

**Edit that same bid in Orders.** The BUY cell can still send a [price edit](#which-fields-travel-together) in BuySet after a partial fill. A spot long can spend the remaining budget at the new price. Lowering it can buy **more coins** than were left on the old bid. A spot short keeps the remaining coin quantity before lot adjustments.

A preview can disappear on a price match, line retirement, a stop failure on that core or after three seconds. Neither its appearance nor disappearance withdraws the old order. It can fill during amendment or cancel and replace.

**A trigger fires in transit.** The SDK can reject a stale `OrderTarget` after a fill. Even if it passes, a [pending entry](orders.md#a-trigger-is-already-a-worker) can become a working bid before the command arrives. TargetBuy now reprices the bid. PendingCancel can be logged as `applied` and leave it working. The core records acceptance by the worker before testing the phase for that cancellation.

**Order of arrival.** `CheckActionFresh` remembers action numbers per client, worker and command group. Entry moves and entry cancellation share a group. Exit moves and exit cancellation share another. A delayed older cancellation can lose to a newer price received first. A later price cannot undo a cancellation request already recorded. A newer single-order move can supersede a bulk move on one worker while its neighbours move.

Separate clients have separate sequences. A full stop edit and a single SL move share a group. Panic and VStop have their own. CancelBuy and CancelSell require the matching phase. Force Cancel can end tracking before withdrawal finishes. A live order can still fill. Join or Split can prevent Force Cancel.

### When a line outlives a row

Both line and table messages process captured event rows as partial updates, then a complete image. Only a table message replaces the Orders list and index. A fast line can satisfy parts of [stop matching](#matching-a-later-stop-to-one-order) without giving a held cancellation its row. A captured terminal event can also end the line before the newest complete image omits it.

* **Omission.** In `update_rows` absence from a partial turn says nothing. A complete image must arrive **more than 2,500 ms** after last sighting to infer closure. At exactly 2,500 it stays open. Waiting alone does nothing. A row touched on this pass has age zero because all rows share the observation clock. Clock-correction generation still matters when rebasing line starts.
* **Closure.** `BackstopMissing` ends the line at last sighting and records the later local cleanup separately. A subsequent explicit end can revise the reason and time. A new live row can reopen it. `explicit_close_reason` calls an ended row Filled when the position flag is set or fill percentage reaches 99.95. An ended untouched row can be labelled Cancel even on failure. Even an untouched cancellation can carry a close time that [the phone uses to look up a trade](channels.md#when-the-order-disappears). A line cannot prove an exchange fill or a flat account. See the [timing probe](orders.md#which-order-appeared).
* **Drawing.** A chart number such as `[2]` can be reused after a close. An X on that tag denotes click immunity. Address commands by UID. The live order range follows open buy, sell and protection prices. A trailing TP threshold and pending condition do not independently extend that range. A trade window can still fit the closed path. Compare [recent geometry](market.md#layers) and the [saved trace](reports.md#identity).

## Stop ownership

Separate the enabled indication, the price drawn, the rule the core will test and any conditional order the exchange has accepted. They can change at different times.

### Before the first fill

A remote buy can be [bare](orders.md#dispatch) and still look as if it inherited Manual. For a zero ID, `effective_strat_id` can use the core's current Manual. Hold the wire SL off, general drop level zero, Manual loaded with UseStopLoss on and no local override. With the core switch on, Orders can show SL on. Clear it and the same unfilled row can show off. The order editor consults the same source. With no strategy snapshot and a zero strategy ID on the order, nonzero general levels can supply indications too.

After a buy fill the order's own flags matter. Blindly adding the strategy flag would resurrect a manually disabled stop. Inheritance checks the buy leg, even where SellSet alone establishes a position. A replacement can lose that fill evidence. The synthetic buy for a sale from Assets already has it. A matching local toggle can suppress the inherited indication. A wire change in the opposite direction can displace the toggle.

A price needs its own inputs. For an enabled, unfixed SL on a filled long at 100, a general −3% can yield 97, then a [bare entry on another market](orders.md#what-can-change-without-a-buy) can bring −1% and move it to 99. `armed_unfixed_stop_price` reads the current settings. A settings update can rebuild the row without an order event. The core's `NextStopPrice` also reads the shared percentage, keeping at least a small distance from entry. A fixed 97 survives this change. With a −3% stop on a short, use 100 / 0.97, about 103.09.

A strategy fixing its own stop can preclude that general preview before a fill. An inherited On alone does not create a price with the wire SL disabled. Desktop and phone both gate the drawn SL on `filled`. That flag can already be true during a partial bid. The usual virtual price checks still need a managed exit.

### Matching a later stop to one order

The entry ticket has no worker UID. `StopDesk` captures known market UIDs and the process identity at registration. The feed adds the SDK's known market UIDs at handoff. An order already visible in either set is excluded. A command lost before successful handoff drops its sender. It cannot start a fresh match on a later trade. A successful local handoff starts the **search clock**, separate from [queue admission and settings echoes](orders.md#dispatch).

**A buy without the Orders feed.** The trader sets −3% for this entry. A bare buy first gets the core's shared −3%. The terminal needs the new worker's UID to keep that stop independent of the next buy.

**The terminal accepts a stop it cannot pin.** Turning off Orders in Connections still allows the buy, but suppresses the [lines and rows](runtime.md#rows) that `StopDesk` needs. The host can warn only after the match fails. Another buy with −1% can already have [moved the first stop](#before-the-first-fill). Merely hiding the Orders panel leaves matching intact.

| Intent | Evidence needed | What can remain afterwards |
|---|---|---|
| `Now` | A Manual with local editing allowed, an explicit override for the current [strategy or hook](strategies.md#manual), and a difference from its current stop. Find a new live matching line within 15 seconds. It may still be unfilled. | Sends a fixed price from expected entry or turns SL off. No extra write under `mb_logic`, on equality, for a lost source or when an enable has no usable level. The strategy can still have later stages. |
| `Carry` | A limit close from [Assets](#the-account-view) with one stop price per eligible side. The new line also needs a matching **filled table row** before 15 seconds. | No entry-price or strategy comparison. A fresh unrelated filled worker on the same side can compete. A single absolute price cannot restore separate rules. |
| `AtFill` | A bare order with SL enabled and negative on the wire grid. Find a strategy-free UID within 60 seconds. Once bound, wait for a table row in SellSet, SellAlmostDone or SellFail. | Through a partial BuySet and BuyDone the shared level can change. On a usable entry, `pin_at_fill_step` prices from that entry. A fixed or disabled SL at the decision, a finished worker, or loss of both row and active line ends the wait. The first write attempt consumes it even on failure. |

`wire_stop_loss_pct` clamps to −20…+1 and rounds to tenths. A small nonzero level keeps its sign and at least 0.1 in magnitude. A bare long at 100 with −0.04 can pin 99.90. Zero and positive values request no pin on a bare entry. A [remote pending order](orders.md#a-trigger-is-already-a-worker) skips both follow-ups.

**On a Manual**, a local override of either +1% or −1% against a strategy SL of −5% requests 99 on a long at 100. The editor shows a sign but `stop_price` takes the absolute distance.

**On a bare long, a price can become a percentage by mistake.** Set the shared SL to +1%, with limit and fill at 50. The core tests just below 50 but reports an unfixed `SLLevel` of 50.50. The terminal skips the nonnegative setting. `stop_loss_line_price` sees a level above entry, treats it as 50.5% and shows 24.75. If this is the sole source for a futures [Assets → Order](#two-sides-of-one-close) and Carry succeeds, the replacement gets **24.75 as a fixed stop**.

Exactly 15 seconds of feed queue age can still pass admission in the same Ready interval. Exactly 15 seconds **after handoff** expires Now and Carry. AtFill's 60 seconds limit discovery only. A reconnect to the same process can preserve a wait. Replacement invalidates a pending match by `operation_incarnation`.

After binding, the fill wait is keyed by core and UID and follows row and line lifetime. Closing the host loses local intent. A [Station profile replacement](cores.md#can-renaming-a-change-a-pending-stop-on-b) can also lose it. Check which process hosted a [phone click](channels.md#the-order-was-sent-and-the-answer-was-lost).

### When one click produces two candidates

Matching runs on what has been **published together**. Same core, market and side are necessary. Closed, pending and already claimed lines are excluded. `StopEntry::matches` checks the strategy or eligible hook and the first usable entry price within half a tick. A later move does not replace this first price. For a crossing order, a positive fill can also explain a better first price.

* **Two buys, different prices.** Reverse publication of resting longs at 100 and 90 with −3% overrides. Taking the first available UID could put 97 on the 90 entry instead of 87.30. Match the original price. For crossing limits 101 and 100, a first filled price of 100 can fit both. If the applicable instructions differ, the desk retires conflicting matches and flags the market. Identical intents can be interchanged.
* **One buy, two workers.** Let a [Manual split](orders.md#when-one-click-exceeds-the-preset) create two identical orders at 100 with strategy SL 95 and one local override at 98. Publish only the first eligible UID on the first matching tick. It can receive 98 and the other keeps 95. Publish both together instead. Two candidates for one intent make the match ambiguous. The desk removes the intent, warns and sends neither override. A fall through 98 can therefore produce a different outcome with the same orders.
* **Two hosts.** The exclusion and claim sets belong to one desk. An identical order from another client is indistinguishable on these facts. The desktop loop can show a check-stops warning. A log on Station cannot retract a phone success already returned. Sending an entire initial stop block to avoid matching can change [other fields](#which-fields-travel-together).

### Which fields travel together?

**When did the price acquire its meaning?** Open the Orders menu during BuySet. Wait for SellSet. Cancel still targets the entry. Edit looks up the UID **when the editor opens**, so it now shows the exit price.

Open Edit before the fill instead. On OK a changed price needs the original UID and phase. A mismatch stops the whole submission before SL. Even an untouched input can differ after rounding to eight decimals. With the same numeric price, SL follows the UID across the phase change. Group authority is checked again. When both edits proceed, the price goes first and the stop can fail separately.

| Action | Transmission and consequence |
|---|---|
| Drag SL, carry it or pin at fill | `confirmed_path` permits just SL on a supporting core with a live BuyDone or SellSet and no pending cancel. The core rechecks the phase. Match the reply to worker and operation. Applied, already equal, rejected and unknown have different meanings. A pin attempted in SellFail or SellAlmostDone falls back to the wider section. |
| Edit SL in the form, including an automatic Now override | `update_order_stops_form` rebuilds SL, trailing and TP together. Even a one-field change can overwrite a concurrent edit to a neighbouring field. VStop and working price travel separately. |
| Toggle Off then On | Per-order memory can restore level, fixed mode and spread. Turning off an inherited stop with the wire flag already off may first send an enable so the SDK's unchanged-value suppression will allow the Off. Check both sends. Returning a fixed SL to general needs a strategy or default level or the fixed value can remain. |

A confirmed single move to 99 can precede the snapshot. `StopMoves::latest` overlays the requested price while awaiting a reply and for up to two seconds after confirmation while the mirror catches up. A trailing edit in that interval can then preserve 99. A changed whole-section write retires the tracked move. This local protection cannot coordinate another client's stale copy.

### Fixed prices and trailing percentages

* **Fixed SL.** Buy at 100 with SL 95 and a second strategy stage of −2%. Confirm 99 before its time and price conditions pass. The core can still set 98, loosening protection. Confirm after “Second stop applied” and that worker has spent the stage. With no further adjustments, a bid of 98.50 can activate only the latter stop. Restarting the terminal leaves the worker intact. A restored worker can start the timer again.
* **Liquidation.** On futures, `StopAboveLiq` can tighten even a fixed SL during supervision. With entry 100, long liquidation 96 and a 1% offset, the candidate is the lower of 99.80 and 96.96. A fixed 95 can move to 96.96. A fixed 99 stays. Hedge mode supplies a separate liquidation price per side. The row can display a general liquidation fallback where the core looks for the side's price.
* **Fixed trailing.** It fixes the drawdown percentage from a moving peak. With floating adjustment zero, −3% means 97 from a peak of 100 and 106.70 from 110. The ordinary setting reads the core's trailing drop. The snapshot lacks the peak needed to reconstruct a live draggable TS price. The form edits a percentage. A positive absolute 97 interpreted as a signed percentage could clamp to a drawdown of only 0.05%. An unrelated edit must preserve an existing raw level.
* **Trailing TP.** An enabled `UseTakeProfit` threshold can still hold back activation. The core checks average and last trade as well as the trailing condition. That threshold also influences the allowed drop after activation. Desktop and phone draw it only with a position and trailing enabled. Crossing it does not fill the working sell limit.

### When the stop can sell

**Which price crossed?** For an ordinary long with smoothing off, the bid reaching a fixed stop can suffice. For a short the ask must be strictly higher. A timely average can also cross independently. `LastBidLower` can use a selected bid EMA. `LastAskHigher` does not mirror all those branches. Fast stops can also use successive weighted prices or repeated adverse last-price checks. A chart print alone cannot reconstruct the trigger.

**VStop turned off but the exit fired.** Before a fill the column can inherit `UseBV_SV_Stop`. Afterwards it can show the worker's own book-volume switch off. `CheckStopLoss` separately tests resting volume and executed turnover. The former needs over four seconds and a book update within 30 seconds. The latter can act after one second. Both precede the ordinary SL delay.

For a long three seconds into a 60-second delay, assume enough trades, turnover mode, no reversal and both last trade and smoothed bid above the required profit level. 20,000 bought against 80,000 sold gives 0.25, below a 0.5 trigger. 40,000 against 80,000 gives equality and no such trigger. A later [market sale](#panic) can obscure which rule fired in the [reported reason](research.md#who-decided-to-sell).

**The same take at 97 can be a limit or a conditional order.** Virtual supervision requires the core. Only an accepted exchange order can provide that protection while it is stopped. `CanUseMarketStop` takes a Manual's strategy flag or a UDP strategy's request flag. A bare request flag alone is insufficient. Venue and shared Stop Market permission also matter.

Take a Binance USDT-M long filled at 100, Manual TP +2%, exchange stop −3%, SellDelay two seconds, no hook or Join. The worker prices the exit **before** the pause. `NeedUseMarketStop` checks permission **again** at submission.

The same PC can change that permission. Untick Stop Market locally while the core still permits it. A Manual entry uses the strategy flag and skips group exit sync. A later [bare entry](orders.md#dispatch) on a different coin can send the new shared setting while the first exit waits.

| When the shared switch turns off | First request on the original long |
|---|---|
| Before pricing | LIMIT at 102. |
| After pricing, during the pause | LIMIT at 97. A bid at 100 can fill it immediately, before any decline. |
| After submission | A STOP has gone out with trigger 97 and a separate limit. No second take at 102 was placed. |

**The middle case breaks the stop's purpose.** The order loses its trigger but keeps the trigger price. The [phone Take](channels.md#phone-chart) can show 97 for both the last two rows. Moving the conditional exit above last to 102 can replace it with a plain limit and remove the exchange stop. Moving virtual SL edits the worker separately.

A refusal on Binance Futures can also lead to a plain limit. An immediate-trigger refusal can keep 97. A stop-count refusal with average 100 can produce 101. Even a successful trigger still needs bids at the limit or better.

## Scope

### Cancel which orders?

| Trader action | How markets are chosen | What can escape or be included |
|---|---|---|
| Cancel Buy on one coin | The [window or pointer](workspace.md#one-pointer-three-decisions) names the core and market directly. | No table row is needed to name that market. A [buy still waiting in the client settings queue](orders.md#why-a-later-cancel-can-run-first) has no worker to target. |
| Cancel all buys on one core or every core | `cancel_all_buys_for_core` takes distinct markets with unfinished rows before the Real/Emu filter. The fleet shortcut starts with Ready cores. | A new line ahead of its first row can leave a market out. An existing exit alone puts that market in. Count market requests separately from attempts to withdraw individual orders. |
| Telegram Cancel Buys | `pending_buy_markets` takes only unfinished None or BuySet rows. One of each on BTC means a count of two and one BTC request. | The count keeps duplicates. Dispatch uses distinct sorted markets. Failure to enqueue stops the sequence after any earlier markets already sent. |
| WatchDog Cancel Buys | The command omits the account ID used for removing a watcher. The core flags all its watching controllers for manual cancellation. | A second account can lose the seven still bidding and keep three already filled. Manual cancellation acts on known orders even with automatic checks disabled. Loss-of-ping protection has its own delayed exchange reconciliation. |
| Exchange Entries in core settings | A supporting core creates an engine and `TryCancelAllBuys` reads open exchange orders, independent of local table rows. | On Binance Futures and Bybit, `NotSellOrder` spares a source-1 order with an ID beginning with S. SELL alone can open a short. An exit lacking the expected identifying marks can pass the entry filter. |

The first three routes converge on `cancel_market_buys`. It takes a **new SDK snapshot** for each chosen market, admits None and BuySet on both sides, and skips pending cancellations. An already counted entry can disappear and a new one can qualify. A failure on one UID here is logged and the loop can try the next. This differs from failure to enqueue a market in Telegram. Neither the desktop count nor the chat answer proves exchange acceptance.

### Which symbol reaches Cancel All?

**Cancel All can withdraw real orders even with Emulator on.** The button in core settings calls `account().cancel_all_orders()` without a symbol. The core's `TEngineWorker` uses its own exchange engine, independent of the engine selected for a simulated entry.

On Binance Futures and Bybit the actual request uses **one symbol**, without filtering by worker, entry or owner. A temporary market override takes priority. Otherwise the engine's current market matters.

Assume a long position, a take and another bid on both BTC and ETH.

1. Fetch BTC candles on this core. Then request ETH candles. A [cache hit or a different provider](market.md#when-a-candle-request-changes-cancel-all) can leave BTC selected. A fetch by this core selects ETH even if it fails.
2. With no intervening selection send Cancel All. A second terminal using the same engine could otherwise have changed the target.
3. A successful request can remove both bid and take on the chosen symbol, leaving the long open. The other bid can still add exposure.

An acknowledgement or identical chart cannot establish which position kept its take. Reconcile **both** markets, including other clients' orders. A [position close](#two-sides-of-one-close) also calls CancelAllOrders, but on a worker engine already assigned its market.

### Moving a price or a group

**Take at 102.** A [phone drag](channels.md#dragging-and-tapping-at-the-same-price) targets a UID. A partially filled bid no longer qualifies as an untouched Buy. Tapping Take sends a market, price and ordered choices, exits before entries. `first_move_with_orders` examines a later SDK snapshot and picks the first movable group. Click-immune rows are excluded.

* With two eligible long exits at 104 and 106, a parallel move can place the lower at 102 and the other at 104. The shift is additive. If that phase disappears after selection, the SDK check does not start over on the other phase.
* With no movable exit and only the partially filled bid at 100, **the same tap can buy more**. A cancel and replace can deduct what was spent and recalculate the remainder at 102. Asks through 102 can fill it. Making the only take immune can expose this fallback.
* Percentage shortcuts follow another route. With market 100, Shift Buy Up by 1% moves a long bid at 99 toward 99.99 and a short entry at 101 down to 100. Shift Sell Up multiplies both exits by 1.01. These moves include click-immune orders. In Panic a price edit can also move the allowed-drop boundary.

**Hedge side.** Start with an unfilled short first, then two live, non-immune real long takes on the same market. Reverse the row order and then add a short take.

| Action | Which evidence wins? |
|---|---|
| Move to a price, both sides allowed | `market_position_short` reads the first matching market row. It breaks a tie when the requested phase has movable orders on **both** sides. With only long exits the unfilled short cannot redirect the sell move. With a short take too, row order can matter. |
| Join by hotkey | `join_side` counts unfinished, non-immune real SellSet rows. Two longs and a single short still give long. Two qualifying sides or neither gives no side. The line menu instead captures the chosen side and rechecks workspace authority. |
| Join on the phone | The position view starts with a side hint and can switch if that side has no filled quantity. `chart_join` requires the side sent from the page to equal the current unique eligible pair. A stale SHORT page cannot authorise a newly eligible LONG pair. |
| Draw a sell zone | `sells_to_zone` sends Both. The futures core picks **one** side. With both available, last 100 and zone 98…102, equal distances favour long. Change the lower edge to 97 and short wins. With no short exits, long remains eligible. One exit gets the midpoint. Several are spaced across the interval in worker order. |

### Panic

**The chart button** carries the core and market it was drawn for. After Auto switches to B, `dispatch_market_action` refuses a stale button for A. Once redrawn for B, the same spot can toggle B. Two clicks straddling the switch and redraw can reach two cores. The button has no debounce.

**A key** uses [hover or window fallback](workspace.md#one-pointer-three-decisions). A mouse binding in the group window takes that route at dispatch. In a detached window it carries the pane captured at the click. Click ETH beside a BTC anchor and the binding acts on ETH.

Keys and mouse bindings share `panic_sell_hotkey`. Held key repeats are suppressed. A new press less than 500 ms later is absorbed only for the **same core and market**. Accepted and absorbed presses restart that interval. A refused command leaves an immediate retry possible.

**Leave a detached numbered chart on A and select B in Auto.** The button checks the group and refuses A. The [key over that chart](workspace.md#one-pointer-three-decisions) and a bound click can still address A. They have a market but lack the button's Auto check. This discrepancy arises before the same market toggle. The host can show a local override until the snapshot agrees or three seconds pass.

One automatic panic and another quiet take can turn a market toggle into **Off for the whole market**. For an automatically triggered worker the SDK can also request disabling SL, trailing and VStop.

Dragging a take first tries to turn off Panic on that UID without that sequence of stop edits. A remaining trigger can reactivate it. If sending Off itself fails locally, the desktop drag still tries to move the price. The phone's Take drag returns early. Neither pair of commands is atomic. Compare [chat, phone and fleet controls](channels.md#one-panic-label-three-targets). Desktop `PanicSellOne` requests a [position close](#two-sides-of-one-close) by market without a worker UID.

**What actually sells?** In the ordinary repricing path `TestPanicSell` considers the market, spread and allowed drop after the replacement interval. A small remaining lot or isolated-position liquidation limit can prevent the intended price change. A sharp drop can leave the existing take working while the trader sees Panic armed.

With a supporting engine and strategy `UseMarketOrder`, the worker first cancels and checks the limit. If all three sold during cancellation, no market order is needed. If two sold, only one remains for market sale.

A failed withdrawal can return to repricing. A rejected market sale or a closed one with a material remainder can fall back to a limit at the last trade, then a tick away. Failure of both attempts can leave SellFail. A still-open market order without confirmed completion does not justify another market submission. A manual Panic can acquire the [reported reason](research.md#who-decided-to-sell) “StopLoss Market Sell”.

### Joining exits

Manual Join sends a market and side. The core chooses the participants again. `CheckJoinable` requires active matching sells, excludes emulated workers, click immunity, SafeGuard and OneOrderPerMarket. A join already collecting remainders can block another. Manual Join needs two eligible exits. An automatic join adding a fresh buy can begin with one.

**Why can Join cancel three takes when the hotkey counted two?** Two longs marked real can enable [the shortcut](#moving-a-price-or-a-group). A third real worker can be labelled simulated after [Manual hands over to a hook](orders.md#which-account-was-live). For join key zero the core checks the worker's original mode. That third take can participate too. A positive join key also checks the strategy’s emulation setting.

* **Quantity.** Joining takes for three and seven coins while two sell during cancellation leaves eight to cover. Reconcile all old exits first. Below the minimum no replacement may follow. On Binance spot and futures even equality with the maximum quantity can route to [splitting](#splitting-one-take-or-the-position). `StartJoinedSell` also requires paid mode. Losing eligibility at that step can leave both old takes cancelled.
* **Price.** Assume two longs at 100, ask and combined entry both 100, no exchange stop or strategy correction. Nine coins have a take at 101 and one at 109. `JS_FixProfit` averages the +1% and +9% targets with equal weight **before** cancellation. Even if all nine sell meanwhile the remaining coin can get 105. `JS_FixPrice` keeps 109. A higher ask can lift a normal long exit. A qualifying strategy with JoinPriceFixed can then set its own effective target.
* **Owner.** Manual Join uses key zero. The core's current Manual can take over the replacement even when both remote entries were bare. The earlier [NoManualStrategy write](orders.md#what-can-change-without-a-buy) can remove that choice. A positive join key without an external manager resolves by strategy order, first active then checked. The report can name only A while B remains a participant. A single 6 USD loss can enter **both** sessions in full. Starting from zero B can cross a −5 limit and [pause its next entry](strategies.md#session-limits).
* **Protection.** For two plain real longs with fixed SLs 95 and 99, no strategy, Manual off and no split, `StoreDeltas` can retain the **first eligible** fixed stop, say 95. This need not be the first row on screen. With a strategy on the replacement its fixed-stop setting matters too. [Assets → Order](#the-account-view) instead requests 99 whichever row appeared first. At 98.50 the second position can start selling while the first stays put.

### Splitting one take or the position

A menu captures the UID and rechecks workspace permission. The hover shortcut looks for a live sell line at invocation. A market split needs exactly one SellSet in the SDK snapshot. The market selector counts even simulated rows, while `CancelOneSellToSplit` requires a real worker. With one real take and one simulated one, a market split can decline even though the targeted real split can proceed.

Splitting a take uses what remains after cancellation. Splitting a position starts from account quantity. `PlaceSellPieces` uses minimum quantity and step, so a requested part count alone cannot predict the pieces. For a simple long take with seven units remaining at 105, ask 100, minimum and step both one, an ordinary three-way split can start two, two and three at 105, 105.105 and 105.21 before price rounding. The position route can add a take percentage to its own basis. A split forced by the maximum has another sizing rule.

### When a sale removes another entry

A completed sale can withdraw bids before the report is updated. `CancelBuyOnSellFill` first tries active BuySet workers on that market. This can include a real manual bid after a [simulated sale](orders.md#which-account-was-live). If that option is off **or finds none**, strategy `CancelBuyAfterSell` can still cancel its own entries and those sharing its positive join key, including waiting workers already carrying those strategies.

Enable both. Keep a strategy-owned waiting trigger on this market. With no live bids, the general branch finds none and the strategy branch can cancel the trigger. Add an unrelated live bid. The general branch can now cancel the bid, report success and skip the strategy branch, leaving the trigger able to fire. A [remote pending candidate](orders.md#a-trigger-is-already-a-worker) still held aside lacks the attached strategy for this test.

A bid can also disappear **before** a successful sale. On Binance Futures, a margin or position-limit error placing the exit can first request cancellation of local BuySet workers via `CancelExcessBuys`. Repeated eligible errors can reach `TryCancelAllOtherBuys`, which inspects open exchange orders on that symbol. Follow the [entry classification](#cancel-which-orders) before attributing a disappearance to the trader's Cancel button.

## The account view

Assets starts from the account. A sell badge, an open-order count, the row quantity, the amount available for a sale and the transfer wallet have separate sources.

* `collect_order_marks` tracks unfinished SellSet and SellAlmostDone badges by **core and coin**. Spot counts use the same key. Position counts use core and **market**. Two contracts with the same coin can therefore share a badge while their counts differ. Neither identifies a particular take. [A scope change during rebuilding](workspace.md#when-removing-one-core-adds-another) can also produce a balance without its badge.
* A wallet with ten coins, seven reserved, can show Quantity ten and Free three. `SpotAmount` retains the free amount and whether it came from a market row or a wallet. An unresolved wallet holding can remain visible without a tradable market. Zero free disables Market Sell. Order may still open an existing worker.
* New spot orders and confirmed closes recheck the original process and, in a group, effective scope. Global Assets uses its own authority. An online core without confirmed running state can require a Start warning. If the warning was absent and the core has since stopped, confirmation can refuse. A scope change does not redirect a sale from A to B.

### Which price opens the spot dialog?

`live_order_on_market` prefers the last matching row in an executed phase, then the last matching row of any phase. This is table iteration order. A matching unfilled buy can therefore open its editor instead of starting a sale. Only with no match does Order offer a new limit sell.

Assume last 100, core main TP 2%, active S3 at 5%. The fresh dialog can show **102**. `open_spot_order` seeds from the latest price and the core's retained **main** percentage, with zero as the missing-settings fallback. The highlighted desktop S3 could price a [new resting buy's take](orders.md#when-is-the-take-priced) at 105. A bare order on another coin can synchronise a different main TP before this dialog opens.

Once open, an updated current-price label does not rewrite the editable price. The trader can enter a valid price even if there was no seed.

Market Sell freezes the proposed free quantity but obtains the latest price again at confirmation. At last 100 it builds a limit at 80. If last drops to 90 before confirmation it can send 72. Bids below the limit can leave coins unsold. A new token sale goes straight to an exit. With no explicit strategy it can inherit the core's current Manual, affected by the earlier [shared switch](orders.md#dispatch).

**Which balance wins?** Start with three free. If availability falls to two, confirmation rejects three. If it rises to four, the proposed three remain three. Max in the editable order dialog can reload the amount. A market row arriving after opening from the wallet takes priority. A sale opened from a market row that has since vanished gets zero availability even if a wallet still shows three. A wallet-origin sale can fall back to that wallet when no matching row exists. Compare a [transfer](#wallets-and-transfers), whose confirmation checks different facts.

### Two sides of one close

On futures both Order and Market Sell address the market. The confirmation can show approximate quantities for both hedge sides. `DoClosePosition` reads the current position at execution and applies a minimum on each side. A separate limit-close mode subtracts existing orders and is outside this route. For ordinary Binance Futures limits at ask 100, Order can put a long exit at 102 or a short exit near 98.04. Market Sell uses 96 or 100 / 0.96. Bids below 96 can leave a long open.

**A hidden stop can protect a real position.** Only Order requests the [Carry](#matching-a-later-stop-to-one-order) follow-up. At dispatch `position_stops_to_carry` scans filled, unfinished, non-pending rows with enabled positive stops, including simulation. It keeps the highest long price and the lowest short price. A real long of three at SL 95 and a hidden simulated long at SL 99 can give **three real coins and a stop of 99** if the replacement is the only eligible new exit and the write succeeds.

A simulated row can disappear after the click. Market Sell requests no transfer. An [agent's limit close](channels.md#what-did-approval-authorize) sends the same close as Assets but omits the follow-up that carries the stop. Even with two real rows, [Join](#joining-exits) can select 95.

A hedge account can start a worker for **each** side even from one row. Each worker takes its size before trying to free the position. `StartSellOrder` proceeds without requiring successful cancellation. On Binance Futures and Bybit cancellation can affect orders across the symbol, including another bot's entries. For Binance Futures with long three and short two above minimum, no fills and successful requests, compare these sequences.

| Processing order | Orders left at ask 100 after Order |
|---|---|
| Both cancellations, then both placements | SELL three at 102 and BUY two near 98.04 |
| Long cancels and places SELL, short cancels and places BUY | Only BUY. The long remains open. |
| Short cancels and places BUY, long cancels and places SELL | Only SELL. The short remains open. |

A worker seeing its exit cancelled with the full remainder can end and take its virtual protection with it. A fill before the other cancellation also removes an exit but changes the position. A missing line cannot distinguish them.

**Another coin can start trading.** Manual sale, close, Move All and Join can trigger [general Start](cores.md#what-did-start-start) after the initial core checks but before the operation succeeds. With detection enabled and a MoonShot still active, another market can receive an entry even if this sale fails. Compare [explicit strategy Stop](strategies.md#checked-running-and-allowed-to-trade) and a running core with detection off.

### Wallets and transfers

**Which account?** In Auto a selected core owns the wallet. Overview has a separate local pick with first-eligible fallback. Classic retains its wallet choice. Global Assets uses its retained choice only if still in the query. A [group filter](workspace.md#scope) and a wallet choice do different jobs. Two connections to one account can contribute separate position rows while [wallet totals](cores.md#one-wallet-two-connections) deduplicate by account and balance scope. A hidden enabled connection of unknown identity can prevent classifying funds as outside trading.

**What did the trader confirm?** The drag captures core, process, asset, source and free amount. Drop adds the destination. A wallet-cache rebuild changing host or process advances `wallet_revision`. A → B → A can invalidate the draft even with the original label restored. A changed balance on the same host does not by itself advance that revision.

`confirm_transfer` checks wallet authority, process and a finite positive entered amount. Unlike a spot sale it does not compare that amount with a fresh free balance. A Ready check and [feed admission](runtime.md#feed) still precede the request.

**Where did the money land?** Ordinary Binance USDⓈ-M ↔ COIN-M can use two transfers through spot. Failure on the first can leave funds at source. Failure on the second can leave them on spot. The Portfolio Margin override admits only spot ↔ futures. Reconcile all relevant wallets before repeating. Successful SDK submission can request a wallet refresh before the final exchange result. Immediate submission failure skips that follow-up. A new Futures answer cannot date Spot.

**Which refresh is owed?** Initial Assets requests use the [pre-pruning list](workspace.md#when-removing-one-core-adds-another). `wallet_request_due` tracks an accepted enqueue for each Ready process and connection epoch. A refused enqueue can retry. An empty list alone does not force polling. Explicit refresh asks for transfer assets and balances. [Balance reconciliation](cores.md#did-the-core-ask-the-exchange) has separate triggers and clocks for those two requests.

**Which coins count?** A positive dust slider filters spot display, wallet rows and displayed sums. For a futures position the positive setting invokes a minimum-lot test independent of the numeric spot threshold. At zero, smaller positions can remain visible. Keeping the prefilter count distinguishes “0 of 3” from a missing section. Binance dust conversion to BNB sends no list of visible coins. The core requests eligible assets. A hidden coin can still convert.

A leverage change names a market while hedge mode addresses the core. A successful command need not arrive with the [next order's limits](orders.md#price-and-size).

**Which rate?** A market row can use a reported quote rate while an account total takes a USD stablecoin at par. At 0.99, 100 USDC can contribute 99 and 100 respectively. A blank quote gives the row a rate of one. For a non-stable base the account can prefer a direct USDT pair. Sharing one rate because the two usually agree changes these cases.
