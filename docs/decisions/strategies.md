# When a strategy change reaches a trade

[Decision map](../DECISIONS.md)

## Why editing the stop can put an old take back

Apply collects drafts within [workspace scope](workspace.md), including strategies the trader has left to edit another one. Invalid text can stay behind while other fields go through. Failure on a later core can leave the earlier submission in flight and its draft available to send again.

A field edit can replace a whole strategy. `rebuild_sync` includes earlier pending edits from the same client. A second terminal still seeing the old take can restore it with a later stop edit. The core resolves changes to settings separately from folder and row order. A timeout leaves the edit open. The returned strategy can still differ from the request after the core applies its rules.

Copying a section can carry a valid draft or a historical value. Copying a row takes published settings. An internal folder copy can also carry staged checks, sent separately after the new IDs are verified. This can change what the next Start launches.

## Will the bid keep its place?

Increasing MoonShot size and applying it normally leaves the existing bid at its old quantity. Other settings can reach the same worker on its next check. When the strategy's trading hours end, the core can withdraw the bid without selling the position already held.

Refresh working buys asks the core to flag affected entries when the edit arrives, including bids placed since the click. `RefreshMoonShotOrder` requests one cancellation per pass. Confirmation can precede the first cancellation. A fill during withdrawal still needs an [exit](exits.md), and normal market selection decides whether a replacement ever appears.

On a spot short using the trader's coins, `OrderSizePercent` switches the basis from a currency amount to a share of the holding. The holding includes coins reserved in orders and coins sold that workers still have to buy back. Otherwise one strategy selling its share would shrink the next strategy's allocation. Free coins still limit placement. Changing the switch alone misses the desktop Refresh option, although the core acts on it when another change qualifies the batch.

## What can run outside the selection?

Search narrows which cores Start can reach. Even a matching empty folder can keep a core in scope. Within it, `core_start_stop_targets` considers every checked strategy, including hidden ones, and sends changed checks. Unapplied size and stop drafts stay behind. Checks already submitted through the same client can accompany a Start from another control. Stop preserves the checks. Running IDs come back separately.

Disabling one running strategy can require unchecking it and starting the selection again. That would launch a newly checked neighbour too. `disable_running_strategy` refuses when the other checks and running IDs disagree.

Even while stopped, checked strategies contribute to the Compact market list. `WhitelistWatch` takes the first nonempty union as its baseline. Later additions can prompt expansion, which can succeed without adding the coin. Unchecking leaves loaded markets in memory. This can change [which core supplies quotes](market.md) without starting a strategy.

## A Manual strategy and its hook can have different owners

A terminal pins its [entry choice](orders.md) by ID while that ID still identifies a Manual, then falls back to the saved name. With strategy delivery disabled a retained match can keep working until relaunch. Without the retained row the same click can go out bare and change shared exits. A stale ID reused for a different kind of strategy can even replace the requested amount with the new strategy's size.

Changing `UseHookStrategy` edits the shared strategy. The core resolves the hook by name and can enable its automatic buying, clear its own size and uncheck it for independent Start. Renaming a copy can lose that link. A zero hook distance leaves Manual in control. A local stop edit follows the chosen Manual and its exit source across markets on this terminal until replaced or lost on restart.

A hook follows a distance. When filters fail the worker can withdraw an unfilled bid and wait under the same UID with nothing on the exchange. `WaitMoonHookRearm` can post again after conditions recover. An automatic hook needs an active strategy. A manually placed hook can resume even after strategies stop.

## How an unfilled bid can sell another position

A trigger key records time on a market. Each consumer decides how long it counts. With `ActiveTrigger`, a resting MoonShot can renew its buy key before any fill. Cancelling the bid leaves the last mark. A trigger diagram filtered to one folder can hide the consumers that Reset affects across the whole core.

A live key on another strategy's trigger blacklist can also request sale if selected in `SellByTriggerBL`. This and the sell formula run before the ordinary sell-by-filters switch. The formula can even veto an entry. Once the exit worker has acted, clearing the key cannot recall the decision. Below 0.1 s of delay the worker goes straight to Panic. Otherwise it requests a take move, remembers when the wait began and rereads `SellByFiltersDelay` to decide when the remainder goes into Panic.

The reverse link matters too. On sale, `CancelBuyOnSellFill` can cancel unrelated bids on that market, even real bids after an emulated sale. If it finds none, the strategy's own cancellation rule can reach waiting entries sharing its join key. Adding one unrelated bid can therefore spare a waiting trigger.

## What survives deletion or restoration?

Moving across cores copies current rows at paste and then checks each destination result before deleting its source. A changed, checked, running or locally edited source can remain. A lost confirmation can leave both copies. Deletion leaves existing exits with their workers.

An in-place edit can change the loss key an old worker sets at close. Delete and restore the same ID instead and the worker can retain the original strategy object. Its loss can enable another strategy and pause the old session while the restored strategy trades on. A joined exit can charge the full loss to several sessions. Excluding simulations from automatic loss checks still lets a simulated close set a real strategy's trigger.

Version times record observations. [Station](cores.md) can have observed a change sooner, so merging can reassign an entry without editing the live strategy. Ignoring size in version comparisons can restore an older size from the last saved version. In a deletion gap, [version statistics](reports.md) can find no interval, the trade window can show the last preceding version, and [replay](research.md) can fall back to the earliest one.
