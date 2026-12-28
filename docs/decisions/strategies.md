# From a field edit to a live strategy

[Decision map](../DECISIONS.md) · [Research](research.md#apply) → **Edit and run** → [Entry](orders.md) → [Version evidence](#history)

You double a MoonShot entry. Saving the new size can preserve the existing bid’s place in the queue. Refreshing working buys can cost that place. Both actions can end with the same number in the editor.

| What the trader wants | Decisions to follow |
|---|---|
| Change the next entry or replace bids now | [Draft and submission](#apply) → [what was confirmed](#which-edit-came-back) → [working order](#the-order-already-on-the-book) |
| Start only this folder | [Which checks travel](#checked-running-and-allowed-to-trade) → [Compact markets and hooks](#two-effects-of-a-stopped-strategy) → [filters](#a-signal-without-an-order) |
| Move a setup without losing it | [Which copy](#copy-or-move) → [source retirement](#when-can-the-source-be-removed) → [old worker with a reused ID](#an-old-exit-and-a-restored-id) |
| Explain an unexpected sale or a blocked next order | [Trigger key lifetime](#what-remains-after-clearing-a-key) → [delayed sale](#when-an-unfilled-bid-can-sell-another-position) → [session limits](#session-limits) |
| Change protection for manual entries | [Manual and hook](#manual) → [who writes the setting](#writes) → [per-order stop](exits.md#stop-ownership) |
| Undo a list edit or recover an old setup | [Which ban survives](#what-undo-can-remove) · [version history](#history) · [Station sync](#when-two-observers-disagree) |

A core and `StrategyID` identify a row. Names can link rows. Path and order affect grouping and [who gets a joined exit](exits.md#joining-exits). The worker already managing the trade can outlive all of these choices.

## Apply

**What number did the trader edit?** `edited_field_value` prefers the local draft, then the change in an outstanding edit, then the published value and finally the schema default. A missing field can have a nonzero default. A mixed selection offers fields shared by the relevant strategies. Hiding a field does not disable the core condition using it.

**What leaves the editor?** Drafts belong to a core, ID and field. Select A, change its SL, select B and change its TP. Apply can still include A. `FieldEditPlan` captures drafts inside workspace scope, including the values. The click compares the current plan, workspace generation and existence of all targets. A disappeared row can stop the action. An invalid text draft can instead stay behind while the sendable fields go.

Once submission starts, a local error on B can return before clearing the drafts even though A already accepted a packet. Repeating Apply can send A again.

**What does the receiver get?** `edit_fields` checks the intended kind after a SignalType change. Keeping the ID can also [change replay of older trades](research.md#evidence). A missing ID, a field absent on that kind and an invalid typed value are separate refusals. Other fields can still go. Six-decimal formatting can hide a change from 0.000123 to 0.00012345. A fractional search result may not fit an integer. [Tuner writes](research.md#which-change-reaches-each-target) need at least one applicable change before adding a comment.

### Why editing SL can put an old TP back

Start with TP 1%, SL −2%. A requests TP 3%, then SL −4% before the first reply. `rebuild_sync` overlays open edits on confirmed rows, replays pending creations and preserves pending order. The second write can already carry **3%**. If another terminal B still sees 1% when preparing the SL edit, B’s later row at equal format can restore **1%**. Compare the two submitted rows, even when the actions in the log mention identical SL.

* With unchanged ID sequence and folder tree the sender can transmit only changed rows. **A row delta still contains whole strategies.** Inside a compact row an omitted dictionary field can take its default. An existing field outside the dictionary is untouched by that step. A keep marker counts as read and prevents defaulting a value the client cannot express.
* The core handles individual parameter dates separately from full-list order and folder dates. An accepted field need not imply that the same writer’s row order won. Resolving a subordinate MoonHook by name can also enable its AutoBuy, zero its own size and uncheck it for independent Start. A renamed copy can miss that link.

### Which edit came back?

The new date advances to at least the previous date plus one. `strategy_ver` denotes format. At equal date and format the SDK compares content including check, kind, path and schema defaults. Equal content confirms. A difference can return `Adjusted`, for example MoonShot reducing three orders to one. A revision ahead on one coordinate and no older on the other can supersede the request. A later date with an older format fails that test.

A timeout at 45 seconds leaves an open edit. A later snapshot can still settle it.

| Reader | What it may conclude |
|---|---|
| Menu or tuner awaiting one edit | `resolve_strategy_edit` checks the core incarnation, then an open edit for this ID, then the newest note past its cursor. An old timeout already visible at submission cannot time out the next click. Two quick changes can share one eventual echo. |
| Editor banner | Take the newest note per core and ID before ranking supersession above adjustment. A later confirmation cancels an earlier adjustment for that pair. Cursors belong to each core separately. |
| Orders and the tree | Publish changed rows before the resolutions from their snapshot. The core may go quiet. A strategy publication can request an Orders refresh. Conversely the tree tracks unfinished workers even without a strategy edit. |
| Version archive | A returned row is usable before [the archive transaction](#history) commits. A core restart still needs successful storage on the core. |

### The order already on the book

Suppose A rests at 98 for ten coins. You request twenty. The next price move could trade through 98 before the core acts.

* **Ordinary Apply** leaves the existing quantity alone on this path. Copied protection and the outstanding exchange order have their own lifetimes. The worker can still reread other strategy fields. At 12:25 change an all-day schedule to minutes 15–20 and save the size. The next filter pass can cancel this very bid because the window is closed. The end of the window alone does not sell a position. Compare [time selection](research.md#the-last-permitted-minute).
* **Refresh working buys** covers the batch. With no open edits on the affected cores, `can_refresh_buys` looks for a proposed MoonShot change to `OrderSize`, direction, emulation or automatic cancellation.
* **Keep 20, change its meaning.** On a spot short with the trader's own coins, `OrderSizePercent` switches 20 from a currency amount to 20% of the holding. Changing 20% to 30% enables Refresh. Toggling only the switch does not. The core still compares the switch if another edit qualifies the batch or [an agent requests Refresh](channels.md#what-did-approval-authorize). The two routes have [different time limits](runtime.md#feed).
* The core flags affected `BuySet` workers **at application**, including entries placed since the click. `RefreshMoonShotOrder` skips those that already changed phase and requests cancellation of **one** remaining entry per pass. A confirmed edit can precede the first cancel. If three fill while the cancellation travels, those three still need an [exit](exits.md#phase). The rest can remain executable until cancelled. Normal selection determines whether another bid qualifies. There may never be a twenty-coin order.

**What does a size of 20 mean?** For an automatic spot short selling the trader's own coins with percentage sizing, the holding includes 60 free, 30 reserved and ten already sold that workers still have to buy back. Using all 100 keeps the next 20% at 20 coins before restrictions, ten per step on an equal two-step grid. The holding can be refreshed periodically. Actual availability still constrains each order.

For a remote entry a positive non-Manual strategy size can replace the amount sent. Even Manual can [split one request into multiple full orders](orders.md#when-one-click-exceeds-the-preset).

## Checked, running and allowed to trade

A trader checks 65 of 100 strategies, filters down to five and presses Start. **All 65 can start.** The search narrows the cores in the navigation tree. Within each surviving core, Start follows the checks.

Search for NEW on a stopped core where no strategy matches. The core drops out. Create an empty folder named NEW and repeat. The folder keeps the core in the tree for navigation, so Start can reach all 65 again with no strategy visible.

| Action | What changes | What stays independent |
|---|---|---|
| Check the filtered folder | Matching descendants acquire staged checks. The five can all be checked with others still clear. | Confirmed activity, orders already in progress and [Enabled only in Report](reports.md#which-strategies-count-today) need their own updates. |
| Start checked in Strategies | Navigation selects cores. `core_start_stop_targets` overlays staged checks on **all rows** there. A staged uncheck counts because it needs sending. | Only changed checks accompany Start. Unapplied size, SL and list drafts stay behind. A running core with no targets can still receive Stop. |
| Phone toggle | Can send just the checks. A combined action that aged out can also lose Start or Stop while keeping checks. | A checked strategy can stay stopped. |
| Profit Monitor | A row button takes that row’s cores. The [fleet button](cores.md#what-did-start-start) can reach an entire hidden core before the display preset. Dispatch skips offline cores and those confirmed in the requested state. | Neither button reads unsent drafts in Strategies. A check already passed to the same SDK client can still travel with Start. |

**Three places can hold a check.** The Strategies button rebuilds its plan from local drafts. A changed target or workspace generation can invalidate it even after A → B → A. `strategies_action` can attempt Start even if setting a check failed.

The SDK adds its own `checked_delta` to Start and Stop. Check C on a phone hosted by this PC, then press Trading Start on the PC before the echo. That packet can carry C again even though the button supplied no checks. Another client has no such local change. Once the core has applied C, even an empty delta can start it. Stop preserves the selection. Running IDs arrive separately.

**Why disabling A depends on C.** A and B are active. C has just been checked. To disable A, `disable_running_strategy` would uncheck it and issue Start again. That would also launch C, so the command refuses. It needs a settled list, matching active IDs and checks on the other rows, and no open edits.

`SelectionGuard` tracks queued checks and the request UID. Stop or A's disappearance from active IDs ends the removal wait. With A alone active, `LastActive` returns without sending Stop.

### What a selection can change

The tree can share one visible traversal for keyboard navigation, Shift ranges and Select All. A keyboard or paste cursor can move without moving the start of a Shift range. Extending A → B → C then back to B should still select from A.

Text typed into search must stay with that field. A formula suggestion belongs to the visible editable field for the same selection. Reusing a widget by field name alone can insert it into another strategy or a historical view. Conversely, deleting B's draft need not discard A's cursor. A late reveal of a new row must yield to an explicit selection, including a version.

### Two effects of a stopped strategy

**Compact catalogue.** A stopped but checked strategy still contributes its whitelist. With the strategy feed enabled, `WhitelistWatch` takes the first nonempty union as a baseline. Seeing BTC first and then BTC plus SOL can request expansion on a supported Compact core. Seeing both for the first time does not. A failed expansion restores the earlier observation for a later attempt. A successful reply with zero additions can settle it silently.

The core rereads the whole current selection. At the 400-market expansion ceiling, success with zero added can leave SOL unavailable. Unchecking does not unload markets. Disappearance from a nonempty complete set can suggest a restart, while an empty set has a separate early return.

[A shared quote](market.md#when-sharing-a-feed-loses-a-market) still cannot make SOL tradable on that core. Conversely, checking a folder copy can change another account’s quote provider without starting a strategy.

**An empty hook.** When filters fail and an unfilled bid is confirmed cancelled, a hook worker can retain the instruction for up to ten minutes under the same `BuySet` UID with no exchange order. Repeated refusal during the wait does not restart the deadline.

An ordinary hook needs an active strategy to resume. A manually placed hook can retain its manual origin through Stop. After two seconds of suitable conditions and another hook check it can post again. A fill, cancellation of the instruction itself or expiry ends this opportunity.

After core restart, restoring a saved manual hook can involve new price, balance and filter checks against its saved distance. The return of a hook cannot establish that the old limit survived.

## Copy or move

First choose what to carry. A draft, a confirmed row and the currently checked folder can all differ on the same screen.

| Action | What travels | What the destination does |
|---|---|---|
| Copy a section | Displayed values including drafts or a selected version, excluding identity | Stage differences on the target. Matching values can clear stale drafts. |
| Copy rows | Published settings even if an unapplied SL is visible | Create new unchecked IDs. The destination picks unused names. Hook references by name resolve again. |
| Copy a folder internally | Published rows plus effective checks, including staged checks. Copying a whole core root omits checks. Selected descendants already inside a selected parent need only one copy. | Create unchecked, then `confirmed_checks` sends checks alone for verified new IDs. No Start accompanies them. |
| Paste the same text back from another editor | Without the matching clipboard metadata, external text goes through the recipient’s parser and schema. | Identical text alone cannot recover placement or the checked-folder intent. |
| Move or reorder on the same core | ID survives. Path and order have separate dates. | Returning to the same path needs no new date. A local empty folder can still have descendants. Expiry of a preview cannot recall a submitted order. |

`insert_specs` reserves nonzero IDs against the live list, pending creations and known history, including deleted and individually forgotten IDs available to the feed. This keeps a copy separate from an [explicit restoration](#history). Moving an entire [core](cores.md#updates-and-moves) can preserve IDs and carry checks separately.

An oversized folder path can prevent one row from going while others go. The wire limit is 255 **UTF-8 bytes**. On ordinary edits the core can preserve a longer existing path when the terminal sends it back as root.

### When can the source be removed?

A cut across cores is a copy followed by a conditional deletion. `paste_cut` rebuilds the source from current rows at paste. Moving a folder can therefore include a child added since Cut. Paste to All clears the move intent even with only one visible destination. A cut folder does not carry checks to the new IDs.

1. **Wait on B.** The terminal reserves names while the owning window waits, but another client can still use one. `PendingCreate::poll` follows the assigned IDs on the original Ready connection for up to 45 seconds. Losing that connection, closing the owner or timing out can end follow-up while submitted rows survive. An outstanding echo for one queued row can hold the batch.
2. **Separate results per row.** `created_strategies` compares the creation date, returned row and resolution. A supersession, recorded field change, non-service omission or still-open edit prevents verification. Losing [the percentage switch](#the-order-already-on-the-book) can turn 20% into a currency amount. A visible row with the right name is insufficient to check the copy or delete its source.
3. **Revisit A.** `reconcile_creates` rechecks both scopes, source connection and current list. Staged checks, drafts or open edits on the source ID keep that row. The original name, path and edit date must still match. Checked or active rows stay too. A changed neighbour need not block moving the others. `DeleteTarget::submit` also checks for a later queued edit before the SDK exposes it.
4. **Retire only what is still safe.** Each eligible row gets an explicit deletion with the relevant folder context. A late child can keep the folder alive. A failed removal can leave both copies. Omitting a row in a full list is insufficient to delete it. Deletion itself leaves accepted exchange orders to their workers.

A direct folder deletion must reconsider both membership and individual eligibility. Adding a third child changes membership. Starting one of the original two changes eligibility with unchanged membership.

**Deletion from Analytics.** Analytics can hide [a fixed set of rows or a fresh selection after deletion](reports.md#why-deleted-history-can-return). An inactive checked row needs a check change and acknowledgement. An active row takes the [guarded restart path](#checked-running-and-allowed-to-trade). `DisableWait` needs the row clear of both checks and activity. Only after it disappears from the strategy list can the report deletion proceed. A failed later step can leave report rows without a live strategy.

A confirmed sequence on A retains that address after selecting B, subject to authority, connection and unchanged target. Failure or cancellation ends the continuation. An unsent tree dialog has no such continuation. See [why history can return](reports.md#why-deleted-history-can-return).

### An old exit and a restored ID

Stop strategies, uncheck A and let its existing take keep working. Start B, which requires key 7. Change A's loss key from 7 to 8. Compare an in-place edit with deleting A and restoring it under the **same ID** before setting 8. Assume sessions start at zero, A pauses after a 5 USD loss, and the old take closes at −6 USD.

| Path | What the old worker reads | What the next entry sees |
|---|---|---|
| Edit in place | The updated strategy sets 8 and takes the pause. | This close supplies no 7 to B. A is paused. |
| Restore under the same ID | The worker retained the old strategy. It sets 7 and its old session takes the pause. | B can act while 7 is fresh. The restored A has a separate session without this pause. |

Both reports can carry the same ID. Even before closure the restored MoonShot with one active slot can miss the old worker when counting its own slots. `OneOrderPerMarket` can still block it via the shared market count. Restarting the core changes the experiment because a restored exit can resolve the strategy by name.

## A signal without an order

A strategy can pass initial selection, fail before placement or lose eligibility while its entry is resting. A shot selects markets periodically. A strike can wake a prepared worker on a trade. On an ordinary signal path, a key can already be set before an overload or order limit prevents entry. Sound, opening a [chart](market.md#alerts) and [sending an order](orders.md#dispatch) have separate conditions. Missing market or strategy data at the receiver can suppress a displayed detect even when the core acted.

Static coin lists become per-market flags. Dynamic lists refresh on their own schedules for requested criteria. A new blacklist can prevent entry or cause cancellation on a later recheck. It does not command a sale of a position. The sell path has its own checks. In particular, `SellEMACheckEnter` can prevent entry because the **sell** formula `SellByCustomEMA` already calls for exit. An empty entry formula and ignoring ordinary filters do not by themselves remove that check.

Distribution can leave the first row's whitelist empty and blacklist the other rows' shares on it. Empty means no positive restriction. Tomorrow's new coin can reach that row while explicit lists of yesterday's coins exclude it. A Compact core still needs the market. Reusing one parsed set for the chips and the draft requires the same displayed board and target IDs. A later confirmation against a changed list can remove its last coin and unexpectedly lift the entire restriction.

### What remains after clearing a key

**Filter the trigger diagram to one folder.** Key 7 used only elsewhere disappears. Reset still targets all keys on all markets of that core. Sent means [queued](runtime.md#feed). A successful reset clears live marks, leaving 7 assigned. Another folder can lose entry permission until a producer marks 7 again. An [exit already triggered](#when-an-unfilled-bid-can-sell-another-position) can continue.

Each live timestamp belongs to one core and market. A manual action, detect, working order or trade result can update it. With triggers enabled, an unfilled MoonShot with `ActiveTrigger` can refresh `TriggerKeyBuy` while resting. A completed buy can set the same key even without `ActiveTrigger`. Five seconds after the final mark, a three-second consumer fails and a ten-second consumer can still pass, even if the bid was cancelled unfilled.

With only key 7 fresh five seconds ago, any-key mode and a 60-second default, compare the diagram parser, the core and bulk list edits. The same confirmed field text can lead to different answers.

| `TriggerByKey` | Diagram | Core |
|---|---|---|
| `7=3 7=10` | First occurrence, three seconds | Last valid positive duration, ten seconds. Entry is still possible. |
| `7=10 7=3` | Ten seconds | Three seconds. Too late. |
| `7,8` | Invalid whitespace-delimited list | Commas can separate keys. 7 suffices. Bulk removal of token 7 leaves the combined token intact, unlike `7 8`. |
| `7 203` | Marks 203 out of range | The invalid list can block entry despite the valid 7. |

### When an unfilled bid can sell another position

B holds ten coins bought at 100 with a take at 110. It lists 7 in both `TriggerKeysBL` and `SellByTriggerBL`. An unfilled shot in strategy A on the same core and market can supply the mark. Listing 7 for sale alone without a live matching ban is insufficient. A normal resting shot also rechecks filters and can cancel even with `CancelByTriggerBL` off. An ordinary entry with ongoing filter checks disabled can depend on that separate cancellation switch after the initial check.

1. Clear 7 before B checks it and prevent refresh. The take can remain at 110. Once B sees the ban the exit decision survives clearing the key. Keys and the sell formula run before the `SellByFilters` switch. A delay below 0.1 seconds can go straight to Panic.
2. With `SellByFiltersDelay` five seconds and price limits permitting, the worker requests a move towards the last buy price, say 101 on the long. A short starts from the last sell. A missing side can fall back to the last trade, then the ask. The allowed drop and isolated liquidation guard can constrain the target.

   If four fill and the key is cleared, the other six can still go to [Panic](exits.md#panic) once elapsed time exceeds the delay. The worker remembers when it decided but rereads the strategy's delay. A fill during replacement further reduces the remainder.

3. If all ten sell at 101 first, the move below 95% of the original 110 can change the reported reason to `Manual Sell`. A trader dragging 110 to 109 can instead leave `Sell Price`. On this ordinary shot both replacements can stop automatic `PriceDown`.

   The [reason](research.md#who-decided-to-sell) can exclude the automatic sale from the [tuner sample](research.md#evidence) and admit the manual one. The row can lose its claim on [desktop tape](research.md#which-tapes-survive-cleanup) while Station keeps the interval. Use the timing of the actual move and fill to identify the cause.

### Session limits

A [joined exit](exits.md#joining-exits) can remove neighbouring entries and pause a participant whose ID is absent from the final report. Session counters also have different reset boundaries.

| Apparent reset | What changes on the next decision |
|---|---|
| Market profit shows zero after inactivity | A strategy paused after a losing streak can keep its pause and size reduction. A 100 USDT budget halved after one streak still gives 50 once the pause ends. Resetting all strategy sessions on that market clears both and allows 100. One `SessionResetTime` period instead leaves 90% of the result, decrements nonzero streak counters and keeps the pause timestamp. |
| Both AutoStart totals show zero | Reset during a working take. The session cutoff uses report ID and the all-time cutoff uses entry time. A −6 USDT close updating the old row can miss both displays but enter recent results in memory. With a one-trade limit of 5 the core can take the lower of −6 and zero and stop strategies. |
| Emulation excluded from loss checks | An isolated simulated −8 can be absent from automatic-stop memory and the hourly loss total but present in market and strategy sessions. With the relevant filters enabled, another strategy's `TotalLoss` limit of 5 can allow entry while `SessionProfitMin` of −5 blocks it. The simulated close can also supply a real strategy's loss key. See [other effects of emulation](orders.md#which-account-was-live). |

## Manual

A trader can choose a different Manual strategy on each terminal connected to the same core. The next entry carries the explicit ID. The core’s shared Manual switch can still affect [a later exit or Join](orders.md#dispatch). Changing `UseHookStrategy` edits the actual strategy for everyone.

### When the pinned Manual disappears

A Manual choice belongs to one terminal and connection. The [entry resolver](orders.md#who-sets-the-exit) uses the saved ID while it still denotes a Manual. Renaming it can leave the pin intact. Reusing that ID for a different Manual can therefore beat a matching name elsewhere. A key change can discard the pin without discarding the name.

With a named choice on and strategy delivery enabled, compare these outcomes before submitting the [entry](orders.md#who-sets-the-exit).

| Returned list | Outcome at order preparation |
|---|---|
| Empty, or other Manuals present without the chosen ID or name | `manual_strat_unresolved` can refuse the click. |
| Nonempty but contains no Manual | The effective switch is off. Ordinary order terms can apply. |
| Chosen Manual present, named hook missing | A strategy ID is available for entry. The terminal cannot establish the hook’s protection. A dash does not mean a zero stop. |

**Turn off strategy delivery after selecting Manual 7.** The missing-name check is now skipped. Reconnecting the same row can keep 7 in memory. `manual_strat_state` still finds it, so entry sends 7 and skips group exit sync. Relaunch with delivery still off. The same click can now send a [bare entry](orders.md#when-is-the-take-priced) and write the group's exit settings to the core.

**What if 7 changed on the core?** The order names an ID. A missing ID blocks placement. An ID that now denotes a different strategy still resolves. A terminal remembering Manual 7 can ask for 100 while the core sizes the entry at the new strategy's 500. The gap is between the type used to prepare the order and the type found at execution.

### Who owns the next take and stop?

* **Take.** With strategy pricing, zero `SellPrice` on a plain Manual can use the core’s main take. A working hook can derive its own sale from movement. Ignoring the strategy price gives the terminal responsibility for the target. At expected entry 100 and S3 of 1.5%, the planned price is 101.50. A stale overlay of 0.5% would give 100.50. The order therefore reads the effective personal or group exit set including its active S slot. Editing the strategy to fix this one click would affect other trades.
* **Ignore Sell Price** writes shared configuration. `IgnoreSellLocal::pending` bridges up to 35 seconds using a revision for this field. An unrelated setting cannot confirm a click. One matching change releases the local choice. Two changes can return off → on → off between frames, in which case the current core value wins. Conversely an old off still on screen cannot confirm a new off requested after a pending on.
* **Stop.** `exit_source_strategy` uses Manual when the hook name is empty or the resolved hook has zero `HookPriceDistance`. Otherwise it uses that MoonHook. The label can preview an edit before the stop changes source. Clamping an inherited −25% to the editor's −20% limit would change protection.
* **How long does an edit last?** The terminal remembers the edited fields by core and Manual ID. A local −2% can apply to both BTC and ETH. Changing only the percentage leaves the enable switch with the strategy. Switching from hook H1 to H2 hides H1's edit. Switching back brings it back unless an edit for H2 replaced it. Relaunch clears this local choice.
* **Each entry needs a fresh match.** With Classic's own stop logic (`mb_logic`) on, local editing is locked and no extra stop goes out. Otherwise `queue_visible_stop` needs a change against the same source. Two disabled stops agree regardless of percentage. Applying a price needs an expected fill and [a match to this order](exits.md#matching-a-later-stop-to-one-order).

## Writes

Before applying a settings page separate three addresses. Who supplied the draft? Which cores will receive it? Which current settings will each overlay? A chart switch can leave the owner unchanged. Losing access or replacing [the original process](cores.md#identity) invalidates it. Some actions, including a compact emulation toggle, can go immediately and survive cancellation of the rest of the dialog.

### Changing recipients while editing

Selecting A then B directly can discard the original draft. A → A+B → B retains an overlapping recipient at every step. When lifting a coin from A’s blacklist while editing both, the immediate action goes to A. If the list was untouched, advance the baseline as well as the draft. Otherwise applying an unrelated field can copy A’s blacklist to B. With a common list **already staged**, lifting the coin changes that draft and the list must remain selected. Each recipient needs its own fresh page with pending changes and selected fields overlaid.

The compact settings queue combines list changes up to the next order. Its echo must match the resulting ban per affected coin. An unrelated reply cannot settle it. Even starring a market can use a [full configuration write](cores.md#whose-edit-reaches-the-core). Transactions in another terminal have their own queues.

### What Undo can remove

First identify [which cores the coin menu addressed](workspace.md#which-cores-does-the-coin-menu-reach). The permanent core blacklist has both text and an enable switch. A strategy exclusion edits `CoinsBlackList` on one ID. A temporary ban expires. Undo can restore only the remaining duration. None of these actions recalls an accepted order.

1. Add BTC, then ETH before the BTC echo. `SentBlacklist` recognises earlier states during the 15-second wait and composes ETH with the pending list. A different published edit can replace the basis. [Tuner list writes](research.md#which-change-reaches-each-target) need to see this pending state too.
2. Undo the first addition. `BlacklistAdd::revert` can remove BTC while preserving ETH. If BTC was removed and added again by a later action, the first Undo no longer owns it. A later explicit enable choice also prevents restoring a stale disabled flag. After the wait expires the old action cannot undo newer work.
3. Start instead with BTC already present in a disabled list. Adding it can still enable the list. The batch path can remember an enable-only change for Undo. A single-token insertion with nothing newly inserted provides no such undo operation.

## History

### Which copy survives a restart?

Routine SDK reconciliation can merge with a local list and recreate a row absent on the core if a deletion message was missed. An authoritative reload can instead replace that basis, including outstanding edits started since the request. Neither operation reads the strategy archive. After a [reconnect](cores.md#readiness), a retained row can be useful for inspection while list and schema are still stale for writing. A new process can send identical content. An unchanged signature cannot establish fresh receipt.

The archive takes a full observation with schema defaults. `apply_strategy_delivery_ack` advances its delivered generation only on commit. A refused or failed delivery needs retry even on a quiet core. First observation after connection leaves authorship unknown. Later `LocalStratEdits` marks **specific IDs** for 30 seconds, including the IDs assigned to new copies. Another client editing the same ID inside that interval can still look local. The core’s own saved-edit journal can include changes made while both terminal and Station were offline.

### Restore the settings or the identity?

Suppose history ignores size. Changing 100 to 200 can update head metadata without creating a version. A later significant SL edit records the full row with 200. `apply_full_set` marks an absent ID deleted only on a **nonempty** full observation. Restoring unchanged significant content can reopen the latest interval. Deleting the last row and observing an empty list is a different case.

| Action | What returns |
|---|---|
| Restore fields on a live strategy | `stage_version_into_current` compares against today’s kind, defaults and exclusions. It replaces that ID’s drafts with differences, possibly clearing all of them. Apply is still required. |
| Restore a deleted strategy | Combine head kind and path with the latest version’s fields. Submit the old ID unchecked if absent. Before the significant SL edit this can restore 100. An [old worker](#an-old-exit-and-a-restored-id) can still refer to the earlier object. |
| Forget a deleted strategy | Remove local versions and mark the cutoff on this machine. Orders and trades remain, but the [last claim on recorded prices](research.md#which-tapes-survive-cleanup) can disappear. The Station copy has its own lifetime. |

### When two observers disagree

A version starts at observation time, at least one millisecond after the previous start. A terminal can first see B at 12:05 while an Account station saw it at 12:03. A 12:04 entry can move from A to B after sync with **no live edit**. The lighter Reports station has no such archive.

* A unique [Station mapping](cores.md#station) identifies the chain. Equal count and equal first and last starts can skip comparison, even with different contents in the middle. The terminal takes a safety snapshot before the first incoming merge. A failed snapshot blocks that pass.
* `merge_chain` aligns significant contents in sequence, with the station first on both sides. It can take the earlier start for a shared row, preserve each observer’s own dump and return missing versions to the station. A local purge excludes incoming observations before its cutoff. Newer ones can still arrive. Each chain keeps up to 4,096 versions.
* Two observers ignoring size can therefore agree on version boundaries while retaining different raw sizes. A match on formatted version, author or time alone cannot establish the terms of a particular entry.

**Entry in a gap.** The terminal saw A, then B, deletion, then a changed C under the same ID. For a trade recorded between deletion and C, [version statistics](reports.md#same-last-record-three-results) find no interval. The trade window’s `version_at` finds the last start, B. [Replay](research.md#evidence) needs a covering interval, so `load_raw_json_at` falls back to the earliest row, A. Restoring B unchanged can reopen its interval and erase the gap.

Version statistics count entries inside each stored interval, including open rows and hidden trades, but sum profit only for closed ones in one known currency. They do not inherit the visible report filters. A liquidation with no stored ID can acquire a name in Report while remaining absent from those statistics. Compare [attribution within one second](reports.md#time), the actual captured inputs and the [replay basis](research.md#evidence) before reading any version as the settings that governed a particular order.
