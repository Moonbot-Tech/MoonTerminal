# From a key press to an order

[Decision map](../DECISIONS.md) · [Workspace](workspace.md) → **Entry** → [Position and exit](exits.md) → [Report](reports.md)

A trader presses Long, then immediately Cancel Buy. The cancel can run first, even on the same connection with both commands delivered in order. The buy may still be waiting for a settings echo. Follow what each step has **already committed** and what the next consumer still has to decide.

| Question | Follow |
|---|---|
| Which account and limit did the trader choose? | [Entry surface](#target) → [book row](#which-price-did-the-pointer-choose) or [immediate entry](#price-and-size) |
| Why did a USD button send coins or create several buys? | [Unit and minimum](#which-number-sets-the-minimum) → [splitting](#when-one-click-exceeds-the-preset) → [how many stop edits](exits.md#when-one-click-produces-two-candidates) |
| Will the displayed take and stop survive a better fill? | [Manual choice](#who-sets-the-exit) → [price at click or fill](#when-is-the-take-priced) → [stop owner](exits.md#stop-ownership) |
| The price was refused. Could the click still matter? | [Dispatch](#dispatch) → [cancellation order](#why-a-later-cancel-can-run-first) · [side effects without a worker](#what-can-change-without-a-buy) |
| Why did dragging, recreating or simulating the order give another result? | [Trigger](#a-trigger-is-already-a-worker) · [engine](#which-account-was-live) · [identity](#which-order-appeared) · [display](#why-the-displays-disagree) |

## Target

Start from the surface that consumed the action. The core in the header, the core supplying the best ask, the one supplying quantity rules and the one sending the buy can differ. Track the canonical market on the trading core. A caption can hide an indexed market such as `@206`.

| Entry | What the host supplies | Where to follow it |
|---|---|---|
| Desktop chart | Live pane, row or immediate price, side and destination workspace. `send_book_order` checks that workspace and resolves terms for the pane's core. Historical inspection excludes trading. | [Key routing](workspace.md#one-pointer-three-decisions) · [Auto contract choice](workspace.md#when-the-same-coin-changes-contract) |
| Separate Exchange Books | The column's own tradable account and market. A view-only column gives no trading target. The chart can set the grid even when another account supplies size. | [Row validation](#which-price-did-the-pointer-choose) · [depth and freshness](market.md#which-book) |
| [Phone chart](channels.md#phone-chart) | `chart_order` checks the chat and trading core, takes explicit USD, side and price, and requires a known futures market for Short. It sends no desktop Manual ID and requests exit sync. | [SL off](channels.md#which-price-and-which-stop-leave-the-phone) reuses the host's last copy of the core's stop settings. Supplying zero fails. A positive stop replaces the percentage and enables SL. A positive take sends a price from expected entry without replacing the core's main TP field. Check [which host owns the wait](exits.md#matching-a-later-stop-to-one-order). |
| [Agent](channels.md#agent-requests) | `OrderPlace` takes account currency and can name a strategy and exits. Its preview, apply and operation tracking bypass the panel's USD preset and exit sequence. | A copied B2 amount can have different units. The preview's catalogue constraints and emulator warning are estimates. Check [actual worker identity](#which-order-appeared). |

`manual_order_refusal` is common to desktop and phone. A Compact core's own catalogue can exclude the market even with an excellent [external quote](market.md#provider). On spot, a known mismatch between account currency and quote blocks this route when fresh configuration explicitly disables automatic margin borrowing. Unknown borrowing or incomplete identity does not establish that refusal. A later [trading check](#what-can-change-without-a-buy) still applies.

### Which preset pays for the order?

Editing B2 on A changes the group scale unless A keeps personal settings. Opening an order on B reads **B's** effective set. If B kept 250 USD, setting shared B2 to 100 leaves B at 250. First enabling personal settings copies the group. Re-enabling can restore a dormant set whose selection may already have been [changed by Lite](workspace.md#when-hiding-a-button-changes-the-next-order).

The toolbar can render a hovered core while writes go to the active one. `manual_display_matches_write` compares the actual owners. Two shared cores can agree, two personal cores cannot. For a wheel step, seed from the scale about to be overwritten. For Enter or blur, also check which Manual and hook the field was editing. Writing a rounded 1% label back can erase a saved 0.56%.

**Open TP on A and type nothing.** With S3 active, clicking TP selects the main take (`EngageMainTakeProfit`). A and B share exits. With S3 at 5% and main TP at 2%, the next bare limit buy placed below the ask at 100 on B can target 102. A bid already submitted with a planned 105 keeps that target. Opening SL leaves its value alone.

Hotkeys can already use a [Settings preview](workspace.md#where-a-draft-stops-being-private) while the order still reads live trading settings.

On a fresh profile `write_newcomer_exit` checks the first connection's group when the first save with a connection consumes the flag. A neutral exit can become S1 at 1% with SL −2% enabled. A different existing exit survives. Later groups and a reset to defaults can have no selected S and disabled SL.

On load, a compatible TP mode preserves valid amounts. An unknown mode with 1.5% can resolve to Scalp. A valid stored Normal mode rounds 1.5% to 2%. Check S selection too. [Import](workspace.md#follow-an-imported-value-into-the-order) can change the mode and slot independently.

### Which price did the pointer choose?

**New Long has two jobs.** In the chart's order zone the trader supplies the price. Anywhere else on the live plot the **key** asks for [immediate entry](#price-and-size) on the market under the pointer. A refused price order never falls through to this path. A mouse binding uses only the price action. See [who consumes the double-click](market.md#where-a-gesture-lands).

The separate Exchange Books panel gets the key first. New Long there needs a price row even on the keyboard. A mouse gesture explicitly set to Market can instead use the aggressive price.

In Exchange Books, `RowBinding` carries a grid row and its target. At submission the panel resolves the column again, checks Ready and a fresh midpoint, then compares account, market, process, provider generation, USD size and grid geometry. A changed amount alone can produce a price-moved refusal. A volume update at the same target need not. TP and SL are resolved later by the entry path. Equal target values do not freeze those settings.

A [row price](market.md#which-price-can-i-click) can be valid for one venue and unavailable for the next. A market gesture also needs an eligible target, although the row price will not set its limit.

## Price and size

`market_entry_price` constructs an aggressive **limit**. It requires the venue kind and a valid opposite touch. A long uses the higher of ask and usable last and multiplies by 1.02 on spot or 1.003 on futures and quarterly contracts. A short uses the lower of bid and usable last and divides by that factor. A scrolled chart edge or the last full book copied before hiding depth cannot substitute for the touch.

At spot ask 100 and last 101 a long can reach 103.02 before rounding. With no last it can reach 102. With no ask the shortcut refuses, although a chosen chart limit can still have its own price. A move through the limit can leave a remainder. `latest_price` can read the last appended trade before falling back to last-price history and the market row. An [older trade arriving last](market.md#which-price-is-last) can change the price limit without moving the rightmost chart point.

### Which number sets the minimum?

The order-rule lookup uses the catalogue provider, even when a different route supplies prints. `market_quantity_unit` treats a populated quote as coin quantities. With no quote, a positive contract size other than one selects contracts, one selects coins and an unusable size leaves the unit unknown. Resolve this from the market record. The brand or the word Futures alone cannot answer it.

| 200 USD with order price 50,000 | Balance amount sent | Local minimum in USD | Quantity before further limits |
|---|---|---|---|
| Linear, account rate 1 | 200 divided by account USD rate = 200 quote units | Positive lot value times **quote** USD rate | 0.004 coins |
| Inverse, 100 USD per contract | 200 divided by the order price = 0.004 collateral coins | At least one contract, or the higher market minimum, times 100 | Two contracts at that price |

`manual_order_collateral_size` converts first. A missing conversion rate can be the refusal even below a known minimum. An unknown unit blocks conversion. A missing minimum leaves the later core and venue checks open. Equality passes the local minimum and a smaller amount is refused without rounding up. Preserve the reason from that calculation for the phone. Recomputing it later can report a different cause.

`prospective_order_usd` skips the market-unit lookup on every chart frame but checks that the account base can be priced. The label can be visible before a unit arrives. Conversely an inverse order can use its own price as divisor even when the label lacks an account rate.

**A button at exactly one contract.** On a live Binance quarterly market with a one-contract minimum of 100 USD, send 100 USD at a limit of 51,000. The terminal can pass the floor and send 100 / 51,000 coins. With last ask 50,000, the core's `OnMarketStart` values that collateral at about 98.04 USD for its one-contract check and can refuse it. With ask 52,000 the same check exceeds 100.

Leverage can affect available margin and position capacity. It does not multiply the button's dollars. An emulator can raise a small amount to 1.5 minimum lots before later balance and step checks. A displayed maximum can combine a per-order cap with a position cap.

### When one click exceeds the preset

`AutoSplitBuy` is meant to divide a Manual order too large for one exchange order. **The core measures two different budgets.** `OnPumpSignalChoose` sizes full pieces from the core's budget. The worker uses a fixed quantity for each full piece but reverts to the terminal's amount for a remainder. The sum can exceed **both** budgets.

On Binance spot let the ask and limit be 100, maximum ten coins per order. The terminal requests **100 USDT**. Assume splitting available, enough funds and slots, one order per signal, `OneOrderPerMarket` off and no hook or modifiers.

| Core budget | Possible quantities submitted | Deciding condition |
|---|---|---|
| 1,000 | 1 coin | Equality with the maximum skips the split. The remote amount applies. |
| 2,000 | 10 + 10 coins | Two full pieces override the requested amount. With splitting off this example buys at most one coin. |
| 2,080 | 10 + 10 + 1 coins | The remaining 80 exceeds 3% of 2,080. The last worker spends 100 if filled at the limit, bringing the total to 2,100. |

Pausing strategy grids does not disable this split. Distinct workers can share the request tag. One local override can reach at most one of them, and [seeing both together can prevent either match](exits.md#when-one-click-produces-two-candidates).

## Who sets the exit

`tick_manual_strat_seed` waits for fresh client settings and enough strategy data before seeding an unconfigured terminal. An open Settings preview postpones it. Until there is a saved choice, the core's own Manual switch cannot by itself give the desktop order an ID. Two terminals on one core can settle on different choices.

| Current evidence | Result at entry |
|---|---|
| Saved Manual ID 1 renamed A → B, ID 2 now named A | `resolve_manual_selection` keeps ID 1 while it still denotes a Manual. Once it stops resolving, the saved name can find ID 2. A [key change](cores.md#identity) can discard the numeric pin. |
| Two Manual strategies named A | A named slot takes the first matching trimmed name. The picker can still select the second by ID. Keep the picker reachable when no visible slot resolves to that ID. Build the assignment menu only for the open slot. [No slot table](workspace.md#follow-an-imported-value-into-the-order) has another meaning. |
| An enabled choice without a matching ID or name | With strategy delivery enabled, an empty list can block entry while a list containing only non-Manual strategies allows a bare buy. [Turning delivery off](strategies.md#when-the-pinned-manual-disappears) can leave an older match in use. |

### When is the take priced?

For a long limit at 102 crossing an ask of 100, expected entry is 100. A 1% target set now is 101. A mean fill of 100.50 would put a fill-based target at 101.505. For a short the terminal uses entry divided by (1 + percentage / 100). Compare the **first price calculation** before rounding, further corrections, joins and [exchange stops](exits.md#when-the-stop-can-sell).

| Terms at `resolve_manual_order_terms` | What the terminal sends | Which later change matters? |
|---|---|---|
| Bare, expected entry strictly better than limit, fresh matching rules, main mode Normal or Extended, no TP leverage adjustment or random pricing | No planned price. Synchronise the effective exits. | The core can price from the actual fill. Another settings write before that calculation can change the percentage even after a successful echo. |
| Bare, resting or exactly at touch | A positive take gives a fixed planned price. Synchronise exits too. | The limit can wait while another order changes shared TP. Its original plan survives. Exact equality at the ask and a limit one tick above it can therefore behave differently. |
| Bare crossing with stale or unknown rules, Scalp, leverage adjustment or random pricing | A positive take gives an estimate fixed from expected entry. | Even when S is selected, the main **mode** participates in this choice. A better or worse fill changes the realised distance to that fixed price. |
| [Active Manual](strategies.md#when-the-pinned-manual-disappears) | Send its ID, skip group exit sync. Normally omit planned sell. Ignoring the strategy price permits a positive terminal plan. | `CheckBuyOrder` can use the explicit plan before ordinary strategy pricing. A [hook](strategies.md#manual) has an earlier branch. An ordinary Manual with zero effective sell can fall back to core pricing. Disabling automatic sale on the strategy can leave the acquired position without a take. |
| Remote pending order | Send trigger, amount, side, optional strategy and market-stop flag. Bare pending still requests exit sync. | The pending constructor omits the planned sell even when the common resolver calculated it. It also skips the desktop stop follow-up. Check [the worker at trigger time](#a-trigger-is-already-a-worker). |

Zero take produces no positive planned price. It is insufficient evidence that the core will leave the position without an exit. Both ordinary and pending requests carry the market-stop flag. Neither desktop constructor supplies a complete initial SL, trailing and TP section. A sell target, an activation threshold and an accepted conditional order are [different decisions](exits.md#fixed-prices-and-trailing-percentages).

### When did the desktop last read the ask?

At futures ask and last 100, an immediate long gets a limit near 100.30. `manual_expected_fill` reads again. If the ask is now 101, expected entry becomes the limit and a bare 1% target can become fixed at 101.303. If still 100, the core may price from the fill.

`queue_visible_stop` can read the touch yet again. When the ask rises above the limit between those two reads, the stop matcher can record the buy as resting even though the take calculation saw a crossing. If the first line later shows only a better mean, the [matching rule](exits.md#matching-a-later-stop-to-one-order) may reject it. The phone passes one expected entry to both operations.

**Ignore Sell Price uses another writer.** A plain Manual sets 5%, the core's own take is 2%, Ignore is on. Clear it locally. The terminal can now send the strategy ID without a planned sell. For a fill at 100 the first calculation can give 102 before the [configuration change](strategies.md#manual) reaches the core and 105 afterwards. Assume no hook, fixed override, stop or other adjustments.

## Dispatch

| Last completed step | What is known | What can still intervene |
|---|---|---|
| `send_manual_limit` → session | The host may have registered a stop intent. A successful return means a local channel accepted the command. | Invalid terms or a closed channel can refuse immediately. An open channel can outlive readiness. A stop receiver whose sender disappears before SDK submission drops its wait. |
| `recv_fresh` | A live action was dequeued during the same Ready interval and at most 15 seconds after enqueue. | A reconnect invalidates even a recent old click. The age check ends here. Desired settings and one-shot trades have [different admission rules](runtime.md#feed). |
| `ClientSettingsSequence` | This client copied the order's terms and queued any required mutations ahead of it. Even an explicit-ID order with no exit sync needs a settings snapshot to advance. | The sequencer can wait beyond the original 15 seconds. Losing readiness drops these orders. Other clients have their own queues. |
| SDK call | The client's own market snapshot can still reject the symbol or trading flag. `NewOrderTicket` confirms SDK admission. Validation within the SDK can still fail. | The core needs a matching process, market and any named strategy. A worker still has to obtain funds, clear filters and place an exchange order. [Which worker appeared?](#which-order-appeared) |

Buy at 100 with 1% TP, then at 99 with 2%. `enqueue_order` inserts the group or personal exits for a synchronised order and `NoManualStrategy` if it has no ID. `next_action` combines adjacent settings changes only up to the next order. Combining across it could give the first order the second exit.

An already satisfied edit can pass immediately. A successful settings send waits up to five seconds for an echo. Temporary bans also require the intended additions and removals. An unrelated update can release the wait without confirming the requested change.

Three unconfirmed sends can exhaust the front mutation's attempts. A local settings-send failure spends no attempt on this queue. Dropping that mutation can let the order proceed with different settings. The next mutation gets its own budget. Even confirmation cannot prevent [another writer](strategies.md#writes) changing the setting later. Despite its name, the desktop's `sync_manual_settings` cleans up local state for departed sessions. A toolbar edit alone does not broadcast that generation to all group members.

### Why a later cancel can run first

1. Place a BTC bid at 99. The feed receives `PlaceOrder` and appends it to the client settings sequence. There is no worker UID yet.
2. Press Cancel Buy for BTC. `drain_commands` handles `CancelMarketBuys` directly against the SDK snapshot. If both commands are in this drain, the sequence can still be waiting for its first drive. An outstanding settings echo can extend the gap across drains.
3. An existing BTC bid at 98 can be targeted. The planned 99 cannot. Once settings permit, 99 can go out and fill on the next dip. If cancellation instead reaches the snapshot **after** the new `BuySet` appears, it can target both. A [fleet cancel](exits.md#cancel-which-orders) can also miss the market entirely before the first table row.

The settings sequence offers no way to withdraw the queued entry. Even a successful cancel can miss it. A [cancel dropped before dispatch](runtime.md#feed) can leave both bids live. On Station an [agent placement](channels.md#which-order-did-it-create) can pass a phone bid waiting for settings on the same feed.

### What can change without a buy?

* **Before entry dispatch.** A chart's Compact refusal precedes enqueue and [Auto-pin](workspace.md#can-the-next-signal-evict-my-chart). `untradable_reason` runs after the settings sequence. A market the SDK now regards as untradable can yield no order **after** the core accepted new TP, SL, Stop Market and the Manual-switch change. Check an unrelated position still using [the shared stop](exits.md#before-the-first-fill) and a [spot sale dialog](exits.md#which-price-opens-the-spot-dialog).
* **At the core.** `OP_Start` and `OP_StartPending` reject a missing market or missing nonzero strategy before a general Start. A valid request to a stopped core can start it and only then fail the occupied-market or size check. The pause can remain lifted. Check [other markets](cores.md#what-did-start-start).
* **At the next decision.** With or without `NoManualStrategy`, the remote zero-ID request can be bare. `OnPumpSignalChoose` excludes a remote order from local Manual substitution. The remote pending path sets its candidate separately. A log predicting substitution cannot establish it.

  Clearing the shared switch can already change the [unfilled SL indication](exits.md#before-the-first-fill). Until re-enabled it can remove the core's Manual choice from a local entry, a [manual Join](exits.md#joining-exits) and a [sale from Assets](exits.md#the-account-view). A keyed Join and another terminal's explicit ID have their own selection.

### A trigger is already a worker

`AddRemotePendingOrder` classifies the trigger against **ask on receipt**. Above ask for a long or below ask for a short selects a breakout. The other branch includes equality. The core stores the condition separately from the eventual limit, using general pending spread plus the hourly-delta adjustment. It starts a worker with the strategy held aside. Phase `None` can count against capacity and show strategy ID zero. Cancelling now stops observation. There is no exchange order yet.

| Change one fact | Consequence |
|---|---|
| Ask 102, long breakout 101, average 101 → 101.1 | `CheckPendingOrder` needs both ask and average strictly above the level. The lower test needs bid and average strictly below it. A short uses the opposite test for each kind. |
| Move a long breakout from 103 to 97 while the market is 100, or create one at 97 | Moving changes price and amount fields but preserves the kind. The old breakout can fire immediately above 97. The fresh order waits below 97. [In transit](exits.md#a-command-in-flight) a targeted move can even meet an already working buy. |
| Move an inverse short from 50,000 to 60,000, or create it at 60,000 | Keep both triggers below market, no Manual, USD 200, spread 0.5%, enough funds. At the limit near 59,701.49, moving the original 0.004 coins gives 2.388 contracts of 100 USD. A fresh 200 / 60,000 gives 1.990. Truncating to whole contracts leaves **two versus one**. |
| Two waiting triggers on the same market, or one | Place a long breakout at 103 and a pullback at 97 with the same Manual and `OneOrderPerMarket`. On trigger the worker attaches its candidate, checks the market and can see two workers, including itself. It can finish without placing a bid. The other can later enter alone. Cancel the lower one and let its slot clear first, and the upper one can enter instead. Both books can start empty. |
| Strategy pending vs remote pending | A strategy can already apply its own filters, spread and auto-cancel while waiting. The remote candidate only takes over after the trigger. Ordinary direct entry with the same Manual can check for occupancy before creating another worker. |
| Trigger after hours of waiting vs a resting direct bid | The live entry clock starts again at placement. An unmoved triggered entry with Manual can auto-cancel at three seconds even with strategy auto-cancel off. A bare pending worker is automatically started and can use the general timer. A direct bare manual order lacks that condition. |

### Which pending entries survive a restart?

The saved remote pending record carries its side and spread. Strategy lookup can be by name, so retaining its ID through a rename need not preserve the candidate. A restored worker sets `WaitFirstPrice`. At a zero ask or average it can wait through ten minutes, or up to an hour while the market reports trading. Once a good price clears that flag, losing the same price can cancel the pending worker. A new order and a restored one can thus disappear at different times with the same empty chart.

### Which account was live?

**One emulated Manual, two execution modes.** On a live core a direct entry with that Manual and no hook uses an emulated engine. For a pending entry, `AddRemotePendingOrder` sets the Manual aside until the trigger. The worker can already have a live engine. Sizing can then see emulation while the engine still sends a real order on Binance spot or futures. The selection came too late to isolate the pending trade.

A live Manual can hand off to an emulated hook before first publication. The row can reflect the hook while the [report](reports.md#identity) and [manual Join](exits.md#joining-exits) follow the worker's live engine.

An allowed MoonFriend relay can precede the sender's own placement. An emulated Manual without a hook on A can pass terms and a size percentage to B. B decides with its own receiver, automatic buy and filters.

On A a simulated sale can [cancel real bids](exits.md#when-a-sale-removes-another-entry) and a hidden simulated stop can [move to a real position](exits.md#two-sides-of-one-close). [Cancel All in core settings](exits.md#which-symbol-reaches-cancel-all) has its own exchange engine. Excluding such a row from a [loss calculation](strategies.md#session-limits) cannot isolate those paths. Verify requests on isolated fixtures. Only exchange replies or private events establish actual acceptance.

### Which order appeared?

A request tag can follow submission. The server worker has its own UID. Replacing an exchange order can change the exchange ID while that worker persists. A private fill can precede the placement answer. Reconcile cumulative executions and the live remainder before repeating an uncertain request. A public trade at the same price and size cannot identify the buyer.

| Observer | What it actually establishes |
|---|---|
| Exchange Books | “Queued” for two seconds means local acceptance. The column remains clickable. A second press can submit another order. Even one matching row could belong to an automatic strategy after a failed click. [Stop assignment](exits.md#matching-a-later-stop-to-one-order) needs its own evidence. |
| Chart with Auto-pin on order | A locally queued limit or pending order can [protect a detect slot](workspace.md#can-the-next-signal-evict-my-chart) even if the order never reaches the core. |
| Agent trace | A [unique candidate for one operation](channels.md#which-order-did-it-create) can also be the only match for another. |
| Cancellation timing probe | **This sends a real cancellation.** Use an isolated known test bid. `test_buy` requires the supplied UID to identify a unique untouched long BuySet on that market. The probe checks Main, process, authority, active line and a presented frame before dispatch. It creates no order. A nearest price or largest UID could instead select somebody else's bid. |

For that probe, a close inferred from missing rows is insufficient. The line must end as Cancel. Compare elapsed time from submission to presentation with time from the [line's close](exits.md#when-a-line-outlives-a-row) to the [matching presented revision](runtime.md#which-changes-deserve-a-frame).

### Why the displays disagree

An SDK mirror merges revisions by section. Stop revision 12 can arrive before execution 11 without excluding that execution section. An unknown worker needs a full description. Catalogue reconciliation and a state request repair the mirror without repeating the trade. Publication can also await market data. A replacement process invalidates the SDK mirror. The retained [line history](exits.md#when-a-line-outlives-a-row) has its own retirement rules.

A trace point can update only lines on desktop but trigger a table on Station. [Separate publication clocks](runtime.md#rows) can leave the line and the row out of step. For a trade completed entirely while disconnected, check the [report and trace](reports.md#picture).

`collect_open_stats` takes the largest UID with a nonempty strategy name among unfinished market rows **before** applying Real or Emulator filters to positions. UIDs need not be chronological. An unfilled simulated A can supply the caption while B just bought and only real rows contribute to P&L. The latest detect has its own selection. Position age needs a usable fill time. It can change without a change in line geometry.

At mark 120, a long of one at 100 and a short of one at 110 net to zero and give +10 before fees. The percentage uses unsigned entry costs. Add one long without a usable entry price. Gross exposure becomes 360 and net quantity +1. Only priced legs support the +10. The [chart and Orders](market.md#which-price-values-the-position) can mark these legs at different prices. For a different cause of excess P&L, follow [three fills out of ten](exits.md#phase).
