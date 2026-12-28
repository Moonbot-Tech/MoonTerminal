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

A window can show several markets in one Main stack. A second `ChartTabs` in the same group introduces a second consumer of group commands. Opening Main consumes one pending request. Close Active publishes a revision that multiple visible Main stacks can each act on. Each stack replaces the group's `main_open_markets`. A sibling's orders can lose highlighting and Auto can return to Report with a chart still open.

Presets and Exchange Books alignment both look up `preset_charts` by group. The last strip registered can differ from the one that last published a key target. Exchange Books also hides venues already drawn beside a chart. Replacing that group list from a covered strip can bring back a duplicate column.

**Detect slots.** Explicitly opening a detected market in Main can adopt it and free a slot. In a numbered stack a manual chart can consume capacity and later become replaceable on a repeat signal. Pinning can start when the terminal accepts a limit or pending order, before the exchange answers. Even a refused order can keep the next signal off screen. Freeing space does not replay a consumed detect.

## A preset can change the next order

Classic remembers a preset per window. Auto shares the layout, so an order drag or editor in **another** Auto window can block a switch. A preset can also change the docked Report's Show Open preference. A detached report has its own selection.

If Lite silences hidden shortcuts, `bound_trade_selection` moves a hidden B size to the last visible slot and releases a hidden S take to main TP. The stored amounts survive. Restoring the buttons leaves the **new selections** active. With shortcuts allowed the hidden choices can still trade. This reaches Settings previews and dormant personal sets too. A key collision can consume the key before silencing.

**Import and Cancel.** A shared scale imported for A changes B too. A rejected scale can leave a new selection pointing at old values. Even when a selected S slot masks main TP, changing its mode can rescale the main value that Lite later exposes. Follow the effective terms into [order placement](orders.md).

Preview hotkeys can already send trades. Cancel restores bindings but cannot recall a command. Conversely, live toolbar edits must survive saving a different settings page. On blur check which account, Manual or hook owned the edit. Merely displaying a rounded value must leave the original precision intact.

## Who receives a coin ban?

The opener fills `CoinMenuCtx.selected_cores`. An order line names its own core. The padlock on the same chart can include the group. Orders can include filtered cores with no row for that coin. Assets can span groups. In Auto Overview a filter inside [Report](reports.md) can hide B while leaving it eligible for a ban. Selecting A on the rail narrows authority.

Changing a Classic table filter after opening leaves the captured set intact. With a workspace owner, `workspace_action_allows_cores` rechecks the entire set on use. Switching to Auto A can block a pending A+B action. Once admitted, individual writes can still fail separately. A permanent ban follows each core's coin spelling. A temporary ban needs a market. Lifting it can target B even from A's row if only B held the ban.

**Clearing a filter can expand a later command.** A Profit Monitor selection outside the group can be ignored, but clearing it releases the restriction. A selection inside the group can prune Report's last selected strategy. Restoring the cores then admits all strategies. In Assets, disabling the only selected session can turn an empty intersection into All when its ID is pruned. Sell badges and balances read on opposite sides of that change can disagree.

## What gets restored?

A preset supplies arrangement and display settings. Restoring the dock can bring back Main without its markets. Each strip allocates custom tab numbers locally, but `ChartTabSpec` identifies the saved list by group, number and bucket. Separate blocks can overwrite one list or consume each other's repin requests.

Classic detach and repin stage both halves in `window-state.pending.json`. Recovery may use the staged pair even after only one file reached disk. The [connection save marker](cores.md) carries no replacement data.

On macOS an owned panel can lose its AppKit parent during a drag without changing its workspace. MoonUI detaches it for smooth motion and uses native events to restore the final offset. Polling the button can restore the old position too early. Crossing displays can instead require permanent native detachment to keep the panel visible in another Space.

Closing a group can leave its sessions supplying other charts. Hiding to tray can keep [Telegram](channels.md) and its pending stops alive. Follow the [host lifetime](runtime.md) before discarding apparently unused state.
