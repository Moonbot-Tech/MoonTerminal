# The market behind a chart

[Decision map](../DECISIONS.md) · [Connections](cores.md) → **Provider and history** → [Chart](#layers) → [Entry](orders.md) or [alert](#alerts)

[Providers](#provider) · [Candles and Cancel All](#when-a-candle-request-changes-cancel-all) · [Last](#which-price-is-last) · [Book](#which-book) · [Arbitrage](#which-venue-supplied-the-comparison) · [Draw](#canvas) · [Alerts](#whose-drawing-crosses) · [Detects](#one-detect-several-decisions)

Two accounts on one venue list ETH. Only B lists SOL. The trader wants one ETH feed, history for SOL and orders on B. An ETH chart alone cannot tell whether sharing works. Open SOL too. Then check which core supplied the candles, which owns the position and which will receive the next click.

## Provider

A chart addresses a core UID and a catalogue market. An exact row supplies both. A news item or a comparison across venues often supplies only a coin. Identity and matching prefer the canonical coin when known, then narrow matching instruments to undated ones when possible, favouring the requested quote and then a dollar stablecoin. A ticker can hide a multiplier, expiry or quote. A useful search match may still be impossible to align in [Exchange Books](#which-book).

Provider election happens outside the [workspace](workspace.md#scope). PerCore reads each core directly. Dedup groups by venue including DEX and account currency, even across windows. Hyperliquid spot Predict needs its own group because Crypto and Predict can report the same venue with disjoint catalogues. Unknown currency joins USDT if present, otherwise the alphabetically first known currency on that venue. Recheck when the account reports its currency. Changing the election key need not change the venue used for stored history.

* Rank favours a Ready full core, then a silent Ready full core, then Ready Compact cores in the same order. Unknown mode counts as full. Keeping the incumbent on a tie saves its retained trades. With nobody Ready, the first member gives a route without promising data. A serving core can keep its place for three seconds after losing Ready within the same connection. Restarting its feed loses the old rings immediately. Compare a one-second lapse with a replacement process under the same UID.
* After a previously active stream goes quiet the SDK can try resubscribing after 15 seconds. The 30-second silence check lowers a provider's rank among peers of its kind. It watches the whole trade stream in Dedup. A quiet SOL on an active venue doesn't qualify. PerCore has no alternative and a split Compact reader may keep only quiet markets. Demoting a full core below Compact could blank every market outside the whitelist.
* When Compact wins and at least two eligible Compact catalogues are available, the split gives each market one owner. Prefer the core covering the most unassigned markets, then the one retaining the most assignments, then session order. With BTC/ETH on A and ETH/SOL on B, only ETH is contested. A third core covering all three can remove the need for two subscriptions. The [recorder](reports.md#how-far-did-recording-get) can apply the same selection to a narrower set.
* Routing checks an explicit owner, then a provider for the market's quote on that exact venue, then the catalogue provider. Prefer the catalogue quote for opaque names. ETH/USDC ticks may come from the USDC core while BTC and venue deltas and order sizing rules use the catalogue provider. Position, leverage, profit and alert ownership stay with the addressed account. Changing a price route to repair a missing size rule can change a [limit](orders.md#price-and-size) without repairing the rule.

For recovery of old trades, an empty provider catalogue still means waiting. A nonempty catalogue with zero instruments trading in the account's currency is an answer. The core's own `catalog_names` can differ. Unresolved rows can block maintenance while a permanently unattributable row protects no market. The unknown-coin diagnostic checks catalogue and venue readiness again and records a coin once. It cannot veto a later match. Let the catalogue arrive between these reads before interpreting the count as a list of lost trades.

### Who still wants the market?

Chart owners hold separate references for market, book and strategy filter text. Temporary mini charts also lease markets. A change or periodic reconciliation translates demand to provider and market. The feed can add books requested by an agent. Compare two ETH panes with one book each, then turn off one book. Depth can remain subscribed. Book-only mode still needs it. Hiding the second tab stops its frame but can retain its references. BTC and ETH can both have books while only one market supplies filter text per core. The last registered takes priority until released.

After the last owner leaves, market and book have separate five-second grace periods. Return after a second and the view may survive. After market removal its candle subscription, deep request tracking and local view have to be re-established. A provider can keep receiving trades throughout. A book subscription names markets and can succeed before levels arrive. Compact's trade list limits local retention while each subscribed core still sends its whole stream. Count received packets, retained points and [frames actually drawn](runtime.md#is-the-panel-doing-the-work) separately.

### When a candle request changes Cancel All

An hourly BTC chart and a minute ETH chart share a provider. Reading history uses the finest native interval requested there in the last 30 seconds. On its next read BTC can switch to minutes and build hours from them. Move ETH to another provider and the effect disappears. A separate backfill for native hours need not change the live subscription. At the serving core the live interval is shared **per market** across clients. Another terminal can change which interval is ready for the next request.

**Follow an actual candle request to the receiving core.** In the Binance Futures and Bybit paths, Cancel All in core settings can reach just one symbol even though the request names none. Suppose B last handled a request that required fetching BTC candles from the venue. Ask for ETH history next, then confirm Cancel All on B with no temporary override or intervening change of market.

| What happens to the ETH request | Symbol that can reach cancellation |
|---|---|
| A supplies it, or a local read needs no request to B | B can still cancel BTC |
| B answers from its own fresh continuous ETH candles of the requested interval | B can still cancel BTC |
| B must fetch ETH because the interval differs, the series has a gap or the last update is over a minute old | B can cancel ETH. The choice can change even before the fetch succeeds. |

Another client of B can make the intervening request. A visible ETH candle tells you neither who fetched it nor which orders remain. A take and an additional entry on the affected symbol can both disappear while the other entry can still fill. Check the surviving orders on **both** symbols against [the three cancellation scopes](exits.md#cancel-which-orders). Exchange Entries asks the core to inspect outstanding entries. The all-cores shortcut starts from unfinished rows of Ready cores. Neither enumerates symbols from candle history. Changing which charts prefetch or reuse candles can change this outcome without touching any button.

## Time and units

### Which trades reached the reader?

A public print can already combine quantities at the earlier price and time. In ordinary aggregation compare a same-side print within the chart step and less than 200 ms from either of the preceding two with one outside that step. Volume-based aggregation can instead combine a small addition at a different price. With a one-coin threshold, 2 at 100 followed 50 ms later by 0.5 at 102 can arrive as 2.5 at 100. A detector fed the original prints can still see 102. The terminal cannot recover the missing price by zooming.

Clients can share the lowest aggregation allowance. Connecting MoonTerminal with its zero allowance can disable volume aggregation even for a neighbour who requested it. Stopping trade delivery while keeping the connection alive need not remove that influence. This matters beyond the picture when B uses Moon Streamer from A as **its trading input**. That choice is independent of the window's provider.

* B has a buy at 98, follows the last trade at a 2% distance and moves away inside 1%. Bid stays at 100. Two sells reach A before transmission, 2 at 100 and 0.5 at 98.50, 50 ms apart. With the small addition combined at 100, the buy stays put.
* With a fine step and zero volume allowance, B can see 98.50. With fresh data and no other delay or adjustment it can request 96.53. A drop to 98 can fill the old buy until replacement, but misses the new one. A bid-only strategy sees no change. Inspect B's [order updates](runtime.md#rows) to tell a requested move from a completed one.
* Even a received block can leave a gap. If B recognises BTC and ETH but lacks SOL, a block ordered BTC, SOL, ETH can stop at SOL. ETH in its own block can pass. Compare the receiving catalogue and adjacent symbols before using a zero packet-loss count as evidence of a complete tape.

Archive and live trades can group the same volume differently. The primary trade ring replaces whole time intervals. For live data from 12:05 to 12:12 and an archive from 12:00 to 12:10, keep the archive through 12:09:59.000 and the live tail after it. If live starts at 12:11, keep the archive through 12:10. A late print inside the replaced interval cannot simply add to turnover. Outside it, arrival order still matters. The SDK can repeat a whole archive after 15 seconds without progress. A busy ChartServer has a separate budget of three attempts spaced five seconds apart. [Replay](reports.md#picture) also has to decide whether all sources answered.

### Which price is last?

The entry reader tries the last retained trade, then Last history, then the catalogue. A futures reader takes precedence even if empty, so the next candidate is Last, even with a populated spot reader. A direct read of a wrapped ring must take the last item of its second slice when present, otherwise the first slice's last item. A nonpositive trade price can fail this test for price while its timestamp still dates activity. The touch comes from catalogue ask or bid. A chart can keep its last read price, use the ring even when crosses are hidden or show a book midpoint with no trade there. Mark, Last and the latest book update are separate. On a paused chart the camera can be far behind the market.

Keep the catalogue at 99/101. A trade at 104 seven seconds ago and one at 102 one second ago both reach the same reader outside any archive replacement. Compare the first phone view with New Long outside the book on futures.

| Arrival | Rightmost phone point and freshness | Buy limit before rounding |
|---|---|---|
| 104 then 102 | 102, live | max(101, 102) × 1.003 = 102.306 |
| 102 then a missing 104 arrives late | 102, stale | max(101, 104) × 1.003 = 104.312 |

The phone sorts points by time but can date freshness by the last arrival's timestamp. Its stale threshold is five seconds. A newly displayed ask of 103 need not update the catalogue. Only the second limit could reach 103. Check that the late print was actually accepted. Sorting a picture cannot repair a decision already sent.

### What volume measures

Bubble aggregation groups by side and price step, or exact price bits without a step. It sums price times quantity. A 100 ms window runs from the first print. Buys at 0, 80 and 160 ms make two groups before screen merging. A sell at 80 ms makes another. No group identifies a fill of the trader's own order.

Label spans can ask for base quantity or quote turnover, elapsed time or a trade count, now or at a historical anchor. A live last-500-trades value need not exist under a historical cursor or for liquidations. Substituting five minutes under that heading changes the question. Period movement needs a fixed window. In a [trade window](reports.md#picture) check the replay's own source.

The ruler can display exact endpoint prices while turnover uses rounded times. The recent hour has 720 five-second buckets. Seconds 1–3 can count one whole bucket and 4–6 two. Even complete time coverage can include prints outside the gesture. Older spans can use mini candles plus a trade tail, with candle estimates as fallback. For spans under a minute the ruler reads retained trades when available. For a complete reading require the first retained row in arrival order to reach the start and the end to be in the past. Test each print against both bounds of `[start, end)`, including a late one after a newer row. A lone old retransmission cannot prove retention of the interval. Where only buckets survive, label the answer approximate.

### Candles and automatic levels

Conversion treats a 12:05 five-minute snapshot stamp as a close, placing it at 12:00. A deep row stamped 12:05 starts at 12:05. Snapshot data can combine venue opening stamps and locally completed bars with closing stamps without an origin flag. Fixing a timezone cannot resolve that ambiguity. Check the original time, native interval, quote or base volume and current partial bar before merging by opening time. If a cache write is refused, retry from the original interval's rows. A new bar with the same key can replace an old one, whereas filling only gaps leaves an occupied key untouched. An hour and a five-minute row can share both the final timestamp and row count.

A delayed candle read is another case. Background jobs for a detect, phone, deal window or archive can wait their turn behind an older write. The drawing frame polling for a prefix must keep returning immediately. Compare a busy queue with a successful empty result before adding retries.

A venue fill for yesterday's hole on a one-minute chart can fetch five-minute bars. Four minutes may be too short and six enough. This pass avoids the most recent two hours and can use days beyond fourteen days. A known high and low leave their order unknown. The daily range and 24-hour movement also answer different questions. Movement compares Last with the midpoint of an early usable five-minute bar and retains the path's extremes. Check the half-hour allowance at the start. A trip from 100 to 110 and back ends flat like a quiet day, yet the paths differ. Insufficient history can leave movement absent.

A just-closed hour may have eleven five-minute rows. The chart job and scanner allow up to five minutes for a late bar. Compare the newest closed bucket before and after the allowance. A late high matters, but on an illiquid market the row may never come. Distinguish retrying that bucket from missing daily history. When pacing requests, two DEXes can share a candle host. Four slow requests there need not delay an independent venue if capacity is tracked per host.

## Which book?

The protocol calls the primary book Futures even on a spot core. The additional Spot book can be SOL/BTC beside SOL/USDT. Compare the original pair, quote, price step and quantities with **both** present. Desktop and Station both read the primary. Substituting the extra book when the primary is missing could show depth in the wrong currency. Revisions belong to each kind. If a reader caches one revision per provider and market, switching from one kind's revision 1 to another's 1 can leave the old levels on screen. Check the copied levels as well as the selected kind.

The SDK tracks sequence by market index and kind. Waiting for 42, it can hold 43 and apply both when 42 arrives. A gap over 800 ms at a subsequent check or more than 64 queued packets can mark the book damaged. Full requests are throttled to five seconds. Later diffs may move levels across a gap until a full snapshot restores continuity. Requesting the core's full state and refreshing from the venue are separate operations. A moving, recently copied book can be incomplete.

Single-level quantity and cumulative depth scale separately over the visible range. Zooming can shorten both without a cancellation. The ladder groups levels in multiples of the tick, rounding bids down and asks up while adding turnover at original prices. A pointer between levels needs a nearest eligible label on each side, searched in opposite orders. Preserve tie order and drop labels beyond tolerance. A nearest label need not be a tradable price.

Exchange Books excludes venues already charted on the tab and requires the exact instrument including multiplier and quote. In Classic a hidden group member with View access can fill an empty column, but cannot displace a tradable column still loading. The pointer must resolve the same market, grid, row, step and permission at the click. A shared 0.01 grid can show 100.03 where orders need 0.05. The ten-second check dates local application of the book supplying the midpoint. It cannot date a resting exchange order.

A column reports local queue acceptance. Waiting for a unique new UID could block a second deliberate click at the same price and still fail to distinguish two identical orders. Count both [entries and their protection](orders.md#dispatch). Switching account, market or process must not carry a confirmation to the new column.

### Which venue supplied the comparison?

Arbitrage reads enabled slots, distinguishes DEXes, excludes the chart's own venue and discards quotes older than 60 seconds when read. Among duplicates it favours the chart's core, then freshness. A missing quote can mean incomplete venue coverage. One known spot and one known future prove both exist. Calling a coin spot-only needs evidence about the other venues too. An empty configuration mask during startup need not mean the user unchecked everything.

Check two simultaneous quotes of one coin. A 250 ms cache keyed by coin can share foreign prices. A donor search that checked quote compatibility on the first read cannot establish units for the second pane. Cache prices in USD and convert for each pane. At 60,000 USD per BTC, 3,030 USD against 3,000 and 0.0505 BTC against 0.05 both give +1%. If the conversion rate is missing, the second comparison is unavailable. Check a dollar stablecoin such as USDE without a USDT market separately from an asset needing conversion. Use an own price stamped at receipt only for the same market and quote group. Otherwise the market's catalogue `p_last` can supply the midpoint, with ask as fallback. At 99/101, comparing 102 with 100 yields +2% before depth, costs or transfer constraints. The [entry limit](#which-price-is-last) can differ.

A click on the quote resolves an eligible market again, preferring the home group. It can navigate to another group without creating a shared comparison. Receiving a number gives no trading authority there.

### Which account opens?

Grouped Coins sums visible member values. A long two and a short two sum to zero with signed sizes. Summing magnitudes would give four, the same as two longs or two connections to one long. Check the individual rows. A single account reporting separate legs and no net size needs the larger leg for visibility, with equal legs still visible. A grouped size does not establish the [wallet total](cores.md#one-wallet-two-connections). Opening Assets and reaching Ready after a disconnect can each require a wallet request. Distinguish a new connection from a new session reusing its connection number. A refreshed price after a process change cannot confirm an old balance. Compare a fresh Spot reply with a still missing full market snapshot, then repeat after reconnecting under the same UID.

Coins prefers a member with orders or a position. Levels can pick A while Coins opens B. Coins turnover is in quote units, Levels can rank in USD. A level at 102 with price 100 is 2% away, one ATR if the usual range is 2 and four if it is 0.5. Ranking and drawing have separate switches. Pin a calculated level and remove its source. The local line survives unarmed. A background refresh of the same core can retain rows, but switching core or first requesting expanded listing data needs a result for the new selection.

The bell can show B's horizontal alert in A's cell on the same venue and market. Moving or deleting it follows B. Creating an alert follows A. Open a sloping level's menu at 102, choose after it reaches 103. The new horizontal uses the captured 102. B's existing 102.10 can suppress that choice at ATR 2 under the 0.1 ATR tolerance, but cannot transfer ownership.

## Canvas

Two [charts in a stack](workspace.md#what-belongs-to-a-tab) can share one window. They share neither a mouse target nor a drawing rectangle.

* A book change identifies a market. A general trade notification can wake ETH for a BTC trade without adding a point. Each pane has its own cursor. One ETH pane can append while another lost its prefix. A new provider, archive replacement or pan outside prepared bounds can require a full read. Pan without prints and check the high and low within the displayed cap. Including a clipped high can flatten the visible trades. Live camera lag follows recent median clock offsets. Pausing the camera need not freeze orders, report arrows or warnings.
* Wheel dispatch can leave a book scroll to Main, reserve a strip on a numbered chart's left axis or scroll a label column. Over the plot, zoom consumes the gesture. A trading strip can remain enabled without visible depth. Disable both and the book gesture loses its target.
* A left press passes controls and labels, drawing tools, assigned actions, trading, then ruler and pan. A deferred book press needs its own release. Distinguish a one-tick price shift under a still pointer from actual travel. Check the live line at release. Even a first 0.001% fill can leave the entry [cancellable but immovable](exits.md#phase). On very small prices compare a narrow but nonempty visible range below 10⁻⁹ with an empty one. A valid tick still need not clear a relative movement tolerance. While dragging a stop, check the pinned exit's size and percentage too. Holding cancel across removal should not repeat a missing-target warning. Hiding a panel drops unfinished presses, ruler, hover and order previews, but can finish an edit already applied to a figure.
* For navigation, compare two presses 300 ms apart on the same tile with one consumed by a close button or landing on a reused slot. With the tile's own double-click rule both presses must reach navigation on the same market within eight logical pixels per axis and strictly under 400 ms. Trading uses the system click setting. Changing one timeout can leave the other untouched.
* The panel places the GPU canvas and its text below the ordinary scene. Moving text above it can expose labels through menus. Check measured crosshair plates after book numbers, a hidden label and a hover card near either vertical edge. Frame and draw must clip to the current slot after resize and during cached redraw. A whole-surface copy can erase a neighbour. Empty intersections must stop before issuing a native clip.
* On DX11 a successful append can evict points already baked into the trades or volume image. Damage also depends on what left. Eviction damage can wait for a coalesced redraw. An unsuccessful incremental write invalidates cached images. Compare a full ring with a growing one. Metal can draw the book outside the cached base. Distinguish checking a revision, rebuilding geometry, drawing a canvas and [presenting a window](runtime.md#is-the-panel-doing-the-work).

## Layers

The order pass resets zones, horizontals, segments and markers even with no live orders. It appends session orders, archived lines, then remaining snapshot lines. A full report can displace a closed session order. A partial one still needs the missing end. The archived pass suppresses entry-fill arrows. Global sorting can change which end wins. A [trade window](reports.md#picture) supplies its own overlay. In Auto Overview, history from eligible peers in the same group and venue section can add arrows without changing the live target.

All passes use the pane's strategy styles. A nonzero ID takes precedence even with individual colour disabled. Only a missing ID allows a unique nonempty name. A line pattern applies from the segment count before **that order**. Put a solid line before a dashed stop and repeat with an archived order. Apply real and emulator visibility after retrieving history. Filtering in the query instead frees places under the row cap and can reveal older real trades just by hiding simulated ones. A visible line alone cannot establish a [tradable target](exits.md#phase).

**The price moved.** The nearest automatic levels can change before another candle closes. Hide a formation detected twice on one interval and check that the duplicate cannot take its place. Resegmentation cuts all four sequences at their own saved boundaries after drawings, news, trade markers, warnings and entry corrections. It replaces just the automatic tail, even with an empty result, then uploads the whole set. Only zones affect the baked base of these four.

**The upload is pending.** Changing a zone and submitting the same set again before upload must still repaint the base. DX11 keeps the pending set on a no-change call and can restore the retained one after device loss. Metal and wgpu accumulate dirty flags. Reusing a backend comparison instead of hashing zones separately is valid only if both full and automatic passes preserve this outstanding change. A marker-only edit can dirty the overlay while leaving the base reusable. Test both sequences with and without a pending upload.

**Hover moved.** Patching a trade marker must update the retained prefix and backend or the next price update will shrink it under a stationary pointer. Check the previous arrow too. A faded connector can require rebuilding. When a hidden tab returns, try a change to a drawing or an order caption with no new ticks. Local figures and already archived lines have no intrinsic need for a live connection.

**History changed.** Candle application can replace, patch or reject a tail. A rejected patch needs a fresh basis. Drawing magnets need matching market, core, settings, generation and actual rendered window. Try a DX11 window that shifted and a wide candle opening before the tolerance area. Its body centre or wick can still be close enough.

**The chart mark changed.** At one common chart price, a long one from 100 and a short one from 110 give zero signed quantity but +10 at both 102 and 120. The percentage uses gross entry cost. An extra long one without an entry price adds exposure, now 360 at 120, without supplying a profit. To catch a stale mark use the single long and pan back to 90 while the ring ends at 102. Expect +2 under current valuation. A full or lagged read may need the ring tail even when the ordinary append already has it. A delayed order row can change the age of a position without moving any line.

## Alerts

### Whose drawing crosses?

A draft belongs to a panel, core, market, tool and mode. Switching target interrupts it. Completing the shape stores prices and times in a local figure. The same gesture in [exit-zone mode](exits.md#moving-a-price-or-a-group) sends a command without storing a drawing. Editing a shared drawing from another core's view can change the original. A shared drawing has no single executing account, so it cannot be armed there. This differs from [seeing B's own alert in A's Levels cell](#which-account-opens).

Arming checks readiness and tool support, can supply the default strategy and shows local intent while queuing geometry for the market and object ID. Immediate refusal can restore the previous flag or remove a newly created bell line. Moving an existing drawing changes it locally before an armed update at release. Losing the connection at release leaves geometry to verify. A queued alert edit or removal lacks the 15-second trading deadline and can survive a temporary disconnect in the same client. A recognised market change can discard pending work. Removing the local drawing before queue acceptance could leave an armed alert with no visible control. Closing the pane releases demand without requesting deletion.

Time nodes and object creation time serve different purposes. For a sloped line compare both ends on machines three hours apart. A horizontal tests price alone. Where clock translation is supported, translate timed nodes in both directions and leave the creation stamp intact. An unknown offset can delay loading or require a fresh user action for timed shapes. Reusing the last estimate through a short disconnect differs from measuring the clock again.

For an ordinary one-shot remote alert at 100, a first check below sets the side. Touching 100 from 99 can leave it there. A subsequent move to 101 after the hold can trigger. Compare ordinary average price after more than a second with a trade-based check including extremes and averages after more than three seconds. Side can update during the hold. A brief excursion on the chart need never produce a signal. Conversely, with the market fixed at 100, moving the same armed horizontal from 101 to 99 after the hold can cross the remembered side. A new horizontal at 99 first records its side.

The core can send a detect with the object ID even without a strategy. Automated entry still requires [strategy and market permission](strategies.md#checked-running-and-allowed-to-trade), AutoBuy and the strategy's waiting period. A one-shot alert can be consumed in manual mode without an order. Changing colour while its removal is in flight must not rearm it. Persist cosmetic changes locally until an explicit alert operation needs the full geometry.

### What survives a reconnect?

Object updates and detects have separate switches. Detects alone can deliver a firing without the initial object list or its removal. Alerts alone can still admit alert detects. A card, a checked box, a stored drawing and an armed object therefore have four lifetimes. Only local readable drawings belong in the normal saved set.

Compare two saved alerts after reconnect. Objects return individually, without an end marker. A nonzero revision and five seconds of silence after the first object cannot establish that the second was deleted. Keep unknown state visible until a positive update or deletion. Different returned points leave the local price unconfirmed. After detaching a strategy, an echo of the old assignment cannot confirm the new geometry. A change from A to none and back to A cannot be ordered by ID alone.

Two fresh profiles can both draw line five. With shared numbering a local drawing can mask a different returned object. Deleting every matching number could disarm somebody else's alert, while deleting only checked lines can strand a real one. With separate server IDs, preserve local creation order for Undo. For legacy IDs check core, market, tool and creation time too. Before the first reply an armed legacy deletion can still address an ambiguous number. Once a conflict is known, keep the objects separate. An old menu must still address its original drawing. Two legacy objects of the same kind created within the same millisecond can remain indistinguishable.

An explicit disable also has to survive a late upsert. If the armed object still exists, deletion must still reach it. In the individual-update path an immediate queue refusal keeps the active local drawing. A later refusal needs a warning, since automatic replay could rearm a consumed signal. Test deleting the marked line before the first reply, deleting after a conflict and undoing the last **local** drawing after a remote arrival.

**Why can BTC still show a bell?** The screener follows the local alert flag. Deletions match core, market **and** remote object number. ETH number 5 and BTC number 5 on the same core are separate alerts. Seeing ETH alone still cannot confirm what happened to BTC.

### One detect, several decisions

The core reports an event. The terminal adds locally available strategy settings and receipt time. Session storage assigns sequence numbers and retains up to 2,000 events per core. Evicting an old row can clear the latest-market reference only if it still names that row. After initial synchronisation, send a loud detect then a quiet one for the same market before the next update.

* Cards pick the newest first, then check sound or alert, AddToChart visibility and expiry. A rejected quiet event can leave no card. Zero KeepAlert means one second for an ordinary card, the configured alert duration for an alert. A mini chart prepared afterwards belongs only to that card generation. It cannot reconstruct depth at signal time.
* Sound scans backwards for the first eligible fresh event per core under the quiet settings. The earlier one can still play. Strategy defaults resolve the switch and name separately. An alert can fall back to the global alert sound even after explicit NONE. Ordinary detects have no such fallback. Neither uses the card's one-second deadline. [Opening a trade](runtime.md#rows) has its own sound.
* Numbered tabs consider every new positive AddToChart, even a quiet event hidden from cards. Zero chart lifetime disables this timeout. Hover and recent input can postpone removal. Detached tabs have their own capacity decision.
* Main can use card admission, then chart lifetime for a named strategy and card lifetime otherwise. New charts go after the selection. A repeat renews a detect slot. Explicit opening takes it out of that pool. Only detect slots count against its limit and a protected selection can leave no victim.
* In Auto, clicking B's card while A is selected can switch to B before opening. Overview need not enter single-core mode. A Crowd card lacks that original address. Like news it must resolve a coin in the available scope, possibly requiring a choice. Recheck access when choosing. A list of movers can stay fixed until the search field closes. Compare typing SOL directly with using the same keys in a different keyboard layout. After correction, Enter must follow the visible query even if another panel has its own search open.

To find an actual trade, continue to the [order stream](runtime.md#rows). Neither a bell nor a card records a fill.
