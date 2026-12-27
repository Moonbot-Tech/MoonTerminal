# MoonTerminal decision map

A trader asks why a Buy line is still cancellable after the position opened. Of ten coins, three filled and seven are still wanted. [The worker](decisions/exits.md#phase) can have both a position to protect and an entry to cancel. Now [the chart](decisions/runtime.md#rows) has the line before the table has the row. When the row arrives, both desktop and phone can show an [estimate based on all ten](decisions/exits.md#phase). The two displays share a calculation. The exchange fill, the local estimate and [the report](decisions/reports.md#identity) have different evidence.

The [product map](PRODUCT_MAP.md) locates features. The [architecture guide](ARCHITECTURE.md) locates components. Use this map to decide **what must remain true when changing one of them**.

## Experimental method

For a change spanning several owners, write the map in four successive passes. A small change can fit in a review. **Let the connections determine how far you investigate. Let the task determine how much you change.**

1. Start at the trader's request. Trace what already happens, including unchanged code. Identify the decision, its owner and the evidence available **at that moment**. Try solving it with what is already there. If the proposed change vanished, what would the trader lose?
2. Follow every consumer until an observable result or a point where the difference disappears. Track live values, copies, units and restart boundaries. Pick two cases differing in one fact that changes the right answer. A simplification must preserve **both** answers and remove real work or a second source of truth.
3. Give a fresh reader the task and the map without the debate that produced them. Work backwards from the result. Find a different route to the same symptom, a delayed answer, or a consumer the forward trace missed.
4. Resolve disagreements in code. Replay the distinguishing cases across the boundaries, including previously correct ones. Account for effects on other users of shared code, including the cost when the feature is idle. If two changes only justify each other, try dropping both. Record the reason, the counterexample and the route through the code.

For example, two orders with identical stops can swap assignments without changing the screen. [Different stops on those two orders](decisions/exits.md#stop-ownership) reveal whether the binding is correct.

A map is a starting hypothesis. The published branch and the actual peer determine behaviour. When a request leaves this repository, distinguish the parameters supplied, the acknowledgement received and the effect subsequently observed. Inspect the other side before claiming what happened there.

## Where the paths meet

A single manual entry gives the map its shape. Read down to predict the effects of a change. Read up from a wrong result until the observations diverge.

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
  Tuner -->|"proposal after review"| Setup
~~~

The most useful gaps in this graph are the missing arrows. A drawn line does not publish the Orders table. A complete table cannot repair missing report pages. A tape can explain the market around a fill without recording the trader's actual fill.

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

## Before changing a shared mechanism

* **Key or cache.** Identify the generation, scope and units its equality stands for. Compare [two processes at one address](decisions/cores.md#identity), [two providers of one market](decisions/market.md#provider) and [two accounts with one record number](decisions/reports.md#identity).
* **Batch, retry or timer.** Mark the first instant at which a delayed answer would change the decision. [Settings and orders](decisions/orders.md#dispatch), [an acknowledgement](decisions/reports.md#recovery) and [a picture](decisions/channels.md#pictures) have different clocks.
* **Rendering or allocation.** Identify the cheapest state that can change on its own. Check [hover without a new trade](decisions/market.md#layers), [a trade without a visible panel](decisions/runtime.md#rows) and [a scope change without a new balance](decisions/workspace.md#scope).
* **Selection or control.** Trace the action beyond what was visible. Compare [a list and its hidden members](decisions/strategies.md#checked-running-and-allowed-to-trade), [an explicit set and “all”](decisions/channels.md#control), and [an empty whitelist and an empty view](decisions/research.md#apply).
