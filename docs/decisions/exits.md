# What remains on the exchange

[Decision map](../DECISIONS.md)

## A working entry can already hold a position

A worker manages a trade from entry to exit. Buy and Sell name those phases even on a short. Replacing an exchange order can change its exchange ID while the worker keeps its UID.

Three coins fill on a bid for ten. The trader can still cancel the other seven. If two more fill during cancellation, the exit must cover five. The entry fill percentage describes the current leg. Earlier fills can survive a replacement, and selling part of the position need not change that percentage.

This matters for both control and valuation. The chart refuses an entry drag after a partial fill. An edit through Orders can still reprice the remainder. On a spot long the remaining budget can buy more coins at a lower price. Meanwhile `position_qty` can count all ten as held when the partial fill sets the position flag before any exit quantity arrives. Chart and [phone](channels.md) estimates can shrink when the take appears without a single coin being sold.

The worker's average fill prices its own stops and [result](reports.md). Its breakeven price can include fees for both legs. The account's average can include another strategy's entry. None of these prices tells you how much of the account position has working exits.

## Which orders does Cancel reach?

A held cancel finds a line but needs its table row to address the worker. A later sweep can catch a missing row. Once attempted, even a failed local send consumes that target for the hold. The [two publications](runtime.md) also affect Cancel Buys across cores. Any unfinished row puts its market on the list, even an exit. A new line alone can leave it out.

Cancel Buy on a named market skips that list. Both routes reach `cancel_market_buys`, which looks again for waiting triggers and working entries on either side. A new worker can qualify by then. An [entry still queued](orders.md) has no worker to cancel.

**Cancel All in core settings can remove another trader's take.** On Binance Futures and Bybit this exchange command reaches one symbol, even with emulation enabled. It names no market. Unless overridden, the shared engine uses its current selection. An exchange fetch for [candles](market.md) selects that market even if the fetch fails. A cache hit leaves the previous selection. Another terminal can change it too. Identical charts can leave different positions without exits and other bids still working. The unintended dependency runs through `TEngineWorker`.

## How a local stop becomes protection

Before a fill, even a bare entry can display the core's current Manual settings. After a fill the worker's own flags matter. For an enabled, unfixed stop, `NextStopPrice` still reads the core's shared percentage. An entry on another coin can move the first stop without any command addressed to that position.

The entry ticket lacks the worker UID. The submitting host's `StopDesk` excludes workers already known when the click was registered or submitted. It matches new lines by market, side, strategy or hook and first observed price. A better fill can explain a different price for a crossing limit. Another client's identical entry can look just as convincing.

The desktop samples the quote separately for an immediate limit, its take and `queue_visible_stop`. If the last read makes the limit look passive, a first line already showing a better fill can fail to match. A phone order uses one expected fill for both exits.

A local Manual override can fix a price from the expected fill as soon as a matching line appears. If a split produces two matches together for one instruction, neither gets it. Publish one first and that worker alone can get it. For a bare entry with a negative SL, the host instead waits for an exit phase in the table to fix the stop from the actual entry. Until then the shared percentage can change. Disabling the Orders feed or closing the host can lose this follow-up while the core keeps trading.

A single SL move on a supporting core can change just that price. Editing SL through the form sends trailing and TP with it, so another terminal's newer edits can be lost. A fixed SL survives changes in the shared percentage. A later strategy stage can still replace it, even with a looser stop.

Fixed trailing locks the drawdown percentage. The core keeps the moving peak to itself, so the terminal cannot reconstruct a live trailing line from that percentage and the latest price.

## What actually sells?

Virtual stops require the core. Only a conditional order accepted by the exchange can provide that stop while the core is down. On Binance Futures an eligible Manual can put an exchange stop in place of a take. The worker prices it before `SellDelay`. At submission `NeedUseMarketStop` checks shared permission again. If a bare order on another coin turns permission off during the wait, the exit can become an ordinary limit at the stop price. A long can sell immediately with no decline.

Panic ordinarily moves a limit within the allowed drop. The market can outrun it. With `UseMarketOrder` and venue support the worker first withdraws the limit and tries to sell only what remains. A rejection can lead back to a limit. The market toggle can turn Panic **off** for all working exits because one is already in Panic. For an automatic activation that can also disable SL, trailing and VStop.

## Replacing several exits

Manual Join names a market and side. The core selects eligible workers again. It can average their target percentages equally before cancellation, even if the largest take fills while being withdrawn. Only the remaining quantity needs a replacement. Split on a take also needs its final remainder. Splitting the position starts from account quantity. Both operations use the market's unfinished cancellation state, so `DoSplitOrder` checks it before touching another take.

Join can retain the first eligible fixed stop. The core's Manual selection can take over a manual Join. For a shared join key without an external manager, strategy order matters. The first active match wins, then the first checked match. The [report](reports.md) can name one strategy while the full result reaches every participating [strategy session](strategies.md).

## Closing from Assets

A spot Market Sell fixes the proposed free quantity and rechecks availability and price at confirmation. On futures `DoClosePosition` instead reads the current position and can start an exit for each hedge side from one action. Even Market Sell can leave an unfilled limit.

On Binance Futures and Bybit each closing worker can cancel orders across the symbol before placing its own exit. If both cancel first, both exits can stand. If one places first, the other's cancellation can remove it, leaving that side open. A disappearing line alone cannot distinguish cancellation from execution.

Only the Assets limit close asks the terminal to carry stops. `position_stops_to_carry` takes the highest long and lowest short stop among eligible rows, including hidden simulated trades. A simulated stop can therefore become a fixed price on a real replacement. Matching needs a new filled worker on that side.

On a bare long with a positive shared SL percentage, the core tests just below entry but can report a price above it. `stop_loss_line_price` can mistake that price for a percentage, and Carry can turn the resulting display error into the replacement's actual fixed stop.

Wallet transfers have their own failure boundary. An ordinary Binance transfer between futures wallets can route through spot. A failed second leg leaves funds there. A fresh balance on only one side cannot settle where the money went.
