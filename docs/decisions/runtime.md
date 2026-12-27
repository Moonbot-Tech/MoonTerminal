# From an event to the next visible frame

[Decision map](../DECISIONS.md) · [Connection](cores.md#readiness) → **Feed and shared state** → [Rows](#rows) · [Chart](market.md#layers) · [Report](#publication)

[Command queue](#feed) · [Report pressure](#can-a-history-change-leave-a-live-entry-on-the-exchange) · [Wake](#wake-and-fan-out) · [Orders](#rows) · [Counters](#is-the-panel-doing-the-work) · [Downloads](#when-a-deal-window-competes-with-a-download) · [Save](#shutdown)

“Cancel was slow” might mean the command waited, the order changed but the row was not published, or the new row was ready before a frame could show it. The timer values below determine **when work becomes eligible**. They do not bound the time it takes to reach the trader.

## Feed

One [live feed](../../crates/moon-core/src/feed/live/mod.rs) per connection has both client events and local commands. It can wait for work or the next deadline. [`drain_commands`](../../crates/moon-core/src/feed/live/commands.rs) also limits a single turn. At 256 admitted commands it yields to events and can continue without sleeping. Only an emptied queue is eligible to wait. A disconnected channel ends this path.

| What is pending? | What can be combined? | Where an apparently harmless change shows up |
|---|---|---|
| A series of replacement market roles | The latest complete demand can supersede older demand. | Check the old provider releasing demand and the new one obtaining the [right markets](market.md#provider). |
| Two order clicks | Both need their own place and [freshness](../../crates/moon-core/src/feed/live/stale.rs). | If settings differ, moving both edits in front of both orders changes the first trade. |
| Compact settings followed by a full write | [Compact edits](../../crates/moon-core/src/feed/live/client_settings.rs) can coalesce up to the next order. A normal [shared write](../../crates/moon-core/src/feed/live/shared_config.rs) waits for the compact basis to settle. Pending automation has its own exception. | Check both the empty and budget-exhausted exits and the path after a settings reply. Sending an old full snapshot can undo a stop change. Chart-text requests have a separate condition on the idle path. |
| A report page and a subsequent cancellation | The report writer runs independently but the feed still has to hand off the page. | In [`ReportSink::send`](../../crates/moon-core/src/db/rep.rs), follow the handoff to the [bounded queue](../../crates/moon-core/src/db/report_writer.rs). A blocking send waits on a full queue and can delay the next command. A closed channel loses the handoff. When changing to nonblocking admission, trace refusal through writer recovery before crediting the page. |

With uninterrupted readiness, 14 seconds and 16 seconds in the local queue fall on opposite sides of the live-action limit. Across a reconnect even a much younger action can belong to an earlier ready interval. A later strategy edit getting through is compatible with a dropped cancellation. Once admitted, [entry orders](orders.md#dispatch) go through the settings sequence. [Edits to an existing stop and cancellations](../../crates/moon-core/src/feed/live/commands.rs) can proceed while an entry waits for settings. Establish whether the exchange order is still live before interpreting the table.

### Can a history change leave a live entry on the exchange?

Opening the database registers a wake on readiness. Handing off the next page can **block the same feed that should pick up Cancel**. Count queued messages, not deals. One page occupies one of 16,384 slots, just like a single live update. If the queue is full, time spent waiting for a slot ages the commands behind it. A dropped cancel leaves the entry free to fill. A later settings change can succeed. Even within a stale Start request the checkbox edits can survive the lost action ([freshness cases](../../crates/moon-core/src/feed/live/stale/tests.rs)).

With nonblocking handoff ([#1863](https://github.com/Moonbot-Tech/MoonTerminal/pull/1863)), dropping just the overflowing page and continuing would let a later acknowledgement move [recovery](reports.md#recovery) beyond the hole. Close admission **for every producer** at the first refusal. The accepted prefix can still commit and acknowledge. The feed can take the cancel while the writer drains. The trader needs to see why history stopped until restart. Test a page either side of the cutoff, including a late acknowledgement for the first.

There are three different successes to check even without pressure. The terminal queued a request, the SDK accepted it, and the requested state changed. For instance, an SDK error on a transfer, dust conversion or folder deletion belongs at dispatch. Even a successful call does not supply the new balances or folder list.

## Wake and fan-out

[FeedWakeTx](../../crates/moon-core/src/feed/mod.rs) lets multiple producers share one wake. The [desktop loop](../../crates/moon-ui-gpui/src/startup/boot.rs) clears the signal before processing so new work can request a further pass. The count of wakes is a poor estimate of the number of state changes. In [`SessionManager::drain`](../../crates/moon-core/src/session/lifecycle.rs), a long batch for A can delay B. Telegram and agent requests also need service when the market is quiet. On [station](../../crates/moon-station/src/main.rs), a receiver can run without any window.

The desktop coordinator's 100 ms timer advances other work including pending stops, updates, sounds and reconnections. It also waits for the main thread. Compare an idle feed with a busy UI against a quiet UI with one busy feed. An apparent one-second stall in each case has different effects on other cores and on the [phone](channels.md#control).

## Rows

**A line appeared, but the table has no such order.** On desktop the [ordinary batching periods](../../crates/moon-core/src/feed/live/publish_gate.rs) are 50 ms for lines and 250 ms for the table. A `TracePoint` by itself queues lines on desktop and a table update on station. If both are due, the table wins. A local command can also bring publication forward.

In [`CoreData::apply_with_retirement`](../../crates/moon-core/src/session/store.rs) **both** messages feed captured partial turns and a complete snapshot into line history. Only `Orders` replaces the table and its index. A fresh line can therefore precede the row needed to [cancel it](exits.md#phase). For [stop matching](exits.md#matching-a-later-stop-to-one-order) a line can already identify a candidate for Now or AtFill. Carry needs the filled row at matching time. AtFill needs it later, for the price. Redrawing the existing table faster cannot make that row arrive.

Two more limits affect publication.

1. [Batch admission](../../crates/moon-core/src/feed/order_gate.rs) can hold back a new publication while an earlier order batch is outstanding. Taking that batch can wake its producer **before rendering**. Successive changes to a UID can leave the last state without every intervening reprice on screen. Other message kinds have different admission rules.
2. [Retirement](../../crates/moon-core/src/session/store/order_retirement.rs) disposes of replaced rows in the background. A full queue of 64 batches can leave work with the session manager. `drain` retries it before visiting sessions. While it cannot progress, **other cores** can wait as well. Check the wake after capacity returns before adding another timer.

Three consumers can now disagree:

* [Trade sound](../../crates/moon-core/src/feed/trade_sound.rs) tracks real transitions. A first snapshot already showing a position can seed state silently and still allow recognition of its later close. Compare the same quantity changing from entirely unfilled to partly filled after the baseline. [Playback policy](../../crates/moon-ui-gpui/src/backend/trade_sound.rs) is a separate decision.
* [Order lines](../../crates/moon-core/src/session/order_lines.rs) track price history and explicit versus inferred ends. A complete batch and a partial batch containing the same single order mean different things for the other open UIDs. See [phase](exits.md#phase).
* [Orders](../../crates/moon-ui-gpui/src/panels/orders/mod.rs) also needs scope, visible data, sort choices and a chance to render. A rename on one core can change the label while the orders stay put. A price correction can update the row without changing order. Check [signatures](../../crates/moon-ui-gpui/src/panels/orders/sort.rs), row ownership and the frame actually presented.

Opening another chart can change **which order is first** with no new order data. In [Orders](../../crates/moon-ui-gpui/src/panels/orders/mod.rs), pick the first row in base order for each open (core, market) pair for highlighting. Two orders on A and one on B sharing a ticker illustrate the distinction. Open only A. Lifting highlighted rows moves one. [AllTicker](../../crates/moon-ui-gpui/src/panels/orders/sort.rs) can lift all three, including B. A user-selected header sort wins over both lift options. Restore [view and sort](../../crates/moon-ui-gpui/src/panels/orders/persist.rs) before relying on those cached rows.

A [market event](../../crates/moon-ui-gpui/src/chartdx/data_state/market.rs) can advance a price series without any private order event. A moved camera, changed hover or different display scale can require a frame with **no** market event. When optimising notifications, check a hidden panel, its first visible frame and another panel watching the same backend.

### Which changes deserve a frame?

A visible chart checks [source revisions and view state](../../crates/moon-ui-gpui/src/chartdx/data_state/state.rs), including pending history and calculations. A hidden chart can skip the read. A line change can reach visible charts directly while [general backend notices](../../crates/moon-ui-gpui/src/backend/notify.rs) coalesce over 250 ms. Orders additionally checks its own scope and filters. Increasing the general notification rate to fix a missing line can cost every visible panel and still leave a missing table batch.

**Hidden book, busy provider.** A [candle request](market.md#provider) can keep a market active and bring up its book upstream. Sending depth to a client needs separate demand. Compare opening a tick chart directly with switching from candles to ticks. With all intervals off there may be no new interval request to revise the earlier subscription. Check release of the market and the other clients before attributing upstream cost to rendering.

**Which revision did we see?** For [cancel latency](../../crates/moon-ui-gpui/src/firetest/stages/order_cancel.rs) start from a visible Main chart already showing the specific open BUY on the live feed of an isolated test account. Compare the line history's `closed_rev` with the revision of **that history** in the presented frame. A clock adjustment can invalidate the UI through `CoreData.order_lines_rev`. Several turns in one publication can advance `order_lines.rev` several times. The two sequences cannot time one another. The original probe waits for equality. If polling catches a later frame instead ([#1860](https://github.com/Moonbot-Tech/MoonTerminal/pull/1860)), its time is an upper bound. A bound above the limit alone leaves latency inconclusive.

### Is the panel doing the work?

For a repaint complaint follow three different paths in [the counters](../../crates/moon-ui-gpui/src/diag.rs). Observe the same interval and windows throughout.

| Observation | Follow next |
|---|---|
| Few `orders_obs_notify`, many `orders_render` | [The observer](../../crates/moon-ui-gpui/src/panels/orders/mod.rs) accounts for its own requests. [Render](../../crates/moon-ui-gpui/src/panels/orders/render.rs) also runs when an ancestor rebuilds. Compare `shell_render` before tightening the panel's own limit. |
| Many `chart_frame`, few `chart_present` | Distinguish idle and non-presentable frames. A call to [frame](../../crates/moon-ui-gpui/src/chartdx/render_state.rs) need not produce a draw. |
| Many presentations with unchanged prices | Compare camera motion, cursor, book, [overlay and cache](market.md#canvas) work. A presentation can reuse the expensive part. Compare time per actual draw as well as frequency. |

A [feed batch](../../crates/moon-core/src/feed/live/dirty.rs) illustrates the same distinction earlier. A book event names a market. A trade event without a market can wake the whole wanted set. With no current demand the latter can yield an empty list of markets even though a relevant event arrived. Check demand and the panel's own input revision before increasing polling.

Trace `orders_obs_fire → orders_obs_notify → orders_render` and `chart_frame → chart_frame_request → chart_present` in `logs/render_diag.log`. Compare rates over the same interval. Summed microseconds are also per second. In D3D11 compare `base_bake` when moving the camera and moving the cursor over an unchanged base. Shell FPS does not measure chart work. A missing `chart_mouse_move_entity` or `chart_input_notify` sample says nothing about zero input cost.

Use `render` and `ui_stall` separately in `cfg/diagnostics.toml`. Compare lateness (`sched_late_us`) with work (`coord_tick_us`), worst wait from dirtiness to draw (`dirtymax`) with time drawing (`drawmax`). Match the window in [stall spans](../../crates/moon-ui-gpui/src/diag/stall.rs). Adding nested times counts work twice. On station use `main loop pass took` to separate draining, bot work and backlog.

For missing log lines check the target at creation and on reload. Tape cleanup uses `moon_market_record`, manual actions use `moon_app`. When restoring a combined view, apply the limit to the newest events across all cores. Filling it from the first busy core can hide a later event on another ([#1864](https://github.com/Moonbot-Tech/MoonTerminal/pull/1864)).

## Publication

| Milestone | What else can still be waiting? |
|---|---|
| A [page committed](reports.md#recovery) | Acknowledgement, subsequent page, valuation and observer publication. The writer's 512-message batch is not a 512-trade limit. |
| [`ReportRevisionGate`](../../crates/moon-ui-gpui/src/startup.rs) observed a commit | Background and immediate report commits can wake valuation. Background UI publication can wait for the 60-second interval. A live row can bring the pending update forward. Recovery and exit-archive changes can notify without a new monetary row. |
| Panel requested a read | [Reader budget](../../crates/moon-core/src/db/reader_budget.rs) controls access to the database separately from the writer. The ordinary pool admits eight readers and can wait up to three seconds for a slot. A fast read of an old replica still needs a [writer health check](../../crates/moon-core/src/db/report_recovery.rs). |
| Data returned | [Report](../../crates/moon-ui-gpui/src/panels/report/query.rs) and [Analytics](../../crates/moon-ui-gpui/src/analytics/refresh.rs) have different schedules. Check the request's filter, generation and permission to land. A continuous stream of writer commits must not grant unlimited retries to one blocked read. |
| A visible value changed | Identify the cause. A valuation can arrive without a new close, a previously open row can settle below the frontier, and a date boundary can change the requested period without traffic. |

[Report refresh](../../crates/moon-ui-gpui/src/panels/report/query.rs) combines automatic reads over five seconds. With one in flight, a new filter must outlive the old result. The base can still query in the background at 30-second intervals when minimised. When reads [wait for restore instead](https://github.com/Moonbot-Tech/MoonTerminal/pull/1869), open Yesterday, minimise overnight and restore with **zero new trades**. The dates still moved.

## When a deal window competes with a download

* [Replay requests](../../crates/moon-core/src/market/source/replay.rs) have separate queues by server and purpose but share the server's [rate budget](../../crates/moon-market-record/src/fetch/gate.rs). A deal window can wait for the next slot without waiting for the entire tuner run. Local reads are separate. A window can also **add prints** to the [sample](research.md#coverage) the tuner will read.
* A backtest download belongs to the application. Closing the window leaves it running. Relaunch can restore unfinished work paused. The 250 ms check observes the task snapshot, a changed revision wakes observers and the status bar reads text when drawn. Automatic deal replay backfill (usually 30 days) waits for initial cleanup. With Station selected, its unavailability does not silently redirect that job to the core or exchange. Progress on one job tells little about coverage of a particular fill.
* An open trade can cause recording without a chart. List prices have a separate recorder. A light station can have tape without those prices. Compare **last observation** and **time covered** separately when a live chart and a [saved deal picture](reports.md#picture) favour different sources.

**A print on station only.** The desktop already copied the close. At 12:00:12 a print stamped 12:00:05 arrives. With aligned clocks and a running recorder, station may have sealed only through 12:00:02 because it allows ten seconds for late data. That print still fits. At or behind the written frontier it would be late. A busy BTC stream can advance the frontier for quiet ETH on the same provider. Check the [quiet-market and overwritten-ring cases](../../crates/moon-market-record/src/tape/plan/tests.rs).

In the [history changes](https://github.com/Moonbot-Tech/MoonTerminal/pull/1870), queued candle writes can delay background reads while the frame only polls readiness. On station an unanswered coverage query leaves a market waiting. An answered empty range permits a search for data. Another available reader of that market can make a stalled continuation runnable.

## Shutdown

A drag on screen, a scheduled save, a snapshot owned by the [persistence coordinator](../../crates/moon-ui-gpui/src/persistence/coordinator.rs) and successful writes are separate stages. Move a dock divider twice while the first write is outstanding, then close. Verify the second position after restart. Acknowledging the earlier snapshot must not erase a later change.

A failed preset switch can defer dependent dock writes while independent views still save. Final fallback can retry failed classes. Follow [which files can be reconstructed](workspace.md#restore), then distinguish closing a view, hiding to tray and quitting the process. [Background downloads](../../crates/moon-ui-gpui/src/backend/tape_download.rs) can outlive the view. A next process can restore a paused task without restoring the previous worker.

In [Auto](workspace.md#restore) a divider moves **before** release commits the preference. Reapplying the saved value on every price tick would snap it back. The [shared layout revision](../../crates/moon-ui-gpui/src/shell/init.rs) carries changes from a neighbouring window. Fitting a rail to the available width must also work in a quiet market without making that size permanent.

The regular pass polls for completion. A failed class becomes dirty again. Explicit save with `finish_pending` waits for prior work. Exit queues the last full snapshot behind it, waits for the reply and joins the writer. Compare [exit during a write](../../crates/moon-ui-gpui/src/persistence/coordinator/tests.rs) with [session retirement under pressure](../../crates/moon-core/src/session/store/order_retirement/tests.rs). For layout, check the next launch. For retirement, check that the next session resumes once capacity returns.
