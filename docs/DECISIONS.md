# MoonTerminal decision map

**What else changes if we do this?** Start with the closest row. Read the linked section or short chapter, then follow the relevant decision into the code. [Architecture](ARCHITECTURE.md) locates the components. [Product map](PRODUCT_MAP.md) gives their names in the UI.

## Start from a change

| Work in progress | Follow the effect beyond it |
|---|---|
| Presets, Lite, docking, Auto, keyboard or mouse | [Window and command ownership](decisions/workspace.md) → [amount and price](decisions/orders.md) → [which orders move or close](decisions/exits.md) |
| Coin menus, filters, blacklists | [Captured accounts](decisions/workspace.md#who-receives-a-coin-ban) → [scope of strategy edits](decisions/strategies.md) → [which rows return](decisions/reports.md) |
| Compact, market data, candles, order book, cache | [Provider, subscription and history](decisions/market.md) → [entry terms](decisions/orders.md) and [cancellation scope](decisions/exits.md) |
| Connection options, lower traffic, sleeping panels | [Feed replacement](decisions/cores.md#what-came-back) → [shared prices](decisions/market.md#whose-feed-sets-the-next-limit), [stops](decisions/exits.md), [Manual](decisions/strategies.md) and [other clients](decisions/channels.md) |
| New order, presets for size and take, pending or simulated entry | [Dispatch](decisions/orders.md) → [worker, protection and position](decisions/exits.md) → [what actually filled](decisions/reports.md) |
| Cancel, Panic, Join, Split, SL, closing from Assets | [Orders still exposed](decisions/exits.md) → [desktop](decisions/workspace.md) or [phone](decisions/channels.md) target → [fill evidence](decisions/reports.md) |
| Strategy edits, copying, Start, detects or alerts | [Strategy identity and permission](decisions/strategies.md) → [delivery on screen](decisions/market.md) and [by chat](decisions/channels.md) |
| Report, totals, clock or missing trade | [Recording and valuation](decisions/reports.md) → [replay inputs](decisions/research.md) and [when a change becomes visible](decisions/runtime.md) |
| Tuner, Backtest, recording cost or deletion | [Who still needs the data](decisions/research.md) → [report history](decisions/reports.md) → [desktop and Station lifetimes](decisions/cores.md) |
| [Automatic problem reports](ARCHITECTURE.md#problem-reports) | The watchdog sets `opening_report` on the new run to prevent a crash loop during collection. Only the first paint acknowledges earlier incidents. Closing an unseen window releases the guard without acknowledging them. |
| Queue, retry, redraw, disk or shutdown | [What waits on the same path](decisions/runtime.md) → [unconfirmed writes](decisions/cores.md) and [in-flight trades](decisions/orders.md) |
| Reconnect, rename, move, update or restore | [Which account and process survived](decisions/cores.md) → [window state](decisions/workspace.md#what-gets-restored) and [who answers the phone](decisions/channels.md) |
| Telegram, Mini App, agent or remote control | [Whose view and authority](decisions/channels.md) → [which machine acts](decisions/cores.md) → [which exit survives](decisions/exits.md) |

## Work back from what the trader sees

* **Right coin, wrong trade.** Separate the [target under the pointer](decisions/workspace.md#follow-the-command-past-keyboard-focus), the [price provider](decisions/market.md), the [owner of the size](decisions/orders.md) and the account sending the order.
* **A bid appeared after Cancel.** Was it still [waiting for settings](decisions/orders.md), already a [worker](decisions/exits.md) or just an [old line](decisions/runtime.md)?
* **The trade is there, its evidence is missing.** [Report rows](decisions/reports.md), [recorded prices](decisions/research.md) and [messages](decisions/channels.md) have different owners and clocks. Which one could supply the missing fact?

## Experimental method

A useful map lets the next developer predict a consequence we never wrote down. For instance, why check exchange cancellations when making a [candle cache](decisions/market.md#when-a-candle-request-changes-cancel-all) more effective? A read can change the market a later command inherits.

For a complex change use four successive passes on the same map. A small change can fit in a review.

1. **Start with the trader.** What have they asked for? What already works, and why? What would still be missing without this change?
2. **Trace the connections.** Find the owner of each decision and what the next consumer actually reads. Follow units, ordering, lifetime and cost through unchanged code too. Stop when you can explain the consequence or why the effect goes no further.
3. **Have a fresh reader work backwards.** Start at the position, report or screen. Which other callers or shared state could produce that outcome? Does the application wire up the path a test calls directly?
4. **Resolve disagreements in the evidence.** Check whether a later step reconciles the results before use or the controls serve different purposes. If a flaw reaches the trader, explain where the paths diverge. A side effect is not automatically a requirement.

Comparing similar situations is one way to discover a link. Another is to find who else reads a value. Add the connection where someone changing either end will look. Keep the condition, why it matters and a searchable name. Put local implementation details beside the code. Recheck the affected links when an owner, scope or lifetime changes.
