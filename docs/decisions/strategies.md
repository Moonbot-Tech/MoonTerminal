# From a field edit to a live strategy

[Decision map](../DECISIONS.md) · [Research](research.md#apply) → **Edit and run** → [Entry](orders.md) → [Version evidence](#history)

A trader doubles the size of a MoonShot entry. An existing bid is close to the front of the queue. Keeping that place and replacing the order at twice the size express different instructions. Track the saved value, the request to refresh buys, and the remaining exchange quantity separately.

## Apply

1. The [editor](../../crates/moon-ui-gpui/src/strategies/actions.rs) owns local field changes. `apply_field_edits` assembles a plan at the time of Apply, checks scope and target rows, and groups the sendable edits by core. A later failure on B cannot recall a packet already accepted locally for A. Check each recipient before retrying a group.
2. [`handle_edit_fields`](../../crates/moon-core/src/feed/live/commands.rs) delegates to [`edit_fields`](../../crates/moon-strategy-ops/src/ops/edit.rs). A one-cell UI edit can be a rebuild from a strategy snapshot. A change of signal type can change which other fields are storable. A missing strategy, a field absent for the resulting kind and an unparseable value have different refusal paths. Other fields may have survived.
3. Compare the basis used to rebuild, the outstanding edits and the returned row. When two terminals edit TP and SL on the same strategy, did the second one already see the new TP? When one terminal applies twice, which operation does the first echo settle? A name or a matching timestamp alone cannot answer either question.
4. [`can_refresh_buys`](../../crates/moon-ui-gpui/src/strategies/actions.rs) gates the request to affect working entries. The instruction travels with the edit batch. For an ordinary save check subsequent strategy decisions separately from the existing bid. For a refresh follow the old [worker](exits.md#phase) through cancellation. Coins already bought still need an exit. A market that no longer qualifies can have no replacement bid at all.

When several cores reply, the [editor banner](../../crates/moon-ui-gpui/src/strategies/params/panel.rs) can show only one result. First keep the newest note for each (core, strategy ID) after that core's [acknowledgement cursor](../../crates/moon-ui-gpui/src/strategies/params/model.rs). A later confirmation clears the relevance of an earlier adjustment for that pair. Among the remaining pairs a superseded edit takes precedence over an adjustment. Reversing those two steps can report a conflict that the core has already resolved.

## Checked, running and allowed to trade

A folder contains a hundred strategies. A trader marks 65, filters the list down to five and presses Start. Would they launch just five?

* [Clicking the folder box](../../crates/moon-ui-gpui/src/strategies/tree/checks.rs) uses [matching descendants](../../crates/moon-ui-gpui/src/strategies/logic.rs). Five visible children can all be checked while others in that folder remain unchecked.
* [Start checked](../../crates/moon-ui-gpui/src/strategies/actions.rs) uses a different boundary. A narrowing filter decides **which cores** take part. For a participating core, `core_start_stop_targets` considers **all its rows**, combining staged checks with the snapshot. If all 65 checks are on that core and unchanged, hiding 60 rows leaves all 65 in scope. Hiding the whole core removes it. A staged uncheck also counts as a target because it needs sending. A target count is therefore a poor count of strategies that will run.
* [The toolbar](../../crates/moon-ui-gpui/src/strategies/tree/mod.rs) captures a plan. The click rechecks it against the current scope. A running core with zero targets can still be stopped. [The wire operation](../../crates/moon-strategy-ops/src/ops/checked.rs) can record a failed check edit and still attempt Start. Verify the returned active set.

* [`SelectionGuard`](../../crates/moon-core/src/feed/live/commands.rs) tracks checks, the runtime active set and acknowledgements by request UID. For a combined action that goes [stale](../../crates/moon-core/src/feed/live/stale.rs), checks may still be delivered with the start/stop part removed. A check mark after reconnect is weak evidence for a launch.
* Disabling one of two running strategies must preserve the other. [`disable_running_strategy`](../../crates/moon-core/src/feed/live/commands.rs) checks the expected active set, confirmed selection and outstanding edits before asking the core to run the remaining selection. For the last active ID it returns `LastActive` without sending Stop here. A changed checkbox alone cannot settle either request.
* A running strategy still needs market data and its trading conditions. A [trigger diagram](../../crates/moon-ui-gpui/src/strategies/triggers/scheme.rs) describes who can supply a key. An observed key, a detect and an actual entry are separate evidence. Follow the [market and alert](market.md#alerts) then look for a worker. After Stop check the surviving orders on that core.
* A Compact core may not offer the whole exchange catalogue. After changing the selected set, verify the newly requested symbol in the core's own data before treating a [shared quote](market.md#provider) as proof it can trade.

**Start in Profit Monitor** takes a different route. A row button gets the row's cores. The [fleet header](../../crates/moon-ui-gpui/src/analytics/profit_monitor/table.rs), when enabled, gets [active connections in active groups](../../crates/moon-ui-gpui/src/analytics/profit_monitor/context.rs) before the display preset is applied. An entire core absent from the table can receive this command. [Dispatch](../../crates/moon-core/src/session/run_dispatch.rs) skips offline cores and those already confirmed in the requested state. It sends no edits from the Strategies window. Check membership and actual active IDs separately.

## Copy or move

| Operation | Identity to follow | Useful distinction |
|---|---|---|
| [Copy fields](../../crates/moon-ui-gpui/src/strategies/section_clip.rs) | Source field, unsent draft and destination schema | Change SL without applying it. Compare a section copy with transferring a published strategy. |
| [Reorder or move inside a core](../../crates/moon-strategy-ops/src/ops/reorder.rs) | Existing ID, path and placement | Editing a folder can move a row without creating a second trading strategy. Folder order and checked state are independent. |
| [Copy across cores](../../crates/moon-strategy-ops/src/ops/create.rs) | Destination name, assigned ID, supported fields and units | Distinguish a checked selection preserved for future use from a command to start. Compare a local folder copy, pasted external text and a cut. Resolve references again on the destination. |
| [Retire the source of a cut](../../crates/moon-ui-gpui/src/strategies/tree/dnd.rs) | Destination evidence followed by a fresh [source plan](../../crates/moon-ui-gpui/src/strategies/tree/ops.rs) | An echo of a name cannot establish matching size, units or ownership of a newly created ID. Look for edits, active rows and a changed workspace on the source while the destination was replying. Both copies can legitimately remain. |

## Manual

A [Manual selection](orders.md#who-sets-the-exit) and the source of its stop can name **different strategies**. [`exit_source`](../../crates/moon-app/src/manual_trading/terms.rs) keeps the Manual ID for an empty hook. With a hook it searches by name among hook strategies. A missing named hook and an empty hook thus differ. A rename can preserve the selected Manual by ID and still break the second lookup.

Follow [`strategy_exit` and the local overlay](../../crates/moon-app/src/manual_trading/exits.rs) through schema defaults, the selected source and the lock on local stop edits. Compare two actions with identical visible percentages. One leaves protection to the strategy, the other may need a [per-order write](exits.md#stop-ownership). Switch hooks before reusing a local edit and check which source it describes.

## Writes

An edit has an owner, a set of recipients and a basis on **each** recipient. A compact settings edit, a full core configuration and a strategy field edit travel through different writers. One can affect the assumptions of another.

* The [compact sequence](../../crates/moon-core/src/feed/live/client_settings.rs) can combine consecutive settings changes before the next order. A permanent blacklist, a timed ban with additions and removals, and a symbol excluded inside one strategy differ in scope and lifetime. Retrying a timed ban needs the expected change to that symbol. Matching an unrelated part of the echo cannot settle it.
* Even starring one market can use a [shared configuration write](../../crates/moon-core/src/feed/live/shared_config.rs). An earlier compact SL change may still be waiting for its echo. Sending a full configuration based on the older snapshot can put that SL back. Check the [queue gate and the automation exception](runtime.md#feed), including a continuously busy command channel.
* For multi-core edits, test selecting A then B directly and selecting A, A+B, then B. Each adjacent selection in the second path overlaps. Recheck touched fields, surviving draft and the owner's [live connection](cores.md#identity). A button with an immediate effect may already have sent a command before the user cancels the rest of the dialog.

Consider lifting one coin from the anchor core's blacklist while editing A and B. [The immediate action](../../crates/moon-ui-gpui/src/core_expert/commit.rs) targets A. If the list was untouched, the edit must advance the baseline as well as the draft. Otherwise a later Apply of an unrelated setting would copy A's blacklist to B. If the trader **already staged a common list**, the lift changes that draft and the field must stay selected for Apply. Follow [the change set](../../crates/moon-core-settings/src/model/change_set.rs) into `send`: each recipient gets its own page with earlier pending changes and the selected fields overlaid. Check B's other exclusions after the echo.

## History

[`apply_full_set`](../../crates/moon-core/src/strat_db/write.rs) maintains the latest record and a history of significant changes. The head holds metadata. [The tuner](../../crates/moon-core/src/db/tuner/strategy_read.rs) reads field values from a version's `raw_json`. If the history policy ignores a size-only edit, the head's timestamp can advance while the recorded size stays unchanged. Restoring unchanged content after deletion can reopen the last version. These are observations by the recorder.

[`version_at`](../../crates/moon-core/src/strat_db/stats.rs) looks up the latest start at or before the supplied time for this core and strategy ID. In a gap after deletion it can identify the last preceding version. [`load_raw_json_at`](../../crates/moon-core/src/db/tuner/strategy_read.rs) wants an interval that actually covers that instant and can fall back to the **earliest** record. See [attribution within one second](reports.md#time). Look also at [local authorship hints](../../crates/moon-core/src/feed/live/commands/local_edits.rs). A short-lived core-wide marker can cover another client's change. To explain [a historical replay](research.md#evidence), follow the captured inputs, the version and the latest head separately. Restoring a strategy does not establish which values an existing worker retained.
