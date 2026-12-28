# Which window, which core, which edit?

[Decision map](../DECISIONS.md) · [Connections](cores.md#identity) → **Workspace** → [Chart](market.md) · [Entry](orders.md#target) · [Exit](exits.md#scope) · [Reports](reports.md)

A trader hides three buttons, switches from A to B and presses Long. Which instrument, account, dollar amount and take will go out? Even the first step can change the last two answers. Follow the decision each control makes when the trader uses it.

| Starting point | Where to look |
|---|---|
| The header moved to B. BTC is still on A. | [Scope](#scope) → [contract selection](#when-the-same-coin-changes-contract) → [keys and pointer](#one-pointer-three-decisions) |
| One chart on screen, several markets in Orders | [Stack and tab](#what-belongs-to-a-tab) · [price provider](market.md#provider) |
| Several Main charts, one trading key | [Panel, strip and group](#how-many-main-charts-can-take-a-command) · [Panic Sell](exits.md#panic) |
| The same coin offers different bans | [Where the menu opened](#which-cores-does-the-coin-menu-reach) → [who can undo the write](strategies.md#what-undo-can-remove) |
| A preset changed the next trade or the open positions in Report | [Lite](#when-hiding-a-button-changes-the-next-order) · [Auto and Classic](#who-else-gets-a-preset) |
| A wallet is visible without its sell badge | [When All changes](#when-removing-one-core-adds-another) → [transfer authority](exits.md#wallets-and-transfers) |
| A value came back after Save, Cancel or restart | [Import](#follow-an-imported-value-into-the-order) · [live edits](#where-a-draft-stops-being-private) · [restore](#restore) · [tray](#closing) |

## Scope

A group owns a window. A connection belongs to a group. The rail can list cores from several groups under one exchange or server. Folding that heading changes what fits on screen. It leaves the chosen core in place. A click on B in another group can switch **B's window** to Auto and give it the selection and singleton focus. It does not move B to the window from which the trader clicked.

| Question | Decision | Distinguishing case |
|---|---|---|
| Which rows should this group panel show? | `resolve_group_scope` intersects Classic's retained All or explicit set with available members of this mode. Auto temporarily takes one valid selection, otherwise Overview takes the available group. | A saved Auto choice whose session or window is missing can become effective again when it returns. Choosing Overview explicitly removes it. The retained Classic filter survives both. |
| Can B appear before it connects? | The live set starts from sessions. The configured set starts from enabled configuration. Both apply membership. Availability of a session and its readiness to send a trade are separate. | Open a historical page while B has no session. A report can include B without a live balance or an eligible [feed command](runtime.md#feed). |
| Which core owns the controls? | `active_trade_core` tries the valid Auto pick, the remembered Classic choice, the leading chart and then the first displayed group core. `scoped_trade_core` yields no target in Overview. | In Overview, leverage can have no target and the Manual shortcut declines. An enabled B shortcut can still change one active scale. With no earlier choice, sorting cores can change that fallback. |
| Which window owns a singleton? | `WorkspaceFocus` tracks interaction, including detached windows. Analytics and Strategies can follow the last live Auto owner. Closing that group clears its ownership. | Moving focus can change a query without changing either group's saved selection. An explicitly scoped standalone Report keeps its request. Global Assets and Profit Monitor have their own scopes. Check [fleet Start](strategies.md#checked-running-and-allowed-to-trade) separately. |
| Is an earlier action still valid? | Identify the captured group, core, data and current permission at the point of use. `workspace_action_allows_core` checks a supplied group against live membership, mode and Auto scope. An unscoped call bypasses this check. | Open an order or sale on A, then select B. The old dialog cannot acquire authority over B by redrawing its header. A [trade log](reports.md#picture) can still finish reading A. |

### When the same coin changes contract

In Classic a Main transition from A to B remembers B. Changing only BTC to ETH on A leaves the previous choice alone. Startup can install the restored chart without making a fresh selection. Auto uses the rail temporarily. Going back to Classic can thus restore an earlier toolbar owner.

On an Auto switch, `sync_auto_workspace_chart` searches the target core for the current market identity. A compatible exact market name wins first. If that fails, `pick_market_for_identity` keeps matching identities, prefers instruments without expiry if any exist, then tries the previous quote, a USD stable quote and finally the first name in sorted order.

* Keep BTC's identity. Offer a dated BTC/USDT and an undated BTC/USDC on B, with neither raw name equal to A's. The undated USDC market can win **despite** the old USDT quote. Restore a compatible exact name and the choice can reverse. Follow the selected raw market into [prices and sizing](orders.md#price-and-size). On spot, [the account currency](orders.md#target) can still rule it out.
* Remove every match. A can remain visible while B owns the controls. Repeated frames skip the same failed attempt. Overview by itself makes no instrument choice. During the gap compare an [entry](#one-pointer-three-decisions) with a [Panic Sell button](exits.md#panic) still showing A.

**What retries without another click?** `market_catalog_revision` can fire when the catalogue arrives or its provider changes. Each strip subscribes in `ChartTabs::new`. That notification clears the failed attempt and retries the switch even if the trader never touches the rail again.

An ordinary request to open Main already carries the producer's core and market. A group-owned request loses authority if that core leaves the group or scope before consumption. An unscoped request can follow the core into a new group. An incoming detect card can **change the selection first**. Detects still admits group events while Auto shows a single core. Opening a card from B can therefore succeed where a restricted go-to on the same market refuses. Compare [what else sees the detect](market.md#one-detect-several-decisions).

### When removing one core adds another

In Classic Assets, select only A. B is also in the group. Compare two ways of losing A.

| Change | First query | After `reconcile_retained_assets_state` |
|---|---|---|
| Hide A by workspace membership and leave its session in place | Empty intersection | A is still a valid retained selection. B stays out. |
| Disable A in Connections without removing the row | Empty intersection | Its session disappears. Pruning the last retained ID restores this panel's convention for All. The second query includes B. |

**Why B can have a balance but no sell badge.** Disabling A keeps the window. `AssetsView::rebuild_cache` takes the cores for sell marks, wallet requests, Compact and idle money **before** pruning, then collects holdings and totals **afterwards**. The badge and balance can therefore describe different accounts.

A visible panel can rebuild twice before the next frame. A hidden panel folds pending work into a single rebuild on return and can expose the mismatch. Deleting the connection can recreate the window altogether. Check [which wallets count](cores.md#one-wallet-two-connections) separately.

Elsewhere an explicitly restricted empty query must stay empty. `query_core_ids` can supply a no-match ID to a reader that interprets an empty list as unrestricted. Membership captions count eligible members before and after display rules. Distinguish a zero balance, a futures-only group and a preset showing zero of three.

### What does clearing Profit Monitor restore?

Enable filtering from Profit Monitor. In a Classic group with A and B, restrict Orders to A and Report to one strategy on A. Click a core in the monitor, then click it again to clear.

* **C outside the group.** `apply_core_broadcast` ignores an empty intersection. Orders keeps A. Clearing sends an empty selection, which releases the restriction. The next [coin menu](#which-cores-does-the-coin-menu-reach) can now include B.
* **B inside the group.** Report drops A's last selected strategy. Clearing brings A back with **all** strategies eligible under the [other filters](reports.md#which-strategies-count-today). A standalone Report ignores the broadcast.

Auto can mask a changed Classic selection until the trader switches back.

### Which cores does the coin menu reach?

In Classic, A and B both list ETH. Only A has an order. Its line and the padlock on the same chart both open a `ChartLine` menu. The line offers A alone. The padlock can offer **both cores**. Follow `CoinMenuCtx.selected_cores` back to the control that opened the menu.

| Opened from | Candidates for a group ban |
|---|---|
| Order line | The order's core alone. |
| Chart padlock | The chart's effective group scope. After switching to Auto B, a stale lock on A cannot open the menu. A lock held by a temporary ban alone lifts it directly on its core. |
| Orders | The table's effective core filter, even if B has no matching order. |
| Assets | The cores the panel queries, which can include other groups in global Assets. |
| Report | In Auto Overview, narrowing **inside Report** to A leaves A+B eligible for a ban. Selecting A on the workspace rail limits it to A. An empty standalone selection reads all cores but supplies no group targets. See [the displayed row](reports.md#from-a-report-row-to-main). |
| Screener | Displayed sessions admitted by the source filter. A grouped row further limits these to its members. |

**What stays on A?** [Cancel](exits.md#phase) keeps the captured target. [Edit](exits.md#which-fields-travel-together) can open a later phase. Orders omits order actions unless the stored UID and phase still match the row. [Join](exits.md#joining-exits) addresses the market and side. [Reset Session](strategies.md#session-limits) addresses the market. A strategy blacklist edits one strategy. None expands with the core filter.

**Which cores can take the ban?** A permanent ban uses each core's spelling of the coin. A temporary ban needs a market. Each group option for a single coin needs at least two resolved targets. A Report ticker can survive delisting without a market or a blacklist action.

**Lift a temporary ban from A's row.** Orders includes A and B. Only B has banned ETH. `held_ban` captures the cores with bans when the menu opens. The menu shows a countdown only for the clicked core. Here it shows none, yet Lift addresses B alone.

**Several Report rows.** Permanent additions can expand to selected cores. Temporary bans stay on the rows' own markets.

**Change cores with the menu open.** Open a ban for A+B in Orders. Narrowing the Classic table filter to B leaves both targets eligible. Selecting B in Auto blocks the **whole** A+B action. `workspace_action_allows_cores` checks each captured core against live group membership, display and Auto scope. It never rebuilds the set from the table filter.

Global Assets, standalone Report and Screener supply no group for this check. Once admitted, the writes can succeed or fail independently.

The single-coin permanent toggle reads the lists again at the click. If every target lists the coin, it requests removal from all. A mixed set requests addition across the set. See [pending edits and Undo](strategies.md#what-undo-can-remove).

**Where listed** searches across sessions independently of that selection. Even from A's order line the trader can find a ban on B. The dialog checks B's own current group before opening its settings or removing the ban.

**Compare** starts from the clicked market. A new tab adds matching markets from displayed cores in its group, once per [tape provider](market.md#provider). Reopening a matching comparison can reuse the old set.

**Load History** appears on the chart when its provider's automatic download is off. At the click `request_server_chart` resolves the provider again. A's history can come through B while Reset Session still goes to A.

### One pointer, three decisions

**A has keyboard focus. The pointer is over B in another group.** New Long tries Exchange Books first, even in another window. The panel can claim the key over its picker or an empty band and report no row. On a chart the price row can claim the limit. A refusal there ends this route. Falling through would turn a rejected limit into an immediate [entry](orders.md#target). Outside the [order zone](market.md#where-a-gesture-lands) the same key asks for immediate entry. B still supplies the market **and its workspace**. A historical trade viewer handles scale and SuperZoom but declines trading.

For Cancel Buy, [Panic](exits.md#panic) and Join keys, `aimed_target` uses a hovered market if its core belongs to the receiving group, even across windows. Otherwise it tries the [receiving window's target](#how-many-main-charts-can-take-a-command).

A same-group hover over Main carries Main's scope. If the rail has made Main ineligible, refusal ends the action. A numbered chart's hover and a detached fallback can pass no Main scope here. Do not generalise this to entry or [Tab over an order line](exits.md#a-command-in-flight). A chart disappearing under the mouse can also suppress the shell's unique fallback until fresh motion. `ChartPointerGuard` distinguishes the window and switch generation.

**Rest over ETH, cross BTC briefly, leave the stack.** In a numbered stack with two charts and no anchor, Cancel Buy can target BTC while the pointer crosses it. Exchange Books can still follow ETH. Off both charts there is no unique key target. `TabCharts` carries separate answers for keys and books. Closing ETH and reopening it loses the old rest. With a comparison anchor the fallback has a target again.

**Detach B's only chart while A owns the toolbar.** A core-wide Cancel Buys there can take B from the detached target. B2 and S2 instead resolve the group's active preset owner at the write. With personal settings on B, [the next entry there](orders.md#target) can keep B's previous amount. With both sharing, one edit can affect both. Cancel Buys on All Cores starts from [Ready cores](exits.md#cancel-which-orders) even if the chart has no unique market.

## What belongs to a tab

**Five opens, five markets, one visible.** `MainChartStack::open_or_focus` reuses a (core, market) pair or appends it. Fullscreen can hide four while [Orders](runtime.md#rows) still needs the full set. The Auto rail's `replace_or_focus` can instead replace the active slot on a miss. The outer stack decides which charts survive. Each chart owns one market, its [input and drawing](market.md#canvas). An open can carry report history, timeframe and a request to raise the native window. Revealing a dock tab, switching history and gaining focus have separate effects.

### How many Main charts can take a command?

Put BTC and ETH side by side in Main. Leave ETH active and move the pointer off both. A [market key](#one-pointer-three-decisions) can still act on ETH. BTC's Panic button acts on BTC. `ChartTabs::screen_target` picks the strip's fallback.

| Tab on screen | Key target away from the charts | Effect on the header |
|---|---|---|
| Main | Its active chart, even with several markets on screen. | The active chart can change the [remembered core](#when-the-same-coin-changes-contract). |
| Attached numbered or custom tab with a comparison anchor | The anchor. | The anchor can lead the header too. |
| Ordinary numbered or custom tab | Its only live chart. With several there is no fallback to Main. | The previous leader can remain. |

**Report covers the entire Charts panel.** `host_visible` goes false. Close Active skips that Main. The group can still have a published key target, so [Panic](exits.md#panic) can reach it if the pointer and workspace checks pass.

**What if a layout adds a second strip?** A standard preset can name Charts once. [Dock restoration](#restore) starts one Main stack per saved Charts panel without reopening its markets. If a layout creates two independent `ChartTabs` in one group, the same request can reach one strip or both.

| Action or reader | How many strips participate? |
|---|---|
| Open Main | The first eligible strip to take the pending request consumes it for the group. |
| Close Active | Each visible strip showing Main in that group can observe the same revision once and close its own active chart. |
| Apply chart tabs from a preset | `preset_charts` holds the last strip registered. The group key target can come from a different strip that published later. |
| [Orders](runtime.md#rows) and Auto navigation | Each stack replaces the group's `main_open_markets` for highlighting and sorting. Close Active can empty this list and request Report in Auto while the other stack still has charts. |

### Can the next signal evict my chart?

Two cores can send the same `AddToChart` number. Group, number and bucket locate the stack. A common `chart_bundle` can bring both into the same one, including a detached window. Changing the bundle redirects subsequent detects. `ChartTabs::ingest` advances the per-core cursor before attempting insertion. Freeing a slot does not replay an event that was dropped at capacity. A [card, sound and automatic chart](market.md#one-detect-several-decisions) can therefore disagree.

Set a limit of one, enable Main detects and open BTC by hand. Let an eligible ETH detect arrive.

* **Main** counts only live detect-owned slots. BTC can remain and ETH can join it. Selecting a detect protects it from eviction. Explicitly opening that same market via `open_or_focus` goes further. It adopts the chart, ends its automatic lifetime and frees a detect slot without removing the chart. A repeat signal then leaves it alone. Merely focusing an existing chart via the rail does not run that adoption.
* **Numbered tab** counts every live slot. A manually added BTC can occupy the one slot without being a victim, so ETH is dropped. A repeat detect for BTC itself is admitted before checking the limit. `AddChartStack::open_coin` updates ownership and lifetime even on a match. Once unpinned and idle, BTC can become a victim for the next ETH. A personal list does not acquire a detect cap from Apply to All.
* A zero cap means unlimited. An absent override resolves to eight. At capacity, eviction needs permission and an eligible oldest detect. Pinned or in-use charts have no eviction rank. The independent expiry timer also waits through pointer presence and recent input. `UseTrack` rechecks hover after five seconds and can protect the chart for two minutes after interaction. A repeat refreshes the deadline. On expiry the chart releases market references and clears unused history. Check [other subscribers](market.md#who-still-wants-the-market) before expecting an unsubscribe.

**Can a refused buy cost the next signal its slot?** Let BTC fill the only detect slot on a numbered tab with eviction and Auto-pin on order enabled. A limit or pending entry from that chart pins BTC on [local acceptance](orders.md#which-order-appeared). Even if the core refuses, ETH can still be dropped. A Market gesture or a limit from Exchange Books skips this pin, leaving idle BTC replaceable.

In a horizontal comparison the anchor supplies the Y window and reference price to followers, which can show just a book. The [tab type](#how-many-main-charts-can-take-a-command) decides whether that anchor also leads the header and keys. Closing a follower keeps that relationship. Removing the anchor ends it.

A held, vacant slot can outlive its market. Count live charts, then check scale, the armed sell zone, [key target](#one-pointer-three-decisions) and subscriptions after expiry or eviction. When a neighbour closes, follow the active pair through reindexing. When the active chart closes, look for the successor.

### Who else gets a preset?

A Classic window remembers its own preset. Auto shares the choice and dock arrangement. Switching saves the leaving view's edits and resolves the destination with remembered edits for each group. `preset_blocked` checks for an order drag or editor in the affected window and, for Auto, other open Auto windows. A group-less order editor can block every switch. Changing the rail selection within Auto need not switch mode or preset. A dialog still needs its own check on use.

* **Top tab.** An Auto preset can set it for other Auto groups, even closed ones. After application, selecting Assets here can leave Report selected there. Delayed dock activation events during restore must not overwrite that choice. Unknown saved names fall back to Report without rewriting the name. Language changes instead rewrite registered window titles across groups.
* **Open positions.** The built-in Full Auto preset gives the docked Report a separate shared `AUTOPILOT_FILTERS` preference for Show Open. Switching away can bring back the previous dock value. Switching back can restore a deliberate Off. Reset goes to On and records the previous value for Undo. Scoped or detached reports bypass this switch. Check [which rows count](reports.md#which-trades-count) before looking for missing fills.
* **Chart defaults.** An override on a tab, a default for a tab kind and applying to existing tabs have different reach. Splitting common defaults can change the layout and still leave the destination needing its first edit. Compare an untouched sibling, one with an override and a newly created chart. Edit the tab label or price step while detached and inspect the owner after repinning. Preserve the current chart's scale separately from what the next chart inherits. The same time width should survive a change of monitor refresh rate.

### When hiding a button changes the next order

Take a shared scale with B3 = 250 USD, B6 = 2,500 USD, S6 = 5% and main TP = 1%. Select B6 and S6. Enable Lite with three size and three sell buttons. Compare a **resting** bare buy at 100 before core limits or [splitting](orders.md#when-one-click-exceeds-the-preset).

| Policy | What the next click can send | What happens to B6 and S6 shortcuts |
|---|---|---|
| Silence hidden hotkeys | 250 USD and a planned sell at 101 | The hidden selections are consumed without action. |
| Keep hidden hotkeys available | 2,500 USD and a planned sell at 105 | Both can still select their slots. The built-in presets specify this policy. |

With silencing enabled, `bound_trade_selection` clamps size to the last visible button and clears a hidden S selection back to main TP. It preserves the six stored **values**. Showing all six again leaves the changed **selection** in place. A strategy can still [own the sell](orders.md#who-sets-the-exit). A previously queued order already has its terms.

`Backend::bound_lite_selection` visits live config and any Settings preview, including stored personal sets currently switched off. Re-enabling such a set can therefore bring back its old amounts with a different slot. A policy-only preset change can cause this. The backend loop also applies the rule after import. Check each group's saved policy. Missing policy defaults to silencing, and migration can seed it from the old Lite state.

Shortcut resolution precedes silencing. Give hidden B6 and New Long the same key. `resolve_binding` picks B6 first. With silencing on, the press can now do nothing. It never gets a second chance as Long. Hiding drawing tools still allows the active drawing or sell-zone mode to be turned off.

## Import and edit

An import, a toolbar edit and a chart click can meet in the same Settings window without acting on the same copy. Follow the **effective selected value** into the [order](orders.md#target). Check the intervening [Lite policy](#when-hiding-a-button-changes-the-next-order), personal sets and Manual choice.

### Follow an imported value into the order

* MoonBot's MBSC7 export numbers B1 through B6 from one. `map_core` subtracts one for the size array even with the reserved Filled marker clear. A round trip through one reader and writer can reproduce the same indexing error. Compare the producer's B1, B2 and B6 with distinct amounts. A single invalid size can reject the whole scale while B2 still selects the second **old** amount. No source-currency conversion precedes [USD sizing](orders.md#price-and-size).
* S3 stays one-based. All six percentages must be nonnegative. Zero is legal here. `xTMode` scales the exported percentages by ten even if the separate Extended-mode edit is omitted. Applying that mode also puts the destination's existing main TP onto its grid. For example 1% becomes 100%. A still-selected S slot can conceal that change until the trader returns to main TP or [Lite removes the slot](#when-hiding-a-button-changes-the-next-order).
* `FixedSellMode` controls whether the import offers a selected S slot. When off, the scale can still change. Leaving the current selection intact keeps main TP active if it was active. If S3 was active instead, replacing its value changes the next take without changing the highlighted button. No import alone reprices a working order.

`apply_local` resolves the selected connections against the current draft. Selecting A with shared settings updates its group, including B on that scale. A core keeping personal settings contributes no group. A missing or duplicate connection number with group edits selected rejects the **whole** application before shortcut changes. A shortcuts-only import can still work. Save the connections to settle ambiguous numbers.

**Pull keys from a core.** `open_core_pull` takes the active trading core's [live settings](cores.md#what-came-back). If missing, the click requests them and stops. Once the preview opens, Apply uses the captured differences even if the core changes its keys again.

Compare reachable actions before and after overlaying the chosen keys. Giving Cancel Buy the old Long key can silence Long without changing its assignment. `import_shadows` looks for newly shadowed keys, so an existing collision is a separate issue. For a Manual shortcut, absence of a slot table permits ordinal fallback. An existing table with a blank slot leaves the key unassigned. Reorder Manual strategies to distinguish the cases. A named slot and an [ID pin](orders.md#who-sets-the-exit) can diverge too.

### Where a draft stops being private

| Action while Settings is open | What can survive Cancel or an unrelated Save? |
|---|---|
| Bind a key, use it, cancel | Dispatch can read preview hotkeys. Cancel restores the binding. An order already sent stays sent. Language and market-data mode wait for Save. A theme preview can change the visible sample. Rebuild colour and line editors from the restored theme too. |
| Switch the emulator or cancel in compact settings | Commands can leave immediately for the original core. Discarding the draft cannot reverse them. Check [which markets a cancel reaches](exits.md#cancel-which-orders). |
| Edit B2 or SL on the toolbar, then save another page | Live edits are mirrored into the preview. Keep an independently selected S slot in that draft. A shared-scale editor can remain valid across a change of core. A personal set, Manual or hook can change the owner. Check Enter and blur against the control the user saw. Rendering a rounded label is no edit. |
| Choose a default alert strategy elsewhere | `set_default_alert_strategy` also uses the mirror. Otherwise Save could undo that live choice. Compare a new alert with one already carrying [conditions](market.md#alerts). |

**A temporary 9 and a permanent 9.** Add a connection in Settings. Before Save, let the wizard allocate the same number to a different connection. `update_server` finds the live row by number, then the draft by its **nonzero durable UID**. The unassigned draft row cannot absorb that edit. For the first connection on a fresh profile, check whether the group still has untouched [newcomer defaults](orders.md#which-preset-pays-for-the-order) at Save.

A strategy editor has independent selection, keyboard focus and draft ownership. Extend a folder range with Shift, return focus by clicking below the last row and paste at the last node. The start of the range and paste destination differ. A formula suggestion edits the same field as a keystroke. Deleting another row or receiving a late copy reply must preserve a newer draft and the [chosen version](strategies.md#history).

## Restore

A saved chart, a detached panel and a connection are recovered by different mechanisms. A correct dock layout can coexist with a missing chart list or a different account.

* **Panel ownership.** A Classic detached panel has one owner per (group, panel). Before reopening, `should_reopen` requires a live Classic group, no open copy, pending repin or restored dock owner. Recheck after yielding and on quit. Auto can temporarily close Classic panels while retaining their geometry and reusing the group's own dock instances. An existing detached **chart** can stay on another monitor. Auto disallows creating a new one. Check the tab spec separately.
* **Markets and dimensions.** A preset carries arrangement and chart settings. `charts.json` carries saved markets including personal lists. [Main](#how-many-main-charts-can-take-a-command) gets its display settings back without its open markets. Neither file reconstructs the past stream of detects. A preset's untouched split can keep a share of the parent while a divider drag stores pixels. A temporary fit in a narrow window should not replace the shared width. On a new display, convert first-placement design dimensions once. A measured rectangle already has a scale.
* **Saving a switch.** `persist_snapshot` tries the preset first. If that write fails in a live snapshot marked as a switch, it defers the Classic and Auto dock writes. Layout, charts and config can still succeed. On shutdown the coordinator clears the switch flag and retries failed classes separately. A readable dock with the previous preset can therefore require different evidence from a half-written Classic pair. An unreadable Auto layout can show safe defaults in memory while automatic overwrite is withheld.

### Replay the interruption

**Detach, then repeat with repin.** Classic stages the intended pair of dock and detached layouts in `window-state.pending.json` before replacing either public file. Interrupt after the first replacement. A valid journal supplies both new halves on restart even if repair still fails. Detach and repin at that step need opposite owners. Without a usable journal the public files matter. Sealing either unreadable half blocks staging a fresh pair. Also distinguish missing chart data from a readable empty list that can permit migration.

**Close and reopen before autosave.** The current in-memory layout can be newer than disk. Move a column in detached Orders or Alerts. `StoredDock.hidden` can preserve dock order while a separate `:win` entry keeps the detached choice. Reset to empty, repin, restart, detach again. Merging an earlier choice into that empty entry resurrects an order the trader cleared. A panel can remember detached dimensions even after repinning.

**Interrupt the connection save.** Unlike the window journal, the [save marker](cores.md#which-copy-can-be-restored) protects backups but holds no replacement values. A new password may already apply while metadata is old. Leftover metadata can affect number allocation without restoring a session.

**Read twice at startup.** A password-screen read may already have moved a damaged file aside. Absence at the next read then means something different from a busy file that succeeded on retry. A reset can bring up disabled cores under defaults and defer the daily pair backup until restart. A connection-only reset preserves language, groups and the UID counter. A missing format version alone need not erase existing tab bindings.

**Which day?** The [noon UTC backup](cores.md#which-copy-can-be-restored) can combine an earlier configuration with an incomplete strategy history. An empty strategy database can miss the day. Late traces and exit archives can still get another attempt. A saved set, its ticks and [reported trades](reports.md#recovery) have separate storage.

## Closing

**Which close can interrupt an edit?** Open Settings from A, then call it from B. B brings the same window forward. A still owns it. While both groups are open, closing A can prompt about unsaved changes. Closing B leaves the editor alone. The last main window and explicit Quit check the draft regardless of owner. A [terminal update](cores.md#which-machine-changes) can bypass that check.

With a visible tray icon, `takes_over` can keep the terminal alive for a [local service](cores.md#installation-local-services-and-keys) even on a disabled connection. Removing its last matching connection removes that reason to stay, yet leaves the service running. Start, restart or an uncertain poll can qualify. Stop, removal or a confirmed stopped service do not.

Closing a group can leave its sessions serving [other charts](market.md#provider). Hiding to tray can remove Settings and detached windows while Telegram keeps running. Suppressing normal repin preserves the next launch. Hiding, quitting, stopping a local core and stopping the [station's bot](channels.md#ownership) have different effects on subscriptions, [pending stops](exits.md#matching-a-later-stop-to-one-order) and [outstanding writes](runtime.md#shutdown).

A successful local save can precede a Station write queued behind a read. A saved grant can precede a bot restart. Save and Close waits for the queued write. A failure needs a visible owner. An edit made during the wait cancels the close, even if the older write succeeds. After regrouping replaces windows, check which window still owns that decision.
