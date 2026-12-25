# MoonStation local agent access

On Linux, `moon-station agent` calls Station's operations through a Unix socket. It works while the Station process is running, including when its MCP service is disabled. `moon-station mcp-stdio` serves an AI client such as Claude Code through the same socket as a standard MCP server ([below](#mcp-clients-over-stdio)). Clients use the same local Station executable. A remote consumer can run that executable on the Station host over an existing SSH session with the authorized Unix identity.

## Enable a binding

Add this section to the Station configuration as its operator. Use the consumer's numeric Unix UID and one access entry per configured core it can use.

```toml
[local_agent]
peer_uid = 1234

[[local_agent.access]]
core = 79
scopes = ["read", "strategies"]

[[local_agent.access]]
core = 81
scopes = ["read"]
```

Every access entry uses the stable `uid` of a configured `[[core]]` and includes `read`. Scope is granted independently on each core. A legacy `[local_agent]` with `peer_uid`, scalar `core` and `scopes` still maps to one grant. Choose one configuration form.

With this section absent, Station starts without an agent socket. A valid section selects the existing Account feed profile on startup, which supplies the order and strategy reads for the process. The Unix consumer sees only cores in its access list.

Station creates `agent.sock` in its systemd runtime directory, or under the supplied `--data` directory when run by hand. The default CLI path is `/run/moon-station/agent.sock`. Use a service-owned runtime directory and a dedicated consumer UID that lacks Station control-group membership, configuration write access and access to private data or credentials. Allow that UID to traverse the runtime directory if the host requires it. The agent socket checks Linux peer credentials for every connection, even if other users can reach the socket inode. The privileged `api.sock` and `moon-station ctl` remain an operator interface.

Removing a bound core or changing an accepted `[local_agent]` binding and reloading revokes that running binding. Restart Station to enable a changed binding. This can prevent future admissions and does not undo a command already dispatched.

## Read and discover

```sh
moon-station agent --help
moon-station agent discover
moon-station agent describe core_state
moon-station agent call station_overview '{}'
moon-station agent call core_state '{"core":"79","section":"status"}'
moon-station agent call core_state '{"core":"79","section":"orders","offset":0}'
moon-station agent call strategy_list '{"core":"79","offset":0}'
moon-station agent call reports_query '{"filter":{"from_ms":1700000000000,"to_ms":1700003600000},"limit":10}'
```

`call NAME -` reads the JSON arguments from stdin, with the same result. Use it from Windows PowerShell 5.1, which strips the double quotes of a JSON argument given to a program, and for long arguments over SSH. A UTF-8 byte order mark and a Windows line end are accepted. PowerShell 5.1 pipes non-ASCII text as question marks until its output encoding is set:

```powershell
$OutputEncoding = [Text.UTF8Encoding]::new()
'{"core":"79","section":"status"}' | ssh user@server moon-station agent call core_state -
```

Pass `--socket PATH` before the command to select another instance. Discover returns the per-core `access` list and callable operations. A one-core binding also retains the top-level `core` and `scopes` fields. Describe returns the JSON schema of the named operation. Use the core ID as a string and use the read's own pagination fields where present. Report windows use UTC milliseconds. An omitted or empty report core list selects all readable bound cores. An explicit foreign core is refused, including within a report filter. Follow the returned `next_page.arguments` exactly, including any resolved core and archive venue. Use `settings_read` for safe-share settings.

CLI discovery and MCP list the same tools and argument schemas for equivalent grants. Availability of live snapshots, saved sections and history depends on the core and its build. A local-only Station can use a saved public documentation snapshot. Site tools return the same public links and data through both transports. MCP clients with Apps support can additionally render the clip inline.

Start `strategy_schema` with `view=offered`. When the core confirms that some defined kinds are unavailable, follow `unavailable_read` for those definitions, their availability and what each depends on. Use `view=kind` with a kind ID or exact `strategy_kind_name` for one type. The core does not report which condition failed, so `reason` is something to check, not a diagnosis. The saved checkbox of an individual strategy has its own status in `strategy_read`.

A read grant can use `logs_start` on one or more readable cores for 5–120 seconds. Use the returned `capture_id` with `logs_get` and `logs_stop` in separate CLI invocations under the same Unix UID. A different authorization cannot read or stop the capture. Station stops it after the requested interval and retains the result temporarily. Filter with `contains`. While `has_more` is true, use `next_offset` as the next `offset` with the same filter and view. When `has_more` is false, this is the last page currently available. A capture still marked `collecting` can add lines later. Use `events_read` to poll scoped core state and your own operation outcomes by `next_cursor`.

The client prints one JSON record. Success carries `ok` and exit code 0. Failure carries `error.code` and `error.message` and gives exit code 1. Both CLI and MCP allow up to 64 KiB of compact UTF-8 JSON for tool arguments. Station rejects larger tool input before dispatch. The separate raw request envelope is capped at 128 KiB for Unix frames and MCP request bodies. Use compact JSON for large requests. CLI discovery reports `arguments_bytes` and `request_bytes`. A CLI reply can carry up to 512 KiB of result JSON plus the `ok` wrapper, before the framing header. A read exceeding the response budget returns `response_too_large`. Page or select fewer fields where supported. Connection and freshness fields come from the existing Station read model. An unavailable or stale snapshot cannot establish the current state.

## Actions and delivery

A binding with read scope only on every core refuses action preview and apply. `operation_get` reads only results belonging to the caller on currently readable cores. Additional capabilities use the existing Station scope names `strategies`, `trading` and `settings`. Each adds the corresponding family of actions on the assigned core. Keep `read` in the binding and grant only the needed scopes. Check discovery and the `action_preview` schema. The Station checks the scope required by the actual action at preview, apply and feed admission. A native preview or operation ID is bound to the authenticated peer and cannot be used through another authorization.

Begin with `action_preview` on specific current state and review the returned change. Pass its exact `preview_id` to `action_apply` after approval. Use that same ID as `operation_id` in `operation_get` and inspect actual core state. A preview is time-limited and may be refused if the core reconnects or its observed state changes. Once a preview has been admitted, submitting the same ID while the handle remains does not dispatch a second command. A queued or submitted status establishes an intermediate state. Strategy batches report per-strategy results and an operation can have partial results. A large receipt can set `details_omitted`; the response keeps the recorded status and original operation ID, and retains per-strategy outcomes when they fit. Use `strategy_read` for current values.

For an order placement, a readable `operation_get` receipt also carries a `deal`, unless `details_omitted` dropped it. The wire protocol does not echo the client order ID, so Station matches the created order itself: the one new order on the requested market and side after dispatch, and on the requested strategy when one was named. `bought_quantity` is how much the entry bought and `ordered_quantity` its whole size, in the market's native order quantity. `deal.status` is one of:

- `awaiting_order`: the order has not appeared yet, or cannot be told from an earlier one so far.
- `open`: the live order or its report row is open.
- `closed`: the report trade is in `trade`, or `trade` is `null` with a `trade_read` note when the report leaves the row out. `new_rec_id` and `report_uid` name the row as `reports_query` does.
- `cancelled`: the core ended the entry without a trade. `bought_quantity` is the core's own final figure, usually 0; an amount too small to sell can remain.
- `refused`: the entry was never placed.
- `finished`: the exit ended and its closed row has not arrived yet, or the core gave up the exit and coins may still be held (`note`).
- `pending`: the order ended or has just left the core's list, and its final state is still arriving. Ask again in a few seconds; until then it is not a cancel.
- `unknown`: with a `reason` and, once the order was matched, what was `last_seen` and an `instruction`. The order had no unique match, the core ended it without confirming the fill, or Station missed the end while it was stopped or disconnected. It is not a cancel: placing the entry again could buy twice.

A report row proves a fill and stands over a recorded cancel. Station follows the order until the core ends it and keeps the match and the end on the operation's audit entry, so the answer survives a core or Station restart while that entry is retained; an order still resting after a restart is followed again. A binding with read scope only writes no audit, so an end it sees is known until Station stops (`final_state_not_recorded`). Read the trade through `operation_get` with the same `operation_id` rather than searching orders yourself.

In an order placement preview, `sizing.catalogue_constraints.notional_currency` gives the denomination of a reported positive minimum when known. Binance USDⓈ-M uses the market's native quote currency. A null denomination leaves the unit unknown, including for venues whose filter denomination Station cannot establish. The catalogue minimum and the native execution floor are separate fields.

If apply returns an `unknown` error, use the included `operation_id` to observe the original request. A lost response, an inconclusive receipt, or expired in-memory handles after a restart can leave the outcome unknown. Observe the actual core before deciding whether any new action is appropriate. The native audit is private to the Station data directory. After restart, `operation_get` can recover the recent audit outcome for the same Unix UID while all cores in the receipt remain readable. A missing, foreign, or interrupted receipt gives `unknown`. A saved outcome establishes only its stated observation, with no exchange-level atomicity or rollback guarantee.

CLI calls use the same tool timing as MCP. Some reads complete after a separate owner handoff, including saved charts and paged edit history. Socket frame I/O is bounded once Station starts sending the reply.

## MCP clients over stdio

An AI client that starts its MCP servers as programs uses `moon-station mcp-stdio`. It runs as the configured `peer_uid`, with that user's cores and scopes, and needs no HTTPS address, OAuth or `[mcp]` section.

```sh
claude mcp add --scope user --transport stdio MoonStation -- moon-station mcp-stdio
```

Pass `--socket PATH` after `mcp-stdio` to select another instance. `moon-station capabilities` prints `mcp_stdio=yes` when the binary has the command.

The command holds no tool, schema or rule of its own. It carries each JSON-RPC line of stdin to the Station on a separate connection and writes the Station's answer to stdout unchanged, up to eight at a time. The Station answers it through the service that answers HTTPS clients and the OpenAI tunnel, so tools, schemas, instructions, annotations, the clip resource and errors are the same objects. Stdout carries only the protocol. Stderr names the protocol method that failed and the cause, without arguments. A line is one message in UTF-8; batches are refused.

The client's connection survives the Station. Claude Code does not start a stdio server again by itself after its `initialize` failed or it exited, so while the Station is away the command:

- answers `initialize` and `ping` itself, with the same server identity, and announces `listChanged`, which the Station's own `initialize` does not;
- answers every other request with a JSON-RPC error that names the cause and says that nothing was sent;
- looks for the Station every two seconds and, once it answers, sends `notifications/tools/list_changed` and `notifications/resources/list_changed`, upon which the client reads the tools.

A client therefore shows the server as connected while the Station is down, and shows the cause with its tools. `claude mcp get MoonStation` prints both. The next request after a Station restart works without any step by the user.

A request is sent once. When the connection breaks after a request was sent, its answer says that it may have run. For `action_apply` that answer is the same `UNKNOWN` outcome with the `operation_id` that the Station itself gives. Observe it with `operation_get` and do not repeat the action. Closing stdin ends only this command, after the answers already due and at most 30 seconds later. The Station finishes what it already took.

The answer "The running MoonStation is older than mcp-stdio" means that the service still runs a version without this operation. Update the Station and restart it.

## Direct socket clients

The local protocol version is 1. Connect to `agent.sock` and read the authentication response before sending one request. A frame starts with a big-endian unsigned 32-bit length followed by that many UTF-8 JSON bytes. Successful authentication returns `{"ok":{"protocol":1}}`. Supported request shapes are `{"op":"discover"}`, `{"op":"describe","name":"core_state"}` and `{"op":"call","name":"station_overview","arguments":{}}`. The reply uses the same fields as the CLI. One further shape carries a JSON-RPC message of an MCP client, `{"op":"mcp","message":{"jsonrpc":"2.0","id":1,"method":"tools/list"},"client":"claude-code"}`. Its `ok` is the JSON-RPC answer, or `null` for a notification, and can be up to 2 MiB, since an MCP result carries its content as text and as structure. The optional `client` is the name the program gives itself. It is shown to the owner and grants nothing. A Station without this shape answers `invalid_request`. After a successful handshake, transport loss during apply leaves the original ID available from the request for observation.
