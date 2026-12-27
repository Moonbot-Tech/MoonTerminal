# MoonTerminal decision map

[Start from a change](#start-from-a-change) · [Follow a request](#follow-a-request) · [Start from the symptom](#start-from-the-symptom) · [Extend the map](#experimental-method) · [Existing checks](#where-an-existing-check-stops) · [Revision notes](#revision-notes)

**What else will change if we fix this here?** Suppose you improve the candle cache. The chart still shows ETH. Should you check which orders Cancel All will remove?

In this example the core that fetches candles also services a cancellation **with no symbol in the request**. Suppose the last fetch selected BTC there. A cache hit on ETH can leave BTC selected. A miss can select ETH. On Binance Futures and Bybit, with no intervening selection or override, the two otherwise identical requests can cancel orders on **different markets**, including a take protecting an existing position. If another core served the chart, that fetch cannot explain this cancellation. Follow the [choice of provider](decisions/market.md#provider) → [candle request](decisions/market.md#when-a-candle-request-changes-cancel-all) → [scope of each cancel command and what stays live](decisions/exits.md#cancel-which-orders).

This dependency is a reason to check cancellation. It does **not** make a cache-dependent target a requirement. Establish what the trader meant to cancel before deciding which behaviour to preserve. Use the [product map](PRODUCT_MAP.md) to find a feature and the [architecture guide](ARCHITECTURE.md) to find its components. Here, start with the first fact your edit can change. The links lead to the decisions that depend on it, including those made much later.

## Start from a change

| If you change… | Follow the effect beyond the edited code | What would reveal a difference? |
|---|---|---|
| Selection or a cached list of cores | [Auto, Classic and Overview](decisions/workspace.md#scope) → [wallet authority](decisions/exits.md#wallets-and-transfers) or [fleet Start](decisions/cores.md#what-did-start-start) | Remove the only selected core. An empty selection can now mean All. Compare balances, sell badges and transfer target in the same rebuild. A hidden core may also receive Start. |
| Matching by coin, venue or address | [Quote provider](decisions/market.md#provider) → [book and price units](decisions/market.md#which-book) → [entry](decisions/orders.md#price-and-size) · [wallet totals](decisions/cores.md#one-wallet-two-connections) | Two connections can show one wallet twice. Two contracts with the same label can have different quote units. Check the actual market, account and amount independently. |
| Sorting, deduplicating or batching ticks | [Arrival order and history overlap](decisions/market.md#which-price-is-last) → [order limit](decisions/orders.md#price-and-size) · [phone chart](decisions/channels.md#phone-chart) · [recording and replay](decisions/research.md#coverage) | Deliver an older, higher trade last. The rightmost point on the phone can stay put while the desktop's aggressive buy can reach a new seller. Check a second identical print in the same millisecond too. |
| A redundant-looking write before an entry | [NoManualStrategy](decisions/orders.md#dispatch) → [shared settings](decisions/strategies.md#writes) → [manual Join](decisions/exits.md#joining-exits) and [sale from Assets](decisions/exits.md#the-account-view) | The bare remote buy can be identical with the core switch on or off. Compare the [SL shown before the first fill](decisions/exits.md#before-the-first-fill) and who manages the **next** combined exit. A keyed Join has its own selection. |
| Units, presets or order construction | [Import](decisions/workspace.md#follow-an-imported-value-into-the-order) → [sizing and splitting](decisions/orders.md#when-one-click-exceeds-the-preset) → [stop assignment](decisions/exits.md#matching-a-later-stop-to-one-order) | One click can lead to several workers but only one local stop exception. Compare a direct order, a [trigger](decisions/orders.md#a-trigger-is-already-a-worker) moved across the market and one recreated there. |
| A fill flag, row order or UID lookup | [Current quantity](decisions/exits.md#phase) → [line and table clocks](decisions/runtime.md#rows) → [Take on the phone](decisions/channels.md#dragging-and-tapping-at-the-same-price) · [Join and hedge side](decisions/exits.md#moving-a-price-or-a-group) | After three of ten fill, a position exists while the bid can still buy seven. Drag, Cancel and Take need different answers. Repeat with an unfilled short ahead of two long exits. |
| Treating simulated rows as display-only | [Execution mode](decisions/orders.md#which-account-was-live) → [stop carried to a real position](decisions/exits.md#the-account-view) · [Panic](decisions/exits.md#panic) · [strategy sessions](decisions/strategies.md#session-limits) | Hide a simulated long with the tighter stop. Check the replacement exit, the other live bids after a sale and the next allowed trade. |
| Strategy identity, order or restore | [Copy vs edit](decisions/strategies.md#copy-or-move) → [still-open worker](decisions/strategies.md#an-old-exit-and-a-restored-id) → [shared exit](decisions/exits.md#joining-exits) → [report](decisions/reports.md#identity) | Restore the same ID while an old take is open. Compare the loss trigger and pause of each participant. One loss in the report can affect two later entries. |
| Reusing a drawing, an alert ID or a cached layer | [Chart layers](decisions/market.md#layers) → [crossing](decisions/market.md#whose-drawing-crosses) → [detect consumers](decisions/market.md#one-detect-several-decisions) → [message](decisions/channels.md#why-a-card-can-be-absent) | Hold price still. Move an existing line through it, then create a fresh line at the same destination. Only the old line has a previous side. Also check Undo after a remote alert. |
| History writer, backpressure or retry | [Feed and Cancel](decisions/runtime.md#can-a-history-change-leave-a-live-entry-on-the-exchange) → [durable frontier](decisions/reports.md#recovery) → [final copy during a move](decisions/cores.md#move-with-history) | A full queue can age out a cancellation. Skipping a page instead can move the resume point past a missing trade. Check both the live bid and the next restart. |
| Assigning a sale reason or dropping old tapes | [Manual vs automatic exit](decisions/research.md#who-decided-to-sell) → [retention](decisions/research.md#three-different-boundaries) → [sample](decisions/research.md#sample) → [next strategy write](decisions/research.md#apply) | A manual Panic can be recorded as a stop. An automatic reprice can look manual. A changed label can change which trades keep their recordings. |
| A read-only deal view or a history source | [Stored chart](decisions/reports.md#how-opening-one-trade-changes-another-replay) → [shared tape](decisions/runtime.md#when-a-deal-window-competes-with-a-download) → [replay](decisions/research.md#where-a-gap-matters) | Open one trade, then replay another on that venue and market. The window can add missing prints. A late point inside an already covered range can still be absent. |
| A timestamp, a total or a cache key | [Recovery](decisions/reports.md#recovery) → [calendar](decisions/reports.md#time) · [version history](decisions/strategies.md#history) · [valuation](decisions/reports.md#money) · [training](decisions/research.md#sample) | Close an older row without advancing the highest ID, hide it, then change only the exchange rate. A day, a strategy version and a training sample need different invalidations. |
| Reconnecting, switching groups or moving a service | [Process vs session](decisions/cores.md#what-came-back) → [station numbering](decisions/cores.md#station) → [delivery and pending protection](decisions/channels.md#the-order-was-sent-and-the-answer-was-lost) | A new process can take over the old address. [Sending A’s new name to Station](decisions/cores.md#can-renaming-a-change-a-pending-stop-on-b) can erase a pending stop instruction on B. A tape-window reload keeps it. |
| Reducing wakes, copies or redraws | [Order admission and retirement](decisions/runtime.md#rows) → [frame](decisions/market.md#canvas) → [next visible state](decisions/workspace.md#restore) | With the market quiet, change only a label or the selected core. Try hiding the panel and restoring it. Check another core sharing the consumer and a divider still being dragged. |

## Experimental method

For a complex change, extend the affected part in **four successive passes**. A small change can fit in a review. Let the connections determine how far you investigate. Let the task determine how much you change.

1. **Start with the trader.** Trace the existing path, including code the patch leaves alone. What has to change for the person at the screen? If you drop the proposed mechanism, which requirement goes unmet?
2. **Start with the first changed fact.** It could be the value, its owner, unit, order, timing or even how often a function runs. Follow each reader, copy, wake and later use until the difference disappears or changes an outcome. Pick two cases differing in one fact that should produce different answers. Predict both from the trader’s intent before comparing with the implementation. Include a case that must stay unchanged.
3. **Have a fresh reader go backwards.** Start from the outstanding order, balance, visible result or state after restart. Find another path that produces the same observation. What would distinguish them? Look for a consumer the forward pass failed to predict.
4. **Resolve the disagreement in code.** Check the actual producer and recipient. Compare both outcomes and the unaffected case. A simplification must preserve them and remove real work or a second source of truth. If you discover an unrelated defect, separate that decision from this change. Check idle cost too. Leave the deciding condition and the connections in the map where the next developer will enter from either side.

## Before changing a shared mechanism

Start at [the client settings tests](../crates/moon-core/src/feed/live/client_settings/tests.rs). A bare order switches Manual off first, an explicit strategy leaves the switch alone, and a core that keeps the switch on need not strand the order. These cases establish queue behaviour. To assess removing the write, keep the two entry results identical and vary the switch at [Join](decisions/exits.md#joining-exits). Observe which strategy takes the remainder. Even before a fill, a zero-ID row can [inherit its displayed stop](decisions/exits.md#before-the-first-fill) from that switch.

For a local example, [the Assets tests](../crates/moon-ui-gpui/src/panels/assets/tests.rs) cover pruning and scope. When reusing a query, check **when** it ran relative to [pruning the last selected core](decisions/workspace.md#scope). The list can grow from empty to all surviving cores during that call. The first list feeds sell badges. Reusing it for balances would also hide the newly eligible balances. Merely hiding the old core in a Classic preset keeps its selection.

**Where can we stop?** In [replay](decisions/research.md#where-a-gap-matters), with SellLevel off there is no next adjustment that could read its private list of bars. [Skip collecting and sorting that list](https://github.com/Moonbot-Tech/MoonTerminal/commit/61b0f6482206695ffce4826152d5b0fa76999996). Keep the source bars for EMA. A negative delay still schedules an adjustment, so treating every nonpositive value as off would change the exit. This is enough to remove work without inventing another cache.

### Where an existing check stops

| Existing control | What still needs following through |
|---|---|
| [Routing tests](../crates/moon-core/src/market/source/routing/tests.rs) distinguish explicit Compact ownership from a quote fallback. | The chosen price source need not own the order. Check which core received the [candle request](decisions/market.md#when-a-candle-request-changes-cancel-all) and which receives Cancel. |
| [Quantity tests](../crates/moon-core/src/feed/order_math/tests.rs) pass an unfilled flag and 25% into the helper. | [Live conversion](decisions/exits.md#phase) can already set the flag on a partial fill. Check the helper's **actual inputs** before changing its arithmetic. |
| [Start dispatch](../crates/moon-core/src/session/run_dispatch/tests.rs) distinguishes confirmed from unknown state. | Work back to the [core list and checks](decisions/strategies.md#checked-running-and-allowed-to-trade) sent by this particular button, including hidden rows. |
| [The report replica](../crates/moon-core/src/db/rep/tests.rs) resumes at its frontier and commits a checkpoint with membership. | A row can close with neither a new ID nor a membership change. Check [the next read of that open row](decisions/reports.md#same-last-record-three-results), then the day total, version and tape. |
| [Agent trace tests](../crates/moon-core/src/automation/order_trace/tests.rs) cover two new orders and an unaccounted old one. | The [phone's transition to a closed trade](decisions/channels.md#whose-line-and-whose-money) can choose by a different time. Two entries a minute apart can fill in the same second. |

## Where the paths meet

Three coins fill on a bid for ten at 100. At 101 a local estimate can show +10, then +3 after the remaining bid is cancelled and a take for three appears. Nothing sold. The estimate changed its quantity basis. To explain the number, read up from [the row](decisions/exits.md#phase). To understand the next click, follow the still-open bid and the position separately.

~~~mermaid
flowchart TD
  UI["Desktop or phone"] -->|"action and scope"| Entry["Trading core, market, side and size"]
  Market["Market data provider"] -->|"quotes"| Entry
  Rules["Order rule provider"] -->|"units and minimum size"| Entry
  Setup["Strategy and settings"] -->|"exit terms"| Entry
  Entry -->|"local command"| Queue["Feed command queue"]
  Queue -->|"new or pending entry"| Sequence["Client settings sequence"]
  Sequence -->|"entry after settings"| Core["Core and exchange"]
  Queue -->|"stop edits and cancellations"| Core
  Core -->|"worker snapshots"| Live["Live order stream"]
  Live -->|"lines or table batch"| Line["Line history"]
  Live -->|"table batch"| Rows["Orders and quantities"]
  Line -->|"new UID"| Stop["Local stop follow-up"]
  Rows -->|"fill and phase"| Stop
  Stop -->|"per-order edit"| Queue
  Core -->|"history pages and updates"| DB["Report replica"]
  DB -->|"close and value"| Totals["Totals and notifications"]
  DB -->|"trade identity"| Picture["Deal picture and replay"]
  Archive["Order traces"] --> Picture
  Market -->|"recorded prints"| Picture
  Market -->|"tapes for simulation"| Tuner["Tuner"]
  Picture -->|"saved prints may fill gaps"| Tuner
  Tuner -->|"proposal after review"| Setup
~~~

A drawn line does not publish the Orders table. A complete table cannot repair missing report pages. A tape can explain the market around a fill without recording the trader's actual fill.

## Follow a request

| Starting question | Follow the decisions in order |
|---|---|
| I pressed Long. Which account and which price? | [Window and pointer](decisions/workspace.md#scope) → [provider](decisions/market.md#provider) → [price and units](decisions/orders.md#price-and-size) → [order admission](decisions/orders.md#dispatch) |
| What will protect this entry? | [Manual and hook](decisions/strategies.md#manual) → [planned or fill-based take](decisions/orders.md#who-sets-the-exit) → [stop ownership](decisions/exits.md#stop-ownership) → [what survived](decisions/exits.md#phase) |
| Cancel, move, join, Panic or close the position? | [Line and worker](decisions/exits.md#phase) → [scope and hedge side](decisions/exits.md#scope) → [account exposure](decisions/exits.md#the-account-view) → [reported result](decisions/reports.md#picture) |
| Copy these strategies and start the selected ones | [Copy and identity](decisions/strategies.md#copy-or-move) → [checks and runtime](decisions/strategies.md#checked-running-and-allowed-to-trade) → [market and signal](decisions/market.md#alerts) → [next order](decisions/strategies.md#apply) |
| Reproduce the chart and test a different stop | [Own fills and market path](decisions/reports.md#picture) → [recording](decisions/research.md#coverage) → [effect of a gap](decisions/research.md#where-a-gap-matters) → [sample](decisions/research.md#sample) → [save to each target](decisions/research.md#apply) |
| Reconcile yesterday's profit across accounts | [Replica](decisions/reports.md#recovery) → [included trades](decisions/reports.md#which-trades-count) → [clocks](decisions/reports.md#time) → [units](decisions/reports.md#money) → [publication](decisions/runtime.md#publication) |
| Restore my layout, settings and shortcuts | [Tab inheritance](decisions/workspace.md#what-belongs-to-a-tab) → [import](decisions/workspace.md#import-and-edit) → [save](decisions/cores.md#save) → [restore](decisions/workspace.md#restore) → [next trade](decisions/orders.md#target) |
| Replace or move a core without losing track of it | [Identity](decisions/cores.md#identity) → [service and copy boundary](decisions/cores.md#updates-and-moves) → [readiness](decisions/cores.md#readiness) → [history](decisions/reports.md#recovery) → [station numbering](decisions/cores.md#station) |
| Run Telegram on the VPS and act from the phone | [Bot owner](decisions/channels.md#ownership) → [data profile](decisions/cores.md#station) → [delivery](decisions/channels.md#pictures) → [action target](decisions/channels.md#phone-chart) → [new state](decisions/runtime.md#rows) |

## Start from the symptom

| Observation | First distinction | Where the two paths separate |
|---|---|---|
| BUY, 30% filled, P&L on the full size | Worker phase vs filled flag vs remaining quantity | [Three out of ten](decisions/exits.md#phase) · [phone quantity](decisions/channels.md#phone-chart) |
| Start reached more strategies than shown | Filtered rows vs participating cores vs fleet button | [Selection](decisions/strategies.md#checked-running-and-allowed-to-trade) · [workspace](decisions/workspace.md#scope) |
| Tapped Take and an entry moved | Market fallback vs a specific order UID | [Phone gesture](decisions/channels.md#phone-chart) · [live legs](decisions/exits.md#phase) |
| Right chart, wrong account | Quote provider vs trading core vs owner of the clicked line | [Scope](decisions/workspace.md#scope) · [routing](decisions/market.md#provider) · [phone](decisions/channels.md#phone-chart) |
| Heard a signal, no card or order | Newest event vs newest eligible sound vs an actual worker | [Detect fan-out](decisions/market.md#alerts) · [runtime selection](decisions/strategies.md#checked-running-and-allowed-to-trade) |
| Stop appeared late or changed price | Waiting for UID vs waiting for fill vs stale configuration | [Follow-up](decisions/exits.md#stop-ownership) · [two writers](decisions/strategies.md#writes) |
| Cancel seemed slow | Old command vs blocked publication vs late frame | [Feed](decisions/runtime.md#feed) · [retirement](decisions/runtime.md#rows) · [line disappearance](decisions/exits.md#when-a-line-outlives-a-row) |
| Deleted history returned | Live replica vs offline connection vs archive | [Storage confirmation and resync](decisions/reports.md#why-deleted-history-can-return) · [identity](decisions/cores.md#identity) |
| Totals changed without a new row | Existing close, new rate or new day | [Frontier](decisions/reports.md#recovery) · [valuation](decisions/reports.md#money) · [calendar](decisions/reports.md#time) |
| Replay fills a take above its limit | Market already through on arrival vs crossing a resting take | [Arrival price](decisions/research.md#what-the-exit-needs-from-before-the-fill) · [recording](decisions/research.md#coverage) |
| A result with no completed tapes | Answered strategy pair vs all replies on a tape | [Comparison](decisions/research.md#sample) · [available history](decisions/research.md#coverage) |
| Chart repaints or a neighbouring chart disappears | Wake vs actual draw vs a blit outside the slot | [Counters](decisions/runtime.md#is-the-panel-doing-the-work) · [canvas and cache](decisions/market.md#canvas) · [stack ownership](decisions/workspace.md#what-belongs-to-a-tab) |
| Core package times out | First install on PC, install over SSH or update of a running core | [Machine doing the download](decisions/cores.md#updates-and-moves) · [version after restart](decisions/cores.md#readiness) |
| One loss alert for two connections | Restart in progress vs waiting for a turn vs two cores at one IP | [Readiness and warnings](decisions/cores.md#warnings) · [update queue](decisions/cores.md#updates-and-moves) |
| A warning remains but the graph is empty | Episode vs live and stored measurements | [Warning sources](decisions/cores.md#warnings) · [render layers](decisions/market.md#layers) |
| The bot answered but the deal picture never arrived | Report access vs eligibility vs printable data by deadline | [Notice](decisions/channels.md#why-a-card-can-be-absent) · [picture deadlines](decisions/channels.md#pictures) |
| The agent and desktop give different results | Serving host, replica and measurement time | [Agent evidence](decisions/channels.md#agent-requests) · [version history](decisions/strategies.md#history) |
| Settings came back after a restart | Last rendered value vs last applied edit vs last durable snapshot | [Persistence](decisions/runtime.md#shutdown) · [window pair](decisions/workspace.md#restore) · [configuration pair](decisions/cores.md#save) |

## Revision notes

The reference tree is [456ec6b07](https://github.com/Moonbot-Tech/MoonTerminal/tree/456ec6b075bf2679085129e6fcc3d216e7a63334). The map follows source paths, including observable behaviour at the peer boundary. Conditions such as a venue, mode or shared provider matter. They describe what **can** happen. To establish what did happen, match the actual request, process, order, reply and subsequent state. Use isolated fixtures without live accounts for trading cases.

When comparing versions, follow the relevant change with its neighbour. These are separate proposals relative to the reference tree. Check which ones are in your build.

* [Trade commands](https://github.com/Moonbot-Tech/MoonTerminal/pull/1860) and [settings](https://github.com/Moonbot-Tech/MoonTerminal/pull/1861) meet at order terms and assignment of protection.
* [Moves](https://github.com/Moonbot-Tech/MoonTerminal/pull/1863), [status](https://github.com/Moonbot-Tech/MoonTerminal/pull/1864) and [reports](https://github.com/Moonbot-Tech/MoonTerminal/pull/1869) meet at the last committed trade, the returning process and who can restart.
* [Replay](https://github.com/Moonbot-Tech/MoonTerminal/pull/1870) and [strategies](https://github.com/Moonbot-Tech/MoonTerminal/pull/1871) meet when a proposal becomes an order.
* [Station and messaging](https://github.com/Moonbot-Tech/MoonTerminal/pull/1872), [charts](https://github.com/Moonbot-Tech/MoonTerminal/pull/1873) and [workspace](https://github.com/Moonbot-Tech/MoonTerminal/pull/1874) meet at the owner of a line, a delayed action and the first frame after restore.
* For [simplifications](https://github.com/Moonbot-Tech/MoonTerminal/pull/1887), compare the old and new point of observation, including hidden panels, old files and the first event after inactivity.
