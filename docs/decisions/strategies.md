# From a field edit to a live strategy

[Decision map](../DECISIONS.md) · [Research](research.md#apply) → **Edit and run** → [Entry](orders.md) → [Version evidence](#history)

[Live bids](#the-order-already-on-the-book) · [Start](#checked-running-and-allowed-to-trade) · [Copy](#copy-or-move) · [Restore](#an-old-exit-and-a-restored-id) · [Triggers](#what-remains-after-clearing-a-key) · [Loss limits](#session-limits) · [Manual](#manual) · [Two writers](#writes) · [History](#history)

A trader doubles a MoonShot entry. Saving the size for the next order can preserve the existing bid's place in the queue. Refreshing the bids already out can cost that place. Both actions can leave exactly the same number in the editor.

The terminal identifies a strategy by core and `StrategyID`. Names also serve as references, paths group rows and order can decide [which strategy manages a joined exit](exits.md#joining-exits). The selected row, next launch selection, currently active IDs and live workers can all differ.

## Apply

1. `edited_field_value` prefers the local draft, then a change in an outstanding edit, then the published row and finally a schema default. A missing value need not mean Off. A mixed selection offers the fields shared by the relevant schemas and kinds. A rule that hides an editor cannot turn off the core's own check.
2. `apply_field_edits` compares the captured plan with the current workspace, values and targets. Drafts in scope can include rows no longer selected. Invalid free text can stay in the editor. Sendable edits go out by core. A local error on B can return before clearing the drafts even though A already accepted its packet. Repeating Apply can send A another edit.
3. `handle_edit_fields` delegates to `edit_fields`. A changed signal type determines which fields can be stored. A missing strategy, an unsupported field for the new kind and a value outside its type or range have different failure paths. Other fields can still go out. Compare numbers at field precision. Formatting both values to six decimals can hide a change from 0.000123 to 0.00012345. A fractional threshold accepted by search may be invalid in an integer field. [Tuner writes](research.md#apply) need at least one applicable change before adding a comment.
4. The basis for the next edit includes confirmed rows, outstanding desired snapshots, local creations and pending changes to row order. A subsequent SL edit here can already carry a new TP before the first reply. With unchanged ID sequence and folder tree, only changed rows need transmission. **A list delta still contains whole strategies.** In a compact record, omitted fields in the sender's dictionary can take defaults. An existing field outside that dictionary is untouched by this step. New strategies start with their own defaults.
5. Applying the row can change another strategy. Resolving a subordinate MoonHook by name can enable its AutoBuy, zero its separate size and uncheck it for independent Start. A renamed copy need not receive the link. A returned row shows what the core currently reports. Persistence across a core restart requires successful storage as well.

**Two terminals.** Start with TP 1%, SL −2%. A sends TP 3%. B changes SL to −4%. At equal format and a later edit date, B can win with **TP 1%** if it built the row before seeing A's change. If B saw the new row first, it sends TP 3%. Neither button log identifies the basis.

**Two edits of the same ID.** The edit date advances to at least the previous date plus one. `strategy_ver` describes the format. At equal date and format the SDK compares content, including check, kind, path and schema defaults. A match is `Confirmed`. A different value is `Adjusted`, for example MoonShot reducing three orders to one. A revision ahead in one coordinate and no older in the other can yield `Superseded`. A later date with an older format does not meet that test. At 45 seconds `TimedOut` can leave an open edit that a later snapshot still resolves.

The SDK replaces its set of outstanding snapshots on staging, with one current wait per ID. Two quick edits can thus share one eventual echo. An acknowledgement cursor separates older observations on this core, without proving which click authored the next one. If the first reply and a still-open second edit arrive together, a consumer clearing the wait on the first reply can copy a stale row. On a quiet core a delayed acknowledgement needs the changed rows from the same snapshot published first. No fresh event may arrive to correct them. A strategy publication can also request an Orders table refresh. Conversely the strategy tree tracks unfinished orders even if no strategy changed. Reusing the tree solely by strategy revision would miss the first working order.

The editor banner can show one result. First take the newest note for each (core, strategy ID) after that core's cursor. A later confirmation cancels the relevance of an earlier adjustment for that pair. Only then rank supersession above adjustment among the remaining pairs. This needs just the winning note for display. Ranking all unread notes first can revive a resolved conflict. A menu or tuner still needs to retain an independent wait for A after sending to B.

### The order already on the book

`can_refresh_buys` requires no open edits on the affected cores and a MoonShot edit to `OrderSize`, `Short`, `EmulatorMode` or `AutoCancelBuy`. The refresh instruction goes with the **batch**. The core checks actual changes and also recognises `OrderSizePercent`. That field alone does not unlock the button. Include it in a batch with a qualifying change and it can affect refresh.

The core marks working `BuySet` entries for affected strategies. A timer pass skips workers that changed phase and requests cancellation of one still-working entry. Normal selection then decides whether a replacement qualifies. If three coins fill meanwhile, they still need an [exit](exits.md#phase). If the market falls out of selection, there may be no new bid. A settings confirmation is compatible with either outcome.

An existing worker can reread the edited strategy even though copied protection and the exchange order have their own lifetimes. At 12:25 change an all-day shot to minutes 15 through 20 of each hour and edit the size **without** a refresh. The old quantity can remain, but the next filter pass can cancel the bid because the schedule is now closed. The end of this window alone does not sell an existing position. Compare the [time boundary in replay](research.md#apply).

**What does a size of 20 mean?** For an automatic spot short selling the trader's own coins with percentage sizing, the holding includes 60 free, 30 reserved and ten already sold that workers still have to buy back. Using all 100 keeps the next 20% at 20 coins before restrictions, ten per step on an equal two-step grid. The holding can be refreshed periodically. Actual availability still constrains each order. For a remote entry a positive non-Manual strategy size can replace the amount sent. Even Manual can [split one request into multiple full orders](orders.md#when-one-click-exceeds-the-preset).

## Checked, running and allowed to trade

A folder contains a hundred strategies. A trader checks 65, filters the list to five and presses Start. **All 65 can start.** The outcome changes when the filter hides the entire core.

* A folder checkbox acts on matching descendants. The five can all be checked with other children left unchecked. The active-only filter reads confirmed activity. A checked row, a stopped core and a row with an unfinished order answer different questions.
* Start checked narrows **cores** through navigation. On each included core `core_start_stop_targets` overlays staged checks on **all** rows. A staged uncheck is a target too because it needs sending. Only check changes accompany Start. Unapplied field edits stay out. The toolbar captures a plan and the click rebuilds it. A changed plan or workspace generation can invalidate the whole action even after A → B → A. An already running core with no targets can still be stopped.
* A phone toggle can send checks alone. A stale combined action can also lose its Start or Stop and keep the checks. A failed check edit can still be followed by a Start attempt. On the combined path the core applies selection before starting permitted algorithms. Stop leaves selection available for later.
* `SelectionGuard` tracks queued checks, SDK selection, confirmed selection and acknowledgements by request UID. The active set arrives separately, sometimes before the descriptions. Another terminal can change it immediately. A check mark after reconnect cannot establish a launch. Disabling one of two active strategies requires the expected active set, settled checks and no conflicting edits before asking to run the remaining selection. Otherwise a newly checked neighbour could start. A wait for removal ends on Stop or disappearance of the requested active ID. For the last ID this path returns `LastActive` without sending Stop.
* **Profit Monitor** selects cores differently. A row button gets the row's cores. The fleet header, when enabled, gets active connections in active groups before the display preset. An entire hidden core can receive Start. Dispatch skips offline cores and those confirmed in the requested state. It sends no checks or edits from Strategies.

The tree can share one visible traversal for keyboard navigation, Shift ranges and Select All. A moving keyboard or paste cursor and the start of a Shift range have different jobs. Extending A → B → C then back to B should still select from A. Text typed into search must stay with that field. A formula suggestion belongs to the visible editable field for the same selection. Reusing a widget by field name alone can insert it into another strategy or a historical view. Conversely, deleting B's draft need not discard A's cursor. A late reveal of a new row must yield to an explicit selection, including a version.

### Two effects of a stopped strategy

**Compact catalogue.** A stopped but checked strategy still contributes its whitelist. With the strategy feed enabled, `WhitelistWatch` takes the first nonempty union as a baseline. Seeing BTC first and then BTC plus SOL can request expansion on a supported Compact core. Seeing both for the first time does not. The core rereads the whole current selection. At the 400-market expansion ceiling, success with zero added can leave SOL unavailable. Unchecking does not unload markets. Disappearance from a nonempty complete set can suggest a restart, while an empty set has a separate early return. [A shared quote](market.md#provider) still cannot make SOL tradable on that core.

**An empty hook.** When filters fail and an unfilled bid is confirmed cancelled, a hook worker can retain the instruction for up to ten minutes under the same `BuySet` UID with no exchange order. Repeated refusal during the wait does not restart the deadline. An ordinary hook needs an active strategy to resume. A manually placed hook can retain its manual origin through Stop. After two seconds of suitable conditions and another hook check it can post again. A fill, cancellation of the instruction itself or expiry ends this opportunity. After core restart, restoring a saved manual hook can involve new price, balance and filter checks against its saved distance. The return of a hook cannot establish that the old limit survived.

## Copy or move

| Operation | What survives | Where the two paths diverge |
|---|---|---|
| Copy a section | Visible draft or selected version, excluding identity. Differences become target drafts. Values already matching the destination can clear stale drafts. | Edit SL without Apply, then copy the whole row. The row clipboard instead takes published data. External text must pass the target's parser and schema. Equal names do not imply equal defaults. |
| Move or reorder within one core | ID survives. Path and order can change independently and have their own dates. | Returning to the same path needs no new date. An empty local folder can still have descendants to move. Expiry of a local reorder preview cannot retract a submitted sequence or prevent it appearing in a later full write. |
| Create on another core | A free name and new ID. Creation starts unchecked. References by name resolve again on the destination. | If `OrderSizePercent` was omitted, 20 can become a currency amount. A checked selection for a future run requires a separate instruction. [Moving a core](cores.md#updates-and-moves) can preserve IDs and transfer selection separately. |
| Cut from A to B | Destination creation precedes source retirement. `reconcile_cut_followups` waits up to 45 seconds for names, then rechecks scope and builds a source plan using ID, name, path and eligibility. | A matching name can belong to someone else. It cannot establish the assigned ID, accepted revision, fields or units. A row can exist on both cores. |

**When can the source be removed?** For a cut to preserve the strategy, compare each newly assigned destination ID and its returned revision with the intended fields and units. A newer revision, significant adjustment, pending edit or omitted size unit leaves that source unsafe to remove. Back on A, the original connection, authority, current list, row date, name and path still matter. Local unchecking cannot prove the strategy stopped. A new draft or outstanding write on that ID matters even before the SDK exposes it. An unrelated edit on a neighbour need not block it. Closing the owning window can end its wait and name reservation while already sent creations survive. Reservations can prevent collisions within one terminal while waiting, never across clients.

To preserve checks on a folder copy without issuing Start, apply them separately to confirmed new IDs. That requires evidence of the folder copy. Identical text pasted from an external editor, a single strategy, a cut and Paste to All after cutting cannot establish that intent. Pasting to all remains a copy even with one visible recipient.

**Deletion.** The delete path needs the strategy unchecked and inactive. The core checks activity again. An omitted row in a full list alone is no deletion command. Deleting a strategy does not withdraw an accepted exchange order. For a folder compare the original ID set and individual eligibility again. A new row changes membership. Starting one of the original two changes eligibility with unchanged membership. Each removal needs the original folder context if cleanup is requested. A late third row can keep the folder alive when the core tests emptiness.

Analytics can delete report rows alone or continue through Stop, strategy deletion, report removal and empty-folder cleanup. An already confirmed sequence on A must keep that address when the user switches to B, subject to connection, scope and unchanged target. Losing authority, failure or cancellation ends the continuation. Report-only removal has its own current scope. An unsent tree dialog has no such continuation. See [history returning after deletion](reports.md#why-deleted-history-can-return).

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

The trigger diagram describes possible producers and consumers. The live timestamp belongs to one core and market. A manual action, detect, working order or trade result can update it. With triggers enabled, an unfilled MoonShot with `ActiveTrigger` can refresh `TriggerKeyBuy` while resting. A completed buy can set the same key even without `ActiveTrigger`. Five seconds after the final mark, a three-second consumer fails and a ten-second consumer can still pass, even if the bid was cancelled unfilled.

With only key 7 fresh five seconds ago, any-key mode and a 60-second default, compare the diagram parser, the core and bulk list edits. The same confirmed field text can lead to different answers.

| `TriggerByKey` | Diagram | Core |
|---|---|---|
| `7=3 7=10` | First occurrence, three seconds | Last valid positive duration, ten seconds. Entry is still possible. |
| `7=10 7=3` | Ten seconds | Three seconds. Too late. |
| `7,8` | Invalid whitespace-delimited list | Commas can separate keys. 7 suffices. Bulk removal of token 7 leaves the combined token intact, unlike `7 8`. |
| `7 203` | Marks 203 out of range | The invalid list can block entry despite the valid 7. |

**The same mark can force a sale.** B holds ten coins bought at 100 with a take at 110. It lists 7 in both `TriggerKeysBL` and `SellByTriggerBL`. An unfilled shot in strategy A on the same core and market can supply the mark. Listing 7 for sale alone without a live matching ban is insufficient. A normal resting shot also rechecks filters and can cancel even with `CancelByTriggerBL` off. An ordinary entry with ongoing filter checks disabled can depend on that separate cancellation switch after the initial check.

1. Clear 7 before B checks it and prevent refresh. The take can remain at 110. Once B sees the ban the exit decision survives clearing the key. Keys and the sell formula run before the `SellByFilters` switch.
2. With `SellByFiltersDelay` five seconds and price limits permitting, the worker immediately moves the take towards the last buy price, say 101. If four fill and the key is cleared, the other six can still go to [Panic](exits.md#panic) once elapsed time exceeds the delay. The worker remembers when it decided but rereads the strategy's delay. A fill during replacement further reduces the remainder.
3. If all ten sell at 101 first, the move below 95% of the original 110 can change the reported reason to `Manual Sell`. A trader dragging 110 to 109 can instead leave `Sell Price`. On this ordinary shot both replacements can stop automatic `PriceDown`. The [reason](research.md#who-decided-to-sell) can exclude the automatic sale from the [tuner sample](research.md#evidence) and admit the manual one. An excluded row may cease to retain its own tape, though overlapping trades can keep the data. Use the timing of the actual move and fill to identify the cause.

### Session limits

A [joined exit](exits.md#joining-exits) can remove neighbouring entries and pause a participant whose ID is absent from the final report. Session counters also have different reset boundaries.

| Apparent reset | What changes on the next decision |
|---|---|
| Market profit shows zero after inactivity | A strategy paused after a losing streak can keep its pause and size reduction. A 100 USDT budget halved after one streak still gives 50 once the pause ends. Resetting all strategy sessions on that market clears both and allows 100. One `SessionResetTime` period instead leaves 90% of the result, decrements nonzero streak counters and keeps the pause timestamp. |
| Both AutoStart totals show zero | Reset during a working take. The session cutoff uses report ID and the all-time cutoff uses entry time. A −6 USDT close updating the old row can miss both displays but enter recent results in memory. With a one-trade limit of 5 the core can take the lower of −6 and zero and stop strategies. |
| Emulation excluded from loss checks | An isolated simulated −8 can be absent from automatic-stop memory and the hourly loss total but present in market and strategy sessions. With the relevant filters enabled, another strategy's `TotalLoss` limit of 5 can allow entry while `SessionProfitMin` of −5 blocks it. The simulated close can also supply a real strategy's loss key. See [other effects of emulation](orders.md#which-account-was-live). |

## Manual

The [choice for manual entry](orders.md#who-sets-the-exit) is local to the connection. Changing `UseHookStrategy` edits the strategy itself on the core. The displayed hook can already reflect an outstanding edit while stop selection still uses the returned strategy. `exit_source` keeps the Manual ID for an empty hook and searches by name for a named one. A rename can preserve the pinned Manual and break its hook reference.

**Which price applies?** When the strategy owns the sale, zero `SellPrice` on a plain Manual can use the core's main take. A working hook can derive its own sale from movement. An unknown hook target cannot be inferred from a saved group percentage. Ignoring the strategy price gives the terminal responsibility for the target. At expected entry 100, S3 of 1.5% means 101.50. If a seeded overlay still supplies 0.5%, the [planned sell](orders.md#who-sets-the-exit) can instead be 100.50. To preserve the visible target, read the group or personal set, including its active S slot. Changing the strategy's own field to fix one click would affect other trades.

The Ignore Sell Price switch writes shared configuration. A local preference can bridge up to 35 seconds before an echo. The confirmed setting regains control when that echo arrives. Keeping it for the full period after confirmation can mask another terminal's reversal. Compare off → on → off on the core between two UI passes. A change to an unrelated field cannot distinguish that sequence from an unanswered click. A local off echo already on screen cannot confirm a newly requested off after an intervening on.

**Which stop applies?** Seeding the overlay only once per core, Manual ID and resolved source would hide later changes to that same source. The core can keep Manual when `HookPriceDistance` is zero even with a named hook. A missing hook or schema leaves the strategy's protection unresolved. Substituting the saved group's stop could send a [per-order override](exits.md#stop-ownership) to the wrong trade.

The overlay reads the current source and keeps only the trader’s explicit edits for that source. Editing a percentage must leave later changes to the enable switch effective. Changing hooks must not transfer the old override. Applying the manual input limit to a −25% strategy stop would move it to −20% without a trader edit. With core-managed `mb_logic` a local adjustment is locked. The [shared Manual switch](orders.md#dispatch) used for a later sale or Join remains a separate decision.

## Writes

Three addresses can differ. The draft has a source, Apply has a recipient set, and each recipient has its own current basis. A compact dialog can issue immediate actions such as toggling emulation even if the trader later cancels the remaining fields. A chart switch need not change the draft owner. Losing access or replacing the [original process](cores.md#identity) invalidates that address. A delta applied to the owner's fresh state can preserve unrelated TP and leverage edits where a stale whole page would undo them.

* A permanent exclusion has an enable switch. Adding a coin already present can still enable the list. A strategy exclusion edits `CoinsBlackList` on one ID. A temporary ban expires. Undo can restore only the remaining time of the old ban. A second click before confirmation must account for the pending change, while a new external edit can change the basis again. Removing a ban cannot recall an order already submitted.
* The compact queue composes additions and removals up to the next order and must match the resulting ban for each affected coin. An unrelated echo cannot settle it. Even starring one market can use a full configuration write. Sending a page taken before a compact SL echo can put the old SL back. The usual wait for that queue to drain has an [automation exception](runtime.md#feed). A second terminal can still write between reading and sending.
* Selecting A then B directly can discard the old draft. A → A+B → B retains an overlapping recipient at every step. The resulting fields selected for Apply can differ.

Lift one coin from the anchor core's blacklist while editing A and B. The immediate action targets A. If the list was untouched, advance the baseline as well as the draft. Otherwise a later Apply of an unrelated setting could copy A's blacklist to B. If the trader **already staged a common list**, the lift changes that draft and the field must stay selected. Each recipient gets its own page with earlier pending changes and the selected fields overlaid.

## History

Routine strategy reconciliation can merge with the SDK's local list and recreate a row missing from the core. Missing a deletion message therefore differs from receiving it. An explicit authoritative reload can replace that local basis, including outstanding edits started since the request. This exchange does not read the archive. After a [reconnect](cores.md#readiness), old rows useful for inspection do not establish a current list and schema for writing. A replacement process may republish identical content. An unchanged signature alone cannot prove fresh receipt.

`apply_full_set` keeps head metadata and versions of significant content. Under a policy ignoring size, changing 100 to 200 can advance the head without creating a new version. A later significant SL edit records the full row with 200. The core's own journal can record both edits. In that journal Active can reflect selection. A missing ID in a **nonempty** full observation closes its version and marks the head deleted. An empty set skips that cleanup. Restoring unchanged content can reopen the last interval.

| Action | Which fields return |
|---|---|
| Restore fields on a live strategy | Compare against today's schema and exclusions. Replace that ID's drafts with differences and wait for Apply. |
| Restore a deleted strategy | Combine head kind and path with the latest version's fields and send the old ID unchecked. Before the SL edit above this can restore 100. An [old worker](#an-old-exit-and-a-restored-id) can still hold the previous strategy. |
| Forget a deleted strategy | Clear its local history. This does not issue an exchange cancellation. |

A version starts at observation time, at least one millisecond after the previous start. A local authorship hint can cover the whole core for 30 seconds after creation. Another client's change can receive it. Assigned IDs allow narrower marking. Station sync can skip matching version counts and first and last start times. That shortcut does not compare every field. Combining observations can move the recorded boundary earlier and reassign trades without changing any live setting.

`version_at` takes the latest start at or before an instant for the core and ID. In a gap after deletion it can identify the last preceding version. `load_raw_json_at` seeks a covering interval and can fall back to the **earliest** record. Version statistics count entries in the report's time interval, including open rows, but sum profit only for closed ones. They do not inherit the visible report filters. A liquidation lacking an ID can introduce a name lookup. Compare [attribution within one second](reports.md#time), the actual captured inputs and the [replay basis](research.md#evidence) before reading any version as the settings that governed a particular order.
