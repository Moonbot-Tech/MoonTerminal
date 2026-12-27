# From a key press to an order

[Decision map](../DECISIONS.md) · [Workspace](workspace.md) → **Entry** → [Position and exit](exits.md) → [Report](reports.md)

A trader changes B2 while looking at two BTC charts. They want the next order on B at the price under the mouse. Four decisions follow. **Which settings did they edit? Which surface owns the key? Which account can trade? What has actually been sent?** The answers can refer to different cores.

## Target

| Follow the action | Decision that must survive the next step |
|---|---|
| [Change a size](../../crates/moon-app/src/manual_trading/sizing.rs) | The effective group or per-core scale owns the edit. A shared B2 can affect two cores. A personal scale on B can isolate it from an edit on A. Check both live and preview values when a settings window is still open. |
| [Press Long or Short](../../crates/moon-ui-gpui/src/hotkeys.rs) | `new_long` tries the [separate books panel](../../crates/moon-ui-gpui/src/panels/exchange_books/pointer.rs) first. A chart that owns the cursor price handles the attempt to completion. A refusal here must end the attempt. Falling through could replace a refused bid below the market with a buy at the ask. |
| [Use the chart outside its book](../../crates/moon-ui-gpui/src/panels/chart/trade.rs) | It can still supply the market and workspace for a market entry. Without a unique target the several-charts case must stop. Compare two panes with the same symbol on different cores, then switch groups before the target market loads. |
| [Resolve the market](market.md#provider) | A shared source can supply the quotes. Check workspace permission, market availability, venue kind and the spot quote currency against the **trading** core. A Compact core may lack a market the chart can display. At [the UI check](../../crates/moon-app/src/manual_trading/terms.rs), a known spot quote mismatch blocks the order when automatic margin borrowing is known to be off. Missing settings cannot establish that. |

The chart, toolbar, coin menu and a deferred confirmation can sample their targets at different times. Follow the particular handler through its final call. When a fast action and a confirmation disagree, compare the captured core, its current membership and the market under the pointer at each event.

## Price and size

The [last trade, touch and visible range](../../crates/moon-core/src/market/source/read.rs) serve three different requests. Scrolling back changes the scale of a chart. A market entry still needs a current opposite quote. Even the last full order book can be stale after its layer was turned off.

* A book limit uses the chosen price. A pending order uses a trigger level. At that point the terminal has no future fill price.
* For immediate market entry, [`market_entry_price`](../../crates/moon-ui-gpui/src/hotkeys.rs) needs a positive ask for a long or bid for a short. With a usable last price it takes the higher of last and ask, or the lower of last and bid. The long limit multiplies by 1.02 on spot or 1.003 on futures and quarterly contracts. A short divides by the same factor.
* Spot ask 100, last 101 gives a buy limit of 103.02 before rounding. Losing the last price gives 102. Losing the ask leaves no order to send. A book that moves past the limit can leave an unfilled remainder.

[Size conversion](../../crates/moon-app/src/manual_trading/sizing.rs) starts with the effective USD amount unless the caller supplied a valid size in base units. The cursor preview can show USD before the specific market passes its checks. For coin units the divisor is the account currency's USD rate. For contract markets it is the order price. At 50,000 a 200 USD request yields 0.004 units of collateral. Reading that value as a contract count would change exposure. The USD minimum admits equality.

## Who sets the exit

Look up the [Manual selection](../../crates/moon-app/src/manual_trading/terms.rs) before using the percentage in the toolbar. A saved ID can survive a rename. If that ID is gone, resolution can fall back to a name. A [slot](../../crates/moon-app/src/manual_trading/slots.rs) stores a name. Two strategies with the same name and a renamed strategy are different checks.

With an enabled named selection and the relevant subscription, distinguish three snapshots in [`manual_strat_unresolved`](../../crates/moon-app/src/manual_trading/strategy_state.rs). An empty list cannot confirm the choice. A populated list with no Manual strategies lets the mode be treated as off. A list with Manual strategies that fails to resolve the selection can refuse the order. Falling back to group settings in that last case silently changes who manages the trade.

For a buy limit at 102 crossing an ask of 100, the expected entry is 100. A fixed 1% target calculated now is 101. If the fill turns out to be 100.50, 1% from the fill is 101.505. [`resolve_manual_order_terms`](../../crates/moon-app/src/manual_trading/sizing.rs) reconciles those two intentions.

* An active Manual normally owns its sell price. An override allowing the terminal to ignore that price can select a terminal target instead. Trace the effective [strategy and hook](strategies.md#manual) before reading the overlay.
* Without Manual, the core can price the sell from the fill if the expected price differs from the limit and fresh settings establish that the visible take percentage applies. Scalp, leverage-adjusted take and random price break that inference. A resting limit follows the planned-price path. For a short, a percentage target below entry uses division.
* With a futures ask and last both at 100, the shortcut computes a limit near 100.30. [Expected fill](../../crates/moon-app/src/manual_trading/sizing.rs) reads the touch **again**. If ask is still 100 the core may price the exit from the fill. If ask is now 101 the expected entry becomes the limit itself. In the same bare order with a positive TP the terminal can now supply a planned sell. The first quote alone cannot explain the packet.
* A [pending order](../../crates/moon-core/src/feed/trade.rs) carries a different request. Check `pending_order_params` before promising the fixed sell price or the local stop follow-up used by `send_manual_limit`.

## Dispatch

Trace a missing order through the following boundaries in sequence. Each success answers just one question.

1. [`send_manual_limit`](../../crates/moon-ui-gpui/src/hotkeys.rs) can register a [stop intent](exits.md#stop-ownership) and submit to the [session](../../crates/moon-core/src/session/commands.rs). A direct submission error can undo that local registration. Acceptance here means the command entered a local channel.
2. [Live action admission](../../crates/moon-core/src/feed/live/stale.rs) rejects a one-shot request outside readiness, queued before this ready interval, or older than 15 seconds. The interval concerns admission to the feed. Further waiting for settings has its own clock.
3. [`enqueue_order` and `next_action`](../../crates/moon-core/src/feed/live/client_settings.rs) put the required settings before the associated order. When `sync_exit` is requested, this includes group exits and, without a strategy ID, `NoManualStrategy`. This writes a shared core setting. Check later manual actions on that core even if the first order carried no strategy ID.
4. Two clicks with different exits form two boundaries. The queue may combine edits **up to** the next order. Combining across it can give the first trade the second trade's stop. Even without exit synchronisation, this sequence needs a client-settings snapshot to advance. A sent mutation waits for an echo with a five-second timeout. Matching a temporary ban also requires the expected additions and removals. Three successful sends without confirmation can exhaust the front edit's budget. A local settings-send error spends no attempt. Dropping that edit can let the order proceed. Losing readiness clears this queue, orders included. A queue advancing does not prove the requested settings took effect.
5. [The SDK call](../../crates/moon-core/src/feed/trade.rs), a worker appearing, an exchange order, a fill and a [reported close](reports.md#identity) are separate observations. When a snapshot is available, `untradable_reason` still checks the selected client's own market and trading flag immediately before placing an ordinary or pending order. A refusal here cannot go back through the synchronous stop rollback at the caller. A second terminal has its own queue to the same core. To diagnose a wrong exit, compare the explicit order fields, the echoed core settings and the resulting worker. A log of the original click alone cannot distinguish them.

[Full settings writes](strategies.md#writes) also depend on this queue. [Feed scheduling](runtime.md#feed) determines when it advances. The [next action on the line](exits.md#phase) depends on the current order phase even if its UID stayed the same.
