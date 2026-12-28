# The market behind a chart

[Decision map](../DECISIONS.md) · [Connections](cores.md) → **Provider and history** → [Chart](#layers) → [Entry](orders.md) or [alert](#alerts)

Two accounts on one venue list ETH. Only B lists SOL. The trader wants one ETH feed, history for SOL and orders on B. Watching ETH alone misses the case that distinguishes a shared provider from a missing market. Open SOL too, then trace the candle request, the order and the data retained for replay separately.

| Question | What determines the answer |
|---|---|
| Why does one account have the chart but no order? | [Catalogue, quote and order rules](#provider) · [book subscriptions](#who-still-wants-the-market) · [Exchange Books click](#which-price-can-i-click) |
| Can changing history affect trading? | [Candle cache and Cancel All](#when-a-candle-request-changes-cancel-all) · [aggregation before another core trades](#which-trades-reached-the-reader) |
| Which price is right? | [Entry and phone](#which-price-is-last) · [stop replay](#what-price-did-the-stop-see) · [arbitrage](#which-venue-supplied-the-comparison) |
| Why did the level or volume move? | [Measured volume and estimates](#what-volume-measures) · [bar time](#candles-and-automatic-levels) · [account behind a level](#which-account-opens) |
| Why is the old line still there? | [Frame and pointer](#canvas) · [cached layers](#layers) · [armed geometry](#whose-drawing-crosses) · [reconnect](#what-survives-a-reconnect) |
| Why did I hear a signal but see no card? | [Detect consumers](#one-detect-several-decisions) · [desktop and phone](#one-signal-on-the-desktop-and-phone) · [trade permission](strategies.md#a-signal-without-an-order) |

## Provider

Start with the core and canonical market chosen by the trader. A news item may supply just a coin. A [Report click](reports.md#from-a-report-row-to-main) may supply a base ticker or full market. `resolve_market` searches a bounded catalogue, preferring the account’s reported quote for coin matching. Where possible prefer undated contracts and the requested quote, then a dollar stablecoin. A generated spelling still has to exist. A ticker can hide a lot multiplier, expiry or quote. A useful navigation match can fail the stricter [Exchange Books](#which-price-can-i-click) comparison.

| What is being read | Which core can supply it |
|---|---|
| Order size rules, trading tick and horizontal volume bins | `order_rule_provider` stays with the catalogue. Chart step sets a floor for bin width. Bubbles and ladder share `price_tick` with a book fallback. |
| Last trade, touch, depth and candle history | `market_provider` first takes an explicit Compact owner, then a quote override for this venue, then the catalogue provider. A catalogue quote wins over parsing, particularly for an opaque symbol such as `@107`. |
| Position, leverage, alert and trade command | The addressed account. A shared quote cannot make a missing instrument tradable. See [entry routing](orders.md#target). |
| Open P&L | Orders uses that account's list price. The chart [marks the same position](#which-price-values-the-position) at its own price, possibly from a different provider. |
| Historical public prints and the ticker used for a stop | [Recorded trades](reports.md#how-far-did-recording-get) can follow a narrower assignment. [Bid, ask and Mark](#what-price-did-the-stop-see) have a separate source election. |

On an ETH/USDC chart, `PriceStep` and `MaxOrder` in the caption follow the quote provider. Change just that route and the [buy limit](orders.md#price-and-size) and displayed step can change while lot rules, volume bins at the same price and venue deltas still follow the original catalogue.

### When sharing a feed loses a market

`reconcile_providers` operates outside the [workspace](workspace.md#scope). PerCore reads each client directly. Dedup groups by venue including DEX and account currency across windows. Hyperliquid spot Predict needs its own group because Crypto and Predict can publish disjoint catalogues under the same venue. An unknown currency joins USDT if present, otherwise the alphabetically first known currency on that venue. Recheck when the core identifies its currency. The recording key need not change with the election key.

1. **Election.** A Ready full core wins, then a silent Ready full core, then Ready Compact cores in the same order. Unknown mode ranks as full. Ties favour the incumbent, then another existing provider, then session order. This preserves retained trades. With nobody Ready the first member offers a route without promising data. A serving core can keep its place for less than three seconds after losing Ready. Restarting its feed loses the old rings immediately.
2. **Silence.** After a previously active stream goes quiet the SDK can try resubscribing after 15 seconds. The 30-second silence check watches the whole stream of Ready Dedup providers **without** a retention list. A quiet SOL on an active venue does not qualify. A split Compact owner might retain only quiet markets. Demoting a silent full core below Compact could blank every market outside the whitelist.
3. **Incomplete catalogues.** If Compact wins with at least two eligible Compact catalogues, `assign_markets` takes the core covering most unassigned markets, breaking ties by retained assignments then session order. With BTC/ETH on A and ETH/SOL on B only ETH is contested. A third core covering all three can serve every market.

The split participants keep their own catalogues. `owners_by_core` shares exact market assignments across that venue’s currency groups. A split group contributes individual owners instead of a blanket quote override. Thus a [new whitelist](strategies.md#two-effects-of-a-stopped-strategy) can move the feed used for a trade on another account without moving its order.

### When can old trades be resolved?

**Delisted but still identifiable.** Without a catalogue match the [Report row](reports.md#from-a-report-row-to-main) cannot open trade detail. Once the catalogue is nonempty and the venue identified, the tuner can try `unlisted_spellings` and take the first with a stored interval for that venue and DEX. An interval on another day can identify the market without [covering this trade](research.md#coverage).

A catalogue with no instruments in the account's currency can still be ready. A core's own list and its provider's can differ. An unknown-coin count cannot veto a later match after a catalogue update. [Cleanup](research.md#which-tapes-survive-cleanup) can protect several plausible markets while waiting.

### Who still wants the market?

Chart owners hold separate references for market, book and strategy filter text. Temporary mini charts also lease markets. A change or periodic reconciliation translates demand to provider and market. The feed can add books requested by an agent. Compare two ETH panes with one book each, then turn off one book. Depth can remain subscribed. Book-only mode still needs it. Hiding the second tab stops its frame but can retain its references.

**Two books, one filter readout.** Books combine demand. For filter text the most recent request wins the core's single slot. An [agent read](channels.md#which-state-was-read) can borrow it. If the trader switches from BTC to ETH meanwhile, `MarketProbes::restore` must request ETH. Restoring BTC would leave the current panel waiting.

**Candles off, bars still arriving.** The pane clears its bars. The subscription belongs to a provider and market. A tick chart on another account or a [phone watching through this desktop](channels.md#who-supplies-this-market) can retain the same pair in `set_open`.

Market and book have separate five-second grace periods after their last user leaves. Dropping the market releases candle history and outstanding request tracking. The provider can still receive trades. A book subscription can succeed before levels arrive.

Compact's trade list limits local retention while each subscribed core still sends its whole stream. Count received packets, retained points and [frames actually drawn](runtime.md#is-the-panel-doing-the-work) separately.

### When a candle request changes Cancel All

An hourly BTC chart and a minute ETH chart share a provider. Reading history uses the finest native interval requested there in the last 30 seconds. On its next read BTC can switch to minutes and build hours from them. Move ETH to another provider and the effect disappears. A separate backfill for native hours need not change the live subscription. At the serving core the live interval is shared **per market** across clients. Another terminal can change which interval is ready for the next request.

**Why can fewer requests change which orders survive?** Cancel All in core settings names no coin. On Binance Futures and Bybit the exchange call needs one. The same engine also fetches candles for every connected terminal. Its last selection fills that gap. Suppose B fetched BTC candles. Ask for ETH history, then confirm Cancel All on B with no override or intervening market selection.

| What happens to the ETH request | Symbol that can reach cancellation |
|---|---|
| A supplies it, or a local read needs no request to B | B can still cancel BTC |
| B answers from its own fresh continuous ETH candles of the requested interval | B can still cancel BTC |
| B must fetch ETH because the interval differs, the series has a gap or the last update is over a minute old | B can cancel ETH. The choice can change even before the fetch succeeds. |

**The scope error is in cancellation.** A data request gets to choose which position loses its take. A second terminal on the same engine can change that selection too. Follow [which orders survive](exits.md#which-symbol-reaches-cancel-all) on both symbols.

Exchange Entries inspects open exchange orders. The all-cores shortcut starts from unfinished rows of Ready cores. [Neither action](exits.md#cancel-which-orders) relies on the last candle request.

## Time and units

### Which trades reached the reader?

A public print can already combine quantities at the earlier price and time. In ordinary aggregation compare a same-side print within the chart step and less than 200 ms from either of the preceding two with one outside that step. Volume-based aggregation can instead combine a small addition at a different price. With a one-coin threshold, 2 at 100 followed 50 ms later by 0.5 at 102 can arrive as 2.5 at 100. A detector fed the original prints can still see 102. The terminal cannot recover the missing price by zooming.

Clients can share the lowest aggregation allowance. Connecting MoonTerminal with its zero allowance can disable volume aggregation even for a neighbour who requested it. Stopping trade delivery while keeping the connection alive need not remove that influence. This matters beyond the picture when B uses Moon Streamer from A as **its trading input**. That choice is independent of the window's provider.

* B has a buy at 98, follows the last trade at a 2% distance and moves away inside 1%. Bid stays at 100. Two sells reach A before transmission, 2 at 100 and 0.5 at 98.50, 50 ms apart. With the small addition combined at 100, the buy stays put.
* With a fine step and zero volume allowance, B can see 98.50. With fresh data and no other delay or adjustment it can request 96.53. A drop to 98 can fill the old buy until replacement, but misses the new one. A bid-only strategy sees no change. Inspect B's [order updates](runtime.md#rows) to tell a requested move from a completed one.
* Even a received block can leave a gap. If B recognises BTC and ETH but lacks SOL, a block ordered BTC, SOL, ETH can stop at SOL. ETH in its own block can pass. Compare the receiving catalogue and adjacent symbols before using a zero packet-loss count as evidence of a complete tape.

Archive and live trades can group the same volume differently. The primary trade ring replaces whole time intervals. For live data from 12:05 to 12:12 and an archive from 12:00 to 12:10, keep the archive through 12:09:59.000 and the live tail after it. If live starts at 12:11, keep the archive through 12:10. A late print inside the replaced interval cannot simply add to turnover. Outside it, arrival order still matters.

The SDK can repeat a whole archive after 15 seconds without progress. A busy ChartServer has a separate budget of three attempts spaced five seconds apart. [Replay](reports.md#picture) also has to decide whether all sources answered.

### Which price is last?

`MarketDataSource::latest_price` tries the last retained trade, then Last history, then the catalogue. Even an empty futures reader wins over the spot reader. A wrapped ring ends in the second slice if populated, otherwise in the first. The last arrival can still date activity when its price is unusable.

The touch comes from the catalogue. The chart can keep an earlier price, use the ring even with crosses hidden or show a book midpoint where nobody traded. A paused camera can lag all three.

Keep the catalogue at 99/101. A trade at 104 seven seconds ago and one at 102 one second ago both reach the same reader outside any archive replacement. Compare the first phone view with New Long outside the book on futures.

| Arrival | Rightmost phone point and freshness | Buy limit before rounding |
|---|---|---|
| 104 then 102 | 102, live | max(101, 102) × 1.003 = 102.306 |
| 102 then a missing 104 arrives late | 102, stale | max(101, 104) × 1.003 = 104.312 |

The phone sorts points by time but can date freshness by the last arrival's timestamp. Its stale threshold is five seconds. A newly displayed ask of 103 need not update the catalogue. Only the second limit could reach 103. Check that the late print was actually accepted. Sorting a picture cannot repair a decision already sent.

### What price did the stop see?

A list arrives at 12:00:02 with bid 98, ask 102 and Mark 99. A sell printed at 100. At a live Last of 100 the caption's `MarkDelta` is −1%. Replay measures the midpoint above Mark and gets **+1%**. Reusing the display calculation would reverse the signal.

* A deal chart draws recorded **Last = 100**, the midpoint, and **Mark = 99** at receipt time. `overlay_stored_price_lines` replaces ring points inside each recorded interval, holds values to its edges and breaks the line where a neighbouring point outside lies over ten seconds away. The ring still supplies points elsewhere.
* In [individual replay](research.md#what-the-exit-needs-from-before-the-fill), `QuoteTrack::recorded` subtracts one second from the list time. Suppose an armed long stop samples the book, with no smoothing, after both observations. With the sell stamped 12:00:01.000 the tie goes to bid 98. With the same sell one millisecond later the proxy wins at 100. A level of 99 can separate the outcomes.

  A short compares the ask with buys. Sampling can shift to a quote update within one and a half sampling periods. A fast stop follows its own rules.
* **Same prices, different stop.** Keep the later sell at 100. At 12:00:04 the list repeats in the same recording, with no intervening trades. Identical data adds no point. Change just the funding rate. Only that change is stored, but `codec::decode` restores a full sample with a fresh timestamp for the same bid of 98. At the first unsmoothed check after both lists, 98 now outranks 100 and can trigger 99. Last and Mark look identical in both runs.
* The entry model also asks whether Mark can change the shot corridor. `anchor_mark` requires a nonzero report value within 0.5 percentage points at the reference instant, fill for MoonShot and placement for other kinds. With 0.6% the model keeps that report value at the matching point and can follow subsequent readings. With 0.4% it lacks that anchor. A working ticker for exits can coexist with a fixed report delta for entry.

**How could the ticker be absent?** The price recorder elects one source per exchange and currency group on market-list arrivals. A fresh full owner keeps the group, a Compact owner yields immediately to a full one, and another sender can take over after more than five seconds of silence. This election does not split two Compact catalogues by coin.

A can keep publishing ETH while only B sees SOL. `on_prices_updated` takes only routed markets with a mark flag. The eight-second grace period runs from the group's last list. More ETH updates can extend a previously recorded SOL price without another SOL row. They cannot supply its first price. An explicit break ends the stretch.

A [saved deal chart](reports.md#how-opening-one-trade-changes-another-replay) can return Last and Mark for viewing without restoring the missing bid and ask. The tuner reads price history separately. Its deal loader reads quotes in the candle-cache branch. Check both inputs before concluding that adding trades reproduced the stop.

### What volume measures

Bubble aggregation groups by side and price step, or exact price bits without a step. It sums price times quantity. A 100 ms window runs from the first print. Buys at 0, 80 and 160 ms make two groups before screen merging. A sell at 80 ms makes another. No group identifies a fill of the trader's own order.

Label spans can ask for base quantity or quote turnover, elapsed time or a trade count, now or at a historical anchor. A live last-500-trades value need not exist under a historical cursor or for liquidations. Substituting five minutes under that heading changes the question. Period movement needs a fixed window. In a [trade window](reports.md#picture) check the replay's own source.

**How much traded under the ruler?** For a span under a minute the ruler can read retained trades. It checks that the first retained arrival reaches the start and the end is in the past. Include prints in `[start, end)` even if a late one follows a newer row. An old retransmission alone cannot prove coverage.

Exact prices at the ends can accompany an approximate total. The last hour has 720 five-second buckets. Seconds 1–3 can include one whole bucket and 4–6 two. Older spans can combine mini candles with a trade tail or fall back to candle estimates.

**Why does horizontal volume disagree with the ruler?** `PriceProfile::refresh` takes mini candles through their latest timestamp and individual prints strictly after it. A mini candle spanning 100–102 with 600 of buy turnover distributes 300 into each unit-wide bin. Two exact prints near 100 could put nearly all of it in one. With excessive spread the approximation concentrates at the midpoint. Changing the boundary can require rebuilding the trade portion to avoid counting it twice.

The chart’s `rolling_samples` then sums bins in overlapping price windows around each screen pixel. Adding those bars together counts turnover repeatedly. Even without prints, time expiry can drop bins, and zoom can change the sampling grid while the stored totals remain valid.

### Candles and automatic levels

`snap5_row_candle` treats a 12:05 five-minute snapshot stamp as a close, placing it at 12:00. `deep_row_candle` treats 12:05 as the start. Snapshot data can combine venue opening stamps and locally completed bars with closing stamps without an origin flag. Fixing a timezone cannot resolve that ambiguity. Check the original time, native interval, quote or base volume and current partial bar before merging by opening time.

**Replacing bars.** If a cache write is refused, retry from the original interval's rows. A new bar with the same key can replace an old one, whereas filling only gaps leaves an occupied key untouched. An hour and a five-minute row can share both the final timestamp and row count.

A delayed candle read is another case. Background jobs for a detect, phone, deal window or archive can wait their turn behind an older write. The drawing frame polling for a prefix must keep returning immediately. Compare a busy queue with a successful empty result before adding retries.

A venue fill for yesterday's hole on a one-minute chart can fetch five-minute bars. Four minutes may be too short and six enough. This pass avoids the most recent two hours and can use days beyond fourteen days. A known high and low leave [their order in a simulation](research.md#what-did-the-model-know-then) unknown.

**A flat day with a spike.** The daily range and 24-hour movement also answer different questions. Movement compares Last with the midpoint of an early usable five-minute bar and retains the path's extremes. Check the half-hour allowance at the start. A trip from 100 to 110 and back ends flat like a quiet day, yet the paths differ. Insufficient history can leave movement absent.

A just-closed hour may have eleven five-minute rows. The chart job and scanner allow up to five minutes for a late bar. Compare the newest closed bucket before and after the allowance. A late high matters, but on an illiquid market the row may never come. Distinguish retrying that bucket from missing daily history. When pacing requests, two DEXes can share a candle host. Four slow requests there need not delay an independent venue if capacity is tracked per host.

## Which book?

The protocol calls the primary book Futures even on a spot core. The additional Spot book can be SOL/BTC beside SOL/USDT. Compare the original pair, quote, price step and quantities with **both** present. Desktop and Station both read the primary. Substituting the extra book when the primary is missing could show depth in the wrong currency.

Revisions belong to each kind. If a reader caches one revision per provider and market, switching from one kind's revision 1 to another's 1 can leave the old levels on screen. Check the copied levels as well as the selected kind.

The SDK tracks sequence by market index and kind. Waiting for 42, it can hold 43 and apply both when 42 arrives. A gap over 800 ms at a subsequent check or more than 64 queued packets can mark the book damaged. Full requests are throttled to five seconds. Later diffs may move levels across a gap until a full snapshot restores continuity. Requesting the core's full state and refreshing from the venue are separate operations. A moving, recently copied book can be incomplete.

Single-level quantity and cumulative depth scale separately over the visible range. Zooming can shorten both without a cancellation. The ladder groups levels in multiples of the tick, rounding bids down and asks up while adding turnover at original prices. A pointer between levels needs a nearest eligible label on each side, searched in opposite orders. Preserve tie order and drop labels beyond tolerance. A nearest label need not be a tradable price.

### Which price can I click?

Exchange Books excludes venues already charted on the tab and requires the exact instrument including multiplier and quote. In Classic a hidden group member with View access can fill an empty column but cannot displace a tradable column still loading.

* On a 0.01 grid a venue with tick 0.05 can show a shared row at 100.03. `passive_price` refuses that row on this venue. It does **not** turn it into 100.00 or 100.05. On a coarser 0.05 grid with a 0.02 tick, 100.05 can instead become 100.04 for a buy and 100.06 for a short. Rounding depth for display still values the original level.
* A keyboard Long over a row and a mouse gesture bound to New Long use that row. A market gesture can submit an [aggressive limit](orders.md#price-and-size) instead.
* `current_target` rebuilds the column, grid and midpoint. A [changed binding](orders.md#which-price-did-the-pointer-choose) can invalidate an unchanged price. The ten-second check dates local application of the book supplying the midpoint. It cannot date a resting exchange order.

A column reports local queue acceptance. Waiting for a unique new UID could block a second deliberate click at the same price and still fail to distinguish two identical orders. Count both [entries and their protection](orders.md#dispatch). Switching account, market or process must not carry a confirmation to the new column.

### Which venue supplied the comparison?

A trader watching one market can see prices elsewhere even when that core receives no arbitrage feed of its own. The terminal pools available quotes by **coin**. Each donor core can contribute only coins it lists and venues it watches. Enabling the same venues on a second exchange can expand coverage. A donor's own price does not create a foreign row.

`arb_quotes` excludes the chart's own venue, distinguishing DEXes and spot from futures. On a scan it drops quotes over 60 seconds old. For duplicates the chart's core wins, then freshness, then the lowest core ID. A missing quote can mean incomplete coverage. An empty mask during startup need not mean the user disabled everything. Finding both spot and futures proves they exist. Calling a coin spot-only requires checking the other venues.

**What can two charts share?** The 250 ms coin cache holds foreign prices in USD. Each pane converts them independently. At 60,000 USD per BTC, 3,030 USD against 3,000 and 0.0505 BTC against 0.05 both give +1%. A missing BTC rate blocks only the latter. A dollar stablecoin such as USDE can work without a USDT pair.

**Why can their spreads move differently?** Only the same core, market and quote route can use the donor's price paired with the quote. Otherwise the comparison follows the chart provider's current catalogue `p_last`, then ask. With a quote override it cannot fall back to a different currency on the consuming core. A foreign price can stand still while the denominator moves. The [entry limit](#which-price-is-last) can differ from both.

A click on the quote resolves an eligible market again, preferring the home group. It can navigate to another group without creating a shared comparison. Receiving a number gives no trading authority there.

### Which account opens?

Grouped Coins sums visible member values. A long two and a short two sum to zero with signed sizes. Summing magnitudes would give four, the same as two longs or two connections to one long. Check the individual rows. A single account reporting separate legs and no net size needs the larger leg for visibility, with equal legs still visible. A grouped size does not establish the [wallet total](cores.md#one-wallet-two-connections).

Opening Assets and reaching Ready after a disconnect can each require a wallet request. Distinguish a new connection from a new session reusing its connection number. A refreshed price after a process change cannot confirm an old balance. Compare a fresh Spot reply with a still missing full market snapshot, then repeat after reconnecting under the same UID.

Coins prefers a member with orders or a position. Levels can pick A while Coins opens B. Coins turnover is in quote units, Levels can rank in USD.

A level at 102 with price 100 is 2% away, one ATR if the usual range is 2 and four if it is 0.5. Ranking and drawing have separate switches. Pin a calculated level and remove its source. The local line survives unarmed.

A background refresh of the same core can retain rows, but switching core or first requesting expanded listing data needs a result for the new selection.

The bell can show B's horizontal alert in A's cell on the same venue and market. Moving or deleting it follows B. Creating an alert follows A. Open a sloping level's menu at 102, choose after it reaches 103. The new horizontal uses the captured 102. B's existing 102.10 can suppress that choice at ATR 2 under the 0.1 ATR tolerance, but cannot transfer ownership.

## Canvas

Two [charts in a stack](workspace.md#what-belongs-to-a-tab) can share one window. They share neither a mouse target nor a drawing rectangle.

A book change identifies a market. A general trade notification can wake ETH for a BTC trade without adding a point. Each pane has its own cursor. One ETH pane can append while another lost its prefix. A new provider, archive replacement or pan outside prepared bounds can require a full read.

Pan without prints and check the high and low within the displayed cap. Including a clipped high can flatten the visible trades. Live camera lag follows recent median clock offsets. Pausing the camera need not freeze orders, report arrows or warnings.

### Where a gesture lands

**Open a detect in Main without buying it.** Hiding depth can leave a strip for limit orders. Hide the strip too. The live plot now reaches the edge. The pointer still names a market, but no longer picks an order price. [Tab](exits.md#a-command-in-flight) and line drags lose their targets too.

| Same spot on that preview | Who takes the input? |
|---|---|
| Ordinary double-click | `try_place_order_click` finds no price zone and lets navigation open Main. |
| Double-click explicitly bound to New Long | `try_action_click` consumes the binding even on refusal. No purchase and no navigation. |
| [New Long key](orders.md#which-price-did-the-pointer-choose) | Outside the price zone the key requests immediate entry on the hovered market. Hiding the strip leaves this shortcut active. |

* Wheel dispatch can leave a book scroll to Main, reserve a numbered chart's left axis or scroll a label column. Over the plot it zooms.
* A left press passes controls and labels, drawing tools, assigned actions, trading, then ruler and pan. A deferred book press needs its own release. A tick can move under a stationary pointer. Recheck the line on release. Even a 0.001% fill can leave the entry [cancellable but immovable](exits.md#phase).
* A nonempty visible range below 10⁻⁹ and a valid price tick still need not clear a relative movement tolerance. When dragging a stop, check the pinned exit's size and percentage too.
* Holding cancel across removal should not repeat a missing-target warning. Hiding a panel drops unfinished presses, ruler, hover and order previews, but can finish an edit already applied to a figure.
* For navigation, compare two presses 300 ms apart on the same tile with one consumed by a close button or landing on a reused slot. With the tile's own double-click rule both presses must reach navigation on the same market within eight logical pixels per axis and strictly under 400 ms. Trading uses the system click setting. Changing one timeout can leave the other untouched.

### What must be repainted

* The panel places the GPU canvas and its text below the ordinary scene. Moving text above it can expose labels through menus. Check measured crosshair plates after book numbers, a hidden label and a hover card near either vertical edge. Frame and draw must clip to the current slot after resize and during cached redraw. A whole-surface copy can erase a neighbour. Empty intersections must stop before issuing a native clip.
* On DX11 a successful append can evict points already baked into the trades or volume image. Damage also depends on what left. Eviction damage can wait for a coalesced redraw. An unsuccessful incremental write invalidates cached images. Compare a full ring with a growing one. Metal can draw the book outside the cached base. Distinguish checking a revision, rebuilding geometry, drawing a canvas and [presenting a window](runtime.md#is-the-panel-doing-the-work).

## Layers

### Which layers supply a trading line?

The order pass resets zones, horizontals, segments and markers even with no live orders. It appends session orders, archived lines, then remaining snapshot lines. A full report can displace a closed session order. A partial one still needs the missing end. The archived pass suppresses entry-fill arrows. Global sorting can change which end wins.

A [trade window](reports.md#picture) supplies its own overlay. In Auto Overview [all-core history](reports.md#from-a-report-row-to-main) can add arrows from peers. The [archive request](reports.md#where-was-the-order) still looks at the core of each actual pane.

All passes use the pane's strategy styles. A nonzero ID takes precedence even with individual colour disabled. Only a missing ID allows a unique nonempty name. A line pattern applies from the segment count before **that order**. Put a solid line before a dashed stop and repeat with an archived order.

Apply real and emulator visibility after retrieving history. Filtering in the query instead frees places under the row cap and can reveal older real trades just by hiding simulated ones. A visible line alone cannot establish a [tradable target](exits.md#phase).

### Which change invalidates the image?

**The price moved.** The nearest automatic levels can change before another candle closes. Hide a formation detected twice on one interval and check that the duplicate cannot take its place. Resegmentation cuts all four sequences at their own saved boundaries after drawings, news, trade markers, warnings and entry corrections. It replaces just the automatic tail, even with an empty result, then uploads the whole set. Only zones affect the baked base of these four.

**The upload is pending.** Changing a zone and submitting the same set again before upload must still repaint the base. DX11 keeps the pending set on a no-change call and can restore the retained one after device loss. Metal and wgpu accumulate dirty flags. Both the full order update and the automatic figure refresh can submit that second set. A replacement for `hash_order_zones` must preserve the pending change through `PlatformLayers::set_userdata` on both paths. A marker-only edit can dirty the overlay while leaving the base reusable. Test both sequences with and without a pending upload.

**Hover moved.** Patching a trade marker must update the retained prefix and backend or the next price update will shrink it under a stationary pointer. Check the previous arrow too. A faded connector can require rebuilding. When a hidden tab returns, try a change to a drawing or an order caption with no new ticks. Local figures and already archived lines have no intrinsic need for a live connection.

**History changed.** Candle application can replace, patch or reject a tail. A rejected patch needs a fresh basis. Drawing magnets need matching market, core, settings, generation and actual rendered window. Try a DX11 window that shifted and a wide candle opening before the tolerance area. Its body centre or wick can still be close enough.

### Which price values the position?

**Hide every trade arrow. Can B still change A's caption?** In Auto Overview with all-core history, `load_history_scope` sets the [eligible cores](reports.md#from-a-report-row-to-main) before skipping the query. `SessionPnl` in account currency and `SessionProfit` in USDT can both include B on this market. Both require known, matching account currencies even if the header counts B.

**Open P&L, liquidation price and [trading](orders.md#target) stay with A.** A holds one coin bought at 100. Its latest Orders snapshot has `p_last` 101. The chart gets trades from B at 103. Before fees, `order_pnl` on A can show +1 while the chart's caption uses its cached last price and shows +3. Changing providers can move that caption without touching the trade.

With a [matching short from 110](orders.md#why-the-displays-disagree) the combined +10 hides stale prices. Keep just the long. Pan back to 90 while the ring ends at 102. Current valuation should still show +2. A full or lagged read can need the ring tail too. A delayed order row can change position age without moving any line.

## Alerts

### Whose drawing crosses?

A draft belongs to a panel, core, market, tool and mode. Switching target interrupts it. Completing the shape stores prices and times in a local figure. The same gesture in [exit-zone mode](exits.md#moving-a-price-or-a-group) sends a command without storing a drawing. Editing a shared drawing from another core's view can change the original. A shared drawing has no single executing account, so it cannot be armed there. This differs from [seeing B's own alert in A's Levels cell](#which-account-opens).

The local drawing, **intent to arm** and **last message from the core** are distinct. `set_figure_alert` checks Ready and tool support and can supply the default strategy. It queues the full geometry for a market and object UID before changing local intent. Immediate refusal leaves an existing flag alone and removes a newly placed bell line. Closing the pane releases market demand without asking for deletion.

A queued alert edit or removal has no 15-second trading deadline and can survive a short disconnect in the same client. A recognised market change can discard pending work.

| What changed | What goes back to the core |
|---|---|
| Drag an armed line, lose Ready before release | Geometry already changed here. `reupsert_figure_alert` records `DifferentGeometry` on failure. The old price may still be armed. Another deliberate move can resubmit it. |
| Change the assigned strategy | An armed figure needs Ready and either sent or confirmed geometry. With different geometry the strategy action cannot silently move the alarm too. |
| Reconnect before the object returns | An unconfirmed armed local line cannot send a move through this path. A saved check is insufficient evidence of current geometry. |
| Change only the colour | The style stays local. Sending the whole figure could rearm a one-shot alarm whose deletion is on its way. |
| Remove a drawing with a possible live alert | Queue deletion first. Immediate failure leaves the drawing. A later failure still needs investigation on the core. Automatically replaying an upsert could recreate a consumed alarm. |

`shift_points` adds the core offset on send and subtracts it on receipt for timed nodes of segments, triangles and Fibonacci drawings. Keep the creation stamp intact for identity. A horizontal can pass before the offset exists. An outgoing timed edit can fail then, while an incoming timed object skipped for that reason can provoke a new snapshot request after the clock becomes known.

### Can moving a line trigger it?

For an ordinary one-shot remote alert at 100, a first check below sets the side. Touching 100 from 99 can leave it there. A subsequent move to 101 after the hold can trigger. Compare ordinary average price after more than a second with a trade-based check including extremes and averages after more than three seconds. Side can update during the hold. A brief excursion on the chart need never produce a signal.

With the market fixed at 100, moving the same armed horizontal from 101 to 99 after the hold can cross the remembered side. A new horizontal at 99 first records its side.

The core can send a detect with the object ID even without a strategy. Automated entry still requires [strategy and market permission](strategies.md#checked-running-and-allowed-to-trade), AutoBuy and the strategy's waiting period. A one-shot alert can be consumed in manual mode without an order.

### What survives a reconnect?

Object updates and detects have separate switches. Detects alone can deliver a firing without the initial object list or its removal. Alerts alone can still admit alert detects. A card, a checked box, a stored drawing and an armed object therefore have four lifetimes. Only local readable drawings belong in the normal saved set.

`FigureStore::apply_alert` resets a core by dropping remote-only figures and marking retained local ones unconfirmed. Local storage keeps local figures and preserves unknown records through a rewrite. The server publishes objects individually without an end marker. Receiving one and waiting five seconds cannot prove a second one was deleted.

1. Match core, market and remote object number. On upsert the tool and creation times less than one millisecond apart distinguish a returning object from a conflict. New arming can allocate a separate remote UID. A legacy line can still use its local number. Profiles that both drew line five may disagree about its meaning.
2. For a matching local line, keep its own geometry. Compare handle prices exactly and times within a millisecond. A different price leaves `DifferentGeometry`. While a change is `Sent`, an older strategy assignment cannot confirm it. A → none → A cannot be ordered by the final ID alone. A remote-only line instead takes the returning geometry.
3. On conflict a local drawing keeps its local ID, gets another remote UID and loses its check. The returned object gets a separate local ID. An old menu and Undo must still find the original, even though the remote arrival is newer. Two legacy objects of the same tool created within a millisecond can remain indistinguishable. A deletion arriving **before** conflict discovery lacks the tool and creation evidence.
4. Explicitly disable a local line and let an upsert overtake the deletion. In the same session the box can stay clear while `has_alert` still recognises a possible remote object, preventing sharing and ensuring subsequent removal still requests deletion. Resetting before that upsert returns the line to unconfirmed and changes what a positive echo can establish. A matching delete removes a remote copy but preserves the local drawing unarmed.

**Why can BTC still show a bell?** The screener follows the local alert flag. Deletions match core, market **and** remote object number. ETH number 5 and BTC number 5 on the same core are separate alerts. Seeing ETH alone still cannot confirm what happened to BTC.

### One detect, several decisions

The core reports an event. The terminal adds locally available strategy settings and receipt time. Session storage assigns sequence numbers and retains up to 2,000 events per core. Evicting an old row can clear the latest-market reference only if it still names that row. After initial synchronisation, send a loud detect then a quiet one for the same market before the next update.

* Cards pick the newest first, then check sound or alert, AddToChart visibility and expiry. A rejected quiet event can leave no card. Zero KeepAlert means one second for an ordinary card, the configured alert duration for an alert. A mini chart prepared afterwards belongs only to that card generation. It cannot reconstruct depth at signal time.
* Sound scans backwards for the first eligible fresh event per core under the quiet settings. The earlier one can still play. Strategy defaults resolve the switch and name separately. An alert can fall back to the global alert sound even after explicit NONE. Ordinary detects have no such fallback. Neither uses the card's one-second deadline. [Fills](runtime.md#why-did-a-fill-sound-before-the-row-changed) and [approach warnings](runtime.md#why-did-an-eth-bid-sound-when-btc-changed) have their own clocks.
* Numbered tabs consider every new positive AddToChart, even a quiet event hidden from cards. Zero chart lifetime disables this timeout. Detached tabs make their own [capacity and eviction decision](workspace.md#can-the-next-signal-evict-my-chart).
* Main can use card admission, then chart lifetime for a named strategy and card lifetime otherwise. New charts go after the selection. [Main counts only detect slots](workspace.md#can-the-next-signal-evict-my-chart). Opening the same chart by hand can free one.
* In Auto, clicking B's card while A is selected can switch to B before opening. Overview need not enter single-core mode. A Crowd card lacks that original address. Like news it must resolve a coin in the available scope, possibly requiring a choice. Recheck access when choosing. A list of movers can stay fixed until the search field closes. Compare typing SOL directly with using the same keys in a different keyboard layout. After correction, Enter must follow the visible query even if another panel has its own search open.

### One signal on the desktop and phone

Send a loud ETH detect with ten seconds of card life. Let desktop ingest it, then deliver a quiet ordinary ETH detect one second later with no sound. The next update depends on what each reader retained.

* Desktop considers only events after its per-core cursor. The quiet event fails `feed_admits` and supplies no replacement to the retained card. The earlier card can stay until its own expiry. If both events arrived **before the first pass**, the same newest-per-market rule would leave no ETH card at all.
* The [Mini App](channels.md#phone-chart) builds a fresh response from each ring on every request. The quiet event wins ETH and fails admission. The response lacks ETH even while the desktop shows the previous signal. The phone sorts surviving events by time before taking 48. Normal desktop arrivals update an existing slot in place and remove leading slots on overflow. Re-enabling AddToChart visibility can replay the desktop selection in time order.
* The sound cursor is independent and starts at the latest sequence on first observation. `play_detect_sounds` scans only newer events. Rebuilding cards cannot replay that first sound. The sequence can start over on a new host process.

To find an actual trade, continue to the [order stream](runtime.md#rows). Neither a bell nor a card records a fill.
