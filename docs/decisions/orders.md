# What a manual entry commits the trader to

[Decision map](../DECISIONS.md)

## Which account, price and budget?

A [chart](workspace.md) can show another core's prices. The destination core determines the account, market and effective presets. Its Compact catalogue can exclude a market with a perfectly good [quote](market.md). In Exchange Books the chart can supply the price grid while the column supplies the trading account. `RowBinding` checks the painted price, route and size together. A size change alone can invalidate a click. A change of exit settings can pass that check and reach the order.

The New Long key over the book names a price. Elsewhere on the live plot it asks to enter immediately. A mouse binding to New Long has only the first meaning. Immediate entry still sends a limit. `market_entry_price` needs the opposite quote and can reach further to accommodate the latest trade. The market can run away and leave the remainder working.

The desktop preset is a USD budget. The [agent](channels.md) specifies account currency. On inverse contracts the terminal converts dollars into collateral coins at the order price. On Binance quarterly futures the core values that collateral at the current ask for its minimum check. A limit above the ask can pass the terminal's one-contract minimum and fail at the core. Moving a pending order with the original collateral can buy a different number of contracts from entering the same dollars again.

**A Manual order can exceed the preset.** With `AutoSplitBuy`, the core decides how many maximum-size orders to create from its own budget. Full pieces use that fixed quantity. If the core also requests a remainder, `OnMarketStart` can give it the terminal's entire budget again. The total can exceed both budgets. Each piece has its own worker, but one click can queue at most one [local stop override](exits.md).

## Which settings belong to this order?

The toolbar can show the hovered core while edits go to the active core. The two can share group presets or keep personal ones. Even opening TP without typing selects the main take over the active sell preset. With shared settings the next entry on another core can change too.

For an ordinary limit without a strategy, `resolve_manual_order_terms` can fix a positive take at the click. A resting bid can wait through other changes to the shared take and keep that plan. Exactly at the ask counts as resting. If the terminal expects a better fill and knows the core will apply the same percentage, it leaves pricing to the core. That uses the actual fill but exposes the percentage to intervening edits. Stale rules, Scalp mode, random pricing or leverage adjustment can leave a fixed estimate based on the expected fill instead.

An explicit [Manual strategy](strategies.md) normally supplies the exit and skips shared exit synchronisation. Ignore Sell Price lets the terminal supply a planned price, though a hook can price the exit first. A zero strategy take can fall back to the core's main take. On spot, disabling automatic selling can leave the coins without a take.

## Why Cancel Buy can run first

`ClientSettingsSequence` queues an entry behind changes to shared settings. It keeps successive orders apart so a later edit cannot overwrite the earlier order's terms in the queue. Cancel Buy goes straight to the orders the client knows about. Even with both commands delivered in order it can withdraw an older bid and miss the new one entirely. The new bid can go out after the settings reply and fill on the next dip.

An exhausted retry budget can release the order with different settings. Even a matching reply cannot reserve those settings against another client. The opposite failure matters too. The core can accept the exits before the client rejects the market as untradable. That can already change [protection on another coin](exits.md).

A bare order also asks to turn off the core's Manual switch. Despite the warning if this write fails, `OnPumpSignalChoose` skips local Manual substitution for remote entries. The switch still affects local entries, sales from Assets and manual Join. A remote entry can call `StartButClick` and clear automatic suspensions before failing a size or occupancy check. [Starting checked strategies](strategies.md#what-can-run-outside-the-selection) is a separate command.

## Moving a trigger can change what the next tick does

`AddRemotePendingOrder` classifies breakout or pullback against the ask on receipt. Moving the trigger preserves that choice. Move a long breakout below the market and it can fire immediately. Creating a new order there waits for a fall. If the trigger fires in transit, the move can reprice a live bid. A pending cancellation arriving then can be logged as applied and leave the bid working.

The waiting worker occupies capacity with no exchange order. The core keeps the requested strategy aside until the trigger. Two waiting entries can therefore keep the first to trigger from passing `OneOrderPerMarket` even on an empty book. The desktop sends neither its planned take nor its later stop edit for a pending order.

**An emulated Manual can place a real order this way.** Direct entry with that Manual chooses an emulated engine. For a remote pending entry on a live core, the worker can already have a live engine when the strategy takes over. Attaching it at the trigger leaves that engine in place. On Binance spot and futures it can send the order to the exchange.
