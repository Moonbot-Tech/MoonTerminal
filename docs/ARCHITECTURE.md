# MoonTerminal Architecture

Last updated: 2026-12-27.

This document describes the terminal's current public architecture and deliberately omits old
experimental migration plans.

Use the [decision map](DECISIONS.md#start-from-a-change) to trace a change across components. Why does a [full report queue](decisions/runtime.md#can-a-history-change-leave-a-live-entry-on-the-exchange) stop recording across cores? Waiting for space could delay Cancel on the same connection.

## Crates

- `moon-core` — UI-agnostic core: connections, config, sessions, market state, reports.
- `moon-core-settings` — MoonProto settings projections, masked edits, and a per-core write sequencer.
- `moon-report-model` — report row decoding, valuation, filtering and aggregation over supplied facts.
  `moon-core` owns SQLite reads and supplies offsets and rate sources.
- `moon-tape-model` — trade replay, verification, and strategy fitting from caller-supplied market data.
- `moon-backtest` — Moonbot's closed `MoonBacktest` library: its signed download, one loaded build
  per process, typed requests and replies, a strategy over whole stretches of stored tape
  (`tuner::tapes`; `moon-core` lists them, `db::tuner::ticks::tapes`), and the check of the
  library against real trades (`tuner::Backtest::trust`). The terminal alone loads the
  library. The station's static musl binary cannot, so there a connected core calculates
  (`remote`; "Backtests for AI clients" below).
- `moon-market-record` — shared trade tape, quote and candle stores, public venue routes, a
  headless recorder using caller-supplied paths and market types, and stretches of tape as files
  (`share`, below).
- `moon-strategy-ops` — strategy-set planning, MoonProto submissions, snapshot transfer, and cross-core copies.
- `moon-app` — GUI-free app rules: the Detects feed's admission rule (`moon_app::detects`) and
  manual trading (`moon_app::manual_trading` — order sizing and terms, exits, per-order stops,
  Panic Sell, the per-core manual-strategy selection). The terminal calls them, its `Backend`
  through one-line delegates in `backend/manual_trading.rs`; `moon-tg` links the crate too, so the
  Mini App's Detects feed (`POST /api/detects`) admits detects with the very rule the desktop
  panel does, on the terminal and on the station alike, and the Mini App's chart trades by the same
  manual-trading rules. It never depends on GPUI or MoonUI;
  `tests/boundary.rs` fails if it does.
- `moon-chart` — chart math: time/price view, opening window independent of display refresh rate, pan/zoom, axes.
- `moon-tg` — the Telegram bot and Mini App over `moon-core`'s transport: chat reports, labels,
  Mini App routes, pairing. The terminal and the station each host it through `TgHost`.
- `moon-ai` — AI access to the cores (`moon_ai::mcp`): the tool catalogue and its dispatch, the
  owner queue, the authorization store with its HTTPS/OAuth listener, the OpenAI tunnel client, and
  the local channel (`mcp/local/`) with its `agent` and `mcp-stdio` clients. It names no host: a
  host starts it, ticks it from the thread that owns the sessions, and lends the local user's rights
  as `LocalAccess` (the station's are the `[local_agent]` binding of `local_agent.rs`).
- `moon-ui-gpui` — the `moonterminal` binary: GPUI shell, panels, debug-tools, chart integration.
- `moon-ui-contract` — runs `theme_contract` and `wgsl_validation` from `moon-ui-gpui/tests/`
  without building the terminal executable.
- `moon-station` — the headless `moon-station` binary for a Linux server: report replica, order
  traces, the trade tape and the market-list prices around every trade, without a window; it hosts
  `moon-tg` and `moon-ai` too.
- `moon-remote` — prepares a Linux server for `moon-station` over SSH, and installs a Moonbot core
  on one: moved from another machine (`core_move`), or fresh and set up through the core's own
  command line (`core_new`). A library the terminal calls — its connect wizard
  (`moon-ui-gpui/src/connect_wizard/`) drives a fresh install — plus a `moon-remote`
  command-line binary. A core's server commands (`core_cmds`) reach any core whose command line
  (`mb`) is there, whoever installed it: MoonBot's own installer puts the same package and service
  on the server. The install marker (`.moonterminal-move`) only tells what the terminal made —
  which folder `remove` may delete and which firewall rules it may take back — and is never
  written onto a core someone else installed. Either install can turn the server's password logins off (`key_only`):
  changed through the open login, checked from outside, rolled back on doubt. Behind a password
  login the terminal's app key is authorized and proven first and recorded in `hosts.toml` as
  that server's `key_login` (never its station `admin`), and the wizard logs in with it from then
  on.
- `build-support` — not a crate: `git_meta.rs`, included through `#[path]` by the build scripts of
  `moon-ui-gpui` and `moon-station`, so both binaries embed the same Git revision and release base.
- `Moonbot-Tech/MoonUI` — external git dependency: standalone GPUI runtime + Moon UI components.

Legacy UI/runtime packages are not active dependencies. New shared UI/runtime changes
must go through MoonUI.

## Rendering

The chart is drawn via a GPU own-pass on top of MoonUI/GPUI:

- Windows: DX11/HLSL.
- macOS: Metal/MSL.
- Linux: native GPUI wgpu backend/WGSL.

This is not the old `egui + wgpu offscreen + readback` and not a shared-texture bridge between
different renderers. CPU readback is not used for the live chart.

The raw canvas API borrows the runtime's GPU objects. On Linux, producer and consumer must
resolve to the **same Cargo `wgpu` package**, including source and version: these pointers
refer to Rust types, not a stable C ABI. `lockfile_contract` checks both direct dependency
edges, including local MoonUI override builds. The terminal uses MoonUI's registry source;
switching either side to a fork requires switching both sides together.

Key contract: the chart itself decides whether a frame is needed (`gpu_canvas.frame()`), and can
prepare data for that same frame without a top-down `cx.notify()` of the whole window. Shell/Orders must not
repaint at live-scroll, mousemove, or present frequency.

## Data Path

Every Main coin-chart request carries its exact `(core, canonical market)` atomically. The chart
composes that core's current/open/retained order lines with durable closed trades read from
`reports.sqlite`; the durable query re-enforces the exact core and exact market aliases and never
consults a global active core. Entry and exit markers share the existing userdata layer with order
lines, figures, news, and warnings. Loading, ready, empty, not-ready, and failed history remain
visible without blocking live market data, and the first successful load focuses the selected or
newest closed-trade interval once.

Live/Pause preserves the chosen time zoom. History upload bounds include prefetch, but Y fitting
uses a separate visible interval for live data, fixtures and frozen replay. Candles intersecting
the visible boundary contribute at their displayed timeframe, including on cached repeat reads.

Closed-trade arrows sit at the report timestamps. `ReportStamp` plus
`ReportAxis::stamp_pair_to_utc_ms` feed `chartdx::trade_history_sync::trade_mark_with` with milliseconds
when the core supplied them and whole seconds otherwise; nothing moves a mark afterwards.

The current live-path left the old constant polling and top-down chart-data push:

- MoonProto events arrive through an event sink with a waker.
- The Backend loop waits for real events/commands via the waker; it is not woken by a timer.
- The visible chart pulls market data through `MarketDataSource` inside `gpu_canvas.frame()`.
- `MarketDataSource` reads `snapshot_versioned()` and advances the consumer cursor only for the
  actually visible chart path.
- `SharedMarketStore` remains a core-owned compatible read-model for other consumers; it is
  not a GPUI entity and not a reason for a top-down render.

Push events remain for UI widgets and rare notifications. The chart data path is pull on the frame tick.
Order events are a separate important contract: MoonProto `OrderEvent::Created/Updated/Removed`
carries an Arc-backed order row at the moment of the event. The terminal builds order-lines from the current
snapshot plus captured event rows, so a short terminal status (`Cancel`, `Fail`, `Done`) is not
lost even if the latest snapshot has already dropped the uid from the live-list.

Order batches are back-pressured by their consumer. A feed thread builds a table or a line copy
only after the session drain has taken that core's previous one (`feed/order_gate.rs`); until then
it keeps the debt and the captured event rows, and the take wakes it. A stalled UI or station
loop therefore holds one order batch per live core rather than every table published during the
stall, which is what once exhausted a station's memory. Captured rows past a threshold collapse to
each order's latest row (`feed/live/pending_turns.rs`). A long stall drops intermediate reprices
and whatever only a snapshot nobody published showed; a terminal status that arrived as an order
event survives it. Every other feed message still queues without a limit.

Order geometry resolves `UseCustomColors`, `BuyOrderColor`, `SellOrderColor` and `OrderLineKind`
from the order's own core's confirmed strategy snapshot and kind-specific schema defaults. Retained orders keep strategy ID/name;
a nonzero ID is authoritative, while an ID-less named row may match a unique name. Missing,
disabled or invalid fields fall back to the current theme's order style. Strategy ARGB alpha
multiplies lifecycle opacity; entry/exit colors apply on both long and short orders, and the pen
pattern applies to all order segments, including protective lines and liquidation. Widths,
markers, zone colors and semantic label colors retain their existing settings. Both the chart
wake signature and the pane geometry cache track strategy and schema revisions, so late data and edits
apply without waiting for an order price change.

## Manual trading: the group owns the visible parameters

The logic lives in `moon_app::manual_trading`, GUI-free: it runs on a `ManualView` / `ManualEdit`
that borrows its `ManualTrading` state with the session and the config, and it returns refusals as
values the host words itself. The terminal resolves the window group's active trading core and the
strategy-edit toast in its `Backend` delegates.

A manual order has two settings sources with deliberately different ownership:

- the window group (`GroupConfig.trade`) stores everything the trader sees in the toolbar: the six
  B1-B6 sizes in USD equivalent, the selected size, the main TP and its mode, S1-S6 and the selected slot,
  SL with its enable flag and Stop Market;
- the core stores invisible and account-dependent parameters: leverage and other execution
  settings;
- the manual-strategy choice is TERMINAL state, per core
  (`ServerConfig::manual_strategy`). The order carries the strategy as an explicit `StratID`, so the
  mode itself does not need to be switched on the core, and two terminals on one core can work with different strategies.
  A PAIR is stored: the pinned `id` is the working identifier; the name is an anchor in case the strategy
  is recreated (it keeps the name and loses the number). The name must not be re-resolved before every order:
  The core swaps manual hook-strategies on the fly. The core's live selector (`use_manual_strategy`) takes
  part in neither display nor the order — it moves on its own; a core that has no local
  state yet is seeded once from its snapshot (`tick_manual_strat_seed`).
  Constraint: `id` is unique within one core, so changing the core's key clears
  the pin and leaves only the name;
- a manual order's stop is by default NOT touched by the terminal (`ManualStratState::mb_logic`, the
  "Moonbot Classic's own logic" checkbox in the MS popup). This is how Moonbot Classic behaves: the stop is taken from the strategy, and if that
  points to `UseHookStrategy` — from the hook-strategy, from which the core takes both the stop and the sell price. While
  the checkbox is on, the toolbar SL shows that source's values and is locked, and after the order
  nothing extra is sent; if the source cannot be read (schema never arrived, the named hook is not in
  the snapshot) — the field shows a dash, not a saved number the order will not carry. Clearing the checkbox restores the follow-up send: the visible stop goes out as a second packet
  (`queue_visible_stop`) and overrides what the core applied.

This contract is the same for Main, AddToChart tabs, and detached chart windows. On a click on any
chart the terminal resolves the group from the target core, takes the group values, converts
the USD size into the base currency through the current base/USD rate, and if there is no valid rate
refuses to place the order. Switching the active core does not change the toolbar.

The core applies TP/SL to a new order from the full `ClientSettings`, so the terminal
syncs the group's exit set to every core in the group. All full
`ClientSettings` changes — including the blacklist — go through one per-core sequencer. A manual order is a barrier: first the core must echo the required
group generation, then the order command goes out; the next generation cannot overtake it.
`use_market_stop` is additionally passed straight into `NewOrderParams`.

Schema v16 deliberately does not migrate old per-core sizes: those values were in the base coin
(for example, `0.01 BTC`) and cannot safely become dollars. Each group starts with the explicit
USD presets `50, 100, 250, 500, 1000, 2500`, F3; the toolbar labels them `Size, USDT eq.`.
Schema v17 immediately creates a neutral local exit generation for each group: TP `0%` in
Scalp mode, S1-S6 `0%`, SL `0%` disabled, stop-market disabled. Core settings never
seed these fields. The one exception is a brand-new profile: its first core's group starts with
the newcomer exit — SL `−2%` enabled, S1-S6 `1, 3, 5, 10, 20, 30%` with S1 engaged (so the first order takes a visible 1% take), the rest neutral
(`GroupExitSettings::newcomer`). The first-run load sets `newcomer_exit_pending` in
`settings.toml`; the first save that has a core writes that exit into the core's untouched group
row and clears the flag. An established profile, a group added later and a repaired exit all get
the neutral generation. An open Settings preview receives every toolbar edit at the same time as the live
config, so a later Save does not roll the visible values back.

## Core order

The set of cores is shown to the user in a dozen places — the header selector, the Orders,
Assets, Core status, Report, and Analytics filters, the Screener and Log source, the
Strategies tree, and the tree and lists in Settings. The order in all of these places is ONE and is set by
the user: `CoreSortMode` (`moon-core/src/config/servers.rs`) — By name — alphabetical (**the default
mode**), By insertion — oldest first, or By insertion — newest first; stored in
`settings.toml`.

Rules that are easy to break unnoticed:

- **Every core list is built through `core_order`** (`moon-core/src/session/core_order.rs`, shared with the Telegram code):
  `CoreOrder::{from_sessions, from_db}` return `OrderedCores`, whose field is private — assembling
  such a list around the module is impossible. If the list rows are richer than the pair `(id, name)` —
  `CoreOrder::sort_by`. The rank function is private on purpose: with it public, the order could be forgotten
  and nothing would fail.
- **The order is NOT cached** — ranking happens at render. A cached order goes stale in
  an open window when the mode changes, and there is nothing to invalidate if it is stored nowhere. Panels
  that cache ROWS (`assets`, `core_status`) mix `CoreId` into the cache signature.
- **`SessionManager::sessions()` is always CONFIG order**, not connection order: insertion
  follows rank (`session/lifecycle.rs`), so a core that is turned off and back on
  returns to its place. The sort mode does not reach here — the UI applies it.
- **`uid` is issued from a durable counter** `SettingsFile::next_uid`, not as "max + 1":
  otherwise a deleted server's uid would go to a new one together with its history.
- **The counter is raised to a "floor" on every start** — the maximum uid that any
  durable store has ever seen: `reports.sqlite` (three tables keyed by `core_uid`), `strategies.sqlite`
  (three), `order_traces.sqlite`, `exit_fills.sqlite`, plus `layout.toml`, `charts.json` and `figures.json`. The counter appeared
  only in schema v15, and before that it was seeded from SURVIVING servers, while the deleted core's rows
  are never cleaned. The floor is computed by `startup::observed_uid_floor` and passed into `AppConfig::load`
  as a number — no "config → DB" dependency arises. What is easy to break:
  - **The floor must be applied INSIDE the load, not after it.** `AppConfig::load` itself assigns uids
    to records with `uid == 0` and immediately saves them, so raising after return is late
    for exactly the collision it prevents. For the same reason the floor is applied on
    ALL five load branches, not only `servers.enc`: legacy migrations and "config not
    found" are exactly the cases where there is no counter and the stores are full.
  - **Forgetting the floor on a new branch cannot compile.** The counter is the type `config::UidCounter`
    with a private field and a single constructor `UidCounter::new(persisted, uid_floor)`;
    `AppConfig` deliberately does NOT derive `Default`; its place is taken by `AppConfig::blank(uid_floor)`.
    Both are closed inside `config`, so a config without a floor cannot be built from outside at all. The guarantee is exactly
    that the floor is NAMED, not that it is complete: an unreadable store yields `None` and
    is indistinguishable from an absent one. The neighbouring `uid_counter/tests.rs` holds the bans that
    the type system cannot express (no `Default`, serde, `From<u64>`, `Deref`, `Copy`),
    by reading the crate source.
  - **Stores must be read AFTER path migrations.** `layout.toml` and `charts.json` move into
    `cfg/` via `migrate_flat_to_cfg`, so `startup` runs the migrations before the reads.
  - **The report probe opens the database read-only** (`db::open_readonly`, not `open_reader`,
    which opens for write): it runs before `spawn_writer` and would be the only
    connection, and closing a writing connection triggers a WAL checkpoint — on the main thread,
    before the first window.
  - Deleting a core does NOT clean its history: the number retires, not the data. An unreadable store
    contributes nothing — the floor only grows, so this is best-effort, not a guarantee.
- **A damaged report replica is recovered only after the uid-floor and before the writer.**
  `db::report_recovery::prepare` first takes an inter-process lease, then runs a cheap
  `quick_check` before the first window. Page damage it confirms is recovered synchronously;
  a clean or inconclusive cheap result opens read access and starts the full
  `integrity_check` in the background. Writes and maintenance wait for a conclusive full pass;
  a check that could not run does not authorize them. The writer also waits before opening the
  database, so index-only damage that `quick_check` cannot see still receives no writes.
  File size may skip only the synchronous cheap gate. The background scan has **no time limit**:
  it holds a WAL read snapshot, but nothing writes the replica until its verdict, so a deadline
  protected no one — and a replica of several gigabytes never finished inside the old two-minute
  one, which left every session of such a user recording nothing (#1190). A check that could not
  run at all (`CheckFailed`: the file held by antivirus or sync software, an I/O error) is
  repeated after 10 s and after 60 s before its failure stands. While the check runs past two
  minutes `report_recovery::status()` answers `CheckRunning` — a notice derived from the running
  check, not latched like the others — and it goes away with the verdict. A check that still
  could not run preserves access to existing history through SQLite read-only connections and
  publishes the stopped-recording notice (`CheckIncomplete`). The writer does not exit then: it
  parks uninitialized, closes the WAL anchor and waits for the user's fresh replica (see the
  fresh-replica bullet below); recording stays off until then. New reader connections become
  writable only after the full gate opens, preserving the Report preference-write API.
  **A thread that serves anything else must not wait on that gate.** A core's feed thread does
  not: it asks the writer for its start state without blocking (`ReportSink::try_start`), runs
  its core, and declares report catch-up from its loop when the writer's wake arrives
  (`feed/live/report_sync.rs::writer_pending`). Until then the core sends no report rows —
  asking for the schema is what turns live delivery on — and the catch-up carries what was
  missed. No core's clock offset is adopted until then either, report feed on or off, so Core
  Status never shows a correction whose segment the writer has not stored. That holds for a
  writer parked after a check that could not run as well: its cores declare nothing and adopt no
  offset until a fresh replica opens, and on the station, which has no surface to start one, for
  the rest of the session. Before #1190 the feed waited there, so every core stood
  still for as long as the check ran. Daily compaction defers the replica while the gate is
  pending and compacts the strategies and trades databases; its retry returns for the replica.
  Report preference writes that find the gate pending are parked behind one shared waiting
  thread rather than on the background executor, whose pool is fixed-size on Linux. Analytics
  polls the verdict every 500 ms, and every 5 s once the still-running notice is up; it polls
  every 2 s while a fresh-replica set-aside runs, and briefly after a check that could not run,
  until the writer has decided whether to offer one.
  The report revision channel publishes a recovery notice when it appears, changes or goes
  away, even when no writer commits; Report repaints the notice without requerying unchanged
  rows. A
  read-only WAL anchor held by the permit keeps early read-write preference readers from
  triggering a last-connection checkpoint before the writer opens; a writer that parks closes it,
  since its open handle would keep the main file from being moved.
  Confirmed damage is never "repaired" in place.
  A published manifest in `data/damaged-reports/` lists `reports.sqlite`, its WAL and its SHM.
  Only then are the files renamed into its `originals/` directory in that order. The writer
  needs no second copy of a damaged database on the same disk. The private `ReportWritePermit`
  enforces this order and the lease keeps other writers and maintenance out. Background
  replacement also closes new reads and drains outstanding readers first.
  - The `finalized` marker closes a recovery. An interrupted move resumes before a new main
    file can meet old sidecars. If the main file was never moved or a rollback restored it,
    the next startup checks it anew. Older manifests include separate copies. Withdraw them
    only after verifying the live files against the recorded sizes and hashes. Preserve a
    sole surviving copy. Conflicting sets keep the writer off.
  - A new confirmed damage within 24 hours after a successful replacement trips the circuit breaker:
    the current set stays in place, so a filesystem or sync problem does not create
    an infinite chain of copies.
  - If the startup check, a reader, or a writer error publishes damage during the session,
    a shared barrier does not allow a subsequent ACK to start: the writer stops
    the retry-loop, and the core can send the unacknowledged batch again after a clean recovery.
    Non-corruption persistent errors are also bounded by retry-round count and do not keep the channel
    blocked forever.
  - `CheckFailed` is not equal to `Damaged`: an inconclusive check deletes nothing and moves
    nothing by itself. Strategy, warning, and market-cache databases are not in this protocol.
  - **Fresh replica after a check that could not run.** While the writer is parked
    (`report_recovery::fresh_replica_offered`), the Report and Analytics notices offer "Start a
    fresh replica" (`report_notice::fresh_replica_action`) behind a confirmation; it is never
    offered while a check runs, and a second press while one runs is refused.
    `start_fresh_replica` runs off the UI thread: it closes reads and drains the reader budget,
    then sets the three files aside through the same manifest and rename path as confirmed
    damage, into a snapshot whose metadata says no damage was found (a user set-aside does not
    trip the 24-hour circuit breaker). On success write access opens, the parked writer drops
    whatever was queued for the old replica, numbers the fresh valuation outbox above the
    acknowledgements already sent, opens the new replica, and every core declares its catch-up
    from the start; the notice becomes `FreshReplicaStarted` with the snapshot path. The check
    that could not run is still never treated as a pass: nothing is written to the unchecked files.
    - A failed move (the file held, too little space) puts back whatever it retired, withdraws
      the published manifest, reopens reads and shows `FreshReplicaFailed` with the action offered
      again. A manifest that cannot be withdrawn, or a member that cannot be put back, is stuck: the
      notice is `Failed`, no retry is offered, reads reopen only over a complete live set, and the
      next start resolves the pending manifest. Report requeries when a set-aside ends, since reads
      were closed while it ran.
    - Settings → Storage → Data by core does not send a report delete to a writer that is not
      running (`report_recovery::recording_stopped`); it reports that recording is off in this
      session and points to the notice.
- **Both "by insertion" modes share one `insertion_key`** and are therefore exact mirrors
  of each other. The key is injective (`uid`, and when `uid == 0` — "newest possible", plus `id` as
  a tie-break), so the reverse does not rely on sort stability, and the row currently
  being added in Settings lands first in "By insertion — newest first" and last in "By insertion — oldest first".
- A mode change is presentational: it is neutralized in `AppConfig::structural_sig` and does not
  reconnect cores. The order of `Vec<ServerConfig>` stays in the signature — `SessionManager::config_order`
  is built from it and decides where a re-raised session is inserted.

## Classic and Auto workspaces

Workspace mode is selected independently for each group window. `layout.toml` owns the durable
per-group `workspace_mode_by_group`, `auto_workspace_core_by_group`, and
`auto_workspace_tab_by_group` maps, plus one application-wide Auto rail width and one
application-wide set of folded rail headings (`auto_workspace_rail_folded`). An absent core UID
means Overview. A legacy or malformed mode resolves to `Classic`; a stale UID remains part of
`WindowLayout::max_core_uid` but resolves to Overview until a live core returns to that group.

Runtime state is deliberately separated from layout:

- `WorkspaceFocus` holds the last live Auto window the user interacted with or
  opened `Analytics`/`Strategies` from. This is process-lifetime ownership of the singleton tools,
  not a setting for the next start; the owner leaving for Classic, closing, or rebuilding the window
  clears an invalid focus.
- `WorkspaceRevision` publishes changes of mode, selected core, singleton owner, group-window
  membership and configuration. Cached and async consumers observe this
  revision, rather than hoping for an incidental Shell repaint.

Classic keeps its previous semantics in full. Local panel filters and singleton-window filters remain
their own and are not rewritten on Auto entry. The
`active_trade_core_by_group` map is also unchanged: the live core selected in Auto only temporarily becomes
`active_trade_core`, and Overview uses the saved Classic core or the previous fallback.
Header and chart controls in Auto never write the temporary choice back into Classic.
Overview does not turn a single-core command into a broadcast. In a group window, **Cancel All Buys**
requires a selected core in Auto. In Overview it cancels nothing and shows one prompt per press
to select a core. A detached chart still targets its own core. **Cancel buys in all bots** still
addresses every connected core, including in Overview.

For a group panel the effective scope is computed at read time:

- Classic — its saved All/explicit core filters;
- Auto Overview — all available cores of that group;
- Auto core — exactly one selected available core.

Auto shows the matching selector as pinned/disabled, but does not copy the scope into a local
field. Validity of saved Classic filters is checked against the full configuration/live membership, not
against the temporarily narrow Auto scope. The `Detects` feed keeps group-wide ingestion and cursors
and shows every available core in the active preset. In Auto with one core selected, clicking a card
from another core selects that core through the rail's setter before requesting Main or comparison.

`Analytics` and `Strategies` use the effective scope of the last live `WorkspaceFocus`; without one
they fall back to their saved filters. Selection, details and mutating `Strategies` commands
are limited to the visible effective core, and group-owned `open_goto` re-checks the current Auto scope
and refuses without changing the rail selection. The exceptions are deliberate: a standalone `Report` opened from Analytics
or the shared coin menu (one strategy, or one coin on one core) keeps its explicit `ReportScope`; global `Assets`, Profit Monitor and Screener remain
application-wide aggregate surfaces. The group's Auto status bar and the shared rail counters are also not narrowed
by the selected core.

A scope change can happen between a click, a background-request reply, a native picker/dialog and sending
the command. Therefore an async result must carry the identity of the current scope/revision and be accepted
only on a match: a Report query compares its own sequence and filter, Analytics
invalidates previous query identities, and Report export captures its parameters before opening the
picker and rechecks the effective group scope and core IDs when it returns. Deferred, mutating and destructive paths
(`Strategies`, tuner Save/Copy, order edit, Assets Market Sell, wallet transfer, Report export,
Report delete/restore, Analytics purge) re-check the effective core immediately before
the write or send. Report-only cleanup rechecks that scope after every wait. Once a whole
strategy purge is confirmed, selecting another core on the rail does not cancel it. Each
continuation still requires the original group's access, the same connection and the
confirmed strategy revision until removal, then the strategy must stay absent.
A refusal does not move the action onto a new core: a stale
Market Sell does not send the command, shows a warning and closes the confirmation; a stale wallet
transfer clears the pending dialog without a command. A stale Report export tells the user why
it was cancelled and creates no file. A purge stays in the visible failed state.
The read-only trade log belongs to its original row and dialog. It can finish after a workspace
change while its displayed timestamps continue to follow the selected clock.

Analytics retains immutable aggregate snapshots across window lifetimes in a process-owned LRU
(12 entries, an estimated 32 MiB). Keys carry resolved periods, the report time axis, effective
read scope, all profit/filter operands, and independent report, valuation and strategy revisions.
Reader-state certification and the valuation attachment epoch must also match; unavailable
certification bypasses the cache entirely, and a changed epoch invalidates retained scalar figures.
Freshness lasts at most 60 seconds; matching older figures carry their original publication time
while a background read replaces them. Core-selector metadata keeps its own monotonic observation
time, so refreshing an aggregate cannot renew an old core list. Transient incomplete-valuation
results remain on the existing bounded catch-up/retry path and never become fresh cache entries.
Summary and Strategies period edits invalidate only their own dependencies. Tab navigation retires
the hidden base and ordinary tuner reads before scheduling the selected page; searches and writes retain
ownership. Tuner queries always resolve the Strategies period, including continuations completed
while another page is visible. Navigation acknowledges only its captured publication; a newer
commit stays owed, and hidden pages and tuner axes are marked stale before a fresh hit is restored.
After visible work settles, one cancellable speculative read prepares the neighbouring
page base, sharing an exact foreground request and yielding to new foreground work or publications.
Queued user refreshes cancel unpromoted speculation before entering the shared cancellation-
acknowledgement gate; a joined foreground base keeps its ownership.
Speculation never starts tuner replay. A ready strategy list remains interactive while its axis
loads. Save and Copy use the selected core's live strategy and schema. Coin list edits also
require a baseline for that selection. A report refresh alone does not retire these inputs.
Initial replaceable reads use page-local loading feedback, keeping tab, filter and Calendar
navigation accessible; writes and explicit blocking operations retain the delayed modal overlay.
Switching tuner axes retires only the hidden axis' ordinary reads and their publication identities,
leaving searches, picks and drafts owned by their original requests. Local By-time schedule edits
rescore only KPIs while the retained profiles have the exact certified source identity and remain
within their original 60-second freshness window; all other cases use a complete read.

Multi-target actions keep the complete selection. `Strategies` retains the exact Start/Stop, Apply
or Delete plan. Analytics Tuner checks each strategy on its selected core at preview and again
at confirmation, before queueing any command. Inline confirmations also compare the editable
variant and ordered targets. Coin edits apply additions and removals to each current list. A
scope refusal leaves saved Classic drafts and staging intact.

Each group keeps one `DockArea`, but Classic and Auto have separate authorities. Classic persists
`docks.json` and `detached.json` as one transaction through `window-state.pending.json`; startup
replays an incomplete snapshot before creating windows and deduplicates repeated `(group, panel)`
detached specs. On Auto entry, Shell retains the local Classic `DockNamedLayout`: name-based
topology plus active-tab, zoom, and split-size metadata. It does not store opaque panel `Rc`
identities; ordinary exact identities survive in the live `DockArea` while the name-only layout is
transformed. Auto applies the shared topology from `auto_dock.json` to those live instances. The
shared file contains only split structure, sides, sizes, slot shares, and tab order: it never
transfers group IDs, panel payload, active tabs, zoom, or `Rc`s between windows.

For layouts without the editor mark, Auto entry selection has its own store. `auto_workspace_tab_by_group` in
`layout.toml` remembers the last activated eligible top surface per group: `ChartTabs`, `Report`,
`Assets`, `CoreStatus`, `Log`, or `Detects`. `Orders` is the separate lower surface; `News`,
`Alerts` (the Figures tab), `Coins`, `BtcMini`, `DetectsStrip` and `ExchangeBooks` are Classic-only there
(`AUTO_CLASSIC_ONLY_PANEL_NAMES`). Missing, unknown, or stale Classic-only values resolve to
`Report` without rewriting the stored value merely because fallback was needed. Real Auto
activations, including a programmatic `ChartTabs` reveal, update this preference; Classic activity
remains in its retained
`DockNamedLayout` and `docks.json`. During mode or shared-topology application, Shell holds its
suppression guard until a deferred callback runs after queued Dock events, so programmatic
`PanelActivated` and `LayoutChanged` delivery cannot overwrite either Auto preference or topology.

Without `auto_dock.json`, the first shared topology is a vertical operations preset: the flexible
upper tab stack contains pinned-leading `ChartTabs`, `Report`, `Log`, and the other eligible
operational surfaces, while the single lower `Orders` surface receives four extra table rows of
height. Auto entry activates the saved eligible per-group tab after installing the topology, with
`Report` as the deterministic fallback. The first user reorder, split, or resize replaces the
preset with the shared topology; the Classic layout never participates in that update.

Both dock files keep each sized slot's `shares` entry (fraction and whether it follows the window
height) beside its pixels. A restart seeds `DockFit` from it, so a preset's untouched row keeps its
part of the window and a dragged one its pixels. A share is void once its slot's pixels or panels
change; a file without shares loads as plain pixels.

Auto permits reorder, split, and resize. Only the original layouts pin `ChartTabs` first and
return a closed panel to its home strip. With the preset's `engine` mark, Auto admits every
Classic block and its copies. The main chart can move, join a tab strip or disappear. The rail
stays outside that tree. Its divider edits `auto_dock.rail_width` in the draft (52–560 px,
short rows from 140 and full rows from 300). Panels and Add or Custom chart tabs detach
only in a marked layout, and only in the window that owns the preset's desktop.
Settings → Appearance → Theme and colors → "Panel layout"
returns every open group window to the layout of its active preset and forgets the edits made to
that layout. A window whose preset cannot be used gets the default layout instead: Auto
reinstalls the first-run shared topology, Classic rebuilds the default centre from live panel
instances. The reset does not touch saved servers, theme values, table column preferences, chart
persistence, or detached-window geometry. When applying the original Auto topology, Shell parks
each docked Classic-only panel in `Shell::classic_only_panels` even if a stale topology names it.
Returning to Classic supplies those retained identities while applying the saved
name-only `DockNamedLayout`, restoring selection, zoom, split placement, and local view state.
Classic detached panel windows are suspended in Auto. They reopen from the retained specs and
geometry on return to Classic.
Existing detached chart windows remain open. Auto never writes any of this Classic state to
`docks.json`.

Auto and Classic use the same exact-core chart-history request and Main-tab identity
`(core, market)`. Auto may reshape or reveal its Main stack, while Classic retains its navigation
state; neither path may replace the producer-captured core with another selected or globally active
core. Main history scope is runtime-only and is not persisted into detached Add/Custom chart state.

The Auto rail and `DockArea` use the standard `MoonResizablePanelGroup`. Backend publishes and
persists one draggable global rail width, while each window applies its own fit clamp without
rewriting that preference. The virtualized rail is a tree: Overview is the root, exchanges are
section headings, and canonically ordered cores are indented leaves with branch connectors and
status dots. Optional server grouping (`workspace::roster`, off by default) puts machine headings
above the exchange headings; both levels are switched in the rail's ⚙ popup (see
`docs/WINDOWING.md`). A click on a heading folds the cores under it (a folded machine hides its
exchange headings too); the folded set is keyed by heading identity (`server/<address>`,
`exchange/<code>-<dex>`, or both nested), never by position or caption, and is shared by every
Auto window like the rail width. Sections are keyed by venue identity — see the venue directory below — not by the name
a core reported, so two cores on one venue always share a heading however their builds spell it.
Logos appear only on known exchange headings; unknown exchanges keep their text label
without a placeholder, and core rows never inherit a logo. Entering Auto starts process-wide
single-flight logo prewarm on the background executor. Each Shell publishes its own UI-thread ready
edge and repaint; before that edge the rail performs no loading resolution, and afterward it
resolves each distinct exchange once while flattening the list, outside the virtual row closure.
Full and Compact retain truncating labels, while Icon uses a known exchange logo or an unknown-brand
short label and a reduced core-leaf spacing budget. Tooltips preserve complete exchange, core, and
status meaning at every density. The terminal group remains the authority for selecting its core or
activating another group window, not a visual grouping key.

### Workspace presets

A preset is a versioned JSON file with named sections for workspace mode, dock layout, chart tabs
and chart view, table columns, Detects, visible controls (`lite`), block settings (`blocks`),
button rows (`bars`), additional windows (`windows`) and appearance (`look`).
`moon-core/src/config/presets/`
owns the schema, validation and export allowlist of each section (`CODECS`);
`moon-ui-gpui/src/shell/presets/sections/` captures and applies them to a live window, in the order
of `presets::GLUES`. The built-in files in `assets/presets/` are embedded in the binary; the user's
own are `cfg/presets/<uuid>.json`. `cfg/presets.json` holds the selections and the remembered edits;
when it cannot be read, presets stay read-only and the file is not overwritten.

Each group window selects its own MANUAL (Classic) preset, while one AUTO selection serves all Auto
windows, like the topology it carries. A switch saves the leaving view's edits under its preset and
restores the target's remembered edits over its definition. It is refused while an order is being
dragged or edited in that window or, for an AUTO switch, in any open Auto window; an order editor
that belongs to no group blocks every switch.
A new profile starts on `builtin.style_moonbot` and `builtin.full_auto`; the
layout of a profile that predates presets is captured once as its "My workspace" presets.

`shell/editor` keeps a draft and undo history over the mounted workspace. Preview blocks and
the rail take no trading input. Cancel drops the draft. Done checks the same order guards
as a switch, then publishes the saved layout to the affected windows. Only one Auto window
can edit at a time. Each group remembers its own active tab per strip in `blocks.shown` and
keeps its local settings on untouched blocks. A new preset or copy starts with the editing
window's block settings, as in Save as. Rewriting an existing Auto preset updates the shared
settings of the edited blocks and also saves the editing window's current chart view, header
controls and table columns in the definition.

Format 2 supports editor-managed docks and panel copies. Each instance has a stable name
in the dock. The `blocks` and `auto_blocks` sections hold per-instance settings and tab choices.
The preset reader rejects format 3, which is reserved for the draft journal.

Format 4 stores ordered placements in `bars` (Manual) or `auto_bars` (Auto). Without a row
section the window derives its controls and slot counts from `lite`. The header, trading row,
chart strip and button panels use the same placements in the editor and the live window.
Each placement keeps its own id across moves and folding. A library button refers to its
shared definition in format 7. A disabled strip retains its list and grants no active slots.

Format 5 adds preset windows. A button panel uses its own window for input and its group's
primary window for actions. A covered tab still grants its size and sell slots. A disabled
window keeps its placements for the next opening without granting slots.

Format 6 adds optional workspace theme and scale. The editor previews these choices on the
workspace, including its custom blocks. The editor controls keep the application appearance.
Each file uses the lowest format that supports all of its saved sections.

Format 7 adds shared tiles and buttons. A placement links by id to the profile library in
`cfg/blocks.json`. Done commits the library with the definition and journal. Only an explicit
deletion removes linked placements. A missing library leaves them unavailable for recovery.
Exports embed just the placed definitions and imports remap their ids into the local library.

### The venue directory

A core publishes two things about the exchange it is connected to: a platform ordinal
(`ServerInfo::exchange_code`, the Moonbot `TBotPlatform` value) and a free-form UI name whose
spelling belongs to that core build — `Binance Quarterly`, `FBybit`, `Gate.io`. The ordinal is the
identity; the name is a caption. `moon_core::venue` is the one table that turns the ordinal into
everything the terminal decides about a venue: its brand (which logo), its market kind
(Spot/Futures/Quarterly) and the naming family `symbol::parse` spells its markets with.
`Exchange::from_code` projects that same table. On every venue the terminal and the station
read the primary order book (`OrderBookKind::Futures`), even on spot. The secondary book can
use a different quote currency, so it cannot stand in for a missing primary book.

A core's venue arrives once per MoonProto client, on `FeedMsg::Identity { id, dex, reported }`, and
`SessionManager` retains one `CoreVenue` per identified core. MoonProto's own link reconnect and a
confirmed core restart on the same market keep the client and the venue it published; Settings
Reconnect and the feed's retry after a failed run start a fresh client. When the client can no
longer vouch for its venue — the core switched its exchange, quote currency or DEX, one market-list
refresh on a non-Compact core added a large share of its markets, or MoonProto did not confirm a
restarted process within two minutes — the feed sends `FeedMsg::IdentityStale` and the session
queues a debounced respawn (`feed/live/identity_refresh.rs`, `session/identity_respawn.rs`), whose
fresh client publishes the venue again. `core_venues()` hands that map out by
reference, so no consumer rebuilds it — or reaches back into a client snapshot for a caption — while
rendering. Every core list (the pickers, the Profit Monitor, the rail, Log sources, Connections,
detection cards) groups by `ExchangeId` and captions through `controls::venue_section_label`.

`reported` is carried only for an ordinal newer than this build, the single case the directory
cannot name. A venue with neither a known ordinal nor a caption of its own is identified but not
`is_nameable()`: it still elects a market-data provider — the synthetic feed is exactly that case —
while every core list folds it into the shared "not identified" section rather than giving it a
section of its own headed with that same wording. Recognizing an exchange by matching its reported
name is what left Binance COIN-M (code 6, reports `Binance Quarterly`) with no brand; a contract
test in `tests/theme_contract/naming.rs` sweeps the whole crate to keep `reported` out of every
surface but the formatter.

One serial persistence worker writes layout, shared Auto/Classic topology, detection preferences,
chart tabs, local figures, tab badges, core update history, and automatic config changes.
The live GPUI contour captures immutable values and accepts acknowledgements; serialization,
comparison with existing files, encryption, writes, sync and rename stay on the worker.
An accepted enqueue clears dirty, and a later edit or failed acknowledgement sets it again.
Only one request can be in flight; edits during a slow write coalesce in the live authority.
Workspace/config snapshots are admitted at most once per second, independently of the existing
layout cadence. Config normalization assigns durable IDs on the UI thread before capture, and
figure snapshots retain unknown local figures without copying server-owned geometry.

Rare deliberate writes (Settings, key changes, pairing, station handover and core setup) first
finish the preceding snapshot, so an older autosave cannot overwrite their result. Quit places
the final full snapshot behind the write already in flight, joins the worker and uses a synchronous
fallback only for the classes the worker could not confirm. These explicit commit/exit boundaries
can wait for disk; routine trading updates do not.

Config loaders distinguish missing files from unreadable or malformed originals. Falling back in
memory protects that exact config path in the shared atomic writer until restart, so delayed saves
and cloned models cannot replace bytes that were never loaded. Repair the original and restart to
resume persistence; merely clearing a temporary sharing violation does not make an empty fallback
authoritative. A successful existing quarantine remains writable because its original was preserved.
Theme/order-style and hotkey migrations use the same rule. Figure and tab-badge saves retain pending
edits after a failed write; the coordination gates retry at their existing one-second cadence.

The Strategies gear popup resolves two optional `layout.toml` booleans: venue grouping defaults
ON and active-only visibility defaults OFF. Explicit strategy reveals clear active-only through the
same preference setter and persist that choice through the shared layout coordinator; the popup's
open state remains process-only.

Interactive tables without their own store keep the selected column and direction in
`WindowLayout.table_sorts` via `persistence/table_persist.rs`. The key includes a stable table id
and the host context (`:dock` / `:win`); each saved name is validated by the panel itself against its
current sortable/visible columns, and a missing or stale key leaves the historical default.
Orders, Assets, Core status Flat/By IP, Screener and Analytics Tuner By coin use this shared
contract. Alerts stores sort with dock state, Report — in SQLite, and the Analytics strategy list,
Profit Monitor and Settings core order keep their own layout/settings preferences; the shared
map does not duplicate those authorities. All compare-then-dirty writes go through the existing
debounced layout worker and the final quit flush.

The Entry/Exit tuner keeps its checkbox choices in `analytics_ticks.locked` (the unchecked
field keys) and its single-field search target in `analytics_ticks.selected_field`. Both
survive restarts. A group toggle affects only its available fields. The single-field action
uses the saved key only when the current grid and entry method support it.

The Backtest tuner (`analytics/tuner/ticks/tapes`) runs the selected strategies over the recorded
tapes with Moonbot's library, kept in `<data_dir>/backtest/<build>/`. A tape is an unbroken stretch
of a market's stored prints; the report's trades on it are its badges and decide nothing. The
parameters, V1, the ranges, the search and the write are the ones of Entry/Exit, over a second state
(`PerAxis<TicksState>`, `analytics_backtest`); the list, the figures and the reads are its own.

- The library is downloaded when the page is first opened without one; a download that failed is
  tried again by the page's button or by the next start. The chart bench (`--fixture`) stays off the
  network and downloads on the button alone. Apple silicon has a channel of its own (`CHANNEL`), whose
  signed description names one file where that of Windows and Linux names two. An installed library is
  checked for a newer build at the start and every six hours; one that is found is loaded by the
  next start, a loaded library is never replaced. The page lists the tape that is on disk;
  besides what the terminal records itself, more comes by an order in its download window
  (`tapes::download`, below) or from files.
- "Download 5m" (`tapes::fives`) asks an exchange, at the user's press, for the
  candles the checked tapes lack, through the charts' own top-up (`kline_fill`) with its share of
  each exchange's limit. What cannot be had is told by its reason, and a stop keeps what has come.
  A coin that came to Binance or Bybit less than 25 hours before a tape lacks nothing: the same
  press asks for the 90 daily bars before its first candle, and where there are none the moment of
  the listing is kept (`analytics_backtest.listings`) and shown in place of the share.
- The tapes (`tapes::load`) and the selected strategies are two reads that know nothing of each
  other. The rows appear off the store's indexes, their badges when the report has been read. A
  report that moves reloads neither: the page offers a refresh.
- The strategies' own list has more of them here than on the tuner's other pages: under the ones the
  report has trades of stand the rest that the cores in scope hold now (`tuner::list::untraded`, off
  the strategies store), with a dash for every figure of trades, outside the counts and the totals. A
  strategy that trades moves up under the same key, and stays picked. The other pages have nothing to
  show for one without trades: it leaves the choice with the page and comes back with it, together
  with what was counted, unless something else was picked in between.
- The list is a tree (`tapes::tree`): a coin of an exchange, and in it its stretches inside the
  period of the header. The calculation knows nothing of it. After a count the stretches nobody
  entered on are hidden, and stay checked and played. A highlight is apart from the boxes: a box says
  "is played", the highlighted rows are what an action takes (`TapesState::meant`).
- The list is of the selected strategies' exchanges; with none selected, of those the cores in the
  window's filter are on; with neither, of every one (`TapesState::own`). Exchanges ticked by hand are
  kept in the layout together with the ones the list was of then (`analytics_backtest.exchanges`),
  and are in force while it is of the same ones, or while neither a strategy nor a core is picked: a
  tick made beside one core is no word on a core of another exchange. It waits there and under a
  saved set until another tick replaces it or "All" is pressed.
- A set (`tapes::sets`, `moon_core::db::backtest_sets`) never moves the period. A condition
  (exchanges, kinds, coins) fills up by itself; a collection is a list of stretches, each of which may
  be a part of a tape: the strategy trades in the part (`TapeTask::trade`) and is run up to it over
  what the tape holds before. The page reads the period's list once (`TapesState::base`), and a set
  is a view of it.
- "Unfold" turns the page into the sets' own (`tapes::manage`): the table of them takes the place of
  the strategies, the parameters and the comparison, over the same tree and the same chart. The weights
  are `market::tape_weights`'s: opening asks for a count of what moved, the last figures stand until it
  is over, and a watcher repaints only when their revision moves. A collection cut out of another stands
  under it (`backtest_sets::made`). A condition holds nothing, hence a dash for what it frees.
- Tapes leave the disk at a press and after a question that tells how much and for whom the rest stays.
  A cleaning takes the way back from the set deleted last with it, so "Restore" is gone from the press
  on, and nothing can be deleted while one goes.
- "Pick out…" (`tapes::manage::cut`, `moon_core::market::tape_sift`) holds a collection's prints against conditions on price and
  volume (`market::cut`), past the store's own thread and up to twelve coins at a time, with the same
  answer on any number of threads. A run of the cutter is a
  whole stored tape, its beginning before the collection's stretch included, with the candles before it;
  what is found is clipped to the collection. Its weight is asked of the store by the rule of the
  figures, run-ups joined, so what is told before the save is what the table says after it. A coin whose
  contract nobody can size is refused for a condition on volume, and stays whole in the source.
  After the save the page asks about the rest: letting go of it (`backtest_sets::let_go`) and cleaning
  is one press, and is offered with its figure once the new collection is weighed beside the others.
- The fields of the conditions are a view of their own (`tapes::conditions::ConditionsForm`), which knows
  nothing of the sets: whoever asks for conditions puts it on screen and reads it. A set that was cut
  already is told of when conditions ask for more than it kept (`Conditions::is_within`).
- A list the filters emptied offers a reset only where one brings rows back
  (`TapesState::reset_filter`); a strategy whose exchange has no tape in the period is told so.
- Tapes leave and come in as files (`tapes::files` over `moon_core::market::share`): highlighted rows,
  a set or a cut are written as a `.bin` or a `.zip`, and files come in by the button, a drop or
  Ctrl+V. A look writes nothing; the dialog (`files::insert`) then asks once per group of
  alike files what they do not say themselves, the exchange and the clock, with the library's guess
  marked as one. Prints and candles that are already stored are not written twice. What the put
  returns holds the store's cleaning off, and is dropped only when the collection names the tapes;
  where the asked one cannot be written they go into a new one, and the line says so. A condition is
  written only off a list that is read (`TapesState::rule_stretches`).
- A cut (`tapes::pane::cut`) is marked in a mode of its own, on the chart or on the strip under it,
  so a plain drag and the wheel keep moving the chart and Shift keeps the ruler. It takes only what
  the store holds inside it: over a gap it is several stretches.
- A piece of an open live chart is cut there (`panels::chart::cut`), with the tool that stands beside
  the figure tools: while it is in hand (`Backend::cut_armed`) the left button over the plot is its
  own, and one mark puts it down. The card that follows tells what the terminal has of the marked time
  (`market::live_cut`): the store's prints and those of the core's ring, where a break the candles were
  traded through is a hole and never counted as held. Only when the piece is used are the ring's prints
  filed in the store, with the ten minutes before it that a set is run up over, and the store's cleaning
  is held off until the file or the collection is written. A file takes the pieces Moonbot plays, ten
  trades or more. An open Backtest page hears of it as it does of an AI client's change
  (`TapeDownloads::changed_outside`).
- "All+" and the candles' column ask `moon_backtest::tuner::history::lacking_candles`, which reads
  the rows a run is given: 300 closed five-minute candles of the coin before the tape, and BTC's
  before and along it.
- Nothing is run until Count is pressed or a search leaves its answer in V1 (`count_found`); a count
  that waits (`count_owed`) is of the set and V1, and starts once the list and the strategies are
  read. The verdict of a search stands as one line of a steady height above the fields
  (`is_verdict_pinned`), so typing a value moves nothing. An answer is kept by tape, strategy and settings
  (`tapes::state::Cell`), so a press runs only what has none for the settings on screen; an answer
  for other settings stays, pale. The tapes go to the library in pieces, and a stop keeps the
  finished ones. Both columns of the figures are always over the same tapes.
- The library fills an order by the quantities of the prints, so a tape is run in coins
  (`moon_market_record::units`), and on Binance COIN-M in contracts. What a contract is worth is
  told by a connected core of the exchange, and for a Gate coin no core lists by the market's own
  tapes (`tapes::worth_of`), once per market of a run. A tape nobody can size is refused
  (`Missing::ContractSize`), never run on a guess; the exchanges that count coins need no core.
- A run waits its turn for the prints and the candles (`trade_replay::held_waiting`,
  `KlineCache::read_range`), so a refusal means a store that cannot be read or a tape that is
  gone, never a busy one.
- The store may let tapes go under the page: the cleaning of a start, and a store at its size limit
  with every new tape. `trade_cache::cleanings` counts it and `let_go_since` tells which rows went, so
  the page reads its list again only for a tape that is on it, and not more often than every five
  minutes. A count that was whole, was under way or found itself behind follows once
  (`TapesState::count_owed`), off the answers there are; one the user stopped does not. A search the
  store took tapes from says how many and advises nothing (`Unchecked::Lost`).
- After the figures, the strategies' own trades that lie whole on the counted tapes are run under the
  settings of their day: the line of trust. It holds nothing back.
- The library runs on threads of its own, so no worker of the tuner's pool waits on it.
- `analytics_backtest.ticked` lists the ticked fields beside the unticked ones in `locked`: this
  axis ticks only what Entry/Exit searches and the fields of the strategy's kind, and a field in
  neither list takes that default.

A search on either tape axis and a count read no report and are not counted among the report reads
(`ReadLane::reads_reports`): other pages load while they run, and a reload of the table they run over
waits for their end.
A V1 value of a field the selected strategies do not have stays in the column, but is neither run
nor saved (`TicksState::variant_changes`).

`ReportPanel` is a lightweight GPUI entity: its SQLite connection/schema, core list, columns, and
saved display preferences load on the background executor and publish only into a still-live panel.
Independent revision counters prevent a late result from replacing a value the user changed and
then changed back. Sort, comment-pane, and visible-column writes open a worker-owned connection
outside GPUI, serialize through the shared lock, and reject stale per-preference sequences before
writing; sort key and direction use one SQLite statement. Natural-width cache identity includes
scale, live locale, and the exact resolved font, so language or font changes cannot reuse stale
header widths.

The group-owned Auto Report retains a separate strategy-name mask beside the exact strategy
selector. It is applied to every core in the effective Auto scope (the complete Overview or one
selected core) and combines conjunctively with exact keys. Report, Analytics, the tuner's local
name filter, Orders and the Strategies tree share `moon_core::strategy_query` (comma = OR, space = AND within a term,
`!word` excludes). Each word searches anywhere in the name. `?` consumes one Unicode character
and `*` zero or more. Inside literal brackets they stay within a single tag, so `[????]` finds
`[AB12]` but skips `[A][B]`. Use `\?`, `\*` and `\\` for the literal symbols.
Analytics calls `mt_strategy_name_match` in SQL and Report resolves matching strategy ids
once per read. An exclusion-only query keeps rows of a strategy nothing names.
A strategy deleted on its core before this terminal first connected has trades and no head in
`strategies.sqlite`. Its name is read from its newest trade's `channelname`
(`db::strategy_trade_names`) at read time and never stored, for the Report picker, the Analytics
groups and top trades, and both masks; it still counts as deleted, and an archived head always wins.
The Report applies it through the shared `ReportFilter`, so rows,
totals, stale-result identity, and export cannot diverge. The Strategies tree prunes its selection
to the rows the filter shows, with the search prune debounced until the text settles. Strategy catalog discovery clears all three
strategy predicates and therefore never self-locks under any of them.

The Report's «Только включённые» switch (`ReportFilter::enabled_strategies_only`, off by default
and persisted with the other toolbar filters) keeps only trades whose effective `(core, strategy
id)` — the identity the exact selector filters by, liquidation attribution included — is checked
and not deleted in the strategies replica today. The classification is
`db::analytics::strategy_meta::head_alive`, the one Analytics' «Только включённые» uses. Manual rows
stay. It fails open only where nothing can be judged: a core with no strategy heads yet, a
strategies database that is absent or fails the attach probe, or a source without identity columns
keeps its rows, and `db::enabled_filter_bypassed` tells the panel to say so beside the checkbox. A
strategies database that attaches and then fails while its heads are read fails the whole Report
read instead, as the name mask does — an error, not a report that silently stopped filtering. Rows, totals and export share the one filter, so the saved file follows it with no
column of its own. The Auto core trigger takes
its current full name from the live group roster, falls back to report metadata only when offline,
and exposes the complete text through a fitted trigger and tooltip. The toolbar consists of small
semantic chrome sections whose dividers travel with the following section; exact strategy, mask,
and detached range bounds wrap independently instead of forcing horizontal scrolling.

The Report footer's traded volume is computed in the same `query_totals` pass, under the same
`ReportFilter` and pinned read snapshot as the visible rows, count, and profit. It is an unsigned
two-sided notional: each closed non-Funding trade contributes quantity times entry price plus
quantity times exit price, regardless of long/short direction. Native totals remain split by exact
quote currency; a mixed scope is unified in USDT only when every eligible row has a trustworthy
native notional and a rate from the Report snapshot's active historical/current valuation mode.
The volume aggregate owns completeness separately from profit coverage because open and Funding
rows still belong to Report count/profit. Inverse contracts whose prices and money use different
quotes, liquidations of a COIN-M contract shape (`*_RP`, `*_MMDD` — their quantity counts
contracts, so quantity × price is no notional), unknown quote identities, and missing or invalid
quantity/price inputs fail closed. A liquidation on a linear market is an ordinary trade here: the
core books its position size and one price for both legs, so it rebuilds like any closed row —
excluding it once blanked the volume of every period that held a single liquidation. The same
proof gates the per-trade entry volume (the Mini App rate and the Telegram notification's
minimum-volume floor), so a linear liquidation is judged there by its position size too, where it
used to fail every set floor. The fail-closed rows are handled PER ROW: such a row is excluded
from the summed money while still being counted, so every published native subtotal is dimensionally sound
and each bucket carries its own reconstructed count beside its eligible count. Completeness is
therefore a property the FOOTER states, not one the query withholds an amount for. Deciding it
inside the bucket was the earlier design and it failed on the commonest scope of all: a
single-currency Report has no second bucket to fall back on, so one liquidation among a thousand
trades blanked the figure entirely. The footer states every bucket that reconstructed at least one
trade and, when any eligible row is unaccounted for, marks the result incomplete in the same fact
that carries the figure — warn tone, its own wording, and the excluded order count with the quotes
those orders belong to in the row tooltip. What stays forbidden is the opposite: a partial amount
presented as the complete filter total, so an incomplete figure never wears the plain wording, the
unified USDT conversion remains complete-only, and a scope where not one trade reconstructed still
publishes no volume at all. The Telegram report's Volume column follows the same rule per currency
part: a partly rebuilt part prints its subtotal with the number of trades it leaves out
(`telegram.report_volume_partial`), and only a part that rebuilt nothing reads unvalued. A source
without `sellreason` likewise cannot prove that a closed row is not Funding, so it contributes to
completeness but cannot publish volume.

The footer states realized profit as a percentage of the average order for every real scope
whose counted rows yield a ratio, including an All or multi-core selection. The short text does
not change with the core count. A single named core keeps the original tooltip. A wider filter
names the core count beside the average order and the counted orders. An empty filter (every
core) names how many cores contributed a counted order, never a count of zero, so a mix of
order sizes stays visible. The no-match
sentinel still publishes nothing. Its currency follows the head figure exactly: the one native bucket the scope carries, or a
unified USDT total, denominated and gated the same two ways the head promotes one — never a
figure in a currency the row does not otherwise show. The unified arm carries its OWN USDT leg
computed alongside the native one rather than reading the valuation cache's `UsdtTotal::spent`,
which admits any numeric spend with no positive-spend guard and no Funding exclusion; borrowing it
would average over a wider row set than the native arm while still claiming a complete count. The
average itself is over rows with a positive numeric settled spend, excluding Funding rows exactly
as the traded-volume leg does — the same definition Analytics' own average-order figure uses. Rows
the scope cannot account for (unknown quote, Funding, non-positive or non-numeric settled spend)
are excluded from both sums and stated as a count in the fact's tooltip, in either arm: even the
unified figure can be partial, because its own completeness is judged against the counted rows,
not the scope's full row count.

For a group-owned `AutoCore` Report only, `core_name` is contextually unavailable because every row
already belongs to the selected core. This is a display lens, not a persistence mutation: the raw
visible set, `app_meta`/`layout.toml`, sort state, and widths remain untouched. The grid, Columns
menu and its All action, selection copy, and visible-columns export all use the same effective lens;
the explicit all-columns export still uses the full runtime schema. Auto Overview, Classic, and
standalone Report expose `core_name` according to the unchanged saved preference.

The published `ReportData` snapshot carries the exact `ReportFilter` that produced its visible
rows. A Report coin action therefore queues View trades with that published date/side/emulator/
deleted/strategy/enabled-only scope, the clicked row identity, and the row's catalog-verified exact core and
market. The chart query forces closed-only history and replaces core/coin predicates with exact
values; editing controls while an older result remains visible cannot silently retarget that row.

## Editing a strategy field: confirmation, not trust

As of MoonProto `9c7b3d73`, `strats().snapshot(id)` and `snapshots()` are STRICTLY core-confirmed
state. `sync_local_strategies` no longer rewrites the local copy optimistically, so
a sent edit lives separately, in `StratsState::strategy_edit(id)`, with status `Pending`
or `TimedOut`, and is resolved by `StratEvent::Edit{Submitted,Confirmed,Adjusted,
Superseded,TimedOut}` events in a 45 s window. **A timeout is not a refusal**: the core may have applied the edit and lost
the echo; a late reply still confirms it.

This arrives at the terminal as a typed carrier (`moon-core` cannot localize, so
enums go out, not ready-made strings): `FeedMsg::StrategyEdits` carries a FULL replacement of the open
set plus a batch of resolutions, and `CoreData` holds the open edits and the resolution ring
(`STRATEGY_EDIT_NOTE_CAP`) with TWO counters — `strategy_edit_rev` and `strategy_edit_note_rev`.
There are two counters on purpose: a surface that draws only open edits must not
repaint on every resolution, and vice versa.

**`StrategyEditNote.seq` is generated PER CORE.** Any consumer that flattens
notifications from several cores into one list or shares one cursor among them loses this binding —
a strategy id is local to the core and repeats, and a shared cursor eats other cores' notifications. The cursor
is always `HashMap<CoreId, u64>`, and matching is always by the pair "core + id".

**`TimedOut` has no paired resolution** — `StrategyEditResult` knows only
`Confirmed`/`Adjusted`/`Superseded`. Timeout exists only as a phase of an open row and
is determined by polling `CoreData::strategy_edit(id)`, never from the notification ring.

`rebuild_sync` and core automation use `moon_strategy_ops::overlay::overlay_pending_edits`
to overlay open edits on top of confirmed state and append open edits that are not in
confirmed state at all — these are created and restored strategies, which by definition have
no confirmed pair. Without the first, the next sync would put the pre-edit value back on the wire;
without the second, a just-created strategy would simply vanish from the list.
Append order is deterministic by `(submitted_at, strategy_id)`, because
`strategy_edits()` is a `HashMap` iteration.

A caveat for later: `StratsState.local_snapshots` at the top is private and has no accessor, so
`overlay_pending_edits` rebuilds this composition itself. The duplication is deliberate and temporary.
## Report replication: the checkpoint and the live-row map

The `orders_rep` replica catches up with the core by increasing `newRecID`, so ordinary catch-up is physically
unable to see that an old row was hidden, restored, or purged by retention while
the terminal was offline. The protocol closes this with a compact **live-row map**, and the whole order
of operations rests on one rule: **only the transaction that applied the map writes the checkpoint.**

- **A core's start state** is `rep::ReportStart`: `Fresh` (no local rows),
  `Resume(n)` (rows exist, epoch not yet saved) or `Checkpoint{epoch, next_from_rec_id}`.
  The checkpoint lives in `app_meta` under `rep_epoch_{core_uid}` / `rep_next_{core_uid}`, and the feed starts
  via `sync_from`, `sync(resume)` or `sync(fresh(All))` respectively. The pair with epoch is needed
  because a database recreated on the core is otherwise indistinguishable: the new one may already have grown past the old
  numbers, and a purely numeric cursor will not notice.
- `Resume(n)` is a **one-shot migration path** for replicas written before checkpoints existed.
  A full re-pump instead would cost an existing user hundreds of MB. The accepted residual
  risk: on this single pass there is still no epoch, recreate detection falls to the high-water
  heuristic, and a core that recreated the database offline such that the new one already grew past the old
  `newrecid` maximum will go unnoticed — rows with matching ids will keep the dead database's values,
  and the live-row map does not fix that (it carries visibility, not content). Ids missing from the new
  database it will still hide, and from the first saved checkpoint onward a recreate is caught by
  epoch. Anyone who cares — a replica reset forces a full sync.
- **The saved `next_from_rec_id` is never raised to `max(newrecid)+1`.** Live upserts
  routinely land ABOVE the checkpoint between two catch-ups, so the local maximum is usually
  larger; taking the maximum would skip the pages between them. Re-requested rows
  are idempotent by `(core_uid, newrecid)`. The reverse is also true: a checkpoint with no local rows
  is discarded.
- **A cleared bit hides the row, it does not delete it** (`deleted=1`): the map does not distinguish
  soft-delete from retention, and a later restore or upsert must be able to bring the hidden row back.
  That is also why a live `RowUpsert` without a `deleted` field writes `deleted=0` — exactly how
  moonproto itself reads it, overlaying live events on the map in flight.
- `rep::apply_alive_map` scans **only the core's local rows** within `covered_up_to`
  (the primary key serves both the filter and the order — no sort, no new index), accumulates
  only the mismatches as collapsed ranges in a stream, and applies them with two `UPDATE`s. `covered_up_to`
  is the core's high-water; it can be in the millions; walking it would block the only writer.
- **Without a `deleted` column the checkpoint is not saved**: there is nowhere to write visibility, and a
  "map applied" mark would permanently deny the core another attempt.
- **Without a checkpoint, a start resumes at the catch-up frontier, not at the local maximum** (#665).
  Live rows are written from the first second of a connection while catch-up walks up from below, so
  the maximum says nothing about how far catch-up got; resuming there left a permanent hole under the
  live rows. Every applied page stores `rep_frontier_{core_uid}` = its `last_rec_id` in the SAME
  transaction as its rows (never lowered; an empty page reports 0 and moves nothing), and
  `startup_start` resumes at `frontier + 1`. A fresh core's first live rows pin frontier 0; a replica
  written before the frontier existed gets its old resume point pinned when the writer opens it. A
  checkpoint retires the frontier. After a committed page the in-memory start moves to
  `Resume(last + 1)` too (`PostCommit::PageApplied`), so a client recreated in the same session does
  not download everything again.
- **Any replica reset clears the checkpoint together with the rows** (`rep::reset_replica`) — both the
  `database_recreated` path of a page and `DatabaseRecreated` of the map. Otherwise the next start would take
  the old epoch, wipe the partially built replica again and loop a full re-pump. The reset writes
  frontier 0, not "no frontier": a live row landing before the next download's first page must not
  read as an old replica and resume above itself.
- **Deleting a core's data** (Settings → Storage → "Data by core", `DbMsg::ForgetCore`) is the same
  reset, plus the core's legacy rows, and — for a core no longer in Connections — its clock-offset
  segments, completed-sync marker and frontier. For a connected core the writer re-declares
  `fresh(All)` on the live handle after commit, and until that download's first page arrives
  (matched by the `sync_id` its `sync()` returned) it acknowledges without applying every other page
  of the core and skips every alive map: the catch-up the delete replaced may still have one in
  flight. The same section deletes the core's strategies (`StratMsg::ForgetCore`, which evicts the
  writer's head cache), order traces, terminal-observed exits and warning episodes.
- Failure order: a page is committed before its `page_applied`, `SyncComplete` arrives after
  the last ACK, `DbMsg::SyncComplete` and `DbMsg::AliveMap` go in one FIFO to one writer.
  Rolling back a batch moves neither the checkpoint nor the published start state — the next
  connection simply repeats catch-up.

### Report readers

Query reads go through `open_reader` / `open_reader_with` and come back as a `ReportReader`. A
process-wide permit (`db::reader_budget`) allows eight at once. The connection field is declared
before the permit, so the descriptors close before the slot returns. The permit owns the budget:
`read_snapshot` returns a `ReportSnapshot` borrowing the caller's connection and dereferencing to
its transaction, so a shared worker cannot sit in its place. The snapshot also pins the COIN-M
money interpretation across all statements and nested queries; an old WAL cannot republish proof
invalidated by a committed replica reset. A reader that finds every slot taken waits up to three
seconds. If one frees, the
open continues. If the wait expires, the open fails as `FailKind::Exhausted`. A wait cancelled
because the request was superseded is `FailKind::Other`, not exhaustion.

`SQLITE_CANTOPEN` is classified as `Exhausted` too, separately from that synthetic budget
timeout. The class is retryable — the descriptor budget, or something else holding the file —
and it is not an empty period and not a damaged replica. The uid-floor probe (`open_readonly`)
and the background integrity scan open a bare read-only connection and do not take a slot.

Which companion databases are attached is a property of the query (`AttachSet`), chosen before
the snapshot because SQLite refuses `ATTACH` inside a transaction. `open_reader()` is
`AttachSet::ALL` (strategies and the valuation cache). Chart trade history never references the
valuation schema and uses `AttachSet::STRATEGIES_ONLY` (`CHART_TRADE_HISTORY_ATTACH`). A missing
strategies file, or a missing or unhealthy valuation cache, attaches nothing for that companion
and the open still returns. When every requested database does attach, one reader holds nine
descriptors for `ALL` and six for strategies only: each database in WAL is the file plus `-wal`
and `-shm`.

On Unix, `startup::open_file_limit::raise_to_hard_limit` runs once after the logger is installed
and before the install's locks, migrations, and database opens. It raises the soft
`RLIMIT_NOFILE` to the hard limit. macOS caps the request at Darwin `OPEN_MAX` (10240), because
`setrlimit` returns `EINVAL` above that even when the hard limit is infinity. A failed raise is
logged and does not stop startup. A `--fixture` run can open the relocated replica during
bootstrap, which is earlier than this raise. Windows has no such limit.

### Station trade tape (`trades.sqlite`)

The tape recorder retains each closed deal through `close + record_tail_ms`: the greatest of
the recording margin, the model's tail pad and the tuner tail floor (default 60 seconds), synced
by the terminal. Catch-up also plans retained deals whose recorded tails are short. It tries
venue REST and daily archives first, then the core archive for tail stretches inside its 48-hour
retention. Two answered, incomplete tail-only passes with successful filing finalise a dead tail;
deferred or failed reads remain retryable, and status counts finalised tails in `tail_final`.
A configured station is the terminal's only tape source, also while it is unreachable; core
archives and venue routes fill missing tape only when no station is set.

An exchange absent from the venue directory is keyed by its exchange key (code + dex) and
market, never its display caption. Its core is the only source of past prints within the
48-hour archive retention, shared by recorder catch-up and trade replay. Coverage beyond
that retention is final and is never retried.

### Stretches of tape as files (`moon_market_record::share`)

One stretch is written as a Moonbot `.bin`, several as a `.zip` of them; both are read back, whoever
made them. Three calls, all of them off the UI thread:

- `save` — the store's prints of a stretch, in coins (`fetch::venue_caps::TickValue` turns the
  contracts some public routes report), with the recorded mark price. A stretch the store does not
  hold whole is named and left out. A `.zip` carries `tapes.json` too, which says what each file is,
  and the candles a run reads around its tapes, once for an exchange.
- `look` — what is inside given files, without writing. A bare `.bin` names neither its exchange nor
  the clock its times are on, so both come as known, guessed or unknown; a file the terminal wrote
  says them itself, in a record after the last field, with a checksum.
- `put` — the only way in. It takes the user's answers, holds every file against the terminal's own
  prints and candles (`share/fit.rs`: a tape on a wrong clock is refused, with the clock that fits),
  weighs what is missing against the room under the store's ceiling, and refuses the whole of it
  rather than let the ceiling drop an older tape. Then a stretch at a time: the parts the store does
  not cover (`TileSource::File`), in one transaction, and the candles it has no row for. Its answer
  lists the stretches as they now stand and holds the store's cleaning off (`TradeCache::hold_cleaning`)
  for as long as it is kept: the collection made of them is saved first, the answer let go of after.

Prints bring candles too (`share/fold.rs`): every five minutes that a day of an archive, or a
terminal's own file, has whole are folded into a kind-5 candle where neither the file nor the store has
one, as the recorder folds the live trades. So in a month of an archive's days each day has the 25
hours before it, and only the first two are left to "Download 5m". A chart cut or saved by Moonbot brings
none: a silence in it may be the bot's own. A day Moonbot converted from an archive names its market as
the exchange does (`BTCUSDT`), not quote first as its other files do.

What a file covers is the stretch it states, or, of a file that states none, from its first print to
the last millisecond before its last, less any silence nobody can vouch for. The five-second buckets
Moonbot folds old prints into are no cover. The layout of a `.bin` is in `share/bin.rs`, that of the
archive in `share/pack.rs`.

### Which prints are worth keeping (`moon-market-record/src/cut`)

`cut::Conditions` says which moments of a market to keep: a shot, a price range, a turnover, a volume
burst, and how much around each. `cut::Cutter` holds a market's prints against them in one pass and
hands over what to store, in pieces of at most an hour. The same cutter serves prints on their way
from an exchange and prints that are stored: it sees the store's own `f32` prices in both, and the
same runs of prints make the same stretches however they are split into chunks.

- It is told where a run begins (`begin`, with the five-minute candles before it, which fill the
  volume windows) and where the prints break off (`end_run`). Nothing is looked for across a break.
- A condition looks back only, and an upper bound on a shot is on the depth reached so far: a shot on
  its way from 2 % to 5 % is a moment of "up to 3 %", and on its way back it is none.
- While a window is not full, a lower bound holds once what is seen reaches it; an upper bound does
  not hold.
- It holds the longest price window's extremes, a day of turnover by the second, and the prints not
  decided on yet: the run-up a moment may reach back to, an hour's piece, and a stretch until it is as
  long as the shortest one asked for. A download with conditions counts a time as read only when the
  run over it has ended.

`cut::FiveFold` folds the same stream into five-minute candles before anything is dropped, by the rules
of `share/fold.rs`.

### Downloading tapes from the exchanges (`moon_core::market::tape_download`)

A job (`db::backtest_downloads`) reads a period of many coins with `fetch::bulk` and fills a collection
of the Backtest page. One thread, `tape-download`, goes by the jobs' file: it works on the first job
that is running and drops the work when it is not running any more. So whoever creates, pauses or stops
a job writes that into the file and calls `TapeDownload::refresh`; the state in the file is the only one
there is. Four coins are read at a time, and one that fails keeps its reason and holds up nobody.

What one coin goes through:

1. **What is held** (`plan.rs`) is not fetched. "Held" is what the store covers, not what a job has read:
   a download with conditions leaves only its cuts. A held stretch shorter than a day does not break a
   plan, for the file around it is fetched anyway.
2. **Proof** (`intake.rs`, `spool.rs`). A file's checksum is known at its end, and a damaged one takes
   back what it gave, so its prints wait in a temporary file until the reader has gone past it. Nothing
   that is in the store ever has to be taken out of it.
3. **The stream** (`flow.rs`). Five-minute candles are folded out of all prints and fill the holes of the
   cache; then everything is stored, or what `cut::Cutter` keeps. A portion's prints are filed first and
   named by the collection right after, and only for that long is the store's cleaning held off.

After the last coin come the candles around (`candles.rs`), by the charts' top-up (`kline_fill`): BTC's
over the period, and the 25 hours before every stretch the collection has of it, whichever go brought it.

- Without conditions a job broken off goes on from the last proved file; where the exchange numbers its
  trades the day before is read once more, for only the next file tells whether it was quiet after its
  last trade. With conditions the coin under way is
  read anew, because a run of the cutter begun in the middle cuts otherwise; a hole that is filled later
  is gone over together with as much around it as the conditions reach (`plan::wanted`).
- Prints are stored as the venue counts them (`TileSource::Venue`); the conditions and the candles go by
  coins. Where contracts are counted and no connected core tells their size, prints are stored without
  candles, and conditions on volume are refused.
- Room is looked at before every file: the store's own ceiling and the disk reserve. Too little pauses
  the job with the reason; an older tape never goes to make room for a download.
- Without a connection it goes on trying, with rests that grow to five minutes, and says so
  (`Stage::Offline`, by `Bulk::trouble` and not by a silence). A coin that fails while others get
  through is given up with the reason.
- In the terminal `backend::tape_download::TapeDownloads` is the owner: an entity of the `Backend`,
  apart from any window. It looks at the snapshot four times a second while a job is set going, and
  tells its observers only when it moved. The status bar reads `OnBar`, which is no entity, for a view
  that reads one while it draws is drawn with its every notify; a group window draws itself once a
  second for its clock, and takes the text then.
- The window (`tapes::download`, one of a kind) belongs to a main window and not to Analytics, so that
  closing Analytics leaves it, and closing it leaves the download. It keeps the snapshot as last told
  and reads no entity while it draws: the page of a new order is not painted for a download beside it.
- The days of an order are days of UTC, by which the archives are cut: a month of the calendar is then
  one file. The coins are the screener's rows of the exchange's connected cores, in the quotes these
  trade in; without a core they are typed, and spelled by `symbol::parse::market_names_for`.
- What an order takes is asked half a second after its last change, and the question before is dropped
  with its answer. Only an answer about the order as it stands holds the button back; until it comes
  the order can be given, for the download looks at the room itself. With conditions the weight is the
  most it can be, so too little room for it is told, and only none at all holds it back.
- The Backtest page (`download::page`) follows the downloads by an observer: only another line under
  the sets (whole per cents) paints it. A coin that is over, or a job that comes to a stand, makes it
  read the list again once it is not being read: at once for the set on the page, unless figures stand
  over it, else by offering a refresh, as it does for trades of the report.
- `cargo run -p moon-core --example tape_download` drives it over a data root of its own.

### What the cleaning of the market stores leaves

Prints (`trades.sqlite`) are kept for years, candles (`klines.sqlite`) by retention: 30 days for
minutes, 15 for both five-minute kinds. The stores spare what is needed themselves, whoever asks them
to delete; `moon_core::market::keep` is where the terminal tells them what that is.

- **A saved collection keeps its prints.** `keep::saved_stretches` names every stretch of every
  collection, and the cache's worker asks it at the moment it deletes: in the start's cleaning
  around report trades, which cuts to the union of both, and under the size ceiling, which walks past
  a collection's rows to the next oldest. With nothing else left the ceiling is not met, and the log
  says so. A list that cannot be read stops the deletion and not the store. The collections are the
  Backtest page's (`db::backtest_sets`).
- **Prints first, their collection a moment later** is an insertion's order, and in between nothing
  claims them. It holds the cleaning off for that time (`TradeCache::hold_cleaning`): taken before the
  insertion asks what is already held, dropped once the collection is saved.
- **Where prints are held, the candles a run over them reads are held too**, whether the tape is
  there for a trade or for a collection: the coin's minutes and five-minute candles, the core's ring
  among them, and BTC's on the same exchange, from 25 hours and 10 minutes before the stretch through
  its end. The prune at the cache's opening asks for the stretches (`keep::TAPES_HELD`) and reads them
  off the prints' own index, with no core connected and past the worker of that file. It runs before
  the same start's cleaning of the prints, so the candles of a tape that goes now go one start later.
  Tapes that cannot be read spare every candle of those kinds in that start.
- **And the prices recorded over them** (`market_prices.sqlite`), which a run takes for the ticker the
  core's stops watch. A terminal's file has no age limit. Deleting its rows would leave the pages
  inside SQLite, so a shortfall on the disk does not evict these prices.

### The space the tapes take, and giving it back

- **`trades.sqlite` gets shorter by what a cleaning deletes from it.** The store's worker makes a new
  file with `auto_vacuum = INCREMENTAL`; one of an older build takes the mode with the next `VACUUM`,
  which is the daily compaction's or a cleaning's own, and the last this file needs. It wants room
  twice the file's size beside the disk reserve; without it the file keeps its length, says so
  (`Figures::gives_back`, `CompactFail::NoRoom`), and writes what comes next into the free place
  inside. On a file in the mode the daily compaction only gives back what is left free, which is
  what the size ceiling let go.
- **A cleaning goes in parts** (`store::trade::trim`): up to 64 MB of rows in one transaction, their
  pages back to the disk in small steps with live reads and writes between them, then the next part.
  SQLite looks for each page along the list of free ones, so gigabytes freed at once would cost their
  square. What is spared is asked for before every part. A stretch somebody files into, or reads
  up to a day of, is judged before that, so a trade that closes during a cleaning finds no tape that is about
  to go, and keeps the one it files. A cleaning cut short leaves a whole store and is finished by the
  next one.
- **What a row weighs is in an index** (`packs_weight`, `spans_weight`: key, bounds, packed bytes,
  prints), which SQLite keeps in step whoever writes, an older build too. The store's own sum at
  every open, the walk of a cleaning and the figures read it and no row. The first open of an older
  file builds it, once, for about what that sum used to cost each time.
- **The figures** (`market::tape_weights`): the whole, each collection and what deleting it would
  free, the report's trades, what is nobody's. A row needed in part is weighed by the share of its
  prints, so the promised bytes are the deleted ones to a per cent or so; the cleaning tells what it
  freed in truth. Up to twelve markets are weighed at a time. A later count weighs only the markets whose tape or
  claims moved. The trades' claims come from the start's own rule
  (`settings/storage/trades_cleanup.rs`).
- **A trade claims by one rule, at the start, in the figures and for the button**
  (`trades_cleanup.rs`): its own windows on the market the live catalog names. Where that names none,
  the core being away or gone from the settings, it claims the same windows on every market it may be
  of: every one whose name begins with the coin's, marks and lots aside and whatever follows, and
  those whose name tells no coin (`@107`). `AC` keeps its minutes on `ACEUSDT` too, and no trade
  loses its own; the rest of such a market is free. The kept one-minute candles look only where the
  spellings lead, and so does the count of deals with tape in the settings.
- **`TapeWeights::clean` judges nothing filed after the figures were counted**, and deletes nothing
  where the trades or the collections cannot be read. The page begins no cleaning while a
  download is under way: every portion of one holds the cleaning off, and would end it on its way.
- **While an older file is rewritten its worker answers nobody**, a quarter of an hour for tens of
  gigabytes. `is_rewriting` tells of it, the Backtest page says it, and the calls that wait for
  the store's answer for minutes, a listing or a download's, wait it out. A chart's short read and
  `sync` keep their own deadlines.

### The order-trace archive (`order_traces.sqlite`)

The core serves traces of closed trades on `request_traces(ReportUID)` from an archive
bounded by retention, and moonproto keeps no cache of its own and explicitly asks the terminal
to keep a durable store keyed by `ReportUID` and to ask only for what is missing
(`docs/reports.md`, "Archived Order Traces"). The file is separate from the replica for the same reason as
`strategies.sqlite`: the replica is rebuilt from the core, and a trace the core has already forgotten no longer
exists anywhere.

- **One writer** (`db::order_traces`, thread `order-traces-db`), three entries from any core's feed:
  the core's reply (`Answer`, empty too — as a row with no lines and a `checked_at_ms`, so the same
  old trade is not asked on every start; an empty reply older than `EMPTY_RECHECK` is again treated as
  unknown), a row close (`RowClosed` — the writer itself decides whether to ask, and
  answers the feed with a list through `AskSink`), catch-up completion (`Backfill` — the writer, through
  the replica reader with `ATTACH`, lists closed rows within `BACKFILL_DEPTH` that have no current
  reply, newest first). `TraceFailed` is never written: that is not "empty".
- **One pace** (`feed/live/trace_backfill.rs`): every `request_traces` of a connection — a window
  request, a just-closed row, a backfill — goes through one queue: no more than `WINDOW` unanswered
  and no more often than one per `MIN_INTERVAL`; a window request goes to the head. Three refusals in a row drop
  the queue — an old core is silent on the command, and moonproto turns each silence into a refusal after
  12 s.
- **One resolver** (`backend/traces.rs`): any consumer — the Trade window, a chart in lines mode
  — hands it a list of `ReportUID` with a ceiling of core requests and reads the row state after
  its own wake channel (`TracesRevision`). The resolver first reads the archive off-thread,
  asks the core for misses, and takes replies directly from the feed drain. Queue eviction and
  connection teardown report a retryable failure for every outstanding window request. A replaced
  feed can no longer deliver these events, so the resolver also checks the source of each request.
  Feed replacement alone cannot confirm a core update.
- **The live chart** — the "Trades: Marks / MBC lines" style (`ChartGraphicsCfg::trade_history_style`,
  per-tab, default per view via ⧉). In lines mode a trade's exit is always a line: from the archive with
  the transfer path when the core supplied it, otherwise a straight line from the report row itself (sell price,
  `SellSetDate` → `CloseDate`, `ReportExit::of_record`); the entry is a line only with its own
  archived Buy line, otherwise it stays an arrow (the report has no entry start); the engine itself ranks
  history trades by how close the close is to the right edge of each pane (`chartdx/archived_lines.rs`,
  `rank_wanted`), the panel hands the first 30 to the resolver (`panels/chart/trace_lines.rs`, no more than once per
  400 ms on a pan) and on its wake builds the map `ReportUID → lines`; the engine's second
  `build_order_geometry` pass puts the `append_archived` store into the same buffers as live orders, with the
  same relaxations as a frozen window (`hide_closed_sell_line` off, closed-trade ceiling off).
- Key `(core_uid, report_uid)`; `0` is a local replica stub and is never a key. The file
  takes part in the uid "floor" (`observed_uid_floor`), like the other stores with `core_uid`.
- Point prices are stored as `f64` (the wire docs forbid a downcast on save); they narrow to the chart's `f32`
  only when building `LineTrace`.

### Terminal-observed exits (`exit_fills.sqlite`)

A separate WAL archive (schema_version 1) stores the terminal's UTC observation time,
quantity and price for each exit piece. A first partial is one observation at first sight.
The key is the core, order UID and opening observation time. A unique value match on coin,
side, entry price and quantity links it to the report's signed `ReportUID`. Restart resumes
only a matching incarnation whose report is still open or whose link is pending. The writer
prunes unlinked orders older than 30 days at startup. A failed insert marks the series
incomplete so the chart uses the report average.

Storage groups these orders with traces for counting and deletion. The two archives have
independent daily `VACUUM INTO` backups with the same seven UTC-noon slots.

### The Backtest page's saved sets (`backtest_sets.sqlite`)

A WAL database of its own (schema_version 1): `sets` holds a name and, for a condition, its rule as
JSON; `stretches` holds what the collections point at, by set, exchange, market and first moment. The
prints and the candles stay once in the common stores. Adding to a collection is a union: what it
holds is not added again, and what overlaps or touches becomes one stretch. A deleted set is hidden
until the next start and can be brought back until then.

Beside them, in tables an older build knows nothing of (so the version stays 1): `cuts` holds the
conditions a collection was cut by and the collection it was cut out of; `downloads` and
`download_markets` (`db::backtest_downloads`) hold what is being downloaded into a collection — the
exchange, the period, the conditions, the state, the place in the queue, and per market the time read
so far and why the rest failed. A job goes with its collection and is paused when that is hidden. A
running job carries the mark of the process that runs it, so after a restart it reads as paused.
`filed` takes a time as read and puts what was kept of it into the collection in one transaction.

What cleans the tapes and the candles must leave alone everything `backtest_sets::stretches()`
answers, each stretch from ten minutes before its start. It errs where the sets cannot be read, and
an error is never "nothing is held". The database is backed up in the seven UTC-noon slots of the
other archives.

### The core's saved trade chart (Moonbot core 7.73 N12)

From 7.73 N12 a core serves each closed deal's saved chart by the report row's signed `ReportUID`
(moonproto `reports().request_chart`, `docs/reports.md` "Saved Trade Chart"). The trade window
asks for it only when its replay left the trade itself without prints — candles, nothing, or
ticks short of the position (on a long position, short of its two ends) — because the core's
ring, the tick tiles, `trades.sqlite` and the venue route did not have them: typically a trade
that closed while the terminal was down on a venue whose public trades do not reach back to it.

- **Gate** (`market/trade_replay/saved_chart.rs`, `feed::report_chart_supported`): only a
  connected core of 7.73 N12 or later that is not Compact is asked; an older core would stay
  silent until moonproto's timeout, and a Compact core saves no chart. Each skip logs
  `report-chart core=… uid=…: not asked (…)`. An old build or Compact is final for the window;
  a core not connected or one whose build has not arrived yet (it is reported after Ready) is
  asked as soon as it can be, from the window's backend observer, and its skip logs at debug. Only a trade window asks, once per window — the
  tuner's pane does not, or walking a deal table would ask for every row.
- **Sections**: trades, plus Last and Mark when the price file holds no lines over the window. Order
  lines come from `request_traces`, mini candles have no renderer, and the average last price
  has no line, so none of them is asked or kept.
- **One thread** (`report-chart`): the answer is a ticket polled with `try_result()` — no event
  wakes anyone — so one thread owns every pending ticket, polling every 100 ms while one is
  pending and blocking otherwise; asks for the same core, `ReportUID` and sections share a
  ticket. One info line per ask and per answer: `report-chart core=… uid=… sections=… ->
  trades=N filed=a..b prices(last=… mark=…)` or `-> err=…`.
- **Filed, not drawn**: the saved trades are filed into the tile store and `trades.sqlite` as
  `Core` tape over exactly their first-to-last stretch (`worker::file_saved_prints`), the
  market's remembered replay answers are dropped, and the window fetches again through its
  ordinary request — so a reopen finds the prints held and asks nothing. The Last and Mark lines
  are laid as `StoredPriceLines` where the price file holds nothing and live only in that
  window: they are not written to `market_prices.sqlite`, whose bid/ask feed the tuner.
- **Failures** each leave one line under the window's chart (`trade_window.saved_chart.*`) and a
  log line. None is remembered and none is retried on its own; reopening the window asks again,
  as does the Retry an empty or failed replay offers (a drawn chart offers none). No answer is
  kept either: a reopen whose replay still lacks the prints — after a Storage trim, or on a core
  whose replaced report database reissued the `ReportUID` — asks the core again.

### Market-list prices around trades (`market_prices.sqlite`)

The core's market list (`UpdateMarketsList`, about every two seconds) carries per market the bid,
the ask, the mark price with a flag saying the core has one, and funding. The client keeps only the
latest list, so a closed trade's mark exists nowhere unless it was held when the trade ran.
`market::price_recorder` holds it, on the terminal and on an `Account` station alike (a `Reports`
station builds its clients without the periodic list and records nothing).

- **One source per exchange and account currency** (`source.rs`): the first core whose list
  arrives owns its exchange and currency group while its lists keep coming; one silent for five
  seconds is replaced by the next core of that group that delivers. A Compact owner (a core in
  extreme RAM savings mode, which lists only its whitelisted markets) yields at once to a core of
  the group that is not Compact, and a Compact core never takes the group from a live owner that
  is not; the feed reports each core's mode to the recorder before the station's event filter.
  The tape recorder prefers a core that is not Compact the same way; on an exchange of Compact
  cores alone it takes each pair from a core that loads it (`tape_recorder/route.rs`). The primary currency keeps the
  exchange's legacy storage key; another currency's group stores under `exchange|CURRENCY`.
  The rows are read on the feed thread right after the list was applied, before the station's
  event filter, from `MarketHandle::price` alone. Only markets with a mark are kept.
- **A ring per market** (`ring.rs`): changes only, cut by time at the tape margin (at most ten
  minutes) plus a minute. Whether lists were arriving is kept per exchange and currency group: a run of lists
  vouches for eight seconds past its last one, and a later list starts a new run.
- **Windows like the tape's** (`plan.rs`): entry − margin through exit + the tape's tail; a long
  position as its two ends. Trades of one market from any core share one key, and ground a done
  key filed is not filed again by the next trade.
- **Segments** (`store.rs`, `codec.rs`): one row per stretch the lists vouch for, flushed every
  30 seconds; a gap ends a segment, and the file holds nothing across it. Values are `f64` as sent.
  A station drops what is past its tape's age. Emulator trades are recorded only while
  the tape records them. When the emulator or tuner-only switch narrows, the station's tape
  retention hands its keep map to the recorder on every whole pass, and the price history of the trades the tape
  drops goes too.
  `price_recorder::read` returns the unbroken stretches of one market over a time range.
- **Drawn in the trade window** (`lines.rs`, `source/replay_prices.rs`): every trade-window fetch
  reads the file for its market and window in the background (`load_lines`) and turns each stretch
  into the Last line — the bid/ask midpoint, as the core draws it — and the Mark line. Each replay
  read lays them over the provider's rings (`overlay_stored_price_lines`): inside a recorded
  stretch the file replaces the ring points, held from edge to edge; outside every stretch the
  rings keep the say. A stretch is an island: where the point beside its edge lies more than 10 s
  away, a gap point (`PricePoint::gap`, price `-1`) goes between them, M4 decimation keeps it, and
  the price-line shader of every GPU backend skips a segment that ends on one — so hours nobody
  recorded are not bridged by a straight line. When the station's pull below files something, it
  wakes the open trade windows (`PriceImports`), and each reads its stretch again without first
  blanking what it draws.
- **From the station** (`remote.rs`, `backend/station/prices_pull.rs`): the terminal records only
  while it runs, so once per run, a minute and a half after start, it asks its station what it
  holds — as far back as its tape settings keep it (`prices.index`, paged) — subtracts what its own file holds, and fetches
  the rest (`prices.fetch`, paged like `tape.fetch`): each station segment cut to the stretch,
  opening with the state in force there. Ground younger than the recorder's ring plus a flush is
  left for the next run — but per group never earlier than the first list that group recorded
  in this run, so a run younger than that edge still pulls a trade closed just before it started.
  A piece is filed only where the file holds nothing of its stretch, so
  the terminal's own recording is never replaced. Only a station whose status carries
  `prices_pull` is asked; an older one would refuse the requests unparsed.

## USDT valuation: two modes

Report and Analytics can show quoted money in USDT in two ways. The mode is one for the whole
application (`SettingsFile.report_valuation_mode`, read through `Backend::valuation_mode`), because
two windows on different modes would show the same period as two equally "true"
totals.

The selector lives in **Settings, the General tab**, not on the Report and Analytics panels: the default
value answers "what was the trade worth when it closed", and that is the right question
for almost everyone — an expert setting does not belong on the working toolbar. Saving calls
`Backend::apply_valuation_mode`: it raises the worker demand flag and publishes `report_revision`.
The publish is mandatory — a mode change moves no row, so no generation would shift
by itself, and open windows would keep drawing the old numbers under the new label.

- **At trade time** (the default) — `valuation.sqlite`. First the close of the trade's fully
  closed minute is used. If that candle is missing, the resolver with no fixed time limit looks for
  the first later closed candle and takes its open. This is historical P&L.
- **Current rate** — `db::valuation::current`, an in-memory snapshot "currency ordinal → USDT price".
  **Never persisted**: `ALGORITHM_VERSION` is in both cache primary keys, so the modes cannot share a
  row, and a saved "current" rate after restart is a stale
  rate under a fresh label.

The historical resolver tries direct and inverse Binance, Bybit and Hyperliquid spot markets. Indexes
of the Hyperliquid spot universe come from `spotMeta`, they are not baked into the code. If there is no direct market,
a deterministic two-market route through any known `QuoteCurrency` is allowed; both of its
legs must have a candle of the same minute. Therefore, for example, `USDH -> USDC -> USDT` does not
add prices from different moments. `rates` stores separately the trade minute, the actual minute,
price basis and both legs; the full source and the delay are available in the Report column tooltip.

Hyperliquid legs are allow-listed to tokens that genuinely are that asset there (USDC, USDE, USDH):
Hyperliquid spot token names are permissionless, so a token named RUB is unrelated to the ruble. A
quote with no Binance or Bybit route (for example RUB today) stays honestly unvalued. Once the search
has covered an hour after the trade minute, a no-route search backs off 5 -> 10 -> 20 -> 40 -> 60
minutes (capped), while outage retries and fresh minutes stay at 5 minutes; on upgrade a one-time
purge (`PRAGMA user_version` 1) drops cached rates priced through a Hyperliquid ticker collision together with
their trade values, which startup reconciliation then revalues.

Transport timeouts and temporary service failures permit another provider to supply the requested
closed candle; malformed responses remain data errors. Successful fallback valuations retain their
actual provider and market. If no fallback resolves the request, it remains retryable rather than
being classified as a missing candle. Outage retry records do not advance the proven-empty horizon:
the original minute must be retried. Historical batches defer failed currency keys durably while
applying independent ready rows; outbox acknowledgements follow processing or durable deferral.

The Profit Monitor reads native currency partitions in the same snapshot as its coverage decision.
When the full scope cannot be converted, its core/exchange tables remain visible in separate currency
sections. Each section has its own monetary subtotal; the footer never adds unlike currencies.
Unknown denominations retain their core identities and counts but publish no monetary amount.

A missing candle up to the current closed horizon is not a final "rate unavailable".
`rate_searches` stores the reached horizon and the wall-clock time of the next attempt; the row stays
pending, survives a restart and is retried without a hot loop. Changing `ALGORITHM_VERSION` invalidates the
old valuations. Recovery discards a damaged valuation cache, starting with its main file so any
interruption leaves recognizable orphaned sidecars. The worker rebuilds it from the report rows.
Report replicas have their own recovery protocol and are never discarded along with this cache.

Both branches build the same `CoverageSql` through `valuation::projection(mode, attached, ...)`, so
Report per-column values, the totals row, export, the Analytics summary, calendar, groups and
tuner are converted by one rule. Rates go into SQL as literals, not placeholders:
the ready string is reused as a FROM fragment by callers that bind only their
date range.

Known limits of the current-rate mode are documented properties, not bugs; both are named in the hint
under the selector (`general.valuation_mode_hint`):

- Rates are taken from **Binance/Bybit spot**, not from the exchange where the trade was made.
- **The tuner is re-valued too.** Thresholds are fitted against re-valued history, so what is optimized
  is not what actually happened. This is a conscious user choice, not an oversight.
- A currency without a fresh rate is not converted at all: after `FRESHNESS_MS` (10 minutes) the rate stops
  counting as current, and the total honestly splits by currency — the same as under incomplete historical
  coverage. A currency whose every route is permanently missing is `unavailable`; a currency
  that simply has not been queried yet is "in progress".

The worker updates the snapshot with stage `ValuationStage::CurrentRates`, **one currency per cycle turn**
(a cold pass over a currency costs up to four sequential 15 s routes) and **only while
`ValuationHandle::set_current_wanted(true)`** — with the mode off, not a single request goes to the network.
It is published through `generation`/`commit_dirty` (data), not through `status_revision`
(health): the health counter is deliberately not a reason to re-query.

A publish is expensive for the user: on a generation shift every open Report and Analytics window
does a full re-query and rebuilds the tree. Therefore the update sits on two limiters —
`CURRENT_REFRESH_MINUTES` (5, half the freshness window, so one failed pass cannot
let a rate go stale) and `CurrentRateState::renders_differently`: the snapshot is always saved (freshness
is computed from it), and the generation moves only if the price, its origin, or the set of
unavailable currencies changed. `fetched_at_ms` is deliberately not in the comparison — it moves every pass and
lands in no on-screen figure, so a dollar-pegged quote costs not a single
re-query. Expiry is still visible as a smaller set of rates, so the cut-off
still reaches the screen in time.

## Replacing a core's connection key

The terminal makes the new key itself (`config::replacement_for`): the same address, port and
transport mode as the present package, so only the key differs. The core never confirms a change, so
the outcome is decided by connecting. Meanwhile `ServerConfig::key` stays the last CONFIRMED key and
`ServerConfig::replacement_key` sits beside it, both in `servers.enc` only. A terminal that does not
know the second field still reads the core and its confirmed key.

- **Storing comes first.** The pair is on disk before anything is sent. `ServerEntry::of` is the one
  constructor behind every write of `servers.enc`, and a Settings draft never owns an open change:
  Save takes it from the saved config (`backend::key_change::keep_open_changes`).
- **The session picks the key to dial** (`session/key_dial.rs`): the replacement while one is stored,
  unless `dial_confirmed_key` says otherwise. So a restarted terminal tries the likelier key first.
- **`backend::key_change` drives it** on a connected core: ask (`CoreCmd::ChangeConnectionKey`), and
  keep the connection that carried the request. Still up after the request had its time, it means the
  core kept its key. Once it drops, the two keys are dialed in turn until one reaches Ready, and that
  one becomes the row's only key. While neither answers, both stay and the turns go on.
- **A core switched off here waits with both keys.** Its turn starts over when it is dialed again; only
  an outcome already proven is still saved meanwhile.
- **A change does not start under a move or an update of the core** (`key_change_engaged`): a move
  carries the key it started with, and an update reads the dropped link as the core leaving.
- The core keeps a connection key per exchange, so a change concerns the exchange selected at the time.

## Cores on this computer

`moon_core::local_core` installs a Moonbot console core on this computer as a service of the system,
and starts, stops and removes it; `backend/local_core.rs` runs that for the connect wizard, the
core's card in Settings and the tray. Each new install or move starts on stable. The wizard keeps
the choice only for that attempt. Linux fetches the selected package on the destination machine.
Windows resolves the test ZIP name from the publisher's manifest before the usual signed install.
For development, `MOON_LOCAL_CORE_PACKAGE` can replace the stable Windows ZIP. There is no core for macOS.

- **A core lives with the computer, not with the terminal.** It starts with the computer, and the
  terminal never stops it on its own: not at its close, not at the tray's "Quit", not at an update's
  restart, not when the session ends, not when a row stops leading to it. Only the user's Stop or
  Delete does, and there is no setting for it. On Windows the terminal's start only finds the
  installed cores (`Backend::local_cores_open`) and starts none, since a start asks for an
  administrator: one the user stopped stays stopped until they start it or the computer restarts.
  On Linux it also starts the cores its rows lead to, as before, which needs no password; a core an
  older terminal left not starting with the computer runs again this way.
- **Windows: Moonbot's own installer.** The wizard downloads Moonbot's full package over https,
  computes its SHA-256, takes `CoreSetup.exe` out of it and runs it only when its Authenticode
  signature is valid and Moonbot's (`local_core/trust.rs`, `local_core/sys.rs`). It runs it as the user, with absolute
  paths — `CoreSetup.exe --install <port> "<zip>" <sha256> ["<demo settings>"]` — and the installer
  asks Windows for the administrator itself, checks the archive by that SHA-256 again, and makes the
  service `MoonBotCore-<port>` (starting with the computer, as the system) in
  `%ProgramFiles%\MoonBotCore-<port>`, where only administrators may write. Its exit code is worded
  for the user (`local_core::Error::Setup`); a refused prompt is never asked again by itself. A demo
  install hands it the Linux wizard's demo settings (`moon_remote::core_new::DEMO_SETTINGS`). Nothing
  of the terminal ever runs elevated.
- **Windows: the wizard's steps go over the core's pipe.** The exchange, its connection key and the
  user's keys are the server wizard's own steps (`backend/core_new/worker.rs`) over
  `moon_remote::core_new::Channel`: `mb` over SSH on a server, the named pipe
  `\\.\pipe\MoonBot-<PID>` here (`local_core/pipe.rs`), with the server wizard's screens. The pipe
  is opened only to the process the service manager names, and nothing is written into it before
  `GetNamedPipeServerProcessId` confirms that process serves it; one connection a command, every
  wait bounded. The core opens it to the user who ran the installer alone. A service whose row was
  deleted cannot prove through that pipe which build it runs. If its demo mode matches, the user
  can resume setup explicitly or install the chosen package separately on a free port.
- **Windows: one prompt per change.** The status is the service manager's, read without a prompt.
  Start, Stop and the end of the start with the computer run `sc.exe` through the system's prompt;
  Delete runs PowerShell the same way, which stops the service, waits for it, deletes it and removes
  its folder with `rd`. The only text of the terminal's in those command lines is the port. A Windows
  core's port is its service's name and cannot move.
- **Linux: the server's install, run here.** The server's script (`moon-remote/remote/
  moonbot-move.sh`, step `install-fresh` with `local`: no ufw opening, no swap, no change to the
  network setup) runs as root through
  one `pkexec` prompt, so the core has the server's `moonbot@<folder>.service`, `mb`, its updates and
  its MoonProto restart. The same run writes a polkit rule that lets the installing user start and
  stop that one unit without a password. A new key, the end of the start with the computer and the
  deletion prompt again: systemd's unit-file actions carry no unit name for a rule to match. The
  core's folder is root's (`/root/mbcore`), so the terminal records each core it installed (folder
  and port) in `~/.local/share/MoonTerminal/cores`. The core needs x86-64, glibc 2.38 or newer,
  systemd and `pkexec`: elsewhere the card stays, cannot be picked and says why
  (`local_core::unfit`), before anything is downloaded. A core that does not stop is never ended by
  force by the terminal; the unit's own `TimeoutStopSec=120` ends it, as on a server.
- **Which row is such a core** is read, not stored: the row is reached at this computer's own
  address and at the port of a core installed here. A Moonbot Classic of the user's own is never
  among them, so it is never started, stopped or deleted; on Windows every `MoonBotCore-<port>`
  service is, whoever ran Moonbot's installer for it.
- **The row and the key.** On Linux the install hands back the core's key and the row is saved
  before the core starts; when another program has the core's port, the core is stopped, moved to a
  free port (behind the administrator's prompt), and started after the row took the key. On Windows
  the row is added when the core hands out its key over the pipe, as on a server.
- **A restart** goes through `panels/core_status/restart.rs`, the one place that restarts cores;
  `Backend::local_core_restart_here` decides whether a core of this computer is restarted there or by
  MoonProto. On Linux it is a stop and a start of its service; on Windows a connected core gets
  MoonProto's restart and one that is not connected the pipe's, neither asking for an administrator.
- **A row may leave its core**: another key or address, the row or its group deleted. Nothing happens
  to the core: it runs on, as a server's core does. `sessions_reconcile` is the one door all such
  changes come through, and it tells the tray.
- **A core moved to a server** no longer starts with the computer (`LocalCore::keep_down`, one
  prompt): its copy there trades on the same account. A refusal is told, with the core's folder.
- **The tray icon** (`window/tray.rs`, MoonUI's `App::set_tray_icon`) is there whenever the settings
  lead to a core on this computer, and nowhere else. Its hover text names each core with its card's
  words for what it does; its menu opens the terminal, starts or stops each core (either opens the
  terminal: a stop asks the card's question first, a failed start is told there) and quits. Closing
  the terminal — the last main window, or the wizard's close — goes into the tray instead of
  quitting when a core is up and `App::is_tray_icon_visible` says the desktop shows the icon (stock
  GNOME without the AppIndicator extension does not): every window closes the way a Settings rebuild
  closes them, the application stays under `QuitMode::Explicit` with its sessions, and nothing is
  asked or stopped. The icon, its "Open" or a second launch reopens the main windows where they
  were; its "Quit" is `quit_confirm::quit`. In every other case the close quits as it does without a
  core. The icon follows `LocalCores::revision` (moved by every core action and every row change)
  through a backend observer, asks the system at once when it moves and every 5 s off the main
  thread while a core is installed; it goes to the platform only when it changed and notifies no
  view.
- A bench, a scripted run, a capture build and the AI client modes never start or stop a core, and
  have no tray icon.
- The card reads the core's state from the system every two seconds while it is shown, and the tray
  every five seconds while a core is installed; nothing is read otherwise.

## Settings and strategy backups (`backups/`)

`moon_core::backup_store` is the single internal owner of the file lifecycle of both snapshot kinds:
it checks the root, issues unique `.incoming-*` directories, atomically publishes a ready directory
and deletes the old one only after checking the full file set. Domain modules do not duplicate this
logic: they specify contents, the full name grammar and their own retention policy.

`backups` (`moon-core/src/backups.rs`) is one wall-clock coordinator for both domains. It is pinned
to 12:00 UTC, on a normal start immediately catches up the last noon slot that has arrived, and then each
time recomputes the delay until the next noon. Settings and strategies run in separate
job threads: a long SQLite copy or a retry after an error does not delay the second domain. FireTest
does not start the coordinator.

`config::backup` (`moon-core/src/config/backup.rs`) puts into
`<data_dir>/backups/settings/<UTC timestamp>/` copies of two irrecoverable files — `servers.enc`
(API keys) and `cfg/settings.toml` (groups, core checkboxes, the uid counter). The Save button no longer
creates a snapshot: all ordinary writes use `AppConfig::save()`, and the coordinator creates at most one
canonical copy per UTC-noon period. Both config writes and both copy operations are guarded by
one pair-lock, so a snapshot does not mix file generations. A schema migration before overwrite
uses that same arrived day slot as a safety barrier, not a separate snapshot series. Old
snapshots of previous versions sitting directly in `backups/` stay put: the application neither moves nor deletes them.
Before the first of the two replacements `save()` plants `.config-pair-pending` and clears the marker only after
the second; an incomplete pair does not enter the backup, and the next ordinary start re-saves the in-memory
config as a whole. Besides the process-lock, the snapshot re-reads both sources after assembly:
this detects a replacement from a second terminal instance and leaves the slot for a retry instead of a mixed copy.

`strat_db::backup` stores consistent SQLite copies in
`<data_dir>/backups/strategies/<UTC timestamp>/strategies.sqlite`. At startup and at each UTC noon,
the daily job checks for a committed strategy row. A missing or empty database skips that slot.
A single core's data is enough, even when another core is offline. Each full set remains atomic.
The feed advances its delivery cursor only on
confirmation of a successful SQLite commit from the writer: an overflowed queue or a write error leaves
the same set for a one-second retry even without a new MoonProto event. After a temporary read or copy
error the backup job retries in five minutes. The manual button on the
Storage tab uses the same atomic mechanism, but always creates a separate snapshot and does not replace
the mandatory noon one.

Both domains keep all manual and scheduled snapshots of the last seven UTC-noon periods. Old
`data/strategies-backup-*.sqlite` files and former root settings snapshots stay untouched.

What is easy to break unnoticed:

- **The directory name `YYYYMMDD-HHMMSS` (UTC) is a contract, not decoration.** A colon is forbidden in
  Windows file names, and the fixed width gives "lexicographic order = chronological",
  which is what old-copy pruning rests on. Sorting by mtime does NOT work: a file copy and
  cloud sync rewrite it. The stamp is built by `util::time::utc_stamp_compact` — from date parts,
  not by slicing a ready-made string, because `{y:04}` sets a MINIMUM width.
- **A snapshot is published whole.** Files are assembled in a `.incoming-*` directory, which is deliberately not
  recognized, and only then the whole non-empty directory is published with one `fs::rename`.
  A scheduled snapshot has the canonical noon-slot name: if two terminal instances
  assembled it at the same time, the finished winner is a shared success, not an error of the second.
- **Cleanup must not be able to delete someone else's files.** A symlink root is skipped, the child's type is taken
  via `DirEntry::file_type` (does not follow links), only expected file names are deleted,
  and the directory itself is removed with a NON-recursive `remove_dir` — so a foreign file inside a snapshot
  preserves both itself and the snapshot.
- **`backups/` is NOT in any of the `paths.rs` migration lists.** Both migrations work
  through `fs::copy`/`fs::rename` and do not recurse into directories, but they also do not refuse them: a
  directory name on the list would silently haul the whole snapshot tree to where `backups_dir()` does not look.
  Precedent — `logs/`, which is absent there for the same reason. Closed by a test.
- **An unreadable `settings.toml` is NOT overwritten.** `toml_io::ConfigLoad` distinguishes "file is missing"
  from "file failed to read"; in the second case automatic re-save under an outdated
  schema version is cancelled. Otherwise a temporary read error (permissions, a share, an unloaded cloud
  placeholder) would become an irreversible replacement of the live config with defaults.

## Telegram: its own thread, chat pairing, and the one-shot tunnel

`moon-core/src/telegram/` is a UI-agnostic agent: its own bot and Mini App. There is no async runtime,
HTTP is synchronous `ureq`, `getUpdates` holds the socket for up to 25 s, so the transport lives in its own
threads, in the same shape as `crowd/`. **An empty token is a hard off-switch: `TelegramService::start`
returns `None` before a channel, thread, path, listener, or helper process.**

- **Two threads.** `telegram-bot` blocking-polls `getUpdates`. `telegram-miniapp-owner`
  separately holds the loopback server and the tunnel, otherwise one delayed poll would block HTTP.
  The host talks only through typed `Work` / `Response` channels: `moon_tg::tick` drains them on
  the host's owner loop — in the terminal the Backend's 100 ms loop (`Backend::tick_telegram`).
  A third thread, `telegram-notify`, drains the notification outbox; see below.
- **Notification sender.** `moon-tg`'s notify tick appends closed-trade and core-down HTML to
  the `NotifyStore` outbox in the same atomic save as the announce-once
  ledger. `moon-core`'s `telegram-notify` thread owns its own Bot API client and deletes a row
  only after Telegram accepts it, pacing each chat at one message per second. A timeout is
  retried, so a rare duplicate is possible. A body over the 4096 UTF-16 limit is not queued.
  Switches live on the Mini App settings tab and are off until that chat saves them. See
  [Notifications](TELEGRAM_REPORTS.md#notifications).
- **The token lives in a `Secret` inside `servers.enc`, not in `settings.toml`.** `TelegramConfig`
  is serialized only into the encrypted aggregate; `Secret` in `Debug` is `Secret(***)`, `ApiError` carries
  neither the token nor the Bot API URL. Settings masks the field and hashes only the token's emptiness.
- **The trust boundary is chat pairing.** The bot name from `getMe` is public. Commands are accepted only from
  a chat id in `authorized_chat_ids` after `/pair`. The pairing code is six characters, 10 minutes, one
  shot, memory-only. An unpaired correspondent gets a flat `telegram.refusal` ("Access
  denied.") — with no hint that a terminal sits behind the bot. `/pair` and `/miniapp` are only from a
  private chat.
- **Mini App from the loop to the outside through a quick-tunnel.** `MiniAppServer` binds on `127.0.0.1:0`;
  `cloudflared` (verified-download via the self-updater path, SHA-256) raises a tunnel to that
  port. The only authenticated request is `POST /api/session`: HMAC `initData`, then
  `authorize_paired_identity`, then a live re-check of `mini_app_enabled` and chat membership in
  `moon_tg` (`dispatch.rs:mini_request`). Authenticity of a Telegram launch is not terminal authorization.
- **Native Mini App menu follows the tunnel.** The Mini App owner publishes the latest URL and
  localized label; the bot worker reconciles per-chat `setChatMenuButton` between long polls.
  Only paired private chats receive a web-app menu. Disabled, unavailable, or revoked targets
  revert to commands; failed writes remain pending with a cooldown. Updates can wait for the
  current long poll (normally up to 25 seconds). Shutdown makes no uncancellable cleanup calls:
  Telegram may retain the last menu until the next service start reconciles it. The `/miniapp`
  inline launcher remains available and uses the current `MiniAppStatus::Tunneling` URL.
  Pairing reset retains cleanup-only chat IDs across same-token service restarts for the lifetime
  of the desktop process; token changes discard them. Those IDs never grant app authorization.
- **Bot navigation.** Pairing and `/help` install the reply keyboard (foldable, not persistent); `/start` sends a localized welcome carrying that keyboard, followed by an inline report.
  Reply buttons own global period selection and Help. Inline report buttons own exchange
  drill-down, core/day views, back and paging; periods are not duplicated. A repeated reply-keyboard
  period request fetches fresh data. The complete-scope Total row follows the main table rows;
  calculation explanations are in Help, not an additional report disclosure. Emoji-decorated
  aliases and older plain labels are matched exactly in every `Language::ALL` code. Identity checks precede both
  welcome and report delivery. Reports always carry inline markup from the first send: Telegram
  disallows editing messages with a reply keyboard. The temporary removal/deletion flow is gone.
  The native menu and `/miniapp` retain the independent Mini App launcher.
- **Chat cleanup continuity.** Per-bot chat-history metadata records the permanent reply-menu
  message separately from disposable rich answers and their original Telegram send timestamps.
  The bot ID comes from `getMe`; metadata never authorizes a chat or stores credentials.
  Atomic publication precedes deletion. Restart restores tracking without another menu notice;
  answers near or beyond 48 hours are skipped, and absent/undeletable cleanup targets do not
  change transport health. Callback edits keep the original send time.
- **Chat reports without Mini App.** `/report`, `/today`, `/hour`, `/yesterday`, `/month`,
  `/lastmonth`, and `/daily` read closed real trades from permitted cores in local history. Custom
  `/report YYYY-MM-DD YYYY-MM-DD` and `/daily` ranges include both dates and allow at most 366
  days. `moon-tg/src/report/` reads on the host's background worker, a pinned SQLite snapshot,
  `ReportAxis::load`, `query_totals`, and historical valuation; read failures never become zero.
  Core groups use `CoreOrder`; the view by core lists its cores under the saved core groups with a
  caption and a subtotal each, by the Profit Monitor's rules (`report/sections.rs`). Three views: by exchange (the default), by core, and by group, one summary row per saved core group with overlapping membership kept. A view picked under a report is saved for that chat in the `NotifyStore` file and also shapes its scheduled reports; the bot-wide `report_view` is only the fallback, and a failed save refuses the switch (`report/mod.rs:chat_request`). Every view lists all active groups in one message while it fits the
  rich-message caps; an oversized one pages with the largest fitting rung of a fixed ladder
  (`report/paging.rs`), with the complete-scope total on every page.
  Exchange groups use canonical venue identity and support scoped drill-down; empty scoped membership
  uses the no-match sentinel. An exchange drill-down opens a summary (cores, active cores, win rate, up to three
  best and three worst cores, a subtotal per saved group) whose core pages list active cores
  only; a core without a comparable profit (USDT, or one native currency shared by
  every active core) is listed but never ranked (`report/drill.rs`). Groups without trades are removed before paging; zero-profit trades stay.
  Native subtotals remain available when USDT conversion is incomplete. Rich HTML reports use
  `sendRichMessage`; private sender-matched callbacks edit the originating message and recheck
  saved authorization. Paging/view changes retain UTC bounds; a new reply-keyboard request resolves its preset again.
  The display zone follows the terminal clock. One pending report survives service replacement,
  preventing overlapping reads; a report response has a bounded 120-second wait with failure
  feedback. Unchanged edits are normal no-ops. See [chat report usage](TELEGRAM_REPORTS.md).
- **Per-chat access.** Encrypted `TelegramConfig` stores one owner and named viewer profiles with
  explicit stable core uids. Legacy files resolve their first paired chat as owner; every other
  chat defaults to no data access. The owner sees all history; viewers' core rows, exchange and
  daily groups, and totals all intersect the same saved uid set before SQL aggregation. Empty
  intersections use the no-match sentinel, never the query API's empty-list/all-cores shortcut.
  Report completion rechecks the permission snapshot. Saved role or grant changes synchronously
  revoke old service liveness before retiring the worker, cancelling queued deliveries and retries.
  Settings edits remain a draft until Save; archived candidates load asynchronously from history
  independently of checkbox selection. Read-only viewers gain no core-control authority.
- **The Mini App page: native ES modules, layered, themed from Rust.** The page is served from
  `moon-core/src/telegram/web/` with no bundler: `index.html`, one module script `js/app.js`, the
  stylesheets under `css/`, every file embedded by the table in `web/assets.rs` and served under its
  own path behind one versioned prefix `/v/<hash>` (`text/javascript` for modules); `/` fills in
  the labels, that prefix (`__ASSET_BASE__`) and a `<link rel="modulepreload">` per module, so the
  WebView fetches the whole graph at once.
  - **Caching.** `/` is `no-store`, like the API: it carries the labels and names the prefix. Every
    file under the prefix is `max-age=31536000, immutable`. The hash is a SHA-256 over every served
    path and body, `/theme.css` included (`assets::base`), so any changed byte moves the whole page
    to a new prefix and the host answers no other one (`404`): a page never mixes two builds'
    modules, and a reopened WebView asks for `/` alone and takes the ~100 files from its HTTP cache
    without revalidating each. Measured on 2026-12-10 through a real quick tunnel with 150 ms /
    4 Mbit/s emulated on top: a repeat open fell from 98 requests and ~900 ms to 1 request and
    ~210 ms. ETag/`304` was rejected: it keeps the 98 round trips, and Cloudflare weakens a strong
    ETag when it compresses, so a strict match never hits. A quick tunnel's address changes with
    every start, and the WebView's cache with it: the first open after a start is always cold.
  - **Where code goes.** `js/core/` — the API client (one FIFO queue, retries, intent ids), the
    Telegram session, labels (`tr`/`trf`), formatting, storage, haptics, the tab data cache, the
    shown tab and the bare DOM helpers (`el`, `clear`); no components and no tab knowledge. `js/ui/` — one component per module
    (button, chip, toggle, slider, sheet, toast, pane states, grouped lists, the header line, the
    command line, money figures). `js/chart/` — the canvas `TickChart` (its prototype gathered from
    `view`, `gestures`, `levels`, `history`, `draw`, `book`), the market view (`coin-view`), the
    live stream and the data merges. `js/trade/` — the chart's preferences, market state, the
    write flow (`order.js`: once, with an intent; a lost write is checked, never resent), presets,
    the per-order stop, the scale and the trade bar. `js/tabs/` — one module per tab, the Chart
    tab as a folder (`tab`, `stage`, `drawer`, `detects`, `picker`), the deal sheets, and the
    shell (`shell.js`: selection, reads and polls, Back, the session). `js/app.js` only wires.
  - **The dependency rule.** A module imports only from its own layer or a lower one —
    core < ui < chart < trade < tabs < app — and the graph has no cycle. Where a lower module must
    reach a higher one it exposes a hook the higher one installs at startup: the shell's
    `defineTab` (a tab's read path, poll pace, paint and guards), `onTabChange`,
    `onPageVisibility` and `addBackStop`; `ui/sheet`'s `onSheetReset`/`onSheetToggle`;
    `trade/order`'s `setOrderView`; `trade/bar`'s `setTradeBarHost`; `tabs/market-link`'s
    `setMarketOpener`; `ui/state`'s `setRetry`. `app.js` makes these calls in one visible list,
    the Chart tab's three in its `initChartTab`, which `app.js` calls. A module's state is
    written only by that module: others read it through the live binding and change it through the
    owner's functions. Every module opens with a header: what it owns, what it exports, what it
    must not do.
  - **Theme tokens from Rust.** `/theme.css` (`theme.rs`) renders the terminal's line colours and
    pens and the grid's brightness from `OrdersStyleSet`/`ChartThemeSet` defaults. Every other
    colour, the type scale (three steps — `--fs-caption`, `--fs-body`, `--fs-title` — plus named
    sizes) and the spacing scale (`--sp-N` = N x 4 px) live in `css/tokens.css`; the other
    stylesheets and the modules read only variables. The stylesheets load in cascade order, the
    order `ASSETS` and `index.html` list them; a rule moves to another sheet only if no earlier
    rule it could meet changes order.
  - **Window and scale.** Telegram owns the window. The header offers fullscreen on clients
    that support entry and exit. It follows the host's confirmed state, including native exits.
    Reads continue automatically in either mode, with pull-to-refresh on lists and retry in
    the pane if a read fails.
    Settings → Scale defaults to Auto. Its CSS breakpoints use both viewport dimensions to
    grow from 0.92 on a phone to 1.3 on larger windows while keeping room for the plot on short
    ones.
    Small, Medium and Large stay at 0.875, 1 and 1.15 at every window size. The choice lives
    in Telegram DeviceStorage and a localStorage copy for first paint. Resizing never writes it.
    `js/core/scale.js` reflects the choice on `<html>` and reads `--ui-scale` for JS layout.
    Type, spacing, tap targets, radii and dense rows use their base times that factor. Use
    `calc(N * var(--px))` for a one-off size. A target is at least `--tap-min`: 44 px under a
    finger, 34 px with a mouse (`hover` and a `fine` pointer), and `tapMin()` gives scripts the
    same number. A ticker in a deal or order row is as low as its text line, and its `::after`
    carries the rest of the target inside the row. Strokes, hairlines, pill radii and breakpoints stay
    in px. Six navigation cells keep their original label and pill widths on phones.
    Auto also scales `--chart-fs-*` in the canvas. The axis measures the actual prices, tags
    share the available row height, and the time strip and volume band keep their geometry.
  - **Checked by** `web/assets/tests.rs` (every file served, no module nothing imports, imports
    resolve, layers point down, no cycle, links in cascade order, every CSS variable read is
    declared, no colour or raw size outside the tokens, only named exceptions to scaling), `web/theme/tests.rs` (the theme against
    the defaults, and the preview's copy `tools/miniapp_preview/theme.snapshot.css`) and the
    preview, which serves exactly the host's table and fails when a served file is never fetched.
- **Mini App.** Paired chats open reports, cores (balances included), orders, trades, strategies,
  detects, and settings. `POST /api/detects` returns the cards the terminal's Detects feed would
  show at that moment — each visible core's detect ring through `moon_app::detects`
  (`newest_per_market`, then `feed_admits`), newest first, at most `moon_app::detects::FEED_SEATS`
  of them, the panel's own seat count — and a card's market opens the live coin chart
  (`POST /api/coin/ticks`), which takes any market of a visible core. A station reads detects
  only while it serves the Mini App or an AI interface (`market_detects`) reads them
  (`moon-station/src/cores.rs`, `Station::reads_detects`, `DETECTS_FEED`); figure-alert
  firings arrive as detects, so chart alerts stay off.
  Known differences from the desktop panel, by design rather than bugs: the route keeps no state
  and recomputes every poll from the rings, while the panel keeps the cards it already built — so
  when a market's newest row is refused (no sound, or chart-routed with the switch off) the phone
  drops that market's older live card and the panel keeps it until its lifetime ends. The route
  answers every core the chat may read, not one window's group. Both stop at `FEED_SEATS`, but the
  panel evicts by queue position (a refreshed card keeps its slot) while the route keeps the newest
  by receipt time, so the two may hold different cards near the cut. A figure alert with no strategy
  lives the Alerts panel's shipped default, not the user's own duration (it is kept in the
  terminal's window layout, which no host hands to the bot). And a station, which has no
  `badges.json`, labels kinds with the default badge codes.
  The page polls `/api/detects` every 2 s only while the Detects tab is shown on a visible page,
  keeps polling through a busy (503/504) or dropped read, counts each card's lifetime against the
  reply's `now_ms`, shows an "update" note once on a 404 from an older host, and keeps the AddToChart
  switch (`show_add_to_chart`) in Telegram CloudStorage with a localStorage copy.
  The Strategies tab draws each core's strategies as the terminal's tree: folders nested by
  their path (built from the paths, so a folder the core lists out of order still sits under its
  parent), foldable and remembered per browser, each row a checkbox (the strategy's switch), the
  name and the kind (`StrategyDto::kind`). It edits strategies as well as switching them
  (`js/tabs/strategy-editor.js`, `moon-tg/src/mini_app/strategy_params.rs`). A tap on a
  strategy's name opens its settings — a dense table, as in the terminal's editor: on a wide
  screen (720 px, `strategies.js` `WIDE`) in a pane beside the tree, as the terminal's Strategies
  window, and as a sheet on a narrow one; the list's poll never rebuilds the pane, so a setting
  being typed keeps its focus — in
  the core schema's sections — the same `CoreData` schema, formatted values and
  controls (checkbox, list, colour, free text) the terminal's Strategies window uses — with a
  search, folding remembered per browser, and drafts kept for that selection until the popup
  closes. The owner may also select strategies or whole folders of one core (at most
  `MAX_STRATEGY_TARGETS`, 100) and edit them together: only the settings every selected kind has
  are shown, and a value they do not share reads "mixed". `POST /api/strategy/params` reads the
  editor (any chat that sees the core; `can_edit` only for the owner); `POST /api/strategy/edit`
  sends `{core, targets:[{id, revision}], fields}` through the owner command
  `moon-tg::control::strategy_edit` to `SessionManager::edit_strategies`, the terminal's own Apply
  (the station's contract lists `edit_strategies` among the bot's allowed core commands). The host refuses the whole save, sending nothing, when a strategy's
  `last_edit_ms` moved since the read (`stale`), when a setting is missing from a target's kind or
  its free text is not a value of its type (`invalid`, `field_text_is_valid`), or when the core is
  not connected. While the core has not resolved a sent edit the read shows the sent values and
  marks the strategy `pending`, and the editor re-reads every 2 s until it settles (a pane with no
  drafts also re-reads whenever the list beside it changes; with drafts the stale refusal stands). Each core in
  the tab also carries Start all / Stop all for its strategies: the core's Trading switch through
  the existing `POST /api/core/switch`.
  The app opens on Report. The bottom bar and swipes follow Report · Deals · Cores · Detects ·
  Strategies · Chart. Settings stays in the header. A coin tapped anywhere opens (or focuses) its market tab in the Chart tab, which replaced
  the old coin sheet. The Chart tab is moon-mobile's trading window on one fixed screen, never
  scrolling. The first row holds the open markets, the market picker (exchange and Spot/Futures
  filters, the core named on each row), П (every open position across the cores, from the Orders
  read the tab keeps fresh) and the timeframe switch. The second row fits as many of the six
  sizes in $ and the six takes in % as
  the width holds (six each on a tablet, two or three on a phone, the chosen one always shown; a
  long press or double tap opens a sheet with all six), leverage on futures. With all twelve
  presets shown, the room left takes, in this order, the stop inline (SL switch and a 0.1-20 %
  slider), the fine take (the terminal's fine TP: 0.01-1.99 % in 0.01 steps — moving it makes it
  the next order's take and lets go of the picked preset, a preset pick lets go of it) and the
  scale steps as chips; what does not fit stays behind the S chip (a sheet with the stop and the
  fine take) and the scale chip. Both are the Mini App's own values (CloudStorage and
  localStorage), sent per order as `stop_pct` and `take_pct`; never written to the host's group
  exits. The bar refits on every width change (a `ResizeObserver` on it) and whenever the scale
  chip's text changes. Then the scale
  (`A` fitted to the window, or 2-1000 % of the price from the menu; a stretch with two fingers or the right mouse button sets 0.05-2000 %, shown short: whole from 10 %, two significant digits below), the S stop, the mode (sensor or cursor;
  one or two taps for a spot order and for a mouse click on the book) and the Cores panel. Each
  group of the bar — sizes, leverage, takes with the inline fine take, the inline stop, the scale
  (chip or inline steps), S with the mode, the cores — sits in a frame of its own with a calm tint
  of the palette (neutral, amber, green, red, blue-grey). A folded group hides its frame. The tick chart fills the
  rest: the price axis, then the order book column at the right edge (per level a bar as long as
  the coin quantity from the spread to it, the ask and bid tints from the spread to each side's
  last level, where a dashed edge and «end of book» mark how deep the host's book goes;
  dimmed, and never lending a level's price to an order, once the host has not seen it change for
  10 s), the futures mark line and the liquidation dots — the host's fields, described under the
  coin chart below. Every line is drawn in the terminal's own colour for it, dark or light set:
  pending entry, entry, exit, trailing target and stop from `OrdersStyleSet`'s defaults (long and
  short apart), the mark line and the liquidations from `ChartThemeSet`'s; `/theme.css`, which
  moon-core renders from those defaults (`telegram/web/theme.rs`), declares them once as
  `--term-<set>-<line>`, and no module or stylesheet of the page carries a colour of its own. Each order line also takes the terminal's pen for it, `--term-line-<line>` (one for
  both sets, as the terminal's): 2 px solid for the entry, the exit and the stop, 2 px dashed for a
  pending entry, 1 px solid for the trailing target; another core's line fades while one core is
  highlighted, its pen unchanged. The grid's brightness is the terminal's too
  (`--term-<set>-grid-share`, the grid's distance from the background towards the axis text). The price caption (with the core's name and its free / total balance, the host's
  `chart_core`) comes next, then the position with its PnL and «Сес:», the "not watched yet"
  notice and the hints. Long and Short (Buy on spot), Split and Join (only with a position and
  while Settings → Chart allows them), Take, Cancel and Panic share one row below the chart.
  LIVE appears at the right end of the time axis only off the live edge. Level labels start at
  the plot's left edge. On a screen 700 px wide or more the detect cards stand beside it.
  The tab moves the market strip and price row to a side panel when it has less than 320 px
  under the trade bar and at least 628 px across. A canvas under 340 px drops the volume band.
  These thresholds follow the UI scale (`CHART_ROWS_ASIDE_*`, `CHART_VOL_MIN_CANVAS_H`).
  The side panel keeps 12 px of slack on both edges to avoid flicker during a resize. The
  view moves by the terminal chart's own rules (`moon-chart` `view.rs`, `chartdx/input.rs`), CSS
  pixels standing for its logical ones: now stands 10 % of the window in from the plot's right
  edge, on a whole pixel; on the live edge the wheel and a two-finger spread change the time scale
  only, so now, the newest prints and their prices stay where they are (the price window stays
  centred on the last print until it wanders 10 % of the window off, and "A" keeps its window
  until the fit moves 15 % either way); off it they zoom about the cursor or the fingers, never
  pushing now off the plot. "A" (and an order sheet's widening) fits the prints and fills in view
  first and admits the order lines only half their span beyond them, never less than 0.5 % of the
  price (the terminal's `admit_order_band`), so a far stop or take no longer squeezes the prints;
  a line past that stays off the plot with its price tag at the axis edge in its colour, and the
  exit (take) line is pinned to the nearer plot edge as the terminal pins it — held there, it is
  grabbed and goes to wherever the finger drops it. One finger moves the price up and down (re-centred 5 s after
  release); on the live edge time follows it only after a flick toward the past (1.9 px/ms,
  carried past the pull-back radius), off it time follows at once, never past now, and a drag
  back within max(5 % of the plot, 40 px) of now puts the chart back on the live edge. A chart
  left off the live edge by a pan or zoom returns to it after 3 minutes without another; a
  double tap or LIVE returns at once. A mouse wheel with Ctrl zooms about the cursor (a trackpad
  pinch, a Ctrl wheel in pixels, stays pinned like a touch one), Shift or Alt+wheel pans, one
  wheel notch doubles or halves the window. The order sheets keep their own 10 % band, and with
  no price to move there a sideways drag past 8 px leaves the live edge. Two fingers stretch the price up and down (the
  stretched price becomes that market's scale for the session), the right mouse button dragged
  scales the price. Orders in sensor mode: hold Long, Short or Take and touch the book with a second finger;
  on spot a tap (or a double tap) on the book buys; with no book yet the whole plot takes the
  touch. While the finger is down a line and «price · X % above/below market» (or «at market»)
  show where the order goes — a book level's own price text when the finger is on its row — and
  it is sent on release; a finger that leaves the book first sends nothing. Cursor mode moves a
  cursor like a touchpad, with the book's quantity and the distance from the last price beside
  the book and the tape's bought/sold quantities over the volume interval; a double tap there is
  Long (Buy), a two-finger tap Short. Long-press an own line and drag it; hold Cancel Buy or Panic
  Sell 0.6 s. An unfilled entry is drawn as the terminal draws it: in the unfilled entry colour, dashed while a buy condition holds it (`buy`) and solid as a plain limit (`buy_placed`); a filled one is `entry`. A pending entry draws no stop line; a trailing target (`trail_take`) is a thin line that is never dragged, and a level kind the page does not know is left out. Every write
  (`/api/chart/order|move|take|cancel_buys|join|split|leverage`) carries a fresh `intent`, is sent
  once and never retried in the queue; its outcome is a toast over the chart (the host's `sent`
  report in green, a refusal in red, a check in amber) with a haptic. A write whose reply is lost
  (504, a dropped connection) locks that
  market's trading and asks `POST /api/chart/intent` about the same intent every 2 s for up to
  120 s — "done" shows the host's answer, "absent" past the write's queue slot reads "not sent",
  no answer reads "check your orders" — and is never sent again. A line follows the finger only
  when the host marks its level `movable` and after a deliberate 8 px move, keeping the grab
  offset. A 404 `{"error":"market_unavailable"}` keeps the last market data and reads again; any
  other 404 means a host older than trading. A chat the host refuses the market read (403) sees
  the chart without trading controls. Market tabs, presets, the mode and the scale choice live in
  CloudStorage like the AddToChart switch (a list and its selected index adopted as one), and so
  does Settings → Chart (mark line, liquidations, full or compact detects, the session's reset,
  Join/Split, a static or dynamic grid at four brightness steps, the background, the tape's
  window; moon-mobile's defaults but the grid). The static grid is the terminal's and the default:
  60 columns and 10 rows fixed on the plot, one device pixel wide, each inner row naming its
  price, the time captions on round times; "normal" brightness is the terminal's. The stored
  layers carry a version marker (`v`, `CHART_LAYERS_V`). An object stored without it is rewritten
  once to the fixed grid and stamped, in localStorage and in CloudStorage; a marked local copy
  wins over an unmarked cloud one, which only missed this version's write. That breaks the usual
  rule that a stored value is never rewritten, and on purpose: the page saves the whole object on
  any change, so an unmarked `gridStatic: false` is the old dynamic default, not a choice. The
  feature was unreleased, and its one user asked for the fixed grid. From the marker on, a dynamic
  choice is kept, at moon-mobile's brightness. No size is preselected, so no order leaves
  without one the user chose. The page never computes money: «Сес:», PnL and the sent report are the host's figures.
  Notification switches are on the settings tab («Настройки») and stay off until
  that chat saves them. `POST /api/session` remains the launch check; every other `/api/*` route
  re-checks initData the same way. See [Notifications](TELEGRAM_REPORTS.md#notifications).
- **The Mini App's coin chart holds its market.** Every `POST /api/coin/ticks` poll renews a
  30-second lease on the pair (`TgHost::watch_chart_market`): on the station the tape recorder's
  watch, which also subscribes the pair's order book on its donor (`Donor::watch_books`, at most
  eight watched pairs, let go with the lease); on the terminal the market counts as one more open
  chart with its book (`Backend::lease_mini_chart` in `backend/chart_refs.rs`), through the
  subscription its own charts use, and lapses on the once-a-second open-market sync. The answer
  carries `chart_core` (the core's name and balance, the Cores tab's figure), `book` (≤100 levels
  a side — past the 36-66 a core holds, at most ~5 KB a live frame — best first, decimal-string prices, quantities in the base
  coin as the venue's book states them, and when the host last saw it change), `mark` and
  `liquidations` (from the market's retained rings in the ticks' window; `null` on the station,
  whose donors bring trades only), and, when asked with `session_from_ms`, `session_usd` — the
  summed recorded `profit_usdt` of this core's closed trades on the coin since then, from the
  report replica, reused for five seconds. Chart levels carry a stop only once the entry has
  filled, as the terminal's chart draws it. A ticks read that names `since_ms` gets `mark` and
  `liquidations` only after it, like its prints: the page gathers them (each point once, by time),
  drops those older than the tape's longest window and starts over on a truncated reply or a new
  market or mode; a candle read answers the whole window. The page sends `session_from_ms` only
  after a reply carried the `book` key, so an older host never sees a field it would refuse.
- **The coin chart's live push channel.** Polled, the tape arrived in batches about a second apart
  (timer, read, tunnel round trip) and jerked. Every `/api/coin/ticks` reply from a host that has
  the channel carries `"stream": true` (added by the listener, `web.rs`); the page then opens
  `GET /api/live`, a WebSocket (`tungstenite` over the stream `touche` hands over on the `101`;
  `telegram/web/live.rs`). Its first message is `{init_data, core, market, since_ms}` — a browser
  cannot set a header on a WebSocket, and a URL would land in proxy logs — checked like every
  route's header (HMAC, `auth_date` within the hour, a paired chat); the host then admits it as it
  admits the poll (`MiniAppApiRequest::LiveOpen` → `moon-tg/src/mini_app/live.rs`: the chat's
  grant, a visible core, the market's 30-second lease) and hands over a `LiveFeed`. The socket's
  own thread reads that feed every 100 ms — the prints after its cursor from the core's ring, the
  tape recorder at most once a second when the ring holds nothing, the book four times a second —
  and sends `{"t":"ticks", …}` only when there are new prints (the inclusive cursor's repeats
  dropped, counted), a changed book or a changed tape state; `{"t":"hb"}` after 20 s of silence
  keeps the quick tunnel from dropping it (it does after ~125 s idle), and a ping every 20 s, busy
  market or not, gets the pong that is the page's only sign of life (none for 60 s: the socket is
  gone). A socket takes one of the listener's four slots only once the host admitted it, whose
  answer says whose chart it is: viewers' sockets hold at most three of the four together, so the
  owner always finds one free (and may hold all four), and a viewer past that share is closed
  `1013` and stays on the poll; while the host answers, a socket holds one of four places for
  admissions in flight, so threads and host work stay bounded. Until its first message has arrived it sits in a pool of its own
  (four, the oldest cut for a newcomer, and any whose first message has not fully arrived within
  10 s cut on the next upgrade), so a peer
  without a credential can neither hold a slot nor run up threads — a burst of new connections
  can still cut a page in the round trip before its first message, which then stays on the poll
  and retries on its backoff. Every 10 s it asks
  the host again, which renews the lease and ends the socket when the grant or the core goes; an
  unpaired chat or a launch past the hour is closed on the next read. Close codes: `4400` bad first
  message, `4401` no credential, `4403` refused, `4404` core or market refused, `1013` busy, the
  cap (four admitted sockets per listener, one thread each, 256 KiB stack) or the viewers' share
  (three of the four; a renewal that finds a chat demoted to a viewer recounts its socket, and one
  past the share is closed the same way), `1001` listener
  stopping. The page merges the frames into the tape like a poll delta — at the cursor's
  millisecond a print is dropped only as the repeat of one already held, one for one, and a frame
  that brings a new print at the socket's cursor carries that millisecond whole, as a poll reply
  does, so two identical trades in one millisecond stay two on both paths — redraws once per
  animation frame, moves
  a following tape's live edge a pixel at a time, and slows the poll to every 2 s for the order
  lines, positions, deals and the session; the poll keeps a cursor of its own (the newest print
  its own replies carried), so the mark line and liquidations between two polls are never skipped
  however far the pushes moved the tape. A drop hands the prints back to the poll at once and
  reopens the socket after 1, 2, 4, 8, 15, then 30 s, from the tape's cursor; a code the host means
  for good stops it (the poll then shows the same refusal). The socket is open only for the tape,
  once a ticks reply has seeded it (so streamed prints never cut that reply's window short), on the
  Chart tab of a visible page; an older host, with no `stream` in its replies, is polled
  exactly as before. Each socket logs `[mini-live] open`, a `stats` line a minute (reads, read
  time, frames, bytes, busy share) and `closed reason=…`.
- **The tick chart's minute history.** A pair the host only just began to record has a tape of
  seconds, so the ticks mode draws the pair's 1-minute candles to the LEFT of its first held print
  (moon-mobile's `candles_until`): each candle cut at that print, never under the tape, its volume
  spread evenly over its own minute into the tape's band (all bought when it closed up), the "A"
  scale fitted to the candles in view only, and the zoom-out limit raised to the history's two
  hours while it is held. The candles come from their own route, `POST /api/coin/history`
  (`moon-tg` `mini_app/history.rs`), never the tape's half-second poll: the page asks after the
  chart's first ticks answer and then once a minute. Any failed read, a 404 included, leaves the
  chart the tape alone until a retry `HISTORY_RETRY_MS` (30 s) later — never a loop. A market the
  core's catalog does not list is refused `404 market_unavailable` on the owner thread, right after
  the grant check and before the admission slot, the read, any venue request and any `kline_fill`
  memo key (`trade::market_listed`, the lookup `/api/chart/market` uses); while a host's catalog has
  not arrived yet (right after a restart, or an offline core) every market reads as unlisted, so
  the history comes back with the catalog — a known trade-off, since waving an empty catalog
  through would reopen the hole. On a busy pair the held prints can span less than a minute: once the
  tape's first print has passed the last candle's end it asks again at once — once per answer, and
  never inside a failed read's 30 s backoff or a pending answer's 3 s wait. The answer is the 1m tab's composition at one minute — on the
  station over the lent cache, which its 1m tab does not read — (`coin_candles_from`: the kline cache's 1-minute rows, then the prints the host holds — the
  core's ring with its chart archive, or the station's recorder). The minutes before everything
  the host holds are queued on the venue's public kline REST through `kline_fill` (kind 1, head
  only — a quiet minute inside the series is never asked; with no candle at all the window ends at
  the last quarter-hour; an older page, a closed window with no tape at its end, asks for the span
  of all its holes instead), only while no window of that market is in flight, never below the
  cache's 1-minute retention and never past the disk's reserve; the answer's `pending` makes the
  page ask again three seconds later to pick them up. The core is never asked. The cache is the
  terminal's market-source cache, or on the station — whose market source keeps none — the
  station's one lazily opened `klines.sqlite` handle (`moon_ai::mcp::candle_cache`), shared with the AI
  tool `market_candles` and lent through `TgHost::candle_cache` (opened on the executor). The
  station contract test pins that single opener.
- **Trading from the Mini App chart (owner only).** `POST /api/chart/market` answers what the
  chart needs to trade one market (names, futures or spot, the exchange tick, minimum order,
  leverage, last price, this core's position; prices as decimal strings) and
  `POST /api/markets/search` finds markets with the terminal's coin search (moonproto's ranking;
  the desktop box's Russian-layout re-read is not applied). The writes — `/api/chart/order`,
  `/move`, `/take`, `/cancel_buys`, `/join`, `/split`, `/leverage` — run in `moon-tg`'s
  `control.rs` only, to a connected core only, on the terminal's own rules from
  `moon_app::manual_trading`: the same Compact and quote refusals (`manual_order_refusal`), the
  size from the USD amount through the terminal's conversion and the market's minimum (below it
  refused, never rounded up), the order behind the exit barrier with the core's OWN exit
  generation and only the asked stop written into it, the stop pinned at the fill by the host's
  stop desk (`TgHost::stop_desk`: the terminal lends the desktop chart's own, ticked by its
  coordination tick, so one desk binds each core's bare orders; the station lends the bot's,
  `TelegramState::stop_desk`, ticked on the bot's owner tick),
  and the take always carried as the order's sell price from the expected fill — unlike the
  desktop, which may leave a marketable order's sell to the core, because the core's take profit
  is not the one the phone picked. Prices are not snapped, as on the desktop chart: the core puts
  them on the exchange grid; `sent.side` reads `buy` on a spot core. Every write carries the page's
  `intent`; the answer is kept by `(chat, intent)` for 10 minutes (`mini_app::trade::IntentLedger`,
  at most 1024), so the same intent gets the same result and sends nothing again. A tap whose
  answer was lost is resolved through `POST /api/chart/intent` (`done` with the stored result, or
  `absent`): it is not coalesced and goes into the owner's FIFO Work queue like a write, so every
  write sent before it has run when it answers. Chart reads hand the owner each order line's
  `uid` (`CoinLevelDto::uid`, null for a viewer) and `movable` (`control::line_open`, on a
  connected core), which `/api/chart/move` names with `line` `buy` (an entry not filled at all),
  `take` (a filled order's exit; its Panic Sell dropped first, as the desktop drag does) or `stop`
  (`move_order_stop_price`). One uid is an entry first and its take after the fill, so the page
  also sends back the `phase` it showed (`OrderDto::phase`, `CoinLevelDto::phase`): a move of an
  entry or a take, and `/api/order/cancel`, are refused once the order has left it
  (`control::shown_leg`), and the send carries the same order's `OrderRow::target`, which MoonProto
  checks again. The chart's reads answer a core the chat does not see, or a market
  not in the catalog, with `404 {"error":"market_unavailable"}`; an unknown route keeps
  `404 {"error":"not_found"}`, as on every older host.
- **Shutdown joins everything that was started.** A token or chat-list change is
  `TelegramState::restart`. Clearing the Mini App checkbox does not touch the bot (`MiniAppOwner::stop`: first
  the tunnel, then the listener). Exit is `TelegramState::stop`. `Drop` of `TelegramService` and
  `MiniAppOwner` does the same.

### Telegram on the core

Settings → Telegram → "Telegram on the core", a page of its own with a core picker. The "Bot and
chats" page of the same group is the bot that the terminal or its station runs
(`moon-core/src/telegram/**`, pairing,
pushes, Mini App): a different entity, not this reader.

Inbound: `SettingsEvent::TelegramUpdated` → `feed/live/convert/news_trace.rs::telegram_from_proto` →
`FeedMsg::Telegram(Option<Arc<CoreTelegramState>>)` → `CoreData.telegram` and `telegram_rev`;
the panel reads this through `settings_sig`; panels do not subscribe. Outbound:
`CoreCmd::Telegram(TelegramCmd)` → `feed/live/telegram.rs::handle` →
`client.telegram().<method>()`.

`telegram_rev` is an acknowledgement counter, not a content one: MoonProto sends an event on every snapshot,
including an unchanged reply, and the "Sent, waiting for the core…" banner is cleared by this counter.
A Telegram-domain `ServiceSettingsApplied` is read as a snapshot receipt too: MoonProto folds the state
it carries into the retained snapshot without a `TelegramUpdated` of its own.

The outgoing bot (#1174, #1767) — `TelegramCmd::SetOutgoingBot` / `SetBotName` /
`GenerateChannelPin` / `ResetChannel`, the
Remote block of the expert window's Special page — is not observed that way. Each is a tracked service
action: the feed reports the request id it left as (`FeedMsg::ServiceRequest`) and the core's
acknowledgement (`FeedMsg::ServiceResult`, `feed/live/service.rs`), both settled on
`CoreData.service.telegram` and repainted through `telegram_service_rev`. The request's own
bookkeeping does not move `telegram_rev`; only the snapshot its acknowledgement carries does, exactly
as any pushed snapshot clears the Settings tab's banner. The block's controls are disabled while one
of its requests waits. These are live actions
(`feed/live/stale.rs`): dropped, and reported dropped, rather than delivered after a lost link, and a
`TelegramStale` or a non-Ready status settles one in flight as lost. The hang watchdog's observer
actions (`feed/live/watchdog.rs`, #1173) share the same tracking on `CoreData.service.watchdog`. The
token is write-only and the channel PIN never reaches `Debug` or a log line.
`telegram_fresh` and `FeedMsg::TelegramStale`: `ConnStatus::Ready` does not mean the snapshot is fresh —
a reconnect in the loop immediately yields `Ready`, so `live = Ready && telegram_fresh`; a stale
snapshot is drawn muted, actions are off, there is no QR.

Phone, code, 2FA password, email, proxy password / MTProto secret and `qr_link` are entered,
sent and forgotten: neither a setting, nor a draft, nor a log line. Mirror types write
`Debug` by hand so `{:?}` does not leak a secret. `refresh()` on exactly three triggers — tab
activation, section expand, core pick — plus once after `Connected { fresh: false }`;
login / QR / code / reset / logout do not repeat themselves.

## Strategy version history between a station and its terminals

Moonbot cores from 7.73 N11 on record saved strategy edits themselves. The Station MCP tool
`strategy_edit_history` reads those changes over MoonProto for a UTC interval, including edits
made while the station was offline. It reports the start of coverage and the saved edits around trade entry.
A core can reuse a deleted strategy ID, so an adjacent edit alone cannot confirm the trade settings. Manual changes to a position have their own lifecycle. Separately, a station with the account profile writes `strategies.sqlite` too, from the same feed path a
terminal's does, so an edit made anywhere reaches it through the core within about a second, with
no terminal involved. The light profile has no strategies and keeps no archive; its status says so
(`Status::strategies_sync`), and nothing is asked of it.

The terminal runs a pass on its own (`backend/station/strategies_sync.rs`), 90 s after start, then
every 6 hours and when its core list changes: there is no setting and no button. A station's
listing of each strategy's version count and first and last `valid_from` tells which chains differ.
For those the terminal fetches the station's chain, merges it on its writer and, when the merged
chain holds what the station lacks, sends it back to be merged the same way. Core identities cross
only through a unique address match (`station_uid_for`). A fresh terminal so fills from the station,
and a station learns what it missed while down and everything from before it existed.

Nothing on a version identifies it across observers: `valid_from` is the observer's clock and
`server_ver` repeats across contents. `strat_db::merge` therefore aligns two chains the way a diff
aligns two texts, by content and never by clock, the station's chain always first so both sides
resolve a tie alike. A row both hold takes the earlier `valid_from`, which is the closer one to the
edit, and only `valid_from`, `valid_to` and a moved row's diff change: a stored dump is kept byte for
byte and no version is dropped. Since this is the only thing that writes into a terminal's only copy
of its history from outside its own feed, the first merge is preceded by a snapshot, and a failed
snapshot stops the pass. What the user purges in Settings is marked in `strategy_forgotten` on that
machine and does not come back; the station's copy is its own. A station takes no daily snapshots of
its archive: the terminals hold the same history, and each has them.

## The station server's Linux packages

The station replaces APT's silent unattended upgrade with its own maintenance, so the server's
updates are visible and its reboots happen at a known hour. Root does the work: the helper's
`linux-*` commands (`crates/moon-remote/remote/moon-station-admin.sh`), run by units the setup's
`helper` step installs (`bootstrap.sh` `put_linux_units`) together with an APT policy file that
turns APT's own periodic upgrade off.

- `moon-station-linux.timer` runs `linux-tick` hourly and once after boot. It checks daily
  (`apt-get update`, then a simulated `upgrade` counting packages and those from a
  `<release>-security` origin), finishes a reboot it asked for (another boot id), and at the user's
  hour, while the night switch is on, installs when something critical waits — once a night.
- `linux-work` (`moon-station-linux.service`) installs every upgrade and reboots when
  `/run/reboot-required` says so; the station itself keeps running during the installation.
- The state is `key=value` lines under `/opt/moon-station/linux`, with a `revision` raised by every
  change: "Update Linux" from the terminal (`linux-update <revision>`) or from the bot (a request
  file in the data root, handed over by `moon-station-linux-request.path`) is refused once the
  state its user saw has moved on. The night switch (`linux-auto`) is its own file and takes no
  lock: a check holds the lock through `apt-get update`, which takes minutes on a 1 vCPU server.
- `status` prints the state as `linux.*` lines (`moon_core::station_api::linux::LinuxUpdate`), and
  a copy goes to the data root for the station's bot: the Status answer with its "Update Linux"
  button, and notices to the owner chats from the journal (`moon_tg::notify::linux`).
- Where a MoonBot core's own `moonbot-linux-update` runs on the server, it owns APT; the station
  installs nothing and points to the terminal's Core status.

## Station MCP: public tools and private owner consent

The service is the `moon-ai` crate (`crates/moon-ai/src/mcp/`, the `mcp/…` files named below). The
station hosts all of it, as described here; the terminal hosts its tools and local channel, as the
section's last part says. It is independent of Telegram. Presence of `[mcp]` selects the existing account
feed (orders, balances and strategies) alongside report replication. Its loopback HTTP listener
is published through the dedicated Caddy service installed by `moon-remote::station::mcp`.
The setup uses the prepared server's public IP or existing DNS name, automatic short-lived ACME
certificates and TCP 443. It refuses an occupied port and checks trusted HTTPS discovery from
the Terminal before enabling authorization. No DNS-registration service is required.

ChatGPT does not connect to a server addressed by IP (#1433), so it comes in another way:
`[mcp] tunnel_id` runs the station's own OpenAI Secure MCP Tunnel client (`mcp/tunnel.rs`). The
station long-polls OpenAI's control plane with the tunnel key (systemd credential
`openai-tunnel-key`, written by `moon-remote` with the ID from the Terminal's ChatGPT box) and
answers each command through the same MCP service in-process: no inbound port, certificate or
DNS name. `public_url` and `tunnel_id` are independent; either or both may be set, and only the
public endpoint is a token audience, so adding or removing the tunnel revokes no client. Who is
calling comes from `X-Openai-Subject`, the pseudonymous ChatGPT account ID OpenAI's tunnel
service sets on tool calls. An unpaired account may list tools and read the clip player, which
ChatGPT's connector setup requires; any tool call answers with an owner code instead of running.
The owner enters that code in the approval box exactly like a browser's consent code, and
the grant is then bound to that account's subject until revoked; the tunnel protocol carries no
OAuth, and a tunnel grant can never be refreshed or exchanged.

OAuth registration is public; approval is not. The browser's code must be entered in the
Terminal's AI access page, while the Station is its chosen way, through the existing pinned SSH/control-socket channel.
The owner selects explicit core IDs and, per core, read/strategies/trading/settings scopes: read is
required on every selected core, and a write permission on one core gives nothing on another. OAuth's
single `scope` value is the union of them and grants nothing by itself. Approval cannot go past what
the client requested: each waiting request in the admin status carries `code_check`, a fingerprint of
its owner code bound to the request (`consent_code_check` in `moon-core`), so the Terminal finds the
request the typed code belongs to among several, names the client and its requested scopes, offers
no write permission beyond them and blocks the approval while a tick goes past them (a request without read can only be renewed, since every selected core holds read); a full code it cannot match
makes it read the status once more, since the client usually starts after the page was opened. The
fingerprint is a matching aid, not a secret (a 40-bit code is brute-forceable), which is acceptable
only because the status never leaves the owner's control channel. The station keeps its own check. The owner can change a
connected client's permissions from the same page, up to what it requested when it connected, with
no new consent code: tokens name a grant, so the next call reads the new permissions. A change made
elsewhere since the owner last read them is refused, not overwritten. The change
is recorded in the owner's journal. Each HTTP
request, queued owner call and feed mutation rechecks current authorization. Access tokens are opaque,
stored as hashes, audience-bound, short-lived and revocable. Refresh credentials carry a grant-bound
HMAC and expiry; one current hash and a private verification key per grant detect valid-token reuse
without retaining thirty days of consumed-token tombstones. No raw token is saved.
Last contact updates in memory on authenticated HTTP access and persists on the next durable transition.
Disabling access revokes grants. It cannot undo a command already dispatched to a core.

A program on the host's own computer comes in through the local channel (`mcp/local/`): a Unix
socket on Linux and macOS, a named pipe on Windows, open to one operating system user. The system
names the user of every connection: `SO_PEERCRED` on the socket, and on the pipe the SID read by
impersonating the client for identification. The pipe is created only as the first instance of its
name, refuses remote clients, is owned by that user and lists nobody else, and its client checks
the owner before it sends anything. One connection carries one framed request. `discover`,
`describe` and `call` are the `agent` command's protocol v1; `mcp` carries one JSON-RPC message to
the in-process service the tunnel uses, with `Caller::Local` attached, and its answer comes back as
the service's own bytes. `mcp-stdio` (`mcp/local/stdio.rs`) is the MCP server an AI client starts as
a program: it forwards lines and knows no tool. It is stateless per message, so a host that restarts
costs its clients nothing; while the host is away it answers `initialize` and `ping` itself and
announces the changed lists once the host is back, because a client drops a stdio server whose
`initialize` failed ([`STATION_LOCAL_AGENT.md`](STATION_LOCAL_AGENT.md)). It never repeats a request;
a lost `action_apply` is answered as unknown with its operation ID. `LocalServer::clients` tells the
host which AI client it answered and when a tool that reads cores last succeeded for it: display
data under a name the client gave itself, in memory, at most eight. The station opens the channel on
Linux alone (`moon-station/src/local_agent.rs`); its clients are built on every system.

HTTP workers never own a SessionManager or raw MoonClient. A bounded queue transfers semantic
reads and commands to the Station owner. Only `mcp/bridge.rs` reaches the `automation_*` session
API, besides the two ticket readers `mcp/chart.rs` (`automation_report_chart`) and
`mcp/history.rs` (`automation_strategy_history`) and the backtest (`mcp/backtest.rs`), and only `mcp/capture.rs` controls log delivery;
source-contract tests keep that boundary. Market stats and chart text start in the bridge and use
the existing Station feed command/event owner. The receipt helper holds a bounded scoped channel
and opaque connection evidence. Stats keep one in-flight SDK request per client and settle it
only from the completion carrying its SDK request UID; a deadline or a connection loss answers
unknown and frees the slot, so a late reply cannot settle a later request. Chart diagnostics lease the regular chart-text selector, then restore its
latest coordinator intent. Catalogue, detect, depth and market history reads project retained data.
Trading and strategy writes enter the existing per-core feed queue. A preview is validated
again there. Applying a retained preview twice cannot dispatch twice; an expired/evicted ID is
rejected. A `trading` Start/Stop keeps the request UID the SDK returned and stays pending until
the core's `StartStopAck` with that UID arrives on the same connection (Moonbot core 7.74 F6+), which
confirms execution but not the running set (`automation/start_stop.rs`). As the SDK asks, only
the latest automation request per connection is awaited: a newer one ends the earlier wait
unconfirmed and a connection change ends it unknown. A core that sends no receipt leaves the
operation submitted and unconfirmed at its 120 s deadline. All 64-bit core/strategy/order
identities cross MCP as decimal strings.

Strategies use native schema values and the existing pending-edit overlay/full-list owner.
ActiveLib's immutable EditResolved payload replaces the former ID-keyed desired cache: notes
retain the submitted revision and actual snapshot, preventing a later edit from masquerading
as the earlier result. `strategy_edit` takes a list of up to 500 strategies of one core and
sends them as one full-list submission, all or nothing: a pending edit, an unknown id or a
rejected field on any of them refuses the preview and names it. The Station retains every
listed strategy's whole before/after and compares it again at apply; the client is shown only
names and differing fields (`mcp/edit_view.rs`), a strategy already holding the values is left
out of the send, and the result lists each sent id under its own resolution. Several cores stay
several previews. Guarded order moves/cancels bind preview to local incarnation and phase,
then recheck on the ActiveLib runtime thread. The wire protocol does not echo a new order's
client ID, so a send receipt never claims an exchange fill. The Station matches the created
order itself (`automation/order_trace.rs`): the one new order on the requested market and side
after dispatch, its entry's creation instant and bought quantity kept on the operation's journal
entry (`AuditEntry.order`) and followed until the core ends it. A cancelled or refused entry leaves
MoonProto's list in the turn its final state arrives, so the end is read off the removal event
(`order_trace/end.rs`, carried in `OrderRows::finals`), kept with the closed order in
`session/order_lines.rs` and written to the journal. An absence is never read as an end. The owner
follows an order past the operation's 24 hours in memory, and after a host restart takes the
journals' unfinished orders up again (`mcp/bridge/follow.rs`). A restarted core renumbers its orders
and a station is not told of the restart, so a UID that finds nothing falls back to the entry
creation and size and the new UID is adopted; matching a dispatch excludes older orders the same way. A
read-only local binding writes no journal, so an end it sees is known
until that host stops, and the answer says so. `operation_get` weighs three sources
(`mcp/bridge/deal.rs`): the live order, the report replica, where the core files the entry creation
on its own clock as `buysetdatems` (`db/traced_entry.rs`, `automation/reports/deal.rs`), and the
recorded end. A report row proves a fill and stands over a recorded cancel; an order
that ended or just left the list answers pending until its final state is read; a missed end or no unique match answers
unknown with the reason.

Settings use the SDK's SharedConfig JSON catalog and exact-field patching, preserving unedited
float bits and opaque tails. The feed's `LiveSharedConfig` adapter uses the same
`moon-core-settings` sequencer for automation and ordinary full edits. Automation starts only
while compact writes are idle. Later compact writes and manual orders keep the existing
one-way priority; an MCP observation never holds them behind a full-settings echo. Confirmation
requires a new full snapshot. Unknown outcomes are not retried automatically. There is no
server-side CAS, multi-core transaction or full-import rollback guarantee.

Diagnostic leases union their log subscriptions and expire without a connected chat. In a terminal
a capture cannot turn on a log its user turned off in Connections: `logs_start` returns that refusal,
and a capture running when the log is turned off ends as `core_log_turned_off`. Logs are
bounded and redacted before model-visible storage. Core-local forwarding time and UTC reception
time stay separate. Low-priority ServerLog has no historical replay or reliable delivery;
Station cursors identify local loss/reconnects, not every upstream packet loss.

MoonDoc is fetched outside the owner thread as one public commit, with an atomic last-good cache
and six-hour refresh. Reference, concepts and strategy examples are available through local
search/read tools; a guide section rides on an answer only where an edit is being prepared
(`strategy_schema`, `action_preview`), and a client reads the rest itself. Documentation
never changes permissions or writes settings. Cursor events require client polling; an absent
AI chat is not awakened by MCP. Reports use the existing replica, clock correction and currency
coverage instead of a parallel accounting implementation.

**Backtests for AI clients** (`mcp/backtest.rs`): `backtest_tapes`, `backtest_run`, `backtest_read`
and `backtest_stop` run saved strategies and variants of them over the tapes the host recorded. They
need read access alone: no order, strategy or setting is touched.
- `Host::backtest` says who calculates. The terminal opens the Backtest page's library; the station
  asks a connected core over MoonProto (`automation/backtest.rs`, `Calculator`), by default the
  strategies' own, or the one `calculate_on` names. It needs Moonbot core 7.77 A2 with MoonBacktest build
  20261224191211 or later. The bytes are the same either way (`moon_backtest::remote`).
- A tape's run is put together as the page's is (`TapeRun`, `CoreTerms`, `History`, `trade_of`), but
  its prints are read off the host's tape FILE, read-only: the station's recorder keeps another one
  than the terminal's store. Tapes of markets in another currency than the core's are left out.
- Strategies named together share one account and its trigger keys on each tape; the page runs each
  alone, so its figures match a call that names one strategy.
- A run is a thread; the call answers a handle. One calculation at a time for the host, the last four
  runs are kept in memory, each for the caller that began it. A run follows the caller's grant, not
  the ten-minute token its call came with, and ends when the grant does.
- Deals carry what closed them by the library's own word (run flag 128), and the market their entry
  filters saw (flag 64), which `view=deals` tells on request under the report's own column names. A
  library that refuses flag 64 calculates without it, and the run says so. Events are calculated again
  for the one tape and variant asked for, with the same seed and clock phase, and the answer says so
  if the inputs have changed since.

**Searches for AI clients** (`mcp/searches.rs`): `filter_candidates`, `entry_exit_search` and
`backtest_search` answer a handle at once; `search_read` and `search_stop` follow it. A search is a thread; the last four, and
any still under way, are kept in memory for the caller that began them. A stop finishes the best
answer reached, a second one gives up finishing it. One whose caller lost its access is given up.
- `filter_candidates` is the By filter page's search (`automation/reports/filters.rs`). It,
  `working_time_candidates` and `blacklist_candidates` take the report or, by `backtest`, the closed
  deals of a finished run of the caller (`mcp/backtest/sample.rs`): those become report rows in memory
  (`automation/reports/run_sample.rs`) and are written nowhere.
- `entry_exit_search` is the Entry/Exit page's search (`mcp/entry_exit.rs`) over one strategy's closed
  trades. `automation/entry_exit.rs` reads them with the prints of the host's tape FILE and counts
  those left out by reason; `db/tuner/ticks/replay.rs` puts one trade before the model, for the page
  too. The host says by which settings (`Host::replay`): the terminal's are the page's, in force since
  startup; a station takes the defaults and holds fewer prints. Nothing is fetched. A search over
  trades, this or `filter_candidates`, goes one at a time.
- `backtest_search` is the Backtest page's Pick (`mcp/backtest/search.rs`) over `search_over`,
  `known_fields::range_spans` and `Trust`, which the page uses too. It holds the backtests'
  calculator. On a station the core makes the runs (`moon_backtest::pool::Runner`), one at a time.

**The Backtest page's sets for AI clients** (`mcp/sets.rs`): `backtest_sets` lists the saved sets and
downloads, `backtest_set_edit` changes them, `backtest_set_cut` picks parts of a collection out by
conditions, `backtest_set_import` puts files in, `backtest_download` estimates, starts and stops a
download. `backtest_run` and `backtest_search` take a set by its id (`mcp/backtest/set.rs`).
- The sets are the terminal's (`Host::sets`). A station has none: it does not list the tools, and a
  call says where they are. Read access is enough; nothing of it reaches a core.
- The work is the page's own: `tape_sift`, `share`, `tape_download`, `SetRule::lists`. An estimate, an
  import and a cut answer a handle as searches do, one of them at a time.
- `Shelf` is what the terminal lends and is told by. A change sets a flag and wakes the feed loop; the
  UI thread takes it (`tape_download::follow_ai`), looks at the jobs again, tells the page
  (`SetsChange`) and, after a cut told to drop the rest, runs the page's own cleaning, which keeps what
  a trade or another collection needs.
- Files are read from this computer's own disks alone: opening a network share would sign the user in
  there.

Saved chart requests still use one correlated core request for the selected wire section.
`report_chart` applies inclusive UTC bounds to samples after decoding and pages in saved order.
The reply gives the observed range of the stored series, selected samples and returned page.
Mini-candle time is the stored candle timestamp. Chart samples and geometry provide no continuous
market coverage or execution attribution. `report_chart` and `strategy_edit_history` hold
their own two `ticket_slots`, apart from the local report readers' `report_slots`, because they
wait on a core's round trip rather than on SQLite. A core whose build cannot answer (saved charts:
7.73 N12, not Compact; edit history: N11), or whose build is not reported yet, is not asked at
all. It is answered at once with an `unsupported_build`, `compact_core` or `build_unknown`
status, decided by the terminal's own gates (`saved_chart::askable`, `build_askable`).

`recorded_archive` reads the existing Station stores under the report reader limit. Tape and price
windows use the current core's checked venue and exact native market, and each decoded time page is
at most 15 minutes. The default `spans` view reports coverage, gaps, and summaries. `tape/prints`
lays out stored print time, price, quantity, side, source and quantity unit. Follow row
continuation before advancing the time page. A stored quantity is what its source sent: a core
counts coins on every exchange, the public trade routes of OKX swaps, Gate futures and Binance
COIN-M count contracts. The application's own readers get coins (`moon_market_record::units`);
this tool hands out the file as it is and names the unit per row. Tape files do not retain the donor, upstream event ID, multiplier, or source-specific sub-millisecond time
needed for stronger attribution. `prices/states` gives clipped effective bid/ask/mark intervals
inside decoded spans, including a state carried within its span across the requested boundary.
Traces retain saved point order, and a time filter selects the geometry by its point timestamps.

A station preview is bound to the connection it ran on. The feed keeps a `ConnectionOrigin`
(`automation/origin.rs`: client, transport counters, confirmed identity allocation, venue and
account) and mints it only on a station (`feed/live/automation_origin.rs`). It is withdrawn on a
link loss or resume, a server restart, a market switch, a status that is not Ready and on every
`IdentityUpdated`. It is minted again from the current snapshot after the next lifecycle drain,
once the core is Ready and no restart's identity is withheld (`publish_gate::RestartIdentity`).
The client survives a same-market restart, so the proof is never pinned once per run. Per-venue
trading (orders, positions, leverage, hedge mode) needs the proof at preview and again at the
feed's dequeue. Other actions are bound when a proof is held and previewed unbound when none
is: on a core that reports no exchange code, and in the short windows where the proof is
withdrawn (a reconnect, a restart awaiting its identity, an identity refresh before the next
mint). Market and order reads are likewise unbound then; strategy reads report `active` as
null (`awaiting_current_runtime`) and the report market catalogue is left out until a proof is
held again. On a core that reports an exchange code, a station `StrategyDelete` also needs a
strategy runtime packet seen on the current proof, or, after a link resume on the same
process, the runtime that process had already reported (the run state the feed republishes); a
core with no exchange code keeps the retained-snapshot guard (stopped and unchecked). The
terminal's own commands, settings sequences and publication gates never consult any of this.

Questions about the terminal itself go to the MoonTerminal site, not to a copy of it: `mcp/site.rs`
asks the site's search API (`GET /api/v1/{search,faq,screen,release}` on `moonterminal.pro`, then
`moonterminal.eu`) on a blocking worker behind `site_slots`, never on the owner thread. A domain that
answered is asked first for 30 minutes; a 3xx is never followed, it moves to the other domain, and a
4xx is the site's answer. The query leaves the station, so the tools say never to put bot data in it.
`site_clip` carries an MCP Apps `_meta.ui.resourceUri`: a client that renders apps opens the player
(`mcp/site/clip.html`, the one resource, gated by the read grant like the tool list) and plays the
answer's clip from the site; any other client shows the same fields as text. The site offers a clip
only once it is rendered.

### AI clients in the terminal

The terminal hosts the same service for AI clients on its own computer (`backend/ai_access.rs`),
while `[ai_access] enabled` of `settings.toml` is on; it is off by default, and off means no thread,
no channel and no work on any tick. `Backend::reconcile_ai_access` starts and stops the service at
startup and on every change of the setting, and tells the feeds through
`SessionManager::set_ai_access`. The setting also holds the user's rights per core uid: a core it
does not name may be read, one without `read` is excluded, and rights leave the file with their
core. Whatever the file says, the terminal's `LocalAccess` (`Grant`) grants reading alone and only on
cores of the live configuration, which every pass compares.

- **One user, one folder.** The channel's name is the data folder's identity token plus the user's
  SID (`paths::local_ai_endpoint`; a socket in the data folder elsewhere), so the running terminal
  and `moonterminal mcp-stdio` derive the same one and two copies never meet.
- **This executable is the client's server.** `mcp-stdio` and `agent …` are answered at the top of
  `main` (`startup/ai_client.rs`), before the updater, the instance lock, a setting, a log or a
  window. Typed in a console, `agent` writes into it; PowerShell captures it only through a pipe, as
  it does any program built for windows.
- **Calls run on the UI thread**, where the sessions live. `mcp::Host::wake` raises the feed loop's
  wake, as the Telegram service does, and the 100 ms coordination tick keeps log captures, book
  observations and events current. Neither gets a GPUI context, so a call repaints nothing. A pass
  stops taking calls after 8 ms and lets the window draw. SQL, MoonDoc, site, candle and report
  catalogue work is done on the service's blocking workers.
- **The host lends its stores** (`mcp::Host`): the charts' one open `klines.sqlite`, and
  `trades.sqlite` in place of the station's tape (the same format under the same venue keys).
- **The page** (Settings → Connections → AI access, `settings/ai_access.rs`) shows this computer's
  part or, where a station is set up and chosen, the station's (`settings/station_mcp.rs`). Without
  a usable station it never mentions one. The setting is written and in force at once
  (`Backend::change_ai_access`) and is never part of the Settings draft.
- **One way, never both** (`backend/ai_switch.rs`). The station and the terminal number the same
  cores differently, so a client connected to both could address the wrong one. The choice is not
  stored: `[ai_access] enabled` is the choice of this computer. A switch asks first, then changes the
  station's side (`AdminRequest::SetEnabled`, which revokes every client at once) and the terminal's
  only on a state the station has reported since; a station that does not answer leaves the choice as
  it was. It runs in the Backend, so a closed Settings window does not leave it half-way. Both ways
  open at once, by something done elsewhere, shows as a warning with a button for each way out.
- **The applications** (`backend/ai_apps.rs`, over `moon_core::ai_clients`) are an entity of their
  own that any window can hold: `scan`, `act`, `recheck` and `rows`, with the wording in
  `ai_apps/words.rs`. Looking and connecting run off the UI thread, one job at a time, when the page
  opens, on a button, and when the window is active again after the user was sent to confirm. An
  application is called connected only on proof: its own configuration names this executable, or it
  has called. While the page shows this computer's part it reads who has called every 2 s and
  repaints only when a drawn line changes, so a busy client costs no frames.
- **The host supplies its words** (`mcp::Words`). The tool catalogue is the station's byte for byte
  and names a station; the terminal's opening instructions say that the word means this terminal.

The connect wizard offers the same on the way to a new core (`connect_wizard/ai.rs`): a tick, on by
default, with the applications found here. `backend/connect_ai.rs` holds that wish in the Backend, so
it outlives the wizard's window, and acts on it only once the core is connected: it switches access
on and connects the one application. The core never waits for it. With a station set up the wizard
does not offer it.

## UI Components

The application depends on `Moonbot-Tech/MoonUI` and uses components through `moon_ui::*` /
`moon_ui::components::*`. The terminal's application panels must not redraw shared UI patterns
by hand if MoonUI already has a fitting component or a close Longbridge descendant.

Adaptation rule:

- if a Longbridge component already gives the needed mechanics but theme/geometry/states do not match
  Moonbot design, it must be fixed or wrapped inside MoonUI;
- the terminal then uses the MoonUI API, not the direct Longbridge API and not a local ad-hoc
  widget in a specific panel;
- if MoonUI lacks a public hook/API for a terminal scenario, first add that
  hook in MoonUI, then replace the on-screen hand-rolled code;
- temporary exceptions must be explicitly marked in code or docs with a reason and a removal plan;
- the chart renderer is not a UI component: the chart host may use MoonUI chrome/overlays,
  but its own GPU render stays in `chartdx`.

Practical example: popup/menu/dialog mechanics must go through `moon_ui::components`
(`WindowExt`, `Root` dialog/sheet/context-menu/notification layers, Moon menu wrappers). If
the base Longbridge `ContextMenuExt` draws in a foreign theme, it must be brought to the Moon theme in MoonUI
or a Moon wrapper used. The terminal must not render an open context menu as a panel
child: open it through `window.open_fitted_moon_context_menu(...)` (the menu fits its rows between
a minimum and a maximum width), so z-order, dismiss and future portal behaviour remain MoonUI
Root's responsibility. MoonUI's fixed-width `open_moon_context_menu` is legacy: it clips
translated rows, and the terminal no longer calls it.

Root overlay layers are not external render hooks for the application. The application opens a dialog,
sheet, context menu and notification through `WindowExt`/Moon wrappers; `Root::render` itself decides where
and in what order those layers sit relative to the main view. This matters for chart
UnderScene/z-order and for the same behaviour on Windows/macOS/Linux.

FireTest does not read sources and does not check architecture statically. The built-in
`--debug-script chart-smoke` checks live behaviour: opening a chart, real bounds,
native input, counters/CPU/GPU/RAM. Static bans of the form "do not render a menu as a panel
child" live in `tests/theme_contract/`, not inside the runtime scenario.

### UI scale

One user scale (`ui_scale`, Settings → Appearance → Theme and colors → "UI zoom", 50–200 %) is
installed as the window's content zoom: `startup::moon_theme_config_for_presentation`
puts it into `MoonScale::zoom`, and each
window's `MoonRoot` applies it through `Window::set_content_zoom`. The zoom folds into the window's
`scale_factor`, so every pixel scales — text, geometry, images, hit areas, persisted dock sizes —
without the components taking part. MoonUI's tokens stay at the design's own scale:
`scale.ui == scale.font == 1.0`, `tier = Sm`, `font_delta = 3`; `design::ui_px` is an identity
adapter over the tokens, and `design::CONTROL_TIER` / `BODY_TEXT` / `INPUT_SIZE` are the one size
system that controls, text and chrome bands derive from. There is no density setting (Compact /
Standard / Large) any more: stepping MoonUI tiers substituted a different design instead of scaling
the reviewed one, and did not keep its proportions.

The chart does not take part in the zoom. `chartdx` sizes its render target by the full
`scale_factor` (the slot really is `bounds × factor` device pixels) and its own sizes — line
widths, candles, axes, captions — by `scale_factor / content_zoom`, the platform DPI. Three spaces
meet at the chart and each crossing has one home: a content-space pointer reaches device pixels
through `ChartEngine::slot_scale_factor` (the window's factor); the engine's geometry and the input
container use `last_ppp` (the chart-design factor); the chart's text layer lives in its own logical
pixels and crosses into GPUI's content pixels only in `chartdx::text::content_px` /
`chart_metrics`; and GPUI overlays over chart geometry divide device pixels by the window's factor
(`panels/chart/render.rs`) or go through `chart_origin_logical` (`arb_open.rs`,
`market_actions.rs`). Screen coordinates (`window.bounds()`, window placement, the FireTest probe,
first-open window sizes) stay in the platform's pixels; `windowing::responsive_width` reads
`viewport_size()`, which is content pixels.

## Windows

The terminal uses its own header and borderless/CSD behaviour. Check separately:

- Windows: restore bounds on multi-monitor/DPI.
- macOS: Metal toolchain and `.app` launch from a GUI session.
- Linux X11/Wayland: no second system header, Secret Service for encrypted config,
  surface/present stability.

## Problem reports

`moon-ui-gpui::problem_report` routes the status bar, hotkey, trade, order and core fault
entries to one non-modal window. The press fixes the subject and collection time. The
draft worker gathers evidence and prepares the preview and clipboard files. Only eligible
terminal windows can supply pictures. Opaque covers replace private regions before a
picture is offered. A retake changes the picture's time and leaves the incident intact.

`moon_core::problem_report` cleans and composes one Russian text file (up to 3 MB)
and stores it with the selected PNGs in `paths::reports_dir()`. In terminal log messages
put private names inside their typed labels, such as `core 19 «name»`, `strat 55 «name»`,
`group «name»` and `preset «name»`. The cleaner replaces a whole label, preserving numeric
references. Unlabelled builds and the command log are excluded.

The primary instance's watchdog owns `<start>-<pid>.run` in `paths::runs_dir()`. Two checksummed
slots reference rotating pages of observations. Panic and native handlers write independent
`.crash` evidence. Startup reviews those pairs off the UI thread. The first visible group
hosts a centred offer for the newest unseen incident within 24 hours. Historical logs end
at the fatal record or the frozen run's last watchdog tick. A restarting feed records
the dated file's byte length before appending, so a slow core clock cannot move new rows
into the earlier run. In-memory tails belong to the live run only.

The watchdog syncs `opening_report` before opening. Losing the host returns the offer
to the tray without a guard. First paint records the acknowledged incident time in
the current run and sets `seen` on the old incidents, appending a receipt to `.crash`
when the run slots are lost. The guard covers first paint and the first complete draft,
with release on close, failed open or a 30-second limit even on a hidden display.
Release alone acknowledges nothing. An orphan panic without a native fault or abort
appears as an unknown outcome in manual reports.

## Local development

Public `Cargo.toml` files keep git dependencies on `Moonbot-Tech/MoonUI` `branch = "master"`.

`Cargo.lock` **is committed**, and that is a freeze of third-party versions: a compromised or simply
unexpected release of someone else's crate cannot enter the build on its own. The policy in four points:

1. Third-party versions move only by a deliberate commit.
2. MoonUI stays rolling: CI on every run, and the release on every tag, does a targeted
   `cargo update -p moon-gpui -p moon-gpui-platform -p moon-ui`; locally that is `make update-moon-ui`.
   Its revision in the committed lock is never moved by hand. A release resolves MoonUI master once,
   in `validate`, and every job that builds the terminal refreshes to that revision (`--precise`).
3. MoonProto moves ONLY by hand (`make update-moonproto`) in a separate commit; CI does not touch it.
4. Every compiling CI job — and each release job that builds the terminal — first checks the lock
   against the manifests (`cargo fetch --locked`),
   then updates MoonUI, then fails if that update moved anything other than MoonUI —
   a targeted `cargo update` is conservative by documentation, not surgical, and a new MoonUI may
   pull someone else's version along. That case must be a red PR and a deliberate commit.

`EmbarkStudios/cargo-deny` as a separate blocking job scans the committed lock: advisories,
duplicates and the git-source allow-list (`deny.toml`).

A reproducible build for third-party dependencies — yes; MoonUI freshness is a separate explicit step.

Every binary writes a build stamp to the log:

```text
build: moonterminal=<git-sha>[+dirty] release_base=<stable-git-tag|unknown> moonui=<git-sha|local:git-sha>[+dirty]
```

Before a release tag: wait for the gates on THIS commit and only then set the next canonical stable
tag `vMAJOR.MINOR.PATCH`: start a new minor line
at `.0`, and ship fixes by incrementing PATCH. Historical two-component tags
like `v0.21` are read by the updater as patch zero, but new tags of that form and the equivalent alias
`v0.21.0` are forbidden. `release.yml`
builds the immutable commit of that tag `--locked` after refreshing MoonUI to the one master revision
its `validate` job resolved, starts the Linux terminal it built on a virtual display, checks the
GitHub SHA-256 of the Windows, Linux and station artifacts while still in draft,
and only then publishes the release as Latest. The repository must have release immutability
enabled: publication locks the verified tag and assets.

### Self-update (Windows and Linux)

The text below describes Windows; Linux differs only where the last part of the section says so.

An ordinary Windows process after `startup::boot` starts one `Backend`-owned discovery loop:
the first scan runs immediately. Regular checks follow a UTC quarter-hour grid with a stable
process phase and a minimum five-minute gap after start. When the connection fails before a complete response arrives, retry
after 15 minutes or at the next eligible slot if that is later. Repeated transport failures
do not extend the wait to hours. HTTP server errors, protocol failures and rate limits keep
their own backoff schedules. A later GitHub deadline always takes precedence.

Discovery is limited to the first 200 releases: two pages of 100 entries and no more than two
consecutive metadata requests per scan. The first page is conditionally rechecked every cycle,
the second — when there is no cache, the first changed, or by a daily sentinel. The ETag is stored separately
for the exact page URL; a `304` without the matching validator and an incomplete two-page scan
end fail-closed with no partial cache update. A stable full cache spends up to 97
requests per day per process. With little remaining quota the optional second page is skipped;
`Retry-After`, an exhausted `X-RateLimit-Reset` and a bounded local backoff only delay
the next scan. The GitHub limit is shared per IP, so an unknown number of processes behind one NAT cannot
be assumed to fit the unauthenticated quota.

The header button appears only for the greatest canonical stable tag newer than the built-in
`release_base`, if the release is immutable, not draft/prerelease, contains exactly one `MoonTerminal.exe`
and GitHub returned the required `sha256:` digest. An unknown base version, a network error or
incomplete metadata keep the last trusted state; install starts only on an explicit
click.

`moon_core::update` downloads the exe as a stream into a unique `.part` inside
`.moonterminal-update/<nonce>/`, bounds the size, checks SHA-256 twice through the same open
file handle and only then publishes the staged file. One `UpdateController` belongs to `Backend` and
is observed by every `Shell`, so different windows cannot start a parallel replace.

The downloaded exe is launched as a hidden helper process. The helper first validates the versioned manifest,
canonical paths/nonce/hash, opens a handle of the exact parent process and publishes `ready`.
The UI confirms the read `ready` with a separate nonce-bound `commit`; without it the helper exits on
deadline and does not replace the exe. Only after `commit` does the UI call ordinary `App::quit`, keeping
the existing `on_app_quit` path, and the helper waits for the parent to exit, uses `ReplaceFileW` with
a backup, starts the new target and waits for
time-bounded `started` and `healthy`. The new version publishes `healthy` immediately after entering
the safe part of `startup::run`, but strictly before migrations/opening portable storage: before this boundary
any failure terminates only the launched child, restores the backup and reopens the previous
version with a notification; after it, rolling back the old exe is already forbidden, so old
code does not read a new schema. The helper deletes the backup only after its own read of `healthy`. `cfg/`, `data/`,
`logs/`, `backups/` and `servers.enc` do not take part in the transaction.

An AI client may keep the installed executable running through all of this: it starts it as
`mcp-stdio` and holds it until the client closes. `ReplaceFileW` moves a running target aside, so the
swap goes through, but it refuses a running replacement, so the rollback falls back to two renames;
and the previous version cannot be deleted while it runs, so its transaction keeps the backup without
a manifest until a later start of the terminal finds it deletable
(`update::sweep_finished_transactions`).

**Linux runs the same transaction.** A release offers a Linux build the single executable
`MoonTerminal-linux-x86_64`, under the same rules as the `.exe`; a release without that asset
offers it nothing, and a Linux build on another architecture is never offered anything. Only the
steps that touch a process or replace a file differ, and they live in `moon_core::update::swap`,
where the Linux probe in CI runs their tests:

- the staged download gets the execute bits its read bits allow, because it is run as the helper;
- the helper binds the parent through a process descriptor (`pidfd_open`, Linux 5.3 or newer;
  without it the update fails before anything is replaced and the terminal keeps running) and compares the
  parent's image with the installed file by device and inode through `/proc/<pid>/exe`;
- the replacement is a hard link (the backup is a second name for the installed file) followed by
  one `rename`, so the install path names a complete executable at every instant; the new file
  takes over the old one's mode; rollback is one `rename` back.

The installed file's name is not pinned on either platform — the binding is the parent process,
not the name — so a renamed copy updates like any other. The directory holding the executable
must be writable: the transaction lives beside it in `.moonterminal-update/<nonce>/`.

On macOS the button downloads the verified `.dmg` into Downloads and opens it; no helper runs.
A target releases carry no terminal for never starts discovery.

One consumer reads the discovery for something other than the button: the station's version is
judged against the newest known release. A scan that finds no candidate proves "this build is the
newest" only where every release carries the platform's asset. The release pipeline guarantees
that for Windows, macOS and Linux: it refuses to publish a release whose asset list is not
exactly the five expected names.

The trust boundary is HTTPS, an immutable GitHub Release and its SHA-256 metadata. The release workflow
serializes publication per tag; the administrative `RELEASE_ADMIN_TOKEN` is allowed only in
the last step of the immutable-release check and publication. The publication job runs in the
`release` environment: it waits for approval from one of its required reviewers, and the token must live in that
environment's secrets, not the repository's, and is then unavailable to runs outside it (the environment accepts only
`v*` and `main` tags). This detects an
asset swap relative to the published release, but is not code signing and does not protect against
compromise of the repository owner or the release publisher.

An active local MoonUI override through `.cargo/config.toml` rewrites the tracked `Cargo.lock`
(it will gain `path` entries). Restore it before committing.

For local development these must sit side by side:

```text
workspace/
  MoonTerminal/
  MoonUI/
  MoonProtoBeta/
```

The local override is done only in the ignored `MoonTerminal/.cargo/config.toml`:

```toml
[patch."https://github.com/Moonbot-Tech/MoonUI"]
moon-gpui = { path = "../MoonUI/crates/moon-gpui" }
moon-gpui-platform = { path = "../MoonUI/crates/moon-gpui-platform" }
moon-ui = { path = "../MoonUI/crates/moon-ui" }
moon-ui-components = { path = "../MoonUI/crates/moon-ui-components" }

[patch."https://github.com/Moonbot-Tech/MoonProtoBeta"]
moonproto = { path = "../MoonProtoBeta" }
```

Do not use top-level `paths`: it changes the shape of the dependency graph and already produces a Cargo warning
that in future Cargo versions may become an error.
