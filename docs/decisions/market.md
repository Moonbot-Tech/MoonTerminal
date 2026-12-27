# The market behind a chart

[Decision map](../DECISIONS.md) · [Connections](cores.md) → **Provider and history** → [Chart](#layers) → [Entry](orders.md) or [alert](#alerts)

Two accounts on one venue show the same ETH. Only the second has SOL. A trader wants one feed for ETH, history for SOL and all orders on B. Choosing the first ready client for the entire window would seem to work until they open SOL.

## Provider

Follow four identities. The workspace allows **a trading core**. The catalogue identifies **a market** including quote, venue variant and contract. The coordinator elects **a data provider**. A pane holds **a particular generation of that data**.

1. [`reconcile_providers`](../../crates/moon-core/src/session/coordinator.rs) can map each core to itself or share data. Deduplication considers venue identity including DEX, market variant and currency. A workspace boundary limits commands independently of this election.
2. [`rank`](../../crates/moon-core/src/session/coordinator/election.rs) prefers a ready ordinary core, even a quiet one, over a ready Compact one. A brief lapse of the serving client has a three-second grace period. Check the next provider, subscriptions on the old one and what the pane retained across the change.
3. Compact catalogues can overlap without either covering the other. [`market_provider`](../../crates/moon-core/src/market/source/routing.rs) can override the route for a particular instrument. Compare it to [`order_rule_provider`](../../crates/moon-core/src/market/source/read.rs) when the chart has a price but the selected account cannot size an order. A ticker label that hides a multiplier or quote is insufficient as a routing key.
4. For [recovery of an old trade](../../crates/moon-core/src/session/lifecycle.rs), `latch_unknown` depends on evidence from the provider. A catalogue still in flight and a published catalogue that lacks the instrument require different decisions. Revisit the first row if a catalogue arrives while processing later ones.

[Chart and book owners](../../crates/moon-ui-gpui/src/backend/chart_refs.rs) retain demand separately. Closing one of two ETH charts can leave both subscriptions intact. Closing the last book can release depth while trades are still needed. The coordinator keeps demand briefly after release (five seconds). Check again after the grace period and after switching back. Distributing retained history across Compact clients alone cannot tell you how much data crossed the network. [Other readers](channels.md#pictures) may still hold the market.

**A visible book can be deliberately unavailable for trading.** In Classic, a group member hidden by the workspace can still have [View access](../../crates/moon-ui-gpui/src/panels/exchange_books/access.rs). [Column selection](../../crates/moon-ui-gpui/src/panels/exchange_books/columns.rs) excludes venues already at the charts and groups the rest by venue. A view-only listing can fill an empty column. It cannot displace a tradable column that is still loading. A different quote, a different instrument and a differently scaled contract also exclude a candidate. On a missing column check these decisions before investigating the connection. On a refused [book key](orders.md#target), keep the access check even if a price is visible.

## Time and units

| What the reader wants | Which evidence to follow |
|---|---|
| A reference for an immediate entry | [`latest_price`](../../crates/moon-core/src/market/source/read.rs) prefers the last retained trade from the selected reader, then Last history, then the catalogue. The presence of a futures reader selects it even when empty. A late older trade can be the last arrival. Its validity as a price and its timestamp are different questions. [`touch_price`](../../crates/moon-core/src/market/source/read.rs) takes bid or ask from the catalogue. |
| The price under a book click | Follow the [displayed column and price row](../../crates/moon-ui-gpui/src/panels/exchange_books/pointer.rs) to its own market. A composite grid of 0.01 can display 100.03 beside a venue with a 0.05 tick. Verify the venue's step, selected book and target before sending. Test with two books carrying different quotes. One available book can hide fallback to the wrong one. |
| The high and low on screen | [`read_chart_history_into`](../../crates/moon-core/src/market/source/history.rs) and the [pane](../../crates/moon-ui-gpui/src/chartdx/data_state/market.rs) use a time window and a display cap. Pan with no new prints. Including a high outside the retained visible slice can flatten all visible trades. Distinguish a clipped cursor, a prefix change and a newly appended print. |
| Volume under the pointer | [`market_volume_span`](../../crates/moon-core/src/market/source/volume.rs) separates trades from elapsed time, now from a historical anchor, and base units from quote turnover. A rolling total valid now cannot answer a historical time window. A trade-count request around an arbitrary past time can return no reading. In a [trade window](reports.md#picture) check the replay's own source. |

For example, keep a futures ask at 101. A print at 102 followed by a late print at 104 can give a [long limit](orders.md#price-and-size) of 104.312. Sorting the same prints by exchange time first can leave 102 last and give 102.306. If the best ask has moved to 103 by the time the order arrives, only the first limit can reach it. Verify that the late print entered this reader before blaming rounding.

### Candles and automatic levels

A one-minute ETH view can affect hourly BTC. The [deep history reader](../../crates/moon-core/src/market/source/history.rs) tracks recently requested native intervals **per provider** and chooses the finest request retained over 30 seconds. Inspect the provider, native rows, resampling and current partial bar. Changing the chart interval also changes the time each row occupies when drawing or snapping.

A just-closed hour can have only eleven five-minute rows in the cache. The [chart job](../../crates/moon-ui-gpui/src/chartdx/auto_figures_sync/job.rs) and the [scanner](../../crates/moon-chart/src/auto_figures/scan.rs) allow time for a late row before accepting a short bucket. Otherwise a bad extreme could stand until the next hour. On an illiquid market the missing interval may never have a trade. Verify the newest closed bucket both inside and beyond the five-minute lag allowance, then distinguish “wait and retry” on the chart from [missing daily history](../../crates/moon-ui-gpui/src/screener/level/scan.rs) in the screener.

## Canvas

Two [charts in a stack](workspace.md#what-belongs-to-a-tab) can share one window. They share neither a mouse target nor a drawing rectangle.

* [Wheel dispatch](../../crates/moon-ui-gpui/src/panels/chart/render_input.rs) can leave a wheel event to a scrolling Main stack over the book. A numbered chart has a strip along the left axis. A label column can consume a scroll itself. In the plot the chart takes the gesture and stops propagation. Compare the same movement over the book, axis and candles before changing the zoom calculation.
* [The panel](../../crates/moon-ui-gpui/src/panels/chart/render.rs) places the GPU canvas and its text below the ordinary scene. Opaque content above it can cover the chart. Putting the text above the scene can instead expose axis labels through a menu. A missing drawing and a covered drawing look alike.
* [Frame and draw](../../crates/moon-ui-gpui/src/chartdx/render_state.rs) use the current slot. With two panels check the first frame after resizing and a cached redraw. Copying the entire cached surface into the window can erase a neighbour even though each chart rendered correctly on its own.
* On DX11, a successful [append](../../crates/moon-ui-gpui/src/chartdx/combo.rs) can evict points that have already been baked into the trades or volume image. [Damage](../../crates/moon-ui-gpui/src/chartdx/combo/plan.rs) depends on what **left** the ring too. Eviction damage can wait for a coalesced redraw. An unsuccessful incremental write invalidates the cached images. Compare a full ring and a growing one, then trace the target backend before assuming the same cost elsewhere.

## Layers

The [order pass](../../crates/moon-ui-gpui/src/chartdx/data_state/orders.rs) gives session orders, archived lines and saved snapshots distinct roles. [`build_order_geometry`](../../crates/moon-chart/src/order_geometry.rs) applies a line pattern only to that order's newly appended segments. A dashed stop must leave the preceding solid line intact. The archived pass suppresses entry-fill arrows even when the live pass shows them. A time, a price and a line on screen do not establish a [tradable target](exits.md#phase).

**Price moved, only an automatic level changed.** [`resegment`](../../crates/moon-ui-gpui/src/chartdx/auto_figures_sync.rs) uses the counts of zones, horizontal lines, segments and markers before automatic figures were appended. Truncating to those four boundaries also works when the new result is empty. The boundaries belong to the geometry of this pane and market.

**Hover moved.** [`patch_trade_hover`](../../crates/moon-ui-gpui/src/chartdx/trade_history_sync.rs) can change a marker by index. The backend and the retained marker must both change or the next automatic-level upload will undo the highlight. A faded connector can require a rebuild. Rebuilding presentation and discarding the data that produced it are distinct costs. Check the previous arrow as well as the new one.

**History changed.** [`apply_candle_read`](../../crates/moon-ui-gpui/src/chartdx/data_state/market/candle_apply.rs) can replace, patch or reject a tail. A rejected patch requests a fresh basis. [Drawing magnets](../../crates/moon-ui-gpui/src/chartdx/figure_snap.rs) must see the same rendered window and candle widths, including a candle that started before the cursor's tolerance area. Try a shifted DX11 window and a wider last candle. A price line that looks right does not check either case.

## Alerts

Follow the drawing, the armed object and the detect separately. A [figure](../../crates/moon-core/src/figures/store.rs) can be visible through sharing. Its owning core, market and object identity determine what can be changed. Compare moving an existing alert from a shared market view with creating a new one there. For a sloping line check the times of both price nodes, independently of the drawing's creation time.

[`set_figure_alert`](../../crates/moon-ui-gpui/src/backend/figures.rs) can supply a default strategy, show the change locally and submit the object. Immediate failure can undo arming on an existing drawing. Failure while placing a new alert line can remove that drawing altogether. Closing a chart releases demand without necessarily deleting the remote object. On reconnect check the authority of the returned set, whether it has finished arriving, and the grace for an unsatisfied local edit. One returned object gives no evidence about the rest. Check cosmetic edits of an already fired one-shot alert for inadvertent rearming.

A received detect fans out to several consumers. After initial synchronisation, send a loud detect and then a quiet one on the same market before the next update.

* [Main](../../crates/moon-ui-gpui/src/chart_tabs/ingest.rs) can consider the newest per market before applying card eligibility. The later detect can displace the earlier one even when it gets no card itself. For an ordinary detect with KeepAlert set to zero, [admission](../../crates/moon-app/src/detects.rs) expires at one second from the feed's local timestamp. A full [Main stack](../../crates/moon-ui-gpui/src/chart_tabs/main_stack/detects.rs) with no eligible slot to evict can still refuse a new chart.
* Numbered destinations respond to positive AddToChart values independently of Main cards. Even a detached tab applies its own [capacity decision](../../crates/moon-ui-gpui/src/chart_tabs/add_stack/detect_cap.rs).
* [Sound](../../crates/moon-ui-gpui/src/backend/detect_sound.rs) scans backwards for an eligible new event per core, subject to quiet settings. The earlier one can still play. [Strategy defaults](../../crates/moon-core/src/feed/strategies.rs) resolve the enabled flag and name separately. A figure alert can fall back to the global alert sound when no name resolves, even after an explicit NONE. Ordinary detects have no such fallback. Neither uses the card's one-second deadline.

To find an actual trade continue to [strategy checks](strategies.md#checked-running-and-allowed-to-trade) and the [order stream](runtime.md#rows). Neither a bell nor a card records a fill.
