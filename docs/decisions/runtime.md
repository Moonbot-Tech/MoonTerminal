# From an event to the next visible frame

[Decision map](../DECISIONS.md) · [Connection](cores.md#readiness) → **Feed and shared state** → [Rows](#rows) · [Chart](market.md#layers) · [Report](#publication)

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

## Wake and fan-out

[FeedWakeTx](../../crates/moon-core/src/feed/mod.rs) lets multiple producers share one wake. The [desktop loop](../../crates/moon-ui-gpui/src/startup/boot.rs) clears the signal before processing so new work can request a further pass. The count of wakes is a poor estimate of the number of state changes. In [`SessionManager::drain`](../../crates/moon-core/src/session/lifecycle.rs), a long batch for A can delay B. Telegram and agent requests also need service when the market is quiet. On [station](../../crates/moon-station/src/main.rs), a receiver can run without any window.

The desktop coordinator's 100 ms timer advances other work including pending stops, updates, sounds and reconnections. It also waits for the main thread. Compare an idle feed with a busy UI against a quiet UI with one busy feed. An apparent one-second stall in each case has different effects on other cores and on the [phone](channels.md#control).

## Rows

**A line appeared, but the table has no such order.** On desktop the [ordinary batching periods](../../crates/moon-core/src/feed/live/publish_gate.rs) are 50 ms for lines and 250 ms for the table. A `TracePoint` by itself queues lines on desktop and a table update on station. If both are due, the table wins. A local command can also bring publication forward.

In [`CoreData::apply_with_retirement`](../../crates/moon-core/src/session/store.rs) **both** messages feed captured partial turns and a complete snapshot into line history. Only `Orders` replaces the table and its index. A fresh line can therefore precede the row needed to [cancel it](exits.md#phase). For [stop matching](exits.md#stop-ownership) a line can already identify a candidate for Now or AtFill. Carry needs the filled row at matching time. AtFill needs it later, for the price. Redrawing the existing table faster cannot make that row arrive.

Two more limits affect publication.

1. [Batch admission](../../crates/moon-core/src/feed/order_gate.rs) can hold back a new publication while an earlier order batch is outstanding. Taking that batch can wake its producer **before rendering**. Successive changes to a UID can leave the last state without every intervening reprice on screen. Other message kinds have different admission rules.
2. [Retirement](../../crates/moon-core/src/session/store/order_retirement.rs) disposes of replaced rows in the background. A full queue of 64 batches can leave work with the session manager. `drain` retries it before visiting sessions. While it cannot progress, **other cores** can wait as well. Check the wake after capacity returns before adding another timer.

Three consumers can now disagree:

* [Trade sound](../../crates/moon-core/src/feed/trade_sound.rs) tracks real transitions. A first snapshot already showing a position can seed state silently and still allow recognition of its later close. Compare the same quantity changing from entirely unfilled to partly filled after the baseline. [Playback policy](../../crates/moon-ui-gpui/src/backend/trade_sound.rs) is a separate decision.
* [Order lines](../../crates/moon-core/src/session/order_lines.rs) track price history and explicit versus inferred ends. A complete batch and a partial batch containing the same single order mean different things for the other open UIDs. See [phase](exits.md#phase).
* [Orders](../../crates/moon-ui-gpui/src/panels/orders/mod.rs) also needs scope, visible data, sort choices and a chance to render. A rename on one core can change the label while the orders stay put. A price correction can update the row without changing order. Check [signatures](../../crates/moon-ui-gpui/src/panels/orders/sort.rs), row ownership and the frame actually presented.

Opening another chart can change **which order is first** with no new order data. In [Orders](../../crates/moon-ui-gpui/src/panels/orders/mod.rs), pick the first row in base order for each open (core, market) pair for highlighting. Two orders on A and one on B sharing a ticker illustrate the distinction. Open only A. Lifting highlighted rows moves one. [AllTicker](../../crates/moon-ui-gpui/src/panels/orders/sort.rs) can lift all three, including B. A user-selected header sort wins over both lift options. Restore [view and sort](../../crates/moon-ui-gpui/src/panels/orders/persist.rs) before relying on those cached rows.

A [market event](../../crates/moon-ui-gpui/src/chartdx/data_state/market.rs) can advance a price series without any private order event. A moved camera, changed hover or different display scale can require a frame with **no** market event. When optimising notifications, check a hidden panel, its first visible frame and another panel watching the same backend.

### Is the panel doing the work?

For a repaint complaint follow three different paths in [the counters](../../crates/moon-ui-gpui/src/diag.rs). Observe the same interval and windows throughout.

| Observation | Follow next |
|---|---|
| Few `orders_obs_notify`, many `orders_render` | [The observer](../../crates/moon-ui-gpui/src/panels/orders/mod.rs) accounts for its own requests. [Render](../../crates/moon-ui-gpui/src/panels/orders/render.rs) also runs when an ancestor rebuilds. Compare `shell_render` before tightening the panel's own limit. |
| Many `chart_frame`, few `chart_present` | Distinguish idle and non-presentable frames. A call to [frame](../../crates/moon-ui-gpui/src/chartdx/render_state.rs) need not produce a draw. |
| Many presentations with unchanged prices | Compare camera motion, cursor, book, [overlay and cache](market.md#canvas) work. A presentation can reuse the expensive part. Compare time per actual draw as well as frequency. |

A [feed batch](../../crates/moon-core/src/feed/live/dirty.rs) illustrates the same distinction earlier. A book event names a market. A trade event without a market can wake the whole wanted set. With no current demand the latter can yield an empty list of markets even though a relevant event arrived. Check demand and the panel's own input revision before increasing polling.

## Publication

| Milestone | What else can still be waiting? |
|---|---|
| A [page committed](reports.md#recovery) | Acknowledgement, subsequent page, valuation and observer publication. The writer's 512-message batch is not a 512-trade limit. |
| [`ReportRevisionGate`](../../crates/moon-ui-gpui/src/startup.rs) observed a commit | Background and immediate report commits can wake valuation. Background UI publication can wait for the 60-second interval. A live row can bring the pending update forward. Recovery and exit-archive changes can notify without a new monetary row. |
| Panel requested a read | [Reader budget](../../crates/moon-core/src/db/reader_budget.rs) controls access to the database separately from the writer. The ordinary pool admits eight readers and can wait up to three seconds for a slot. A fast read of an old replica still needs a [writer health check](../../crates/moon-core/src/db/report_recovery.rs). |
| Data returned | [Report](../../crates/moon-ui-gpui/src/panels/report/query.rs) and [Analytics](../../crates/moon-ui-gpui/src/analytics/refresh.rs) have different schedules. Check the request's filter, generation and permission to land. A continuous stream of writer commits must not grant unlimited retries to one blocked read. |
| A visible value changed | Identify the cause. A valuation can arrive without a new close, a previously open row can settle below the frontier, and a date boundary can change the requested period without traffic. |

## Shutdown

A drag on screen, a scheduled save, a snapshot owned by the [persistence coordinator](../../crates/moon-ui-gpui/src/persistence/coordinator.rs) and successful writes are separate stages. Move a dock divider twice while the first write is outstanding, then close. Verify the second position after restart. Acknowledging the earlier snapshot must not erase a later change.

A failed preset switch can defer dependent dock writes while independent views still save. Final fallback can retry failed classes. Follow [which files can be reconstructed](workspace.md#restore), then distinguish closing a view, hiding to tray and quitting the process. [Background downloads](../../crates/moon-ui-gpui/src/backend/tape_download.rs) can outlive the view. A next process can restore a paused task without restoring the previous worker.

For a timing change, use [stall spans](../../crates/moon-ui-gpui/src/diag/stall.rs) to separate time in the handler, waiting to run and drawing the frame. Trace one core, UID, phase and revision through send, receive, admission, model and presentation. Observing a newer frame at the next poll gives an upper bound on visibility time. It cannot establish the exact time the earlier revision first appeared.
