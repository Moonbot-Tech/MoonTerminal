# Moon Strategy Ops

Shared planners and MoonProto submissions for MoonBot strategy sets. Use the planners with
caller-supplied rows, or use a `StrategyWire` to submit changes. The caller owns its connection
and keeps one `PlacementGuard` per destination connection. MoonTerminal supplies session,
authorization, and UI policy in its application crates.

Pin a MoonTerminal revision when consuming the crate from Git.

```toml
[dependencies]
moon-strategy-ops = { package = "moon-strategy-ops", git = "https://github.com/Moonbot-Tech/MoonTerminal", rev = "<commit>" }
```

Enable `test-support` to record wire calls and publish fixture echoes with `RecordingCore`.
The crate documentation includes a copy between two recording cores.

## Submission rules

- Checked state travels as its own delta. Snapshot carry confirms IDs, kinds, strategy paths, and acknowledged checks. On a destination with a versioned folder tree, every requested folder must be present, ignoring case. Confirmation accepts the destination's row order, normalized fields, and extra folders.
- Creation uses the destination set's strategy revision stamp. An empty set uses the MoonBot strategy format, including on the first write covered by #1286.
- A new strategy gets a random nonzero `u64` ID over the full range, never one already live, pending, handed out earlier in the batch, or reserved on the guard (`PlacementGuard::reserve_strategy_ids`), so a deleted strategy's ID is not reused. Restore keeps the original ID.
- A placement anchor applies only on the core where it was captured. A copy with a foreign anchor appends on the destination.
- Create and restore preserve caller-supplied names. Cross-core copy plans unique names from the destination's confirmed and pending rows. Create and copy refuse each path longer than 255 UTF-8 bytes before sending it.
- Share the destination guard across copy, create, and restore. It carries an unpublished row in later full-list submissions until confirmation, removal from the runtime's open edits, or 45 seconds after submission. A new list alone can retire the queued order while those rows stay reserved. Use a fresh guard for a replacement connection.

## Public API

| Module | Public items | Purpose |
|---|---|---|
| `copy` | `copy_between`, `CopyOutcome`, `CopyRowOutcome`, `CopyResult` | Copy confirmed rows and report each result. |
| `fields` | `field_text_is_valid`, `fv_from_str`, `KnownStrategyField`, `known_fields`, `fields_from_text`, `FieldOmission`, `OmittedField`, `storable_edits`, `zero_for_type`, `strat_display_name`, `strat_id_name`, `strategy_kind_is_hidden`, `hidden_kind_name`, `strat_kind_name`, `UNNAMED_KIND`, `signaltype_to_kind_ordinal` | Convert and validate fields and strategy kinds. |
| `folders` | `without`, `sendable`, `with_added`, `rebase` | Plan and validate confirmed folder-tree changes. |
| `names` | `STRATEGY_NAME_FIELD`, `set_field`, `unique_name` | Build and deduplicate strategy names. |
| `ops` | `rebuild_sync`, `SyncOutcome` | Overlay pending state and submit a full list. |
| `ops::checked` | `strategies_action`, `CheckedOutcome`, `CheckedFailure` | Submit checked deltas and engine actions; return refusals and the Start/Stop request UID its receipt carries. |
| `ops::create` | `create_batch`, `restore`, `allocate_strategy_id`, `RestoreStrategy`, `CreateItem`, `CreateOutcome`, `CreateRefusal`, `RestoreOutcome` | Create or restore rows, allocate new strategy IDs, and report field omissions. |
| `ops::delete` | `delete_stopped`, `delete_if_unchanged`, `delete_folder`, `delete_empty_folder`, `strategy_is_active`, `require_deletable`, `ActivitySource`, `DeleteRefused`, `NotDeletable` | Guard and queue deletes. |
| `ops::edit` | `edit_fields`, `StrategyFieldEdits`, `EditOutcome`, `EditRefusal` | Apply field edits and report refusals. |
| `ops::folders` | `folder_edit`, `add_folder`, `remove_folder`, `move_strategies`, `FolderOutcome`, `MoveOutcome` | Submit folder changes and strategy moves. |
| `ops::reorder` | `reorder` | Submit a new strategy sequence. |
| `order` | `resequence`, `regroup_moved` | Reorder rows and group moved rows. |
| `overlay` | `overlay_pending_edits` | Read the effective set with pending MoonProto edits. |
| `path` | `path_segments`, `split_path`, `join_path`, `path_prefixes`, `starts_with`, `path_starts_with` | Decode, encode and compare folder paths through MoonProto's quoting, where a quoted name may hold `/`. |
| `placement` | `PlacementGuard`, `anchor_on_core`, `plan_insert_positions`, `strategy_placements_unchanged`, `snapshot_strategy_placements` | Track queued state and plan insertion. |
| `plan` | `PlacedRow`, `CopyRow`, `NewStrategySpec`, `CopyItem`, `MoveStep`, `copy_rows`, `copy_folder`, `paste_plan`, `rows_under`, `rename_folder`, `move_folder`, `move_to`, `reorder_step`, `reorder_folder_step`, `copy_item_is_hidden` | Plan copy, paste, move, rename, and reorder over caller-supplied rows. |
| `recording` | `RecordingCore`, `WireCall`, `START_REQUEST_UID`, `STOP_REQUEST_UID` | Record and optionally echo operations with `test-support`. |
| `recording::golden` | `core`, `row`, `fields`, `spec`, `golden` | Share fixtures and check recorded wire calls with `test-support`. |
| `snapshot` | `ClientConfig`, `StrategySet`, `Carried`, `connect`, `read_set`, `write_set`, `write_on` | Read and carry a strategy set through MoonProto or carry it over an open wire. |
| `stamp` | `revision_stamp` | Derive the outgoing format revision. |
| `text` | `EOL`, `one_line`, `push_strategy` | Write a strategy as MoonBot's `##Begin_Strategy` text block. |
| `view` | `StrategyView`, `StrategyState`, `OpenEdit` | Borrow confirmed rows, acknowledged checks, and queued edits. |
| `wire` | `StrategyWire` | Read the destination and submit commands. MoonProto's client implements the trait. |
