# Which window, which account, which market?

[Decision map](../DECISIONS.md) · [Window ownership and restore](../WINDOWING.md)

## When the header and the chart disagree

A group owns a window. The rail can list several groups together. Selecting B can switch **B's** window to Auto. A separate Strategies or Analytics window can follow the last focused Auto group, including focus in a detached window. A standalone Report can keep its own scope.

In Auto, the rail can switch trading controls to B while Main still shows A. `sync_auto_workspace_chart` needs a compatible [contract](market.md) on B. A catalogue update can complete the switch without another click. A detect card can change the selection first, so opening it can succeed where a direct request scoped to the old group would fail.

An Auto selection temporarily masks the Classic choice. Even in Overview, where leverage may have no target, a size key can change a preset. `active_trade_core` can fall back to the remembered account, the chart leading the header, then display order.

Press B2 while A owns the toolbar, then New Long over a detached chart on B. With personal presets, B can buy at its previous size. The size key wrote A, while `manual_order_size_base` reads B. With one shared scale the same edit reaches both.

## Follow the command past keyboard focus

* **New Long** tries Exchange Books first. A price row can claim the key even in another window. A refused limit must stop there. Falling through to the plot's [immediate entry](orders.md) could turn a refusal into a purchase. The hovered chart can supply both market and workspace.
* **Cancel Buy, Join and Panic** use `aimed_target`. A hovered market can win across windows within the receiving group. Otherwise the window supplies its target. Main can carry an Auto scope check that a numbered chart or detached fallback lacks. A chart button can consequently refuse a [Panic](exits.md) that a key still sends.
* **Away from the pointer**, Main supplies its active chart. A comparison can supply its anchor. On an ordinary numbered tab several live charts leave no unique target. Exchange Books can follow the chart the pointer rested on while a key already addresses the one it just crossed.

**A repeated Panic can reach two accounts.** The button rechecks its drawn account against Auto, then toggles directly. After a switch and redraw the same spot can toggle another account. `panic_sell_hotkey` suppresses rapid new presses only for the same core and market.

## Adding a chart or a whole block

Each chart owns a market. Its stack owns focus and membership. Fullscreen hides siblings whose markets still matter to Orders. Covering Main with Report can suppress Close Active while leaving a published key target.

One group can have several Main stacks. Only the chosen strip takes an Open in Main request. Close Active names the group and the strip. Each stack publishes its own open markets. Orders highlights their union, so emptying one stack leaves the other stacks' markets highlighted.

Exchange Books hides venues already shown beside a chart. Each strip publishes the books its active tab draws. `publish_host_books` replaces that strip's share and merges the group's books by core and market. Covering a strip clears only its share, so a book still visible on another strip stays hidden in Exchange Books.

**Detect slots.** Explicitly opening a detected market in Main can adopt it and free a slot. In a numbered stack a manual chart can consume capacity and later become replaceable on a repeat signal. Pinning can start when the terminal accepts a limit or pending order, before the exchange answers. Even a refused order can keep the next signal off screen. Freeing space does not replay a consumed detect.

## A preset can change the next order

Classic remembers a preset per window. Auto shares the layout, so an order drag or editor in **another** Auto window can block a switch. A preset can also change the docked Report's Show Open preference. A detached report has its own selection.

When Lite silences hidden shortcuts, a custom button still grants its own B size or S sell slot. A B5 button gives no access to B4. A selected size beyond the strip takes its last cell once the inline editor releases it. The cell can keep that size under the pointer after the selection moves. If neither strip nor button grants the selected slot, `bound_trade_selection` falls back to the last built-in B size or releases S to main TP. This also applies to Settings previews and stored per-core sizes. The amounts survive. Restoring the buttons leaves the **new selections** active. With shortcuts allowed the hidden choices can still trade. A key collision can consume the key before silencing.

**Import and Cancel.** A shared scale imported for A changes B too. A rejected scale can leave a new selection pointing at old values. Even when a selected S slot masks main TP, changing its mode can rescale the main value that Lite later exposes. Follow the effective terms into [order placement](orders.md).

Preview hotkeys can already send trades. Cancel restores bindings but cannot recall a command. Conversely, live toolbar edits must survive saving a different settings page. On blur check which account, Manual or hook owned the edit. Merely displaying a rounded value must leave the original precision intact.

## Who receives a coin ban?

The opener fills `CoinMenuCtx.selected_cores`. An order line names its own core. The padlock on the same chart can include the group. Orders can include filtered cores with no row for that coin. Assets can span groups. In Auto Overview a filter inside [Report](reports.md) can hide B while leaving it eligible for a ban. Selecting A on the rail narrows authority.

Changing a Classic table filter after opening leaves the captured set intact. With a workspace owner, `workspace_action_allows_cores` rechecks the entire set on use. Switching to Auto A can block a pending A+B action. Once admitted, individual writes can still fail separately. A permanent ban follows each core's coin spelling. A temporary ban needs a market. Lifting it can target B even from A's row if only B held the ban.

**Clearing a filter can expand a later command.** A Profit Monitor selection outside the group can be ignored, but clearing it releases the restriction. A selection inside the group can prune Report's last selected strategy. Restoring the cores then admits all strategies. In Assets, disabling the only selected session can turn an empty intersection into All when its ID is pruned. Sell badges and balances read on opposite sides of that change can disagree.

## What gets restored?

A preset can restore several windows, their docks, a theme and scale, custom blocks and independent settings for copies of a panel. Restoring the dock can bring back Main without its markets. A numbered tab belongs to a strip as well as a group. Its saved list and its repin request carry that owner, so a sibling with the same tab number cannot claim it.

Classic detach and repin stage both halves in `window-state.pending.json`. Recovery may use the staged pair even after only one file reached disk. The [connection save marker](cores.md) carries no replacement data.

On macOS an owned panel can lose its AppKit parent during a drag without changing its workspace. MoonUI detaches it for smooth motion and uses native events to restore the final offset. Polling the button can restore the old position too early. Crossing displays can instead require permanent native detachment to keep the panel visible in another Space.

Closing a group can leave its sessions supplying other charts. Hiding to tray can keep [Telegram](channels.md) and its pending stops alive. Follow the [host lifetime](runtime.md) before discarding apparently unused state.
