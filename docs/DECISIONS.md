# MoonTerminal decision map

[Change](#start-from-a-change) · [Trader's action](#follow-a-request) · [Symptom](#start-from-the-symptom) · [How to extend the map](#experimental-method)

**What else changes if we do this?** Pick a route below. Follow it until you can predict what the trader can still do, what can still fill and where the effect stops.

[Product names](PRODUCT_MAP.md) · [Components](ARCHITECTURE.md)

**Example — fewer requests for candles.** Two terminals share one core. One opens ETH after BTC. The other presses Cancel All in core settings. On Binance Futures and Bybit that command can use the engine's last selected market. A cache hit can leave BTC selected. A miss can select ETH before the fetch succeeds. Identical charts, different positions left without their takes.

[The command names no coin](decisions/exits.md#which-symbol-reaches-cancel-all). The link requires the [same engine](decisions/market.md#when-a-candle-request-changes-cancel-all) with no intervening selection or override. A [chart provider on another core](decisions/market.md#provider) breaks it. The scope of cancellation depends on an unrelated read. This is a defect in how the target is chosen.

## Start from a change

[Workspace](decisions/workspace.md) · [Market data](decisions/market.md) · [Entries](decisions/orders.md) · [Exits](decisions/exits.md) · [Strategies](decisions/strategies.md) · [Reports](decisions/reports.md) · [Replay and tuning](decisions/research.md) · [Cores](decisions/cores.md) · [Runtime](decisions/runtime.md) · [Telegram and agents](decisions/channels.md)

### Display, filters and controls

| You're changing | Follow this consequence |
|---|---|
| Window preset, Lite, visible buttons | [Hiding a slot](decisions/workspace.md#when-hiding-a-button-changes-the-next-order) can change the selected size and take. Restoring the layout can leave the [next order](decisions/orders.md#target) different. |
| Hiding depth or saving chart space | What protects a [double-click on a preview](decisions/market.md#where-a-gesture-lands)? The [New Long key](decisions/orders.md#which-price-did-the-pointer-choose) can still trade there. |
| Active core, chart tabs, window focus | [Commands and books](decisions/workspace.md#one-pointer-three-decisions) can follow different charts. Carry the selected account through [sizing](decisions/orders.md#price-and-size) and [exit commands](decisions/exits.md#scope). |
| Adding a chart to a preset | [Which panel receives the change?](decisions/workspace.md#how-many-main-charts-can-take-a-command) A button, a key and a close request can have different recipients. |
| Coin menu or blacklist | [Where the menu opened](decisions/workspace.md#which-cores-does-the-coin-menu-reach) matters. A [Report filter](decisions/reports.md#from-a-report-row-to-main) can hide a core without excluding it from a ban. Check [Undo](decisions/strategies.md#what-undo-can-remove). |
| Filtering the list of cores | [An empty set](decisions/workspace.md#when-removing-one-core-adds-another) can mean no matches or All. It affects [wallets](decisions/exits.md#wallets-and-transfers), [fleet Start](decisions/cores.md#what-did-start-start) and [writes from Analytics](decisions/research.md#which-change-reaches-each-target) differently. |
| Restoring a saved layout or settings | [Which state was durable?](decisions/workspace.md#restore) A dock can be restored while a [connection](decisions/cores.md#save) has different settings. Check the next command after [shutdown](decisions/runtime.md#shutdown). |
| A new sort, cache or redraw condition | [Which change wakes the reader?](decisions/runtime.md#wake-and-fan-out) A first fill, a changed caption or a closed neighbour can require [a new frame](decisions/market.md#layers) with no new market tick. |
| Reusing a drawing or an alert ID | [Moving a line](decisions/market.md#can-moving-a-line-trigger-it) through a stationary price and creating it there can produce different signals. Follow [the detect](decisions/market.md#one-detect-several-decisions) through [delivery](decisions/channels.md#why-a-card-can-be-absent). |

### Market, orders and automation

| You're changing | Follow this consequence |
|---|---|
| Coin matching, venue or connection order | [Which contract survives a switch?](decisions/workspace.md#when-the-same-coin-changes-contract) Check [quote and book](decisions/market.md#which-book), [order units](decisions/orders.md#price-and-size) and [whether two cores share a wallet](decisions/cores.md#one-wallet-two-connections). |
| Reducing traffic on a connection | [Turning off Strategies](decisions/strategies.md#when-the-pinned-manual-disappears) can leave a selected Manual in use until relaunch. With Orders off, a buy can still go out while the terminal cannot [pin its stop](decisions/exits.md#matching-a-later-stop-to-one-order). |
| Subscriptions, history requests or a cache hit | [Who still needs the market?](decisions/market.md#who-still-wants-the-market) A different fetch can even change [Cancel All](decisions/market.md#when-a-candle-request-changes-cancel-all). |
| Sorting, merging or replaying trades | An older, higher trade arriving last can move the [entry limit](decisions/market.md#which-price-is-last) without advancing the [phone chart](decisions/channels.md#phone-chart). Check [what was recorded](decisions/research.md#coverage) too. |
| Strategy identity, copy, restore or reorder | [An old exit can meet a restored ID](decisions/strategies.md#an-old-exit-and-a-restored-id). Follow both participants in a [Join](decisions/exits.md#joining-exits) to the next [session limit](decisions/strategies.md#session-limits) and [report](decisions/reports.md#identity). |
| Formatting or editing prices | [Rounding an untouched field](decisions/exits.md#which-fields-travel-together) can block an SL edit after a fill. [Repricing a partial entry](decisions/exits.md#a-command-in-flight) can increase the remaining quantity. |
| Editing a running strategy | [Switching sizing units](decisions/strategies.md#the-order-already-on-the-book) can displace a working entry. Who sent the edit determines [how long it can wait](decisions/runtime.md#feed). |
| Order of commands or settings echoes | [Cancel Buy can overtake Place](decisions/orders.md#why-a-later-cancel-can-run-first). Acknowledging the cancellation can still leave a fresh bid on the exchange. |
| An apparently redundant write before entry | [Clearing Manual](decisions/orders.md#what-can-change-without-a-buy) can leave this buy unchanged and change [what manages the combined exit](decisions/exits.md#joining-exits) or [the next sale from Assets](decisions/exits.md#the-account-view). |
| Order size, conversion or split | One click can produce [multiple workers](decisions/orders.md#when-one-click-exceeds-the-preset). Which can the terminal [match to the stop](decisions/exits.md#matching-a-later-stop-to-one-order)? |
| Row order, fill flag or lookup by UID | [Partial fills](decisions/exits.md#phase) leave two live quantities. A [phone tap](decisions/channels.md#dragging-and-tapping-at-the-same-price), a drag and a [hedge-side Join](decisions/exits.md#moving-a-price-or-a-group) answer different questions. |
| Emulation or hiding simulated trades | [Which engine placed the order?](decisions/orders.md#which-account-was-live) Check [Cancel All](decisions/exits.md#which-symbol-reaches-cancel-all), [real exposure](decisions/exits.md#the-account-view), [Panic](decisions/exits.md#panic) and [who can enter next](decisions/strategies.md#session-limits). |

### Persistence, services and analysis

| You're changing | Follow this consequence |
|---|---|
| Queueing, retry or batching | Waiting for disk could [delay Cancel](decisions/runtime.md#can-a-history-change-leave-a-live-entry-on-the-exchange). Silently skipping a page could move the [checkpoint](decisions/reports.md#recovery) past a trade needed in a [move](decisions/cores.md#move-with-history). |
| Reconnect, rename, update or move | Distinguish [process from connection](decisions/cores.md#what-came-back). [Renaming A on Station](decisions/cores.md#can-renaming-a-change-a-pending-stop-on-b) can affect a [pending stop on B](decisions/channels.md#the-order-was-sent-and-the-answer-was-lost). |
| Disabling a connection | [Station](decisions/runtime.md#can-an-offline-core-keep-the-disk-full) waits for each configured session to list trades. [Desktop cleanup](decisions/research.md#which-tapes-survive-cleanup) can protect more markets after a core disappears. |
| Tuner eligibility or saved settings | [A parameter left unlocked](decisions/research.md#when-a-checkbox-changes-the-sample) can disqualify a trade even for the baseline. [Requiring more prints after close](decisions/cores.md#when-a-tuner-edit-changes-recording-on-station) can change how long Station records. |
| Skipping a read when arrows are hidden | [Choosing the history cores](decisions/market.md#which-price-values-the-position) still affects session profit in the caption. |
| A read-only deal view | [Opening one trade](decisions/reports.md#how-opening-one-trade-changes-another-replay) can [compete with a download](decisions/runtime.md#when-a-deal-window-competes-with-a-download), add prints to shared storage and change [another replay](decisions/research.md#where-a-gap-matters). |
| Deleting a strategy or forgetting its history | [Which closes disappear?](decisions/reports.md#why-deleted-history-can-return) Surviving records can lose their [claim on price history](decisions/research.md#which-tapes-survive-cleanup). |
| Sale reason, retention or cleanup | The [reason recorded](decisions/research.md#who-decided-to-sell) can change [which tapes survive](decisions/research.md#which-tapes-survive-cleanup), the [sample](decisions/research.md#sample) and the [settings sent back](decisions/research.md#apply). |
| Time, totals or cache invalidation | [The highest ID can stay put](decisions/reports.md#same-last-record-three-results) while a [day closes](decisions/reports.md#time), a [strategy version](decisions/strategies.md#history) gains a loss or [another row changes valuation](decisions/reports.md#when-another-trade-changes-a-liquidation). |
| Chat permissions, service owner or caller identity | [Who answers?](decisions/channels.md#ownership) Follow [queued delivery](decisions/channels.md#decided-queued-received), the [scope of a read](decisions/channels.md#which-state-was-read) and [what a confirmed action can still do](decisions/channels.md#what-did-approval-authorize). |

## Follow a request

| What did the trader ask for? | Decisions along the way |
|---|---|
| Open here at this price | [Window and pointer](decisions/workspace.md#scope) → [price source](decisions/market.md#provider) → [terms](decisions/orders.md#price-and-size) → [dispatch](decisions/orders.md#dispatch) |
| Protect the entry, even if it waits | [Manual or hook](decisions/strategies.md#manual) → [planned vs fill-based take](decisions/orders.md#who-sets-the-exit) → [pending trigger](decisions/orders.md#a-trigger-is-already-a-worker) → [stop ownership](decisions/exits.md#stop-ownership) |
| Cancel, move, join or close | [Worker phase](decisions/exits.md#phase) → [scope](decisions/exits.md#scope) → [account exposure](decisions/exits.md#the-account-view) → [observed fills](decisions/reports.md#what-filled) |
| Copy strategies and start the selection | [Identity](decisions/strategies.md#copy-or-move) → [checks and runtime](decisions/strategies.md#checked-running-and-allowed-to-trade) → [signal](decisions/strategies.md#a-signal-without-an-order) → [working order](decisions/strategies.md#the-order-already-on-the-book) |
| Reconcile yesterday's profit | [Replica](decisions/reports.md#recovery) → [eligible rows](decisions/reports.md#which-trades-count) → [clock](decisions/reports.md#time) → [units](decisions/reports.md#money) → [publication](decisions/runtime.md#publication) |
| Try a wider stop, then use it live | [Recorded trade](decisions/reports.md#picture) → [verification](decisions/research.md#evidence) → [gaps](decisions/research.md#where-a-gap-matters) → [holdout](decisions/research.md#training-and-holdout) → [write](decisions/research.md#apply) |
| Restore a profile on another machine | [Import](decisions/workspace.md#import-and-edit) → [ownership](decisions/cores.md#identity) → [recovery](decisions/workspace.md#restore) → [next order](decisions/orders.md#target) |
| Replace a core without losing trades | [Identity](decisions/cores.md#identity) → [stop and copy](decisions/cores.md#move-with-history) → [return](decisions/cores.md#readiness) → [Station mapping](decisions/cores.md#station) |
| Move Telegram to the VPS and trade from the phone | [Handover](decisions/channels.md#moving-the-bot-and-bringing-it-back) → [available data](decisions/cores.md#what-arrives-on-another-computer) → [phone command](decisions/channels.md#phone-chart) → [what appeared](decisions/runtime.md#rows) |

## Start from the symptom

| What the trader sees | What would distinguish the explanations? |
|---|---|
| Right coin, wrong account | Separate [quote provider](decisions/market.md#provider), [recipient of the action](decisions/workspace.md#scope) and [owner of the line](decisions/exits.md#a-command-in-flight). After a move, who owns the [phone tab’s saved number](decisions/channels.md#phone-chart)? |
| Panic Sell affected another chart | Was it a [button or a binding](decisions/exits.md#panic)? Did the [target change](decisions/workspace.md#one-pointer-three-decisions) between presses? |
| Another core banned the same coin | Trace [the menu's target set](decisions/workspace.md#which-cores-does-the-coin-menu-reach) from the control that opened it. |
| The same position shows two profits | Separate the [valuation price](decisions/market.md#which-price-values-the-position) from the [quantity](decisions/exits.md#phase) used by each reader. |
| A BUY is 30% filled but profit uses the whole amount | Compare [worker phase and quantity basis](decisions/exits.md#phase) with [what the phone received](decisions/channels.md#whose-line-and-whose-money). |
| The phone shows a profit on a losing position | Does [the percentage](decisions/channels.md#whose-line-and-whose-money) cover the same orders as the size? For daily totals compare [whose midnight](decisions/channels.md#same-trade-different-clocks) starts the day. |
| The phone opened a trade for my cancelled bid | A [buy leg's closing timestamp](decisions/channels.md#when-the-order-disappears) can survive cancellation without an execution. |
| I tapped Take and bought more | Was the gesture aimed at a [specific order or a market](decisions/channels.md#dragging-and-tapping-at-the-same-price)? What [could move](decisions/exits.md#moving-a-price-or-a-group) at dispatch? |
| A limit appeared after cancellation | Which [worker or market](decisions/exits.md#cancel-which-orders) did the action address? What was [still waiting for settings](decisions/orders.md#why-a-later-cancel-can-run-first)? |
| Stop late, absent or at a different price | Distinguish [waiting for a UID](decisions/exits.md#matching-a-later-stop-to-one-order), waiting for a fill and [another settings writer](decisions/strategies.md#writes). |
| Cancel was slow | Separate [command age](decisions/runtime.md#feed), [line retirement](decisions/exits.md#when-a-line-outlives-a-row) and [the presented frame](decisions/runtime.md#which-changes-deserve-a-frame). |
| A sale withdrew one bid and spared a pending order | Follow [the first cancellation that succeeded](decisions/exits.md#when-a-sale-removes-another-entry). |
| The bid is gone but a sale followed | A [trigger from another strategy](decisions/strategies.md#when-an-unfilled-bid-can-sell-another-position) can outlive the bid. Check [how the sale was attributed](decisions/research.md#who-decided-to-sell). |
| More strategies started than I could see | Which [selection survived](decisions/strategies.md#checked-running-and-allowed-to-trade)? Did the button [include hidden cores](decisions/cores.md#what-did-start-start)? |
| Sound but no card or entry | Distinguish [approach](decisions/runtime.md#why-did-an-eth-bid-sound-when-btc-changed), [fill](decisions/runtime.md#why-did-a-fill-sound-before-the-row-changed) and [detect](decisions/market.md#one-detect-several-decisions). A detect can reach [different screens](decisions/market.md#one-signal-on-the-desktop-and-phone) without [permission to trade](decisions/strategies.md#a-signal-without-an-order). |
| Next signal never got a chart | Did a refused buy [pin the previous chart](decisions/workspace.md#can-the-next-signal-evict-my-chart)? |
| A chart repaints or a neighbour disappears | Compare [wakes, draws and timed work](decisions/runtime.md#is-the-panel-doing-the-work) with [the actual drawing area](decisions/market.md#canvas). |
| Saved values came back after restart | Was the edit [live or in a draft](decisions/workspace.md#where-a-draft-stops-being-private)? Which [file pair](decisions/cores.md#save) could be recovered? |
| Restored the same cores, got a different report | Did [clearing Profit Monitor](decisions/workspace.md#what-does-clearing-profit-monitor-restore) also release a strategy filter? |
| Unchecking a strategy changed past profit | Follow [the filter applied now](decisions/reports.md#which-strategies-count-today) back to the [strategy at entry](decisions/strategies.md#history). |
| Deleted history returned | Check [who can resupply rows](decisions/reports.md#why-deleted-history-can-return) and [whose ID they carry](decisions/cores.md#identity). |
| I can see a trade in Report but cannot open it | Does the [trade window](decisions/reports.md#from-a-report-row-to-main) use the same UTC offset as Report for that day? |
| Totals changed without a new trade | Compare [an older open record](decisions/reports.md#same-last-record-three-results), [valuation](decisions/reports.md#money) and [a date boundary](decisions/reports.md#time). |
| Replay missed a stop I see on the chart | Compare [ticker and print times](decisions/market.md#what-price-did-the-stop-see) with the [orders and fills we observed](decisions/reports.md#what-filled). |
| Verification agrees with a stop but replay reports profit | A [touch of a resting take](decisions/research.md#did-the-model-reproduce-the-original) can end a simulation early. |
| Replay sold above my limit | Was the order [already through the market on arrival](decisions/research.md#what-the-exit-needs-from-before-the-fill)? Did the [recording cover the wait](decisions/research.md#coverage)? |
| Adding a strategy removed a run | [How each venue picks its strategies](decisions/research.md#why-adding-a-strategy-can-remove-a-run) also determines which fees apply. |
| Changed only the exit, got a new entry in Backtest | Did [both sides of Count](decisions/research.md#what-count-can-reuse) use the same [market observations](decisions/research.md#what-did-the-model-know-then)? |
| Same tapes, different Backtest search | [Jobs and samples](decisions/research.md#sample) grow differently. The [estimate can change the algorithm](decisions/research.md#how-much-work-will-the-search-do). |
| Results with zero tapes complete | A [current/variant pair](decisions/research.md#a-result-with-zero-tapes-complete) and an entire tape can finish at different times. |
| Download timed out | [Who fetched the package?](decisions/cores.md#which-machine-changes) Was this an install, an update or [a wait for the new process](decisions/cores.md#updating-three-cores)? |
| One outage warning for two cores, or a warning with no graph | Separate [expected loss, detection, persisted evidence](decisions/cores.md#warnings) and [waiting for an update slot](decisions/cores.md#updating-three-cores). |
| A picture arrived from a core I excluded | The [text and photo rules](decisions/channels.md#which-event-starts-the-clock) share access checks but differ in scope. |
| The bot answered but no picture arrived | Check [chat eligibility and delivery](decisions/channels.md#why-a-card-can-be-absent), then [data available by the drawing deadline](decisions/channels.md#pictures). |
| Backtest events changed when I reopened them | [Event details](decisions/channels.md#why-can-a-backtest-read-need-the-calculator) can be recomputed with more history. |
| Two placements reported the same order | [Which workers were visible](decisions/channels.md#which-order-did-it-create) when each placement looked for a match? |
| The agent disagrees with the desktop | Compare [host, replica and measurement time](decisions/channels.md#which-state-was-read), then the [strategy recorded at entry](decisions/strategies.md#history). |

## Where the paths meet

Three units fill on a bid for ten at 100. At 101 the [row](decisions/exits.md#phase) can show +10, then +3 after the remaining bid is cancelled and a take appears. Nothing sold. The quantity behind the estimate changed.

| The first place a difference can be seen | What that observation still leaves open |
|---|---|
| Terminal accepted a click | [Feed admission](decisions/runtime.md#feed), [required settings](decisions/orders.md#dispatch), SDK handoff and exchange acceptance are separate events. |
| A new worker appears | A [stop follow-up](decisions/exits.md#stop-ownership) needs the correct worker. Its line and [Orders row](decisions/runtime.md#rows) can arrive separately. |
| A position exists | More of the entry can still fill. A position alone cannot tell you the remaining quantity of [each take](decisions/exits.md#joining-exits). |
| A worker disappears | The [report](decisions/reports.md#recovery), [observed fills](decisions/reports.md#what-filled) and [market tape](decisions/research.md#coverage) have separate sources. The public tape cannot identify the trader. |

## Experimental method

For a complex change extend the affected part in **four successive passes**. A small change can fit in a review. Let the links determine how far to investigate and the trader's request determine what to change.

1. **Start from the trader.** What should still be possible at the next price change? Trace what the application already does. Which part of the request would go unmet if you changed nothing?
2. **Trace each significant connection.** How does it arise and when does it matter? Follow the order, position or data through each decision it affects. Check ownership, units, timing, ordering, frequency and lifetime along the way. Continue until you can explain the consequence for the trader or why the effect stops.
3. **Have a fresh reader work backwards.** Start at the open order, the balance or the restored display. Find its producers through the application's own registrations and callers, independently of the first trace. Which other path could produce it? What evidence would tell them apart?
4. **Reconcile the findings.** Follow the actual callers through to the next decision. Check what work disappears and what it costs at idle. If results appear to conflict, can a later step reconcile them before anyone uses them? Do the controls serve different purposes? If the contradiction reaches the trader, describe the flaw where the paths diverge.

### Before changing a shared mechanism

Comparing similar situations is one way to discover a connection. Sometimes it is easier to trace who writes a shared value and who reads it next.

* **Same first result, different next action.** A bare remote entry can work with the core's Manual switch on or off. Before removing the Manual switch write, check [SL before the first fill](decisions/exits.md#before-the-first-fill) and [which strategy inherits the next Join](decisions/exits.md#joining-exits).
* **Same query, different answers.** [Disable the only selected connection](decisions/workspace.md#when-removing-one-core-adds-another). Which accounts should remain visible? Does the sell badge use the same selection as the balance? Now hide that connection without disabling it.
* **Same action, another way in.** Open the [same menu](decisions/workspace.md#which-cores-does-the-coin-menu-reach) from two controls. Keep the coin fixed and change cores between opening and clicking. Which targets were captured and which permissions are checked again?
* **One more instance.** Put a [second chart in Main](decisions/workspace.md#how-many-main-charts-can-take-a-command), then consider a second Main stack in the same group. Who can overwrite a shared value? Which request can both stacks consume?
* **No reader, no work.** With [SellLevel](decisions/research.md#where-a-gap-matters) off, replay can skip sorting its private list of bars. EMA may still need the source bars. A negative delay can still schedule an adjustment.

### Where an existing check stops

A quantity helper may be tested with 25% progress and the filled flag off, while [live conversion](decisions/exits.md#phase) supplies a filled flag. Verify the producer actually reaches the reader with the inputs you think it does. For a round trip, compare with an [independent producer](decisions/workspace.md#follow-an-imported-value-into-the-order) too.

### What belongs here?

Can a developer use this connection to predict a consequence in a **different** case? The map describes how the system works. A side effect can be crucial to understanding a change without being a requirement to preserve. Keep the deciding condition beside the effect, give a searchable name and link from both the change and the symptom. Leave source locations and the investigation trail out.

### Cross-checks

A code path establishes what **can** happen. To explain an actual incident, match the request, process, order, reply and next observed state. Use isolated data without live accounts for trading checks.
