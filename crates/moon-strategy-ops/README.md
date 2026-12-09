# Moon Strategy Ops

Shared planners for MoonBot strategy sets. The library takes confirmed rows, schema data, and
operation intents. Callers own connection state and command submission.

- `stamp` picks the strategy format revision for create and restore.
- `placement` plans insertion and tracks queued placement, order, and folder changes.
- `order` applies a desired sequence and groups strategies after moves.
- `path` and `folders` implement strategy path parsing, folder edits, and wire validation.
- `fields` maps schema kinds, validates field text, and builds typed MoonProto fields.
- `names` allocates unique names and updates textual fields.
- `plan` plans copy, paste, rename, move, and reorder operations over caller-supplied rows.

For a separate consumer, pin the same MoonTerminal revision used by your integration.

```toml
[dependencies]
moon-strategy-ops = { git = "https://github.com/Moonbot-Tech/MoonTerminal", rev = "<commit>" }
```
