# Which window, which core, which edit?

[Decision map](../DECISIONS.md) · [Configuration](cores.md#identity) → **Workspace** → [Chart](market.md) · [Trading](orders.md#target) · [Reports](reports.md)

[Scope](#scope) · [Keys and hover](#one-pointer-three-decisions) · [Tabs](#what-belongs-to-a-tab) · [Import](#follow-an-imported-value-into-the-order) · [Drafts](#where-a-draft-stops-being-private) · [Recovery](#restore) · [Tray](#closing)

The trader switches the Auto rail to B. The header changes. BTC is still displayed from A. A settings dialog opened earlier is waiting for OK. Before changing a shared “current core” getter, work out what each surface is trying to address.

## Scope

| Consumer | Read from | Case that exposes a wrong shortcut |
|---|---|---|
| Trading controls | `active_trade_core` tries a valid Auto pick, remembered group choice, leading chart and first visible core. `scoped_trade_core` can withhold a target in Overview. | In Overview, leverage has no specific core. An enabled size hotkey still uses the active core. B2 can select the second size in that core's own scale or the group's. |
| Cancel Buy, Panic Sell and Join Sells | `select_target`, hovered chart, group and window fallback | Move the mouse off a multi-chart stack. Seeing a leading chart no longer proves a unique key target. A separate book can still follow its own target. |
| Main chart after switching | `sync_auto_workspace_chart` tries the market on the new core, including matches by coin and quote, then a weaker coin match. | The same coin can now have a different quote. With no match, the old chart can remain while selection has moved. Try the keys below before assuming all actions switched accounts. |
| Live panel and historical page | Live and configured scopes start respectively from sessions and enabled configuration. Both apply workspace membership. | Open a report before a configured core has a session. Losing live connectivity need not make its history disappear. |
| Draft, popup or confirmation | The state captured when opening, plus checks on use | Open on A, switch to B, then remove A from this workspace. Refusing an obsolete action is different from retargeting it to B. Follow [settings writes](strategies.md#writes) or [Assets](exits.md#the-account-view) to the actual recipient. |

**Auto moved from A to B, but Main still shows A.** In Classic changing Main from A to B changes the remembered core. Replacing BTC with ETH on A does not. In Auto even a successful selection of B may precede a matching instrument. The catalogue can give Main another chance later. Test the gap with two cores in the same group. The entry path and [single-line cancel](exits.md#phase) check scope. Group membership alone cannot authorize a market command. If the hovered Main has become ineligible, falling through to the focused window silently trades elsewhere. The shell blocks the stale Main target across windows while still allowing a detached chart to address its own market when the pointer is away from Main.

`resolve_group_scope` distinguishes retained All, an explicit intersection, one Auto core and Auto Overview. An explicit intersection can be empty. [Start in Strategies and Start in Profit Monitor](strategies.md#checked-running-and-allowed-to-trade) do not even start from the same list of cores.

**One rebuild, two sets of cores.** In Assets losing the last retained selection can restore the panel's convention for All. In Classic, keep B visible. Hiding the only selected core A through a preset leaves A in the retained filter. Instead remove A from the group's live sessions so that `reconcile_retained_assets_state` drops it. A query computed before the selection is pruned can now be empty, while the same query afterwards includes B. The rebuild keeps the earlier `cached_cores` for order marks and the later scope for balances. B's balance can appear with no sell badge even with a working sell. Compare the sets inside one rebuild before diagnosing a missing exchange order. Never infer a fleet query just from an empty ID vector.

Scope captions compare displayed and configured membership. A zero balance, no eligible accounts and all accounts hidden by a preset call for different next actions. Compare a genuinely empty spot wallet, a futures-only group and a preset showing zero of three. Check the same restriction on the strategy tree, report and monitor, including the empty view.

**Window A has keyboard focus, pointer over B's chart in another group.** After the [separate book](orders.md#target) declines to handle an entry key, New Long can take B's market and workspace. For Cancel Buy, `aimed_target` rejects the cross-group hover and tries A's window target. In a numbered stack an anchor or sole chart resolves that target. Several charts without an anchor do not. A detached stack supplies its own fallback. A historical trade window accepts the scale and SuperZoom keys but declines these trading actions.

Hiding a hovered chart can invalidate even a unique fallback. Leaving the panel and a fresh mouse movement are paired by window and generation. Clearing the guard on any old move would let the next key land on a chart the trader never pointed at.

### One pointer, three decisions

* **Chosen limit or immediate entry?** New Long first gives the hovered exchange book and the chart price row their chance to place a limit. Declining ownership of the key lets another surface act. Refusing that limit after taking the key must end the gesture. Otherwise a price the trader rejected can become a market entry. Follow [the order and its price source](orders.md#target).
* **Which symbol?** Rest on ETH in a numbered stack with two charts and no anchor, then cross BTC briefly. While the pointer is over BTC, Cancel Buy can address BTC in that group. The books panel can still follow ETH. Once off both charts the key has no unique pair. Close ETH and reopen it. The old rest has expired. Exercise all three targets, including an anchored comparison.
* **Whose size?** Detach B's only chart while A owns the group's trading controls. A core-wide cancellation in that detached view can address B, yet the size shortcut edits the active scale on A. With personal scales the next entry on B can still use B's previous amount. Share the scale and both entries can change. Check ownership again at sizing.

A wallet transfer has yet another lifetime. The source belongs to the drag, the destination to the drop and the amount to the confirmation. Replacing a process under the same core number between drag and confirmation invalidates evidence from the old wallet. A new Futures answer says nothing about freshness of Spot. Exercise A → B → A as well as A → B before relying on equality of the displayed account.

## What belongs to a tab

* Main, a numbered destination and a personal list have different ways to acquire charts. An incoming detect can populate a background tab. A request to open on Main may carry a report scope, timeframe and activation choice. Focus, history, [book subscriptions](market.md#provider) and the active trading target can move at different steps.
* Track group, tab number and bucket through the saved spec and actual panel instance. In close handling, removing a neighbour should keep the same market when possible. Removing the active chart needs a successor. Check the comparison anchor, armed sell zone and released subscriptions too.
* A per-tab override, default for a tab kind and command to apply to existing tabs have different reach. When splitting defaults, the split itself can change the layout **and** the destination still needs the new value. Short-circuiting after a successful split loses that first edit. Test an untouched sibling and a sibling with an explicit override, then open a new tab.

**Five clicks, five charts, one visible.** `open_or_focus` reuses an open (core, market) or appends another chart. Fullscreen can hide four of them. [Orders](runtime.md#rows) still needs the full set. By contrast, the Auto rail's `replace_or_focus` can replace the active slot when the destination is missing. Reusing that path for ordinary opens loses the trader's other charts. Each drawing container still has at most one market. The outer stack owns the list and each panel owns its own [input and drawing](market.md#canvas).

In a horizontal comparison the anchor chart controls its own scale. Followers take its Y window and reference price and can show just the book. The anchor is also a key target when the pointer is away. Closing a follower keeps that relationship. Losing the anchor ends it. A **held place** for a chart can survive without a live chart in it, so testing for the slot alone can leave the remaining charts locked and the keys aimed at an invisible market. Check expiry, eviction and a detached window, along with the saved tab.

An Auto dock preset can select the top tab for other Auto groups, even those whose windows are closed. The selected top tab belongs to one group. Switching to Assets here can leave Report selected there. Dock activation events during restoration must not replace the saved choice. An unknown saved name falls back to Report without rewriting that name. By contrast, applying a language change switches the locale, rewrites registered titles and refreshes windows across groups. A translated settings page beside an old window title points to a missed consumer.

**What follows the chart when it moves?** Two cores can send the same `AddToChart` number. Separate buckets give separate stacks. A common `chart_bundle` can give a shared one. A detect can reach a detached stack even while Main has focus. Changing a bundle changes where the **next** detect lands. Hiding a panel only changes the view. Closing an application must suppress the normal return of its detached panes or next launch will put them in the dock.

A preset supplies arrangement and tab kinds. `charts.json` carries the saved markets, including personal lists. Neither reconstructs a past stream of detects. Edit a tab name or price step from inside a detached chart and look for the change on the owning stack after repinning. New charts can inherit the window's time scale, detached windows have their own choice. Repinning must distinguish existing chart geometry from the default for the **next** chart. Restore a saved time width on displays with different refresh rates. The same history should still fit.

## Import and edit

The import plan can accept a selected button separately from the scale of values. An invalid amount among six can reject the scale while a valid selection still points at an older value. Check the first and last exported B and S numbers against the **actual highlighted buttons**. B sizes are USD amounts, S settings are percentages. A zero target and a zero size have different validity. Check the extended percentage mode before rounding.

Group application selects groups via the chosen connections that use shared settings. Selecting A can affect B through a common scale. Selecting only a core with personal settings can leave that group untouched. In the same situation a shortcut import can still affect local commands. A new binding can shadow another command even though its own assignment did not change. Compare both sets of reachable actions including keys left out of the import.

After saving, manual ownership and [conversion](orders.md#price-and-size) determine the next order. A Manual shortcut with no slot table can fall back to ordinal strategy order. An assigned table with a blank slot must leave that key unassigned. See `select_manual_strategy`. Reordering the strategies distinguishes the two paths.

### Follow an imported value into the order

In a MoonBot MBSC7 export B2 names the **second** amount. `map_core` maps 1 through 6 to the six buttons even with the reserved `Filled` marker clear. A self-generated buffer can pass a round trip using the wrong zero-based convention. Use the producer’s B1, B2 and B6 with distinct amounts. Track the external number through preview, group application and the next order. Amounts enter a USD scale without a conversion from the source currency.

S3 carries three questions. Are the six percentages usable? Does `xTMode` multiply them by ten? Does `FixedSellMode` select a preset at all? An export without that last choice can supply the percentages while keeping the destination's current take. Applying a selected slot unconditionally would turn a scale edit into a new exit rule. Check the actual [owner of the exit](orders.md#who-sets-the-exit). Import alone cannot reprice a working take.

For a shortcut, overlay just the chosen assignments on the draft but compare all reachable actions before and after. Giving Cancel the old Long key can silence Long while its own assignment is unchanged. A pre-existing conflict should not be reported as a result of this import.

### Where a draft stops being private

| While Settings is open | What survives Cancel or a seemingly unrelated Save? |
|---|---|
| Change a shortcut, use it, then cancel | Dispatch can read preview hotkeys. Cancelling restores the binding. An order already sent stays sent. Language and market-data mode wait for Save. A theme preview can change the sample on screen. Its colour and line editors need new initial values when the preview changes back. |
| Press the emulator switch or a cancel button in compact settings | These actions can leave immediately for the original core. Discarding the draft will not reverse them. In particular, check [which market a cancellation can reach](exits.md#scope). |
| Change a size on the toolbar, then save another page | `update_server` can update both the working copy and preview. Switching to another core on the same shared scale can retain the same editor owner. Switching to a personal scale or another Manual can change it. Check the rendered button, input, Enter and blur. A rounded label alone is no edit. |
| Change the default alert strategy elsewhere | A write to the working copy alone can be overwritten when Save promotes the older draft. Check a newly armed alert separately from one which already has its own [conditions](market.md#alerts). |

**A temporary 9 and a permanent 9.** Add a connection in Settings. Before saving it, let the wizard allocate the same number to a different connection. Mirroring a live edit by row number can now change the wrong draft. Follow the assigned nonzero UID across both copies. If a group import has lost its unique recipient, a partial application can even change shortcuts while leaving the old amounts. An unassigned draft UID cannot absorb the live update. Resolve ambiguous numbers by saving the connections before importing again. A shortcuts-only import does not need that recipient. Test a live SL edit while a different S slot is selected only in the draft. Both choices must survive. On first setup also check the first group's untouched exit defaults against a group the trader edited before saving.

A strategy editor has independent selection, keyboard focus and draft ownership. Extend a folder range with Shift, return focus by clicking below the last row, then paste at the last node. The start of the range and the target of the paste differ. A formula suggestion belongs to the same editable field as a keystroke. Deleting another row or receiving a late copy reply must preserve a newer draft and the user's [chosen version](strategies.md#history).

## Restore

A detached panel needs one owner per group and panel. `should_reopen` checks the owning group, current mode, existing windows, pending repin and restored dock. A Classic panel hidden while the group uses Auto may still have a saved location. For a detached **chart** follow the chart window and tab spec instead. Check first placement against a previously measured rectangle after changing display scale.

The window journal records the intended **pair** of dock and detached layouts before replacing them. Interrupt just after writing one file, once during detach and once during repin. Recovery can show both new halves and finish the write later. The same interrupted step has opposite correct owners. A [connection-save marker](cores.md#save) serves another purpose and cannot reconstruct the missing file.

### Replay the interruption

* **A journal with missing input.** If either half of Classic could not be read, writing a new journal can make the loss permanent. Otherwise a restart can recover both halves even before the second file is repaired. Distinguish a missing chart list from a readable empty `[]` that still allows legacy migration. An invalid field of a readable layout can have a fallback while its original survives in a backup.
* **Size and order.** Reopening a group before the background save must use its current layout in memory. First detach starts from a design size on the chosen display. A saved rectangle already has its scale. Restart while detached, then close the chart and detach it again. Only a fresh placement needs the initial conversion. A detached **panel** can remember its size even after returning to the dock. Move a column in detached Orders or Alerts. `StoredDock.hidden` can preserve the dock order while the separate `:win` entry carries the window order. A reset to empty is a choice. Repin, restart and detach again to expose an accidental merge.
* **A marker without a snapshot.** Theme, drawing styles and keys can be on disk before `servers.enc`. Once that file is replaced, a new password can already be needed even if `settings.toml` is old. A connection lacking metadata can become active in the default group. Metadata without a connection can affect the next allocated number but cannot create a session. If both files landed and only marker removal failed, retrying the entire change would mistake a backup interlock for a failed write. See [identity and save](cores.md#save).
* **Two reads during startup.** The first read at the password screen can already have moved a damaged file to a backup. An absent file at the second read is then evidence of a reset. Compare with an initially busy file that is readable on retry. A reset can bring up disabled cores under defaults. A reset defers the daily copy of the pair until restart. A connection-only reset preserves language, groups and the UID counter. Keep existing tab bindings even in a file missing the format version.

**Which day did we restore?** The daily slot rolls at noon UTC. A pair copied at 12:05 stays that way after a 13:00 edit. The same rule matters before migration. A fresh strategy DB can still be waiting for cores while a DB with inherited rows is usable. Existing rows suffice at startup or noon. No rows can skip that day, whereas late exit and trace archives can still be picked up on a retry. Traces, exit portions and saved sets have their own jobs. The set's ticks and the report replica live separately. A shared folder date cannot establish a common trading instant.

## Closing

`takes_over` needs a visible tray icon and an application that is staying alive. Start or restart can count as running. Stop and removal do not. With no operation in progress, unknown status or a failed poll can still keep the tray available. The tray alone cannot prove that the core is serving data.

Hiding windows, quitting the terminal, stopping a local core and stopping the [station's bot](channels.md#ownership) affect different processes. Before changing shutdown, follow [outstanding writes](runtime.md#shutdown), active subscriptions and whichever application is still receiving commands.

**The last window disappears during Save.** A close via the tray can destroy the Settings view and preview while the process continues to serve Telegram. A local success can precede a Station write queued behind a read. A saved grant can precede a bot restart. Compare an untouched draft with another edit made while the acknowledgement was in flight. An older success cannot authorize discarding the new edit. Closing the last window offers to save before going to tray. A queued Station write keeps Save and Close waiting. Failure must remain visible and a new edit cancels exit. After regrouping replaces the windows, check who now owns the close. [File persistence](runtime.md#shutdown) · [which bot answers](channels.md#ownership).
