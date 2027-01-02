# The market behind a chart

[Decision map](../DECISIONS.md)

## Which instrument did the trader mean?

A [Report row](reports.md) carries the core's spelling. `pick_market_for_coin` tries that token before folding contract suffixes. An explicit expiry can therefore beat a perpetual. Within each pass it prefers an undated market in the account quote, otherwise the first undated match in catalogue search order. A full market name still needs a catalogue match.

Opening the same coin on another venue starts from the identity supplied by the core. `pick_market_for_identity` can match different lot multipliers, discards expiries if an undated market exists and favours the chart quote, then a dollar stablecoin. A [blacklist](workspace.md#who-receives-a-coin-ban) needs each target core’s own token. Writing the shared identity can miss that market. Exchange Books needs the exact pair and scale to put prices side by side. Even then a common price row can fall between valid ticks on one venue.

## Whose feed sets the next limit?

In Dedup, `reconcile_providers` shares data across windows by venue, including DEX, and account currency. Hyperliquid Predict and ordinary spot can have disjoint catalogues. Even a silent Ready full core outranks Compact because switching could lose every market outside the whitelists. A Binance Futures core whose “No trades on markets” list leaves out more than half of its markets ranks between the two: any other Ready full core with its settings in takes the group from it, silent or not, because its few remaining prints also keep it from looking silent. A shorter list moves nothing. Editing that list on one core can therefore move the tape, and cost the history, of every chart in the group. If eligible Compact cores share the work instead, each keeps its catalogue and individual markets get owners. Expanding one whitelist can move another account's feed.

**Dropping a connection can cost other windows their live history.** A provider that loses Ready briefly keeps its rank during `FAILOVER_GRACE`. Removing it skips that wait. Another Ready member of the same venue and currency can take over. Retiring the old provider discards its live tape and book. Cached candles can survive because they follow the venue.

`market_provider` follows that owner, then a venue's quote override, then the catalogue provider. Execution rules stay with the catalogue. The [order](orders.md), position and armed alert belong to the addressed core. Changing feeds can move the chart's open profit while Orders still values the same position at that account's list price.

**Hiding depth leaves trading possible.** A price strip can remain. Without either, an ordinary double-click on a preview can open Main. A click bound to New Long consumes the gesture even when it refuses the purchase. The key can still request immediate entry on the hovered market. It uses the provider's list quote and `latest_price`. A hidden book can retain stale levels, and a late trade can become the last arrival while a later timestamp still sits at the right of the [phone chart](channels.md).

An open market and its book have separate readers. `set_open` combines demand on the provider. A [phone chart](channels.md) can keep both after the last desktop chart closes. Hiding the book can leave candle history subscribed. Dropping the market releases that history and its pending requests.

Strategy filter text has one selection per client on the core. When an [agent](channels.md) borrows it, `MarketProbes::restore` follows the trader's current selection. Restoring the old market would leave a chart opened during that read waiting.

## When a candle request changes Cancel All

MoonTerminal chooses the finest recent native interval **per provider** for live bars and ordinary history requests. Opening minute ETH can make hourly BTC build from minutes on its next read, shortening the history that fits. Fetching older native hours separately need not change the subscription.

On the core the live choice is **per market across terminals**. The last subscription for BTC sets `TFCandlesWanted`. A history request names its own interval. The core can return that interval even if the live choice changed during the fetch. Only a result still matching the live choice can refill the ring.

**The cancellation target can depend on a chart read.** Suppose the shared engine last selected BTC. A request for ETH hitting a fresh continuous ring of the requested interval leaves BTC selected. If `TryCopyTFCandles` misses, the engine selects ETH even if the exchange fetch then fails. [Cancel All in core settings](exits.md) names no market. On Binance Futures and Bybit, absent an override or intervening selection, another terminal on that engine can therefore cancel ETH instead of BTC and leave ETH without its take. A different provider breaks this link. The defect lies in letting an unrelated read choose which orders to cancel.

An [agent or phone](channels.md) on this desktop can fill its local candle cache directly from the exchange. With a finer live interval, enough cached native bars can spare a later chart an extra history request to the core. Even a read that never contacted the core can therefore affect its next cancellation. Station has a separate cache.

## What did the strategy see?

A public trade can include a smaller later trade at the first price. The core takes the lowest volume aggregation allowance across connected clients, even one no longer receiving trades. Changing it can expose a dip to a second bot trading from the same sender through Moon Streamer. A shot following Last may now move its bid before the next drop. The [old bid](strategies.md#will-the-bid-keep-its-place) can still fill during withdrawal. Choosing a chart provider alone does not choose that bot's input.

Horizontal volume also loses price detail. `PriceProfile` spreads earlier candle turnover across prices and uses individual trades beyond that history. As the boundary advances the same volume can change shape. Overlapping price windows in `rolling_samples` make adjacent bars count some of it twice if added together.

**Funding can change a simulated stop without moving any price.** The price recorder elects one source per venue and currency, so a Compact split supplying trades need not supply that market's bid and ask. Where recorded, a funding change gives unchanged quotes a fresh timestamp. In [individual replay](research.md), `QuoteTrack::recorded` shifts list arrivals earlier. A refreshed bid can outrank the last taker sell for a long and trigger a stop. A short compares ask and buys. Last and Mark can look identical in both runs.

## What survives a redraw or reconnect?

A price change can replace the nearest automatic levels before a candle closes. `redraw_auto_segment` resubmits the retained orders, drawings and trade markers with the new levels. A hover edit made only on screen can vanish on that pass. A zone also changes the cached background. An identical second submission before upload still owes the first repaint.

An armed line lives on the core after its chart closes. Moving the same line across a stationary price after the initial hold can trigger it because the core remembers the previous side. A new line first learns its side.

A failed move can leave the old price armed under a new local drawing. On reconnect `FigureStore::apply_alert` keeps local geometry and compares returning objects by core, market and object identity. The list has no end marker. Silence cannot confirm removal, and blindly sending the drawing again can rearm a spent alert.

## Why sound without a card?

The core can consume a one-shot alert even when entry is blocked. On the desktop, cards and automatic opening in Main test the newest detect per market in a batch. A quiet successor can hide a loud one. Sound searches backwards for an eligible event, and numbered tabs consider every new AddToChart request. If the first card already appeared it can survive the quiet update while the phone, selecting anew from the ring, shows nothing. [Telegram delivery](channels.md#why-did-the-photo-arrive-without-the-text) has its own gate.
